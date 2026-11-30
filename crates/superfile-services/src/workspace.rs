use crate::limits as reader_limits;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use ignore::WalkBuilder;
use superfile_core::DirectoryEntry;

pub struct FolderSnapshot {
    pub root: PathBuf,
    pub entries: Vec<DirectoryEntry>,
}

pub fn create_folder(path: &Path) -> Result<()> {
    std::fs::create_dir(path).with_context(|| format!("Cannot create folder {}", path.display()))
}

pub fn open_folder(path: &Path) -> Result<FolderSnapshot> {
    open_folder_cancellable(path, &crate::work::Cancellation::default())
}

pub fn open_folder_cancellable(
    path: &Path,
    cancel: &crate::work::Cancellation,
) -> Result<FolderSnapshot> {
    cancel.check()?;
    let root = path
        .canonicalize()
        .with_context(|| format!("Cannot open {}", path.display()))?;
    let entries = list_directory_cancellable(&root, cancel)?;
    Ok(FolderSnapshot { root, entries })
}

/// Read only immediate children, including directory links for on-demand expansion.
/// Recursive walks still do not follow links.
pub fn list_directory(path: &Path) -> Result<Vec<DirectoryEntry>> {
    list_directory_cancellable(path, &crate::work::Cancellation::default())
}

pub fn list_directory_cancellable(
    path: &Path,
    cancel: &crate::work::Cancellation,
) -> Result<Vec<DirectoryEntry>> {
    cancel.check()?;
    ensure!(path.is_dir(), "Not a directory: {}", path.display());
    let mut entries = Vec::new();
    for entry in WalkBuilder::new(path)
        .max_depth(Some(1))
        .standard_filters(false)
        .follow_links(false)
        .filter_entry(|entry| entry.file_name() != ".git")
        .build()
    {
        cancel.check()?;
        let entry = entry.with_context(|| format!("Cannot read {}", path.display()))?;
        if entry.depth() == 0 {
            continue;
        }
        let Some(kind) = entry.file_type() else {
            continue;
        };
        // Resolve only the entry type; retain the link path so expansion stays
        // inside the current workspace instead of opening its target as a workspace.
        let is_dir = kind.is_dir() || (kind.is_symlink() && entry.path().is_dir());
        let is_document_package = is_dir && crate::preview::is_iwork(entry.path());
        entries.push(DirectoryEntry {
            path: entry.into_path(),
            is_dir: is_dir && !is_document_package,
            is_symlink: kind.is_symlink(),
        });
    }
    cancel.check()?;
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.path.file_name().cmp(&b.path.file_name()))
    });
    Ok(entries)
}

pub struct SearchPage {
    pub paths: Vec<PathBuf>,
    pub more: bool,
}
pub fn search_files(root: &Path, query: &str) -> Vec<PathBuf> {
    search_page(
        &[root.to_path_buf()],
        query,
        0,
        &crate::work::Cancellation::default(),
    )
    .map(|page| page.paths)
    .unwrap_or_default()
}
pub fn search_page(
    roots: &[PathBuf],
    query: &str,
    offset: usize,
    cancel: &crate::work::Cancellation,
) -> Result<SearchPage> {
    let query = query.trim().to_lowercase();
    let mut paths = Vec::new();
    if query.is_empty() {
        return Ok(SearchPage { paths, more: false });
    }
    let mut roots = roots.to_vec();
    roots.sort();
    roots.dedup();
    let roots: Vec<_> = roots
        .iter()
        .filter(|root| {
            !roots
                .iter()
                .any(|other| other != *root && root.starts_with(other))
        })
        .collect();
    let mut skipped = 0;
    for root in roots {
        for entry in WalkBuilder::new(root)
            .standard_filters(false)
            .follow_links(false)
            .filter_entry(|entry| entry.file_name() != ".git")
            .sort_by_file_name(|a, b| a.cmp(b))
            .build()
        {
            cancel.check()?;
            let Ok(entry) = entry else {
                continue;
            };
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            let path = entry.into_path();
            if !path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .to_lowercase()
                .contains(&query)
            {
                continue;
            }
            if skipped < offset {
                skipped += 1;
                continue;
            }
            if paths.len() == reader_limits::WORKSPACE_SEARCH_RESULTS {
                return Ok(SearchPage { paths, more: true });
            }
            paths.push(path);
        }
    }
    Ok(SearchPage { paths, more: false })
}

