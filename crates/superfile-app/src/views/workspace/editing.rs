use super::Workspace;
use gpui_kit::*;
use superfile_services::workspace::FolderSnapshot;

pub(super) enum DiscardAction {
    CloseTab(usize),
    CloseTabs(Vec<super::header::Target>),
    CloseWindow,
    CloseWorkspace,
    Quit,
}
pub(super) struct CloseRequest {
    action: DiscardAction,
    discarded: Vec<EntityId>,
}
impl Workspace {
    pub(crate) fn can_begin_quit(&self) -> bool {
        self.confirm_task.is_none() && self.close_request.is_none() && !self.picking
    }
    pub(crate) fn quit_is_approved(&self) -> bool {
        self.quit_approval == Some(self.edit_revision)
    }
    pub(crate) fn reset_quit_approval(&mut self) {
        self.quit_approval = None;
        self.quit_discards.clear();
    }
    pub(crate) fn commit_quit(&mut self, cx: &App) {
        for reader in self.readers() {
            if reader
                .editor()
                .is_some_and(|editor| self.quit_discards.contains(&editor.entity_id()))
                && let Some(key) = &reader.document.recovery_key
            {
                crate::app::recovery::remove(key, cx);
            }
        }
    }
    fn discard_recovery(&mut self, cx: &App) {
        for reader in self.readers() {
            if let Some(key) = &reader.document.recovery_key {
                crate::app::recovery::remove(key, cx);
            }
        }
        self.recovery_keys.clear();
    }
    fn cancel_close_request(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = self.workspace_window.clone() {
            cx.defer(move |cx| {
                let _ = host.update(cx, |host, cx| host.cancel_close(cx));
            });
        }
        if self
            .close_request
            .take()
            .is_some_and(|request| matches!(request.action, DiscardAction::Quit))
        {
            cx.defer(crate::app::cancel_quit);
        }
    }
    pub fn has_unsaved(&self) -> bool {
        self.readers().any(|r| r.is_dirty())
    }
    pub fn is_saving(&self) -> bool {
        self.saving.is_some() || self.editing_locked || self.readers().any(|r| r.is_persisting())
    }

