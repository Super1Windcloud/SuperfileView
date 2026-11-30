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
enum DiskAction {
    Compare,
    Reload,
    Merge,
    Reopen(Encoding),
    Save(Encoding),
}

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
            self.save_draft(editor.entity_id(), window, cx);
        }
    }

    pub(super) fn text_file_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let reader = self.active_reader()?;
        let source = reader.document.snapshot.saved_text().is_some() && reader.editor().is_some();
        if let Some(remote) = &reader.document.remote {
            if !source || reader.document.temporary {
                return None;
            }
            let editing = reader.document.remote_editing;
            let can_save = remote.supports_atomic_save();
            let version = reader.document.version();
            let weak = cx.weak_entity();
            return Some(
                Button::new("remote-text-actions")
                    .small()
                    .ghost()
                    .w(px(28.))
                    .h(px(28.))
                    .icon(gpui_kit::assets::IconName::FileText)
                    .tooltip(tr("Remote text file"))
                    .accessibility_label(tr("Remote text file"))
                    .disabled(self.is_saving() || self.editing_locked || self.picking)
                    .dropdown_menu(move |mut menu, _, _| {
                        let view = weak.clone();
                        if !editing {
                            menu = menu.item(
                                PopupMenuItem::new(tr("Enable Remote Editing")).on_click(
                                    move |_, window, cx| {
                                        let _ = view.update(cx, |v, cx| {
                                            if v.is_saving()
                                                || v.loading
                                                || crate::app::workspace_editors_locked(cx)
                                            {
                                                return;
                                            }
                                            if let Some(reader) =
                                                v.active.and_then(|i| v.tabs[i].as_reader_mut())
                                                && reader.document.version() == version
                                                && reader.document.remote.is_some()
                                                && !reader.document.temporary
                                            {
                                                reader.document.remote_editing = true;
                                                reader.set_user_readonly(false, false, cx);
                                                reader.set_preview(false, cx);
                                                reader.focus_source(window, cx);
                                                v.observe_autosave(window, cx);
                                                cx.notify();
                                            }
                                        });
                                    },
                                ),
                            );
                        } else {
                            menu = menu.item(
                                PopupMenuItem::new(tr("Save Remote File"))
                                    .disabled(!can_save)
                                    .on_click(move |_, window, cx| {
                                        let _ = view.update(cx, |v, cx| {
                                            if v.active_reader()
                                                .is_some_and(|r| r.document.version() == version)
                                            {
                                                v.save_active(window, cx)
                                            }
                                        });
                                    }),
                            );
                            if !can_save {
                                menu = menu.item(
                                    PopupMenuItem::new(tr("Atomic save unavailable"))
                                        .disabled(true),
                                );
                            }
                        }
                        let view = weak.clone();
                        menu.item(PopupMenuItem::new(tr("Save a Copy…")).on_click(
                            move |_, window, cx| {
                                let _ = view.update(cx, |v, cx| {
                                    if v.active_reader()
                                        .is_some_and(|r| r.document.version() == version)
                                    {
                                        v.save_active_copy(window, cx)
                                    }
                                });
                            },
                        ))
                    })
                    .into_any_element(),
            );
        }
        if reader.document.remote.is_some()
            || reader.document.draft_directory.is_some()
            || reader.document.temporary
            || !(source || reader.telemetry_kind() == "paged")
        {
            return None;
        }
        let enabled = !reader.document.user_readonly && source;
        let path = reader.document.path.clone();
        let weak = cx.weak_entity();
        Some(
            Button::new("text-file-actions")
                .small()
                .ghost()
                .w(px(28.))
                .h(px(28.))
                .icon(gpui_kit::assets::IconName::FileText)
                .tooltip(tr("Text file actions"))
                .accessibility_label(tr("Text file actions"))
                .disabled(self.is_saving() || self.picking || self.editing_locked)
                .dropdown_menu(move |mut menu, window, cx| {
                    let weak = weak.clone();
                    let path = path.clone();
                    let item = move |label: String, action: DiskAction| {
                        let view = weak.clone();
                        let path = path.clone();
                        PopupMenuItem::new(label).on_click(move |_, window, cx| {
                            let _ = view.update(cx, |view, cx| {
                                if view
                                    .active_reader()
                                    .is_some_and(|r| r.document.path == path)
                                {
                                    view.disk_action(action, window, cx);
                                }
                            });
                        })
                    };
                    let reopen = item.clone();
                    menu = menu.submenu(
                        tr("Reopen with Encoding"),
                        window,
                        cx,
                        move |mut menu, _, _| {
                            for &encoding in ENCODINGS {
                                menu = menu.item(reopen(
                                    encoding.label().into(),
                                    DiskAction::Reopen(encoding),
                                ));
                            }
                            menu
                        },
                    );
                    if enabled {
                        let save = item.clone();
                        menu = menu.submenu(
                            tr("Save with Encoding"),
                            window,
                            cx,
                            move |mut menu, _, _| {
                                for &encoding in ENCODINGS {
                                    menu = menu.item(save(
                                        encoding.label().into(),
                                        DiskAction::Save(encoding),
                                    ));
                                }
                                menu
                            },
                        );
                    }
                    if source {
                        menu = menu
                            .separator()
                            .item(item(tr("Compare with Disk"), DiskAction::Compare))
                            .item(item(tr("Reload from Disk"), DiskAction::Reload));
                        if enabled {
                            menu = menu.item(item(tr("Merge Disk Changes"), DiskAction::Merge));
                        }
                    }
                    menu
                })
                .into_any_element(),
        )
    }

    fn disk_action(&mut self, action: DiskAction, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_saving() || self.editing_locked || self.picking {
            return;
        }
        let Some(reader) = self.active_reader() else {
            return;
        };
        if reader.document.remote.is_some()
            || reader.document.temporary
            || reader.document.draft_directory.is_some()
        {
            return;
        }
        let dirty = reader.is_dirty();
        let path = reader.document.path.clone();
        let version = reader.refresh_version(cx);
        let editor = reader.editor();
        let expected = reader.document.snapshot.saved_text();
        if matches!(action, DiskAction::Save(_) | DiskAction::Merge)
            && (reader.document.user_readonly || expected.is_none())
        {
            return;
        }
        if let DiskAction::Save(encoding) = action {
            if let Some(editor) = editor {
                self.write_editor(editor.entity_id(), Some(encoding), window, cx);
            }
            return;
        }
        if dirty && matches!(action, DiskAction::Reopen(_)) {
            self.error =
                Some(tr("Save or discard your changes before switching encodings.").into());
            cx.notify();
            return;
        }
        let encoding = match action {
            DiskAction::Reopen(encoding) => Some(encoding),
            _ => reader.document.encoding_override,
        };
        let local = editor.map(|e| e.read(cx).text().clone());
        let prompt = (dirty && action == DiskAction::Reload).then(|| {
            crate::views::prompt::open(
                window,
                PromptLevel::Warning,
                &tr("Reload and discard unsaved edits?"),
                None,
                &[tr("Keep Editing").as_str(), tr("Reload from Disk").as_str()],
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
                    let doc = files::read_with_encoding(&path, encoding, &Default::default())?;
                    anyhow::ensure!(
                        superfile_services::documents::fits_text_editor(&doc.text),
                        "Document exceeds editor layout limits"
                    );
                    let local = local.map(|text| text.to_string());
                    let merged = if action == DiskAction::Merge {
                        Some(files::merge_text(
                            expected.as_deref().unwrap_or(""),
                            local.as_deref().unwrap_or(""),
                            &doc.text,
                        )?)
                    } else {
                        None
                    };
                    Ok::<_, anyhow::Error>((doc, local, merged))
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
                let (doc, local, merged) = match result {
                    Ok(value) => value,
                    Err(error) => {
                        view.error = Some(format!("{error:#}").into());
                        return;
                    }
                };
                if action == DiskAction::Compare {
                    crate::views::reader::show_text_comparison(
                        tr("Compare with Disk"),
                        tr("Working copy"),
                        local.unwrap_or_default(),
                        tr("Disk version"),
                        doc.text,
                        window,
                        cx,
                    );
                    return;
                }
                let old = view.tabs[index].as_reader().unwrap();
                let mut reader = Reader::new(doc, window, cx);
                reader.inherit_view(old, cx);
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
                    if action == DiskAction::Merge {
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
    use super::{DiskAction, Encoding, Workspace, files};
    use gpui_kit::{
        AppContext, TestAppContext, WindowOptions, component::WindowExt, test::TestWindowExt,
    };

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
        let (handle, view) = cx.update(|cx| {
            gpui_kit::init(cx);
            crate::app::remote::init(Default::default(), cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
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
            })
            .unwrap()
        });
        let editor = cx.update(|cx| view.read(cx).active_reader().unwrap().editor().unwrap());
        cx.update_window(handle, |_, window, cx| {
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
        assert_eq!(std::fs::read(path).unwrap(), encode("外部稿"));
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
        let (handle, view) = cx.update(|cx| {
            gpui_kit::init(cx);
            crate::app::remote::init(Default::default(), cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Workspace::new(Some(original.clone()), window, cx))
            })
            .unwrap()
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
            view.update(cx, |v, cx| v.disk_action(DiskAction::Merge, window, cx));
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
