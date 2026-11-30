use super::Content;
use crate::{limits, resources::WorkingReservation, work::Cancellation};
use anyhow::{Result, ensure};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    time::SystemTime,
};
use superfile_core::{Document, DocumentKind};

const LINE_STRIDE: usize = 256;

/// A single retained source buffer and compact UTF-8 row boundaries.
pub struct FullSource {
    pub path: PathBuf,
    text: String,
    offsets: Vec<u32>,
    line_checkpoints: Vec<u32>,
    lines: usize,
    pub widest_row: Option<usize>,
    modified: Option<SystemTime>,
    identity: (u64, u64),
    _memory: WorkingReservation,
}

impl FullSource {
    pub fn row_count(&self) -> usize {
        self.offsets.len() - 1
    }

    pub fn row(&self, index: usize) -> Option<&str> {
        let start = *self.offsets.get(index)? as usize;
        let end = *self.offsets.get(index.checked_add(1)?)? as usize;
        Some(without_line_ending(&self.text[start..end]))
    }

    pub fn row_at_offset(&self, offset: usize) -> usize {
        self.offsets
            .partition_point(|value| *value as usize <= offset)
            .saturating_sub(1)
            .min(self.row_count().saturating_sub(1))
    }

    pub fn row_offset(&self, row: usize) -> Option<usize> {
        self.offsets.get(row).map(|offset| *offset as usize)
    }
    pub fn slice(&self, range: std::ops::Range<usize>) -> Option<&str> {
        self.text.get(range)
    }
    #[cfg(test)]
    pub fn rows_text(&self, first: usize, last: usize) -> Option<&str> {
        let start = *self.offsets.get(first)? as usize;
        let end = *self.offsets.get(last.checked_add(1)?)? as usize;
        self.text.get(start..end)
    }

    /// Search the complete original text, including matches that span display runs.
    pub fn find(
        &self,
        query: &str,
        previous: Option<std::ops::Range<usize>>,
        backwards: bool,
    ) -> Option<std::ops::Range<usize>> {
        if query.is_empty() {
            return None;
        }
        let start = if backwards {
            let end = previous.map_or(self.text.len(), |m| m.start);
            self.text
                .get(..end)?
                .rfind(query)
                .or_else(|| self.text.rfind(query))
        } else {
            let start = previous.map_or(0, |m| m.end);
            self.text
                .get(start..)?
                .find(query)
                .map(|i| start + i)
                .or_else(|| self.text.find(query))
        }?;
        Some(start..start + query.len())
    }

    pub fn line_row(&self, line: usize) -> Option<usize> {
        let index = line.checked_sub(1)?;
        if index >= self.lines {
            return None;
        }
        let start = *self.line_checkpoints.get(index / LINE_STRIDE)? as usize;
        let offset = match index % LINE_STRIDE {
            0 => start,
            n => start + self.text[start..].match_indices('\n').nth(n - 1)?.0 + 1,
        };
        Some(self.row_at_offset(offset))
    }

    pub fn fingerprint(&self) -> String {
        format!(
            "full-source:{}:{:?}:{:?}",
            self.text.len(),
            self.modified,
            self.identity
        )
    }
}

pub(super) fn read_json(path: &Path, cancel: &Cancellation) -> Result<Option<Content>> {
    cancel.check()?;
    let mut file = File::open(path)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "Not a regular file");
    if meta.len() > limits::JSON_FULL_SOURCE_BYTES {
        return Ok(None);
    }
    let identity = crate::platform::file_identity(&file)?;
    let modified = meta.modified().ok();
    let mut memory = crate::resources::pool().reserve_working(meta.len(), meta.len())?;
    let len = meta.len() as usize;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len)?;
    bytes.resize(len, 0);
    crate::work::Reader {
        inner: &mut file,
        cancel: cancel.clone(),
    }
    .read_exact(&mut bytes)?;
    let after = file.metadata()?;
    ensure!(
        after.len() == meta.len() && after.modified().ok() == modified,
        "File changed while reading; retry"
    );
    cancel.check()?;
    ensure!(
        !bytes.contains(&0),
        "Binary content cannot be displayed as UTF-8 text"
    );
    let text = String::from_utf8(bytes)?;
    let path = std::path::absolute(path)?;
    if meta.len() <= limits::TEXT_EDITABLE_BYTES && super::fits_text_editor(&text) {
        return Ok(Some(Content::File(Document {
            format: Default::default(),
            kind: DocumentKind::from_path(&path),
            path,
            text,
        })));
    }

    // Count before allocating so blank-line-heavy inputs cannot overrun the
    // shared budget. The index contains byte boundaries, with no shaped text.
    let mut rows = 0;
    let mut lines = 1;
    for end in row_ends(&text) {
        if rows % 4096 == 0 {
            cancel.check()?;
        }
        rows += 1;
        lines += usize::from(text.as_bytes()[end - 1] == b'\n');
    }
    let mut offsets = Vec::new();
    let checkpoints = lines.div_ceil(LINE_STRIDE);
    let index_bytes = (rows + 1 + checkpoints) * size_of::<u32>();
    memory.try_grow_to(text.capacity() as u64 + index_bytes as u64)?;
    offsets.try_reserve_exact(rows + 1)?;
    offsets.push(0);
    let mut line_checkpoints = Vec::new();
    line_checkpoints.try_reserve_exact(checkpoints)?;
    line_checkpoints.push(0);
    let mut logical_line = 0;
    let mut widest_row = None;
    let mut widest = 0;
    let mut start = 0;
    for (row, end) in row_ends(&text).enumerate() {
        if row % 4096 == 0 {
            cancel.check()?;
        }
        let width = without_line_ending(&text[start..end]).chars().count();
        if width > widest {
            widest = width;
            widest_row = Some(row);
        }
        offsets.push(end as u32);
        if text.as_bytes()[end - 1] == b'\n' {
            logical_line += 1;
            if logical_line % LINE_STRIDE == 0 {
                line_checkpoints.push(end as u32);
            }
        }
        start = end;
    }
    cancel.check()?;
    Ok(Some(Content::FullSource(FullSource {
        path,
        text,
        offsets,
        line_checkpoints,
        lines,
        widest_row,
        modified,
        identity,
        _memory: memory,
    })))
}

