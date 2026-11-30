//! Edit individual XML values in Office packages while preserving other entries verbatim.
mod office_text;
mod open_xml;

use crate::{files, platform, snapshot::MappedSnapshot, work::Cancellation};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::File,
    io::{Cursor, Read},
    ops::Range,
    path::{Path, PathBuf},
};
use zip::{ZipArchive, ZipWriter};

const MAX_XML: u64 = 16 * 1024 * 1024;
pub(super) const MAX_FIELDS: usize = 100_000;
const MAX_PARTS: usize = 32_768;

pub fn supports(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "docx" | "xlsx" | "xlsm" | "pptx" | "odt" | "ods" | "odp"
            )
        })
}

pub struct Package {
    path: PathBuf,
    resolved: PathBuf,
    extension: String,
    identity: (u64, u64),
    snapshot: MappedSnapshot,
    pub parts: Vec<String>,
    labels: std::collections::HashMap<String, String>,
}

pub struct Part {
    pub fields: Vec<Field>,
    name: String,
    xml: String,
    _memory: crate::resources::WorkingReservation,
}

pub struct Field {
    pub label: String,
    pub value: String,
    range: Range<usize>,
    kind: ValueKind,
}
impl Field {
    fn new(label: String, value: String, bytes: Range<usize>, kind: ValueKind) -> Self {
        Self {
            label,
            value,
            range: bytes,
            kind,
        }
    }
}

enum ValueKind {
    Text,
    OdfText,
    ReplaceSpace(Range<usize>),
    SpreadsheetText {
        space_at: Option<usize>,
    },
    WordText,
    Number,
    Boolean,
    Shared {
        attribute: Range<usize>,
        prefix: String,
    },
}

pub fn open(path: &Path, cancel: &Cancellation) -> Result<Package> {
    ensure!(
        supports(path),
        "Editing this document format is unavailable"
    );
    let resolved = path.canonicalize()?;
    let origin = File::open(&resolved)?;
    ensure!(
        !origin.metadata()?.permissions().readonly(),
        "Document is read-only"
    );
    platform::replacement::single_link(&origin)?;
    let identity = platform::file_identity(&origin)?;
    drop(origin);
    let snapshot = MappedSnapshot::open(&resolved, cancel)?;
    let extension = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let mut archive = ZipArchive::new(Cursor::new(snapshot.as_ref()))
        .context("Cannot edit an encrypted or invalid Office package")?;
    ensure!(
        archive.len() <= MAX_PARTS && !archive.has_duplicate_names() && archive.offset() == 0,
        "Unsupported or ambiguous ZIP package structure"
    );
    let mut parts = Vec::new();
    let mut sheets = std::collections::HashMap::new();
    let mut links = std::collections::HashMap::new();
    for i in 0..archive.len() {
        cancel.check()?;
        let file = archive.by_index_raw(i)?;
        let name = file.name()?;
        let lower = name.to_ascii_lowercase();
        ensure!(
            !file.encrypted()
                && !lower.contains("_xmlsignatures/")
                && !lower.contains("vbaprojectsignature")
                && !(lower.starts_with("meta-inf/") && lower.contains("signature")),
            "Signed or encrypted documents are read-only"
        );
        if open_xml::supported_part(&extension, &name)
            || office_text::supported_part(&extension, &name)
        {
            parts.push(name.into_owned());
        }
    }
    for name in [
        "[Content_Types].xml",
        "_rels/.rels",
        "META-INF/manifest.xml",
        "word/settings.xml",
        "xl/workbook.xml",
        "xl/_rels/workbook.xml.rels",
        "ppt/presentation.xml",
    ] {
        if archive.index_for_name(name).is_none() {
            continue;
        }
        let size = archive.by_name(name)?.size();
        ensure!(size <= MAX_XML, "Office settings exceed the edit limit");
        let _memory = crate::resources::pool()
            .reserve_working(size.saturating_mul(18), size.saturating_mul(18))?;
        let xml = read_xml(&mut archive, name, cancel)?;
        let doc = parse_xml(&xml)?;
        if name == "xl/workbook.xml" {
            for sheet in doc
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "sheet")
            {
                if let (Some(label), Some(id)) = (
                    sheet.attribute("name"),
                    sheet.attributes().find(|a| a.name() == "id"),
                ) {
                    sheets.insert(id.value().to_owned(), label.to_owned());
                }
            }
        }
        if name == "xl/_rels/workbook.xml.rels" {
            for rel in doc
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "Relationship")
            {
                if let (Some(id), Some(target)) = (rel.attribute("Id"), rel.attribute("Target"))
                    && rel.attribute("TargetMode") != Some("External")
                {
                    let part = target
                        .strip_prefix('/')
                        .map_or_else(|| format!("xl/{target}"), str::to_owned);
                    links.insert(id.to_owned(), part);
                }
            }
        }
        ensure!(
            !doc.descendants().any(|n| n.is_element()
                && matches!(
                    n.tag_name().name(),
                    "encryption-data"
                        | "documentProtection"
                        | "writeProtection"
                        | "workbookProtection"
                        | "fileSharing"
                        | "modifyVerifier"
                )),
            "This Office package is protected"
        );
        ensure!(
            !doc.descendants()
                .flat_map(|n| n.attributes())
                .any(|attr| attr.value().contains("digital-signature")),
            "Signed Office packages are read-only"
        );
    }
    ensure!(!parts.is_empty(), "No editable package parts");
    Ok(Package {
        path: path.to_owned(),
        resolved,
        identity,
        extension,
        snapshot,
        labels: links
            .into_iter()
            .filter_map(|(id, path)| Some((path, sheets.remove(&id)?)))
            .collect(),
        parts,
    })
}

