use crate::app::reader_jobs::{self, JobClass, Priority};
use gpui_kit::{
    component::{ActiveTheme, Disableable, button::Button, h_flex, menu::ContextMenuExt, v_flex},
    prelude::FluentBuilder,
    *,
};
use std::ops::Range;
use superfile_services::paged::{PageSource, TextPage};

mod continuous;
mod file_find;
use continuous::ContinuousPages;

type PreviewAction = std::rc::Rc<dyn Fn(&mut App)>;

/// Virtual rows contain slices into one buffer, not one allocation per line.
/// Paging replaces the buffer, so browsing an unbounded file stays bounded.
pub(super) struct PagedReader {
    memory: superfile_core::resources::ResourceLease,
    fallback: Option<superfile_services::documents::ReadFailure>,
    suspended: bool,
    expanded: bool,
    resume_scroll: Point<Pixels>,
    suspended_offset: u64,
    text_scale: f32,
    pub source_editor: Option<super::source::SourceReader>,
    pub(super) json_controls: Option<WeakEntity<super::json_format::JsonFormat>>,
    pub controls_bottom: Pixels,
    pub return_to_preview: Option<PreviewAction>,
    pub saving: std::rc::Rc<std::cell::Cell<bool>>,
    page: TextPage,
    revision: u64,
    _source_owner: Option<superfile_services::work::CancelOnDrop>,
    report_source: Option<PageSource>,
    previous: Vec<u64>,
    task: Option<Task<()>>,
    error: Option<String>,
    scroll: UniformListScrollHandle,
    search_selection: Option<Range<u64>>,
    file_find: Option<file_find::FileFind>,
    restore_offset: Option<u64>,
    minimap: crate::views::minimap::ScrollMinimap,
    continuous: Option<ContinuousPages>,
}
impl PagedReader {
    pub fn new(page: TextPage, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let source_editor = page.source.is_editable().then(|| {
            let mut editor = super::source::SourceReader::new(
                &page.text,
                "plain",
                false,
                ScrollHandle::new(),
                window,
                cx,
            );
            if superfile_core::language_for_path(&page.path) != "plain" {
                editor.use_code_theme_for_page();
            }
            editor
        });
        if let Some(editor) = &source_editor {
            editor
                .find
                .update(cx, |find, cx| find.current_page(window, cx));
        }
        let continuous = source_editor.is_some() && (page.more || page.start > 0);
        let mut reader = Self::with_editor(page, source_editor);
        if continuous {
            reader.continuous = Some(ContinuousPages::default());
        }
        reader
    }
    pub fn readonly(page: TextPage) -> Self {
        Self::with_editor(page, None)
    }
    pub fn text_only(page: TextPage) -> Self {
        let mut view = Self::readonly(page);
        view.report_source = None;
        view
    }
    fn with_editor(mut page: TextPage, source_editor: Option<super::source::SourceReader>) -> Self {
        let memory_class = if source_editor.is_some() {
            superfile_core::resources::ResourceClass::State
        } else {
            superfile_core::resources::ResourceClass::Working
        };
        let mut reader = Self {
            memory: superfile_services::resources::pool().track(0, memory_class),
            fallback: page.fallback.take(),
            suspended: false,
            expanded: page.end.saturating_sub(page.start) > superfile_services::paged::PAGE_BYTES,
            resume_scroll: point(px(0.), px(0.)),
            suspended_offset: 0,
            text_scale: 1.,
            _source_owner: page.owner.take(),
            source_editor,
            json_controls: None,
            controls_bottom: px(16.),
            return_to_preview: None,
            saving: std::rc::Rc::new(std::cell::Cell::new(false)),
            report_source: page.source.is_generated().then(|| page.source.clone()),
            page,
            revision: 0,
            previous: Vec::new(),
            task: None,
            error: None,
            scroll: UniformListScrollHandle::new(),
            search_selection: None,
            file_find: None,
            restore_offset: None,
            minimap: Default::default(),
            continuous: None,
        };
        reader.account();
        reader
    }
    pub(super) fn mode_detail(&self) -> String {
        use superfile_services::locale::tr;
        let mode = if self.page.source.binary {
            "File bytes"
        } else if self.page.source.is_generated() {
            "Extracted document text"
        } else {
            "Paged source"
        };
        match &self.fallback {
            Some(reason) => format!(
                "{} · {} · {}",
                tr(mode),
                tr(reason.kind.label()),
                reason.detail
            ),
            None => tr(mode),
        }
    }
    pub(super) fn byte_range_label(&self) -> Option<String> {
        let page = &self.page;
        (page.source.binary && page.end > page.start).then(|| {
            superfile_services::locale::tr("Bytes {first}–{last}")
                .replace("{first}", &page.start.to_string())
                .replace("{last}", &(page.end - 1).to_string())
        })
    }

