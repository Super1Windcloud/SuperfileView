//! Format selection and preparation. Invoke on a background executor.
use crate::limits as reader_limits;
use std::path::{Path, PathBuf};
use superfile_core::Document;
pub mod format_help;
pub mod full_source;
pub mod presentation;
pub mod refresh;
mod registry;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadFailureKind {
    NotFound,
    PermissionDenied,
    Encrypted,
    Corrupt,
    UnsupportedCodec,
    OverBudget,
    Other,
}

#[derive(Clone, Debug)]
pub struct ReadFailure {
    pub kind: ReadFailureKind,
    pub detail: String,
}

impl ReadFailureKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::NotFound => "File not found",
            Self::PermissionDenied => "Permission needed",
            Self::Encrypted => "This document requires a password",
            Self::Corrupt => "Invalid document structure",
            Self::UnsupportedCodec => "Decoder unavailable",
            Self::OverBudget => "Preview exceeds resource limits",
            Self::Other => "Preview unavailable",
        }
    }
}

impl From<&anyhow::Error> for ReadFailure {
    fn from(error: &anyhow::Error) -> Self {
        let kind = match error
            .downcast_ref::<std::io::Error>()
            .map(std::io::Error::kind)
        {
            Some(std::io::ErrorKind::NotFound) => ReadFailureKind::NotFound,
            Some(std::io::ErrorKind::PermissionDenied) => ReadFailureKind::PermissionDenied,
            _ if error.is::<crate::limits::PreviewBudgetExceeded>()
                || error.is::<crate::resources::WorkingPressure>() =>
            {
                ReadFailureKind::OverBudget
            }
            _ => {
                use zip::result::ZipError;
                match error.downcast_ref::<ZipError>() {
                    Some(
                        ZipError::UnsupportedArchive(ZipError::PASSWORD_REQUIRED)
                        | ZipError::InvalidPassword,
                    ) => ReadFailureKind::Encrypted,
                    Some(ZipError::InvalidArchive(_)) => ReadFailureKind::Corrupt,
                    Some(ZipError::CompressionMethodNotSupported(_)) => {
                        ReadFailureKind::UnsupportedCodec
                    }
                    Some(ZipError::DecompressedSizeLimitExceeded { .. }) => {
                        ReadFailureKind::OverBudget
                    }
                    _ => ReadFailureKind::Other,
                }
            }
        };
        Self {
            kind,
            detail: format!("{error:#}"),
        }
    }
}

impl From<String> for ReadFailure {
    fn from(detail: String) -> Self {
        Self {
            kind: ReadFailureKind::Other,
            detail,
        }
    }
}

pub enum Content {
    OpenApi(Box<Content>),
    Archive(crate::archive::Archive),
    File(Document),
    FullSource(full_source::FullSource),
    Page(crate::paged::TextPage),
    Image(crate::media::ImageDocument),
    XMind(crate::xmind::MindMap),
    Opml(crate::opml::Document),
    Book(crate::books::Book),
    Native(PathBuf, bool, bool),
    Sqlite(PathBuf),
    Unavailable(PathBuf, ReadFailure),
}
impl Content {
    pub fn path(&self) -> &Path {
        match self {
            Self::OpenApi(source) => source.path(),
            Self::Archive(d) => &d.path,
            Self::File(d) => &d.path,
            Self::FullSource(d) => &d.path,
            Self::Page(d) => &d.path,
            Self::Image(d) => &d.path,
            Self::XMind(d) => &d.path,
            Self::Opml(d) => &d.path,
            Self::Book(d) => &d.path,
            Self::Native(p, ..) | Self::Sqlite(p) | Self::Unavailable(p, _) => p,
        }
    }
    pub fn matches_snapshot(&self, snapshot: &superfile_core::ContentSnapshot) -> bool {
        use superfile_core::ContentSnapshot;
        match (self, snapshot) {
            (Self::OpenApi(source), snapshot) => source.matches_snapshot(snapshot),
            (Self::File(d), ContentSnapshot::Text(text)) => {
                d.format == Default::default() && d.text == text.as_ref()
            }
            (Self::File(d), ContentSnapshot::Formatted(text, format)) => {
                d.format == *format && d.text == text.as_ref()
            }
            (Self::FullSource(d), ContentSnapshot::Fingerprint(value)) => &d.fingerprint() == value,
            (Self::Image(d), ContentSnapshot::Fingerprint(value)) => &d.fingerprint == value,
            (Self::Opml(d), ContentSnapshot::Fingerprint(value)) => &d.fingerprint == value,
            (Self::XMind(d), ContentSnapshot::Fingerprint(value)) => &d.fingerprint == value,
            (Self::Book(d), ContentSnapshot::Fingerprint(value)) => &d.fingerprint == value,
            (Self::Page(d), ContentSnapshot::Fingerprint(value)) => &d.fingerprint() == value,
            _ => false,
        }
    }
}