pub fn trash_entry(path: &Path) -> Result<()> {
    let _guard = crate::files::SAVE_LOCK
        .lock()
        .map_err(|_| anyhow::anyhow!("File operation lock unavailable"))?;
    let path = std::path::absolute(path)?;
    ensure!(
        path.parent().is_some() && path.file_name().is_some(),
        "Cannot trash a filesystem root"
    );
    std::fs::symlink_metadata(&path).context("The item no longer exists")?;
    trash::delete(&path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn opening_folder_does_not_wait_for_git_or_scan_descendants() -> Result<()> {
        let temp = tempfile::tempdir()?;
        fs::write(temp.path().join(".git"), "gitdir: /does/not/exist")?;
        fs::create_dir(temp.path().join("nested"))?;
        fs::write(temp.path().join("nested/hidden-from-first-level.txt"), "")?;
        let snapshot = open_folder(temp.path())?;
        assert_eq!(snapshot.root, temp.path().canonicalize()?);
        assert_eq!(snapshot.entries.len(), 1);
        assert_eq!(snapshot.entries[0].path.file_name().unwrap(), "nested");
        Ok(())
    }

    #[test]
    fn lists_one_level_includes_ignored_files_and_keeps_dotfiles() -> Result<()> {
        let temp = tempfile::tempdir()?;
        fs::create_dir(temp.path().join("src"))?;
        fs::write(temp.path().join("src/nested.rs"), "")?;
        fs::create_dir(temp.path().join(".git"))?;
        fs::write(temp.path().join(".gitignore"), "ignored\n")?;
        fs::write(temp.path().join("ignored"), "")?;
        fs::write(temp.path().join("main.rs"), "")?;
        let entries = list_directory(temp.path())?;
        let names: Vec<_> = entries
            .iter()
            .map(|e| e.path.file_name().unwrap().to_string_lossy())
            .collect();
        assert_eq!(names, ["src", ".gitignore", "ignored", "main.rs"]);
        assert!(entries[0].is_dir);
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn directory_symlinks_do_not_create_recursive_trees() -> Result<()> {
        let temp = tempfile::tempdir()?;
        std::os::unix::fs::symlink(temp.path(), temp.path().join("loop"))?;
        let entries = list_directory(temp.path())?;
        assert_eq!(entries.len(), 1);
        assert!(entries[0].is_symlink);
        assert!(entries[0].is_dir);
        assert_eq!(entries[0].path, temp.path().join("loop"));
        let children = list_directory(&entries[0].path)?;
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].path, temp.path().join("loop/loop"));
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Transfer {
    Move,
    Copy,
}

pub fn transfer(
    source: &Path,
    destination: &Path,
    action: Transfer,
    cancel: &crate::work::Cancellation,
) -> Result<()> {
    use std::fs;
    cancel.check()?;
    let source_parent = source
        .parent()
        .context("File has no parent")?
        .canonicalize()?;
    let target_parent = destination
        .parent()
        .context("Destination has no parent")?
        .canonicalize()?;
    let source = source_parent.join(source.file_name().context("Missing source name")?);
    let target = target_parent.join(
        destination
            .file_name()
            .context("Missing destination name")?,
    );
    let metadata = fs::symlink_metadata(&source)?;
    ensure!(source != target, "Source and destination are the same");
    ensure!(
        !metadata.is_dir() || !target.starts_with(&source),
        "Cannot place a directory inside itself"
    );
    if !metadata.is_dir() {
        crate::sqlite::ensure_transferable(&source, Some(&target))?;
    }
    if action == Transfer::Move {
        return crate::platform::replacement::rename_new(&source, &target);
    }
    let stage = tempfile::Builder::new()
        .prefix(".superfile-copy-")
        .tempdir_in(&target_parent)?;
    let staged = stage.path().join("item");
    let mut pending = vec![(source, staged.clone())];
    while let Some((source, target)) = pending.pop() {
        cancel.check()?;
        let metadata = fs::symlink_metadata(&source)?;
        if metadata.is_dir() {
            fs::create_dir(&target)?;
            for child in fs::read_dir(source)? {
                cancel.check()?;
                let child = child?;
                pending.push((child.path(), target.join(child.file_name())));
            }
        } else {
            ensure!(
                metadata.is_file(),
                "Copies support regular files and directories"
            );
            crate::sqlite::ensure_transferable(&source, None)?;
            let mut input = fs::File::open(&source)?;
            ensure!(input.metadata()?.is_file(), "Source changed during copy");
            let mut output = fs::File::create(&target)?;
            let written = cancel.copy(&mut input, &mut output)?;
            let after = input.metadata()?;
            ensure!(
                written == metadata.len()
                    && written == after.len()
                    && after.modified().ok() == metadata.modified().ok(),
                "Source changed during copy"
            );
            let times = fs::FileTimes::new();
            if let Ok(modified) = metadata.modified() {
                output.set_times(times.set_modified(modified))?;
            }
            output.sync_all()?;
            // Windows staging stays deletable even when the source is read-only.
            #[cfg(unix)]
            output.set_permissions(metadata.permissions())?;
        }
    }
    cancel.check()?;
    crate::platform::replacement::rename_new(&staged, &target)
}

pub fn relocated_path(path: &Path, old: &Path, new: &Path) -> Option<PathBuf> {
    let suffix = path.strip_prefix(old).ok()?;
    Some(if suffix.as_os_str().is_empty() {
        new.to_owned()
    } else {
        new.join(suffix)
    })
}

#[cfg(test)]
mod transfer_tests {
    use super::*;
    use std::fs;

    #[test]
    fn transfers_keep_a_live_sqlite_database_with_its_sidecars() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("active.sqlite3");
        let destination = directory.path().join("destination.sqlite3");
        let db = rusqlite::Connection::open(&source)?;
        db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE content(value TEXT); INSERT INTO content VALUES ('latest');")?;
        assert!(directory.path().join("active.sqlite3-wal").exists());
        let cancel = Default::default();
        assert!(transfer(&source, &destination, Transfer::Move, &cancel).is_err());
        assert!(transfer(&source, &destination, Transfer::Copy, &cancel).is_err());
        assert!(!destination.exists());
        assert_eq!(
            db.query_row("SELECT value FROM content", [], |row| row
                .get::<_, String>(0))?,
            "latest"
        );
        Ok(())
    }

    #[test]
    fn transfers_publish_without_overwrite_and_refuse_recursion() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("folder");
        let copied = directory.path().join("copy");
        let moved = directory.path().join("moved");
        fs::create_dir(&source)?;
        fs::write(source.join("data.txt"), "source")?;
        let cancel = Default::default();
        assert!(transfer(&source, &source.join("nested"), Transfer::Copy, &cancel).is_err());
        assert!(transfer(&source, &source.join("nested"), Transfer::Move, &cancel).is_err());
        transfer(&source, &copied, Transfer::Copy, &cancel)?;
        assert_eq!(fs::read_to_string(copied.join("data.txt"))?, "source");
        fs::write(copied.join("data.txt"), "destination")?;
        assert!(transfer(&source, &copied, Transfer::Move, &cancel).is_err());
        assert!(transfer(&source, &copied, Transfer::Copy, &cancel).is_err());
        assert_eq!(fs::read_to_string(copied.join("data.txt"))?, "destination");
        transfer(&source, &moved, Transfer::Move, &cancel)?;
        assert!(!source.exists());
        assert_eq!(fs::read_to_string(moved.join("data.txt"))?, "source");
        Ok(())
    }
}
