use super::*;

impl Reader {
    pub fn untitled(directory: PathBuf, window: &mut Window, cx: &mut App) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let number = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = format!("{}-{number}", superfile_services::locale::tr("Untitled"));
        let mut reader = Self::new(
            Document {
                format: Default::default(),
                path: PathBuf::from("/__superfile_untitled__").join(&name),
                kind: DocumentKind::Text,
                text: String::new(),
            },
            window,
            cx,
        );
        reader.title = name.into();
        reader.document.draft_directory = Some(directory);
        reader.document.recovery_key = Some(format!(
            "{}-{}-{number}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
            std::process::id()
        ));
        reader
    }
    pub fn restore_draft_text(&mut self, text: String, window: &mut Window, cx: &mut App) {
        if let Renderer::Source(source) = &mut self.renderer {
            source
                .edit
                .editor()
                .update(cx, |editor, cx| editor.set_value(text.clone(), window, cx));
            source.mark_saved(String::new(), cx);
            let text = source.edit.editor().read(cx).text().clone();
            source.minimap.update(cx, |map, cx| map.set_text(&text, cx));
        }
    }
    pub(crate) fn sync_formatted_text(
        &self,
        input: String,
        output: Option<String>,
        window: &mut Window,
        cx: &mut App,
    ) -> String {
        let Some(output) = output else { return input };
        if input != output
            && let Some(editor) = self.editor()
            && editor.read(cx).text() == input.as_str()
        {
            editor.update(cx, |editor, cx| {
                editor.replace_all(output.clone(), window, cx)
            });
        }
        output
    }

    pub fn apply_text_format(
        &mut self,
        format: superfile_core::text_format::TextFormat,
        cx: &mut App,
    ) {
        self.document.text_format = format;
        if let Some(editor) = self.editor() {
            let tab = gpui_kit::component::input::TabSize {
                tab_size: format.rules.tab_width.unwrap_or(2),
                hard_tabs: format.rules.hard_tabs.unwrap_or(false),
            };
            editor.update(cx, |editor, cx| editor.set_tab_size(tab, cx));
        }
    }
    pub fn bind_saved_draft(
        &mut self,
        path: PathBuf,
        saved: String,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.title = path.display().to_string().into();
        self.document.path = path.clone();
        self.document.draft_directory = None;
        self.document.text_mode = None;
        self.rebind_text(&path, window, cx);
        self.mark_saved(saved, cx);
    }

    pub(crate) fn set_text_mode(
        &mut self,
        extension: Option<&'static str>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.source().is_none() {
            return;
        }
        let mut path = if let Some(directory) = &self.document.draft_directory {
            // Use the intended directory for relative links, never the synthetic tab ID.
            let name = std::path::Path::new(self.title.as_ref())
                .file_name()
                .unwrap_or_default();
            let path = directory.join(name);
            if path.is_absolute() {
                path
            } else if let Ok(home) = superfile_services::platform::home() {
                home.join(name)
            } else {
                return;
            }
        } else if let Some(session) = &self.document.remote {
            let Ok(path) = session.cache_path(&self.document.path) else {
                return;
            };
            path
        } else {
            self.document.path.clone()
        };
        if let Some(extension) = extension {
            if self.document.draft_directory.is_none() {
                // Named config files can have a dialect that overrides their extension.
                path.set_file_name("document");
            } else if path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.ends_with(".vega") || s.ends_with(".openapi"))
                && path.extension().is_some_and(|s| s == "json")
            {
                path.set_extension("");
            }
            path.set_extension(extension);
            if self.document.draft_directory.is_some() {
                self.title = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
                    .into();
            }
        }
        self.document.text_mode = extension;
        self.rebind_text(&path, window, cx);
        self.document.advance_revision();
    }

    fn rebind_text(&mut self, path: &std::path::Path, window: &mut Window, cx: &mut App) {
        if let Some(editor) = self.editor() {
            let language = source::language(path);
            editor.update(cx, |editor, cx| {
                if lexical::supports(language) {
                    editor.set_highlighter_factory(
                        std::rc::Rc::new(|name| Some(Box::new(lexical::Lexical::new(name)))),
                        cx,
                    );
                }
                editor.set_highlighter(language, cx);
            });
        }
        self.bind_text_views(path, DocumentKind::from_path(path), window, cx);
        if path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().ends_with(".openapi.json"))
        {
            self.projection = Some(Projection::openapi(path.to_owned(), cx));
        }
        self.set_preview(false, cx);
    }
    pub fn editor(&self) -> Option<Entity<gpui_kit::component::input::EditorState>> {
        self.document
            .edit
            .as_ref()
            .map(|edit| edit.editor().clone())
    }
    pub(crate) fn set_user_readonly(
        &mut self,
        readonly: bool,
        workspace_locked: bool,
        cx: &mut App,
    ) {
        self.document.user_readonly = readonly;
        self.set_editing_locked(workspace_locked, cx);
    }
    pub fn set_editing_locked(&mut self, locked: bool, cx: &mut App) {
        let locked = locked
            || self.document.temporary
            || self.document.source_missing
            || self.document.path_reload
            || self.document.user_readonly
            || (self.document.remote.is_some()
                && (!self.document.remote_editing
                    || self.source().is_none()
                    || self.document.snapshot.saved_text().is_none()));
        if let Some(edit) = &self.document.edit {
            edit.set_locked(locked, cx);
        }
        if let Renderer::Surface(view) = &self.renderer {
            view.set_write_locked(locked || self.document.remote.is_some(), cx);
        }
    }
    pub(crate) fn set_remote(
        &mut self,
        session: superfile_services::remote::Session,
        path: std::path::PathBuf,
        workspace_locked: bool,
        cx: &mut App,
    ) {
        self.document.remote_version = session.loaded_version(&path);
        self.document.path = path;
        self.document.remote = Some(session);
        self.set_user_readonly(!self.document.remote_editing, workspace_locked, cx);
    }
    pub fn is_dirty(&self) -> bool {
        self.has_pending_input()
            || self
                .document
                .edit
                .as_ref()
                .is_some_and(|edit| edit.is_dirty())
    }
    pub fn page_save_request(&self, cx: &mut App) -> Option<superfile_services::paged::PageEdit> {
        if let Renderer::Paged { view, .. } = &self.renderer {
            view.update(cx, |page, _| page.save_request())
        } else {
            None
        }
    }
    pub fn page_saved(
        &mut self,
        text: String,
        saved: superfile_services::paged::PageSaved,
        cx: &mut App,
    ) {
        if let Renderer::Paged { view, .. } = &self.renderer {
            self.document
                .mark_saved(ContentSnapshot::Fingerprint(format!(
                    "paged:{}:{:?}",
                    saved.total, saved.modified
                )));
            view.update(cx, |page, cx| page.saved(text, saved, cx));
            if let Renderer::Paged {
                html: Some((browser, _)),
                ..
            } = &self.renderer
            {
                browser.update(cx, |browser, cx| browser.reload_html_file(cx));
            }
        }
    }
    pub fn finish_page_save(&self) {
        if let Renderer::Paged { saving, .. } = &self.renderer {
            saving.set(false);
        }
    }
    pub fn mark_saved(&mut self, text: String, cx: &App) {
        self.document.mark_saved(ContentSnapshot::Formatted(
            text.clone().into(),
            self.document.text_format,
        ));
        if let Some(edit) = &self.document.edit {
            edit.mark_saved(text, cx);
        }
    }
}

