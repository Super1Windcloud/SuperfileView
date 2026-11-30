//! Field edits go through the same editor and undo history as source typing.
use gpui_kit::{
    component::{
        Disableable, WindowExt,
        button::Button,
        input::{EditorState, Textarea, TextareaState},
        notification::Notification,
    },
    *,
};
use std::{cell::Cell, ops::Range, rc::Rc, sync::Arc};
use superfile_core::resources::TextSnapshot;
use superfile_services::locale::tr;

pub(super) fn dialog(
    title: &'static str,
    value: String,
    window: &mut Window,
    cx: &mut App,
    apply: impl Fn(&str, &mut Window, &mut App) -> anyhow::Result<()> + 'static,
) {
    let input = cx.new(|cx| {
        let mut state = TextareaState::new(window, cx).auto_grow(1, 8);
        let end = value.len();
        state.set_value(value, window, cx);
        state.set_selected_range(0..end, cx);
        state
    });
    let focus = input.clone();
    let apply = Rc::new(apply);
    let submitted = Rc::new(Cell::new(false));
    crate::views::dialog_drag::open(window, cx, move |dialog, _, cx, drag| {
        let field = input.clone();
        let apply = apply.clone();
        let submitted = submitted.clone();
        dialog
            .title(crate::views::dialog_drag::title(drag, tr(title), cx))
            .width(px(500.))
            .child(
                Textarea::new(&input)
                    .aria_label(tr(title))
                    .disabled(submitted.get()),
            )
            .footer(
                Button::new("apply-field-value")
                    .label(tr(if submitted.get() { "Done" } else { "Apply" }))
                    .disabled(submitted.get())
                    .on_click(move |_, window, cx| {
                        if submitted.get() {
                            return;
                        }
                        let value = field.read(cx).value();
                        match apply(&value, window, cx) {
                            Ok(()) => {
                                submitted.set(true);
                                window.refresh();
                            }
                            Err(err) => window
                                .push_notification(Notification::error(format!("{err:#}")), cx),
                        }
                    }),
            )
    });
    window.defer(cx, move |window, cx| {
        focus.update(cx, |state, cx| state.focus(window, cx))
    });
}

pub(super) fn replace(
    editor: &WeakEntity<EditorState>,
    snapshot: &TextSnapshot,
    range: Range<usize>,
    replacement: &str,
    window: &mut Window,
    cx: &mut App,
) -> anyhow::Result<Arc<TextSnapshot>> {
    let editor = editor
        .upgrade()
        .ok_or_else(|| anyhow::anyhow!(tr("Source changed. Reopen the value.")))?;
    anyhow::ensure!(
        editor.read(cx).context_menu_capabilities().is_editable()
            && snapshot.matches_chunks(editor.read(cx).text().chunks()),
        "{}",
        tr("Source changed. Reopen the value.")
    );
    let text = snapshot.as_str();
    let old = text
        .get(range.clone())
        .ok_or_else(|| anyhow::anyhow!("Invalid source range"))?;
    let prefix = &text[..range.start];
    let next = TextSnapshot::from_chunks(
        [prefix, replacement, &text[range.end..]].into_iter(),
        superfile_services::resources::pool(),
    )?;
    if old != replacement {
        let start = prefix.encode_utf16().count();
        let end = start + old.encode_utf16().count();
        editor.update(cx, |state, cx| {
            state.unmark_text(window, cx);
            state.replace_text_in_range(Some(start..end), replacement, window, cx);
            state.unmark_text(window, cx);
        });
    }
    Ok(Arc::new(next))
}

#[cfg(test)]
mod tests {
    use gpui_kit::{
        AppContext, Context, Entity, IntoElement, Render, TestAppContext, Window, WindowOptions,
        component::input::EditorState, test::TestWindowExt,
    };
    use std::sync::Arc;
    use superfile_core::resources::TextSnapshot;

    struct Preview {
        table: Entity<super::super::csv::CsvTable>,
        editor: Entity<EditorState>,
    }
    impl Render for Preview {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.table.clone()
        }
    }
    #[gpui_kit::test]
    fn table_dialog_edits_the_exact_field_and_rejects_a_stale_source(cx: &mut TestAppContext) {
        let original = "😀,\"x\"\nother,1\n";
        let (handle, host) = cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| {
                    let editor = cx.new(|cx| {
                        let mut editor = EditorState::new(window, cx);
                        editor.set_value(original, window, cx);
                        editor
                    });
                    let table = cx.new(super::super::csv::CsvTable::new);
                    table.update(cx, |table, cx| {
                        table.bind_editor(editor.downgrade(), cx);
                        table.load(
                            Arc::new(
                                TextSnapshot::from_chunks(
                                    [original].into_iter(),
                                    superfile_services::resources::pool(),
                                )
                                .unwrap(),
                            ),
                            b',',
                            cx,
                        );
                    });
                    Preview { table, editor }
                })
            })
            .unwrap()
        });
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.double_click(("csv-cell", 1usize), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.simulate_input(handle, "中文,2");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("apply-field-value", cx);
            assert_eq!(
                host.read(cx).editor.read(cx).value().as_ref(),
                "😀,\"中文,2\"\nother,1\n"
            );
            window.render_frame(cx);
            window.click("close", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.double_click(("csv-cell", 1usize), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            host.read(cx)
                .editor
                .clone()
                .update(cx, |editor, cx| editor.set_value("other edit", window, cx));
            window.render_frame(cx);
        })
        .unwrap();
        cx.simulate_input(handle, "stale edit");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("apply-field-value", cx);
            assert_eq!(host.read(cx).editor.read(cx).value().as_ref(), "other edit");
        })
        .unwrap();
    }
    #[gpui_kit::test]
    fn json_tree_dialog_validates_and_updates_only_the_clicked_duplicate(cx: &mut TestAppContext) {
        let original = "{key: 0xF0, /* 👋 */ key: 'two', extra: +.50,}";
        let (handle, _, editor) = cx.update(|cx| {
            gpui_kit::init(cx);
            let mut editor_handle = None;
            let (handle, tree) =
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    let editor = cx.new(|cx| {
                        let mut editor = EditorState::new(window, cx);
                        editor.set_value(original, window, cx);
                        editor
                    });
                    let tree = cx.new(|cx| super::super::json::JsonTree::new("json5".into(), cx));
                    tree.update(cx, |tree, cx| {
                        tree.bind_editor(editor.downgrade(), cx);
                        tree.load(
                            Arc::new(
                                TextSnapshot::from_chunks(
                                    [original].into_iter(),
                                    superfile_services::resources::pool(),
                                )
                                .unwrap(),
                            ),
                            cx,
                        );
                    });
                    editor_handle = Some(editor);
                    tree
                })
                .unwrap();
            (handle, tree, editor_handle.unwrap())
        });
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.double_click(("json-node", 2usize), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.simulate_input(handle, "'unfinished");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("apply-field-value", cx);
            window.render_frame(cx);
            assert!(window.try_find("apply-field-value").is_some());
            assert_eq!(editor.read(cx).value().as_ref(), original);
        })
        .unwrap();
        cx.simulate_keystrokes(handle, "secondary-a");
        cx.simulate_input(handle, "'changed'");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("apply-field-value", cx);
            assert_eq!(
                editor.read(cx).value().as_ref(),
                original.replace("'two'", "'changed'")
            );
        })
        .unwrap();
    }
}
