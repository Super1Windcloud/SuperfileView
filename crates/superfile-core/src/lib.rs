//! UI-independent values shared by the application and its services.

pub mod books;
mod document;
pub mod file_associations;
pub mod formats;
pub mod graph;
pub mod outline;
pub mod reader_palette;
pub mod resources;
pub mod session;
pub mod structured;
pub mod table;
pub mod text_format;
pub mod update;
mod workspace;

pub use document::{ContentSnapshot, Document, DocumentKind, ReaderMode, language_for_path};
pub use workspace::DirectoryEntry;
pub mod search;