    fn set_text_scale(&mut self, scale: f32) {
        if self.text_scale == scale {
            return;
        }
        let ratio = scale / self.text_scale;
        self.text_scale = scale;
        let handle = self.scroll.0.borrow().base_handle.clone();
        let offset = handle.offset();
        handle.set_offset(point(offset.x * ratio, offset.y * ratio));
        self.resume_scroll.x *= ratio;
        self.resume_scroll.y *= ratio;
    }
    fn account(&mut self) {
        if self.continuous.is_none() && self.source_editor.is_some() {
            self.page.memory = None;
        }
        self.memory.resize(if self.page.memory.is_some() {
            0
        } else {
            (self.page.text.capacity()
                + self.page.rows.capacity() * std::mem::size_of::<Range<usize>>())
                as u64
        });
    }
    pub fn suspend(&mut self, cx: &App) {
        if let Some(find) = &mut self.file_find {
            find.cancel();
        }
        if self.active_source_editor().is_some() || self.suspended {
            return;
        }
        self.keep_visible_page();
        self.suspended_offset = self.visible_offset(cx);
        if !self.page.rows.is_empty() {
            self.resume_scroll = self.scroll.0.borrow().base_handle.offset();
        }
        self.task = None;
        self.suspended = true;
        self.page.text = String::new();
        self.page.rows = Vec::new();
        self.page.memory = None;
        self.page.widest_row = None;
        self.account();
    }
    pub fn resume(&mut self, cx: &mut Context<Self>) {
        if !self.suspended {
            return;
        }
        self.suspended = false;
        let source = self.page.source.clone();
        let start = self.page.start;
        let end = self.page.end;
        let continuous = self.continuous.is_some();
        let exact = self.continuous.as_ref().is_some_and(|pages| !pages.restart);
        let expanded = self.expanded;
        let stamp = (self.page.total, self.page.modified, self.page.identity);
        let (cancel, guard) = superfile_services::work::Cancellation::task();
        let work = reader_jobs::run(
            cx.background_executor().clone(),
            JobClass::Projection,
            Priority::Interactive,
            cancel,
            move |cancel| {
                let page = if exact {
                    source.read_segment_cancellable(start..end, cancel)?
                } else {
                    source.read_cancellable(start, expanded, cancel)?
                };
                anyhow::ensure!(
                    page.source.is_generated()
                        || (page.total, page.modified, page.identity) == stamp,
                    "File changed on disk. Reopen or refresh before paging."
                );
                Ok(page)
            },
        );
        self.task = Some(cx.spawn(async move |view, cx| {
            let _guard = guard;
            let result = work.await;
            let _ = view.update(cx, |view, cx| {
                view.task = None;
                match result {
                    Ok(page) => {
                        view.page = page;
                        if let Some(pages) = &mut view.continuous {
                            pages.restart = false;
                        }
                        view.error = None;
                        view.scroll
                            .0
                            .borrow()
                            .base_handle
                            .set_offset(view.resume_scroll);
                    }
                    Err(error) => {
                        view.suspended = continuous;
                        view.error = Some(format!("{error:#}"));
                    }
                }
                view.account();
                cx.notify();
            });
        }));
        cx.notify();
    }
    pub(super) fn can_move_to_window(&self) -> bool {
        self.task.is_none()
    }