type Archive<'a> = ZipArchive<Cursor<&'a [u8]>>;

fn read_xml(archive: &mut Archive<'_>, name: &str, cancel: &Cancellation) -> Result<String> {
    let file = archive.by_name(name)?;
    let len = file.size();
    ensure!(len <= MAX_XML, "XML part exceeds the edit limit");
    let mut bytes = Vec::with_capacity(len as usize);
    cancel.copy(file.take(MAX_XML + 1), &mut bytes)?;
    ensure!(
        bytes.len() as u64 == len && len <= MAX_XML,
        "XML part size mismatch"
    );
    let xml = String::from_utf8(bytes).context("Only UTF-8 XML parts support editing")?;
    let mut parser = quick_xml::Reader::from_str(xml.strip_prefix('\u{feff}').unwrap_or(&xml));
    if let quick_xml::events::Event::Decl(decl) = parser.read_event()?
        && let Some(encoding) = decl.encoding().transpose()?
    {
        ensure!(
            encoding.eq_ignore_ascii_case("utf-8") || encoding.eq_ignore_ascii_case("utf8"),
            "Only UTF-8 XML parts support editing"
        );
    }
    Ok(xml)
}

fn parse_xml(xml: &str) -> Result<roxmltree::Document<'_>> {
    Ok(roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            nodes_limit: 400_000,
            ..Default::default()
        },
    )?)
}

impl Package {
    pub fn part_label(&self, index: usize) -> &str {
        let name = &self.parts[index];
        self.labels.get(name).unwrap_or(name)
    }
    pub fn part(&self, index: usize, cancel: &Cancellation) -> Result<Part> {
        let name = self.parts.get(index).context("Unknown part")?;
        let mut archive = ZipArchive::new(Cursor::new(self.snapshot.as_ref()))?;
        let mut len = archive.by_name(name)?.size();
        if matches!(self.extension.as_str(), "xlsx" | "xlsm")
            && archive.index_for_name("xl/sharedStrings.xml").is_some()
        {
            len += archive.by_name("xl/sharedStrings.xml")?.size();
        }
        ensure!(len <= 2 * MAX_XML, "XML parts exceed the edit limit");
        let reserved = len.saturating_mul(18).saturating_add(64 * 1024);
        let memory = crate::resources::pool().reserve_working(reserved, reserved)?;
        let xml = read_xml(&mut archive, name, cancel)?;
        let doc = parse_xml(&xml)?;
        let mut fields = Vec::new();
        if open_xml::supported_part(&self.extension, name) {
            open_xml::fields(&self.extension, &doc, &mut archive, &mut fields, cancel)?;
        } else {
            office_text::fields(&self.extension, name, &doc, &mut fields, cancel)?;
        }
        ensure!(
            fields.len() <= MAX_FIELDS,
            "Too many editable values in this part"
        );
        drop(doc);
        Ok(Part {
            name: name.clone(),
            xml,
            fields,
            _memory: memory,
        })
    }

