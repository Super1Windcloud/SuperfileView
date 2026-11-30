use super::{contract::ReaderView, surface::SurfaceEntity};
use crate::views::minimap::{ScrollMinimap, row_shape};
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, Sizable,
        button::Button,
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    prelude::FluentBuilder,
    *,
};
use std::{ops::Range, sync::Arc};
use superfile_services::documents::full_source::FullSource;
use superfile_services::locale::tr;

pub(super) struct FullSourceReader {
    source: Arc<FullSource>,
    controls: Option<Entity<InputState>>,
    input_subscription: Option<Subscription>,
    find_open: bool,
    task: Option<Task<()>>,
    query: String,
    found: Option<Range<usize>>,
    selection: Option<(usize, usize)>,
    message: Option<&'static str>,
    focus: Option<FocusHandle>,
    scroll: UniformListScrollHandle,
    minimap: ScrollMinimap,
    row_height: Option<Pixels>,
    restored_row: Option<usize>,
}

impl FullSourceReader {
    pub(super) fn new(source: FullSource) -> Self {
        Self {
            source: Arc::new(source),
            controls: None,
            input_subscription: None,
            find_open: false,
            task: None,
            query: String::new(),
            found: None,
            selection: None,
            message: None,
            focus: None,
            scroll: UniformListScrollHandle::new(),
            minimap: ScrollMinimap::default(),
            row_height: None,
            restored_row: None,
        }
    }
    fn show_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.controls.get_or_insert_with(|| {
            let input = cx.new(|cx| InputState::new(window, cx));
            self.input_subscription =
                Some(cx.subscribe(&input, |view, input, event, cx| match event {
                    InputEvent::PressEnter { shift, .. } => view.navigate(*shift, false, cx),
                    InputEvent::Change
                        if view.query.as_str() != input.read(cx).value().as_ref() =>
                    {
                        view.task = None;
                        view.found = None;
                        view.message = None;
                        cx.notify();
                    }
                    _ => {}
                }));
            input
        });
        self.find_open = true;
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn navigate(&mut self, backwards: bool, line: bool, cx: &mut Context<Self>) {
        let Some(input) = &self.controls else { return };
        let query = input.read(cx).value().to_string();
        if query.is_empty() {
            return;
        }
        let previous = (query == self.query).then(|| self.found.clone()).flatten();
        self.query.clone_from(&query);
        self.message = None;
        let source = self.source.clone();
        self.task = Some(cx.spawn(async move |view, cx| {
            let (rows, found) = cx
                .background_executor()
                .spawn(async move {
                    if line {
                        let row = query
                            .trim()
                            .parse::<usize>()
                            .ok()
                            .and_then(|n| source.line_row(n));
                        (row.map(|r| (r, r)), None)
                    } else {
                        let found = source.find(&query, previous, backwards);
                        let rows = found.as_ref().map(|m| {
                            (
                                source.row_at_offset(m.start),
                                source.row_at_offset(m.end - 1),
                            )
                        });
                        (rows, found)
                    }
                })
                .await;
            let _ = view.update(cx, |view, cx| {
                view.selection = found
                    .as_ref()
                    .map(|range| (range.start, range.end))
                    .or_else(|| {
                        let (first, last) = rows?;
                        Some((
                            view.source.row_offset(first)?,
                            view.source.row_offset(last + 1)?,
                        ))
                    });
                view.found = found;
                if let Some((row, _)) = rows {
                    view.scroll.scroll_to_item(row, ScrollStrategy::Top);
                } else {
                    view.message = Some(if line { "Line not found" } else { "No matches" });
                }
                cx.notify();
            });
        }));
    }

    fn copy(&self, cx: &mut App) {
        if let Some((a, b)) = self.selection
            && a != b
            && let Some(text) = self.source.slice(a.min(b)..a.max(b))
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
        }
    }
}

