//! Bounded CSV records, row filters and lossless cell replacements.
use crate::limits as reader_limits;
use anyhow::Result;
use superfile_core::table::RowOrigin;
pub use superfile_core::table::TablePage;
struct RecordReader<'a, R> {
    inner: R,
    remaining: usize,
    cancel: crate::work::Cancellation,
    read_in_record: usize,
    peak: usize,
    pressured: bool,
    memory: &'a mut crate::resources::WorkingReservation,
}
impl<R: std::io::Read> std::io::Read for RecordReader<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        self.cancel.check().map_err(std::io::Error::other)?;
        if self.remaining == 0 {
            return Err(std::io::Error::other(
                "CSV record exceeds the active table budget; use Source to read or edit the complete value.",
            ));
        }
        let size = bytes.len().min(self.remaining);
        let peak = self
            .peak
            .max(self.read_in_record + size + reader_limits::IO_BUFFER_BYTES);
        if let Err(error) = self.memory.try_grow_to(parser_bytes(peak)) {
            self.pressured = true;
            return Err(std::io::Error::other(error));
        }
        self.peak = peak;
        let read = self.inner.read(&mut bytes[..size])?;
        self.read_in_record += read;
        self.remaining -= read;
        Ok(read)
    }
}
// csv 1.4 retains the current record and byte/string headers. Each record has
// byte and field-end arrays with doubling growth; one old allocation can also
// coexist with its replacement. Include already buffered input at row resets.
fn parser_bytes(raw: usize) -> u64 {
    (raw as u64 + 1) * (3 * 2 + 1) * (1 + std::mem::size_of::<usize>() as u64)
        + reader_limits::IO_BUFFER_BYTES as u64
}
pub fn read_page(
    input: impl std::io::Read,
    delimiter: u8,
    row_start: usize,
    column_start: usize,
    cancel: &crate::work::Cancellation,
) -> Result<TablePage> {
    Ok(read_filtered_page(input, delimiter, row_start, column_start, "", cancel)?.0)
}
pub fn read_filtered_page(
    input: impl std::io::Read,
    delimiter: u8,
    row_start: usize,
    column_start: usize,
    filter: &str,
    cancel: &crate::work::Cancellation,
) -> Result<(TablePage, Vec<RowOrigin>)> {
    read_window(
        input,
        delimiter,
        row_start,
        column_start,
        filter,
        cancel,
        crate::resources::pool(),
    )
}
#[cfg(test)]
fn read_page_with_pool(
    input: impl std::io::Read,
    delimiter: u8,
    row_start: usize,
    column_start: usize,
    cancel: &crate::work::Cancellation,
    pool: &crate::resources::ResourcePool,
) -> Result<TablePage> {
    Ok(read_window(input, delimiter, row_start, column_start, "", cancel, pool)?.0)
}
fn read_window(
    input: impl std::io::Read,
    delimiter: u8,
    row_start: usize,
    column_start: usize,
    filter: &str,
    cancel: &crate::work::Cancellation,
    pool: &crate::resources::ResourcePool,
) -> Result<(TablePage, Vec<RowOrigin>)> {
    cancel.check()?;
    let initial = parser_bytes(reader_limits::IO_BUFFER_BYTES);
    let mut memory = pool.reserve_working(initial, initial)?;
    let input = RecordReader {
        inner: input,
        read_in_record: 0,
        peak: reader_limits::IO_BUFFER_BYTES,
        pressured: false,
        memory: &mut memory,
        remaining: reader_limits::CSV_INPUT_BYTES,
        cancel: cancel.clone(),
    };
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(true)
        .buffer_capacity(crate::limits::IO_BUFFER_BYTES)
        .from_reader(input);
    let mut record = csv::StringRecord::new();
    let mut rows = crate::resources::TextRowsBuilder::new(pool);
    let mut columns = 0;
    let mut bytes = 0;
    let mut cells = 0;
    let mut index = 0;
    let mut origins = Vec::new();
    let more = loop {
        match reader.read_record(&mut record) {
            Ok(false) => break false,
            Ok(true) => {}
            Err(_) if reader.get_ref().pressured && !rows.is_empty() => {
                break true;
            }
            Err(error) => return Err(error.into()),
        }
        cancel.check()?;
        reader.get_mut().remaining = reader_limits::CSV_INPUT_BYTES;
        reader.get_mut().read_in_record = 0;
        if !filter.is_empty() && !record.iter().any(|cell| cell.contains(filter)) {
            continue;
        }
        if index < row_start {
            index += 1;
            continue;
        }
        columns = columns.max(record.len());
        let values = record
            .iter()
            .skip(column_start)
            .take(reader_limits::CSV_COLUMNS);
        let row_bytes = values.clone().map(str::len).sum::<usize>();
        let row_cells = values.clone().count();
        if !rows.is_empty()
            && (rows.len() >= reader_limits::CSV_ROWS
                || bytes + row_bytes > reader_limits::CSV_INPUT_BYTES
                || cells + row_cells > reader_limits::CSV_CELLS)
        {
            break true;
        }
        bytes += row_bytes;
        cells += row_cells;
        if let Err(error) = rows.try_push(values) {
            if rows.is_empty() {
                return Err(error.into());
            }
            break true;
        }
        let pos = record.position().expect("record has input position");
        origins.push(RowOrigin {
            number: usize::try_from(pos.record())?,
            byte: pos.byte(),
        });
        index += 1;
    };
    Ok((
        TablePage {
            rows: rows.finish(),
            columns,
            more,
        },
        origins,
    ))
}

