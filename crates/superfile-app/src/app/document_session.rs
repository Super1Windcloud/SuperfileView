//! Identity and saved state survive view replacement and window movement.
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
use superfile_core::ContentSnapshot;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DocumentVersion {
    id: u64,
    revision: u64,
}

pub(crate) struct DocumentSession {
    pub merge_pending: bool,
    pub source_missing: bool,
    pub path_reload: bool,
    pub temporary: bool,
    pub remote_editing: bool,
    pub remote: Option<superfile_services::remote::Session>,
    pub remote_version: Option<superfile_services::remote::RemoteVersion>,
    pub path: PathBuf,
    pub edit: Option<super::edit_session::EditSession>,
    pub snapshot: ContentSnapshot,
    pub text_format: superfile_core::text_format::TextFormat,
    pub encoding_override: Option<superfile_core::text_format::Encoding>,
    pub user_readonly: bool,
    // An explicit view format must never become a filesystem or SFTP destination.
    pub text_mode: Option<&'static str>,
    pub draft_directory: Option<PathBuf>,
    pub recovery_key: Option<String>,
    version: DocumentVersion,
}
impl DocumentSession {
    pub fn new(path: PathBuf, snapshot: ContentSnapshot) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            merge_pending: false,
            source_missing: false,
            path_reload: false,
            temporary: false,
            remote_editing: false,
            remote: None,
            remote_version: None,
            path,
            edit: None,
            snapshot,
            text_format: Default::default(),
            encoding_override: None,
            user_readonly: false,
            text_mode: None,
            draft_directory: None,
            recovery_key: None,
            version: DocumentVersion {
                id: NEXT.fetch_add(1, Ordering::Relaxed),
                revision: 0,
            },
        }
    }
    pub fn with_edit(mut self, edit: Option<super::edit_session::EditSession>) -> Self {
        if edit.is_some() && self.snapshot.saved_text().is_some() {
            self.recovery_key = Some(format!(
                "{}-{}-{}",
                std::process::id(),
                self.version.id,
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ));
        }
        self.edit = edit;
        self
    }
    pub fn version(&self) -> DocumentVersion {
        self.version
    }
    pub fn mark_saved(&mut self, snapshot: ContentSnapshot) {
        self.snapshot = snapshot;
        self.advance_revision();
    }
    pub fn advance_revision(&mut self) {
        self.version.revision += 1;
    }
    pub fn inherit_identity(&mut self, previous: &Self) {
        self.temporary = previous.temporary;
        self.remote = previous.remote.clone();
        self.remote_editing = previous.remote_editing;
        self.encoding_override = previous.encoding_override;
        self.user_readonly = previous.user_readonly;
        self.version = previous.version;
        self.advance_revision();
        self.recovery_key.clone_from(&previous.recovery_key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reload_preserves_identity_but_reopen_does_not() {
        let mut original =
            DocumentSession::new("note.txt".into(), ContentSnapshot::Text("old".into()));
        original.recovery_key = Some("recovery".into());
        let requested = original.version();
        original.mark_saved(ContentSnapshot::Text("saved".into()));
        assert_ne!(requested, original.version());
        let mut replacement = DocumentSession::new(
            original.path.clone(),
            ContentSnapshot::Text("external".into()),
        );
        replacement.inherit_identity(&original);
        assert_eq!(replacement.version.id, requested.id);
        assert_ne!(replacement.version(), original.version());
        assert_eq!(replacement.recovery_key, original.recovery_key);
        let reopened = DocumentSession::new(original.path.clone(), ContentSnapshot::Untracked);
        assert_ne!(reopened.version.id, requested.id);
    }
}
