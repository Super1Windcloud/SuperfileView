use super::{Tab, Workspace};
use crate::app::reader_jobs::{self, JobClass, Priority};
use crate::views::reader::Reader;
use gpui_kit::*;
use superfile_core::session::{SessionTab, WorkspaceSession};

impl Workspace {
    fn session_snapshot(&self, cx: &App) -> WorkspaceSession {
        let (active, show_home) = match &self.preview_origin {
            Some(origin) => (
                self.tabs
                    .iter()
                    .position(|tab| super::header::Target::from_tab(tab) == *origin),
                *origin == super::header::Target::Start,
            ),
            None => (self.active, self.is_home()),
        };
        if let Some(pending) = &self.remote_restore {
            let mut session = pending.clone();
            session.name = self.workspace_name.clone();
            session.show_home = show_home;
            for reader in self.readers().filter(|reader| !reader.document.temporary) {
                let tab = reader.session_tab(cx);
                if !session
                    .tabs
                    .iter()
                    .any(|existing| existing.path() == tab.path())
                {
                    session.tabs.push(tab);
                }
            }
            return session;
        }
        WorkspaceSession {
            roots: self.roots.clone(),
            tabs: self
                .readers()
                .filter(|r| !r.document.temporary && r.document.draft_directory.is_none())
                .map(|r| r.session_tab(cx))
                .collect(),
            active: active
                .filter(|index| {
                    self.tabs[*index].as_reader().is_some_and(|r| {
                        !r.document.temporary && r.document.draft_directory.is_none()
                    })
                })
                .map(|index| {
                    self.tabs[..index]
                        .iter()
                        .filter_map(Tab::as_reader)
                        .filter(|r| !r.document.temporary && r.document.draft_directory.is_none())
                        .count()
                }),
            workspace_id: Some(self.recent_id.clone()),
            name: self.workspace_name.clone(),
            window_group: None,
            window_active: false,
            show_home,
        }
    }
    pub(crate) fn update_session(&self, cx: &App) -> WorkspaceSession {
        let mut session = self.session_snapshot(cx);
        if let Some(host) = self
            .workspace_window
            .as_ref()
            .and_then(|host| host.upgrade())
        {
            let host = host.read(cx);
            session.window_group = Some(host.group.clone());
            session.window_active = host
                .slots
                .get(host.active)
                .is_some_and(|slot| slot.workspace.id == self.recent_id);
            if session.name.is_none() {
                session.name = host
                    .slots
                    .iter()
                    .find(|slot| slot.workspace.id == self.recent_id)
                    .and_then(|slot| slot.workspace.name.clone());
            }
        }
        session
    }
    pub(crate) fn window_session(&self, cx: &App) -> Option<WorkspaceSession> {
        (!self.loading && self.restoring_roots.is_none()).then(|| self.session_snapshot(cx))
    }
    pub(crate) fn remember_session(&self, cx: &mut App) {
        if self.loading
            || self.restoring_roots.is_some()
            || self.roots.is_empty() && self.tabs.is_empty() && self.workspace_name.is_none()
        {
            return;
        }
        crate::app::workspace_sessions::remember(self.session_snapshot(cx), cx);
        if let Some(host) = self.workspace_window.clone() {
            cx.defer(move |cx| {
                let _ = host.update(cx, |host, cx| host.remember_window(cx));
            });
        }
    }
    pub(crate) fn take_reader_writes(&mut self, cx: &mut App) -> Vec<Task<()>> {
        self.readers_mut()
            .filter_map(|r| r.take_reader_write(cx))
            .collect()
    }
    pub(crate) fn take_preference_write(&mut self) -> Option<Task<()>> {
        self.preference_task.take()
    }

    pub(super) fn add_restored_tab(
        &mut self,
        descriptor: &SessionTab,
        loaded: anyhow::Result<superfile_services::documents::Content>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut reader = match loaded {
            Ok(content) => Reader::from_restored_content(content, window, cx),
            Err(error) => {
                Reader::unavailable(descriptor.path().to_path_buf(), (&error).into(), window, cx)
            }
        };
        if let SessionTab::File {
            preview, position, ..
        } = descriptor
        {
            reader.restore_session_preview(*preview, cx);
            if let Some(position) = position {
                reader.restore_position(position, cx);
            }
        }
        reader.set_word_wrap(self.word_wrap, window, cx);
        reader.set_editing_locked(self.editing_locked, cx);
        reader.report_opened("restore");
        self.tabs.push(Tab::document(reader));
    }

