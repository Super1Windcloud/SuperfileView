//! Literal search in local editable documents, with bounded result pages.
use crate::{files, limits, work::Cancellation};
use anyhow::{Result, ensure};
use std::path::{Path, PathBuf};

pub struct Hit {
    pub path: PathBuf,
    pub line: usize,
    pub byte_offset: Option<usize>,
    pub excerpt: String,
}

#[derive(Default)]
pub struct Results {
    pub hits: Vec<Hit>,
    pub more: bool,
    pub unreadable: usize,
}

pub fn search(
    roots: &[PathBuf],
    query: &str,
    offset: usize,
    cancel: &Cancellation,
) -> Result<Results> {
    let mut result = Results::default();
    if query.is_empty() {
        return Ok(result);
    }
    let mut ordered = roots.to_vec();
    ordered.sort();
    ordered.dedup();
    let mut skipped = 0;
    for root in ordered
        .iter()
        .filter(|r| !ordered.iter().any(|p| p != *r && r.starts_with(p)))
    {
        for entry in ignore::WalkBuilder::new(root)
            .hidden(false)
            .follow_links(false)
            .filter_entry(|entry| entry.file_name() != ".git")
            .sort_by_file_name(|a, b| a.cmp(b))
            .build()
        {
            cancel.check()?;
            let Ok(entry) = entry else {
                result.unreadable += 1;
                continue;
            };
            let path = entry.path();
            if !entry.file_type().is_some_and(|ft| ft.is_file()) || !files::is_text_save_path(path)
            {
                continue;
            }
            if entry
                .metadata()
                .is_ok_and(|meta| meta.len() > files::MAX_DOCUMENT_BYTES)
            {
                continue;
            }
            let Ok(doc) = files::read_document_cancellable(path, cancel) else {
                result.unreadable += 1;
                continue;
            };
            let prefix = match doc.format.encoding {
                superfile_core::text_format::Encoding::Utf8 => Some(0usize),
                superfile_core::text_format::Encoding::Utf8Bom => Some(3),
                _ => None,
            };
            if prefix.is_none() && !crate::documents::fits_text_editor(&doc.text) {
                continue;
            }
            for (line, text) in doc.text.lines().enumerate() {
                if line % 4096 == 0 {
                    cancel.check()?
                }
                let Some(column) = text.find(query) else {
                    continue;
                };
                if skipped < offset {
                    skipped += 1;
                    continue;
                }
                if result.hits.len() == limits::WORKSPACE_SEARCH_RESULTS {
                    result.more = true;
                    return Ok(result);
                }
                let before = &text[..column];
                let start = before.char_indices().rev().nth(24).map_or(0, |(i, _)| i);
                result.hits.push(Hit {
                    path: path.to_owned(),
                    line: line + 1,
                    byte_offset: prefix
                        .map(|bom| text.as_ptr().addr() - doc.text.as_ptr().addr() + bom),
                    excerpt: text[start..].chars().take(160).collect(),
                });
            }
        }
    }
    cancel.check()?;
    Ok(result)
}

pub struct Replacement {
    pub document: superfile_core::Document,
    pub after: String,
    pub count: usize,
}

pub fn replacement(
    path: &Path,
    query: &str,
    replacement: &str,
    cancel: &Cancellation,
) -> Result<Replacement> {
    ensure!(!query.is_empty(), "Empty search expression");
    let document = files::read_document_cancellable(path, cancel)?;
    let count = document.text.matches(query).count();
    ensure!(count > 0, "No matching text in this file");
    let new_len = (document.text.len() - count * query.len())
        .checked_add(count.saturating_mul(replacement.len()));
    ensure!(
        new_len.is_some_and(|size| size as u64 <= files::MAX_DOCUMENT_BYTES),
        "Replacement exceeds the text editor limit"
    );
    let after = document.text.replace(query, replacement);
    ensure!(
        crate::documents::fits_text_editor(&after)
            && crate::documents::fits_text_editor(&document.text),
        "Replacement exceeds editor layout limits"
    );
    cancel.check()?;
    Ok(Replacement {
        document,
        after,
        count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_results_keep_paths_lines_and_exact_source() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let nested = dir.path().join("sub");
        std::fs::create_dir(&nested)?;
        let path = nested.join("a.txt");
        std::fs::write(&path, "中\r\nfoo foo\r\nfoo")?;
        let cancel = Cancellation::default();
        let results = search(&[dir.path().into(), nested], "foo", 1, &cancel)?;
        assert_eq!(results.hits.len(), 1);
        assert_eq!(results.hits[0].line, 3);
        let changes = replacement(&path, "foo", "新", &cancel)?;
        assert_eq!(changes.count, 3);
        assert_eq!(changes.after, "中\r\n新 新\r\n新");
        assert_eq!(std::fs::read_to_string(path)?, changes.document.text);
        Ok(())
    }
}