/// Locate a field in the same source snapshot used to produce the page. Decline
/// ambiguous malformed quoting rather than modifying a possibly different value.
pub fn cell_range(
    text: &str,
    record_byte: u64,
    column: usize,
    delimiter: u8,
    expected: &str,
) -> Option<std::ops::Range<usize>> {
    let bytes = text.as_bytes();
    let mut pos = usize::try_from(record_byte).ok()?;
    if pos == 0 && text.starts_with('\u{feff}') {
        pos = 3;
    }
    // csv's recorded offset can precede CRLF's LF and skipped blank records.
    while matches!(bytes.get(pos), Some(b'\r' | b'\n')) {
        pos += 1;
    }
    for col in 0..=column {
        let start = pos;
        if bytes.get(pos) == Some(&b'"') {
            pos += 1;
            loop {
                let end = text.get(pos..)?.find('"')? + pos;
                pos = end + 1;
                if bytes.get(pos) != Some(&b'"') {
                    break;
                }
                pos += 1;
            }
        } else {
            while bytes
                .get(pos)
                .is_some_and(|&b| b != delimiter && b != b'\r' && b != b'\n')
            {
                pos += 1;
            }
        }
        let next = bytes.get(pos).copied();
        if next.is_some_and(|ch| ch != delimiter && ch != b'\r' && ch != b'\n') {
            return None;
        }
        if col == column {
            let raw = text.get(start..pos)?;
            let matches =
                if let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                    inner.replace("\"\"", "\"") == expected
                } else {
                    raw == expected
                };
            return matches.then_some(start..pos);
        }
        if next != Some(delimiter) {
            return None;
        }
        pos += 1;
    }
    None
}