    pub(crate) fn restore_update_session(
        &mut self,
        session: WorkspaceSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(descriptor) = cx
            .try_global::<crate::app::remote::Connections>()
            .and_then(|state| {
                session
                    .workspace_id
                    .as_ref()
                    .and_then(|id| state.catalog.workspaces.get(id))
            })
            .cloned()
        {
            self.restore_remote_workspace(session, descriptor, window, cx);
            return;
        }
        if session
            .workspace_id
            .as_deref()
            .is_some_and(superfile_services::remote::is_remote_id)
        {
            self.remote_restore = Some(session.clone());
            self.recent_id = session.workspace_id.unwrap_or_default();
            self.roots = session.roots;
            self.workspace_name = session.name;
            self.empty_home = session.show_home;
            self.remote_disconnected = true;
            self.error = Some(
                superfile_services::locale::tr(
                    "SSH connection was removed. Open a folder using an available connection.",
                )
                .into(),
            );
            return;
        }
        if let Some(id) = &session.workspace_id {
            self.recent_id = id.clone();
        }
        self.workspace_name = session.name.clone();
        self.empty_home = session.show_home;
        self.loading = true;
        self.loading_path = None;
        self.restoring_roots = Some(session.roots.clone());
        let folders = session.roots.clone();
        let (cancel, guard) = superfile_services::work::Cancellation::task();
        let folder_cancel = cancel.clone();
        let work = cx.background_executor().spawn(async move {
            let expanded = superfile_services::preferences::explorer_expansion(&folders);
            let folders = folders
                .into_iter()
                .map(|p| superfile_services::workspace::open_folder_cancellable(&p, &folder_cancel))
                .collect::<Vec<_>>();
            (folders, expanded)
        });
        self.load_task = Some(cx.spawn_in(window, async move |view, cx| {
            let _guard = guard;
            let (folders, expanded) = work.await;
            let _ = view.update_in(cx, |view, window, cx| {
                for folder in folders {
                    match folder {
                        Ok(folder) => view.add_folder(folder, window, cx),
                        Err(error) => view.error = Some(format!("{error:#}").into()),
                    }
                }
                match expanded {
                    Ok(paths) => {
                        if let Some(explorer) = &view.explorer {
                            explorer
                                .update(cx, |explorer, cx| explorer.restore_expanded(paths, cx));
                        }
                    }
                    Err(error) => {
                        view.error = Some(format!("Cannot restore file tree: {error:#}").into())
                    }
                }
            });
            for descriptor in session.tabs {
                let requested = descriptor.clone();
                let cancel = cancel.clone();
                let loaded = reader_jobs::run(
                    cx.background_executor().clone(),
                    JobClass::Document,
                    Priority::Background,
                    cancel,
                    move |cancel| {
                        superfile_services::documents::read_session_tab(&requested, cancel)
                    },
                )
                .await;
                if view
                    .update_in(cx, |view, window, cx| {
                        view.add_restored_tab(&descriptor, loaded, window, cx);
                        if view
                            .active_tab()
                            .is_none_or(|tab| matches!(tab, Tab::Document(_) | Tab::Start))
                        {
                            view.active = Some(view.tabs.len() - 1);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = view.update_in(cx, |view, window, cx| {
                view.loading = false;
                view.restoring_roots = None;
                view.sync_workspace(cx);
                view.load_incoming_file(window, cx);
                let preserve_app_tab = view
                    .active_tab()
                    .is_some_and(|tab| !matches!(tab, Tab::Document(_) | Tab::Start));
                if !preserve_app_tab {
                    view.active = session
                        .active
                        .and_then(|target| {
                            view.tabs
                                .iter()
                                .enumerate()
                                .filter(|(_, tab)| matches!(tab, Tab::Document(_)))
                                .nth(target)
                                .map(|(index, _)| index)
                        })
                        .or_else(|| {
                            view.tabs
                                .iter()
                                .position(|tab| matches!(tab, Tab::Document(_)))
                        });
                    if session.show_home {
                        view.show_home(cx);
                    }
                }
                view.reveal_active_file(cx);
                view.observe_autosave(window, cx);
                if view.root.is_none() {
                    view.watch_file_parent(window, cx);
                }
                view.record_history(cx);
                view.remember_session(cx);
                cx.notify();
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::Workspace;
    use gpui_kit::{AppContext, TestAppContext, WindowOptions};
    use superfile_core::session::{SessionTab, WorkspaceSession};

    #[gpui_kit::test]
    fn restores_tabs_before_new_finder_files_and_keeps_missing_files_visible(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let text = dir.path().join("note.txt");
        let markdown = dir.path().join("note.md");
        let json = dir.path().join("data.json");
        let missing = dir.path().join("removed.txt");
        let incoming = dir.path().join("incoming.txt");
        for (path, data) in [
            (&text, "note"),
            (&markdown, "# Title"),
            (&json, "{ \"key\": 1 }"),
            (&incoming, "new file"),
        ] {
            std::fs::write(path, data).unwrap();
        }
        cx.update(gpui_kit::init);
        cx.update(|cx| crate::app::remote::init(Default::default(), cx));
        let (window, view) = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Workspace::new(None, window, cx))
            })
            .unwrap()
        });
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |view, cx| {
                view.restore_update_session(
                    WorkspaceSession {
                        roots: Vec::new(),
                        tabs: [&text, &markdown, &json, &missing]
                            .into_iter()
                            .map(|path| SessionTab::File {
                                position: None,
                                path: path.clone(),
                                preview: path == &json,
                            })
                            .collect(),
                        active: Some(1),
                        ..Default::default()
                    },
                    window,
                    cx,
                );
                view.open_system_file(incoming.clone(), window, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let view = view.read(cx);
            assert_eq!(
                view.readers().map(|r| &r.document.path).collect::<Vec<_>>(),
                vec![&incoming, &text, &markdown, &json, &missing]
            );
            assert_eq!(view.active, Some(0));
            assert_eq!(
                view.tabs[2].as_reader().unwrap().mode(),
                superfile_core::ReaderMode::Source
            );
            assert_eq!(
                view.tabs[3].as_reader().unwrap().mode(),
                superfile_core::ReaderMode::Source
            );
            assert!(view.tabs[4].as_reader().unwrap().is_unavailable());
            assert!(!view.loading);
        });
    }
}