pub fn read_session_tab(
    tab: &superfile_core::session::SessionTab,
    cancel: &crate::work::Cancellation,
) -> anyhow::Result<Content> {
    cancel.check()?;
    match tab {
        superfile_core::session::SessionTab::File {
            path,
            position:
                Some(superfile_core::session::ReadingPosition::Text {
                    encoding: Some(encoding),
                    ..
                }),
            ..
        } => read_encoded(path, *encoding, cancel)
            .or_else(|_| read_content_cancellable(path, cancel)),
        superfile_core::session::SessionTab::File { path, .. } => {
            read_content_cancellable(path, cancel)
        }
        superfile_core::session::SessionTab::Playlist { path, shuffle } => {
            Ok(Content::Native(path.clone(), true, *shuffle))
        }
    }
}

pub fn read_content(path: &std::path::Path) -> anyhow::Result<Content> {
    read_content_cancellable(path, &crate::work::Cancellation::default())
}
pub fn read_content_cancellable(
    path: &std::path::Path,
    cancel: &crate::work::Cancellation,
) -> anyhow::Result<Content> {
    let _scope = crate::diagnostics::FileScope::enter(path, "read");
    log::info!("read begin file={}", path.display());
    let started = std::time::Instant::now();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        read_content_inner(path, cancel)
    }))
    .unwrap_or_else(|_| Err(anyhow::anyhow!("File reader panicked: {}", path.display())));
    cancel.check()?;
    match &result {
        Ok(_) => log::info!(
            "read complete file={} elapsed_ms={}",
            path.display(),
            started.elapsed().as_millis()
        ),
        Err(error) => log::error!(
            "read failed file={} elapsed_ms={} error={error:#}",
            path.display(),
            started.elapsed().as_millis()
        ),
    }
    result
}
fn read_content_inner(path: &Path, cancel: &crate::work::Cancellation) -> anyhow::Result<Content> {
    for reader in registry::READERS {
        cancel.check()?;
        if (reader.accepts)(path) {
            log::debug!("reader selected id={} file={}", reader.id, path.display());
            let content = (reader.open)(path, cancel)?;
            cancel.check()?;
            return Ok(content);
        }
    }
    let content = text_or_bytes(path, cancel)?;
    if !matches!(content, Content::FullSource(_)) && crate::openapi::supports(path) {
        let detected = crate::openapi::is_spec(path, cancel).unwrap_or(false);
        cancel.check()?;
        if detected {
            return Ok(Content::OpenApi(Box::new(content)));
        }
    }
    Ok(content)
}

fn source_fallback(
    path: &Path,
    cancel: &crate::work::Cancellation,
    error: anyhow::Error,
) -> anyhow::Result<Content> {
    cancel.check()?;
    log::warn!(
        "Structured preview unavailable file={}: {error:#}",
        path.display()
    );
    crate::paged::read_page_cancellable(path, 0, false, cancel)
        .or_else(|_| {
            cancel.check()?;
            crate::paged::read_binary_page_cancellable(path, 0, cancel)
        })
        .map(|mut page| {
            page.fallback = Some(ReadFailure::from(&error));
            Content::Page(page)
        })
}

fn outline(path: &Path, cancel: &crate::work::Cancellation) -> anyhow::Result<Content> {
    match crate::opml::read(path, cancel) {
        Ok(document) => Ok(Content::Opml(document)),
        Err(error) => source_fallback(path, cancel, error),
    }
}

fn drawing(path: &Path, cancel: &crate::work::Cancellation) -> anyhow::Result<Content> {
    match crate::drawio::read(path, cancel) {
        Ok(document) => Ok(Content::Image(document)),
        Err(error) => source_fallback(path, cancel, error),
    }
}

fn mind_map(path: &Path, cancel: &crate::work::Cancellation) -> anyhow::Result<Content> {
    match crate::xmind::read_cancellable(path, cancel) {
        Ok(map) => Ok(Content::XMind(map)),
        Err(error) => {
            cancel.check()?;
            match crate::xmind::read_source(path, cancel) {
                Ok(page) => {
                    use crate::telemetry::{file_event, flag, text};
                    file_event(
                        "reader_fallback",
                        path,
                        [
                            ("reader_kind", text("xmind")),
                            ("reason", text(crate::xmind::failure_stage(&error))),
                            (
                                "preview_budget",
                                flag(error.is::<reader_limits::PreviewBudgetExceeded>()),
                            ),
                        ],
                    );
                    let mut page = page;
                    page.fallback = Some(ReadFailure::from(&error));
                    Ok(Content::Page(page))
                }
                Err(_) => {
                    cancel.check()?;
                    Err(error)
                }
            }
        }
    }
}

