use crate::{files, limits, work::Cancellation};
use anyhow::{Result, ensure};
use regex::{Regex, RegexBuilder};
use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
    ops::Range,
    path::{Path, PathBuf},
};
use superfile_core::text_format::Encoding;

const MAX_STREAM_LINE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Options {
    pub case_sensitive: bool,
    pub regular_expression: bool,
    pub path_contains: String,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            case_sensitive: true,
            regular_expression: false,
            path_contains: String::new(),
        }
    }
}
impl Options {
    fn pattern(&self, query: &str) -> Result<Regex> {
        let expression = if self.regular_expression {
            query.to_owned()
        } else {
            regex::escape(query)
        };
        Ok(RegexBuilder::new(&expression)
            .case_insensitive(!self.case_sensitive)
            .build()?)
    }
}

pub struct Hit {
    pub path: PathBuf,
    pub line: usize,
    pub column: usize,
    pub range_in_line: Range<usize>,
    pub byte_offset: Option<u64>,
    pub excerpt: String,
    pub excerpt_match: Range<usize>,
    pub replaceable: bool,
}

#[derive(Default)]
pub struct Results {
    pub hits: Vec<Hit>,
    pub more: bool,
    pub unreadable: usize,
    pub incomplete: usize,
    pub skipped_paths: Vec<PathBuf>,
}

struct Scan<'a> {
    pattern: Regex,
    offset: usize,
    cancel: &'a Cancellation,
    results: Results,
}
impl Scan<'_> {
    fn line(
        &mut self,
        path: &Path,
        number: usize,
        raw_start: Option<u64>,
        raw: &str,
        replaceable: bool,
    ) -> bool {
        let line = line_content(raw);
        for matched in self.pattern.find_iter(line) {
            if self.offset > 0 {
                self.offset -= 1;
                continue;
            }
            if self.results.hits.len() == limits::WORKSPACE_SEARCH_RESULTS {
                self.results.more = true;
                return false;
            }
            let start = line[..matched.start()]
                .char_indices()
                .rev()
                .nth(24)
                .map_or(0, |(i, _)| i);
            let end = line[start..]
                .char_indices()
                .nth(160)
                .map_or(line.len(), |(i, _)| start + i);
            self.results.hits.push(Hit {
                path: path.to_owned(),
                line: number,
                column: line[..matched.start()].chars().count() + 1,
                range_in_line: matched.range(),
                byte_offset: raw_start.map(|offset| offset + matched.start() as u64),
                excerpt: line[start..end].to_owned(),
                excerpt_match: (matched.start() - start)..(matched.end().min(end) - start),
                replaceable,
            });
        }
        true
    }

    fn stream(&mut self, path: &Path) -> Result<bool> {
        let mut reader = BufReader::new(File::open(path)?);
        let mut line = Vec::new();
        let mut raw_start = 0;
        let mut line_number = 0;
        let mut complete = true;
        loop {
            self.cancel.check()?;
            line.clear();
            let read = (&mut reader)
                .take(MAX_STREAM_LINE_BYTES + 1)
                .read_until(b'\n', &mut line)?;
            if read == 0 {
                return Ok(complete);
            }
            line_number += 1;
            let mut consumed = read as u64;
            if consumed > MAX_STREAM_LINE_BYTES {
                if !line.ends_with(b"\n") {
                    loop {
                        self.cancel.check()?;
                        let buf = reader.fill_buf()?;
                        if buf.is_empty() {
                            break;
                        }
                        let newline = buf.iter().position(|byte| *byte == b'\n');
                        let bytes = newline.map_or(buf.len(), |index| index + 1);
                        reader.consume(bytes);
                        consumed += bytes as u64;
                        if newline.is_some() {
                            break;
                        }
                    }
                }
                complete = false;
            } else {
                let content = std::str::from_utf8(&line)
                    .ok()
                    .filter(|text| !text.contains('\0'));
                match content {
                    Some(text) => {
                        let trimmed = if line_number == 1 {
                            text.trim_start_matches('\u{feff}')
                        } else {
                            text
                        };
                        let start = raw_start + (text.len() - trimmed.len()) as u64;
                        if !self.line(path, line_number, Some(start), trimmed, false) {
                            return Ok(complete);
                        }
                    }
                    None => complete = false,
                }
            }
            raw_start += consumed;
        }
    }
}

