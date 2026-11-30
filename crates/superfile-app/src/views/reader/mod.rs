mod archive;
mod audio;
mod books;
pub(crate) use books::{
    BookContents, BookNextChapter, BookNextPage, BookPreviousChapter, BookPreviousPage,
};
mod boundary;
mod construction;
mod contract;
mod controls;
mod csv;
mod diagrams;
mod editing;
mod find;
pub(crate) use find::{NextMatch, PreviousMatch};
mod document;
mod image_detail;
mod inspect;
mod json;
mod json_format;
mod lexical;
mod markup;
mod markup_extensions;
mod media;
mod text;

mod full_source;
mod openapi;
mod opml;
mod paged;
mod pdf;
mod pictures;
mod projection;
mod refresh;
pub(super) mod sharing;
mod source;
mod value_edit;
pub(crate) use source::show_text_comparison;
mod sqlite;
pub(super) mod statistics;
mod surface;
mod xmind;
use crate::app::document_session::DocumentSession;
use gpui_kit::{component::ActiveTheme, *};
use markup::MarkupReader;
use projection::Projection;
use source::SourceReader;
use std::{path::PathBuf, sync::Arc};
use superfile_core::{ContentSnapshot, Document, DocumentKind, ReaderMode};
use superfile_services::documents::presentation::{MarkupFormat, TableFormat, TextPresentation};

fn editor_paper(cx: &App) -> Hsla {
    let theme = cx.theme();
    theme.background.blend(
        theme
            .highlight_theme
            .style
            .editor_background
            .unwrap_or(theme.background),
    )
}

fn editor_ink(cx: &App) -> Hsla {
    let theme = cx.theme();
    theme
        .highlight_theme
        .style
        .editor_foreground
        .unwrap_or(theme.foreground)
}

fn reader_palette(cx: &App) -> superfile_core::reader_palette::ReaderPalette {
    let theme = cx.theme();
    let paper = editor_paper(cx);
    let rgb8 = |color: Hsla| {
        let rgba: Rgba = paper.blend(color).into();
        [rgba.r, rgba.g, rgba.b].map(|value| (value * 255.).round() as u8)
    };
    superfile_core::reader_palette::ReaderPalette {
        paper: rgb8(paper),
        ink: rgb8(editor_ink(cx)),
        surface: rgb8(theme.muted),
        accent: rgb8(theme.primary),
    }
}

/// Keep native text editing actions without the toolkit's unused LSP entries.
pub(super) fn editor_menu(
    menu: gpui_kit::component::native_menu::NativeMenu,
    editable: bool,
    copyable: bool,
) -> gpui_kit::component::native_menu::NativeMenu {
    use gpui_kit::component::input::{Copy, Cut, Paste, SelectAll};
    menu.menu_with_disabled(
        superfile_services::locale::tr("Cut"),
        !(editable && copyable),
        Box::new(Cut),
    )
    .menu_with_disabled(
        superfile_services::locale::tr("Copy"),
        !copyable,
        Box::new(Copy),
    )
    .menu_with_disabled(
        superfile_services::locale::tr("Paste"),
        !editable,
        Box::new(Paste),
    )
    .separator()
    .menu(
        superfile_services::locale::tr("Select All"),
        Box::new(SelectAll),
    )
}

pub(super) fn preview_loading(cx: &App) -> AnyElement {
    controls::loading(superfile_services::locale::tr("Loading preview…"), cx)
}

fn scaled_rich_text_style(
    style: gpui_kit::base::TextViewStyle,
    scale: f32,
    monospace_size: Pixels,
) -> gpui_kit::base::TextViewStyle {
    if scale == 1. {
        return style;
    }
    let original = style.clone();
    let code = style.code_block().clone().text_size(monospace_size * scale);
    style
        .with_heading(move |level| {
            // Match the rich-text renderer's default heading sizes.
            let size = match level {
                1 => 28.,
                2 => 21.,
                3 => 17.5,
                4 => 15.75,
                _ => 14.,
            };
            original.heading(level).text_size(px(size * scale))
        })
        .with_code_block(code)
}

pub use crate::views::reader::contract::ArchiveAction;

pub type OpenLink = Arc<dyn Fn(PathBuf, Option<String>, &mut Window, &mut App) + Send + Sync>;