pub fn encode_cell(value: &str, original: &str, delimiter: u8) -> String {
    if original.starts_with('"')
        || value.is_empty()
        || value
            .bytes()
            .any(|b| b == delimiter || matches!(b, b'"' | b'\r' | b'\n'))
    {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{resources::ResourcePool, work::Cancellation};

    #[test]
    fn filtered_cells_keep_original_record_and_byte_offsets() -> Result<()> {
        for delimiter in *b",\t" {
            let text = "\u{feff}name,value,code\r\n\n中文,\"😀\r\n第二行\",01\r\nother,unchanged,02\r\n中文,\"two\"\"quotes\",03\r\n".replace(',', &(delimiter as char).to_string());
            let (page, origins) = read_filtered_page(
                text.as_bytes(),
                delimiter,
                1,
                1,
                "中文",
                &Default::default(),
            )?;
            assert_eq!(page.rows.len(), 1);
            assert_eq!(origins[0].number, 3);
            assert_eq!(page.rows[0][0], "two\"quotes");
            let range = cell_range(&text, origins[0].byte, 1, delimiter, &page.rows[0][0]).unwrap();
            assert_eq!(&text[range.clone()], "\"two\"\"quotes\"");
            let mut edited = text.clone();
            let replacement = encode_cell("new\n\"", &text[range.clone()], delimiter);
            edited.replace_range(range, &replacement);
            assert_eq!(edited, text.replace("\"two\"\"quotes\"", "\"new\n\"\"\""));
            let (_, origins) =
                read_filtered_page(text.as_bytes(), delimiter, 0, 0, "", &Default::default())?;
            assert_eq!(
                &text[cell_range(&text, origins[0].byte, 0, delimiter, "name").unwrap()],
                "name"
            );
            assert_eq!(
                &text[cell_range(&text, origins[1].byte, 1, delimiter, "😀\r\n第二行").unwrap()],
                "\"😀\r\n第二行\""
            );
            assert!(cell_range(&text, origins[1].byte, 8, delimiter, "").is_none());
        }
        Ok(())
    }

    #[test]
    fn shared_pressure_pages_rows_without_skipping_quoted_or_unicode_values() {
        let input = (0..31)
            .map(|i| format!("\"行{i},value\",\"line {i}\ncontinued\"\n"))
            .collect::<String>();
        let expected = (0..31)
            .map(|i| vec![format!("行{i},value"), format!("line {i}\ncontinued")])
            .collect::<Vec<_>>();
        let pool =
            ResourcePool::with_budgets(0, parser_bytes(2 * reader_limits::IO_BUFFER_BYTES) + 512);
        let mut found = Vec::new();
        loop {
            let page = read_page_with_pool(
                input.as_bytes(),
                b',',
                found.len(),
                0,
                &Cancellation::default(),
                &pool,
            )
            .unwrap();
            assert!(!page.rows.is_empty());
            assert!(pool.snapshot().working_bytes <= 512);
            found.extend(page.rows.iter().cloned());
            if !page.more {
                break;
            }
        }
        assert_eq!(found, expected);
        assert_eq!(pool.snapshot().working_bytes, 0);
    }

    #[test]
    fn a_row_that_does_not_fit_is_not_silently_skipped() {
        let input = format!("first\n{}\nlast\n", "x".repeat(1000));
        let pool =
            ResourcePool::with_budgets(0, parser_bytes(2 * reader_limits::IO_BUFFER_BYTES) + 512);
        let page = read_page_with_pool(
            input.as_bytes(),
            b',',
            0,
            0,
            &Cancellation::default(),
            &pool,
        )
        .unwrap();
        assert_eq!(page.rows.len(), 1);
        assert!(page.more);
        drop(page);
        let result = read_page_with_pool(
            input.as_bytes(),
            b',',
            1,
            0,
            &Cancellation::default(),
            &pool,
        );
        assert!(matches!(result, Err(error) if error.is::<crate::resources::WorkingPressure>()));
        assert_eq!(pool.snapshot().working_bytes, 0);
    }

    #[test]
    fn cancellation_returns_the_parser_and_result_reservations() {
        let pool = ResourcePool::with_budgets(0, 1024);
        let (cancel, owner) = Cancellation::task();
        drop(owner);
        assert!(read_page_with_pool(b"a,b\n".as_slice(), b',', 0, 0, &cancel, &pool).is_err());
        assert_eq!(pool.snapshot().working_bytes, 0);
    }
    #[test]
    fn prepared_page_matches_independent_table_contract() {
        let expected: serde_json::Value =
            serde_json::from_str(include_str!("../../../assets/reader-contracts/table.json"))
                .unwrap();
        let page = read_page(
            include_bytes!("../../../assets/reader-contracts/table.csv").as_slice(),
            b',',
            0,
            0,
            &Cancellation::default(),
        )
        .unwrap();
        assert_eq!(serde_json::to_value(&*page.rows).unwrap(), expected["rows"]);
        assert_eq!(page.columns, expected["columns"].as_u64().unwrap() as usize);
        assert_eq!(page.more, expected["more"].as_bool().unwrap());
    }

    #[test]
    fn quoted_commas_newlines_bom_and_ragged_records() {
        let page = read_page(("\u{feff}name,value\r\n中文,\"a,b\"\r\nquoted,\"line 1\nline 2 \"\"yes\"\"\"\r\nshort\r\n").as_bytes(), b',', 0, 0, &Cancellation::default()).unwrap();
        let rows = page.rows;
        assert_eq!(rows[0], ["name", "value"]);
        assert_eq!(rows[1], ["中文", "a,b"]);
        assert_eq!(rows[2][1], "line 1\nline 2 \"yes\"");
        assert_eq!(rows[3], ["short"]);
    }
}