fn line_content(raw: &str) -> &str {
    raw.strip_suffix('\n')
        .map_or(raw, |line| line.strip_suffix('\r').unwrap_or(line))
}

pub fn search(
    roots: &[PathBuf],
    query: &str,
    options: &Options,
    offset: usize,
    cancel: &Cancellation,
) -> Result<Results> {
    if query.is_empty() {
        return Ok(Results::default());
    }
    let mut scan = Scan {
        pattern: options.pattern(query)?,
        offset,
        cancel,
        results: Results::default(),
    };
    let path_filter = options
        .path_contains
        .trim()
        .replace('\\', "/")
        .to_lowercase();
    let mut ordered = roots.to_vec();
    ordered.sort();
    ordered.dedup();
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
                scan.results.unreadable += 1;
                continue;
            };
            let path = entry.path();
            if !entry.file_type().is_some_and(|ft| ft.is_file()) || !files::is_text_save_path(path)
            {
                continue;
            }
            if !path
                .strip_prefix(root)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "/")
                .to_lowercase()
                .contains(&path_filter)
            {
                continue;
            }
            if entry
                .metadata()
                .is_ok_and(|meta| meta.len() > files::MAX_DOCUMENT_BYTES)
            {
                match scan.stream(path) {
                    Ok(true) => {}
                    Ok(false) => {
                        scan.results.incomplete += 1;
                        scan.results.note_skipped(path);
                    }
                    Err(err) => {
                        cancel.check()?;
                        log::debug!("Cannot search {}: {err:#}", path.display());
                        scan.results.unreadable += 1;
                        scan.results.note_skipped(path);
                    }
                }
                if scan.results.more {
                    return Ok(scan.results);
                }
                continue;
            }
            let Ok(doc) = files::read_document_cancellable(path, cancel) else {
                cancel.check()?;
                scan.results.unreadable += 1;
                scan.results.note_skipped(path);
                continue;
            };
            let mut raw_start = match doc.format.encoding {
                Encoding::Utf8 => Some(0),
                Encoding::Utf8Bom => Some(3),
                _ => None,
            };
            let replaceable = crate::documents::fits_text_editor(&doc.text);
            for (line, raw) in doc.text.split_inclusive('\n').enumerate() {
                if line % 4096 == 0 {
                    cancel.check()?;
                }
                if !scan.line(path, line + 1, raw_start, raw, replaceable) {
                    return Ok(scan.results);
                }
                raw_start = raw_start.map(|at| at + raw.len() as u64);
            }
        }
    }
    cancel.check()?;
    Ok(scan.results)
}

