use super::Workspace;
use crate::{app, views::explorer::EntryTransfer};
use gpui_kit::*;
use std::path::{Path, PathBuf};
use superfile_services::{
    locale::tr,
    workspace::{Transfer, relocated_path},
};

impl Workspace {
    pub(super) fn choose_new_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if superfile_services::remote::is_remote_id(&self.recent_id) {
            return;
        }
        if self.picking || crate::app::workspace_editors_locked(cx) || crate::app::updates::busy(cx)
        {
            return;
        }
        let Some(directory) = self.root.clone() else {
            return;
        };
        self.picking = true;
        let selection = cx.prompt_for_new_path(
            &directory,
            Some(&superfile_services::locale::tr("Untitled Folder")),
        );
        self.picker_task = Some(cx.spawn_in(window, async move |view, cx| {
            let result = match selection.await {
                Ok(Ok(Some(path))) => {
                    cx.background_executor()
                        .spawn(async move { superfile_services::workspace::create_folder(&path) })
                        .await
                }
                Ok(Ok(None)) => Ok(()),
                other => Err(anyhow::anyhow!("Cannot choose folder: {other:?}")),
            };
            let _ = view.update_in(cx, |view, window, cx| {
                view.picking = false;
                if let Err(error) = result {
                    view.error = Some(format!("{error:#}").into());
                }
                view.refresh(window, cx);
                cx.notify();
            });
        }));
    }
    pub(super) fn choose_new_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if superfile_services::remote::is_remote_id(&self.recent_id) {
            return;
        }
        let directory = self
            .active_reader()
            .and_then(|reader| {
                reader
                    .document
                    .draft_directory
                    .clone()
                    .or_else(|| reader.document.path.parent().map(Path::to_path_buf))
            })
            .or_else(|| self.root.clone())
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("/"));
        self.choose_new_file_in(directory, window, cx);
    }

    pub(super) fn choose_new_file_in(
        &mut self,
        directory: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if superfile_services::remote::is_remote_id(&self.recent_id) {
            return;
        }
        if self.picking
            || self.close_request.is_some()
            || crate::app::updates::busy(cx)
            || crate::app::workspace_editors_locked(cx)
        {
            return;
        }
        superfile_services::telemetry::track("draft_created", []);
        let reader = crate::views::reader::Reader::untitled(directory, window, cx);
        reader.set_word_wrap(self.word_wrap, window, cx);
        self.load_task = None;
        self.loading = false;
        self.loading_path = None;
        self.empty_home = false;
        self.error = None;
        self.tabs.insert(0, super::Tab::document(reader));
        self.active = Some(0);
        self.tab_scroll.scroll_to_item(0);
        self.observe_autosave(window, cx);
        if let Some(reader) = self.tabs[0].as_reader() {
            reader.focus_source(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn has_unsaved_in(&self, path: &Path) -> bool {
        self.readers().any(|reader| {
            reader.document.remote.is_none()
                && reader.document.draft_directory.is_none()
                && reader.document.path.starts_with(path)
                && reader.is_dirty()
        })
    }

    pub(super) fn confirm_trash(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if superfile_services::remote::is_remote_id(&self.recent_id) {
            return;
        }
        if self.confirm_task.is_some() || crate::app::workspace_editors_locked(cx) {
            return;
        }
        let title = superfile_services::locale::tr("Move to Trash?");
        let detail = format!(
            "{}\n\n{}",
            path.display(),
            superfile_services::locale::tr(
                "This item and its contents will be moved to the system trash. You can restore it from your file manager."
            )
        );
        let response = crate::views::prompt::open(
            window,
            PromptLevel::Warning,
            &title,
            Some(&detail),
            &[
                superfile_services::locale::tr("Cancel").as_str(),
                superfile_services::locale::tr("Move to Trash").as_str(),
            ],
            cx,
        );
        self.confirm_task = Some(cx.spawn_in(window, async move |view, cx| {
            let accepted = response.await == Ok(1);
            let _ = view.update_in(cx, |view, window, cx| {
                view.confirm_task = None;
                if accepted {
                    view.trash(path, window, cx);
                }
            });
        }));
    }

    fn trash(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // Share the cross-window mutation lock to prevent autosave racing
        // the move. Recheck after the confirmation dialog.
        if self.is_saving() {
            self.error = Some(superfile_services::locale::tr("A file is being saved. Wait for it to finish before moving this item to Trash.").into());
            cx.notify();
            return;
        }
        if self.has_unsaved_in(&path) {
            self.error = Some(superfile_services::locale::tr("An open file in this item has unsaved changes. Save it before moving this item to Trash.").into());
            cx.notify();
            return;
        }
        if let Err(error) = crate::app::lock_workspace_editors(cx.entity().entity_id(), &path, cx) {
            self.error = Some(error.to_string().into());
            cx.notify();
            return;
        }
        self.set_editing_locked(true, cx);
        let target = path.clone();
        let work = cx.background_executor().spawn(async move {
            let started = std::time::Instant::now();
            let result = superfile_services::workspace::trash_entry(&target);
            superfile_services::telemetry::result("move_to_trash", Some(&target), started, &result);
            result
        });
        self.confirm_task = Some(cx.spawn_in(window, async move |view, cx| {
            let result = work.await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.confirm_task = None;
                view.set_editing_locked(false, cx);
                crate::app::finish_file_operation(
                    cx.entity().entity_id(),
                    result
                        .as_ref()
                        .ok()
                        .map(|_| app::FileChange::Deleted(path.clone())),
                    cx,
                );
                match result {
                    Ok(()) => {
                        view.did_trash(&path, window, cx);
                    }
                    Err(error) => {
                        view.error = Some(
                            format!(
                                "{}: {error:#}",
                                superfile_services::locale::tr("Could not move item to Trash")
                            )
                            .into(),
                        );
                    }
                }
                view.unlock_and_refresh(window, cx);
                cx.notify();
            });
        }));
    }

    pub(crate) fn has_local_root_under(&self, path: &Path) -> bool {
        !superfile_services::remote::is_remote_id(&self.recent_id)
            && self
                .roots
                .iter()
                .chain(self.restoring_roots.iter().flatten())
                .any(|root| root.starts_with(path))
    }

    pub(super) fn choose_transfer(
        &mut self,
        path: PathBuf,
        action: EntryTransfer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.picking
            || self.confirm_task.is_some()
            || self.loading
            || self.is_saving()
            || app::workspace_editors_locked(cx)
            || superfile_services::remote::is_remote_id(&self.recent_id)
        {
            return;
        }
        let Some(parent) = path.parent() else { return };
        let Some(name) = path.file_name().map(ToOwned::to_owned) else {
            return;
        };
        if action == EntryTransfer::Rename && name.to_str().is_none() {
            self.error = Some(tr("The filename cannot be represented as text.").into());
            cx.notify();
            return;
        }
        self.picking = true;
        let new_name = (action == EntryTransfer::Rename)
            .then(|| cx.prompt_for_new_path(parent, name.to_str()));
        let folder = (action != EntryTransfer::Rename).then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some(tr("Choose Destination Folder").into()),
            })
        });
        self.picker_task = Some(cx.spawn_in(window, async move |view, cx| {
            let selection = if let Some(new_name) = new_name {
                match new_name.await {
                    Ok(Ok(selection)) => selection,
                    _ => None,
                }
            } else if let Some(folder) = folder
                && let Ok(Ok(Some(folders))) = folder.await
            {
                folders.first().map(|folder| folder.join(&name))
            } else {
                None
            };
            let _ = view.update_in(cx, |view, window, cx| {
                view.picking = false;
                if let Some(target) = selection
                    && path != target
                {
                    if action == EntryTransfer::Rename && path.parent() != target.parent() {
                        view.error =
                            Some(tr("Choose Move to Folder to change the parent folder.").into());
                    } else {
                        view.perform_transfer(path, target, action, window, cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn perform_transfer(
        &mut self,
        source: PathBuf,
        target: PathBuf,
        action: EntryTransfer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let transfer = if action == EntryTransfer::Copy {
            Transfer::Copy
        } else {
            Transfer::Move
        };
        let allowed = (|| -> anyhow::Result<()> {
            anyhow::ensure!(
                !self.is_saving() && !self.loading,
                tr("Workspace is busy or read-only")
            );
            if transfer == Transfer::Move {
                anyhow::ensure!(
                    !self.has_local_root_under(&source)
                        && !app::local_workspace_root_under(&source, cx.entity_id(), cx),
                    tr("Remove this folder from open workspaces before moving it."),
                );
            }
            anyhow::ensure!(
                !self.has_unsaved_in(&source),
                tr("Save changes to the source before moving or copying it.")
            );
            app::lock_workspace_editors(cx.entity_id(), &source, cx)
        })();
        if let Err(error) = allowed {
            self.error = Some(error.to_string().into());
            cx.notify();
            return;
        }
        self.set_editing_locked(true, cx);
        let current = cx.entity_id();
        let from = source.clone();
        let to = target.clone();
        let (cancel, guard) = superfile_services::work::Cancellation::task();
        let work = cx.background_executor().spawn(async move {
            superfile_services::workspace::transfer(&from, &to, transfer, &cancel)
        });
        let task = cx.spawn_in(window, async move |view, cx| {
            let _guard = guard;
            let result = work.await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.confirm_task = None;
                let change = match result {
                    Ok(()) => {
                        view.error = None;
                        if transfer == Transfer::Move {
                            app::recent_paths::relocate(source.clone(), target.clone(), cx);
                            app::relocate_recent_workspaces(source.clone(), target.clone(), cx);
                            app::workspace_sessions::relocate(&source, &target, cx);
                            view.did_move(&source, &target, window, cx);
                            Some(app::FileChange::Moved(source, target.clone()))
                        } else {
                            None
                        }
                    }
                    Err(error) => {
                        view.error = Some(
                            format!("{}: {error:#}", tr("Could not move or copy the item")).into(),
                        );
                        None
                    }
                };
                app::finish_file_operation(current, change, cx);
                view.unlock_and_refresh(window, cx);
                if let Some(explorer) = &view.explorer
                    && view.error.is_none()
                {
                    explorer.update(cx, |explorer, cx| explorer.reveal_path(target, cx));
                }
                cx.notify();
            });
        });
        self.confirm_task = Some(task);
        cx.notify();
    }

    pub(crate) fn did_move(
        &mut self,
        old: &Path,
        new: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if superfile_services::remote::is_remote_id(&self.recent_id) {
            return;
        }
        let rebase = |path: &mut PathBuf| {
            if let Some(next) = relocated_path(path, old, new) {
                *path = next;
            }
        };
        for target in &mut self.history {
            if let super::header::Target::File(path) = target {
                rebase(path);
            }
        }
        if let Some(super::header::Target::File(path)) = &mut self.preview_origin {
            rebase(path);
        }
        self.results.iter_mut().for_each(rebase);
        if let Some((path, _)) = &mut self.pending_anchor {
            rebase(path);
        }
        self.incoming_files
            .retain(|queued| !queued.path().starts_with(old));
        let mut changed = false;
        let locked = self.editing_locked;
        for reader in self
            .readers_mut()
            .filter(|r| r.document.draft_directory.is_none())
        {
            if let Some(next) = relocated_path(&reader.document.path, old, new) {
                reader.document.path = next;
                reader.document.path_reload = true;
                reader.document.source_missing = false;
                reader.document.advance_revision();
                if let Some(name) = reader.document.path.file_name() {
                    reader.title = name.to_string_lossy().into_owned().into();
                }
                reader.set_editing_locked(locked, cx);
                changed = true;
            }
        }
        if changed {
            self.remember_session(cx);
            self.sync_workspace(cx);
            if self.root.is_none() {
                self.watch_file_parent(window, cx);
            }
        }
    }

    pub(super) fn locate_missing_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reader) = self
            .active_reader()
            .filter(|reader| reader.document.source_missing && !reader.is_dirty())
        else {
            return;
        };
        if self.picking || self.is_saving() {
            return;
        }
        let old = reader.document.path.clone();
        let version = reader.document.version();
        self.picking = true;
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Locate File…").into()),
        });
        self.picker_task = Some(cx.spawn_in(window, async move |view, cx| {
            let target = match selection.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let Some(target) = target else {
                let _ = view.update(cx, |view, cx| {
                    view.picking = false;
                    cx.notify();
                });
                return;
            };
            let path = cx
                .background_executor()
                .spawn(async move { target.canonicalize() })
                .await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.picking = false;
                match path {
                    Ok(path)
                        if view.readers().any(|reader| {
                            reader.document.version() == version && !reader.is_dirty()
                        }) =>
                    {
                        if path == old {
                            view.refresh(window, cx);
                        } else if view.readers().any(|reader| reader.document.path == path) {
                            view.error = Some(tr("That file is already open.").into());
                        } else {
                            view.did_move(&old, &path, window, cx);
                            app::recent_paths::relocate(old.clone(), path.clone(), cx);
                            app::workspace_sessions::relocate(&old, &path, cx);
                            view.refresh(window, cx);
                        }
                    }
                    Err(error) => view.error = Some(error.to_string().into()),
                    _ => {}
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn did_trash(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.incoming_files
            .retain(|queued| !queued.path().starts_with(path));
        self.results.retain(|result| !result.starts_with(path));
        if !self
            .readers()
            .any(|reader| reader.document.path.starts_with(path))
            && !self.roots.iter().any(|root| root.starts_with(path))
        {
            return;
        }
        self.refresh_task = None;
        self.load_task = None;
        self.incoming_file_task = None;
        self.loading = false;
        self.search_task = None;
        let targets = self
            .readers()
            .filter(|reader| reader.document.path.starts_with(path))
            .map(super::header::Target::from_reader)
            .collect();
        self.close_tabs_unchecked(targets, window, cx);
        let roots = self
            .explorer
            .as_ref()
            .map(|e| e.read(cx).root_ids_under(path))
            .unwrap_or_default();
        for id in roots {
            self.remove_folder(id, window, cx);
        }
        self.refresh(window, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{EntryTransfer, Workspace};
    use gpui_kit::{AppContext, TestAppContext, WindowOptions, test::TestWindowExt};

    #[gpui_kit::test]
    fn rename_retains_tab_and_locates_a_file_moved_externally(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let original = root.join("original.txt");
        let renamed = root.join("renamed.txt");
        let external = root.join("external.txt");
        std::fs::write(&original, "initial").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::app::remote::init(Default::default(), cx);
        });
        let (handle, workspace) = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Workspace::new(Some(original.clone()), window, cx))
            })
            .unwrap()
        });
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.choose_transfer(original.clone(), EntryTransfer::Rename, window, cx)
            });
        })
        .unwrap();
        cx.simulate_new_path_selection(|_| Some(renamed.clone()));
        cx.run_until_parked();
        assert!(!original.exists());
        cx.update_window(handle, |_, window, cx| {
            let view = workspace.read(cx);
            assert_eq!(view.tabs.len(), 1);
            let reader = view.active_reader().unwrap();
            assert_eq!(reader.document.path, renamed);
            assert!(!reader.document.path_reload);
            let editor = reader.editor().unwrap();
            editor.update(cx, |editor, cx| {
                editor.replace_all("edited after rename", window, cx)
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            assert!(workspace.read(cx).has_unsaved());
            workspace.update(cx, |ws, cx| ws.save_active(window, cx));
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            std::fs::read_to_string(&renamed).unwrap(),
            "edited after rename"
        );
        std::fs::rename(&renamed, &external).unwrap();
        cx.update_window(handle, |_, window, cx| {
            workspace.update(cx, |ws, cx| ws.refresh(window, cx))
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                workspace
                    .read(cx)
                    .active_reader()
                    .unwrap()
                    .document
                    .source_missing
            );
            window.click("locate-source", cx);
        })
        .unwrap();
        cx.simulate_path_prompt_response(|_| Some(vec![external.clone()]));
        cx.run_until_parked();
        cx.update(|cx| {
            let view = workspace.read(cx);
            let reader = view.active_reader().unwrap();
            assert!(!reader.document.source_missing && !reader.document.path_reload);
            assert_eq!(reader.document.path, external);
            assert_eq!(view.tabs.len(), 1);
        });
    }
}
