//! Persistent workspace descriptions shared by normal startup and update recovery.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "view", rename_all = "snake_case")]
pub enum ReadingPosition {
    Text {
        cursor: usize,
        horizontal: i32,
        vertical: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        encoding: Option<crate::text_format::Encoding>,
    },
    FullSource {
        row: usize,
    },
    Paged {
        offset: u64,
    },
    Pdf {
        page: usize,
        fit_page: bool,
        follow_theme: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionTab {
    File {
        path: PathBuf,
        preview: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        position: Option<ReadingPosition>,
    },
    Playlist {
        path: PathBuf,
        shuffle: bool,
    },
}

impl SessionTab {
    pub fn path(&self) -> &Path {
        match self {
            Self::File { path, .. } | Self::Playlist { path, .. } => path,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSession {
    pub roots: Vec<PathBuf>,
    pub tabs: Vec<SessionTab>,
    pub active: Option<usize>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub window_group: Option<String>,
    #[serde(default)]
    pub window_active: bool,
    #[serde(default)]
    pub show_home: bool,
}