#[cfg(test)]
mod editing_tests {
    use super::SourceReader;
    use super::{Reader, Renderer, json_format};
    use gpui_kit::ScrollHandle;
    use gpui_kit::{
        App, AppContext, Context, Entity, Focusable, IntoElement, Render, TestAppContext, Window,
        px, size, test::TestWindowExt,
    };
    use superfile_core::{Document, DocumentKind};

    struct Fixture(Reader);
    impl Render for Fixture {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.render(std::sync::Arc::new(|_, _, _, _| {}), cx)
        }
    }
    fn open(
        cx: &mut TestAppContext,
        build: impl FnOnce(&mut Window, &mut App) -> Reader,
    ) -> (gpui_kit::AnyWindowHandle, Entity<Fixture>) {
        cx.update(gpui_kit::init);
        crate::test_support::window(cx, Some(size(px(900.), px(600.))), |window, cx| {
            cx.new(|cx| Fixture(build(window, cx)))
        })
    }
    #[gpui_kit::test]
    fn edit_tracking_outlives_its_source_view(cx: &mut TestAppContext) {
        let (handle, _) = open(cx, |window, cx| {
            Reader::untitled(std::env::temp_dir(), window, cx)
        });
        let edit = cx
            .update_window(handle, |_, window, cx| {
                let source =
                    SourceReader::new("saved", "plain", false, ScrollHandle::new(), window, cx);
                source.edit.clone()
            })
            .unwrap();
        let before = edit.revision();
        cx.update_window(handle, |_, window, cx| {
            edit.editor().update(cx, |editor, cx| {
                editor.replace_all("newer input", window, cx)
            });
        })
        .unwrap();
        cx.run_until_parked();
        assert!(edit.is_dirty());
        assert_ne!(edit.revision(), before);
        cx.update(|cx| {
            edit.mark_saved("saved", cx);
            assert!(edit.is_dirty());
            edit.mark_saved("newer input", cx);
            assert!(!edit.is_dirty());
            edit.set_locked(true, cx);
            assert!(
                !edit
                    .editor()
                    .read(cx)
                    .context_menu_capabilities()
                    .is_editable()
            );
        });
    }

    #[gpui_kit::test]
    fn first_save_retains_live_edits_and_recovery_until_latest_contents_are_saved(
        cx: &mut TestAppContext,
    ) {
        let (handle, view) = open(cx, |window, cx| {
            Reader::untitled(std::env::temp_dir(), window, cx)
        });
        let editor = cx.update(|cx| view.read(cx).0.editor().unwrap());
        cx.update_window(handle, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                editor.replace_all("saved snapshot\nnewer input", window, cx)
            });
            view.update(cx, |view, cx| {
                view.0.bind_saved_draft(
                    std::env::temp_dir().join("first-save.txt"),
                    "saved snapshot".into(),
                    window,
                    cx,
                )
            });
        })
        .unwrap();
        cx.update(|cx| {
            let reader = &view.read(cx).0;
            assert_eq!(reader.editor().unwrap().entity_id(), editor.entity_id());
            assert_eq!(
                editor.read(cx).value().as_ref(),
                "saved snapshot\nnewer input"
            );
            assert!(reader.is_dirty());
            assert!(reader.document.draft_directory.is_none());
            assert!(reader.document.recovery_key.is_some());
            assert_eq!(
                reader.document.snapshot.saved_text().as_deref(),
                Some("saved snapshot")
            );
        });
    }
    #[gpui_kit::test]
    fn draft_projections_follow_live_text_and_keep_the_same_editor(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, view) = open(cx, |window, cx| {
            let mut reader = Reader::untitled(dir.path().to_owned(), window, cx);
            reader.title = "restored.md".into();
            reader.restore_draft_text("# 标题".into(), window, cx);
            reader.set_text_mode(None, window, cx);
            reader
        });
        let editor = cx.update(|cx| view.read(cx).0.editor().unwrap());
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |view, cx| {
                let reader = &mut view.0;
                assert!(reader.can_preview() && reader.is_dirty());
                let page = reader
                    .share_source(cx)
                    .unwrap()
                    .read_bytes(&Default::default())
                    .unwrap();
                assert_eq!(page.total, "# 标题".len() as u64);
                assert!(page.source.is_generated() && page.source.binary);
                assert!(page.text.contains("23 20 e6 a0 87"));
                let original = reader.document.path.clone();
                let key = reader.document.recovery_key.clone();
                for ext in ["html", "vega.json", "csv", "tsv", "json", "txt"] {
                    reader.set_text_mode(Some(ext), window, cx);
                    assert_eq!(reader.can_preview(), ext != "txt");
                    assert_eq!(reader.is_csv(), matches!(ext, "csv" | "tsv"));
                    assert_eq!(reader.is_json(), ext == "json");
                    assert_eq!(reader.title.as_ref(), format!("restored.{ext}"));
                    assert!(reader.is_dirty());
                    assert_eq!(reader.editor().unwrap(), editor);
                    assert_eq!(reader.document.path, original);
                    assert_eq!(reader.document.recovery_key, key);
                    assert_eq!(editor.read(cx).value().as_ref(), "# 标题");
                }
                reader.set_text_mode(Some("json"), window, cx);
                editor.update(cx, |e, cx| e.replace_all(r#"{"x":1}"#, window, cx));
                let controls = reader.structured_controls.as_ref().unwrap().clone();
                controls.update(cx, |v, cx| v.format(window, cx));
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(editor.read(cx).value().contains('\n'));
            assert!(view.read(cx).0.is_dirty());
            assert!(view.read(cx).0.document.draft_directory.is_some());
        });
    }

    #[gpui_kit::test]
    fn recovered_notes_are_dirty_and_keep_their_original_content(cx: &mut TestAppContext) {
        let (_, view) = open(cx, |window, cx| {
            let mut reader = Reader::untitled(std::env::temp_dir(), window, cx);
            reader.restore_draft_text("Recovered 中文\r\ntext".into(), window, cx);
            reader
        });
        cx.update(|cx| {
            let reader = &view.read(cx).0;
            assert!(reader.is_dirty());
            assert_eq!(
                reader.editor().unwrap().read(cx).value().as_ref(),
                "Recovered 中文\r\ntext"
            );
        });
    }
    #[gpui_kit::test]
    fn source_right_click_does_not_reborrow_editor(cx: &mut TestAppContext) {
        for (name, kind) in [
            ("test.rs", DocumentKind::Text),
            ("test.md", DocumentKind::Markdown),
            ("test.html", DocumentKind::Text),
        ] {
            let (handle, view) = open(cx, |window, cx| {
                let mut reader = Reader::new(
                    Document {
                        format: Default::default(),
                        path: std::env::temp_dir().join(name),
                        kind,
                        text: "Sample text\n".into(),
                    },
                    window,
                    cx,
                );
                reader.set_preview(false, cx);
                reader
            });
            let editor = cx.update(|cx| view.read(cx).0.editor().unwrap());
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.right_click(("input", editor.entity_id()), cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
    }

    #[gpui_kit::test]
    fn markdown_preview_uses_unsaved_edits(cx: &mut TestAppContext) {
        let (handle, view) = open(cx, |window, cx| {
            let mut reader = Reader::new(
                Document {
                    format: Default::default(),
                    path: std::env::temp_dir().join("test-note.md"),
                    kind: DocumentKind::Markdown,
                    text: "# Original\n".into(),
                },
                window,
                cx,
            );
            reader.set_preview(false, cx);
            reader
        });
        let editor = cx.update(|cx| view.read(cx).0.editor().unwrap());
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(("input", editor.entity_id()), cx);
            window.press("secondary-a", cx);
            window.input("# Edited heading\n", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(cx.update(|cx| view.read(cx).0.is_dirty()));
        cx.update(|cx| view.update(cx, |v, cx| v.0.set_preview(true, cx)));
        cx.run_until_parked();
        cx.update(|cx| {
            let Renderer::Markup(markdown) = &view.read(cx).0.renderer else {
                unreachable!()
            };
            assert_eq!(
                markdown.source.edit.editor().read(cx).value().as_ref(),
                "# Edited heading\n"
            );
            assert!(
                markdown
                    .state
                    .read(cx)
                    .rendered_text()
                    .as_str()
                    .contains("Edited heading")
            );
            assert_eq!(
                view.read(cx).0.document.snapshot.saved_text().as_deref(),
                Some("# Original\n")
            );
        });
    }
    #[gpui_kit::test]
    fn byte_preview_rejects_typing_and_has_no_save_buffer(cx: &mut TestAppContext) {
        let (handle, view) = open(cx, |window, cx| {
            Reader::from_bytes(
                superfile_services::binary::BytePreview {
                    path: std::env::temp_dir().join(".DS_Store"),
                    text: "00000000  00 ff 41".into(),
                },
                window,
                cx,
            )
        });
        let editor = cx.update(|cx| view.read(cx).0.source().unwrap().edit.editor().clone());
        let original = cx.update(|cx| editor.read(cx).value());
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(("input", editor.entity_id()), cx);
            window.press("secondary-a", cx);
            window.input("must not overwrite binary bytes", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(editor.read(cx).value(), original);
            assert!(view.read(cx).0.editor().is_none());
            assert!(!view.read(cx).0.is_dirty());
        });
    }

    #[gpui_kit::test]
    fn csv_defaults_to_table_preview_and_hides_structured_controls(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let csv_path = dir.path().join("sample.csv");
        let (handle, view) = open(cx, |window, cx| {
            Reader::new(
                Document {
                    format: Default::default(),
                    path: csv_path.clone(),
                    kind: DocumentKind::Text,
                    text: "name,image\nrow1,shot.png\n".into(),
                },
                window,
                cx,
            )
        });
        cx.run_until_parked();
        cx.update(|cx| {
            let reader = &view.read(cx).0;
            assert_eq!(reader.mode(), super::ReaderMode::Preview);
            assert_eq!(
                reader
                    .projection
                    .as_ref()
                    .and_then(|projection| projection.table_format()),
                Some(superfile_services::documents::presentation::TableFormat::Csv)
            );
            assert!(reader.structured_controls.is_some());
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            view.update(cx, |view, cx| {
                let controls = view.0.structured_controls.as_ref().unwrap().clone();
                controls.update(cx, |controls, _| controls.visible = true);
                view.0.set_preview(false, cx);
                assert_eq!(view.0.mode(), super::ReaderMode::Source);
                assert!(controls.read(cx).visible);
                view.0.set_preview(true, cx);
                assert_eq!(view.0.mode(), super::ReaderMode::Preview);
                assert!(!controls.read(cx).visible);
            });
            window.render_frame(cx);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn previewable_documents_and_tables_default_to_preview(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        for (name, sample) in [
            ("sample.md", "# Title\n"),
            ("sample.html", "<h1>Title</h1>"),
            ("sample.csv", "a,b\n1,2\n"),
            ("sample.tsv", "a\tb\n1\t2\n"),
            ("sample.gpx", "<gpx><wpt lat=\"1\" lon=\"2\"/></gpx>"),
            ("sample.kml", "<kml><Document/></kml>"),
            ("sample.ipynb", "{\"cells\":[],\"metadata\":{}}"),
            ("sample.org", "* Heading\n"),
            ("sample.adoc", "= Heading\n"),
            ("sample.rst", "Heading\n=======\n"),
            ("sample.srt", "1\n00:00:00,000 --> 00:00:01,000\nhi\n"),
            (
                "sample.vtt",
                "WEBVTT\n\n00:00:00.000 --> 00:00:01.000\nhi\n",
            ),
            ("sample.d2", "a -> b"),
            ("sample.pikchr", "box \"hi\""),
            ("sample.vega.json", "{\"mark\":\"point\"}"),
        ] {
            let path = dir.path().join(name);
            let (_, view) = open(cx, |window, cx| {
                Reader::new(
                    Document {
                        format: Default::default(),
                        kind: DocumentKind::from_path(&path),
                        path: path.clone(),
                        text: sample.into(),
                    },
                    window,
                    cx,
                )
            });
            cx.update(|cx| {
                let reader = &view.read(cx).0;
                assert!(reader.can_preview(), "{name} should support preview");
                assert_eq!(
                    reader.mode(),
                    super::ReaderMode::Preview,
                    "{name} should default to preview mode"
                );
            });
        }
    }

    #[gpui_kit::test]
    fn json_formats_open_with_the_original_text(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        for (name, original) in [
            ("sample.json", "{ \"z\": 1.0, \"a\": 2 }\n"),
            ("sample.jsonc", "{// comment\n\"key\": 1,}\n"),
            ("sample.json5", "{ key: 'value', }\n"),
        ] {
            let path = dir.path().join(name);
            let (_, view) = open(cx, |window, cx| {
                Reader::new(
                    Document {
                        format: Default::default(),
                        kind: DocumentKind::from_path(&path),
                        path: path.clone(),
                        text: original.into(),
                    },
                    window,
                    cx,
                )
            });
            cx.update(|cx| {
                let reader = &view.read(cx).0;
                assert!(reader.is_json());
                assert!(reader.can_preview());
                assert_eq!(reader.mode(), super::ReaderMode::Source);
                assert_eq!(reader.editor().unwrap().read(cx).value().as_ref(), original);
            });
        }
    }

    #[gpui_kit::test]
    fn json_editor_menu_actions_open_the_graph_and_format_the_source(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.json");
        let (handle, view) = open(cx, |window, cx| {
            Reader::new(
                Document {
                    format: Default::default(),
                    kind: DocumentKind::from_path(&path),
                    path,
                    text: r#"{"z":1.00,"a":2}"#.into(),
                },
                window,
                cx,
            )
        });
        let editor = cx.update(|cx| view.read(cx).0.editor().unwrap());
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("graph-mode").is_none());
            assert!(window.try_find("format-json").is_none());
            window.right_click(("input", editor.entity_id()), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            assert!(editor.read(cx).focus_handle(cx).is_focused(window));
            window.dispatch_action(Box::new(json_format::OpenGraph), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("graph-mode").is_some());
            let controls = view.read(cx).0.structured_controls.clone().unwrap();
            controls.update(cx, |view, cx| view.toggle_graph(window, cx));
            window.render_frame(cx);
            assert!(window.try_find("graph-mode").is_none());
            window.dispatch_action(Box::new(json_format::FormatJson), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(
                editor.read(cx).value().as_ref(),
                "{ \"z\": 1.00, \"a\": 2 }\n"
            );
        });
    }
}
