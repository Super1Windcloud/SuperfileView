use super::PagedReader;
use crate::app::reader_jobs::{self, JobClass, Priority};
use crate::views::minimap::{ScrollMinimap, row_shape};
use gpui_kit::{
    component::{ActiveTheme, Disableable, Sizable, button::Button, h_flex, v_flex},
    prelude::FluentBuilder,
    *,
};
use std::{collections::VecDeque, ops::Range};
use superfile_services::{locale::tr, paged::TextPage};

const PREFETCH_ROWS: usize = 12;
const RETAINED_PAGES: usize = 5;

#[derive(Default)]
pub(super) struct ContinuousPages {
    pub(super) following: VecDeque<TextPage>,
    minimap: ScrollMinimap,
    pub(super) restart: bool,
}

impl PagedReader {
    pub(super) fn visible_offset(&self, cx: &App) -> u64 {
        let (row_height, y) = if self.continuous.is_none() {
            self.source_editor.as_ref().map_or(
                (
                    px(22.) * self.text_scale,
                    self.scroll.0.borrow().base_handle.offset().y,
                ),
                |editor| {
                    let state = editor.edit.editor().read(cx);
                    (
                        state.line_height().unwrap_or(px(22.)),
                        state.scroll_offset().y,
                    )
                },
            )
        } else {
            (
                px(22.) * self.text_scale,
                self.scroll.0.borrow().base_handle.offset().y,
            )
        };
        let mut row = (-y / row_height).max(0.) as usize;
        for page in std::iter::once(&self.page)
            .chain(self.continuous.iter().flat_map(|pages| &pages.following))
        {
            if let Some(range) = page.rows.get(row) {
                return page.start + range.start as u64;
            }
            row -= page.rows.len();
        }
        self.page.start
    }

    pub(super) fn keep_visible_page(&mut self) {
        let Some(pages) = &mut self.continuous else {
            return;
        };
        let handle = self.scroll.0.borrow().base_handle.clone();
        let row_height = px(22.) * self.text_scale;
        let mut offset = handle.offset();
        while -offset.y >= row_height * self.page.rows.len() {
            let Some(next) = pages.following.pop_front() else {
                break;
            };
            offset.y += row_height * self.page.rows.len();
            self.previous.push(self.page.start);
            self.page = next;
        }
        pages.following.clear();
        handle.set_offset(offset);
    }

