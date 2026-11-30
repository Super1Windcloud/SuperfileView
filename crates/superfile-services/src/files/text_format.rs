use anyhow::{Context, Result, ensure};
use std::{borrow::Cow, path::Path};
use superfile_core::text_format::{EditorRules, Encoding, LineEnding, TextFormat};

pub(super) fn editor_rules(path: &Path) -> EditorRules {
    let Ok(mut props) = ec4rs::properties_of(path) else {
        return EditorRules::default();
    };
    props.use_fallbacks();
    let get = |key| {
        props
            .get_raw_for_key(key)
            .filter_unset()
            .into_option()
            .map(str::to_ascii_lowercase)
    };
    let boolean = |key| get(key).and_then(|value| value.parse::<bool>().ok());
    let hard_tabs = match get("indent_style").as_deref() {
        Some("tab") => Some(true),
        Some("space") => Some(false),
        _ => None,
    };
    let width = |key| {
        get(key)
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|v| (1..=32).contains(v))
    };
    EditorRules {
        hard_tabs,
        tab_width: if hard_tabs == Some(true) {
            width("tab_width")
        } else {
            width("indent_size").or_else(|| width("tab_width"))
        },
        encoding: match get("charset").as_deref() {
            Some("utf-8") => Some(Encoding::Utf8),
            Some("utf-8-bom") => Some(Encoding::Utf8Bom),
            Some("utf-16le") => Some(Encoding::Utf16Le),
            Some("utf-16be") => Some(Encoding::Utf16Be),
            Some("latin1") => Some(Encoding::Latin1),
            _ => None,
        },
        end_of_line: match get("end_of_line").as_deref() {
            Some("lf") => Some(LineEnding::Lf),
            Some("crlf") => Some(LineEnding::CrLf),
            Some("cr") => Some(LineEnding::Cr),
            _ => None,
        },
        trim_trailing_whitespace: boolean("trim_trailing_whitespace").unwrap_or(false),
        insert_final_newline: boolean("insert_final_newline"),
    }
}

pub(super) fn decode(
    bytes: Vec<u8>,
    path: &Path,
    requested: Option<Encoding>,
) -> Result<(String, TextFormat)> {
    use Encoding::*;
    let rules = editor_rules(path);
    let detected = if bytes.starts_with(b"\xef\xbb\xbf") {
        Some(Utf8Bom)
    } else if bytes.starts_with(b"\xff\xfe") {
        Some(Utf16Le)
    } else if bytes.starts_with(b"\xfe\xff") {
        Some(Utf16Be)
    } else {
        None
    };
    let encoding = detected
        .or(requested)
        .or(rules.encoding)
        .unwrap_or_default();
    let (text, encoding) = match encoding {
        Utf8 | Utf8Bom => {
            let mut bytes = bytes;
            if detected == Some(Utf8Bom) {
                bytes.drain(..3);
            }
            (
                String::from_utf8(bytes).context("Invalid UTF-8")?,
                detected.unwrap_or(Utf8),
            )
        }
        Utf16Le | Utf16Be | Utf16LePlain | Utf16BePlain => {
            let little = matches!(encoding, Utf16Le | Utf16LePlain);
            let data = if detected.is_some() {
                &bytes[2..]
            } else {
                &bytes
            };
            let codec = if little {
                encoding_rs::UTF_16LE
            } else {
                encoding_rs::UTF_16BE
            };
            let text = codec
                .decode_without_bom_handling_and_without_replacement(data)
                .context("Invalid UTF-16")?
                .into_owned();
            (
                text,
                detected.unwrap_or(if little { Utf16LePlain } else { Utf16BePlain }),
            )
        }
        Latin1 => (bytes.into_iter().map(char::from).collect(), Latin1),
        Gbk => (
            encoding_rs::GBK
                .decode_without_bom_handling_and_without_replacement(&bytes)
                .context("Invalid GBK")?
                .into_owned(),
            Gbk,
        ),
    };
    ensure!(
        !text.contains('\0'),
        "Binary content contains a null character"
    );
    let mut format = TextFormat {
        encoding,
        rules,
        ..Default::default()
    };
    format.detect_lines(&text);
    Ok((text, format))
}

pub fn encode(text: &str, encoding: Encoding) -> Result<Cow<'_, [u8]>> {
    use Encoding::*;
    ensure!(!text.contains('\0'), "Text contains a null character");
    Ok(match encoding {
        Utf8 => Cow::Borrowed(text.as_bytes()),
        Utf8Bom => Cow::Owned([b"\xef\xbb\xbf".as_slice(), text.as_bytes()].concat()),
        Utf16Le | Utf16Be | Utf16LePlain | Utf16BePlain => {
            let little = matches!(encoding, Utf16Le | Utf16LePlain);
            let mut bytes = match encoding {
                Utf16Le => vec![0xff, 0xfe],
                Utf16Be => vec![0xfe, 0xff],
                _ => Vec::new(),
            };
            for c in text.encode_utf16() {
                bytes.extend(if little {
                    c.to_le_bytes()
                } else {
                    c.to_be_bytes()
                });
            }
            Cow::Owned(bytes)
        }
        Latin1 => Cow::Owned(
            text.chars()
                .map(|c| {
                    u8::try_from(u32::from(c))
                        .context("Character cannot be represented in ISO-8859-1")
                })
                .collect::<Result<_>>()?,
        ),
        Gbk => {
            let (bytes, _, invalid) = encoding_rs::GBK.encode(text);
            ensure!(!invalid, "Character cannot be represented in GBK");
            bytes
        }
    })
}

