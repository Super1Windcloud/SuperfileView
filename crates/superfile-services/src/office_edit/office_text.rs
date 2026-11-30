//! Select original slide and OpenDocument text runs without serializing the surrounding XML.
use super::{Field, MAX_FIELDS, ValueKind};
use crate::work::Cancellation;
use anyhow::{Result, ensure};
use roxmltree::{Document, Node};

const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const STRICT_DRAWING: &str = "http://purl.oclc.org/ooxml/drawingml/main";
const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
const TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
const TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
const DRAW: &str = "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0";

pub(super) fn supported_part(extension: &str, part: &str) -> bool {
    match extension {
        "pptx" => part
            .strip_prefix("ppt/slides/slide")
            .and_then(|p| p.strip_suffix(".xml"))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())),
        "odt" | "odp" | "ods" => part == "content.xml",
        _ => false,
    }
}

fn slide_run(node: Node<'_, '_>) -> bool {
    let Some(text) = node.parent_element() else {
        return false;
    };
    let ns = text.tag_name().namespace().unwrap_or_default();
    matches!(ns, DRAWING | STRICT_DRAWING)
        && text.has_tag_name((ns, "t"))
        && text
            .parent_element()
            .is_some_and(|parent| parent.has_tag_name((ns, "r")))
}

fn odf_run(node: Node<'_, '_>, extension: &str) -> bool {
    let Some(parent) = node.parent_element() else {
        return false;
    };
    if parent.tag_name().namespace() != Some(TEXT)
        || !matches!(parent.tag_name().name(), "p" | "h" | "span" | "a")
    {
        return false;
    }
    let mut in_body = false;
    let mut paragraph = false;
    let mut text_cell = false;
    for ancestor in parent.ancestors().filter(|node| node.is_element()) {
        let tag = ancestor.tag_name();
        in_body |= ancestor.has_tag_name((OFFICE, "body"));
        if tag.namespace() == Some(TEXT) && matches!(tag.name(), "p" | "h") {
            paragraph = true;
        }
        if ancestor.attribute((TEXT, "protected")).is_some_and(enabled)
            || ancestor
                .attribute((TABLE, "protected"))
                .is_some_and(enabled)
            || ancestor.has_tag_name((TEXT, "tracked-changes"))
            || ancestor.has_tag_name((OFFICE, "annotation"))
        {
            return false;
        }
        if tag.namespace() == Some(TABLE) {
            if ancestor
                .attribute((TABLE, "number-columns-repeated"))
                .is_some_and(|n| n != "1")
                || ancestor
                    .attribute((TABLE, "number-rows-repeated"))
                    .is_some_and(|n| n != "1")
            {
                return false;
            }
            if tag.name() == "table-cell" {
                text_cell = ancestor.attribute((OFFICE, "value-type")) == Some("string")
                    && !ancestor.has_attribute((OFFICE, "string-value"))
                    && !ancestor.has_attribute((TABLE, "formula"))
                    && !ancestor.has_attribute((TABLE, "number-matrix-columns-spanned"))
                    && !ancestor.has_attribute((TABLE, "number-matrix-rows-spanned"));
            }
        }
    }
    in_body && paragraph && (extension != "ods" || text_cell)
}

fn enabled(value: &str) -> bool {
    matches!(value, "true" | "1")
}

pub(super) fn fields(
    extension: &str,
    part: &str,
    xml: &Document<'_>,
    fields: &mut Vec<Field>,
    cancel: &Cancellation,
) -> Result<()> {
    if !supported_part(extension, part) {
        return Ok(());
    }
    let mut count = 0;
    for (index, node) in xml.descendants().enumerate() {
        if index % 1024 == 0 {
            cancel.check()?;
        }
        if !node.is_text() {
            continue;
        }
        let slide = extension == "pptx";
        if !(if slide {
            slide_run(node)
        } else {
            odf_run(node, extension)
        }) {
            continue;
        }
        let range = node.range();
        // roxmltree can join a CDATA section with adjacent text. Replacing that
        // combined range as an ordinary escaped node would change its structure.
        if xml.input_text()[range.clone()].contains('<') {
            continue;
        }
        let value = node.text().unwrap_or_default();
        if value.is_empty() {
            continue;
        }
        count += 1;
        ensure!(
            fields.len() < MAX_FIELDS,
            "Too many editable fields in this document part"
        );
        let group = if slide {
            node.ancestors()
                .find(|a| a.is_element() && a.tag_name().name() == "sp")
                .and_then(|shape| {
                    shape
                        .children()
                        .find(|c| c.is_element() && c.tag_name().name() == "nvSpPr")
                })
                .and_then(|props| {
                    props
                        .children()
                        .find(|c| c.is_element() && c.tag_name().name() == "cNvPr")
                })
                .and_then(|p| p.attribute("name"))
        } else {
            node.ancestors().find_map(|n| {
                if n.has_tag_name((TABLE, "table")) {
                    n.attribute((TABLE, "name"))
                } else if n.has_tag_name((DRAW, "page")) {
                    n.attribute((DRAW, "name"))
                } else {
                    None
                }
            })
        };
        let label = format!("{} · {count}", group.unwrap_or(part));
        let kind = if slide {
            ValueKind::Text
        } else {
            ValueKind::OdfText
        };
        fields.push(Field::new(label, value.to_owned(), range, kind));
    }
    Ok(())
}

