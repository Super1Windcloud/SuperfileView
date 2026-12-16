use super::Workspace;
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, Sizable, WindowExt,
        button::Button,
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    prelude::FluentBuilder,
    *,
};
use std::path::PathBuf;
use superfile_services::{
    locale::tr,
    workspace_search::{self, Options, Replacement, Results},
};

struct ContentSearch {
    workspace: WeakEntity<Workspace>,
    roots: Vec<PathBuf>,
    query: Entity<InputState>,
    replacement: Entity<InputState>,
    path_filter: Entity<InputState>,
    options: Options,
    results: Results,
    preview: Option<Replacement>,
    offset: usize,
    status: String,
    busy: bool,
    pending: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub(super) fn compare_open_files(&self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let label = |reader: &crate::views::reader::Reader| {
            if reader.document.draft_directory.is_some() {
                reader.title.to_string()
            } else {
                reader.document.path.display().to_string()
            }
        };
        let active = self
            .active_reader()
            .filter(|r| r.document.snapshot.saved_text().is_some())
            .and_then(|r| Some((label(r), r.editor()?.downgrade())));
        let candidates = active
            .as_ref()
            .map(|(_, editor)| {
                self.readers()
                    .filter(|r| r.document.snapshot.saved_text().is_some())
                    .filter_map(|r| Some((label(r), r.editor()?.downgrade())))
                    .filter(|(_, candidate)| candidate != editor)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        crate::views::dialog_drag::open(window, cx, move |dialog, window, cx, drag| {
            let list = v_flex()
                .id("compare-file-list")
                .overflow_y_scroll()
                .max_h(window.viewport_size().height * 0.55)
                .when(candidates.is_empty(), |list| {
                    list.child(tr("Open two text files and select one to compare."))
                })
                .children(candidates.iter().enumerate().map(|(i, (path, editor))| {
                    let right_label = path.clone();
                    let right = editor.clone();
                    let left = active.clone();
                    Button::new(("compare-tab", i))
                        .label(right_label.clone())
                        .on_click(move |_, window, cx| {
                            let Some((label, left)) = left.as_ref() else {
                                return;
                            };
                            let Some((left, right)) = left.upgrade().zip(right.upgrade()) else {
                                return;
                            };
                            let left_text = left.read(cx).value().to_string();
                            let right_text = right.read(cx).value().to_string();
                            crate::views::reader::show_text_comparison(
                                tr("Compare open files…"),
                                label.clone(),
                                left_text,
                                right_label.clone(),
                                right_text,
                                window,
                                cx,
                            );
                        })
                }));
            dialog
                .title(crate::views::dialog_drag::title(
                    drag,
                    tr("Compare open files…"),
                    cx,
                ))
                .child(list)
        });
    }

    pub(super) fn search_contents(&self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let roots = self.roots.clone();
        let workspace = cx.entity().downgrade();
        let local =
            self.remote.is_none() && !superfile_services::remote::is_remote_id(&self.recent_id);
        let view = cx.new(|cx| {
            let query = cx.new(|cx| InputState::new(window, cx));
            let replacement = cx.new(|cx| InputState::new(window, cx));
            let path_filter = cx.new(|cx| InputState::new(window, cx));
            let subscriptions = vec![
                cx.subscribe(&path_filter, |view: &mut ContentSearch, _, event, cx| {
                    if matches!(event, InputEvent::Change) {
                        view.restart_search(cx);
                    }
                }),
                cx.subscribe(
                    &query,
                    |view: &mut ContentSearch, _, event, cx| match event {
                        InputEvent::Change => {
                            view.restart_search(cx);
                        }
                        InputEvent::PressEnter { .. } => view.search(cx),
                        _ => {}
                    },
                ),
                cx.subscribe(&replacement, |view: &mut ContentSearch, _, event, cx| {
                    if matches!(event, InputEvent::Change) {
                        view.preview = None;
                        cx.notify();
                    }
                }),
            ];
            ContentSearch {
                workspace,
                roots: if local { roots } else { Vec::new() },
                query,
                replacement,
                path_filter,
                options: Options::default(),
                results: Default::default(),
                preview: None,
                offset: 0,
                status: String::new(),
                busy: false,
                pending: None,
                _subscriptions: subscriptions,
            }
        });
        let input = view.read(cx).query.clone();
        crate::views::dialog_drag::open(window, cx, move |dialog, window, cx, drag| {
            dialog
                .title(crate::views::dialog_drag::title(
                    drag,
                    tr("Find in files"),
                    cx,
                ))
                .width((window.viewport_size().width - px(24.)).min(px(800.)))
                .child(
                    div()
                        .h((window.viewport_size().height * 0.62).max(px(200.)))
                        .child(view.clone()),
                )
        });
        input.update(cx, |s, cx| s.focus(window, cx));
    }

    fn apply_replacement(
        &mut self,
        changes: Replacement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.editing_locked
                && !self.loading
                && !self.is_saving()
                && self.remote.is_none()
                && !crate::app::workspace_editors_locked(cx),
            "{}",
            tr("Workspace is busy or read-only")
        );
        let path = changes.document.path.clone();
        anyhow::ensure!(
            self.roots.iter().any(|root| path.starts_with(root)),
            "{}",
            tr("File is outside the current workspace")
        );
        let expected = changes.document.text.as_str();
        if let Some(i) = self
            .tabs
            .iter()
            .position(|tab| tab.as_reader().is_some_and(|r| r.document.path == path))
        {
            let reader = self.tabs[i].as_reader().unwrap();
            let editable = reader.editor().is_some_and(|editor| {
                let editor = editor.read(cx);
                editor.context_menu_capabilities().is_editable() && editor.text() == expected
            });
            anyhow::ensure!(
                editable && reader.document.remote.is_none() && !reader.is_dirty(),
                "{}",
                tr("The open buffer changed or is read-only")
            );
            self.activate_tab(i, window, cx);
        } else {
            anyhow::ensure!(
                !crate::app::file_policy::current(cx).open_readonly,
                "{}",
                tr("Open the file and enable editing first")
            );
            self.install_content(
                superfile_services::documents::Content::File(changes.document),
                window,
                cx,
            );
        }
        let reader = self
            .active
            .and_then(|i| self.tabs[i].as_reader_mut())
            .ok_or_else(|| anyhow::anyhow!("Missing editor"))?;
        reader.set_preview(false, cx);
        let editor = reader
            .editor()
            .ok_or_else(|| anyhow::anyhow!("Missing editor"))?;
        editor.update(cx, |editor, cx| {
            let len = editor
                .text()
                .chunks()
                .map(|s| s.encode_utf16().count())
                .sum();
            editor.replace_text_in_range(Some(0..len), &changes.after, window, cx);
        });
        cx.notify();
        Ok(())
    }
}

impl ContentSearch {
    fn restart_search(&mut self, cx: &mut Context<Self>) {
        self.offset = 0;
        self.search(cx);
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        self.pending = None;
        self.preview = None;
        self.status.clear();
        self.results = Default::default();
        let query = self.query.read(cx).value().to_string();
        self.busy = !query.is_empty() && !self.roots.is_empty();
        if !self.busy {
            cx.notify();
            return;
        }
        let roots = self.roots.clone();
        let offset = self.offset;
        self.options.path_contains = self.path_filter.read(cx).value().to_string();
        let options = self.options.clone();
        let (cancel, guard) = superfile_services::work::Cancellation::task();
        self.pending = Some(cx.spawn(async move |view, cx| {
            let _guard = guard;
            cx.background_executor()
                .timer(std::time::Duration::from_millis(220))
                .await;
            let result = cx
                .background_executor()
                .spawn(async move {
                    workspace_search::search(&roots, &query, &options, offset, &cancel)
                })
                .await;
            let _ = view.update(cx, |view, cx| {
                view.busy = false;
                match result {
                    Ok(result) => view.results = result,
                    Err(error) => view.status = error.to_string(),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn compare(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value().to_string();
        let replace = self.replacement.read(cx).value().to_string();
        let options = self.options.clone();
        let (cancel, guard) = superfile_services::work::Cancellation::task();
        self.preview = None;
        self.busy = true;
        self.pending = Some(cx.spawn_in(window, async move |view, cx| {
            let _guard = guard;
            let current = replace.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    workspace_search::replacement(&path, &query, &replace, &options, &cancel)
                })
                .await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.busy = false;
                if view.replacement.read(cx).value().as_ref() != current {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(p) => {
                        let name = p
                            .document
                            .path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy();
                        let title = format!("{} · {name} ({})", tr("Preview replacement"), p.count);
                        crate::views::reader::show_text_comparison(
                            title,
                            tr("Original"),
                            p.document.text.clone(),
                            tr("After replacement"),
                            p.after.clone(),
                            window,
                            cx,
                        );
                        view.preview = Some(p);
                    }
                    Err(e) => view.status = e.to_string(),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn jump(
        &self,
        path: PathBuf,
        line: usize,
        offset: Option<u64>,
        range: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workspace.update(cx, |workspace, cx| {
            workspace.open_path(path.clone(), window, cx);
            let anchor = format!(
                "superfile-source-line-{line}/{}/{}/{}",
                offset.map_or_else(|| "-".to_owned(), |v| v.to_string()),
                range.start,
                range.end
            );
            if let Some(reader) = workspace
                .active
                .and_then(|i| workspace.tabs[i].as_reader_mut())
                .filter(|r| r.document.path == path)
            {
                reader.reveal_anchor(&anchor, window, cx)
            } else {
                workspace.pending_anchor = Some((path, anchor));
            }
        });
    }
}

impl Render for ContentSearch {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::views::sync_input_placeholder(&self.query, tr("Find in files"), window, cx);
        crate::views::sync_input_placeholder(&self.replacement, tr("Replace with"), window, cx);
        crate::views::sync_input_placeholder(&self.path_filter, tr("Path contains"), window, cx);
        let page = superfile_services::limits::WORKSPACE_SEARCH_RESULTS;
        let status = if self.roots.is_empty() {
            tr("Open a local folder to search its files")
        } else if self.busy {
            tr("Searching…")
        } else if !self.status.is_empty() {
            self.status.clone()
        } else if self.results.hits.is_empty() && !self.query.read(cx).value().is_empty() {
            tr("No matches")
        } else {
            String::new()
        };
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(Input::new(&self.query).small().flex_1())
                    .child(Input::new(&self.replacement).small().flex_1()),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(Input::new(&self.path_filter).small().flex_1())
                    .child(
                        Button::new("content-match-case")
                            .small()
                            .label(tr("Match case"))
                            .when(self.options.case_sensitive, |b| b.outline())
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.options.case_sensitive = !v.options.case_sensitive;
                                v.restart_search(cx);
                            })),
                    )
                    .child(
                        Button::new("content-use-regex")
                            .small()
                            .label(tr("Use regular expression"))
                            .when(self.options.regular_expression, |b| b.outline())
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.options.regular_expression = !v.options.regular_expression;
                                v.restart_search(cx);
                            })),
                    ),
            )
            .child(
                v_flex()
                    .id("content-results")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(self.results.hits.iter().enumerate().map(|(i, hit)| {
                        let target = hit.path.clone();
                        let edit = target.clone();
                        let line = hit.line;
                        let offset = hit.byte_offset;
                        let range = hit.range_in_line.clone();
                        let mut highlight = hit.excerpt_match.clone();
                        let relative = self
                            .roots
                            .iter()
                            .find_map(|r| target.strip_prefix(r).ok())
                            .unwrap_or(&target);
                        let mut label = format!("{}:{line}:{}   ", relative.display(), hit.column);
                        highlight.start += label.len();
                        highlight.end += label.len();
                        label.push_str(&hit.excerpt);
                        h_flex()
                            .gap_1()
                            .child(
                                Button::new(("content-hit", i))
                                    .small()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().child(
                                        StyledText::new(label).with_highlights([(
                                            highlight,
                                            HighlightStyle {
                                                background_color: Some(cx.theme().selection),
                                                ..Default::default()
                                            },
                                        )]),
                                    ))
                                    .on_click(cx.listener(move |v, _, w, cx| {
                                        v.jump(target.clone(), line, offset, range.clone(), w, cx)
                                    })),
                            )
                            .child(
                                Button::new(("content-diff", i))
                                    .small()
                                    .label(tr("Preview replacement"))
                                    .disabled(self.busy || !hit.replaceable)
                                    .on_click(cx.listener(move |v, _, w, cx| {
                                        v.compare(edit.clone(), w, cx)
                                    })),
                            )
                    })),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(status),
                    )
                    .when(
                        self.results.unreadable + self.results.incomplete > 0,
                        |bar| {
                            let details = self
                                .results
                                .skipped_paths
                                .iter()
                                .map(|path| path.display().to_string())
                                .collect::<Vec<_>>()
                                .join("\n");
                            bar.child(
                                div()
                                    .id("content-skipped-files")
                                    .text_sm()
                                    .child(format!(
                                        "{} {}",
                                        tr("Skipped or partially searched files"),
                                        self.results.unreadable + self.results.incomplete
                                    ))
                                    .tooltip(move |window, cx| {
                                        gpui_kit::component::tooltip::Tooltip::new(details.clone())
                                            .build(window, cx)
                                    }),
                            )
                        },
                    )
                    .child(
                        Button::new("content-prev")
                            .small()
                            .label(tr("Previous"))
                            .disabled(self.busy || self.offset == 0)
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.offset = v.offset.saturating_sub(page);
                                v.search(cx);
                            })),
                    )
                    .child(
                        Button::new("content-next")
                            .small()
                            .label(tr("Next"))
                            .disabled(self.busy || !self.results.more)
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.offset += page;
                                v.search(cx);
                            })),
                    )
                    .when_some(self.preview.as_ref(), |bar, preview| {
                        let name = preview
                            .document
                            .path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy();
                        bar.child(
                            Button::new("apply-file-replacement")
                                .small()
                                .label(format!("{} · {name}", tr("Apply replacement")))
                                .on_click(cx.listener(|v, _, w, cx| {
                                    let Some(changes) = v.preview.take() else {
                                        return;
                                    };
                                    match v
                                        .workspace
                                        .update(cx, |ws, cx| ws.apply_replacement(changes, w, cx))
                                    {
                                        Ok(Ok(())) => {
                                            v.status = tr("Replacement applied");
                                            cx.notify();
                                        }
                                        Ok(Err(e)) | Err(e) => {
                                            v.status = e.to_string();
                                            cx.notify();
                                        }
                                    }
                                })),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Workspace, workspace_search};
    use gpui_kit::{AppContext, TestAppContext};
    #[gpui_kit::test]
    fn workspace_search_selects_the_second_match_on_the_same_line(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let path = root.join("records.txt");
        std::fs::write(&path, "中 first first end\n").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::app::remote::init(Default::default(), cx);
        });
        let (handle, workspace) = crate::test_support::window(cx, None, |w, cx| {
            cx.new(|cx| Workspace::new(Some(path.clone()), w, cx))
        });
        cx.run_until_parked();
        cx.update_window(handle, |_, w, cx| {
            workspace.update(cx, |ws, cx| {
                ws.roots.push(root.clone());
                ws.search_contents(w, cx);
            });
            w.render_frame(cx);
            w.input("first", cx);
        })
        .unwrap();
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(300));
        cx.run_until_parked();
        cx.update_window(handle, |_, w, cx| {
            w.click(("content-hit", 1usize), cx);
            let editor = workspace
                .read(cx)
                .active_reader()
                .unwrap()
                .editor()
                .unwrap();
            assert_eq!(editor.read(cx).selected_range(), 10..15);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn workspace_replace_respects_manual_save_and_rejects_an_outdated_preview(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("example.txt");
        std::fs::write(&path, "before\nbefore\n").unwrap();
        let cancel = superfile_services::work::Cancellation::default();
        let replacement = || {
            workspace_search::replacement(&path, "before", "after", &Default::default(), &cancel)
                .unwrap()
        };
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::app::remote::init(Default::default(), cx);
            crate::app::file_policy::init(
                superfile_services::preferences::FilePolicy {
                    save_mode: superfile_services::preferences::SaveMode::Manual,
                    ..Default::default()
                },
                cx,
            );
        });
        let (handle, workspace) =
            crate::test_support::window(cx, None, |w, cx| cx.new(|cx| Workspace::new(None, w, cx)));
        cx.update_window(handle, |_, w, cx| {
            workspace.update(cx, |v, cx| {
                v.roots.push(dir.path().to_owned());
                v.apply_replacement(replacement(), w, cx).unwrap();
            })
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "before\nbefore\n");
        cx.update_window(handle, |_, w, cx| {
            workspace.update(cx, |v, cx| {
                assert!(v.apply_replacement(replacement(), w, cx).is_err());
                assert_eq!(
                    v.active_reader()
                        .unwrap()
                        .editor()
                        .unwrap()
                        .read(cx)
                        .value()
                        .as_ref(),
                    "after\nafter\n"
                );
                v.save_active(w, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "after\nafter\n");
    }
}