impl Results {
    fn note_skipped(&mut self, path: &Path) {
        if self.skipped_paths.len() < 20 {
            self.skipped_paths.push(path.to_owned());
        }
    }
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
    options: &Options,
    cancel: &Cancellation,
) -> Result<Replacement> {
    ensure!(!query.is_empty(), "Empty search expression");
    let pattern = options.pattern(query)?;
    let document = files::read_document_cancellable(path, cancel)?;
    ensure!(
        crate::documents::fits_text_editor(&document.text),
        "Replacement exceeds editor layout limits"
    );
    let mut count = 0;
    let mut after = String::new();
    let mut expanded = String::new();
    let substitutions = replacement.bytes().filter(|byte| *byte == b'$').count();
    let mut append = |text: &str| -> Result<()> {
        ensure!(
            after.len().saturating_add(text.len()) as u64 <= files::MAX_DOCUMENT_BYTES,
            "Replacement exceeds the text editor limit"
        );
        after.push_str(text);
        Ok(())
    };
    for raw in document.text.split_inclusive('\n') {
        cancel.check()?;
        let line = line_content(raw);
        let mut at = 0;
        for capture in pattern.captures_iter(line) {
            cancel.check()?;
            let matched = capture.get(0).unwrap();
            append(&line[at..matched.start()])?;
            if options.regular_expression {
                ensure!(
                    replacement
                        .len()
                        .saturating_add(substitutions.saturating_mul(matched.len()))
                        as u64
                        <= files::MAX_DOCUMENT_BYTES,
                    "Replacement exceeds the text editor limit"
                );
                expanded.clear();
                capture.expand(replacement, &mut expanded);
                append(&expanded)?;
            } else {
                append(replacement)?;
            }
            at = matched.end();
            count += 1;
        }
        append(&raw[at..])?;
    }
    ensure!(count > 0, "No matching text in this file");
    ensure!(
        crate::documents::fits_text_editor(&after),
        "Replacement exceeds editor layout limits"
    );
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
    fn workspace_search_shares_occurrences_filters_and_replacements() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let doc = directory.path().join("survey.txt");
        let excluded = directory.path().join("scratch.txt");
        std::fs::write(&doc, "\u{feff}中 id=12 ID=34\r\nid=56\n")?;
        std::fs::write(excluded, "id=90")?;
        let query = r"id=(\d+)";
        let options = Options {
            case_sensitive: false,
            regular_expression: true,
            path_contains: "SURVEY".into(),
        };
        let cancel = Cancellation::default();
        let found = search(&[directory.path().to_owned()], query, &options, 0, &cancel)?;
        assert_eq!(
            found
                .hits
                .iter()
                .map(|h| (h.line, h.column, h.byte_offset))
                .collect::<Vec<_>>(),
            [(1, 3, Some(7)), (1, 9, Some(13)), (2, 1, Some(20))]
        );
        assert!(found.hits.iter().all(|hit| hit.path == doc));
        let changed = replacement(&doc, query, "ref:$1", &options, &cancel)?;
        assert_eq!(changed.count, 3);
        assert_eq!(changed.after, "中 ref:12 ref:34\r\nref:56\n");
        Ok(())
    }

    #[test]
    fn workspace_search_streams_large_sources_and_reports_oversized_lines() -> Result<()> {
        use std::io::{Seek, SeekFrom, Write};
        let directory = tempfile::tempdir()?;
        let doc = directory.path().join("large.json");
        let mut file = File::create(&doc)?;
        file.seek(SeekFrom::Start(files::MAX_DOCUMENT_BYTES + 1))?;
        file.write_all(b"\nsearch-me twice search-me\n")?;
        drop(file);
        let found = search(
            &[directory.path().to_owned()],
            "search-me",
            &Options::default(),
            0,
            &Default::default(),
        )?;
        assert_eq!(found.incomplete, 1);
        assert_eq!(found.skipped_paths, [doc]);
        assert_eq!(found.hits.len(), 2);
        assert_eq!(
            found.hits[0].byte_offset,
            Some(files::MAX_DOCUMENT_BYTES + 2)
        );
        assert!(!found.hits[1].replaceable);
        Ok(())
    }

    #[test]
    fn local_results_keep_paths_lines_and_exact_source() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let nested = dir.path().join("sub");
        std::fs::create_dir(&nested)?;
        let path = nested.join("a.txt");
        std::fs::write(&path, "中\r\nfoo foo\r\nfoo")?;
        let cancel = Cancellation::default();
        let results = search(
            &[dir.path().into(), nested],
            "foo",
            &Options::default(),
            2,
            &cancel,
        )?;
        assert_eq!(results.hits.len(), 1);
        assert_eq!(results.hits[0].line, 3);
        let changes = replacement(&path, "foo", "新", &Options::default(), &cancel)?;
        assert_eq!(changes.count, 3);
        assert_eq!(changes.after, "中\r\n新 新\r\n新");
        assert_eq!(std::fs::read_to_string(path)?, changes.document.text);
        Ok(())
    }
}