    pub fn refresh_revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn active_source_editor(&self) -> Option<&super::source::SourceReader> {
        self.source_editor
            .as_ref()
            .filter(|_| self.continuous.is_none())
    }

    pub(super) fn text_region(&self) -> Option<superfile_services::text_statistics::TextRegion> {
        superfile_services::text_statistics::TextRegion::from_page(&self.page)
    }

    pub fn refresh_request(&self) -> Option<superfile_services::paged::PageRefresh> {
        self.active_source_editor()?;
        Some(superfile_services::paged::PageRefresh {
            source: self.page.source.clone(),
            start: self.page.start,
            total: self.page.total,
            modified: self.page.modified,
            identity: self.page.identity,
        })
    }
    pub fn request_save_before_preview(&mut self, cx: &mut Context<Self>) {
        self.error = Some(superfile_services::locale::tr(
            "Save this page before navigating.",
        ));
        cx.notify();
    }
    pub fn save_request(&mut self) -> Option<superfile_services::paged::PageEdit> {
        let request = self.edit_snapshot()?;
        self.saving.set(true);
        Some(request)
    }

    pub(super) fn edit_snapshot(&self) -> Option<superfile_services::paged::PageEdit> {
        self.active_source_editor()?;
        Some(superfile_services::paged::PageEdit {
            path: self.page.path.clone(),
            start: self.page.start,
            end: self.page.end,
            total: self.page.total,
            modified: self.page.modified,
            identity: self.page.identity,
            expected: self.page.text.clone(),
        })
    }
    pub fn saved(
        &mut self,
        text: String,
        saved: superfile_services::paged::PageSaved,
        cx: &mut Context<Self>,
    ) {
        self.revision += 1;
        self.saving.set(false);
        if let Some(editor) = &mut self.source_editor {
            editor.mark_saved(text.clone(), cx);
        }
        self.page.memory = None;
        self.page.text = text;
        self.page.end = saved.end;
        self.page.total = saved.total;
        self.page.modified = saved.modified;
        self.page.identity = saved.identity;
        self.account();
        cx.notify();
    }
    fn toggle_raw(&mut self, cx: &mut Context<Self>) {
        superfile_services::telemetry::track("paged_mode_changed", []);
        if self.task.is_some() {
            return;
        }
        let Some(report) = self.report_source.clone() else {
            return;
        };
        let source = if self.page.source.is_generated() {
            report.raw()
        } else {
            report
        };
        self.revision += 1;
        let telemetry_started = std::time::Instant::now();
        let (cancel, guard) = superfile_services::work::Cancellation::task();
        let work = reader_jobs::run(
            cx.background_executor().clone(),
            JobClass::Projection,
            Priority::Interactive,
            cancel,
            move |cancel| source.read_cancellable(0, false, cancel),
        );
        self.task = Some(cx.spawn(async move |view, cx| {
            let _guard = guard;
            let result = work.await;
            superfile_services::telemetry::result("paged_load", None, telemetry_started, &result);
            let _ = view.update(cx, |view, cx| {
                view.task = None;
                view.revision += 1;
                match result {
                    Ok(page) => {
                        view.page = page;
                        view.previous.clear();
                        view.expanded = false;
                        view.error = None;
                        view.scroll = UniformListScrollHandle::new();
                    }
                    Err(error) => {
                        superfile_services::telemetry::operation_failed("paged_load", None, &error);
                        view.error = Some(format!("{error:#}"));
                    }
                }
                view.account();
                cx.notify();
            });
        }));
        cx.notify();
    }
    pub(super) fn reading_position(
        &self,
        cx: &App,
    ) -> Option<superfile_core::session::ReadingPosition> {
        if self.page.source.is_generated() || self.page.source.binary {
            return None;
        }
        let offset = self.restore_offset.unwrap_or_else(|| {
            if self.suspended {
                self.suspended_offset
            } else {
                self.visible_offset(cx)
            }
        });
        (offset > 0).then_some(superfile_core::session::ReadingPosition::Paged { offset })
    }

