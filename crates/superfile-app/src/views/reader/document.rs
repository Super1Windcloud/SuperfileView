//! Documents rendered with the same GPUI components on every desktop platform.
mod office_editor;
mod word;

use crate::app::reader_jobs::{self, JobClass, Priority};
use gpui_kit::{
    base::{TextView, TextViewState, TextViewStyle},
    component::{ActiveTheme, button::Button, h_flex, v_flex},
    *,
};
use std::{cell::Cell, ops::Deref, path::PathBuf, rc::Rc};
use superfile_services::{
    rich_documents::{self, PreparedDocument},
    work::Cancellation,
};

pub(super) struct DocumentReader {
    path: PathBuf,
    folder: bool,
    shuffle: bool,
    office_locked: bool,
    office_permission: Cancellation,
    office_guard: Option<Rc<superfile_services::work::CancelOnDrop>>,
    office_writing: Rc<Cell<bool>>,
    office_pending_input: Rc<Cell<bool>>,
    office_write: Option<Task<()>>,
    task: Option<Task<()>>,
    prepared: Option<PreparedDocument>,
    state: Option<Entity<TextViewState>>,
    word: Option<word::WordView>,
    table: Option<Entity<super::sqlite::SqliteReader>>,
    pdf: Option<Entity<super::pdf::PdfReader>>,
    page_file: Option<rich_documents::DocumentPages>,
    reading_text: bool,
    database: Option<PathBuf>,
    images_database: Option<PathBuf>,
    find: Option<Entity<super::find::FindBar>>,
    error: Option<String>,
    history: Vec<u64>,
    html_open: Option<super::OpenLink>,
    _subscription: Option<Subscription>,
}
impl DocumentReader {
    fn empty(path: PathBuf) -> Self {
        let (permission, guard) = Cancellation::task();
        Self {
            office_locked: false,
            office_permission: permission,
            office_guard: Some(Rc::new(guard)),
            office_writing: Rc::new(Cell::new(false)),
            office_pending_input: Rc::new(Cell::new(false)),
            office_write: None,
            path,
            folder: false,
            shuffle: false,
            task: None,
            prepared: None,
            state: None,
            word: None,
            table: None,
            pdf: None,
            page_file: None,
            reading_text: false,
            database: None,
            images_database: None,
            find: None,
            error: None,
            history: Vec::new(),
            html_open: None,
            _subscription: None,
        }
    }
    pub fn html(
        path: PathBuf,
        text: Option<String>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut reader = Self::empty(path);
        if let Some(text) = text {
            reader.set_text(&text, true, cx);
        } else {
            reader.open(cx);
        }
        reader
    }
    pub fn table(path: PathBuf, database: PathBuf) -> Self {
        let mut reader = Self::empty(path);
        reader.database = Some(database);
        reader
    }
    pub fn new(path: PathBuf, folder: bool, shuffle: bool, cx: &mut Context<Self>) -> Self {
        let mut reader = Self::empty(path);
        if reader
            .path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
        {
            reader.pdf = Some(cx.new(|cx| super::pdf::PdfReader::new(reader.path.clone(), cx)));
        }
        reader.folder = folder;
        reader.shuffle = shuffle;
        reader.open(cx);
        reader
    }
    pub fn new_paused(path: PathBuf, folder: bool, shuffle: bool, cx: &mut Context<Self>) -> Self {
        Self::new(path, folder, shuffle, cx)
    }
    fn set_text(&mut self, text: &str, html: bool, cx: &mut Context<Self>) {
        let (marked, _) = superfile_services::markup_highlights::preview(text, html);
        let text = marked.as_ref();
        if let Some(state) = &self.state {
            state.update(cx, |state, cx| state.set_text(text, cx));
        } else {
            let state = cx.new(|cx| {
                if html {
                    TextViewState::html(text, cx)
                } else {
                    TextViewState::markdown(text, cx)
                }
            });
            self._subscription = Some(cx.observe(&state, |_, _, cx| cx.notify()));
            self.state = Some(state);
        }
    }
    fn reload_office(&mut self, cx: &mut Context<Self>) {
        self.task = None;
        self.prepared = None;
        self.word = None;
        self.table = None;
        self.database = None;
        self.images_database = None;
        self.pdf = None;
        self.page_file = None;
        self.state = None;
        self.find = None;
        self.error = None;
        self.history.clear();
        self.open(cx);
        cx.notify();
    }
    pub fn reload_html_file(&mut self, cx: &mut Context<Self>) {
        self.prepared = None;
        self.state = None;
        self.open(cx);
    }
    pub fn set_html_open(&mut self, open: super::OpenLink) {
        self.html_open = Some(open);
    }
    pub fn reveal_html_anchor(&mut self, _anchor: &str) {}
    pub fn playlist_shuffle(&self) -> Option<bool> {
        self.folder.then_some(self.shuffle)
    }
    pub fn can_find(&self) -> bool {
        self.word.is_some() || self.state.is_some() || self.pdf.is_some()
    }
    pub(super) fn hide(&mut self) {
        self.task = None;
    }
    pub(super) fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if let Some(word) = &self.word {
            if !active {
                word.suspend(cx);
            }
            return;
        }
        if let Some(pdf) = &self.pdf
            && !self.reading_text
        {
            pdf.update(cx, |pdf, cx| pdf.set_active(active, cx));
            return;
        }
        if active {
            self.open(cx);
        } else {
            self.hide();
        }
    }
    pub(super) fn open(&mut self, cx: &mut Context<Self>) {
        if self.pdf.is_some() && !self.reading_text {
            return;
        }
        if self.task.is_some()
            || self.prepared.is_some()
            || self.state.is_some()
            || self.word.is_some()
            || self.database.is_some()
        {
            return;
        }
        self.error = None;
        let path = self.path.clone();
        let reading_text = self.reading_text;
        let (cancel, guard) = Cancellation::task();
        let work = reader_jobs::run(
            cx.background_executor().clone(),
            JobClass::Projection,
            Priority::Interactive,
            cancel,
            move |cancel| {
                if reading_text {
                    rich_documents::read_document_text(&path, cancel)
                } else {
                    rich_documents::prepare(&path, cancel)
                }
            },
        );
        self.task = Some(cx.spawn(async move |view, cx| {
            let _guard = guard;
            let result = work.await;
            let _ = view.update(cx, |view, cx| {
                view.task = None;
                match result {
                    Ok(PreparedDocument::Word(document)) => {
                        view.word = Some(word::WordView::new(document, cx));
                    }
                    Ok(PreparedDocument::Pages(path)) => {
                        view.pdf =
                            Some(cx.new(|cx| super::pdf::PdfReader::new(path.to_path_buf(), cx)));
                        view.page_file = Some(path);
                    }
                    Ok(PreparedDocument::Text { page, html }) => {
                        view.set_text(&page.text, html, cx);
                        view.prepared = Some(PreparedDocument::Text { page, html });
                    }
                    Ok(PreparedDocument::Workbook(book)) => {
                        view.database = Some(book.database.clone());
                        view.images_database = book.images_database.clone();
                        view.prepared = Some(PreparedDocument::Workbook(book));
                    }
                    Err(error) => view.error = Some(format!("{error:#}")),
                }
                cx.notify();
            });
        }));
    }
    fn page(&mut self, start: u64, back: bool, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        let Some(PreparedDocument::Text { page, html }) = &self.prepared else {
            return;
        };
        let old_start = page.start;
        let html = *html;
        let source = page.source.clone();
        let (cancel, guard) = Cancellation::task();
        let work = reader_jobs::run(
            cx.background_executor().clone(),
            JobClass::Projection,
            Priority::Interactive,
            cancel,
            move |cancel| source.read_cancellable(start, false, cancel),
        );
        self.task = Some(cx.spawn(async move |view, cx| {
            let _guard = guard;
            let result = work.await;
            let _ = view.update(cx, |view, cx| {
                view.task = None;
                match result {
                    Ok(page) => {
                        if back {
                            view.history.pop();
                        } else {
                            view.history.push(old_start);
                        }
                        view.set_text(&page.text, html, cx);
                        view.prepared = Some(PreparedDocument::Text { page, html });
                        view.error = None;
                    }
                    Err(error) => view.error = Some(format!("{error:#}")),
                }
                cx.notify();
            });
        }));
    }
    pub(super) fn show_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pdf) = &self.pdf
            && !self.reading_text
        {
            pdf.update(cx, |view, cx| view.show_find(window, cx));
            return;
        }
        if self.find.is_none() {
            let target = self
                .word
                .as_ref()
                .map(|word| word.search_target(cx))
                .or_else(|| self.state.clone().map(super::find::Target::Preview));
            if let Some(target) = target {
                let find = cx.new(|cx| super::find::FindBar::new(target, window, cx));
                if self.word.is_some() {
                    cx.observe(&find, |_, _, cx| cx.notify()).detach();
                }
                self.find = Some(find);
            }
        }
        if let Some(find) = &self.find {
            find.update(cx, |find, cx| find.show(false, window, cx));
        }
    }
}
impl DocumentReader {
    fn render_content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(word) = &self.word {
            return v_flex()
                .size_full()
                .min_h_0()
                .children(self.find.clone())
                .child(div().flex_1().min_h_0().w_full().child(word.render(cx)))
                .into_any_element();
        }
        if let Some(pdf) = &self.pdf
            && !self.reading_text
        {
            return pdf.clone().into_any_element();
        }
        if self.table.is_none()
            && let Some(path) = self.database.clone()
        {
            let images_database = self.images_database.clone();
            self.table = Some(cx.new(|cx| {
                super::sqlite::SqliteReader::for_workbook(path, images_database, window, cx)
            }));
        }
        if let Some(table) = &self.table {
            return table.clone().into_any_element();
        }
        if let Some(state) = self.state.clone() {
            let back = self.history.last().copied();
            let next = match &self.prepared {
                Some(PreparedDocument::Text { page, .. }) if page.more => Some(page.end),
                _ => None,
            };
            let base = url::Url::from_file_path(&self.path).ok();
            let open = self.html_open.clone();
            let base_size = crate::app::ui_font_size::reader_base(cx);
            let font_size = crate::app::text_zoom::font_size(base_size, cx);
            let style = super::scaled_rich_text_style(
                TextViewStyle::from_theme(&gpui_kit::base::Theme::global(cx))
                    .with_foreground(super::editor_ink(cx)),
                f32::from(font_size) / f32::from(base_size),
                cx.theme().mono_font_size,
            );
            let text = TextView::new(&state)
                .text_size(font_size)
                .style(style)
                .scrollable(true)
                .size_full()
                .px_6()
                .py_4()
                .on_link_click(move |href, _, window, cx| {
                    if let (Some(base), Some(open)) = (&base, &open) {
                        super::markup::follow_link(base, open, href, window, cx);
                    }
                });
            let mut body = v_flex().size_full().min_h_0();
            if let Some(find) = &self.find {
                body = body.child(find.clone());
            }
            body = body.child(div().flex_1().min_h_0().child(text));
            if back.is_some() || next.is_some() {
                let mut controls = h_flex().gap_2().p_2();
                if let Some(start) = back {
                    controls = controls.child(
                        Button::new("document-previous")
                            .label(superfile_services::locale::tr("Previous page"))
                            .on_click(
                                cx.listener(move |view, _, _, cx| view.page(start, true, cx)),
                            ),
                    );
                }
                if let Some(start) = next {
                    controls = controls.child(
                        Button::new("document-next")
                            .label(superfile_services::locale::tr("Next page"))
                            .on_click(
                                cx.listener(move |view, _, _, cx| view.page(start, false, cx)),
                            ),
                    );
                }
                body = body.child(controls);
            }
            return body.into_any_element();
        }
        if let Some(error) = &self.error {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .p_6()
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(error.clone()),
                )
                .child(
                    Button::new("retry-document")
                        .label(superfile_services::locale::tr("Retry"))
                        .on_click(cx.listener(|view, _, _, cx| view.open(cx))),
                )
                .into_any_element();
        }
        super::preview_loading(cx)
    }
}
impl Render for DocumentReader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.render_content(window, cx);
        let content =
            if superfile_services::office_edit::supports(&self.path) && !self.office_locked {
                v_flex()
                    .size_full()
                    .min_h_0()
                    .child(
                        h_flex().child(
                            Button::new("edit-office-original")
                                .label(superfile_services::locale::tr("Edit original document"))
                                .on_click(cx.listener(|view, _, window, cx| {
                                    if !view.office_locked {
                                        office_editor::open(
                                            view.path.clone(),
                                            cx.entity().downgrade(),
                                            view.office_pending_input.clone(),
                                            window,
                                            cx,
                                        );
                                    }
                                })),
                        ),
                    )
                    .child(div().flex_1().min_h_0().w_full().child(content))
                    .into_any_element()
            } else {
                content
            };
        if matches!(self.prepared, Some(PreparedDocument::Text { .. }))
            && self
                .path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("docx"))
        {
            return v_flex()
                .size_full()
                .min_h_0()
                .child(
                    h_flex()
                        .gap_2()
                        .px_3()
                        .py_1()
                        .text_sm()
                        .child(superfile_services::locale::tr(
                            "Word formatting could not be loaded. Showing extracted text.",
                        ))
                        .child(
                            Button::new("retry-word-layout")
                                .label(superfile_services::locale::tr("Retry"))
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.prepared = None;
                                    view.state = None;
                                    view.find = None;
                                    view.history.clear();
                                    view._subscription = None;
                                    view.open(cx);
                                    cx.notify();
                                })),
                        ),
                )
                .child(div().flex_1().min_h_0().child(content))
                .into_any_element();
        }
        if self.page_file.is_none() || !rich_documents::has_text_view(&self.path) {
            return content;
        }
        let label = if self.reading_text {
            "Original Layout"
        } else {
            "Reading View"
        };
        v_flex()
            .size_full()
            .min_h_0()
            .child(
                h_flex().child(
                    Button::new("office-layout-mode")
                        .label(superfile_services::locale::tr(label))
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.reading_text = !view.reading_text;
                            view.task = None;
                            if let Some(pdf) = &view.pdf {
                                pdf.update(cx, |pdf, cx| pdf.set_active(!view.reading_text, cx));
                            }
                            if view.reading_text {
                                view.open(cx);
                            }
                            cx.notify();
                        })),
                ),
            )
            .child(div().flex_1().min_h_0().w_full().child(content))
            .into_any_element()
    }
}
pub(super) struct DocumentSurface {
    view: Entity<DocumentReader>,
    writing: Rc<Cell<bool>>,
    pending_input: Rc<Cell<bool>>,
}
impl DocumentSurface {
    pub(super) fn new(view: Entity<DocumentReader>, cx: &App) -> Self {
        let writing = view.read(cx).office_writing.clone();
        let pending_input = view.read(cx).office_pending_input.clone();
        Self {
            view,
            writing,
            pending_input,
        }
    }
}
impl Deref for DocumentSurface {
    type Target = Entity<DocumentReader>;
    fn deref(&self) -> &Self::Target {
        &self.view
    }
}
impl super::contract::ReaderPersistence for DocumentSurface {
    fn has_pending_input(&self) -> bool {
        self.pending_input.get()
    }
    fn is_persisting(&self) -> bool {
        self.writing.get()
    }
    fn take_write(&self, cx: &mut App) -> Option<Task<()>> {
        self.update(cx, |doc, _| doc.office_write.take())
    }
}
impl super::contract::ReaderView for DocumentSurface {
    fn can_find(&self, cx: &App) -> bool {
        self.read(cx).can_find()
    }
    fn find(&self, window: &mut Window, cx: &mut App) {
        self.update(cx, |view, cx| view.show_find(window, cx));
    }
    fn kind(&self) -> &'static str {
        "document"
    }
    fn render(&mut self, _cx: &mut App) -> AnyElement {
        self.view.clone().into_any_element()
    }
    fn set_active(&self, active: bool, cx: &mut App) {
        self.update(cx, |view, cx| view.set_active(active, cx));
    }
    fn operations(&self) -> super::contract::ReaderOperations<'_> {
        super::contract::ReaderOperations {
            playback: Some(self),
            persistence: Some(self),
            ..Default::default()
        }
    }
}
impl super::surface::ReaderSurface for DocumentSurface {
    fn edit_hint(&self, cx: &App) -> Option<&'static str> {
        let view = self.read(cx);
        (!view.office_locked && superfile_services::office_edit::supports(&view.path))
            .then_some("Edit unprotected document fields")
    }
    fn set_write_locked(&self, locked: bool, cx: &mut App) {
        self.update(cx, |doc, cx| {
            if doc.office_locked == locked {
                return;
            }
            doc.office_locked = locked;
            doc.office_guard = None;
            if !locked {
                let (permission, guard) = Cancellation::task();
                doc.office_permission = permission;
                doc.office_guard = Some(Rc::new(guard));
            }
            cx.notify();
        });
    }
    fn reading_position(&self, cx: &App) -> Option<superfile_core::session::ReadingPosition> {
        self.read(cx)
            .pdf
            .as_ref()
            .map(|pdf| pdf.read(cx).position())
    }
    fn restore_position(&self, position: &superfile_core::session::ReadingPosition, cx: &mut App) {
        if let superfile_core::session::ReadingPosition::Pdf {
            page,
            fit_page,
            follow_theme,
        } = *position
            && let Some(pdf) = self.read(cx).pdf.clone()
        {
            pdf.update(cx, |view, cx| {
                view.restore_position(page, fit_page, follow_theme, cx)
            });
        }
    }
    fn file_detail(&self, cx: &App) -> Option<String> {
        let view = self.read(cx);
        if view.word.is_some() {
            return Some(superfile_services::locale::tr("Document layout"));
        }
        if matches!(view.prepared, Some(PreparedDocument::Text { .. })) {
            return Some(superfile_services::locale::tr("Extracted document text"));
        }
        if let Some(pdf) = &view.pdf {
            let pages = pdf.read(cx).page_count();
            return (pages > 0).then(|| super::statistics::count_label("Pages", pages));
        }
        if let Some(PreparedDocument::Workbook(book)) = &view.prepared {
            return Some(super::statistics::count_label(
                "Worksheets",
                book.worksheets,
            ));
        }
        None
    }
    fn can_zoom_text(&self, cx: &App) -> bool {
        self.read(cx).pdf.is_none() && self.read(cx).can_find()
    }
}
impl super::contract::PlaybackState for DocumentSurface {
    fn playlist_shuffle(&self, cx: &App) -> Option<bool> {
        self.read(cx).playlist_shuffle()
    }
}