fn without_line_ending(row: &str) -> &str {
    row.strip_suffix('\n')
        .map_or(row, |line| line.strip_suffix('\r').unwrap_or(line))
}

fn row_ends(text: &str) -> impl Iterator<Item = usize> + '_ {
    let mut line_start = 0;
    text.split_inclusive('\n').flat_map(move |line| {
        let start = line_start;
        line_start += line.len();
        let content_len = without_line_ending(line).len();
        let mut offset = 0;
        std::iter::from_fn(move || {
            if offset == line.len() {
                return None;
            }
            let mut end = (offset + limits::TEXT_LAYOUT_RUN_BYTES).min(content_len);
            while !line.is_char_boundary(end) {
                end += 1;
            }
            offset = if end >= content_len { line.len() } else { end };
            Some(start + offset)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_logical_lines_ignore_wrapped_display_rows() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("lines.json");
        let long = "a".repeat(limits::TEXT_LINE_BYTES + 1);
        let text = format!("{long}\n{}last", "中\r\n".repeat(LINE_STRIDE * 2 + 7));
        std::fs::write(&path, text)?;
        let Some(Content::FullSource(source)) = read_json(&path, &Default::default())? else {
            panic!("long line should use full source");
        };
        assert_eq!(
            source.row(source.line_row(1).unwrap()).unwrap().len(),
            limits::TEXT_LAYOUT_RUN_BYTES
        );
        assert!(source.line_row(2).unwrap() > 1);
        assert_eq!(
            source.row(source.line_row(LINE_STRIDE * 2 + 9).unwrap()),
            Some("last")
        );
        assert!(source.line_row(LINE_STRIDE * 2 + 10).is_none());
        Ok(())
    }

    #[test]
    fn json_with_a_long_utf8_line_keeps_the_complete_source() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("document.JSON");
        std::fs::write(&path, "{}")?;
        assert!(matches!(
            super::super::read_content(&path)?,
            Content::File(_)
        ));

        let run = format!("{}中", "a".repeat(limits::TEXT_LAYOUT_RUN_BYTES - 1));
        let value = run.repeat(limits::TEXT_LINE_BYTES / run.len() + 1);
        let text = format!("{{\r\n\"key\": \"{value}\"\r\n}}");
        std::fs::write(&path, &text)?;
        let Content::FullSource(source) = super::super::read_content(&path)? else {
            panic!("oversized JSON line should open in full source mode");
        };
        assert_eq!(source.line_row(1), Some(0));
        assert_eq!(source.line_row(3), Some(source.row_count() - 1));
        assert_eq!(source.line_row(4), None);
        let query = "aa中aa";
        let first = source.find(query, None, false).unwrap();
        let second = source.find(query, Some(first.clone()), false).unwrap();
        assert_ne!(first, second);
        assert_eq!(source.find(query, Some(second), true), Some(first));
        assert_eq!(
            source.rows_text(0, source.row_count() - 1),
            Some(text.as_str())
        );
        assert_eq!(source.text, text);
        let rows = (0..source.row_count())
            .map(|row| source.row(row).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows.first(), Some(&"{"));
        assert_eq!(rows.last(), Some(&"}"));
        assert!(
            rows.iter()
                .all(|row| row.len() <= limits::TEXT_LAYOUT_RUN_BYTES + 3)
        );
        assert_eq!(rows.concat(), text.replace("\r\n", ""));
        Ok(())
    }

    #[test]
    fn files_above_the_full_source_budget_are_left_to_paging() -> Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        file.as_file().set_len(limits::JSON_FULL_SOURCE_BYTES + 1)?;
        assert!(read_json(file.path(), &Cancellation::default())?.is_none());
        Ok(())
    }
}
