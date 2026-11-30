use super::{Archive, Field, MAX_FIELDS, ValueKind, parse_xml, read_xml};
use crate::work::Cancellation;
use anyhow::{Result, ensure};
use roxmltree::{Document, Node};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const X: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const STRICT_W: &str = "http://purl.oclc.org/ooxml/wordprocessingml/main";
const STRICT_X: &str = "http://purl.oclc.org/ooxml/spreadsheetml/main";

pub(super) fn supported_part(ext: &str, name: &str) -> bool {
    match ext {
        "docx" => {
            name == "word/document.xml"
                || (name.starts_with("word/header") || name.starts_with("word/footer"))
                    && name.ends_with(".xml")
                    && name.matches('/').count() == 1
        }
        "xlsx" | "xlsm" => {
            name.starts_with("xl/worksheets/")
                && name.ends_with(".xml")
                && name.matches('/').count() == 2
        }
        _ => false,
    }
}

fn tag(n: Node<'_, '_>, name: &str) -> bool {
    n.is_element()
        && n.tag_name().name() == name
        && matches!(n.tag_name().namespace(), Some(W | X | STRICT_W | STRICT_X))
}

/// A text-only element can be edited without rewriting nested markup.
fn text_of<'a>(node: Node<'a, '_>) -> Option<Node<'a, 'a>> {
    let text = node.first_child()?;
    (text.is_text()
        && text.next_sibling().is_none()
        && !text.document().input_text()[text.range()].contains('<'))
    .then_some(text)
}