/// ODF collapses literal whitespace. Explicit space, tab and break elements
/// retain the entered text even when a producer uses different XML prefixes.
pub(super) fn encode_odf_text(value: &str) -> Result<String> {
    let mut out = String::new();
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        ensure!(
            out.len() as u64 <= super::MAX_XML,
            "Edited XML part exceeds the edit limit"
        );
        ensure!(
            c == '\t' || c == '\r' || c == '\n' || (c >= ' ' && c != '\u{fffe}' && c != '\u{ffff}'),
            "Invalid XML character"
        );
        match c {
            ' ' => {
                let mut n = 1;
                while chars.next_if_eq(&' ').is_some() {
                    n += 1;
                }
                out.push_str(&format!("<t:s xmlns:t=\"{TEXT}\" t:c=\"{n}\"/>"));
            }
            '\r' | '\n' => {
                if c == '\r' {
                    chars.next_if_eq(&'\n');
                }
                out.push_str(&format!("<t:line-break xmlns:t=\"{TEXT}\"/>"));
            }
            '\t' => out.push_str(&format!("<t:tab xmlns:t=\"{TEXT}\"/>")),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slide_fields_exclude_dynamic_slide_numbers_and_layout_parts() {
        let text = format!(
            r#"<p xmlns:a="{DRAWING}"><a:r><a:t>左&amp;右</a:t></a:r><a:fld><a:t>1</a:t></a:fld></p>"#
        );
        let document = Document::parse(&text).unwrap();
        let found = document
            .descendants()
            .filter(|n| n.is_text() && slide_run(*n))
            .collect::<Vec<_>>();
        assert_eq!(found.len(), 1);
        assert_eq!(&text[found[0].range()], "左&amp;右");
        assert!(supported_part("pptx", "ppt/slides/slide21.xml"));
        assert!(!supported_part("pptx", "ppt/slideLayouts/slideLayout1.xml"));
    }
    #[test]
    fn original_presentation_and_odf_packages_reopen_with_edited_fields() -> Result<()> {
        use std::io::{Read, Write};
        use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};
        let dir = tempfile::tempdir()?;
        let cancel = Cancellation::default();
        for ext in ["pptx", "odt", "ods", "odp"] {
            let path = dir.path().join(format!("document.{ext}"));
            let (part, xml) = if ext == "pptx" {
                (
                    "ppt/slides/slide1.xml",
                    format!(r#"<slide xmlns:a="{DRAWING}"><a:r><a:t>old</a:t></a:r></slide>"#),
                )
            } else {
                (
                    "content.xml",
                    format!(
                        r#"<o:document-content xmlns:o="{OFFICE}" xmlns:s="{TABLE}" xmlns:t="{TEXT}"><o:body><s:table-cell o:value-type="string"><t:p>old</t:p></s:table-cell></o:body></o:document-content>"#
                    ),
                )
            };
            let mut z = ZipWriter::new(std::fs::File::create(&path)?);
            z.start_file(part, SimpleFileOptions::default())?;
            z.write_all(xml.as_bytes())?;
            z.start_file("Pictures/original.bin", SimpleFileOptions::default())?;
            z.write_all(b"retained")?;
            z.finish()?;
            let package = super::super::open(&path, &cancel)?;
            let contents = package.part(0, &cancel)?;
            assert_eq!(contents.fields.len(), 1);
            package.save(&contents, 0, "新<&>", &cancel)?;
            let reopened = super::super::open(&path, &cancel)?.part(0, &cancel)?;
            assert_eq!(reopened.fields[0].value, "新<&>");
            let mut archive = ZipArchive::new(std::fs::File::open(&path)?)?;
            let mut bytes = Vec::new();
            archive
                .by_name("Pictures/original.bin")?
                .read_to_end(&mut bytes)?;
            assert_eq!(bytes, b"retained");
        }
        Ok(())
    }

    #[test]
    fn odf_retains_control_elements_and_protects_formula_results() {
        let text = format!(
            r#"<o:document-content xmlns:o="{OFFICE}" xmlns:t="{TEXT}" xmlns:s="{TABLE}"><o:body><s:table><s:table-cell o:value-type="string"><t:p><t:span>selected</t:span></t:p></s:table-cell><s:table-cell o:value-type="string" s:formula="oooc:=SUM(A1)"><t:p>computed</t:p></s:table-cell><s:table-cell s:number-columns-repeated="2" o:value-type="string"><t:p>repeat</t:p></s:table-cell></s:table></o:body></o:document-content>"#
        );
        let doc = Document::parse(&text).unwrap();
        let values = doc
            .descendants()
            .filter(|n| n.is_text() && odf_run(*n, "ods"))
            .collect::<Vec<_>>();
        assert_eq!(values.len(), 1);
        let mut edited = text.clone();
        edited.replace_range(
            values[0].range(),
            &encode_odf_text("两  字\t\r\n<&").unwrap(),
        );
        let doc = Document::parse(&edited).unwrap();
        assert!(
            doc.descendants()
                .any(|n| n.has_tag_name((TEXT, "s")) && n.attribute((TEXT, "c")) == Some("2"))
        );
        assert!(
            doc.descendants()
                .any(|n| n.has_tag_name((TEXT, "line-break")))
        );
        assert!(doc.descendants().any(|n| n.has_tag_name((TEXT, "tab"))));
        assert!(encode_odf_text("\0").is_err());
    }
}