    pub(super) fn cancel_save(&mut self, cx: &mut Context<Self>) {
        self.save_cancel = None;
        if let Some(id) = self.saving {
            self.save_queue.retain(|(queued, _)| *queued != id);
            if let Some((_, pending)) = self.autosave.get_mut(&id) {
                *pending = None;
            }
        }
        cx.notify();
    }
    pub(crate) fn open_document_paths(&self) -> Vec<std::path::PathBuf> {
        self.readers()
            .filter(|reader| {
                reader.document.remote.is_none() && reader.document.draft_directory.is_none()
            })
            .map(|reader| reader.document.path.clone())
            .collect()
    }
    pub(crate) fn report_recovery_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        cx.notify();
    }
    pub(crate) fn restore_draft(
        &mut self,
        draft: superfile_services::drafts::Draft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut reader = crate::views::reader::Reader::untitled(draft.directory, window, cx);
        reader.document.recovery_key = Some(draft.id);
        reader.title = draft.title.into();
        reader.set_word_wrap(self.word_wrap, window, cx);
        reader.restore_draft_text(draft.text, window, cx);
        reader.set_text_mode(None, window, cx);
        superfile_services::telemetry::track("draft_recovered", []);
        self.edit_revision = self.edit_revision.wrapping_add(1);
        self.empty_home = false;
        self.tabs.insert(0, super::Tab::document(reader));
        self.active = Some(0);
        self.observe_autosave(window, cx);
        if let Some(reader) = self.tabs[0].as_reader() {
            reader.focus_source(window, cx);
        }
        self.tab_scroll.scroll_to_item(0);
        cx.notify();
    }
    pub(super) fn checkpoint_editor(&self, id: EntityId, cx: &App) {
        if let Some(reader) = self.readers().find(|reader| {
            reader
                .editor()
                .is_some_and(|editor| editor.entity_id() == id)
        }) && let (Some(key), Some(editor)) = (&reader.document.recovery_key, reader.editor())
        {
            if !reader.is_dirty() {
                crate::app::recovery::remove(key, cx);
                return;
            }
            crate::app::recovery::checkpoint(
                superfile_services::drafts::Draft {
                    id: key.clone(),
                    title: if reader.document.draft_directory.is_some() {
                        reader.title.to_string()
                    } else {
                        reader
                            .document
                            .path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned()
                    },
                    directory: reader
                        .document
                        .draft_directory
                        .clone()
                        .or_else(|| {
                            reader
                                .document
                                .remote
                                .as_ref()
                                .and_then(|_| superfile_services::platform::home().ok())
                        })
                        .or_else(|| reader.document.path.parent().map(ToOwned::to_owned))
                        .unwrap_or_default(),
                    text: editor.read(cx).value().to_string(),
                },
                cx,
            );
        }
    }
    pub(super) fn finish_recovery(&mut self, id: EntityId, cx: &App) {
        if let Some(reader) = self.readers_mut().find(|reader| {
            reader
                .editor()
                .is_some_and(|editor| editor.entity_id() == id)
        }) && reader.document.draft_directory.is_none()
            && !reader.is_dirty()
            && let Some(key) = &reader.document.recovery_key
        {
            crate::app::recovery::remove(key, cx);
        }
    }

    pub(super) fn save_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_reader().is_some_and(|reader| {
            reader.document.remote.is_some() && !reader.document.remote_editing
        }) {
            return;
        }
        if let Some(reader) = self.active_reader() {
            superfile_services::telemetry::file_event(
                "file_save_requested",
                &reader.document.path,
                [(
                    "untitled",
                    superfile_services::telemetry::flag(reader.document.draft_directory.is_some()),
                )],
            );
        }
        if let Some(editor) = self.active_reader().and_then(|r| r.editor()) {
            self.save_editor(editor.entity_id(), window, cx);
        }
    }

    pub(super) fn observe_autosave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keys = self
            .readers()
            .filter(|reader| !reader.document.temporary)
            .filter_map(|reader| {
                Some((
                    reader.editor()?.entity_id(),
                    reader.document.recovery_key.clone()?,
                ))
            })
            .collect::<std::collections::HashMap<_, _>>();
        for (id, key) in &self.recovery_keys {
            if keys.get(id) != Some(key) {
                crate::app::recovery::remove(key, cx);
            }
        }
        self.recovery_keys = keys;
        let editors = self
            .readers()
            .filter(|reader| !reader.document.temporary)
            .filter_map(|r| r.editor())
            .collect::<Vec<_>>();
        self.telemetry_edited
            .retain(|id| editors.iter().any(|editor| editor.entity_id() == *id));
        self.autosave
            .retain(|id, _| editors.iter().any(|e| e.entity_id() == *id));
        for editor in editors {
            let id = editor.entity_id();
            self.autosave.entry(id).or_insert_with(|| {
                let subscription =
                    cx.subscribe_in(&editor, window, move |view, _, event, window, cx| {
                        if matches!(event, gpui_kit::component::input::InputEvent::Change) {
                            if view.telemetry_edited.insert(id)
                                && let Some(reader) = view.readers().find(|reader| {
                                    reader
                                        .editor()
                                        .is_some_and(|editor| editor.entity_id() == id)
                                })
                            {
                                superfile_services::telemetry::file_event(
                                    "editing_started",
                                    &reader.document.path,
                                    [(
                                        "untitled",
                                        superfile_services::telemetry::flag(
                                            reader.document.draft_directory.is_some(),
                                        ),
                                    )],
                                );
                            }
                            view.edit_revision = view.edit_revision.wrapping_add(1);
                            if let Some(request) = &mut view.close_request {
                                request.discarded.retain(|discarded| *discarded != id);
                            }
                            view.checkpoint_editor(id, cx);
                            view.schedule_autosave(id, window, cx);
                        }
                    });
                (subscription, None)
            });
        }
    }

    fn can_autosave(&self, id: EntityId) -> bool {
        self.readers().any(|reader| {
            reader.is_dirty()
                && !reader.document.user_readonly
                && !reader.document.temporary
                && !reader.document.source_missing
                && !reader.document.path_reload
                && reader.document.remote.is_none()
                && reader.document.draft_directory.is_none()
                && !reader.document.merge_pending
                && reader
                    .editor()
                    .is_some_and(|editor| editor.entity_id() == id)
        })
    }

    fn schedule_autosave(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(delay) = crate::app::file_policy::current(cx).save_mode.delay() else {
            return;
        };
        if !self.can_autosave(id) {
            return;
        }
        self.save_queue
            .retain(|(queued, automatic)| *queued != id || !automatic);
        let revision = crate::app::file_policy::save_revision(cx);
        if let Some((_, pending)) = self.autosave.get_mut(&id) {
            *pending = Some(cx.spawn_in(window, async move |view, cx| {
                cx.background_executor().timer(delay).await;
                let _ = view.update_in(cx, |view, window, cx| {
                    if crate::app::file_policy::save_revision(cx) == revision
                        && view.can_autosave(id)
                    {
                        view.enqueue_save(id, true);
                        view.resume_queued_saves(window, cx);
                    }
                });
            }));
        }
    }

    pub(super) fn reschedule_autosaves(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_queue.retain(|(_, automatic)| !automatic);
        for (_, pending) in self.autosave.values_mut() {
            *pending = None;
        }
        let editors: Vec<_> = self.autosave.keys().copied().collect();
        for id in editors {
            self.schedule_autosave(id, window, cx);
        }
    }

    fn enqueue_save(&mut self, id: EntityId, automatic: bool) {
        if let Some((_, queued_automatic)) =
            self.save_queue.iter_mut().find(|(queued, _)| *queued == id)
        {
            *queued_automatic &= automatic;
        } else {
            self.save_queue.push_back((id, automatic));
        }
    }

    pub(super) fn resume_queued_saves(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while !self.editing_locked && self.saving.is_none() {
            let Some((next, automatic)) = self.save_queue.pop_front() else {
                break;
            };
            if !automatic
                || (crate::app::file_policy::current(cx)
                    .save_mode
                    .delay()
                    .is_some()
                    && self.can_autosave(next))
            {
                self.save_editor(next, window, cx);
            }
        }
    }

    pub(super) fn save_editor(
        &mut self,
        id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.write_editor(id, None, window, cx)
    }

    pub(super) fn write_editor(
        &mut self,
        id: EntityId,
        encoding: Option<superfile_core::text_format::Encoding>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing_locked || self.saving.is_some() {
            if encoding.is_none() {
                self.enqueue_save(id, false);
            }
            return;
        }
        let Some(reader) = self.readers().find(|r| {
            (r.is_dirty() || r.document.draft_directory.is_some() || encoding.is_some())
                && r.editor().is_some_and(|e| e.entity_id() == id)
        }) else {
            return;
        };
        if reader.document.draft_directory.is_some() {
            self.save_draft(id, encoding, window, cx);
            return;
        }
        let editor = reader.editor().unwrap();
        let path = reader.document.path.clone();
        let remote = reader.document.remote.clone();
        if reader.document.temporary
            || reader.document.source_missing
            || reader.document.path_reload
            || reader.document.user_readonly
            || (remote.is_some() && !reader.document.remote_editing)
        {
            return;
        }
        let remote_version = reader.document.remote_version.clone();
        let expected = reader.document.snapshot.saved_text();
        let format = reader.document.text_format;
        let output_encoding = encoding
            .or(reader.document.encoding_override)
            .or(format.rules.encoding)
            .unwrap_or(format.encoding);
        let page = reader.page_save_request(cx);
        let text = editor.read(cx).value().to_string();
        self.saving = Some(id);
        self.error = None;
        // A pre-save read must not arrive later and replace the just-saved buffer.
        self.refresh_task = None;
        let (cancel, guard) = superfile_services::work::Cancellation::task();
        self.save_cancel = Some(guard);
        let work = cx.background_executor().spawn(async move {
            let _scope = superfile_services::diagnostics::FileScope::enter(&path, "save");
            log::info!("save begin file={}", path.display());
            let started = std::time::Instant::now();
            let mut saved = None;
            let mut published_version = None;
            let result = if let Some(page) = page {
                superfile_services::paged::save_page_cancellable(&page, &text, &cancel).map(Some)
            } else if let Some(expected) = expected {
                let output = superfile_services::files::text_format::prepare_text(&text, format);
                let result = if let Some(remote) = remote {
                    (|| -> anyhow::Result<()> {
                        let version = remote_version
                            .as_ref()
                            .ok_or_else(|| anyhow::anyhow!("Remote file has no opened version"))?;
                        let previous = superfile_services::files::text_format::encode(
                            &expected,
                            format.encoding,
                        )?;
                        let next = superfile_services::files::text_format::encode(
                            &output,
                            output_encoding,
                        )?;
                        published_version =
                            Some(remote.save_text(&path, version, &previous, &next, &cancel)?);
                        Ok(())
                    })()
                } else {
                    superfile_services::files::save_encoded(
                        &path,
                        &expected,
                        &output,
                        format.encoding,
                        output_encoding,
                        &cancel,
                    )
                };
                if output != text {
                    saved = Some(output);
                }
                result.map(|()| None)
            } else {
                Err(anyhow::anyhow!(
                    "Editable document has no saved text snapshot"
                ))
            };
            superfile_services::telemetry::result("file_save", Some(&path), started, &result);
            match &result {
                Ok(_) => log::info!("save complete file={}", path.display()),
                Err(error) => log::error!("save failed file={} error={error:#}", path.display()),
            }
            (text, saved, published_version, result)
        });
        self.save_task = Some(cx.spawn_in(window, async move |view, cx| {
            let (text, saved, published_version, result) = work.await;
            let _ = view.update_in(cx, |v, window, cx| {
                let cancelled = v.save_cancel.take().is_none();
                v.saving = None;
                match result {
                    Ok(page) => {
                        if let Some(reader) = v
                            .readers_mut()
                            .find(|r| r.editor().is_some_and(|s| s.entity_id() == id))
                        {
                            if let Some(page) = page {
                                reader.page_saved(text, page, cx);
                            } else {
                                let saved = reader.sync_formatted_text(text, saved, window, cx);
                                if let Some(version) = published_version { reader.document.remote_version = Some(version); }
                                reader.document.merge_pending = false;
                                reader.document.text_format.encoding = output_encoding;
                                reader.document.text_format.detect_lines(&saved);
                                reader.document.encoding_override = encoding.or(reader.document.encoding_override);
                                reader.mark_saved(saved, cx);
                            }
                        }
                        v.finish_recovery(id, cx);
                        v.observe_autosave(window, cx);
                        if !cancelled { v.schedule_autosave(id, window, cx); }
                        if !superfile_services::remote::is_remote_id(&v.recent_id) {v.refresh(window, cx);}
                    }
                    Err(error) => {
                        v.cancel_close_request(cx);
                        if let Some(reader) = v
                            .readers()
                            .find(|r| r.editor().is_some_and(|e| e.entity_id() == id))
                        {
                            reader.finish_page_save();
                        }
                        if !cancelled {
                            let hint = if superfile_services::remote::is_remote_id(&v.recent_id) {
                                superfile_services::locale::tr("Use Save a Copy to keep your remote edits locally.")
                            } else if error.is::<superfile_services::files::SaveConflict>() {
                                superfile_services::locale::tr("Use Save As or compare with the disk version in Text file actions.")
                            } else { String::new() };
                            v.error = Some(format!("{}: {error:#} {hint}", superfile_services::locale::tr("Save failed")).into());
                        }
                    }
                }
                v.resume_queued_saves(window, cx);
                v.continue_close(window, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn save_draft(
        &mut self,
        id: EntityId,
        encoding: Option<superfile_core::text_format::Encoding>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.picking || crate::app::updates::busy(cx) {
            self.cancel_close_request(cx);
            return;
        }
        let Some(reader) = self.readers().find(|reader| {
            reader
                .editor()
                .is_some_and(|editor| editor.entity_id() == id)
        }) else {
            return;
        };
        let directory = reader
            .document
            .draft_directory
            .clone()
            .or_else(|| reader.document.path.parent().map(ToOwned::to_owned))
            .unwrap_or_default();
        let format = reader.document.text_format;
        let local_open = self.open_document_paths();
        let title = if reader.document.draft_directory.is_none() {
            reader
                .document
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        } else {
            reader.title.to_string()
        };
        let name = if reader.document.draft_directory.is_none()
            || std::path::Path::new(&title).extension().is_some()
        {
            title
        } else {
            format!("{title}.txt")
        };
        superfile_services::telemetry::track("save_dialog_opened", []);
        let selection = cx.prompt_for_new_path(&directory, Some(&name));
        self.picking = true;
        self.saving = Some(id);
        self.refresh_task = None;
        let (cancel, guard) = superfile_services::work::Cancellation::task();
        self.save_cancel = Some(guard);
        self.save_task = Some(cx.spawn_in(window, async move |view, cx| {
            let mut selection = selection;
            let result = loop {
                let selected = selection.await;
                match selected {
                    Ok(Ok(Some(path))) => {
                        if !superfile_services::files::is_text_save_path(&path) {
                            superfile_services::telemetry::file_event("save_format_rejected", &path, []);
                            let response = view.update_in(cx, |_, window, cx| crate::views::prompt::open(window,
                                PromptLevel::Info,
                                &superfile_services::locale::tr("Choose a text filename"),
                                Some(&superfile_services::locale::tr("This note contains plain text. Use .txt, .md or a source-code extension; changing its name does not create a Word document, PDF or image.")),
                                &[superfile_services::locale::tr("Choose Another Name").as_str(), superfile_services::locale::tr("Cancel").as_str()], cx)).ok();
                            if let Some(response) = response && response.await == Ok(0) {
                                let proposed = path.with_extension("txt");
                                let next = view.update(cx, |_, cx| cx.prompt_for_new_path(
                                    proposed.parent().unwrap_or(std::path::Path::new("/")), proposed.file_name().and_then(|name| name.to_str())));
                                if let Ok(next) = next { selection = next; continue; }
                            }
                            break None;
                        }
                        let mut open = cx.update(|_, cx| crate::app::open_document_paths(cx)).unwrap_or_default();
                        open.extend(local_open.iter().cloned());
                        let preparation = cancel.clone();
                        let destination = cx.background_executor().spawn(async move {
                            let result = superfile_services::files::prepare_draft_destination(&path, &open, &preparation);
                            if let Err(error) = &result { superfile_services::telemetry::operation_failed("prepare_save_destination", Some(&path), error); }
                            result
                        }).await;
                        let destination = match destination { Ok(destination) => destination, Err(error) => break Some(Err(error)) };
                        let text = view.update(cx, |view, cx| {
                            view.save_cancel.as_ref()?;
                            view.readers().find_map(|reader| reader.editor().filter(|editor| editor.entity_id() == id))
                                .map(|editor| editor.read(cx).value().to_string())
                        }).ok().flatten();
                        if let Some(text) = text {
                            let result = cx.background_executor().spawn(async move {
                                let started = std::time::Instant::now();
                                let mut format = superfile_services::files::destination_format(&destination, format);
                                format.encoding = encoding.or(format.rules.encoding).unwrap_or(format.encoding);
                                let saved = superfile_services::files::text_format::prepare_text(&text, format);
                                format.detect_lines(&saved);
                                let result = superfile_services::files::save_new_encoded(&destination, &saved, format.encoding, &cancel);
                                superfile_services::telemetry::result("draft_save", None, started, &result);
                                let path = result?;
                                Ok::<_, anyhow::Error>((path, text, saved, format))
                            }).await;
                            break Some(result);
                        }
                        break None;
                    }
                    Ok(Ok(None)) => { superfile_services::telemetry::track("save_dialog_cancelled", []); break None; },
                    other => break Some(Err(anyhow::anyhow!("Cannot choose save location: {other:?}"))),
                }
            };
            let _ = view.update_in(cx, |view, window, cx| {
                view.picking = false;
                view.saving = None;
                view.save_cancel = None;
                match result {
                    Some(Ok((path, text, saved, format))) => {
                        let word_wrap = view.word_wrap;
                        let target = view.readers_mut().find(|reader| {
                            reader
                                .editor()
                                .is_some_and(|editor| editor.entity_id() == id)
                        });
                        if let Some(reader) = target {
                            let old = super::header::Target::from_reader(reader);
                            let text = reader.sync_formatted_text(text, Some(saved), window, cx);
                            reader.document.text_format = format;
                            reader.document.encoding_override = encoding.or_else(|| {
                                use superfile_core::text_format::Encoding;
                                matches!(format.encoding, Encoding::Gbk | Encoding::Latin1 | Encoding::Utf16LePlain | Encoding::Utf16BePlain).then_some(format.encoding)
                            });
                            reader.bind_saved_draft(path, text, window, cx);
                            reader.apply_text_format(format, cx);
                            reader.set_word_wrap(word_wrap, window, cx);
                            let new = super::header::Target::from_reader(reader);
                            if let Some(CloseRequest {
                                action: DiscardAction::CloseTabs(targets),
                                ..
                            }) = &mut view.close_request
                            {
                                for target in targets {
                                    if *target == old {
                                        *target = new.clone();
                                    }
                                }
                            }
                            if view.active_reader().is_some_and(|reader| {
                                reader
                                    .editor()
                                    .is_some_and(|editor| editor.entity_id() == id)
                            }) {
                                view.reveal_active_file(cx);
                                view.record_history(cx);
                            }
                        }
                        view.finish_recovery(id, cx);
                        view.observe_autosave(window, cx);
                        view.schedule_autosave(id, window, cx);
                        view.error = None;
                        if view.root.is_none() {
                            view.watch_file_parent(window, cx);
                        }
                        view.refresh(window, cx);
                    }
                    other => {
                        view.cancel_close_request(cx);
                        // Cancel a batch of draft-save dialogs as a unit; ordinary
                        // file autosaves may continue without opening more panels.
                        let drafts = view.readers().filter(|reader| reader.document.draft_directory.is_some())
                            .filter_map(|reader| reader.editor().map(|editor| editor.entity_id()))
                            .collect::<Vec<_>>();
                        view.save_queue.retain(|(queued, _)| *queued != id && !drafts.contains(queued));
                        if let Some(Err(error)) = other {
                            view.error = Some(
                                format!("{}: {error:#}", superfile_services::locale::tr("Save failed"))
                                    .into(),
                            );
                        }
                    }
                }
                view.resume_queued_saves(window, cx);
                view.continue_close(window, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn confirm_discard(
        &mut self,
        action: DiscardAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pending_input = self.readers().any(|reader| reader.has_pending_input());
        if pending_input
            || self.is_saving()
            || matches!(action, DiscardAction::Quit)
                && crate::app::any_other_saving(cx.entity_id(), cx)
        {
            self.error = Some(if pending_input {
                superfile_services::locale::tr(
                    "Save or cancel the document field edit before closing.",
                )
                .into()
            } else {
                "A file operation is in progress. Please wait before closing or changing folders."
                    .into()
            });
            if matches!(action, DiscardAction::Quit) {
                cx.defer(crate::app::cancel_quit);
            } else if matches!(action, DiscardAction::CloseWindow) {
                self.cancel_close_request(cx);
            }
            cx.notify();
            return;
        }
        if self.confirm_task.is_some() || self.close_request.is_some() {
            return;
        }
        let action = match action {
            DiscardAction::CloseTab(index) => {
                let Some(tab) = self.tabs.get(index) else {
                    return;
                };
                DiscardAction::CloseTabs(vec![super::header::Target::from_tab(tab)])
            }
            other => other,
        };
        self.close_request = Some(CloseRequest {
            action,
            discarded: Vec::new(),
        });
        self.continue_close(window, cx);
    }

    fn continue_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving.is_some() || self.confirm_task.is_some() {
            return;
        }
        let Some(request) = &self.close_request else {
            return;
        };
        let next = self.readers().find_map(|reader| {
            let editor = reader.editor()?;
            let id = editor.entity_id();
            let selected = match &request.action {
                DiscardAction::CloseTabs(targets) => {
                    targets.contains(&super::header::Target::from_reader(reader))
                }
                _ => true,
            };
            (selected && reader.is_dirty() && !request.discarded.contains(&id))
                .then(|| (id, reader.title.clone()))
        });
        let Some((id, title)) = next else {
            let request = self.close_request.take().unwrap();
            if matches!(request.action, DiscardAction::CloseWindow)
                && self.workspace_window.is_some()
            {
                self.quit_discards = request.discarded.clone();
            }
            if matches!(request.action, DiscardAction::Quit) {
                self.quit_approval = Some(self.edit_revision);
                self.quit_discards = request.discarded;
                cx.defer(crate::app::continue_quit);
                return;
            }
            self.apply_discard_action(request.action, window, cx);
            return;
        };
        let prompt = superfile_services::locale::tr("Save changes before closing?");
        let response = crate::views::prompt::before_closing(
            window,
            PromptLevel::Warning,
            &prompt,
            Some(&title),
            &[
                superfile_services::locale::tr("Save").as_str(),
                superfile_services::locale::tr("Don't Save").as_str(),
                superfile_services::locale::tr("Cancel").as_str(),
            ],
            cx,
        );
        self.confirm_task = Some(cx.spawn_in(window, async move |view, cx| {
            let response = response.await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.confirm_task = None;
                superfile_services::telemetry::track(
                    "close_decision",
                    [(
                        "decision",
                        superfile_services::telemetry::text(match response {
                            Ok(0) => "save",
                            Ok(1) => "discard",
                            _ => "cancel",
                        }),
                    )],
                );
                match response {
                    Ok(0) => {
                        view.save_editor(id, window, cx);
                        if view.saving.is_none() {
                            view.continue_close(window, cx);
                        }
                    }
                    Ok(1) => {
                        if let Some(request) = &mut view.close_request {
                            request.discarded.push(id);
                        }
                        view.continue_close(window, cx);
                    }
                    _ => view.cancel_close_request(cx),
                }
                cx.notify();
            });
        }));
    }

    fn apply_discard_action(
        &mut self,
        action: DiscardAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            DiscardAction::CloseTab(index) => self.close_tab_unchecked(index, window, cx),
            DiscardAction::CloseTabs(targets) => self.close_tabs_unchecked(targets, window, cx),
            DiscardAction::CloseWorkspace => {
                self.remember_session(cx);
                self.discard_recovery(cx);
                if let Some(host) = self.workspace_window.clone() {
                    let id = self.recent_id.clone();
                    window.defer(cx, move |window, cx| {
                        let _ = host.update(cx, |host, cx| host.remove_workspace(&id, window, cx));
                    });
                }
            }
            DiscardAction::CloseWindow => {
                self.remember_session(cx);
                if let Some(host) = self.workspace_window.clone() {
                    self.quit_approval = Some(self.edit_revision);
                    window.defer(cx, move |window, cx| {
                        let _ = host.update(cx, |host, cx| host.request_close(window, cx));
                    });
                } else {
                    self.discard_recovery(cx);
                    window.remove_window();
                }
            }
            DiscardAction::Quit => cx.defer(crate::app::continue_quit),
        }
    }
    pub fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_discard(DiscardAction::Quit, window, cx);
    }
    pub(super) fn request_close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if crate::app::updates::intercept_last_window_close(cx) {
            return;
        }
        if let Some(host) = self.workspace_window.clone() {
            window.defer(cx, move |window, cx| {
                let _ = host.update(cx, |host, cx| host.request_close(window, cx));
            });
            return;
        }
        if self.has_unsaved() || self.is_saving() {
            self.confirm_discard(DiscardAction::CloseWindow, window, cx);
        } else {
            window.remove_window();
        }
    }
    pub(crate) fn confirm_workspace_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_discard(DiscardAction::CloseWorkspace, window, cx);
    }
    pub(crate) fn confirm_workspace_window_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirm_discard(DiscardAction::CloseWindow, window, cx);
    }
    pub(super) fn receive_folder(
        &mut self,
        folder: FolderSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.empty_home = false;
        if !self.roots.contains(&folder.root) {
            self.add_folder(folder, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Workspace;
    use gpui_kit::{AppContext, TestAppContext, px, size, test::TestWindowExt};

    #[gpui_kit::test]
    fn close_draft_buttons_act_immediately_and_cancel_keeps_edits(cx: &mut TestAppContext) {
        use gpui_kit::component::WindowExt;
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            crate::app::remote::init(Default::default(), cx);
        });
        let (handle, view) = crate::test_support::window(cx, None, |window, cx| {
            cx.new(|cx| Workspace::new(None, window, cx))
        });
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| {
                v.choose_new_file_in(dir.path().into(), window, cx)
            });
            window.render_frame(cx);
            window.input("unsaved draft", cx);
        })
        .unwrap();
        cx.run_until_parked();

        let choose = |cx: &mut TestAppContext, index: usize| {
            cx.update_window(handle, |_, window, cx| {
                view.update(cx, |v, cx| v.close_tab(0, window, cx));
                window.click(("prompt-choice", index), cx);
                assert!(!window.has_active_dialog(cx));
            })
            .unwrap();
            cx.run_until_parked();
        };
        choose(cx, 2); // Cancel
        assert!(cx.update(|cx| view.read(cx).has_unsaved()));
        choose(cx, 0); // Save, then cancel the file picker
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(|_| None);
        cx.run_until_parked();
        cx.update(|cx| {
            let reader = view.read(cx).active_reader().unwrap();
            assert!(reader.is_dirty());
            assert_eq!(
                reader.editor().unwrap().read(cx).value().as_ref(),
                "unsaved draft"
            );
        });
        choose(cx, 1); // Don't Save
        assert!(cx.update(|cx| view.read(cx).readers().next().is_none()));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[gpui_kit::test]
    fn autosave_mode_changes_rearm_open_dirty_editors(cx: &mut TestAppContext) {
        use crate::app::file_policy::{init, set_test_save_mode};
        use std::time::Duration;
        use superfile_services::preferences::{FilePolicy, SaveMode};
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.txt");
        let second = dir.path().join("second.txt");
        for path in [&first, &second] {
            std::fs::write(path, "on disk").unwrap();
        }
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::app::remote::init(Default::default(), cx);
            init(
                FilePolicy {
                    save_mode: SaveMode::After5s,
                    ..Default::default()
                },
                cx,
            );
        });
        let (handle, work) = crate::test_support::window(cx, None, |w, cx| {
            cx.new(|cx| Workspace::new(Some(first.clone()), w, cx))
        });
        cx.run_until_parked();
        cx.update_window(handle, |_, w, cx| {
            work.update(cx, |ws, cx| ws.open_path(second.clone(), w, cx))
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, w, cx| {
            let editors = work
                .read(cx)
                .readers()
                .filter_map(|r| r.editor())
                .collect::<Vec<_>>();
            assert_eq!(editors.len(), 2);
            for editor in editors {
                editor.update(cx, |editor, cx| editor.replace_all("pending edits", w, cx));
            }
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| set_test_save_mode(SaveMode::After2s, cx));
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "on disk");
        cx.update(|cx| set_test_save_mode(SaveMode::Manual, cx));
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(10));
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "on disk");
        cx.update(|cx| set_test_save_mode(SaveMode::After800ms, cx));
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        for path in [&first, &second] {
            assert_eq!(std::fs::read_to_string(path).unwrap(), "pending edits");
        }
        assert!(cx.update(|cx| !work.read(cx).has_unsaved()));
    }

    #[gpui_kit::test]
    fn readonly_open_requires_explicit_edit_and_manual_save(cx: &mut TestAppContext) {
        use superfile_services::preferences::{DefaultView, FilePolicy, SaveMode};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("manual.md");
        std::fs::write(&path, "- [ ] task\n").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::app::remote::init(Default::default(), cx);
            crate::app::file_policy::init(
                FilePolicy {
                    save_mode: SaveMode::Manual,
                    open_readonly: true,
                    markdown: DefaultView::Source,
                    ..Default::default()
                },
                cx,
            );
        });
        let (handle, work) = crate::test_support::window(cx, None, |w, cx| {
            cx.new(|cx| Workspace::new(Some(path.clone()), w, cx))
        });
        cx.run_until_parked();
        let editor = cx.update(|cx| {
            let reader = work.read(cx).active_reader().unwrap();
            assert_eq!(reader.mode(), superfile_core::ReaderMode::Source);
            let editor = reader.editor().unwrap();
            assert!(!editor.read(cx).context_menu_capabilities().is_editable());
            editor
        });
        cx.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            w.dispatch_action(Box::new(crate::app::actions::EditDocument), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, w, cx| {
            assert!(editor.read(cx).context_menu_capabilities().is_editable());
            editor.update(cx, |s, cx| s.replace_all("- [x] task\n", w, cx));
        })
        .unwrap();
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(6));
        cx.run_until_parked();
        assert!(cx.update(|cx| work.read(cx).has_unsaved()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "- [ ] task\n");
        cx.update_window(handle, |_, w, cx| {
            work.update(cx, |ws, cx| ws.save_active(w, cx))
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "- [x] task\n");
    }

    #[gpui_kit::test]
    fn editing_save_refresh_and_close_keep_the_draft_safe(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, "original\n").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::app::remote::init(Default::default(), cx);
            cx.bind_keys([crate::app::shortcuts::binding(
                cx,
                "secondary-s",
                crate::app::actions::SaveFile,
                None,
            )]);
        });
        let (handle, view) =
            crate::test_support::window(cx, Some(size(px(1000.), px(700.))), |window, cx| {
                cx.new(|cx| Workspace::new(Some(path.clone()), window, cx))
            });
        cx.run_until_parked();
        let editor = cx.update(|cx| view.read(cx).active_reader().unwrap().editor().unwrap());
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(("input", editor.entity_id()), cx);
            window.press("secondary-a", cx);
            window.input("edited\n", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(cx.update(|cx| view.read(cx).has_unsaved()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "original\n");
        // Adding folders must preserve the open editor and its draft.
        let other = tempfile::tempdir().unwrap();
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| {
                for root in [dir.path(), other.path(), dir.path()] {
                    v.add_folder(
                        superfile_services::workspace::open_folder(root).unwrap(),
                        window,
                        cx,
                    );
                }
                assert_eq!(
                    v.roots,
                    [
                        dir.path().canonicalize().unwrap(),
                        other.path().canonicalize().unwrap(),
                        dir.path().canonicalize().unwrap(),
                    ]
                );
                assert_eq!(
                    v.active_reader().unwrap().editor().unwrap().entity_id(),
                    editor.entity_id()
                );
                assert!(v.has_unsaved());
            });
        })
        .unwrap();
        assert!(cx.update(|cx| {
            view.read(cx)
                .autosave
                .get(&editor.entity_id())
                .is_some_and(|(_, task)| task.is_some())
        }));
        // A debounce callback targets the edited document even after leaving its tab.
        cx.update_window(handle, |_, _, cx| {
            view.update(cx, |v, cx| {
                v.active = None;
                cx.notify();
            });
        })
        .unwrap();
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(800));
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "edited\n");
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| v.activate_tab(0, window, cx));
            window.click(("input", editor.entity_id()), cx);
            window.press("secondary-a", cx);
            window.input("manually saved\n", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.press("secondary-s", cx))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "manually saved\n");
        assert!(!cx.update(|cx| view.read(cx).has_unsaved()));
        // Undo survives Save, and is itself an unsaved edit.
        cx.update_window(handle, |_, window, cx| window.press("secondary-z", cx))
            .unwrap();
        cx.run_until_parked();
        assert!(cx.update(|cx| view.read(cx).has_unsaved()));
        std::fs::write(&path, "external\n").unwrap();
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| v.refresh(window, cx))
        })
        .unwrap();
        cx.run_until_parked();
        assert_ne!(
            cx.update(|cx| editor.read(cx).value().to_string()),
            "external\n"
        );
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| v.save_active(window, cx))
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "external\n");
        assert!(cx.update(|cx| view.read(cx).has_unsaved()));
        assert!(cx.update(|cx| view.read(cx).error.is_some()));
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| v.close_tab(0, window, cx))
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.click("close", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| view.read(cx).tabs.len()), 1);
        assert!(cx.update(|cx| view.read(cx).has_unsaved()));
    }
}