fn vector(path: &Path, cancel: &crate::work::Cancellation) -> anyhow::Result<Content> {
    match crate::vector_formats::read_preview(path) {
        Ok(image) => Ok(Content::Image(image)),
        Err(error) if error.is::<reader_limits::PreviewBudgetExceeded>() => {
            source_fallback(path, cancel, error)
        }
        Err(error) => Err(error),
    }
}

fn text_or_bytes(path: &Path, cancel: &crate::work::Cancellation) -> anyhow::Result<Content> {
    let result = (|| {
        let json = crate::json::source_dialect(path).is_some();
        let meta = std::fs::metadata(path)?;
        anyhow::ensure!(meta.is_file(), "Not a regular file");
        if meta.len() <= crate::files::MAX_DOCUMENT_BYTES {
            let document = crate::files::read_document_cancellable(path, cancel)?;
            if fits_text_editor(&document.text) {
                return Ok(Content::File(document));
            }
        }
        if json {
            match full_source::read_json(path, cancel) {
                Ok(Some(content)) => return Ok(content),
                Ok(None) => {}
                Err(error) if error.is::<crate::resources::WorkingPressure>() => {}
                Err(error) => return Err(error),
            }
        }
        crate::paged::read_page_cancellable(path, 0, false, cancel).map(Content::Page)
    })();
    // Unknown binary files use the same bounded, read-only byte pages as
    // hidden files. A filename prefix does not determine whether bytes are viewable.
    if result.is_err() {
        cancel.check()?;
        crate::paged::read_binary_page_cancellable(path, 0, cancel).map(Content::Page)
    } else {
        result
    }
}

pub fn read_encoded(
    path: &Path,
    encoding: superfile_core::text_format::Encoding,
    cancel: &crate::work::Cancellation,
) -> anyhow::Result<Content> {
    let document = crate::files::read_with_encoding(path, Some(encoding), cancel)?;
    reader_limits::preview_budget(
        fits_text_editor(&document.text),
        "Document exceeds editor layout limits",
    )?;
    Ok(Content::File(document))
}

pub fn fits_text_editor(text: &str) -> bool {
    !text
        .lines()
        .any(|line| line.len() > reader_limits::TEXT_LINE_BYTES)
        && text
            .bytes()
            .filter(|b| *b == b'\n')
            .nth(reader_limits::TEXT_EDITABLE_NEWLINES)
            .is_none()
}

#[cfg(test)]
mod format_tests {
    use super::{Content, read_content};

    #[test]
    fn saved_text_cannot_collide_with_preview_identity() {
        for text in ["native-preview", "sqlite-preview", "fingerprint"] {
            let content = Content::File(superfile_core::Document {
                format: Default::default(),
                path: "note.txt".into(),
                kind: superfile_core::DocumentKind::Text,
                text: text.into(),
            });
            assert!(content.matches_snapshot(&superfile_core::ContentSnapshot::Text(text.into())));
            assert!(
                !content
                    .matches_snapshot(&superfile_core::ContentSnapshot::Fingerprint(text.into()))
            );
            assert!(!content.matches_snapshot(&superfile_core::ContentSnapshot::Untracked));
        }
    }

    #[test]
    fn routing_probes_ambiguous_files_before_generic_fallback() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let key = dir.path().join("private.key");
        std::fs::write(&key, "-----BEGIN PRIVATE KEY-----\nexample\n")?;
        assert!(matches!(read_content(&key)?, Content::File(_)));
        let database = dir.path().join("database.data");
        let connection = rusqlite::Connection::open(&database)?;
        connection.execute_batch("CREATE TABLE example (value TEXT);")?;
        drop(connection);
        assert!(matches!(read_content(&database)?, Content::Sqlite(_)));
        let invalid = dir.path().join("invalid.opml");
        std::fs::write(&invalid, "incomplete outline")?;
        assert!(matches!(read_content(&invalid)?, Content::Page(_)));
        let (cancel, owner) = crate::work::Cancellation::task();
        drop(owner);
        let result = super::read_content_cancellable(&invalid, &cancel);
        assert!(result.is_err_and(|error| error.is::<crate::work::Cancelled>()));
        Ok(())
    }
    #[test]
    fn dotfiles_are_routed_by_content_not_missing_extension() {
        let dir = tempfile::tempdir().unwrap();
        for name in [".env", ".npmrc", ".gitignore", ".config.local"] {
            let path = dir.path().join(name);
            std::fs::write(&path, "EXAMPLE=value\n").unwrap();
            assert!(matches!(read_content(&path).unwrap(), Content::File(_)));
        }
        let binary = dir.path().join(".DS_Store");
        std::fs::write(&binary, [0, 1, 2, 255]).unwrap();
        assert!(matches!(read_content(&binary).unwrap(), Content::Page(_)));
    }
}