impl Render for FullSourceReader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base_size = crate::app::ui_font_size::reader_base(cx) * 0.875;
        let font_size = crate::app::text_zoom::font_size(base_size, cx);
        let row_height = px(22.) * (f32::from(font_size) / f32::from(base_size));
        let scroll = self.scroll.0.borrow().base_handle.clone();
        if let Some(previous) = self.row_height.replace(row_height)
            && previous != row_height
        {
            let ratio = f32::from(row_height) / f32::from(previous);
            let offset = scroll.offset();
            scroll.set_offset(point(offset.x * ratio, offset.y * ratio));
        }
        let rows = self.source.row_count();
        let reader = cx.entity().downgrade();
        let minimap = self.minimap.render(
            rows,
            scroll,
            move |row, cx| reader.upgrade()?.read(cx).source.row(row).map(row_shape),
            cx,
        );
        let focus = self.focus.get_or_insert_with(|| cx.focus_handle()).clone();
        let list = h_flex()
            .track_focus(&focus)
            .on_action(cx.listener(|v, _: &gpui_kit::component::input::Copy, _, cx| v.copy(cx)))
            .flex_1()
            .w_full()
            .min_h_0()
            .child(
                uniform_list(
                    "full-json-source",
                    rows,
                    cx.processor(move |view, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|row| {
                                let content = view.source.row(row).unwrap_or("");
                                let start = view.source.row_offset(row).unwrap_or_default();
                                let end = start + content.len();
                                let highlight = view.selection.and_then(|(a, b)| {
                                    let first = a.min(b).max(start);
                                    let last = a.max(b).min(end);
                                    (first < last).then(|| {
                                        (
                                            first - start..last - start,
                                            HighlightStyle {
                                                background_color: Some(
                                                    cx.theme().accent.opacity(0.35),
                                                ),
                                                ..Default::default()
                                            },
                                        )
                                    })
                                });
                                let text =
                                    StyledText::new(content.to_owned()).with_highlights(highlight);
                                let down = text.layout().clone();
                                let drag = down.clone();
                                div()
                                    .h(row_height)
                                    .px_3()
                                    .text_size(font_size)
                                    .font_family(crate::app::editor_font::family(cx))
                                    .text_color(super::editor_ink(cx))
                                    .whitespace_nowrap()
                                    .id(("source-row", row))
                                    .cursor_text()
                                    .child(text)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(
                                            move |v, event: &MouseDownEvent, window, cx| {
                                                let offset = if start == end {
                                                    start
                                                } else {
                                                    start
                                                        + down
                                                            .index_for_position(event.position)
                                                            .unwrap_or_else(|i| i)
                                                };
                                                let anchor = if event.modifiers.shift {
                                                    v.selection.map_or(offset, |pair| pair.0)
                                                } else {
                                                    offset
                                                };
                                                v.selection = if event.click_count >= 2 {
                                                    Some((start, end))
                                                } else {
                                                    Some((anchor, offset))
                                                };
                                                if let Some(focus) = &v.focus {
                                                    window.focus(focus, cx);
                                                }
                                                cx.notify();
                                            },
                                        ),
                                    )
                                    .on_mouse_move(cx.listener(
                                        move |v, event: &MouseMoveEvent, _, cx| {
                                            if event.pressed_button == Some(MouseButton::Left)
                                                && let Some((anchor, _)) = v.selection
                                            {
                                                let offset = if start == end {
                                                    start
                                                } else {
                                                    start
                                                        + drag
                                                            .index_for_position(event.position)
                                                            .unwrap_or_else(|i| i)
                                                };
                                                v.selection = Some((anchor, offset));
                                                cx.notify();
                                            }
                                        },
                                    ))
                            })
                            .collect()
                    }),
                )
                .with_width_from_item(self.source.widest_row)
                .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                .track_scroll(&self.scroll)
                .flex_1()
                .min_w_0()
                .h_full(),
            )
            .child(minimap);
        if let Some(input) = &self.controls {
            crate::views::sync_input_placeholder(input, tr("Find text or go to line"), window, cx);
        }
        v_flex()
            .size_full()
            .when(self.find_open, |view| {
                let mut bar = h_flex().px_2().gap_1().w_full();
                if let Some(input) = &self.controls {
                    bar = bar.child(Input::new(input).small().flex_1());
                }
                view.child(
                    bar.child(
                        Button::new("source-prev")
                            .small()
                            .label(tr("Previous"))
                            .on_click(cx.listener(|v, _, _, cx| v.navigate(true, false, cx))),
                    )
                    .child(
                        Button::new("source-next")
                            .small()
                            .label(tr("Next"))
                            .on_click(cx.listener(|v, _, _, cx| v.navigate(false, false, cx))),
                    )
                    .child(
                        Button::new("source-goto")
                            .small()
                            .label(tr("Go to line"))
                            .on_click(cx.listener(|v, _, _, cx| v.navigate(false, true, cx))),
                    )
                    .child(
                        Button::new("source-copy")
                            .small()
                            .label(tr("Copy selection"))
                            .disabled(self.selection.is_none())
                            .on_click(cx.listener(|v, _, _, cx| v.copy(cx))),
                    )
                    .children(self.message.map(tr))
                    .child(
                        Button::new("source-close")
                            .small()
                            .label(tr("Close"))
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.find_open = false;
                                cx.notify();
                            })),
                    ),
                )
            })
            .child(list)
    }
}

impl ReaderView for SurfaceEntity<FullSourceReader> {
    fn can_find(&self, _: &App) -> bool {
        true
    }
    fn find(&self, window: &mut Window, cx: &mut App) {
        self.0.update(cx, |reader, cx| reader.show_find(window, cx));
    }
    fn kind(&self) -> &'static str {
        "full-source"
    }

    fn render(&mut self, _: &mut App) -> AnyElement {
        self.0.clone().into_any_element()
    }
}