    pub(super) fn restore_reading_position(&mut self, offset: u64, cx: &mut Context<Self>) {
        self.restore_offset = Some(offset);
        cx.notify();
    }

    pub(super) fn reveal_offset(
        &mut self,
        offset: u64,
        columns: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.page.source.binary || offset >= self.page.total {
            return;
        }
        if self
            .source_editor
            .as_ref()
            .is_some_and(|source| source.is_dirty())
        {
            return;
        }
        let start = if columns.start as u64 <= superfile_services::paged::PAGE_BYTES / 2 {
            offset.saturating_sub(columns.start as u64)
        } else {
            offset
        };
        let selection = offset..offset.saturating_add(columns.len() as u64);
        self.load_page(start, false, false, Some(selection), window, cx);
    }
    fn load(
        &mut self,
        start: u64,
        all: bool,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.load_page(start, all, back, None, window, cx);
    }

    fn load_page(
        &mut self,
        start: u64,
        all: bool,
        back: bool,
        selection: Option<Range<u64>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        superfile_services::telemetry::reader_feature(
            "paged",
            if all {
                "expand_page"
            } else if back {
                "previous_page"
            } else {
                "next_page"
            },
            [(
                "binary",
                superfile_services::telemetry::flag(self.page.source.binary),
            )],
        );
        if self.task.is_some() || self.saving.get() {
            return;
        }
        if self
            .source_editor
            .as_ref()
            .is_some_and(|editor| editor.is_dirty())
        {
            self.error = Some(superfile_services::locale::tr(
                "Save this page before navigating.",
            ));
            cx.notify();
            return;
        }
        let source = self.page.source.clone();
        let stamp = (self.page.total, self.page.modified, self.page.identity);
        self.revision += 1;
        let telemetry_started = std::time::Instant::now();
        let (cancel, guard) = superfile_services::work::Cancellation::task();
        self.task = Some(cx.spawn_in(window, async move |view, cx| {
            let _guard = guard;
            let result = reader_jobs::run(
                cx.background_executor().clone(),
                JobClass::Projection,
                Priority::Interactive,
                cancel,
                move |cancel| {
                    let page = source.read_cancellable(start, all, cancel)?;
                    anyhow::ensure!(
                        page.source.is_generated()
                            || (page.total, page.modified, page.identity) == stamp,
                        "File changed on disk. Reopen or refresh before paging."
                    );
                    Ok::<_, anyhow::Error>(page)
                },
            )
            .await;
            superfile_services::telemetry::result("paged_load", None, telemetry_started, &result);
            let _ = view.update_in(cx, |v, window, cx| {
                v.task = None;
                v.revision += 1;
                match result {
                    Ok(page) => {
                        if selection.is_some()
                            && let Some(pages) = &mut v.continuous
                        {
                            pages.following.clear();
                            v.previous.clear();
                        } else if back {
                            v.previous.pop();
                        } else if page.start != v.page.start {
                            v.previous.push(v.page.start);
                        }
                        v.search_selection = selection;
                        if let Some(editor) = &mut v.source_editor {
                            let selected = v.search_selection.as_ref().and_then(|range| {
                                visible_selection(&page, &(0..page.text.len()), range)
                            });
                            editor.edit.editor().update(cx, |state, cx| {
                                state.set_value(page.text.clone(), window, cx);
                                if let Some(range) = selected {
                                    state.set_selected_range(range, cx);
                                }
                            });
                            editor.mark_saved(page.text.clone(), cx);
                        }
                        v.page = page;
                        v.expanded = all;
                        v.error = None;
                        v.scroll = UniformListScrollHandle::new();
                        if let Some(range) = &v.search_selection {
                            let start = range.start.saturating_sub(v.page.start) as usize;
                            let row = v.page.rows.partition_point(|row| row.end <= start);
                            v.scroll.scroll_to_item(row, ScrollStrategy::Top);
                        }
                    }
                    Err(e) => {
                        superfile_services::telemetry::operation_failed("paged_load", None, &e);
                        v.error = Some(format!("{e:#}"));
                    }
                }
                v.account();
                cx.notify();
            });
        }));
        cx.notify();
    }
}
impl PagedReader {
    fn read_only_context_menu(&self, content: AnyElement, cx: &App) -> AnyElement {
        let Some(controls) = self.json_controls.as_ref().and_then(WeakEntity::upgrade) else {
            return content;
        };
        if controls.read(cx).menu(cx).is_none() {
            return content;
        }
        let controls = controls.downgrade();
        div()
            .size_full()
            .child(content)
            .context_menu(move |menu, _, cx| {
                let Some(controls) = controls.upgrade() else {
                    return menu;
                };
                match controls.read(cx).menu(cx) {
                    Some(actions) => actions.popup(menu, controls.downgrade()),
                    None => menu,
                }
            })
            .into_any_element()
    }
}

