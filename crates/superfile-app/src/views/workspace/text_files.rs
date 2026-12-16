use super::{Tab, Workspace};
use crate::views::reader::Reader;
use gpui_kit::{
    component::{
        Disableable, Sizable,
        button::{Button, ButtonVariants},
        menu::{DropdownMenu, PopupMenuItem},
    },
    *,
};
use superfile_core::text_format::Encoding;
use superfile_services::{files, locale::tr};

#[derive(Clone, Copy, PartialEq, Eq)]
enum TextAction {
    EnableEditing,
    SaveRemote,
    SaveAs,
    CompareOpen,
    Mode(Option<&'static str>),
    Compare,
    Reload,
    Merge,
    Reopen(Encoding),
    Save(Encoding),
}

const TEXT_MODES: &[(&str, &str)] = &[
    ("Plain Text", "txt"),
    ("Markdown", "md"),
    ("HTML", "html"),
    ("JSON", "json"),
    ("JSONC", "jsonc"),
    ("JSON5", "json5"),
    ("JSON Lines", "jsonl"),
    ("CSV", "csv"),
    ("TSV", "tsv"),
    ("YAML", "yaml"),
    ("TOML", "toml"),
    ("XML", "xml"),
    ("OpenAPI", "openapi.json"),
    ("Jupyter", "ipynb"),
    ("Vega", "vega.json"),
    ("AsciiDoc", "adoc"),
    ("Org", "org"),
    ("reStructuredText", "rst"),
    ("GPX", "gpx"),
    ("KML", "kml"),
    ("D2", "d2"),
    ("Pikchr", "pikchr"),
    ("SRT", "srt"),
    ("WebVTT", "vtt"),
    ("Astro", "astro"),
    ("Bash", "sh"),
    ("C", "c"),
    ("C++", "cpp"),
    ("C#", "cs"),
    ("CMake", "cmake"),
    ("CSS", "css"),
    ("EJS", "ejs"),
    ("Elixir", "ex"),
    ("ERB", "erb"),
    ("Go", "go"),
    ("GraphQL", "graphql"),
    ("INI", "ini"),
    ("Java", "java"),
    ("JavaScript", "js"),
    ("Jinja", "jinja"),
    ("Kotlin", "kt"),
    ("Lua", "lua"),
    ("Make", "mk"),
    ("Nix", "nix"),
    ("PHP", "php"),
    ("Protobuf", "proto"),
    ("Python", "py"),
    ("Ruby", "rb"),
    ("Rust", "rs"),
    ("Scala", "scala"),
    ("SQL", "sql"),
    ("Svelte", "svelte"),
    ("Swift", "swift"),
    ("TypeScript", "ts"),
    ("TSX", "tsx"),
    ("Zig", "zig"),
];

const ENCODINGS: &[Encoding] = &[
    Encoding::Utf8,
    Encoding::Utf8Bom,
    Encoding::Utf16Le,
    Encoding::Utf16Be,
    Encoding::Latin1,
    Encoding::Gbk,
];

impl Workspace {
    pub(super) fn save_as_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_saving() || self.picking || self.editing_locked {
            return;
        }
        if self
            .active_reader()
            .is_some_and(|reader| reader.document.remote.is_some())
        {
            self.save_active_copy(window, cx);
            return;
        }
        if let Some(reader) = self.active_reader()
            && reader.document.remote.is_none()
            && !reader.document.temporary
            && reader.document.snapshot.saved_text().is_some()
            && let Some(editor) = reader.editor()
        {
            self.save_draft(editor.entity_id(), None, window, cx);
        }
    }