pub type ToggleTask =
    Arc<dyn Fn(EntityId, std::ops::Range<usize>, bool, usize, &mut Window, &mut App) + Send + Sync>;

/// Tab identity is separate from the concrete renderer and its persistent state.
/// No image/error tab allocates an unused editor. JSON shares the code editor's
/// syntax-aware folding; Markdown owns preview state as well as a source editor.
enum Renderer {
    Source(SourceReader),
    Paged {
        view: Entity<paged::PagedReader>,
        html: Option<(Entity<document::DocumentReader>, bool)>,
        saving: std::rc::Rc<std::cell::Cell<bool>>,
    },
    Markup(Box<MarkupReader>),
    Surface(Box<dyn surface::ReaderSurface>),
}
impl Renderer {
    fn entity<T: 'static>(view: Entity<T>) -> Self
    where
        surface::SurfaceEntity<T>: surface::ReaderSurface,
    {
        Self::surface(surface::SurfaceEntity(view))
    }
    fn surface(view: impl surface::ReaderSurface + 'static) -> Self {
        Self::Surface(Box::new(view))
    }
}

pub struct Reader {
    active: std::cell::Cell<Option<bool>>,
    pub(crate) document: DocumentSession,
    pub title: SharedString,
    projection: Option<Projection>,
    renderer: Renderer,
    structured_controls: Option<Entity<json_format::JsonFormat>>,
}
impl Reader {
    pub(crate) fn can_zoom_text(&self, cx: &App) -> bool {
        if let Some(projection) = &self.projection
            && projection.visible()
        {
            return projection.can_zoom_text();
        }
        if let Renderer::Surface(view) = &self.renderer {
            return view.can_zoom_text(cx);
        }
        true
    }