impl Render for PagedReader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(offset) = self.restore_offset
            && self.task.is_none()
            && !self.suspended
            && self.page.total > 0
        {
            self.restore_offset = None;
            if offset != self.page.start && offset < self.page.total {
                let entity = cx.entity().downgrade();
                window.defer(cx, move |window, cx| {
                    let _ =
                        entity.update(cx, |view, cx| view.reveal_offset(offset, 0..0, window, cx));
                });
            }
        }
        let find = self.file_find_bar(window, cx);
        let busy = self.task.is_some() || self.saving.get();
        let previous = self.previous.last().copied();
        let next = self.page.end;
        let base_size = crate::app::ui_font_size::reader_base(cx) * 0.875;
        let font_size = crate::app::text_zoom::font_size(base_size, cx);
        let scale = f32::from(font_size) / f32::from(base_size);
        self.set_text_scale(scale);
        let row_height = px(22.) * scale;
        if self.continuous.is_some() {
            let content = self.render_continuous(font_size, row_height, cx);
            return self.read_only_context_menu(
                v_flex()
                    .size_full()
                    .children(find)
                    .child(div().flex_1().min_h_0().child(content))
                    .into_any_element(),
                cx,
            );
        }
        let content = v_flex()
            .relative()
            .size_full()
            .min_h_0()
            .children(find)
            .children(self.error.iter().map(|e| {
                div()
                    .px_3()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(e.clone())
            }))
            .child(if let Some(editor) = &mut self.source_editor {
                editor.render(cx)
            } else {
                let weak = cx.entity().downgrade();
                let minimap = self.minimap.render(
                    self.page.rows.len(),
                    self.scroll.0.borrow().base_handle.clone(),
                    move |row, cx| {
                        let reader = weak.upgrade()?;
                        let page = &reader.read(cx).page;
                        Some(crate::views::minimap::row_shape(
                            &page.text[page.rows.get(row)?.clone()],
                        ))
                    },
                    cx,
                );
                h_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "large-text",
                            self.page.rows.len()
                                + ((f32::from(self.controls_bottom) + 64.) / f32::from(row_height))
                                    .ceil() as usize,
                            cx.processor(move |v, range: Range<usize>, _, cx| {
                                range
                                    .map(|i| {
                                        if i >= v.page.rows.len() {
                                            return div().h(row_height);
                                        }
                                        v.display_row(
                                            &v.page,
                                            &v.page.rows[i],
                                            row_height,
                                            font_size,
                                            cx,
                                        )
                                    })
                                    .collect()
                            }),
                        )
                        .with_width_from_item(self.page.widest_row)
                        .with_horizontal_sizing_behavior(
                            ListHorizontalSizingBehavior::Unconstrained,
                        )
                        .track_scroll(&self.scroll)
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .min_w_0(),
                    )
                    .child(minimap)
                    .into_any_element()
            })
            .child(super::controls::floating_at(
                "paged-controls",
                h_flex()
                    .px_0()
                    .py_0()
                    .gap_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(div().min_w_0().truncate().child(format!(
                        "{} · bytes {}–{} / {}{}",
                        superfile_services::locale::tr(if self.source_editor.is_some() {
                            "Editable page"
                        } else {
                            "Read-only preview"
                        }),
                        self.page.start,
                        self.page.end,
                        self.page.total,
                        if self.page.total_known { "" } else { "+" }
                    )))
                    .when(self.error.is_some(), |bar| {
                        bar.child(
                            Button::new("retry-reader-page")
                                .label(superfile_services::locale::tr("Retry"))
                                .disabled(busy)
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.load(view.page.start, view.expanded, false, window, cx);
                                })),
                        )
                    })
                    .when_some(self.return_to_preview.clone(), |bar, action| {
                        bar.child(
                            Button::new("page-return-preview")
                                .label(superfile_services::locale::tr("Preview"))
                                .on_click(move |_, _, cx| action(cx)),
                        )
                    })
                    .when(self.source_editor.is_none(), |bar| {
                        bar.child(
                            crate::views::icon_button(
                                "copy-reader-page",
                                gpui_kit::assets::IconName::Copy,
                                superfile_services::locale::tr("Copy page"),
                            )
                            .disabled(busy)
                            .on_click(cx.listener(|view, _, _, cx| {
                                superfile_services::telemetry::reader_feature(
                                    "paged",
                                    "copy_page",
                                    [],
                                );
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    view.page.text.clone(),
                                ));
                            })),
                        )
                    })
                    .when(
                        self.source_editor.is_some() && (self.page.more || self.page.start > 0),
                        |bar| {
                            bar.child(
                                Button::new("return-to-continuous-scroll")
                                    .label(superfile_services::locale::tr("Continuous scroll"))
                                    .disabled(busy)
                                    .on_click(
                                        cx.listener(|view, _, _, cx| view.return_to_continuous(cx)),
                                    ),
                            )
                        },
                    )
                    .when(self.report_source.is_some(), |bar| {
                        bar.child(
                            Button::new("page-raw")
                                .label(superfile_services::locale::tr(
                                    if self.page.source.is_generated() {
                                        "File bytes"
                                    } else {
                                        "Report"
                                    },
                                ))
                                .disabled(busy)
                                .on_click(cx.listener(|view, _, _, cx| view.toggle_raw(cx))),
                        )
                    })
                    .child(
                        crate::views::icon_button(
                            "page-back",
                            gpui_kit::assets::IconName::ChevronLeft,
                            superfile_services::locale::tr("Previous"),
                        )
                        .disabled(busy || previous.is_none())
                        .on_click(cx.listener(move |v, _, w, cx| {
                            if let Some(offset) = previous {
                                v.load(offset, false, true, w, cx);
                            }
                        })),
                    )
                    .child(
                        crate::views::icon_button(
                            "page-next",
                            gpui_kit::assets::IconName::ChevronRight,
                            superfile_services::locale::tr("Next page"),
                        )
                        .disabled(busy || !self.page.more)
                        .on_click(
                            cx.listener(move |v, _, w, cx| v.load(next, false, false, w, cx)),
                        ),
                    )
                    .child(
                        Button::new("page-all")
                            .label(superfile_services::locale::tr("Expand this page"))
                            .disabled(
                                busy || self.page.source.binary
                                    || (self.page.start == 0 && !self.page.more),
                            )
                            .on_click(
                                cx.listener(|v, _, w, cx| v.load(v.page.start, true, false, w, cx)),
                            ),
                    ),
                self.controls_bottom,
                cx,
            ))
            .into_any_element();
        if self.source_editor.is_some() {
            content
        } else {
            self.read_only_context_menu(content, cx)
        }
    }
}