pub(super) fn fields(
    ext: &str,
    xml: &Document<'_>,
    archive: &mut Archive<'_>,
    fields: &mut Vec<Field>,
    cancel: &Cancellation,
) -> Result<()> {
    if ext == "docx" {
        let mut paragraph = 0;
        let mut run = 0;
        let mut complex_field = 0usize;
        for node in xml.descendants().filter(Node::is_element) {
            cancel.check()?;
            if tag(node, "p") {
                paragraph += 1;
                run = 0;
            }
            if tag(node, "fldChar") {
                let kind = node
                    .attributes()
                    .find(|a| a.name() == "fldCharType")
                    .map(|a| a.value());
                match kind {
                    Some("begin") => complex_field += 1,
                    Some("end") => complex_field = complex_field.saturating_sub(1),
                    _ => {}
                }
            }
            if !tag(node, "t")
                || complex_field != 0
                || node.ancestors().any(|n| {
                    ["del", "moveFrom", "fldSimple", "sdt"]
                        .iter()
                        .any(|name| tag(n, name))
                })
            {
                continue;
            }
            if let Some(text) = text_of(node) {
                run += 1;
                let kind = ValueKind::WordText;
                fields.push(Field::new(
                    format!("¶{paragraph} · {run}"),
                    text.text().unwrap_or_default().to_owned(),
                    text.range(),
                    kind,
                ));
                ensure!(
                    fields.len() <= MAX_FIELDS,
                    "Too many Word text runs in this part"
                );
            }
        }
        return Ok(());
    }

    ensure!(
        !xml.descendants().any(|n| tag(n, "sheetProtection")
            && !matches!(n.attribute("sheet"), None | Some("0" | "false"))
            || tag(n, "protectedRanges")),
        "This worksheet is protected"
    );
    let shared_xml = archive
        .index_for_name("xl/sharedStrings.xml")
        .map(|_| read_xml(archive, "xl/sharedStrings.xml", cancel))
        .transpose()?;
    let shared_doc = shared_xml.as_deref().map(parse_xml).transpose()?;
    let shared: Vec<_> = shared_doc
        .as_ref()
        .into_iter()
        .flat_map(|doc| {
            doc.root_element()
                .children()
                .filter(|n| tag(*n, "si"))
                .map(|si| {
                    let mut children = si.children().filter(Node::is_element);
                    let t = children.next()?;
                    (tag(t, "t") && children.next().is_none()).then(|| t.text().unwrap_or_default())
                })
        })
        .collect();
    // A range formula can own cells that have only a cached <v> and no <f> of their own.
    let mut formula_ranges = Vec::new();
    for r in xml
        .descendants()
        .filter(|n| tag(*n, "f"))
        .filter_map(|n| n.attribute("ref"))
    {
        let (first, last) = r.split_once(':').unwrap_or((r, r));
        use crate::spreadsheet::coordinate;
        let first =
            coordinate(first).ok_or_else(|| anyhow::anyhow!("Unsupported formula range"))?;
        let last = coordinate(last).ok_or_else(|| anyhow::anyhow!("Unsupported formula range"))?;
        formula_ranges.push((first, last));
    }
    ensure!(
        formula_ranges.len() <= 512,
        "Worksheet has too many formula ranges to edit safely"
    );
    for cell in xml.descendants().filter(|n| tag(*n, "c")) {
        cancel.check()?;
        if cell.children().any(|n| tag(n, "f")) {
            continue;
        }
        let Some(address) = cell.attribute("r") else {
            continue;
        };
        let Some((r, c)) = crate::spreadsheet::coordinate(address) else {
            continue;
        };
        if formula_ranges
            .iter()
            .any(|&((r1, c1), (r2, c2))| (r1..=r2).contains(&r) && (c1..=c2).contains(&c))
        {
            continue;
        }
        match cell.attribute("t").unwrap_or("n") {
            "inlineStr" => {
                // Preserve styling of rich inline strings by editing a single text run.
                for (run, t) in cell
                    .descendants()
                    .filter(|n| tag(*n, "t") && !n.ancestors().any(|p| tag(p, "rPh")))
                    .enumerate()
                {
                    if let Some(text) = text_of(t) {
                        let label = if run == 0 {
                            address.to_owned()
                        } else {
                            format!("{address} · {}", run + 1)
                        };
                        let kind = match t
                            .attribute_node(("http://www.w3.org/XML/1998/namespace", "space"))
                        {
                            Some(attr) if attr.value() != "preserve" => {
                                ValueKind::ReplaceSpace(attr.range_value())
                            }
                            opt => ValueKind::SpreadsheetText {
                                space_at: opt.is_none().then(|| text.range().start - 1),
                            },
                        };
                        fields.push(Field::new(
                            label,
                            text.text().unwrap_or_default().to_owned(),
                            text.range(),
                            kind,
                        ));
                    }
                }
            }
            ty => {
                let Some(v) = cell.children().find(|n| tag(*n, "v")) else {
                    continue;
                };
                let Some(text) = text_of(v) else { continue };
                let raw = text.text().unwrap_or_default();
                let (value, range, kind) = match ty {
                    "n" => (raw.to_owned(), text.range(), ValueKind::Number),
                    "b" => (raw.to_owned(), text.range(), ValueKind::Boolean),
                    "s" => {
                        let Some(value) = raw
                            .parse::<usize>()
                            .ok()
                            .and_then(|idx| shared.get(idx))
                            .copied()
                            .flatten()
                        else {
                            continue;
                        };
                        let tag = &xml.input_text()[v.range().start + 1..];
                        let name = tag
                            .split(|c: char| c.is_whitespace() || matches!(c, '>' | '/'))
                            .next()
                            .unwrap_or("v");
                        let prefix = name.strip_suffix('v').unwrap_or("").to_owned();
                        let attribute = cell.attribute_node("t").unwrap().range_value();
                        (
                            value.to_owned(),
                            v.range(),
                            ValueKind::Shared { attribute, prefix },
                        )
                    }
                    _ => continue,
                };
                fields.push(Field::new(address.to_owned(), value, range, kind));
            }
        }
        ensure!(
            fields.len() <= MAX_FIELDS,
            "Too many cells in this worksheet"
        );
    }
    Ok(())
}
