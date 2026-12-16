//! SSH connection records, SFTP browsing, and explicit text writeback. Call on background workers.
mod sftp;

use crate::{storage, work::Cancellation};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use superfile_core::DirectoryEntry;

/// SFTP uses POSIX paths even when the client uses Windows paths for its cache.
pub fn is_absolute_path(path: &Path) -> bool {
    path.as_os_str().as_encoded_bytes().starts_with(b"/")
}

pub fn join_path(parent: &Path, child: &Path) -> PathBuf {
    if is_absolute_path(child) || parent.as_os_str().is_empty() {
        return child.to_owned();
    }
    let mut result = parent.as_os_str().to_owned();
    if !result.as_encoded_bytes().ends_with(b"/") {
        result.push("/");
    }
    result.push(child);
    PathBuf::from(result)
}

fn cache_path(root: &Path, path: &Path) -> Result<PathBuf> {
    ensure!(is_absolute_path(path), "Remote path must be absolute");
    let mut cache = root.to_owned();
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(name) => {
                #[cfg(windows)]
                {
                    let name = name.to_str().context("Invalid remote filename")?;
                    let stem = name
                        .split('.')
                        .next()
                        .unwrap_or("")
                        .trim_end()
                        .to_ascii_uppercase();
                    ensure!(
                        !name.ends_with([' ', '.'])
                            && !name.contains([':', '*', '?', '"', '<', '>', '|'])
                            && !name.chars().any(char::is_control)
                            && !matches!(
                                stem.as_str(),
                                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                            )
                            && !stem
                                .strip_prefix("COM")
                                .or_else(|| stem.strip_prefix("LPT"))
                                .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit()
                                    || matches!(n, "¹" | "²" | "³")),
                        "Remote filename cannot be cached on Windows"
                    );
                }
                cache.push(name);
            }
            _ => anyhow::bail!("Invalid remote path"),
        }
    }
    Ok(cache)
}

fn document_url(path: &Path) -> Result<url::Url> {
    #[cfg(unix)]
    return url::Url::from_file_path(path)
        .map_err(|_| anyhow::anyhow!("Invalid remote document path"));
    #[cfg(windows)]
    {
        let mut url = url::Url::parse("file:///")?;
        let mut segments = url.path_segments_mut().expect("file URL is hierarchical");
        for component in path.components() {
            if let Component::Normal(name) = component {
                segments.push(name.to_str().context("Invalid remote filename")?);
            }
        }
        drop(segments);
        Ok(url)
    }
}