impl super::surface::ReaderSurface for SurfaceEntity<FullSourceReader> {
    fn reveal_text_match(&self, line: usize, offset: Option<u64>, len: usize, cx: &mut App) {
        let Some(start) = offset.and_then(|offset| usize::try_from(offset).ok()) else {
            self.go_to_line(line, cx);
            return;
        };
        self.0.update(cx, |view, cx| {
            let end = start.saturating_add(len);
            if view.source.slice(start..end).is_some() {
                view.selection = Some((start, end));
                view.scroll
                    .scroll_to_item(view.source.row_at_offset(start), ScrollStrategy::Top);
                cx.notify();
            }
        });
    }
    fn go_to_line(&self, line: usize, cx: &mut App) {
        self.0.update(cx, |view, cx| {
            let source = view.source.clone();
            view.task = Some(cx.spawn(async move |view, cx| {
                let row = cx
                    .background_executor()
                    .spawn(async move { source.line_row(line) })
                    .await;
                let _ = view.update(cx, |v, cx| {
                    if let Some(row) = row {
                        v.selection = v.source.row_offset(row).zip(v.source.row_offset(row + 1));
                        v.scroll.scroll_to_item(row, ScrollStrategy::Top);
                        cx.notify();
                    }
                });
            }));
        });
    }
    fn reading_position(&self, cx: &App) -> Option<superfile_core::session::ReadingPosition> {
        let view = self.read(cx);
        if view.row_height.is_none() {
            return view
                .restored_row
                .map(|row| superfile_core::session::ReadingPosition::FullSource { row });
        }
        let height = f32::from(view.row_height?);
        let y = f32::from(view.scroll.0.borrow().base_handle.offset().y);
        Some(superfile_core::session::ReadingPosition::FullSource {
            row: (-y / height).max(0.) as usize,
        })
    }
    fn restore_position(&self, position: &superfile_core::session::ReadingPosition, cx: &mut App) {
        if let superfile_core::session::ReadingPosition::FullSource { row } = position {
            self.0.update(cx, |view, cx| {
                let row = (*row).min(view.source.row_count().saturating_sub(1));
                view.restored_row = Some(row);
                view.scroll.scroll_to_item(row, ScrollStrategy::Top);
                cx.notify();
            });
        }
    }
    fn file_detail(&self, _: &App) -> Option<String> {
        Some(superfile_services::locale::tr("Read-only preview"))
    }

    fn can_zoom_text(&self, _: &App) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::FullSourceReader;
    use gpui_kit::{
        AppContext, Bounds, TestAppContext, WindowBounds, WindowOptions, point, px, size,
        test::TestWindowExt,
    };
    use superfile_services::documents::{Content, read_content};

    #[gpui_kit::test]
    fn minimap_thumb_reaches_both_ends_of_read_only_json(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large.json");
        let value = "a".repeat(superfile_services::limits::TEXT_LINE_BYTES * 32);
        std::fs::write(&path, format!("{{\n  \"long\": \"{value}\"\n}}")).unwrap();
        let Content::FullSource(source) = read_content(&path).unwrap() else {
            panic!("long JSON should use the read-only source view");
        };
        let (handle, reader) = cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(640.), px(360.)),
                    ))),
                    ..Default::default()
                },
                cx,
                |_, cx| cx.new(|_| FullSourceReader::new(source)),
            )
            .unwrap()
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("edit-current-text-page").is_none());
            let reader = reader.read(cx);
            let bounds = reader.minimap.bounds();
            let scroll = reader.scroll.0.borrow().base_handle.clone();
            let maximum = scroll.max_offset().y;
            let visible = scroll.bounds().size.height;
            assert!(maximum > px(0.));
            assert!(
                bounds.size.height * (f32::from(visible) / f32::from(maximum + visible)) < px(24.)
            );
            scroll.set_offset(point(px(-30.), -maximum / 2.));
            let middle_thumb = bounds.origin + point(px(102.), bounds.size.height / 2.);
            window.drag(middle_thumb, bounds.origin + point(px(102.), px(12.)), cx);
            assert_eq!(scroll.offset(), point(px(-30.), px(0.)));
            window.drag(
                bounds.origin + point(px(102.), px(12.)),
                bounds.origin + point(px(102.), bounds.size.height - px(12.)),
                cx,
            );
            assert_eq!(scroll.offset().y, -maximum);
            window.drag(
                bounds.origin + point(px(102.), bounds.size.height - px(2.)),
                bounds.origin + point(px(-12.), px(-4.)),
                cx,
            );
            assert_eq!(scroll.offset(), point(px(-30.), px(0.)));
        })
        .unwrap();
        cx.update_window(handle, |_, window, cx| {
            reader.update(cx, |view, cx| view.show_find(window, cx));
            window.render_frame(cx);
            let input = reader.read(cx).controls.as_ref().unwrap().clone();
            input.update(cx, |input, cx| input.set_value("long", window, cx));
            window.render_frame(cx);
            window.click("source-next", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("source-copy", cx);
            assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), "long");
            let input = reader.read(cx).controls.as_ref().unwrap().clone();
            input.update(cx, |input, cx| input.set_value("3", window, cx));
            window.render_frame(cx);
            window.click("source-goto", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("source-copy", cx);
            assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), "}");
        })
        .unwrap();
    }
}