    pub(super) fn text_file_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let reader = self.active_reader()?;
        let doc = &reader.document;
        let source = doc.snapshot.saved_text().is_some() && reader.editor().is_some();
        let remote = doc.remote.is_some();
        let draft = doc.draft_directory.is_some();
        if doc.temporary || !(source || !remote && reader.telemetry_kind() == "paged") {
            return None;
        }
        let editing = doc.remote_editing;
        let writable = source
            && !doc.user_readonly
            && !doc.source_missing
            && !doc.path_reload
            && (!remote || editing);
        let can_save = doc.remote.as_ref().is_none_or(|s| s.supports_atomic_save());
        let version = doc.version();
        let mode = doc.text_mode;
        let weak = cx.weak_entity();
        let label = tr(if remote {
            "Remote text file"
        } else {
            "Text file actions"
        });
        let button = Button::new(if remote {
            "remote-text-actions"
        } else {
            "text-file-actions"
        })
        .small()
        .ghost()
        .w(px(28.))
        .h(px(28.))
        .icon(gpui_kit::assets::IconName::FileText)
        .tooltip(label.clone())
        .accessibility_label(label)
        .disabled(self.is_saving() || self.picking || self.editing_locked)
        .dropdown_menu(move |mut menu, window, cx| {
            let weak = weak.clone();
            let item = move |label: String, action: TextAction| {
                let view = weak.clone();
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    let _ = view.update(cx, |view, cx| {
                        if view
                            .active_reader()
                            .is_some_and(|r| r.document.version() == version)
                        {
                            view.text_action(action, window, cx);
                        }
                    });
                })
            };
            if remote {
                menu = if editing {
                    menu.item(
                        item(tr("Save Remote File"), TextAction::SaveRemote).disabled(!can_save),
                    )
                } else {
                    menu.item(item(tr("Enable Remote Editing"), TextAction::EnableEditing))
                };
                if editing && !can_save {
                    menu =
                        menu.item(PopupMenuItem::new(tr("Atomic save unavailable")).disabled(true));
                }
                menu = menu
                    .item(item(tr("Save a Copy…"), TextAction::SaveAs))
                    .separator();
            } else if draft {
                menu = menu.item(item(tr("Save As…"), TextAction::SaveAs));
            }
            if source {
                let choose = item.clone();
                menu = menu.submenu(tr("File Type"), window, cx, move |menu, _, _| {
                    let mut menu = menu.scrollable(true);
                    if !draft {
                        menu = menu
                            .item(
                                choose(tr("Detect from filename"), TextAction::Mode(None))
                                    .checked(mode.is_none()),
                            )
                            .separator();
                    }
                    for &(label, ext) in TEXT_MODES {
                        menu = menu.item(
                            choose(
                                if ext == "txt" {
                                    tr("Plain Text")
                                } else {
                                    label.to_owned()
                                },
                                TextAction::Mode(Some(ext)),
                            )
                            .checked(mode == Some(ext)),
                        );
                    }
                    menu
                });
            }
            if !draft {
                let reopen = item.clone();
                menu = menu.submenu(
                    tr("Reopen with Encoding"),
                    window,
                    cx,
                    move |mut menu, _, _| {
                        for &encoding in ENCODINGS {
                            menu = menu.item(reopen(
                                encoding.label().into(),
                                TextAction::Reopen(encoding),
                            ));
                        }
                        menu
                    },
                );
            }
            if writable && can_save {
                let save = item.clone();
                menu = menu.submenu(
                    tr("Save with Encoding"),
                    window,
                    cx,
                    move |mut menu, _, _| {
                        for &encoding in ENCODINGS {
                            menu = menu
                                .item(save(encoding.label().into(), TextAction::Save(encoding)));
                        }
                        menu
                    },
                );
            }
            if source {
                menu = menu
                    .separator()
                    .item(item(tr("Compare open files…"), TextAction::CompareOpen));
                if !draft {
                    menu = menu
                        .item(item(
                            tr(if remote {
                                "Compare with Remote"
                            } else {
                                "Compare with Disk"
                            }),
                            TextAction::Compare,
                        ))
                        .item(item(
                            tr(if remote {
                                "Reload from Remote"
                            } else {
                                "Reload from Disk"
                            }),
                            TextAction::Reload,
                        ));
                    if writable {
                        menu = menu.item(item(
                            tr(if remote {
                                "Merge Remote Changes"
                            } else {
                                "Merge Disk Changes"
                            }),
                            TextAction::Merge,
                        ));
                    }
                }
            }
            menu
        });
        Some(
            div()
                .id(SharedString::from(format!(
                    "text-actions-{version:?}-{editing}"
                )))
                .child(button)
                .into_any_element(),
        )
    }

    fn text_action(&mut self, action: TextAction, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_saving()
            || self.editing_locked
            || self.picking
            || crate::app::workspace_editors_locked(cx)
        {
            return;
        }
        let Some(reader) = self.active.and_then(|i| self.tabs[i].as_reader_mut()) else {
            return;
        };
        if reader.document.temporary {
            return;
        }
        match action {
            TextAction::EnableEditing => {
                if reader.document.remote.is_some() && !self.loading {
                    reader.document.remote_editing = true;
                    reader.set_user_readonly(false, false, cx);
                    reader.set_preview(false, cx);
                    reader.focus_source(window, cx);
                    self.observe_autosave(window, cx);
                    cx.notify();
                }
                return;
            }
            TextAction::SaveRemote => return self.save_active(window, cx),
            TextAction::SaveAs => return self.save_as_active(window, cx),
            TextAction::CompareOpen => return self.compare_open_files(window, cx),
            TextAction::Mode(extension) => {
                reader.set_text_mode(extension, window, cx);
                reader.focus_source(window, cx);
                if reader.document.draft_directory.is_some()
                    && let Some(editor) = reader.editor()
                {
                    self.checkpoint_editor(editor.entity_id(), cx);
                }
                cx.notify();
                return;
            }
            _ => {}
        }
        let remote = reader.document.remote.clone();
        let remote_file = remote.is_some();
        let dirty = reader.is_dirty();
        let path = reader.document.path.clone();
        let version = reader.refresh_version(cx);
        let editor = reader.editor();
        let expected = reader.document.snapshot.saved_text();
        if matches!(action, TextAction::Save(_) | TextAction::Merge)
            && (reader.document.user_readonly || expected.is_none())
        {
            return;
        }
        if let TextAction::Save(encoding) = action {
            if let Some(editor) = editor {
                self.write_editor(editor.entity_id(), Some(encoding), window, cx);
            }
            return;
        }
        if reader.document.draft_directory.is_some() {
            return;
        }
        if dirty && matches!(action, TextAction::Reopen(_)) {
            self.error =
                Some(tr("Save or discard your changes before switching encodings.").into());
            cx.notify();
            return;
        }
        let encoding = match action {
            TextAction::Reopen(encoding) => Some(encoding),
            _ => reader.document.encoding_override,
        };
        let local = editor.map(|e| e.read(cx).text().clone());
        let prompt = (dirty && action == TextAction::Reload).then(|| {
            crate::views::prompt::open(
                window,
                PromptLevel::Warning,
                &tr("Reload and discard unsaved edits?"),
                None,
                &[
                    tr("Keep Editing").as_str(),
                    tr(if remote_file {
                        "Reload from Remote"
                    } else {
                        "Reload from Disk"
                    })
                    .as_str(),
                ],
                cx,
            )
        });
        self.picking = true;
        self.refresh_task = None;
        cx.spawn_in(window, async move |view, cx| {
            let approved = match prompt {
                Some(prompt) => prompt.await == Ok(1),
                None => true,
            };
            if !approved {
                let _ = view.update(cx, |view, cx| {
                    view.picking = false;
                    cx.notify();
                });
                return;
            }
            let result = cx
                .background_executor()
                .spawn(async move {
                    let (doc, stamp) = if let Some(session) = &remote {
                        let (doc, version) =
                            session.read_text_version(&path, encoding, &Default::default())?;
                        (doc, Some(version))
                    } else {
                        (
                            files::read_with_encoding(&path, encoding, &Default::default())?,
                            None,
                        )
                    };
                    anyhow::ensure!(
                        superfile_services::documents::fits_text_editor(&doc.text),
                        "Document exceeds editor layout limits"
                    );
                    let local = local.map(|text| text.to_string());
                    let merged = if action == TextAction::Merge {
                        Some(files::merge_text(
                            expected.as_deref().unwrap_or(""),
                            local.as_deref().unwrap_or(""),
                            &doc.text,
                        )?)
                    } else {
                        None
                    };
                    Ok::<_, anyhow::Error>((doc, local, merged, stamp, remote, path))
                })
                .await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.picking = false;
                cx.notify();
                let Some(index) = view.tabs.iter().position(|tab| {
                    tab.as_reader()
                        .is_some_and(|r| r.refresh_version(cx) == version)
                }) else {
                    view.error = Some(tr("File changed while loading. Please try again.").into());
                    return;
                };
                if view.is_saving() {
                    return;
                }
                let (doc, local, merged, stamp, remote, path) = match result {
                    Ok(value) => value,
                    Err(error) => {
                        view.error = Some(format!("{error:#}").into());
                        return;
                    }
                };
                if action == TextAction::Compare {
                    crate::views::reader::show_text_comparison(
                        tr(if remote_file {
                            "Compare with Remote"
                        } else {
                            "Compare with Disk"
                        }),
                        tr("Working copy"),
                        local.unwrap_or_default(),
                        tr(if remote_file {
                            "Remote version"
                        } else {
                            "Disk version"
                        }),
                        doc.text,
                        window,
                        cx,
                    );
                    return;
                }
                let old = view.tabs[index].as_reader().unwrap();
                let mut reader = Reader::new(doc, window, cx);
                reader.inherit_view(old, window, cx);
                if let Some(session) = remote {
                    reader.set_remote(session, path.clone(), view.editing_locked, cx);
                    reader.document.remote_version = stamp;
                    reader.title = path.display().to_string().into();
                }
                reader.document.encoding_override =
                    encoding.map(|_| reader.document.text_format.encoding);
                reader.set_word_wrap(view.word_wrap, window, cx);
                reader.set_editing_locked(view.editing_locked, cx);
                if let Some((text, conflict)) = merged
                    && let Some(editor) = reader.editor()
                {
                    reader.set_preview(false, cx);
                    if editor.read(cx).text() != text.as_str() {
                        reader.document.merge_pending = true;
                        editor.update(cx, |editor, cx| editor.replace_all(text, window, cx));
                    }
                    if conflict {
                        view.error = Some(
                            tr("Resolve merge conflicts in the editor, then save manually.").into(),
                        );
                    }
                }
                view.tabs[index] = Tab::document(reader);
                view.observe_autosave(window, cx);
                if let Some(id) = view.tabs[index]
                    .as_reader()
                    .and_then(Reader::editor)
                    .map(|e| e.entity_id())
                {
                    if action == TextAction::Merge {
                        view.checkpoint_editor(id, cx);
                    } else {
                        view.finish_recovery(id, cx);
                    }
                }
                view.remember_session(cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Encoding, TextAction, Workspace, files};
    use gpui_kit::{AppContext, TestAppContext, component::WindowExt, test::TestWindowExt};

    #[gpui_kit::test]
    fn draft_menu_changes_format_without_saving_and_first_save_uses_chosen_encoding(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.json");
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::app::remote::init(Default::default(), cx);
        });
        let (handle, view) = crate::test_support::window(cx, None, |window, cx| {
            cx.new(|cx| Workspace::new(None, window, cx))
        });
        let text = r#"{"name":"草稿","items":[1,2]}"#;
        let editor = cx
            .update_window(handle, |_, window, cx| {
                view.update(cx, |v, cx| {
                    v.choose_new_file_in(dir.path().to_owned(), window, cx)
                });
                let editor = view.read(cx).active_reader().unwrap().editor().unwrap();
                editor.update(cx, |e, cx| e.replace_all(text, window, cx));
                editor
            })
            .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("text-file-actions", cx);
            window.within("popup-menu").hover(1usize, cx);
            window
                .within("submenu")
                .within("popup-menu")
                .click(3usize, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            let reader = view.read(cx).active_reader().unwrap();
            assert!(reader.is_dirty() && reader.is_json());
            assert!(reader.title.ends_with(".json"));
            assert_eq!(reader.editor().unwrap(), editor);
            assert_eq!(reader.document.draft_directory.as_deref(), Some(dir.path()));
            assert_eq!(
                reader.share_source(cx).unwrap().name.to_str(),
                Some(reader.title.as_ref())
            );
            assert!(view.read(cx).open_document_paths().is_empty());
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
            view.update(cx, |v, cx| v.active_reader().unwrap().inspect(window, cx));
            window.render_frame(cx);
            assert!(window.find("inspect-reveal").visible());
            assert!(window.find("inspect-system").visible());
            window.click("inspect-bytes", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.close_dialog(cx);
            window.render_frame(cx);
            window.click("text-file-actions", cx);
            window.within("popup-menu").hover(2usize, cx);
            window
                .within("submenu")
                .within("popup-menu")
                .click(2usize, cx);
        })
        .unwrap();
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(|_| Some(path.clone()));
        cx.run_until_parked();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            files::text_format::encode(text, Encoding::Utf16Le)
                .unwrap()
                .as_ref()
        );
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| {
                let reader = v.active_reader().unwrap();
                assert!(!reader.is_dirty() && reader.is_json());
                assert!(reader.document.draft_directory.is_none());
                assert_eq!(reader.editor().unwrap(), editor);
                let saved = reader.document.path.clone();
                v.text_action(TextAction::Mode(Some("md")), window, cx);
                let reader = v.active_reader().unwrap();
                assert!(reader.can_preview() && !reader.is_json());
                assert_eq!(reader.document.path, saved);
                v.text_action(TextAction::Mode(None), window, cx);
                let reader = v.active_reader().unwrap();
                assert!(reader.is_json() && !reader.is_dirty());
                assert_eq!(reader.document.path, saved);
                assert_eq!(editor.read(cx).value().as_ref(), text);
            });
        })
        .unwrap();
    }

    #[cfg(unix)]
    #[gpui_kit::test]
    #[ignore = "native interoperability check requires SUPERFILE_TEST_SFTP_SERVER"]
    fn native_sftp_explicit_edit_and_manual_save(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remote.txt");
        let encode = |text: &str| {
            files::text_format::encode(text, Encoding::Utf16Le)
                .unwrap()
                .into_owned()
        };
        std::fs::write(&path, encode("原始")).unwrap();
        let executable =
            std::env::var_os("SUPERFILE_TEST_SFTP_SERVER").expect("Set the test server path");
        let remote = superfile_services::remote::Session::from_native_test_server(
            std::path::Path::new(&executable),
            dir.path(),
        )
        .unwrap();
        let content = remote.read_content(&path, &Default::default()).unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::app::remote::init(Default::default(), cx);
        });
        let (handle, view) = crate::test_support::window(cx, None, |window, cx| {
            cx.new(|cx| {
                let mut workspace = Workspace::new(None, window, cx);
                let mut reader = super::Reader::from_content(content, window, cx);
                reader.set_remote(remote.clone(), path.clone(), false, cx);
                workspace.recent_id = "ssh-workspace-test".into();
                workspace.remote = Some(remote);
                workspace.tabs.push(super::Tab::document(reader));
                workspace.active = Some(0);
                workspace.empty_home = false;
                workspace
            })
        });
        let editor = cx.update(|cx| view.read(cx).active_reader().unwrap().editor().unwrap());
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| {
                v.text_action(TextAction::Mode(Some("md")), window, cx);
                let reader = v.active_reader().unwrap();
                assert!(reader.can_preview());
                assert_eq!(reader.document.path, path);
                assert!(reader.document.remote.is_some());
            });
            assert!(!editor.read(cx).context_menu_capabilities().is_editable());
            window.render_frame(cx);
            window.click("remote-text-actions", cx);
            window.within("popup-menu").click(0usize, cx);
            assert!(editor.read(cx).context_menu_capabilities().is_editable());
            editor.update(cx, |edit, cx| edit.replace_all("工作稿", window, cx));
        })
        .unwrap();
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        assert_eq!(std::fs::read(&path).unwrap(), encode("原始"));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("remote-text-actions", cx);
            window.within("popup-menu").click(0usize, cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(std::fs::read(&path).unwrap(), encode("工作稿"));
        cx.update_window(handle, |_, window, cx| {
            editor.update(cx, |e, cx| e.replace_all("我的编辑\n", window, cx))
        })
        .unwrap();
        cx.run_until_parked();
        std::fs::write(&path, encode("外部稿")).unwrap();
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| v.save_active(window, cx))
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(std::fs::read(&path).unwrap(), encode("外部稿"));
        assert!(cx.update(|cx| view.read(cx).active_reader().unwrap().is_dirty()));
        assert_eq!(
            cx.update(|cx| editor.read(cx).value().to_string()),
            "我的编辑\n"
        );
        let local = dir.path().join("recovered.txt");
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| v.save_as_active(window, cx))
        })
        .unwrap();
        cx.simulate_new_path_selection(|_| Some(local.clone()));
        cx.run_until_parked();
        assert_eq!(std::fs::read(local).unwrap(), encode("我的编辑\n"));
        assert_eq!(std::fs::read(&path).unwrap(), encode("外部稿"));
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| v.text_action(TextAction::Compare, window, cx));
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            assert!(window.has_active_dialog(cx));
            window.close_dialog(cx);
            assert_eq!(editor.read(cx).value().as_ref(), "我的编辑\n");
            view.update(cx, |v, cx| v.text_action(TextAction::Merge, window, cx));
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            let reader = view.read(cx).active_reader().unwrap();
            assert!(reader.is_dirty() && reader.document.merge_pending);
            assert!(reader.document.remote_editing && reader.document.remote.is_some());
            assert!(reader.can_preview());
            assert_eq!(reader.document.path, path);
            assert_eq!(
                reader.document.snapshot.saved_text().as_deref(),
                Some("外部稿")
            );
            assert_eq!(std::fs::read(&path).unwrap(), encode("外部稿"));
            reader
                .editor()
                .unwrap()
                .update(cx, |e, cx| e.replace_all("合并完成", window, cx));
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| {
                v.text_action(TextAction::Save(Encoding::Utf8), window, cx)
            });
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "合并完成");
        std::fs::write(&path, "远端更新").unwrap();
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| v.text_action(TextAction::Reload, window, cx));
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let reader = view.read(cx).active_reader().unwrap();
            assert_eq!(
                reader.editor().unwrap().read(cx).value().as_ref(),
                "远端更新"
            );
            assert!(reader.document.remote.is_some() && !reader.is_dirty());
            assert_eq!(reader.document.path, path);
        });
    }

    #[gpui_kit::test]
    fn editor_retains_crlf_rebinds_save_as_and_merges_disk_changes(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.md");
        let renamed = dir.path().join("renamed.txt");
        let encode = |text: &str| {
            files::text_format::encode(text, Encoding::Utf16Le)
                .unwrap()
                .into_owned()
        };
        let base = "title\r\nshared\r\nfooter\r\n";
        std::fs::write(&original, encode(base)).unwrap();
        std::fs::write(dir.path().join(".editorconfig"), "root = true\n[*]\nend_of_line=crlf\ntrim_trailing_whitespace=true\ninsert_final_newline=true\n").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::app::remote::init(Default::default(), cx);
        });
        let (handle, view) = crate::test_support::window(cx, None, |window, cx| {
            cx.new(|cx| Workspace::new(Some(original.clone()), window, cx))
        });
        cx.run_until_parked();
        let edit = cx.update(|cx| view.read(cx).active_reader().unwrap().editor().unwrap());
        cx.update_window(handle, |_, window, cx| {
            assert_eq!(edit.read(cx).value().as_ref(), base);
            edit.update(cx, |e, cx| {
                e.replace_all("first  \nshared\nfooter", window, cx)
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| v.save_as_active(window, cx))
        })
        .unwrap();
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(|_| Some(renamed.clone()));
        cx.run_until_parked();
        assert_eq!(std::fs::read(&original).unwrap(), encode(base));
        let saved = "first\r\nshared\r\nfooter\r\n";
        assert_eq!(std::fs::read(&renamed).unwrap(), encode(saved));
        cx.update_window(handle, |_, window, cx| {
            let reader = view.read(cx).active_reader().unwrap();
            assert_eq!(
                reader.document.path.canonicalize().unwrap(),
                renamed.canonicalize().unwrap()
            );
            assert_eq!(reader.editor().unwrap().entity_id(), edit.entity_id());
            assert_eq!(edit.read(cx).value().as_ref(), saved);
            assert!(!reader.is_dirty());
            edit.update(cx, |e, cx| {
                e.replace_all("local\r\nshared\r\nfooter\r\n", window, cx)
            });
        })
        .unwrap();
        cx.run_until_parked();
        let disk = "first\r\nshared\r\ndisk\r\n";
        std::fs::write(&renamed, encode(disk)).unwrap();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("text-file-actions", cx);
            let mut popup = window.within("popup-menu");
            let index = (0usize..8)
                .find(|idx| {
                    popup.try_find(*idx).is_some_and(|item| {
                        item.label() == Some(super::tr("Compare with Disk").as_str())
                    })
                })
                .unwrap();
            popup.click(index, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            assert!(window.has_active_dialog(cx));
            window.close_dialog(cx);
            view.update(cx, |v, cx| v.text_action(TextAction::Merge, window, cx));
        })
        .unwrap();
        cx.run_until_parked();
        let merged = "local\r\nshared\r\ndisk\r\n";
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        assert_eq!(std::fs::read(&renamed).unwrap(), encode(disk));
        cx.update_window(handle, |_, window, cx| {
            let reader = view.read(cx).active_reader().unwrap();
            assert_eq!(reader.editor().unwrap().read(cx).value().as_ref(), merged);
            assert!(reader.is_dirty());
            view.update(cx, |v, cx| v.save_active(window, cx));
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(std::fs::read(&renamed).unwrap(), encode(merged));
    }
}