fn resource_path(url: url::Url) -> Option<PathBuf> {
    if url.scheme() != "file" || url.host_str().is_some() {
        return None;
    }
    #[cfg(unix)]
    return url.to_file_path().ok();
    #[cfg(windows)]
    {
        let path = percent_encoding::percent_decode_str(url.path())
            .decode_utf8()
            .ok()?;
        (!path.contains(['\\', '\0'])).then(|| PathBuf::from(path.as_ref()))
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Connection {
    pub id: String,
    pub name: String,
    pub host: String,
    pub user: String,
    pub port: Option<u16>,
    pub identity: Option<PathBuf>,
    #[serde(default)]
    pub last_directory: Option<PathBuf>,
}
impl Connection {
    pub fn label(&self) -> String {
        if self.name.trim().is_empty() {
            self.address()
        } else {
            self.name.clone()
        }
    }
    pub fn address(&self) -> String {
        let host = if self.user.is_empty() {
            self.host.clone()
        } else {
            format!("{}@{}", self.user, self.host)
        };
        self.port
            .map_or(host.clone(), |port| format!("{host}:{port}"))
    }
    pub fn validate(&mut self) -> Result<()> {
        self.host = self.host.trim().to_owned();
        self.user = self.user.trim().to_owned();
        if let Some((user, host)) = self.host.rsplit_once('@') {
            if self.user.is_empty() {
                self.user = user.to_owned();
            }
            self.host = host.to_owned();
        }
        ensure!(
            !self.host.is_empty()
                && !self.host.starts_with('-')
                && !self.host.chars().any(char::is_whitespace),
            "Enter a valid SSH host"
        );
        ensure!(
            !self.user.starts_with('-') && !self.user.chars().any(char::is_whitespace),
            "Enter a valid SSH username"
        );
        ensure!(self.port != Some(0), "SSH port must be between 1 and 65535");
        if let Some(identity) = &self.identity {
            ensure!(identity.is_file(), "The private key file does not exist");
        }
        if self.id.is_empty() {
            self.id = format!(
                "ssh-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_nanos()
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RemoteWorkspace {
    pub connection: String,
    pub roots: Vec<PathBuf>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Catalog {
    pub connections: Vec<Connection>,
    pub workspaces: BTreeMap<String, RemoteWorkspace>,
}
pub fn load_catalog() -> Result<Catalog> {
    storage::record(&storage::open()?, "remote", "catalog")?
        .map(|text| serde_json::from_str(&text).context("Cannot read SSH connections"))
        .transpose()
        .map(Option::unwrap_or_default)
}
pub fn save_catalog(catalog: &Catalog) -> Result<()> {
    storage::set_record(
        &storage::open()?,
        "remote",
        "catalog",
        &serde_json::to_string(catalog)?,
    )
}
pub fn workspace_id(connection: &str, roots: &[PathBuf]) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(connection.as_bytes());
    for root in roots {
        hash.update([0]);
        hash.update(root.as_os_str().as_encoded_bytes());
    }
    format!("ssh-workspace-{}", hex::encode(hash.finalize()))
}
pub fn is_remote_id(id: &str) -> bool {
    id.starts_with("ssh-workspace-")
}

#[derive(Clone)]
pub struct Session {
    pub connection: Connection,
    pub home: PathBuf,
    transport: Arc<Mutex<sftp::Sftp>>,
    pub received: Arc<AtomicU64>,
    connected: Arc<std::sync::atomic::AtomicBool>,
    atomic_save: Arc<std::sync::atomic::AtomicBool>,
    cache: Arc<tempfile::TempDir>,
    versions: Arc<Mutex<BTreeMap<PathBuf, RemoteVersion>>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileStamp {
    pub owner: Option<(u32, u32)>,
    pub size: Option<u64>,
    pub modified: Option<u32>,
    pub mode: u32,
}

pub type RemoteVersion = BTreeMap<PathBuf, Option<FileStamp>>;
impl Session {
    pub fn connect(connection: Connection, cancel: &Cancellation) -> Result<Self> {
        let transport = sftp::Sftp::connect(&connection, cancel)?;
        Self::from_transport(connection, transport, cancel)
    }
    #[cfg(all(unix, feature = "test-support"))]
    #[doc(hidden)]
    pub fn from_native_test_server(executable: &Path, root: &Path) -> Result<Self> {
        use std::os::unix::process::CommandExt;
        let mut command = std::process::Command::new(executable);
        command.arg("-d").arg(root).process_group(0);
        let cancel = Cancellation::default();
        let transport = sftp::Sftp::start(command, &cancel)?;
        Self::from_transport(
            Connection {
                host: "127.0.0.1".into(),
                ..Default::default()
            },
            transport,
            &cancel,
        )
    }
    fn from_transport(
        connection: Connection,
        mut transport: sftp::Sftp,
        cancel: &Cancellation,
    ) -> Result<Self> {
        let home = transport.realpath(Path::new("."), cancel)?;
        let cache = tempfile::Builder::new()
            .prefix("superfile-remote-")
            .tempdir()?;
        Ok(Self {
            connection,
            home,
            atomic_save: Arc::new(std::sync::atomic::AtomicBool::new(
                transport.supports_replace(),
            )),
            transport: Arc::new(Mutex::new(transport)),
            received: Arc::new(AtomicU64::new(0)),
            cache: Arc::new(cache),
            versions: Default::default(),
            connected: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        })
    }
    fn with_transport<T>(
        &self,
        cancel: &Cancellation,
        operation: impl FnOnce(&mut sftp::Sftp) -> Result<T>,
    ) -> Result<T> {
        loop {
            cancel.check()?;
            match self.transport.try_lock() {
                Ok(mut transport) => {
                    if !transport.healthy() {
                        self.connected.store(false, Ordering::Relaxed);
                        *transport = sftp::Sftp::connect(&self.connection, cancel)?;
                        self.atomic_save
                            .store(transport.supports_replace(), Ordering::Relaxed);
                    }
                    let result = operation(&mut transport);
                    self.connected.store(transport.healthy(), Ordering::Relaxed);
                    return result;
                }
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    anyhow::bail!("SSH connection closed; reconnect to continue")
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(20))
                }
            }
        }
    }
    pub fn supports_atomic_save(&self) -> bool {
        self.atomic_save.load(Ordering::Relaxed)
    }
    pub fn save_text(
        &self,
        path: &Path,
        original: &RemoteVersion,
        expected: &[u8],
        output: &[u8],
        cancel: &Cancellation,
    ) -> Result<RemoteVersion> {
        ensure!(
            output.len() as u64 <= crate::files::MAX_DOCUMENT_BYTES,
            "Remote text exceeds editor limit"
        );
        let stamp = original
            .get(path)
            .and_then(Option::as_ref)
            .context("Remote file has no opened version")?;
        let target = self.cache_path(path)?;
        let mut cache =
            tempfile::NamedTempFile::new_in(target.parent().context("Invalid remote cache path")?)?;
        use std::io::Write;
        cache.write_all(output)?;
        crate::platform::restrict_permissions(cache.path(), 0o400)?;
        let saved = self.with_transport(cancel, |t| {
            let saved = t.replace_text(path, stamp, expected, output, cancel)?;
            cache
                .into_temp_path()
                .persist(&target)
                .map_err(|e| e.error)
                .context("Remote write acknowledged. Retry to refresh the local cache.")?;
            Ok(saved)
        })?;
        let mut version = original.clone();
        version.insert(path.to_owned(), Some(saved));
        self.versions
            .lock()
            .map_err(|_| anyhow::anyhow!("Remote version cache unavailable"))?
            .insert(path.to_owned(), version.clone());
        Ok(version)
    }
    pub fn is_connected(&self) -> bool {
        match self.transport.try_lock() {
            Ok(transport) => transport.healthy(),
            Err(std::sync::TryLockError::WouldBlock) => self.connected.load(Ordering::Relaxed),
            Err(std::sync::TryLockError::Poisoned(_)) => false,
        }
    }
    pub fn is_idle(&self) -> bool {
        self.transport
            .try_lock()
            .is_ok_and(|transport| transport.healthy())
    }
    pub fn loaded_version(&self, path: &Path) -> Option<RemoteVersion> {
        self.versions.lock().ok()?.get(path).cloned()
    }
    pub fn has_changed(&self, version: &RemoteVersion, cancel: &Cancellation) -> Result<bool> {
        self.with_transport(cancel, |transport| {
            for (path, previous) in version {
                cancel.check()?;
                if transport.stat_optional(path, cancel)? != *previous {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }
    pub fn list(
        &self,
        path: &Path,
        cancel: &Cancellation,
    ) -> Result<(PathBuf, Vec<DirectoryEntry>)> {
        self.with_transport(cancel, |transport| {
            let path = transport.realpath(path, cancel)?;
            let entries = transport.list(&path, cancel)?;
            Ok((path, entries))
        })
    }
    pub fn list_entries(&self, path: &Path, cancel: &Cancellation) -> Result<Vec<DirectoryEntry>> {
        self.with_transport(cancel, |transport| transport.list(path, cancel))
    }
    pub fn search(
        &self,
        roots: &[PathBuf],
        query: &str,
        offset: usize,
        cancel: &Cancellation,
    ) -> Result<crate::workspace::SearchPage> {
        let query = query.trim().to_lowercase();
        let mut paths = Vec::new();
        let mut skipped = 0;
        let mut pending = roots.iter().rev().cloned().collect::<Vec<_>>();
        let mut seen = std::collections::HashSet::new();
        while let Some(directory) = pending.pop() {
            cancel.check()?;
            if !seen.insert(directory.clone()) {
                continue;
            }
            for entry in self.list_entries(&directory, cancel)?.into_iter().rev() {
                if entry.path.file_name().is_some_and(|name| name == ".git") {
                    continue;
                }
                if entry.is_dir {
                    if !entry.is_symlink {
                        pending.push(entry.path);
                    }
                    continue;
                }
                if !entry.path.to_string_lossy().to_lowercase().contains(&query) {
                    continue;
                }
                if skipped < offset {
                    skipped += 1;
                    continue;
                }
                if paths.len() == crate::limits::WORKSPACE_SEARCH_RESULTS {
                    return Ok(crate::workspace::SearchPage { paths, more: true });
                }
                paths.push(entry.path);
            }
        }
        Ok(crate::workspace::SearchPage { paths, more: false })
    }
    pub fn cache_path(&self, path: &Path) -> Result<PathBuf> {
        cache_path(self.cache.path(), path)
    }
    pub fn remote_path(&self, cached: &Path) -> Option<PathBuf> {
        let relative = cached.strip_prefix(self.cache.path()).ok()?;
        let mut path = PathBuf::from("/");
        for component in relative.components() {
            match component {
                Component::Normal(name) => path = join_path(&path, Path::new(name)),
                Component::ParentDir => {
                    path.pop();
                }
                _ => {}
            }
        }
        Some(path)
    }
    pub fn download(&self, path: &Path, cancel: &Cancellation) -> Result<PathBuf> {
        let target = self.cache_path(path)?;
        std::fs::create_dir_all(target.parent().context("Invalid remote file path")?)?;
        self.received.store(0, Ordering::Relaxed);
        self.with_transport(cancel, |transport| {
            transport.download(path, &target, &self.received, cancel)
        })?;
        Ok(target)
    }
    /// Read an independent version for comparison or merge. A failed decode or
    /// a cancelled comparison must not replace the open document's cache.
    pub fn read_text_version(
        &self,
        path: &Path,
        encoding: Option<superfile_core::text_format::Encoding>,
        cancel: &Cancellation,
    ) -> Result<(superfile_core::Document, RemoteVersion)> {
        let cached = self.cache_path(path)?;
        let dir = tempfile::tempdir()?;
        let target = dir
            .path()
            .join(cached.file_name().context("Missing remote filename")?);
        let stamp = self.with_transport(cancel, |transport| {
            let stamp = transport.stat(path, cancel)?;
            ensure!(
                stamp
                    .size
                    .is_some_and(|size| size <= crate::files::MAX_DOCUMENT_BYTES),
                "Remote text exceeds editor limit"
            );
            transport.download(path, &target, &AtomicU64::new(0), cancel)?;
            ensure!(
                transport.stat(path, cancel)? == stamp,
                "Remote file changed while opening. Retry the read."
            );
            Ok(stamp)
        })?;
        let mut doc = crate::files::read_with_encoding(&target, encoding, cancel)?;
        doc.path = cached;
        Ok((doc, RemoteVersion::from([(path.to_owned(), Some(stamp))])))
    }

    pub fn read_content(
        &self,
        path: &Path,
        cancel: &Cancellation,
    ) -> Result<crate::documents::Content> {
        let stamp = self.with_transport(cancel, |transport| transport.stat(path, cancel))?;
        let target = self.download(path, cancel)?;
        ensure!(
            self.with_transport(cancel, |transport| transport.stat(path, cancel))? == stamp,
            "Remote file changed while opening. Retry the read."
        );
        let mut version = RemoteVersion::from([(path.to_path_buf(), Some(stamp))]);
        let content = crate::documents::read_content_cancellable(&target, cancel)?;
        if matches!(content, crate::documents::Content::Sqlite(_)) {
            for suffix in ["-wal", "-journal"] {
                let sidecar = PathBuf::from(format!("{}{suffix}", path.display()));
                if let Ok(cached) = self.cache_path(&sidecar) {
                    let _ = std::fs::remove_file(cached);
                }
                self.read_dependency(&sidecar, &mut version, cancel);
                cancel.check()?;
            }
        }
        if let crate::documents::Content::File(document) = &content {
            let extension = path
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or_default();
            let html =
                extension.eq_ignore_ascii_case("html") || extension.eq_ignore_ascii_case("htm");
            if html || document.kind == superfile_core::DocumentKind::Markdown {
                let base = document_url(path)?;
                for uri in crate::markup_images::image_uris(&document.text, html) {
                    cancel.check()?;
                    let Ok(url) = base.join(&uri) else {
                        continue;
                    };
                    if let Some(resource) = resource_path(url)
                        && resource != path
                    {
                        self.read_dependency(&resource, &mut version, cancel);
                    }
                }
            }
        }
        cancel.check()?;
        self.versions
            .lock()
            .map_err(|_| anyhow::anyhow!("Remote version cache unavailable"))?
            .insert(path.to_path_buf(), version);
        Ok(content)
    }

    fn read_dependency(&self, path: &Path, version: &mut RemoteVersion, cancel: &Cancellation) {
        match self.with_transport(cancel, |transport| transport.stat_optional(path, cancel)) {
            Ok(Some(stamp)) if self.download(path, cancel).is_ok() => {
                version.insert(path.to_path_buf(), Some(stamp));
            }
            Ok(None) => {
                if let Ok(cached) = self.cache_path(path) {
                    let _ = std::fs::remove_file(cached);
                }
                version.insert(path.to_path_buf(), None);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod path_tests {
    use super::*;

    #[test]
    fn saved_ssh_workspace_ids_remain_stable() {
        let roots = [PathBuf::from("/home/user"), PathBuf::from("/work")];
        assert_eq!(
            workspace_id("example", &roots),
            "ssh-workspace-1ed0fc1f8bdfa8a5995c149f2a40342ed6f6198563d574fbd544f4cd7f5270b8"
        );
    }

    #[test]
    fn remote_paths_keep_posix_separators_and_stay_inside_the_cache() -> Result<()> {
        let root = tempfile::tempdir()?;
        let file = join_path(Path::new("/home/user"), Path::new("文 #1.md"));
        assert_eq!(file.as_os_str(), "/home/user/文 #1.md");
        assert_eq!(
            cache_path(root.path(), &file)?,
            root.path().join("home").join("user").join("文 #1.md")
        );
        assert!(cache_path(root.path(), Path::new("/../escape")).is_err());
        assert!(cache_path(root.path(), Path::new("relative")).is_err());
        let url = document_url(&file)?.join("../images/%23one.png")?;
        assert_eq!(
            resource_path(url).as_deref(),
            Some(Path::new("/home/images/#one.png"))
        );
        Ok(())
    }
}