    pub(crate) fn report_opened(&self, trigger: &'static str) {
        use superfile_services::telemetry::{file_event, flag, text};
        file_event(
            "reader_opened",
            &self.document.path,
            [
                ("reader_kind", text(self.telemetry_kind())),
                ("unavailable", flag(self.is_unavailable())),
                ("can_preview", flag(self.can_preview())),
                (
                    "can_edit",
                    flag(self.document.remote.is_none() && self.editor().is_some()),
                ),
                (
                    "storage",
                    text(if self.document.remote.is_some() {
                        "ssh"
                    } else {
                        "local"
                    }),
                ),
                ("trigger", text(trigger)),
            ],
        );
    }
    pub fn telemetry_kind(&self) -> &'static str {
        if self.projection.as_ref().is_some_and(Projection::is_openapi) {
            return "openapi";
        }
        match &self.renderer {
            Renderer::Source(_) => "source",
            Renderer::Markup(markup) => {
                if markup.html {
                    "html"
                } else {
                    "markdown"
                }
            }
            Renderer::Paged { .. } => "paged",
            Renderer::Surface(view) => view.kind(),
        }
    }
    pub fn copy_image(&self, cx: &mut App) -> bool {
        matches!(&self.renderer, Renderer::Surface(view) if view.operations().image_copy.is_some_and(|copy| copy.copy_image(cx)))
    }
    pub fn set_archive_action(&mut self, label: String, action: ArchiveAction, cx: &mut App) {
        if let Renderer::Surface(view) = &self.renderer
            && let Some(archive) = view.operations().archive
        {
            archive.set_extract_action(label, action, cx);
        }
    }
    pub fn is_archive(&self) -> bool {
        matches!(&self.renderer, Renderer::Surface(view) if view.operations().archive.is_some())
    }

    pub(crate) fn session_tab(&self, cx: &App) -> superfile_core::session::SessionTab {
        use superfile_core::session::SessionTab;
        if let Renderer::Surface(view) = &self.renderer
            && let Some(shuffle) = view
                .operations()
                .playback
                .and_then(|playback| playback.playlist_shuffle(cx))
        {
            return SessionTab::Playlist {
                path: self.document.path.clone(),
                shuffle,
            };
        }
        let position = match &self.renderer {
            Renderer::Surface(view) => view.reading_position(cx),
            Renderer::Paged { view, .. } => view.read(cx).reading_position(cx),
            _ => self.source().and_then(|source| {
                let editor = source.edit.editor().read(cx);
                let offset = editor.scroll_offset();
                let cursor = editor.cursor();
                (self.document.encoding_override.is_some()
                    || cursor != 0
                    || offset.x != px(0.)
                    || offset.y != px(0.))
                .then_some(superfile_core::session::ReadingPosition::Text {
                    encoding: self.document.encoding_override,
                    cursor,
                    horizontal: f32::from(offset.x).round() as i32,
                    vertical: f32::from(offset.y).round() as i32,
                })
            }),
        };
        SessionTab::File {
            position,
            path: self.document.path.clone(),
            preview: !self.is_json() && self.mode() == superfile_core::ReaderMode::Preview,
        }
    }

    pub(crate) fn restore_position(
        &mut self,
        position: &superfile_core::session::ReadingPosition,
        cx: &mut App,
    ) {
        if let Renderer::Surface(view) = &self.renderer {
            view.restore_position(position, cx);
        } else if let Renderer::Paged { view, .. } = &self.renderer
            && let superfile_core::session::ReadingPosition::Paged { offset } = position
        {
            view.update(cx, |view, cx| view.restore_reading_position(*offset, cx));
        } else if let superfile_core::session::ReadingPosition::Text {
            cursor,
            horizontal,
            vertical,
            encoding,
        } = position
            && let Some(source) = self.source()
        {
            let editor_entity = source.edit.editor().clone();
            self.document.encoding_override = *encoding;
            editor_entity.update(cx, |editor, cx| {
                let offset = (*cursor).min(editor.text().len());
                editor.set_selected_range(offset..offset, cx);
                editor.set_scroll_offset(point(px(*horizontal as f32), px(*vertical as f32)), cx);
            });
        }
    }

    pub(crate) fn has_pending_input(&self) -> bool {
        matches!(&self.renderer, Renderer::Surface(view) if view.operations().persistence.is_some_and(|write| write.has_pending_input()))
    }
    pub fn is_persisting(&self) -> bool {
        matches!(&self.renderer, Renderer::Surface(view) if view.operations().persistence.is_some_and(|write| write.is_persisting()))
    }
    pub(crate) fn take_reader_write(&mut self, cx: &mut App) -> Option<Task<()>> {
        match &self.renderer {
            Renderer::Surface(view) => view
                .operations()
                .persistence
                .and_then(|write| write.take_write(cx)),
            _ => None,
        }
    }

    pub fn deactivate(&self, cx: &mut App) {
        if self.active.replace(Some(false)) == Some(false) {
            return;
        }
        if let Some(source) = self.source() {
            source
                .minimap
                .update(cx, |map, cx| map.set_active(false, cx));
        }
        if let Some(projection) = &self.projection {
            projection.set_active(false, cx);
        }
        if let Renderer::Paged { view, .. } = &self.renderer {
            view.update(cx, |view, cx| view.suspend(cx));
        }
        if let Renderer::Paged {
            html: Some((view, _)),
            ..
        } = &self.renderer
        {
            view.update(cx, |view, cx| view.set_active(false, cx));
        }
        if let Renderer::Markup(view) = &self.renderer {
            view.set_images_active(false, cx);
        }
        if let Renderer::Surface(view) = &self.renderer {
            view.set_active(false, cx);
        }
    }

    pub fn activate(&self, cx: &mut App) {
        if self.active.replace(Some(true)) == Some(true) {
            return;
        }
        if let Some(source) = self.source() {
            source
                .minimap
                .update(cx, |map, cx| map.set_active(true, cx));
        }
        if let Some(projection) = &self.projection {
            projection.set_active(true, cx);
        }
        if let Renderer::Paged { view, .. } = &self.renderer {
            view.update(cx, |view, cx| view.resume(cx));
        }
        if let Renderer::Paged {
            html: Some((view, true)),
            ..
        } = &self.renderer
        {
            view.update(cx, |view, cx| view.open(cx));
            return;
        }
        if let Renderer::Surface(view) = &self.renderer {
            view.set_active(true, cx);
        }
    }
    pub fn is_unavailable(&self) -> bool {
        matches!(&self.renderer, Renderer::Surface(view) if view.is_unavailable())
    }

    pub(crate) fn refresh_in_place(
        &mut self,
        content: &superfile_services::documents::Content,
        cx: &mut App,
    ) -> bool {
        let refreshed =
            matches!(&self.renderer, Renderer::Surface(view) if view.refresh_in_place(content, cx));
        if refreshed {
            self.document.advance_revision();
        }
        refreshed
    }

    pub fn render(&mut self, open: OpenLink, cx: &mut App) -> AnyElement {
        if let Some(error) = superfile_services::diagnostics::failure(&self.document.path) {
            self.deactivate(cx);
            return boundary::failed(&self.document.path, error, cx);
        }
        let _scope =
            superfile_services::diagnostics::FileScope::enter(&self.document.path, "render");
        let hide_structured_controls = self.projection.as_ref().is_some_and(|view| {
            view.visible() && (view.is_openapi() || view.table_format().is_some())
        });
        if let Some(controls) = &self.structured_controls {
            let blocked = matches!(&self.renderer, Renderer::Paged { .. }) && self.is_dirty();
            controls.update(cx, |controls, _| controls.blocked = blocked);
        }
        let content = self.render_content(open, cx);
        let content = if let Some(controls) = &self.structured_controls
            && !hide_structured_controls
        {
            let graph = controls.downgrade();
            let format = graph.clone();
            div()
                .relative()
                .size_full()
                .on_action(move |_: &json_format::OpenGraph, window, cx| {
                    let _ = graph.update(cx, |view, cx| view.toggle_graph(window, cx));
                })
                .on_action(move |_: &json_format::FormatJson, window, cx| {
                    let _ = format.update(cx, |view, cx| view.format(window, cx));
                })
                .child(content)
                .child(controls.clone())
                .into_any_element()
        } else {
            content
        };
        boundary::FileBoundary {
            path: self.document.path.clone(),
            content: div()
                .size_full()
                .bg(editor_paper(cx))
                .text_color(editor_ink(cx))
                .child(content)
                .into_any_element(),
        }
        .into_any_element()
    }

    fn bind_json_menu(&mut self, cx: &mut App) {
        let controls = self
            .structured_controls
            .as_ref()
            .filter(|controls| controls.read(cx).menu_only)
            .map(Entity::downgrade);
        match &mut self.renderer {
            Renderer::Source(source) => source.json_controls = controls,
            Renderer::Markup(markup) => markup.source.json_controls = controls,
            Renderer::Paged { view, .. } => view.update(cx, |view, _| {
                if let Some(source) = &mut view.source_editor {
                    source.json_controls = controls.clone();
                }
                view.json_controls = controls;
            }),
            Renderer::Surface(_) => {}
        }
    }

    pub(super) fn json_preview_menu(
        &self,
        menu: gpui_kit::component::menu::PopupMenu,
        cx: &App,
    ) -> gpui_kit::component::menu::PopupMenu {
        if self.is_openapi() {
            return menu;
        }
        let Some(controls) = &self.structured_controls else {
            return menu;
        };
        match controls.read(cx).menu(cx) {
            Some(actions) => actions.popup(menu.separator(), controls.downgrade()),
            None => menu,
        }
    }

    fn render_content(&mut self, open: OpenLink, cx: &mut App) -> AnyElement {
        if let Some(content) = self.projection.as_ref().and_then(Projection::render) {
            return content;
        }
        match &mut self.renderer {
            Renderer::Source(s) => s.render(cx),
            Renderer::Markup(m) => m.render(open, cx),
            Renderer::Surface(view) => view.render(cx),
            Renderer::Paged {
                html: Some((browser, true)),
                ..
            } => {
                browser.update(cx, |browser, cx| {
                    browser.set_html_open(open);
                    browser.open(cx);
                });
                browser.clone().into_any_element()
            }
            Renderer::Paged { view, .. } => view.clone().into_any_element(),
        }
    }
}

pub(super) fn host() -> crate::views::reader::contract::ReaderHost {
    crate::views::reader::contract::ReaderHost {
        translate: superfile_services::locale::tr,
        base_font_size: crate::app::ui_font_size::reader_base,
        font_size: crate::app::text_zoom::font_size,
        action: |module, action, metrics| {
            use crate::views::reader::contract::ReaderMetric;
            use superfile_services::telemetry::{flag, number, reader_feature};
            reader_feature(
                module,
                action,
                metrics.iter().map(|metric| match metric {
                    ReaderMetric::Flag(key, value) => (*key, flag(*value)),
                    ReaderMetric::Count(key, value) => (*key, number(*value)),
                }),
            );
        },
        resources: superfile_services::resources::pool().clone(),
    }
}
