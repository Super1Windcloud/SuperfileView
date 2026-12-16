use super::media::{GifReader, ImageReader, UnavailableReader};
use super::*;
use superfile_services::documents::Content;

impl Reader {
    pub fn from_content(content: Content, window: &mut Window, cx: &mut App) -> Reader {
        Self::build_content(content, true, window, cx)
    }
    pub fn from_restored_content(content: Content, window: &mut Window, cx: &mut App) -> Reader {
        Self::build_content(content, false, window, cx)
    }
    fn build_content(
        content: Content,
        autoplay: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Reader {
        let path = content.path().to_path_buf();
        let _scope = superfile_services::diagnostics::FileScope::enter(&path, "initialize");
        log::info!("reader initialize file={}", path.display());
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            Self::from_content_inner(content, autoplay, window, cx)
        })) {
            Ok(mut reader) => {
                reader.set_user_readonly(
                    crate::app::file_policy::current(cx).open_readonly,
                    false,
                    cx,
                );
                reader
            }
            Err(_) => Reader::unavailable(
                path.clone(),
                superfile_services::diagnostics::failure(&path)
                    .unwrap_or_else(|| "Reader initialization failed".into())
                    .into(),
                window,
                cx,
            ),
        }
    }
    fn from_content_inner(
        content: Content,
        autoplay: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Reader {
        match content {
            Content::OpenApi(source) => {
                let mut reader = Self::from_content_inner(*source, autoplay, window, cx);
                reader.projection = Some(Projection::openapi(reader.document.path.clone(), cx));
                reader.set_preview(true, cx);
                reader
            }
            Content::Archive(d) => Reader::from_archive(d, cx),
            Content::File(d) => Reader::new(d, window, cx),
            Content::FullSource(source) => {
                let snapshot = ContentSnapshot::Fingerprint(source.fingerprint());
                let path = source.path.clone();
                Self {
                    active: std::cell::Cell::new(None),
                    title: path.display().to_string().into(),
                    document: DocumentSession::new(path, snapshot),
                    projection: None,
                    renderer: Renderer::entity(
                        cx.new(|_| full_source::FullSourceReader::new(source)),
                    ),
                    structured_controls: None,
                }
            }
            Content::Page(d) => Reader::from_page(d, window, cx),
            Content::Image(d) => Reader::from_image(d, window, cx),
            Content::XMind(d) => Reader::from_xmind(d, cx),
            Content::Opml(d) => Reader::from_opml(d, cx),
            Content::Book(d) => Reader::from_book(d, window, cx),
            Content::Sqlite(path) => Reader::from_sqlite(path, window, cx),
            Content::Native(path, folder, shuffle) => {
                Reader::from_native_playback(path, folder, shuffle, autoplay, cx)
            }
            Content::Unavailable(p, e) => Reader::unavailable(p, e, window, cx),
        }
    }
}

impl Reader {
    pub fn new(document: Document, window: &mut Window, cx: &mut App) -> Self {
        let path = document.path;
        let source = SourceReader::new(
            &document.text,
            source::language(&path),
            false,
            ScrollHandle::new(),
            window,
            cx,
        );
        let mut reader = Self {
            active: std::cell::Cell::new(None),
            title: path.display().to_string().into(),
            document: DocumentSession::new(
                path.clone(),
                ContentSnapshot::Formatted(document.text.into(), document.format),
            )
            .with_edit(Some(source.edit.clone())),
            structured_controls: None,
            projection: None,
            renderer: Renderer::Source(source),
        };
        reader.apply_text_format(document.format, cx);
        reader.bind_text_views(&path, document.kind, window, cx);
        reader.restore_default_preview(cx);
        reader
    }