    fn verify(&self, cancel: &Cancellation) -> Result<()> {
        ensure!(
            self.path.canonicalize()? == self.resolved,
            files::SaveConflict
        );
        let mut file = File::open(&self.resolved)?;
        ensure!(
            platform::file_identity(&file)? == self.identity
                && file.metadata()?.len() == self.snapshot.as_ref().len() as u64,
            files::SaveConflict
        );
        let mut buffer = vec![0; crate::limits::IO_BUFFER_BYTES];
        for chunk in self.snapshot.as_ref().chunks(buffer.len()) {
            cancel.check()?;
            file.read_exact(&mut buffer[..chunk.len()])?;
            ensure!(buffer[..chunk.len()] == *chunk, files::SaveConflict);
        }
        ensure!(file.read(&mut buffer[..1])? == 0, files::SaveConflict);
        Ok(())
    }

    pub fn save(
        &self,
        part: &Part,
        index: usize,
        value: &str,
        cancel: &Cancellation,
    ) -> Result<()> {
        let guard = files::save_lock(cancel)?;
        self.verify(cancel)?;
        let field = part.fields.get(index).context("Unknown value")?;
        if value == field.value {
            return Ok(());
        }
        ensure!(
            value.chars().all(valid_char) && value.len() as u64 <= MAX_XML,
            "Value contains unsupported XML characters or exceeds the edit limit"
        );
        let mut archive = ZipArchive::new(Cursor::new(self.snapshot.as_ref()))?;
        ensure!(
            read_xml(&mut archive, &part.name, cancel)? == part.xml,
            "Value comes from a different package"
        );
        // Account for escaped markup before allocating the replacement. A pasted Word
        // paragraph with one tab per character expands to several XML tags per tab.
        let controls = value
            .bytes()
            .filter(|b| matches!(b, b'\t' | b'\n' | b'\r'))
            .count();
        let bound = if matches!(field.kind, ValueKind::WordText | ValueKind::OdfText) {
            let spaces = if matches!(field.kind, ValueKind::OdfText) {
                value.split(' ').count().saturating_sub(1)
            } else {
                0
            };
            value
                .len()
                .saturating_mul(6)
                .saturating_add(controls.saturating_add(spaces).saturating_mul(256))
        } else {
            value.len().saturating_mul(6)
        };
        ensure!(
            bound as u64 <= MAX_XML * 2,
            "Value exceeds the XML edit budget"
        );
        if matches!(self.extension.as_str(), "xlsx" | "xlsm") {
            ensure!(
                value.encode_utf16().count() <= 32767,
                "Spreadsheet cell text exceeds 32767 UTF-16 units"
            );
        }
        let allowance = (part.xml.len() as u64)
            .saturating_add(bound as u64)
            .saturating_mul(4);
        let _memory = crate::resources::pool().reserve_working(allowance, allowance)?;
        let edited = edit(&part.xml, field, value)?;
        ensure!(
            edited.len() as u64 <= MAX_XML,
            "Edited part exceeds the edit limit"
        );
        parse_xml(&edited)?;
        let mut output = tempfile::NamedTempFile::new_in(
            self.resolved.parent().context("No parent directory")?,
        )?;
        {
            let mut writer = ZipWriter::new(output.as_file_mut());
            writer.set_raw_comment(archive.comment().into())?;
            for i in 0..archive.len() {
                cancel.check()?;
                let entry = archive.by_index_raw(i)?;
                if entry.name()? == part.name {
                    writer.start_file(&part.name, entry.options())?;
                    cancel.copy(edited.as_bytes(), &mut writer)?;
                } else {
                    writer.raw_copy_file(entry)?;
                }
            }
            writer.finish()?;
        }
        let original = File::open(&self.resolved)?;
        platform::replacement::copy_metadata(&original, output.as_file())?;
        drop(original);
        output.as_file().sync_all()?;
        self.verify(cancel)?;
        cancel.check()?;
        platform::replacement::publish(output, &self.resolved)?;
        drop(guard);
        Ok(())
    }
}

fn valid_char(c: char) -> bool {
    matches!(c,'\t'|'\n'|'\r'|' '..='\u{d7ff}'|'\u{e000}'..='\u{fffd}'|'\u{10000}'..='\u{10ffff}')
}
fn escape(value: &str) -> String {
    quick_xml::escape::escape(value).replace('\r', "&#13;")
}

