use super::*;
use gpui_kit::component::{
    ActiveTheme, Disableable, Sizable,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
};
use std::{cell::Cell, ops::Range, rc::Rc};
use superfile_services::pdf::{PageText, PdfMatches};

#[derive(Default)]
pub(super) struct Controls {
    pub visible: bool,
    pub(super) query: Option<Entity<InputState>>,
    page_input: Option<Entity<InputState>>,
    page: Option<usize>,
    text: Option<Arc<PageText>>,
    selection: Option<(usize, usize)>,
    layer_task: Option<Task<()>>,
    search_for: String,
    search_task: Option<Task<()>>,
    outline_task: Option<Task<()>>,
    outline: Option<Arc<Vec<(String, usize)>>>,
    pub(super) matches: Option<PdfMatches>,
    active_match: usize,
    pub(super) error: Option<String>,
    subscriptions: Vec<Subscription>,
}

impl PdfReader {
    pub(in crate::views::reader) fn show_find(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tools.visible = true;
        if self.tools.query.is_none() {
            let query = cx.new(|cx| InputState::new(window, cx));
            let page = cx.new(|cx| InputState::new(window, cx));
            self.tools.subscriptions.push(cx.subscribe(
                &query,
                |view, input, event, cx| match event {
                    InputEvent::Change
                        if view.tools.search_for.as_str() != input.read(cx).value().as_ref() =>
                    {
                        view.tools.search_task = None;
                        view.tools.matches = None;
                        view.tools.error = None;
                        cx.notify();
                    }
                    InputEvent::PressEnter { shift, .. } => view.find_next(*shift, cx),
                    _ => {}
                },
            ));
            self.tools
                .subscriptions
                .push(cx.subscribe(&page, |view, _, event, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        view.go_to_page(cx);
                    }
                }));
            self.tools.query = Some(query);
            self.tools.page_input = Some(page);
        }
        self.tools
            .query
            .as_ref()
            .unwrap()
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub(super) fn hide_tools(&mut self, cx: &mut Context<Self>) {
        self.tools.visible = false;
        self.tools.page = None;
        self.tools.text = None;
        self.tools.layer_task = None;
        self.tools.search_task = None;
        self.tools.outline_task = None;
        cx.notify();
    }

    fn go_to_page(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = self
            .tools
            .page_input
            .as_ref()
            .and_then(|input| input.read(cx).value().trim().parse::<usize>().ok())
            && page > 0
            && page <= self.page_count()
        {
            self.jump(page - 1, cx);
        }
    }

    fn find_next(&mut self, previous: bool, cx: &mut Context<Self>) {
        let Some(query) = self
            .tools
            .query
            .as_ref()
            .map(|input| input.read(cx).value().to_string())
        else {
            return;
        };
        if query != self.tools.search_for {
            self.tools.matches = None;
            self.tools.search_task = None;
        }
        if let Some(found) = &self.tools.matches {
            let count = found.locations.len();
            if count > 0 {
                self.tools.active_match =
                    (self.tools.active_match + if previous { count - 1 } else { 1 }) % count;
                self.jump(found.locations[self.tools.active_match].0, cx);
            }
            return;
        }
        let Some(doc) = self.document.clone() else {
            return;
        };
        if query.trim().is_empty() || self.tools.search_task.is_some() {
            return;
        }
        self.tools.search_for.clone_from(&query);
        let (cancel, guard) = Cancellation::task();
        let work = reader_jobs::run(
            cx.background_executor().clone(),
            JobClass::Projection,
            Priority::Interactive,
            cancel,
            move |cancel| doc.find_text(&query, cancel),
        );
        self.tools.search_task = Some(cx.spawn(async move |view, cx| {
            let _guard = guard;
            let result = work.await;
            let _ = view.update(cx, |view, cx| {
                view.tools.search_task = None;
                match result {
                    Ok(found) => {
                        view.tools.active_match = 0;
                        if let Some((page, _)) = found.locations.first() {
                            view.jump(*page, cx);
                        }
                        view.tools.matches = Some(found);
                    }
                    Err(error) => view.tools.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn load_layer(&mut self, page: usize, cx: &mut Context<Self>) {
        if self.tools.page == Some(page) {
            return;
        }
        let Some(doc) = self.document.clone() else {
            return;
        };
        self.tools.page = Some(page);
        self.tools.text = None;
        self.tools.selection = None;
        self.tools.error = None;
        let (cancel, guard) = Cancellation::task();
        let work = reader_jobs::run(
            cx.background_executor().clone(),
            JobClass::Projection,
            Priority::Viewport,
            cancel,
            move |cancel| doc.page_text(page, cancel),
        );
        self.tools.layer_task = Some(cx.spawn(async move |view, cx| {
            let _guard = guard;
            let result = work.await;
            let _ = view.update(cx, |view, cx| {
                if view.tools.page != Some(page) {
                    return;
                }
                view.tools.layer_task = None;
                match result {
                    Ok(text) => view.tools.text = Some(Arc::new(text)),
                    Err(error) => view.tools.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn load_outline(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.document.clone() else {
            return;
        };
        if self.tools.outline_task.is_some() {
            return;
        }
        let (cancel, guard) = Cancellation::task();
        let work = reader_jobs::run(
            cx.background_executor().clone(),
            JobClass::Projection,
            Priority::Interactive,
            cancel,
            move |cancel| doc.outline(cancel),
        );
        self.tools.outline_task = Some(cx.spawn(async move |view, cx| {
            let _guard = guard;
            let result = work.await;
            let _ = view.update(cx, |view, cx| {
                view.tools.outline_task = None;
                match result {
                    Ok(outline) => view.tools.outline = Some(Arc::new(outline)),
                    Err(error) => view.tools.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn copy_selection(&self, cx: &mut App) -> bool {
        if let Some(text) = &self.tools.text
            && let Some(range) = self.selected()
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text.text_of(range)));
            return true;
        }
        false
    }

    fn selected(&self) -> Option<Range<usize>> {
        self.tools.selection.map(|(a, b)| a.min(b)..a.max(b) + 1)
    }

    pub(super) fn text_layer(
        &self,
        page: usize,
        width: Pixels,
        doc: &PdfDocument,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.tools.visible || self.tools.page != Some(page) {
            return None;
        }
        let text = self.tools.text.as_ref().filter(|text| !text.is_empty())?;
        let scale = f32::from(width) / doc.page_size(page)?.0;
        let found = self
            .tools
            .matches
            .as_ref()
            .and_then(|found| found.locations.get(self.tools.active_match))
            .filter(|(index, _)| *index == page)
            .map(|(_, range)| range.clone());
        let mut rects = Vec::new();
        for (range, color) in [
            (found, cx.theme().yellow.opacity(0.5)),
            (self.selected(), cx.theme().blue.opacity(0.4)),
        ] {
            if let Some(range) = range {
                rects.extend(text.line_rects(range).into_iter().map(|rect| (rect, color)));
            }
        }
        let origin = Rc::new(Cell::new(Point::default()));
        let painted = origin.clone();
        let hit = move |position: Point<Pixels>, text: &PageText| {
            let at = position - origin.get();
            text.nearest(f32::from(at.x) / scale, f32::from(at.y) / scale)
        };
        let drag = hit.clone();
        Some(
            div()
                .absolute()
                .inset_0()
                .cursor_text()
                .child(
                    canvas(
                        move |bounds, _, _| painted.set(bounds.origin),
                        move |bounds, (), window, _| {
                            for ([x0, y0, x1, y1], color) in &rects {
                                window.paint_quad(fill(
                                    Bounds::new(
                                        bounds.origin + point(px(*x0 * scale), px(*y0 * scale)),
                                        size(px((*x1 - *x0) * scale), px((*y1 - *y0) * scale)),
                                    ),
                                    *color,
                                ));
                            }
                        },
                    )
                    .size_full(),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                        window.focus(&view.focus, cx);
                        if let Some(text) = &view.tools.text
                            && let Some(i) = hit(event.position, text)
                        {
                            view.tools.selection = if event.click_count >= 2 {
                                text.word_at(i)
                            } else {
                                Some((i, i))
                            };
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }),
                )
                .on_mouse_move(cx.listener(move |view, event: &MouseMoveEvent, _, cx| {
                    if event.pressed_button == Some(MouseButton::Left)
                        && let Some((anchor, _)) = view.tools.selection
                        && let Some(text) = &view.tools.text
                        && let Some(i) = drag(event.position, text)
                    {
                        view.tools.selection = Some((anchor, i));
                        cx.notify();
                    }
                }))
                .into_any_element(),
        )
    }

    pub(super) fn render_tools(
        &mut self,
        page: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.load_layer(page, cx);
        let query = self.tools.query.as_ref().unwrap();
        let jump = self.tools.page_input.as_ref().unwrap();
        crate::views::sync_input_placeholder(query, tr("Find"), window, cx);
        crate::views::sync_input_placeholder(jump, tr("Go to page"), window, cx);
        let mut bar = h_flex()
            .gap_1()
            .p_1()
            .flex_wrap()
            .child(div().w(px(135.)).child(Input::new(query).small()))
            .child(
                Button::new("pdf-match-prev")
                    .small()
                    .label("‹")
                    .tooltip(tr("Previous match"))
                    .on_click(cx.listener(|v, _, _, cx| v.find_next(true, cx))),
            )
            .child(
                Button::new("pdf-match-next")
                    .small()
                    .label("›")
                    .tooltip(tr("Next match"))
                    .on_click(cx.listener(|v, _, _, cx| v.find_next(false, cx))),
            )
            .child(div().w(px(94.)).child(Input::new(jump).small()))
            .child(
                Button::new("pdf-jump")
                    .small()
                    .label(tr("Go"))
                    .on_click(cx.listener(|v, _, _, cx| v.go_to_page(cx))),
            )
            .child(
                Button::new("pdf-copy-text")
                    .small()
                    .label(tr(if self.tools.selection.is_some() {
                        "Copy selection"
                    } else {
                        "Copy page text"
                    }))
                    .disabled(self.tools.text.as_ref().is_none_or(|text| text.is_empty()))
                    .on_click(cx.listener(|view, _, _, cx| {
                        if let Some(text) = &view.tools.text {
                            let content = view
                                .selected()
                                .map_or_else(|| text.plain_text(), |range| text.text_of(range));
                            cx.write_to_clipboard(ClipboardItem::new_string(content));
                        }
                    })),
            );
        let outline = Button::new("pdf-outline").small().label(tr("Outline"));
        if let Some(entries) = self.tools.outline.clone() {
            let reader = cx.entity().downgrade();
            bar = bar.child(outline.disabled(entries.is_empty()).dropdown_menu(
                move |mut menu, _, _| {
                    for (title, page) in entries.iter() {
                        let page = *page;
                        let reader = reader.clone();
                        menu = menu.item(PopupMenuItem::new(title.clone()).on_click(
                            move |_, _, cx| {
                                let _ = reader.update(cx, |view, cx| view.jump(page, cx));
                            },
                        ));
                    }
                    menu
                },
            ));
        } else {
            bar = bar.child(
                outline
                    .disabled(self.tools.outline_task.is_some())
                    .on_click(cx.listener(|v, _, _, cx| v.load_outline(cx))),
            );
        }
        if let Some(found) = &self.tools.matches {
            let count = found.locations.len();
            bar = bar.child(format!(
                "{} / {count}{}",
                if count == 0 {
                    0
                } else {
                    self.tools.active_match + 1
                },
                if found.incomplete { "+" } else { "" }
            ));
        } else if self.tools.search_task.is_some() {
            bar = bar.child(tr("Searching…"));
        }
        if let Some(error) = &self.tools.error {
            bar = bar.child(tr(error));
        }
        if self.tools.text.as_ref().is_some_and(|t| t.is_empty()) {
            bar = bar.child(tr("No text layer on this page"));
        }
        bar.into_any_element()
    }
}