    // Bind every projection to the retained editor, including after Save As.
    pub(super) fn bind_text_views(
        &mut self,
        path: &std::path::Path,
        kind: DocumentKind,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(source) = self.source().cloned() else {
            return;
        };
        let editor = source.edit.editor().clone();
        let presentation = TextPresentation::for_path(path);
        self.renderer = if kind == DocumentKind::Markdown || presentation.markup.is_some() {
            Renderer::Markup(Box::new(MarkupReader::new(
                path,
                source,
                editor.read(cx).value().as_ref(),
                presentation.markup.unwrap_or(MarkupFormat::Markdown),
                window,
                cx,
            )))
        } else {
            Renderer::Source(source)
        };
        self.projection = Projection::new(&presentation, None, cx);
        if let Some(projection) = &self.projection {
            projection.set_base_dir(path.parent(), cx);
            projection.bind_editor(editor.downgrade(), cx);
        }
        self.structured_controls = presentation
            .structured
            .then(|| cx.new(|_| json_format::JsonFormat::new(path.to_owned(), Some(editor))));
        self.bind_json_menu(cx);
    }
    pub fn from_archive(document: superfile_services::archive::Archive, cx: &mut App) -> Self {
        Self {
            active: std::cell::Cell::new(None),
            title: document.path.display().to_string().into(),
            document: DocumentSession::new(document.path.clone(), ContentSnapshot::Untracked),
            structured_controls: None,
            projection: None,
            renderer: Renderer::entity(cx.new(|cx| archive::ArchiveReader::new(document, cx))),
        }
    }
    pub fn from_sqlite(path: PathBuf, window: &mut Window, cx: &mut App) -> Self {
        Self {
            active: std::cell::Cell::new(None),
            title: path.display().to_string().into(),
            document: DocumentSession::new(path.clone(), ContentSnapshot::Untracked),
            structured_controls: None,
            projection: None,
            renderer: Renderer::surface(sqlite::SqliteSurface::new(path, window, cx)),
        }
    }
    pub(super) fn from_native_playback(
        path: PathBuf,
        folder: bool,
        shuffle: bool,
        autoplay: bool,
        cx: &mut App,
    ) -> Self {
        Self {
            active: std::cell::Cell::new(None),
            title: path.display().to_string().into(),
            document: DocumentSession::new(path.clone(), ContentSnapshot::Untracked),
            structured_controls: None,
            projection: None,
            renderer: if folder || superfile_services::preview::is_media(&path) {
                Renderer::entity(
                    cx.new(|cx| audio::AudioReader::new(path, folder, shuffle, autoplay, cx)),
                )
            } else {
                let view = cx.new(|cx| {
                    if autoplay {
                        document::DocumentReader::new(path, folder, shuffle, cx)
                    } else {
                        document::DocumentReader::new_paused(path, folder, shuffle, cx)
                    }
                });
                Renderer::Surface(Box::new(document::DocumentSurface::new(view, cx)))
            },
        }
    }
    pub fn from_page(
        page: superfile_services::paged::TextPage,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let path = page.path.clone();
        let snapshot = page.fingerprint();
        let can_visualize = page.total <= superfile_services::limits::JSON_INPUT_BYTES as u64;
        let view = cx.new(|cx| paged::PagedReader::new(page, window, cx));
        let edit = view
            .read(cx)
            .source_editor
            .as_ref()
            .map(|source| source.edit.clone());
        let saving = view.read(cx).saving.clone();
        let presentation = TextPresentation::for_path(&path);
        let projection = Projection::new(&presentation, Some(&path), cx);
        let html = (presentation.markup == Some(MarkupFormat::Html)).then(|| {
            let active = crate::app::file_policy::default_preview("html", cx);
            (
                cx.new(|cx| document::DocumentReader::html(path.clone(), None, window, cx)),
                active,
            )
        });
        let structured_controls = (presentation.structured && can_visualize)
            .then(|| cx.new(|_| json_format::JsonFormat::new(path.clone(), None)));
        let mut reader = Self {
            active: std::cell::Cell::new(None),
            title: path.display().to_string().into(),
            document: DocumentSession::new(path, ContentSnapshot::Fingerprint(snapshot))
                .with_edit(edit),
            structured_controls,
            projection,
            renderer: Renderer::Paged { html, view, saving },
        };
        reader.bind_json_menu(cx);
        reader.restore_default_preview(cx);
        reader
    }
    #[cfg(test)]
    pub fn from_bytes(
        document: superfile_services::binary::BytePreview,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let source = SourceReader::new(
            &document.text,
            "plain",
            true,
            ScrollHandle::new(),
            window,
            cx,
        );
        Self {
            active: std::cell::Cell::new(None),
            title: document.path.display().to_string().into(),
            document: DocumentSession::new(
                document.path,
                ContentSnapshot::Text(document.text.into()),
            ),
            structured_controls: None,
            projection: None,
            renderer: Renderer::Source(source),
        }
    }
    pub fn from_image(
        document: superfile_services::media::ImageDocument,
        _: &mut Window,
        cx: &mut App,
    ) -> Self {
        let renderer = if document.gif {
            Renderer::entity(
                cx.new(|cx| GifReader::from_file(document.path.clone(), document.dimensions, cx)),
            )
        } else {
            let pages = if document.pages.is_empty() {
                vec![document.png]
            } else {
                document.pages
            };
            Renderer::surface(ImageReader::new(
                pages,
                document.scenes,
                document.dimensions,
                cx,
            ))
        };
        Self {
            active: std::cell::Cell::new(None),
            title: document.path.display().to_string().into(),
            document: DocumentSession::new(
                document.path,
                ContentSnapshot::Fingerprint(document.fingerprint),
            ),
            structured_controls: None,
            projection: None,
            renderer,
        }
    }
    pub fn from_book(
        document: superfile_services::books::Book,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let path = document.path.clone();
        let fingerprint = document.fingerprint.clone();
        let view = cx.new(|cx| books::BookReader::new(document, window, cx));
        let writing = view.read(cx).writing.clone();
        let pending = view.read(cx).writes.clone();
        Self {
            active: std::cell::Cell::new(None),
            title: path.display().to_string().into(),
            document: DocumentSession::new(path, ContentSnapshot::Fingerprint(fingerprint)),
            structured_controls: None,
            projection: None,
            renderer: Renderer::surface(books::BookSurface {
                view,
                writing,
                pending,
            }),
        }
    }
    pub fn from_xmind(document: superfile_services::xmind::MindMap, cx: &mut App) -> Self {
        Self {
            active: std::cell::Cell::new(None),
            title: document.path.display().to_string().into(),
            document: DocumentSession::new(
                document.path.clone(),
                ContentSnapshot::Fingerprint(document.fingerprint.clone()),
            ),
            structured_controls: None,
            projection: None,
            renderer: Renderer::surface(xmind::GraphSurface::new(document, super::host(), cx)),
        }
    }
    pub fn from_opml(document: superfile_services::opml::Document, cx: &mut App) -> Self {
        Self {
            active: std::cell::Cell::new(None),
            title: document.path.display().to_string().into(),
            document: DocumentSession::new(
                document.path.clone(),
                ContentSnapshot::Fingerprint(document.fingerprint.clone()),
            ),
            structured_controls: None,
            projection: None,
            renderer: Renderer::surface(opml::OutlineSurface::new(document, super::host(), cx)),
        }
    }
    pub fn unavailable(
        path: PathBuf,
        reason: superfile_services::documents::ReadFailure,
        _: &mut Window,
        _: &mut App,
    ) -> Self {
        let mut document = DocumentSession::new(path.clone(), ContentSnapshot::Untracked);
        document.source_missing =
            reason.kind == superfile_services::documents::ReadFailureKind::NotFound;
        let renderer = Renderer::surface(UnavailableReader::new(&path, reason));
        Self {
            active: std::cell::Cell::new(None),
            title: path.display().to_string().into(),
            document,
            structured_controls: None,
            projection: None,
            renderer,
        }
    }
}