    fn edit_visible_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_visible_page();
        self.continuous = None;
        self.expanded = self.page.end - self.page.start > superfile_services::paged::PAGE_BYTES;
        self.revision += 1;
        if let Some(editor) = &mut self.source_editor {
            editor.edit.editor().update(cx, |state, cx| {
                state.set_value(self.page.text.clone(), window, cx);
                state.focus(window, cx);
            });
            editor.mark_saved(self.page.text.clone(), cx);
        }
        self.account();
        cx.notify();
    }

    pub(super) fn return_to_continuous(&mut self, cx: &mut Context<Self>) {
        if self
            .source_editor
            .as_ref()
            .is_some_and(|editor| editor.is_dirty())
        {
            self.request_save_before_preview(cx);
            return;
        }
        self.revision += 1;
        self.continuous = Some(ContinuousPages {
            restart: true,
            ..Default::default()
        });
        self.scroll = UniformListScrollHandle::new();
        self.resume_scroll = point(px(0.), px(0.));
        self.expanded = false;
        self.error = None;
        self.suspend(cx);
        self.resume(cx);
    }

    fn load_more(&mut self, before: bool, cx: &mut Context<Self>) {
        let Some(pages) = &self.continuous else {
            return;
        };
        if self.task.is_some() || self.suspended || self.error.is_some() {
            return;
        }
        let (start, end, infer_start) = if before {
            if let Some(start) = self.previous.last() {
                (*start, Some(self.page.start), false)
            } else if self.page.start > 0 && self.page.source.supports_full_search() {
                (0, Some(self.page.start), true)
            } else {
                return;
            }
        } else {
            let last = pages.following.back().unwrap_or(&self.page);
            if !last.more {
                return;
            }
            (last.end, None, false)
        };
        let source = self.page.source.clone();
        let stamp = (self.page.total, self.page.modified, self.page.identity);
        let (cancel, guard) = superfile_services::work::Cancellation::task();
        let work = reader_jobs::run(
            cx.background_executor().clone(),
            JobClass::Projection,
            Priority::Interactive,
            cancel,
            move |cancel| {
                let page = if let Some(end) = end {
                    if infer_start {
                        source.read_page_before(end, cancel)?
                    } else {
                        source.read_segment_cancellable(start..end, cancel)?
                    }
                } else {
                    source.read_cancellable(start, false, cancel)?
                };
                anyhow::ensure!(
                    (page.total, page.modified, page.identity) == stamp,
                    "File changed on disk. Reopen or refresh before paging."
                );
                anyhow::ensure!(page.end > start, "Cannot advance the text reader");
                Ok(page)
            },
        );
        self.task = Some(cx.spawn(async move |view, cx| {
            let _guard = guard;
            let result = work.await;
            let _ = view.update(cx, |view, cx| {
                view.task = None;
                match result {
                    Ok(page) => view.insert_page(page, before),
                    Err(error) => view.error = Some(format!("{error:#}")),
                }
                view.account();
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn insert_page(&mut self, page: TextPage, before: bool) {
        let Some(pages) = &mut self.continuous else {
            return;
        };
        let handle = self.scroll.0.borrow().base_handle.clone();
        let row_height = px(22.) * self.text_scale;
        let margin = row_height * PREFETCH_ROWS;
        let mut offset = handle.offset();
        if before {
            offset.y -= row_height * page.rows.len();
            self.previous.pop();
            pages
                .following
                .push_front(std::mem::replace(&mut self.page, page));
            let mut rows =
                self.page.rows.len() + pages.following.iter().map(|p| p.rows.len()).sum::<usize>();
            while pages.following.len() >= RETAINED_PAGES {
                let last_rows = pages.following.back().unwrap().rows.len();
                if -offset.y + handle.bounds().size.height + margin
                    > row_height * (rows - last_rows)
                {
                    break;
                }
                pages.following.pop_back();
                rows -= last_rows;
            }
        } else {
            pages.following.push_back(page);
            // Retain visible rows, even if a tall viewport spans several short pages.
            while pages.following.len() >= RETAINED_PAGES
                && -offset.y >= row_height * self.page.rows.len() + margin
            {
                offset.y += row_height * self.page.rows.len();
                self.previous.push(self.page.start);
                self.page = pages.following.pop_front().unwrap();
            }
        }
        handle.set_offset(offset);
    }

    pub(super) fn render_continuous(
        &mut self,
        font_size: Pixels,
        row_height: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pages = self.continuous.as_ref().unwrap();
        let last = pages.following.back().unwrap_or(&self.page);
        let rows =
            self.page.rows.len() + pages.following.iter().map(|p| p.rows.len()).sum::<usize>();
        let busy = self.task.is_some();
        let can_load = !self.suspended && !busy && self.error.is_none();
        let has_next = can_load && last.more;
        let has_previous = can_load
            && (!self.previous.is_empty()
                || (self.page.start > 0 && self.page.source.supports_full_search()));
        let can_edit = self
            .source_editor
            .as_ref()
            .is_some_and(|e| !e.edit.is_locked());
        let scroll = self.scroll.0.borrow().base_handle.clone();
        let weak = cx.entity().downgrade();
        let map_reader = weak.clone();
        let minimap = pages.minimap.render(
            rows,
            scroll.clone(),
            move |mut row, cx| {
                let reader = map_reader.upgrade()?;
                let reader = reader.read(cx);
                for page in
                    std::iter::once(&reader.page).chain(&reader.continuous.as_ref()?.following)
                {
                    if let Some(range) = page.rows.get(row) {
                        return Some(row_shape(&page.text[range.clone()]));
                    }
                    row -= page.rows.len();
                }
                None
            },
            cx,
        );
        let mut row_offset = 0;
        let widest_row = std::iter::once(&self.page)
            .chain(&pages.following)
            .filter_map(|page| {
                let offset = row_offset;
                row_offset += page.rows.len();
                let index = page.widest_row?;
                Some((offset + index, page.rows[index].len()))
            })
            .max_by_key(|&(_, len)| len)
            .map(|(index, _)| index);
        v_flex()
            .size_full()
            .min_h_0()
            .child(
                h_flex()
                    .px_3()
                    .gap_2()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(div().flex_1().min_w_0().truncate().child(format!(
                        "{} · {}–{} / {}",
                        tr(if busy {
                            "Loading…"
                        } else {
                            "Continuous scroll"
                        }),
                        self.page.start,
                        last.end,
                        self.page.total
                    )))
                    .when(can_edit, |bar| {
                        bar.child(
                            Button::new("edit-current-text-page")
                                .small()
                                .label(tr("Edit current page"))
                                .disabled(busy || self.suspended)
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.edit_visible_page(window, cx)
                                })),
                        )
                    }),
            )
            .when_some(self.error.clone(), |view, error| {
                view.child(
                    h_flex()
                        .px_3()
                        .gap_2()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(div().flex_1().child(error))
                        .child(
                            Button::new("retry-continuous-text")
                                .small()
                                .label(tr("Retry"))
                                .disabled(busy)
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.error = None;
                                    view.resume(cx);
                                    cx.notify();
                                })),
                        ),
                )
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_1()
                            .h_full()
                            .min_w_0()
                            .min_h_0()
                            .child(
                                uniform_list(
                                    "continuous-text",
                                    rows,
                                    cx.processor(move |view, range: Range<usize>, _, cx| {
                                        let view = &*view;
                                        let cx = &*cx;
                                        let mut offset = 0;
                                        std::iter::once(&view.page)
                                            .chain(
                                                view.continuous
                                                    .iter()
                                                    .flat_map(|pages| &pages.following),
                                            )
                                            .flat_map(|page| {
                                                let start = range
                                                    .start
                                                    .saturating_sub(offset)
                                                    .min(page.rows.len());
                                                let end = range
                                                    .end
                                                    .saturating_sub(offset)
                                                    .min(page.rows.len());
                                                offset += page.rows.len();
                                                page.rows[start..end].iter().map(move |row| {
                                                    view.display_row(
                                                        page, row, row_height, font_size, cx,
                                                    )
                                                })
                                            })
                                            .collect()
                                    }),
                                )
                                .with_width_from_item(widest_row)
                                .with_horizontal_sizing_behavior(
                                    ListHorizontalSizingBehavior::Unconstrained,
                                )
                                .track_scroll(&self.scroll)
                                .flex_1()
                                .min_w_0(),
                            )
                            .when(has_next || has_previous, |view| {
                                view.child(
                                    canvas(
                                        |_, _, _| {},
                                        move |bounds, _, window, cx| {
                                            let top = -scroll.offset().y;
                                            let margin = row_height * PREFETCH_ROWS;
                                            let near_end = top + bounds.size.height + margin
                                                >= row_height * rows;
                                            let before = !(has_next && near_end);
                                            if !before || (has_previous && top < margin) {
                                                let weak = weak.clone();
                                                window.defer(cx, move |_, cx| {
                                                    let _ = weak.update(cx, |view, cx| {
                                                        view.load_more(before, cx)
                                                    });
                                                });
                                            }
                                        },
                                    )
                                    .absolute()
                                    .size_full(),
                                )
                            }),
                    )
                    .child(minimap),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{PagedReader, RETAINED_PAGES};
    use gpui_kit::{
        AppContext, Bounds, PlatformInput, ScrollDelta, ScrollWheelEvent, TestAppContext,
        TouchPhase, WindowBounds, WindowOptions, point, px, size, test::TestWindowExt,
    };
    use std::io::Write;
    use superfile_services::documents::{Content, read_content};

    #[gpui_kit::test]
    fn wheel_loads_long_text_in_both_directions(cx: &mut TestAppContext) {
        let mut file = tempfile::Builder::new().suffix(".txt").tempfile().unwrap();
        let bytes = superfile_services::limits::TEXT_LINE_BYTES * 12;
        writeln!(file, "{{\"data\":\"{}\"}}", "A".repeat(bytes)).unwrap();
        let Content::Page(page) = read_content(file.path()).unwrap() else {
            panic!("long plain text should use paged text");
        };
        let first_end = page.end;
        let total = page.total;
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
                |window, cx| cx.new(|cx| PagedReader::new(page, window, cx)),
            )
            .unwrap()
        });
        let scroll = |dy, cx: &mut TestAppContext| {
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                let position = reader
                    .read(cx)
                    .scroll
                    .0
                    .borrow()
                    .base_handle
                    .bounds()
                    .center();
                window.dispatch_event(
                    PlatformInput::ScrollWheel(ScrollWheelEvent {
                        position,
                        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
                        touch_phase: TouchPhase::Moved,
                        ..Default::default()
                    }),
                    cx,
                );
                window.render_frame(cx);
            })
            .unwrap();
            cx.run_until_parked();
        };

        scroll(-1800., cx);
        cx.update(|cx| {
            let view = reader.read(cx);
            let next = view.continuous.as_ref().unwrap().following.front().unwrap();
            assert_eq!(next.start, first_end);
            assert!(view.scroll.0.borrow().base_handle.offset().y < px(0.));
            assert!(view.edit_snapshot().is_none());
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let view = reader.read(cx);
            let bounds = view.continuous.as_ref().unwrap().minimap.bounds();
            assert!(bounds.size.width > px(100.));
            let scroll = view.scroll.0.borrow().base_handle.clone();
            let maximum = scroll.max_offset().y;
            let visible = scroll.bounds().size.height;
            let start = bounds.origin + point(px(102.), bounds.size.height * 0.25);
            let target = bounds.origin + point(px(102.), bounds.size.height * 0.7);
            let expected = ((maximum + visible) * 0.7 - visible / 2.)
                .max(px(0.))
                .min(maximum);
            assert!(expected > px(0.));
            scroll.set_offset(point(px(-30.), scroll.offset().y));
            window.drag(start, target, cx);
            assert!((scroll.offset().y + expected).abs() < px(2.));
            assert_eq!(scroll.offset().x, px(-30.));
        })
        .unwrap();
        cx.run_until_parked();

        for _ in 0..16 {
            scroll(-1800., cx);
        }
        cx.update(|cx| {
            let view = reader.read(cx);
            let pages = &view.continuous.as_ref().unwrap().following;
            assert_eq!(pages.back().unwrap().end, total);
            assert!(view.page.start > 0);
            assert!(pages.len() < RETAINED_PAGES);
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("edit-current-text-page", cx);
            let edit = reader.read(cx).edit_snapshot().unwrap();
            assert!(edit.start > first_end);
            reader.update(cx, |view, cx| view.return_to_continuous(cx));
        })
        .unwrap();
        cx.run_until_parked();
        for _ in 0..16 {
            scroll(1800., cx);
        }
        cx.update(|cx| assert_eq!(reader.read(cx).page.start, 0));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("edit-current-text-page", cx);
            let view = reader.read(cx);
            assert_eq!(view.edit_snapshot().unwrap().end, first_end);
        })
        .unwrap();
    }
}