impl PagedReader {
    pub(super) fn display_row(
        &self,
        page: &TextPage,
        row: &Range<usize>,
        row_height: Pixels,
        font_size: Pixels,
        cx: &App,
    ) -> Div {
        let highlight = self
            .search_selection
            .as_ref()
            .and_then(|range| visible_selection(page, row, range))
            .map(|range| {
                (
                    range,
                    HighlightStyle {
                        background_color: Some(cx.theme().selection),
                        ..Default::default()
                    },
                )
            });
        source_row(row_height, font_size, cx)
            .child(StyledText::new(page.text[row.clone()].to_owned()).with_highlights(highlight))
    }
}
fn visible_selection(
    page: &TextPage,
    row: &Range<usize>,
    selection: &Range<u64>,
) -> Option<Range<usize>> {
    let start = row
        .start
        .max(selection.start.saturating_sub(page.start) as usize);
    let end = row.end.min(selection.end.checked_sub(page.start)? as usize);
    if start >= end {
        return None;
    }
    page.text
        .get(start..end)
        .map(|_| (start - row.start)..(end - row.start))
}

fn source_row(row_height: Pixels, font_size: Pixels, cx: &App) -> Div {
    div()
        .h(row_height)
        .px_3()
        .text_size(font_size)
        .font_family(crate::app::editor_font::family(cx))
        .whitespace_nowrap()
        .text_color(super::editor_ink(cx))
}