/// Transform only configured properties. Mixed newlines and trailing spaces
/// remain intact in the absence of project formatting rules.
pub fn prepare_text(input: &str, format: TextFormat) -> String {
    let rules = format.rules;
    let eol = rules.end_of_line.or(format.original_eol);
    let mut out = String::with_capacity(input.len());
    let mut tail = input;
    while let Some(end) = tail.find(['\r', '\n']) {
        let (line, rest) = tail.split_at(end);
        let n = if rest.starts_with("\r\n") { 2 } else { 1 };
        out.push_str(if rules.trim_trailing_whitespace {
            line.trim_end_matches([' ', '\t'])
        } else {
            line
        });
        out.push_str(match eol {
            Some(ending) => ending.separator(),
            None => &rest[..n],
        });
        tail = &rest[n..];
    }
    out.push_str(if rules.trim_trailing_whitespace {
        tail.trim_end_matches([' ', '\t'])
    } else {
        tail
    });
    match rules.insert_final_newline {
        Some(true) if !out.is_empty() && !out.ends_with(['\r', '\n']) => {
            out.push_str(eol.unwrap_or(LineEnding::Lf).separator())
        }
        Some(false) => out.truncate(out.trim_end_matches(['\r', '\n']).len()),
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        documents::{Content, read_content},
        files,
        work::Cancellation,
    };

    #[test]
    fn encoded_json_opens_and_round_trips_and_detects_encoding_only_conflicts() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("example.json");
        std::fs::write(dir.path().join(".editorconfig"), "root=true\n")?;
        let initial = "{\"field\":\"新😀\"}\r\n";
        let cancel = Cancellation::default();
        for encoding in [
            Encoding::Utf8,
            Encoding::Utf8Bom,
            Encoding::Utf16Le,
            Encoding::Utf16Be,
        ] {
            std::fs::write(&path, encode(initial, encoding)?)?;
            let Content::File(doc) = read_content(&path)? else {
                panic!("encoded text should go to editor")
            };
            assert_eq!(doc.text, initial);
            assert_eq!(doc.format.encoding, encoding);
            assert_eq!(doc.format.original_eol, Some(LineEnding::CrLf));
            let next = prepare_text("{}\n", doc.format);
            files::save_encoded(&path, initial, &next, encoding, encoding, &cancel)?;
            assert_eq!(std::fs::read(&path)?, encode("{}\r\n", encoding)?.as_ref());
            std::fs::write(
                &path,
                encode(
                    &next,
                    if encoding == Encoding::Utf8 {
                        Encoding::Utf16Le
                    } else {
                        Encoding::Utf8
                    },
                )?,
            )?;
            assert!(
                files::save_encoded(&path, &next, "new", encoding, encoding, &cancel)
                    .unwrap_err()
                    .is::<files::SaveConflict>()
            );
        }
        Ok(())
    }

    #[test]
    fn configured_rules_follow_directory_precedence_without_lossy_conversions() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::create_dir(dir.path().join("sub"))?;
        std::fs::write(
            dir.path().join(".editorconfig"),
            "root=true\n[*]\ncharset=latin1\nend_of_line=crlf\nindent_style=SPACE\nindent_size=4\ninsert_final_newline=True\ntrim_trailing_whitespace=TRUE\n",
        )?;
        std::fs::write(
            dir.path().join("sub/.editorconfig"),
            "[*.{txt,md}]\nindent_size=3\n",
        )?;
        let path = dir.path().join("sub/example.txt");
        std::fs::write(&path, b"caf\xe9\n")?;
        let doc = files::read_document(&path)?;
        assert_eq!(doc.text, "café\n");
        assert_eq!(doc.format.rules.tab_width, Some(3));
        assert_eq!(doc.format.rules.hard_tabs, Some(false));
        let saved = prepare_text("café  \nété\t", doc.format);
        assert_eq!(saved, "café\r\nété\r\n");
        assert!(
            files::save_encoded(
                &path,
                &doc.text,
                "中文",
                doc.format.encoding,
                Encoding::Latin1,
                &Default::default()
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&path)?, b"caf\xe9\n");
        assert_eq!(
            prepare_text("a\rb\r\nc\n", TextFormat::default()),
            "a\rb\r\nc\n"
        );
        Ok(())
    }

    #[test]
    fn manually_selected_gbk_is_restored_from_a_session() -> Result<()> {
        use superfile_core::session::{ReadingPosition, SessionTab};
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("doc.json");
        let text = r#"{"note":"测试"}"#;
        std::fs::write(&path, encode(text, Encoding::Gbk)?)?;
        let tab = SessionTab::File {
            path,
            preview: false,
            position: Some(ReadingPosition::Text {
                cursor: 0,
                horizontal: 0,
                vertical: 0,
                encoding: Some(Encoding::Gbk),
            }),
        };
        let Content::File(doc) =
            crate::documents::read_session_tab(&tab, &Cancellation::default())?
        else {
            panic!("GBK should reopen as editable text")
        };
        assert_eq!(doc.text, text);
        assert_eq!(doc.format.encoding, Encoding::Gbk);
        Ok(())
    }

    #[test]
    fn merge_preserves_independent_edits_and_reports_conflicts() {
        let base = "title\nshared\nfooter\n";
        assert_eq!(
            files::merge_text(base, "local\nshared\nfooter\n", "title\nshared\ndisk\n").unwrap(),
            ("local\nshared\ndisk\n".into(), false)
        );
        let (merged, conflicts) = files::merge_text(base, "local\n", "disk\n").unwrap();
        assert!(conflicts && merged.contains("local") && merged.contains("disk"));
    }
}