fn edit(xml: &str, field: &Field, value: &str) -> Result<String> {
    let mut output = xml.to_owned();
    let mut prefix_edit = None;
    let replacement = match &field.kind {
        ValueKind::Text => escape(value),
        ValueKind::OdfText => office_text::encode_odf_text(value)?,
        ValueKind::WordText => {
            let doc = parse_xml(xml)?;
            let text = doc
                .descendants()
                .find(|node| node.is_text() && node.range() == field.range)
                .context("Word text run changed")?;
            let tag = text.parent_element().context("Missing Word run")?;
            let ns = tag
                .tag_name()
                .namespace()
                .context("Missing Word namespace")?;
            let qname = xml[tag.range().start + 1..]
                .split(|ch: char| ch.is_whitespace() || ch == '>')
                .next()
                .context("Invalid Word text tag")?;
            let needed = value.starts_with(' ')
                || value.ends_with(' ')
                || value.contains(['\n', '\r', '\t']);
            if needed {
                match tag.attribute_node(("http://www.w3.org/XML/1998/namespace", "space")) {
                    Some(a) if a.value() != "preserve" => {
                        prefix_edit = Some((a.range_value(), "preserve"))
                    }
                    None => {
                        let pos = field.range.start - 1;
                        prefix_edit = Some((pos..pos, " xml:space=\"preserve\""));
                    }
                    _ => {}
                }
            }
            let namespace = qname.split_once(':').map_or_else(
                || format!("xmlns=\"{ns}\""),
                |(prefix, _)| format!("xmlns:{prefix}=\"{ns}\""),
            );
            let controls = value
                .bytes()
                .filter(|b| matches!(b, b'\r' | b'\n' | b'\t'))
                .count();
            ensure!(
                controls.saturating_mul(qname.len() * 3 + 256) as u64 <= MAX_XML,
                "Word control markup exceeds the edit limit"
            );
            let mut out = String::new();
            let normalized = value.replace("\r\n", "\n");
            let mut start = 0;
            for (i, ch) in normalized.match_indices(['\n', '\t', '\r']) {
                out.push_str(&escape(&normalized[start..i]));
                let kind = if ch == "\t" { "tab" } else { "br" };
                out.push_str(&format!("</{qname}><sf:{kind} xmlns:sf=\"{ns}\"/><{qname} {namespace} xml:space=\"preserve\">"));
                start = i + 1;
            }
            out.push_str(&escape(&normalized[start..]));
            out
        }
        ValueKind::SpreadsheetText { space_at } => {
            if let Some(pos) = space_at
                && (value.starts_with(char::is_whitespace) || value.ends_with(char::is_whitespace))
            {
                prefix_edit = Some((*pos..*pos, " xml:space=\"preserve\""));
            }
            escape(value)
        }
        ValueKind::ReplaceSpace(range) => {
            if value.starts_with(char::is_whitespace) || value.ends_with(char::is_whitespace) {
                prefix_edit = Some((range.clone(), "preserve"));
            }
            escape(value)
        }
        ValueKind::Number => {
            ensure!(
                value.parse::<f64>().is_ok_and(|n| n.is_finite()),
                "Enter a finite spreadsheet number"
            );
            value.to_owned()
        }
        ValueKind::Boolean => match value {
            "true" | "TRUE" | "1" => "1".into(),
            "false" | "FALSE" | "0" => "0".into(),
            _ => bail!("Enter true or false"),
        },
        ValueKind::Shared { attribute, prefix } => {
            prefix_edit = Some((attribute.clone(), "inlineStr"));
            format!(
                "<{prefix}is><{prefix}t xml:space=\"preserve\">{}</{prefix}t></{prefix}is>",
                escape(value)
            )
        }
    };
    output.replace_range(field.range.clone(), &replacement);
    if let Some((range, replacement)) = prefix_edit {
        output.replace_range(range, replacement);
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn package(path: &Path, entries: &[(&str, &[u8])]) -> Result<()> {
        let mut zip = ZipWriter::new(File::create(path)?);
        for (name, text) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())?;
            zip.write_all(text)?;
        }
        zip.finish()?;
        Ok(())
    }
    fn contents(path: &Path, part: &str) -> Result<Vec<u8>> {
        let mut zip = ZipArchive::new(File::open(path)?)?;
        let mut body = Vec::new();
        zip.by_name(part)?.read_to_end(&mut body)?;
        Ok(body)
    }
    #[test]
    fn word_table_edit_preserves_surrounding_styles_pictures_and_conflicts() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("table.docx");
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Header</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:body></w:document>"#;
        package(
            &path,
            &[
                ("word/document.xml", xml.as_bytes()),
                ("word/media/picture.png", b"picture payload"),
            ],
        )?;
        let cancel = Cancellation::default();
        let source = open(&path, &cancel)?;
        let part = source.part(0, &cancel)?;
        assert_eq!(
            part.fields
                .iter()
                .map(|f| f.value.as_str())
                .collect::<Vec<_>>(),
            ["Header", "Cell"]
        );
        source.save(&part, 1, " moved &\nline\t2 ", &cancel)?;
        let text = String::from_utf8(contents(&path, "word/document.xml")?)?;
        assert!(
            text.contains("<w:rPr><w:b/></w:rPr>")
                && text.contains("xml:space=\"preserve\"> moved &amp;")
        );
        let doc = parse_xml(&text)?;
        assert_eq!(
            doc.descendants()
                .filter(|node| node.has_tag_name((
                    "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
                    "br"
                )))
                .count(),
            1
        );
        assert_eq!(
            contents(&path, "word/media/picture.png")?,
            b"picture payload"
        );
        assert!(
            source
                .save(&part, 1, "obsolete", &cancel)
                .unwrap_err()
                .is::<files::SaveConflict>()
        );
        let source = open(&path, &cancel)?;
        let part = source.part(0, &cancel)?;
        std::fs::write(&path, "external replacement")?;
        assert!(
            source
                .save(&part, 0, "must not overwrite", &cancel)
                .unwrap_err()
                .is::<files::SaveConflict>()
        );
        assert_eq!(std::fs::read(&path)?, b"external replacement");
        Ok(())
    }
    #[test]
    fn shared_cell_edit_preserves_other_references_formula_caches_and_macros() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("book.xlsm");
        let sheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row><c r="A1" s="4" t="s"><v>0</v></c><c r="B1" t="s"><v>0</v></c><c r="C1"><f t="array" ref="C1:D1">A1+1</f><v>2</v></c><c r="D1"><v>3</v></c><c r="E1"><v>1.20</v></c></row></sheetData><mergeCells><mergeCell ref="A2:B2"/></mergeCells></worksheet>"#;
        let sst = r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><si><t>common</t></si></sst>"#;
        let name = "xl/worksheets/sheet1.xml";
        package(
            &path,
            &[
                (name, sheet.as_bytes()),
                ("xl/sharedStrings.xml", sst.as_bytes()),
                ("xl/vbaProject.bin", b"macro bytes"),
            ],
        )?;
        let cancel = Cancellation::default();
        let book = open(&path, &cancel)?;
        let part = book.part(0, &cancel)?;
        assert_eq!(
            part.fields
                .iter()
                .map(|f| f.label.as_str())
                .collect::<Vec<_>>(),
            ["A1", "B1", "E1"]
        );
        assert!(book.save(&part, 2, "not numeric", &cancel).is_err());
        let (cancelled, guard) = Cancellation::task();
        drop(guard);
        assert!(book.save(&part, 0, "cancelled", &cancelled).is_err());
        assert_eq!(contents(&path, name)?, sheet.as_bytes());
        book.save(&part, 0, "=2 & 3", &cancel)?;
        assert_eq!(
            String::from_utf8(contents(&path, name)?)?,
            sheet.replacen(
                "t=\"s\"><v>0</v>",
                "t=\"inlineStr\"><is><t xml:space=\"preserve\">=2 &amp; 3</t></is>",
                1
            )
        );
        assert_eq!(contents(&path, "xl/vbaProject.bin")?, b"macro bytes");
        assert_eq!(contents(&path, "xl/sharedStrings.xml")?, sst.as_bytes());
        Ok(())
    }
    #[test]
    fn signed_and_protected_packages_stay_read_only() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.xlsm");
        let part = "xl/worksheets/sheet1.xml";
        let sheet=b"<worksheet xmlns='http://schemas.openxmlformats.org/spreadsheetml/2006/main'><sheetProtection sheet='1'/></worksheet>";
        let cancel = Cancellation::default();
        for marker in [
            "_xmlsignatures/sig1.xml",
            "xl/vbaProjectSignatureAgile.bin",
            "META-INF/documentsignatures.xml",
        ] {
            package(&path, &[(part, sheet), (marker, b"signature")])?;
            assert!(open(&path, &cancel).is_err());
        }
        package(&path, &[(part, sheet)])?;
        assert!(open(&path, &cancel)?.part(0, &cancel).is_err());
        Ok(())
    }
}