#[cfg(test)]
mod tests {
    use super::PagedReader;
    use gpui_kit::{AppContext, TestAppContext, point, px};

    #[gpui_kit::test]
    fn paged_search_selects_an_offscreen_match_and_restores_its_offset(cx: &mut TestAppContext) {
        use gpui_kit::{WindowOptions, test::TestWindowExt};
        use superfile_core::session::ReadingPosition;
        use superfile_services::paged::{PAGE_BYTES, read_page};
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("source.txt");
        let prefix = "a\n".repeat(PAGE_BYTES as usize);
        let offset = prefix.len() as u64;
        std::fs::write(&path, format!("{prefix}match 中文\nend\n")).unwrap();
        let (handle, reader) = cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| PagedReader::readonly(read_page(&path, 0, false).unwrap()))
            })
            .unwrap()
        });
        cx.update_window(handle, |_, window, cx| {
            reader.update(cx, |view, cx| view.find_in_active_source(window, cx));
            window.render_frame(cx);
            window.input("中文", cx);
            window.click("page-find-next", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let match_offset = offset + "match ".len() as u64;
        cx.update_window(handle, |_, window, cx| {
            let view = reader.read(cx);
            assert_eq!(
                view.search_selection,
                Some(match_offset..match_offset + "中文".len() as u64)
            );
            assert_eq!(view.page.start, match_offset);
            let Some(ReadingPosition::Paged { offset }) = view.reading_position(cx) else {
                panic!("expected a persisted page offset");
            };
            reader.update(cx, |view, cx| {
                view.page = read_page(&path, 0, false).unwrap();
                view.file_find = None;
                view.search_selection = None;
                view.restore_reading_position(offset, cx);
            });
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| reader.read(cx).page.start), match_offset);
    }

    #[gpui_kit::test]
    fn cancelled_restoration_preserves_generated_source_and_position(cx: &mut TestAppContext) {
        let content = "αβ\n".repeat(512);
        let original = superfile_services::paged::text_value(
            &content,
            &superfile_services::work::Cancellation::default(),
        )
        .unwrap();
        let page = original.source.read(140, false).unwrap();
        let expected = page.text.clone();
        drop(original);
        let offset = point(px(0.), px(-64.));
        let view = cx.update(|cx| {
            cx.new(|_| {
                let mut view = PagedReader::readonly(page);
                view.previous.push(0);
                view.scroll.0.borrow().base_handle.set_offset(offset);
                view.account();
                view
            })
        });
        cx.update(|cx| {
            view.update(cx, |view, cx| {
                assert!(
                    view.page
                        .memory
                        .as_ref()
                        .is_some_and(|memory| memory.bytes() > 0)
                );
                view.suspend(cx);
                assert!(view.page.memory.is_none());
                view.resume(cx);
                view.suspend(cx);
                view.resume(cx);
            })
        });
        cx.run_until_parked();
        cx.update(|cx| {
            let view = view.read(cx);
            assert!(view.error.is_none(), "{:?}", view.error);
            assert_eq!(view.page.start, 140);
            assert_eq!(view.page.text, expected);
            assert_eq!(view.previous, [0]);
            assert_eq!(view.scroll.0.borrow().base_handle.offset(), offset);
            assert!(
                view.page
                    .memory
                    .as_ref()
                    .is_some_and(|memory| memory.bytes() > 0)
            );
        });
    }
}
