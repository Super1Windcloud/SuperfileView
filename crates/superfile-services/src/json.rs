//! Bounded JSON projections with source ranges for lossless value edits.
use crate::limits as reader_limits;
use anyhow::{Context, Result, ensure};
use dprint_plugin_json::configuration::{ConfigurationBuilder, TrailingCommaKind};
use jsonc_parser::common::Ranged;
use jsonc_parser::{ParseOptions, Scanner, ast::Value as SyntaxValue, tokens::Token};
use serde_json::Value;
use std::{borrow::Cow, path::Path};

use crate::work::Cancellation;
pub use superfile_core::structured::Tree;
use superfile_core::{resources::ResourcePool, structured::TreeBuilder};

const LINE_WIDTH: usize = 80;

pub fn parse(text: &str) -> Result<Tree> {
    parse_format(text, "json")
}

pub(crate) fn nodes_for_value(
    value: Value,
    cancel: &Cancellation,
    pool: &ResourcePool,
) -> Result<Tree> {
    let mut nodes = TreeBuilder::new(pool);
    fn add(
        key: String,
        value: Value,
        parent: Option<usize>,
        nodes: &mut TreeBuilder,
        cancel: &Cancellation,
    ) -> Result<usize> {
        cancel.check()?;
        ensure!(
            nodes.len() < reader_limits::JSON_NODES,
            "Tree node count exceeds the preview limit; use Source."
        );
        let (kind, label) = match &value {
            Value::Object(v) => (
                "object",
                object_label(
                    v.len(),
                    v.get("cell_type")
                        .or_else(|| v.get("type"))
                        .and_then(Value::as_str),
                ),
            ),
            Value::Array(v) => ("array", array_label(v.len(), v.iter().map(Value::as_str))),
            Value::String(v) => ("string", string_label(v)),
            Value::Number(v) => ("number", v.to_string()),
            Value::Bool(v) => ("boolean", v.to_string()),
            Value::Null => ("null", "null".into()),
        };
        let full_value = match &value {
            Value::Object(_) | Value::Array(_) => None,
            Value::String(text) => Some(text.as_str()),
            _ => Some(label.as_str()),
        };
        let display_key: String = key.chars().take(reader_limits::JSON_FIELD_CHARS).collect();
        let index = nodes.push(&display_key, &key, &label, full_value, kind, parent)?;
        drop(display_key);
        drop(label);
        drop(key);
        match value {
            Value::Object(values) => {
                for (key, value) in values {
                    add(key, value, Some(index), nodes, cancel)?;
                }
            }
            Value::Array(values) => {
                for (i, value) in values.into_iter().enumerate() {
                    add(format!("[{i}]"), value, Some(index), nodes, cancel)?;
                }
            }
            _ => {}
        }
        Ok(index)
    }
    add("$".into(), value, None, &mut nodes, cancel)?;
    Ok(nodes.finish())
}

fn object_label(count: usize, description: Option<&str>) -> String {
    match description {
        Some(description) => format!(
            "{} · {{ {count} keys }}",
            description
                .chars()
                .take(reader_limits::JSON_DESCRIPTION_CHARS)
                .collect::<String>()
        ),
        None => format!("{{ {count} keys }}"),
    }
}

fn array_label<'a>(count: usize, strings: impl Iterator<Item = Option<&'a str>>) -> String {
    let mut label = format!("[ {count} items ]");
    let mut excerpt = String::new();
    let mut remaining = reader_limits::JSON_ARRAY_SUMMARY_CHARS;
    for string in strings {
        let Some(string) = string else {
            return label;
        };
        for ch in string.chars().take(remaining) {
            remaining -= 1;
            excerpt.push(if matches!(ch, '\n' | '\r') { ' ' } else { ch });
        }
    }
    if count > 0 {
        label.push(' ');
        label.push_str(&excerpt);
    }
    label
}

fn string_prefix(value: &str) -> String {
    value
        .chars()
        .take(reader_limits::JSON_FIELD_CHARS)
        .collect()
}

fn string_label(value: &str) -> String {
    let prefix = string_prefix(value);
    let suffix = if prefix.len() < value.len() {
        "…"
    } else {
        ""
    };
    format!("{prefix:?}{suffix}")
}

pub fn parse_format(text: &str, format: &str) -> Result<Tree> {
    parse_format_cancellable(
        text,
        format,
        &Cancellation::default(),
        crate::resources::pool(),
    )
}

pub fn parse_format_cancellable(
    text: &str,
    format: &str,
    cancel: &Cancellation,
    pool: &ResourcePool,
) -> Result<Tree> {
    cancel.check()?;
    ensure!(
        text.len() <= reader_limits::JSON_INPUT_BYTES,
        "Tree input exceeds the preview size limit"
    );
    let bom_len = usize::from(text.starts_with('\u{feff}')) * 3;
    let text = &text[bom_len..];
    let value = match format {
        "ndjson" | "jsonl" => {
            let mut values = Vec::new();
            for line in text.lines().filter(|line| !line.trim().is_empty()) {
                cancel.check()?;
                values.push(serde_json::from_str(line)?);
            }
            Value::Array(values)
        }
        _ => {
            let parsed = reserve_syntax(text, cancel, pool).and_then(|budget| {
                let syntax = value_syntax(text, format)?.context("Expected a JSON value")?;
                Ok((budget, syntax))
            });
            let (_parse_memory, syntax) = match parsed {
                Err(error)
                    if format == "json5" && error.is::<jsonc_parser::errors::ParseError>() =>
                {
                    // A valid escaped identifier can exceed the range parser's grammar.
                    // Keep the existing JSON5 projection readable without inventing edit offsets.
                    return fallback_json5(text, cancel, pool);
                }
                result => result?,
            };
            if format == "json5" {
                json5::from_str::<serde::de::IgnoredAny>(text)?;
            }
            let mut nodes = TreeBuilder::new(pool);
            add_syntax("$", &syntax, None, &mut nodes, cancel, bom_len)?;
            return Ok(nodes.finish());
        }
    };
    cancel.check()?;
    nodes_for_value(value, cancel, pool)
}

fn fallback_json5(text: &str, cancel: &Cancellation, pool: &ResourcePool) -> Result<Tree> {
    let mut chars = text.char_indices().peekable();
    let mut depth = 0usize;
    while let Some((i, ch)) = chars.next() {
        if i % 4096 == 0 {
            cancel.check()?;
        }
        match ch {
            '"' | '\'' => {
                while let Some((_, c)) = chars.next() {
                    if c == '\\' {
                        chars.next();
                    } else if c == ch {
                        break;
                    }
                }
            }
            '/' if chars.next_if(|(_, c)| *c == '/').is_some() => {
                chars
                    .by_ref()
                    .find(|(_, c)| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'));
            }
            '/' if chars.next_if(|(_, c)| *c == '*').is_some() => {
                while let Some((_, c)) = chars.next() {
                    if c == '*' && chars.next_if(|(_, c)| *c == '/').is_some() {
                        break;
                    }
                }
            }
            '[' | '{' => {
                depth += 1;
                ensure!(
                    depth <= 128,
                    "JSON nesting exceeds the preview limit; use Source."
                );
            }
            ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    let bytes = (text.len() as u64).saturating_mul(32);
    let _budget = pool.reserve_working(bytes, bytes)?;
    cancel.check()?;
    nodes_for_value(json5::from_str(text)?, cancel, pool)
}

pub fn parse_jsonc(text: &str) -> Result<Tree> {
    parse_format(text, "jsonc")
}

/// JSONC file names recognized by Zed, also including existing Superfile workspace files.
pub(crate) fn source_dialect(path: &Path) -> Option<&'static str> {
    use superfile_core::language_for_path;
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    match name.as_str() {
        "bun.lock" | "devcontainer.json" | "pyrightconfig.json" | ".luaurc" | ".swcrc"
        | ".babelrc" | ".eslintrc" | ".stylelintrc" | ".jshintrc" => {
            return Some("jsonc");
        }
        "flake.lock" | "deno.lock" => return Some("json"),
        _ => {}
    }
    let extension = name.rsplit_once('.').map_or("", |(_, suffix)| suffix);
    match extension {
        "json" if zed_jsonc_path(path, &name) => Some("jsonc"),
        "json" | "geojson" | "topojson" => Some("json"),
        "jsonc" | "code-workspace" => Some("jsonc"),
        "json5" => Some("json5"),
        "ndjson" | "jsonl" => Some("jsonl"),
        "dist" if name.ends_with(".json.dist") => Some("json"),
        _ if language_for_path(path) == "json" => Some("json"),
        _ => None,
    }
}

fn zed_jsonc_path(path: &Path, name: &str) -> bool {
    let parent = path
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    name.starts_with("tsconfig")
        || parent == ".zed"
        || (parent.eq_ignore_ascii_case("zed")
            && matches!(
                name,
                "settings.json" | "keymap.json" | "tasks.json" | "debug.json"
            ))
        || path
            .ancestors()
            .any(|part| part.file_name().is_some_and(|name| name == ".vscode"))
}

pub fn can_format(path: &Path) -> bool {
    matches!(source_dialect(path), Some("json" | "jsonc"))
}

fn value_syntax<'a>(text: &'a str, format: &str) -> Result<Option<SyntaxValue<'a>>> {
    if format == "json5" {
        let options = ParseOptions {
            allow_missing_commas: false,
            ..Default::default()
        };
        return Ok(jsonc_parser::parse_to_ast(text, &Default::default(), &options)?.value);
    }
    syntax(text, format == "jsonc")
}

/// A field edit must be one complete literal. A trailing line comment could hide the
/// following comma or bracket when it is spliced back into the containing document.
pub fn validate_scalar(text: &str, format: &str) -> Result<()> {
    ensure!(
        text.len() <= reader_limits::JSON_INPUT_BYTES,
        "Value exceeds tree size limit"
    );
    let text = text.trim();
    // Scanning before parsing bounds nested input, including pasted containers.
    let _reservation = reserve_syntax(text, &Cancellation::default(), crate::resources::pool())?;
    if format == "json5" {
        json5::from_str::<serde::de::IgnoredAny>(text)?;
    }
    let node = value_syntax(text, format)?.context("Expected a JSON value")?;
    ensure!(
        node.start() == 0
            && node.end() == text.len()
            && !matches!(node, SyntaxValue::Array(_) | SyntaxValue::Object(_)),
        "Expected one string, number, boolean or null"
    );
    Ok(())
}

fn syntax(text: &str, jsonc: bool) -> Result<Option<SyntaxValue<'_>>> {
    let options = ParseOptions {
        allow_comments: jsonc,
        allow_trailing_commas: jsonc,
        allow_loose_object_property_names: false,
        allow_missing_commas: false,
        allow_single_quoted_strings: false,
        allow_hexadecimal_numbers: false,
        allow_unary_plus_numbers: false,
        allow_bare_decimal_point_numbers: false,
        allow_non_finite_numbers: false,
        allow_extended_string_escapes: false,
    };
    Ok(jsonc_parser::parse_to_ast(text, &Default::default(), &options)?.value)
}

// Bound the parser stack and token storage before constructing the syntax tree.
fn reserve_syntax(
    text: &str,
    cancel: &Cancellation,
    pool: &ResourcePool,
) -> Result<superfile_core::resources::WorkingReservation> {
    cancel.check()?;
    let source_bytes = (text.len() as u64).saturating_mul(2);
    let input = pool.reserve_working(source_bytes, source_bytes)?;
    let mut scanner = Scanner::new(text, &Default::default());
    let mut depth = 0usize;
    let mut tokens = 0u64;
    while let Some(token) = scanner.scan()? {
        cancel.check()?;
        match token {
            Token::OpenBrace | Token::OpenBracket => {
                depth += 1;
                ensure!(
                    depth <= 128,
                    "JSON nesting exceeds the preview limit; use Source."
                );
            }
            Token::CloseBrace | Token::CloseBracket => depth = depth.saturating_sub(1),
            _ => {}
        }
        tokens += 1;
        ensure!(
            tokens <= 5 * reader_limits::JSON_NODES as u64,
            "JSON token count exceeds the preview limit; use Source."
        );
    }
    // Include AST nodes and formatter layout work, with room for growing vectors.
    let bytes = source_bytes + tokens * 96;
    drop(input);
    Ok(pool.reserve_working(bytes, bytes)?)
}

fn add_syntax(
    key: &str,
    node: &SyntaxValue<'_>,
    parent: Option<usize>,
    nodes: &mut TreeBuilder,
    cancel: &Cancellation,
    bom_len: usize,
) -> Result<()> {
    cancel.check()?;
    ensure!(
        nodes.len() < reader_limits::JSON_NODES,
        "Tree node count exceeds the preview limit; use Source."
    );
    let display_key: String = key.chars().take(reader_limits::JSON_FIELD_CHARS).collect();
    let (kind, label, full_value) = match node {
        SyntaxValue::Object(object) => {
            let description = object
                .get_string("cell_type")
                .or_else(|| object.get_string("type"))
                .map(|literal| literal.value.as_ref());
            (
                "object",
                object_label(object.properties.len(), description),
                None,
            )
        }
        SyntaxValue::Array(array) => (
            "array",
            array_label(
                array.elements.len(),
                array
                    .elements
                    .iter()
                    .map(|value| value.as_string_lit().map(|literal| literal.value.as_ref())),
            ),
            None,
        ),
        SyntaxValue::StringLit(string) => (
            "string",
            string_label(&string.value),
            Some(string.value.as_ref()),
        ),
        SyntaxValue::NumberLit(number) => {
            ("number", string_prefix(number.value), Some(number.value))
        }
        SyntaxValue::BooleanLit(boolean) => {
            let value = if boolean.value { "true" } else { "false" };
            ("boolean", value.into(), Some(value))
        }
        SyntaxValue::NullKeyword(_) => ("null", "null".into(), Some("null")),
    };
    let index = nodes.push(&display_key, key, &label, full_value, kind, parent)?;
    nodes.set_source_range(index, bom_len + node.start()..bom_len + node.end());
    match node {
        SyntaxValue::Object(object) => {
            for property in &object.properties {
                add_syntax(
                    property.name.as_str(),
                    &property.value,
                    Some(index),
                    nodes,
                    cancel,
                    bom_len,
                )?;
            }
        }
        SyntaxValue::Array(array) => {
            for (i, value) in array.elements.iter().enumerate() {
                add_syntax(
                    &format!("[{i}]"),
                    value,
                    Some(index),
                    nodes,
                    cancel,
                    bom_len,
                )?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Format strict JSON while preserving key order, duplicate keys and numeric literals.
pub fn format_document(text: &str) -> Result<String> {
    format_source(text, Path::new("document.json"), &Cancellation::default())
}

pub fn format_source(text: &str, path: &Path, cancel: &Cancellation) -> Result<String> {
    ensure!(
        can_format(path),
        "This JSON dialect does not support formatting"
    );
    ensure!(
        text.len() as u64 <= reader_limits::TEXT_EDITABLE_BYTES,
        "JSON input exceeds the formatting limit; use Source."
    );
    let jsonc = source_dialect(path) == Some("jsonc");
    let has_bom = text.starts_with('\u{feff}');
    let input = text.strip_prefix('\u{feff}').unwrap_or(text);
    let adjust_layout = !input.contains("prettier-ignore");
    let _memory = reserve_syntax(input, cancel, crate::resources::pool())?;
    let parsed = syntax(input, jsonc)?;
    ensure!(jsonc || parsed.is_some(), "Expected a JSON value");
    drop(parsed);
    cancel.check()?;
    let format_input = if adjust_layout && jsonc && input.contains("//") {
        move_opening_line_comments(input, cancel)?
    } else {
        Cow::Borrowed(input)
    };
    let configuration = ConfigurationBuilder::new()
        .line_width(LINE_WIDTH as u32)
        .indent_width(2)
        .array_prefer_single_line(true)
        .object_prefer_single_line(false)
        .package_json_apply_conventions(false)
        .comment_line_force_space_after_slashes(false)
        .ignore_node_comment_text("prettier-ignore")
        .trailing_commas(if jsonc {
            TrailingCommaKind::Always
        } else {
            TrailingCommaKind::Never
        })
        .build();
    let result = dprint_plugin_json::format_text(
        path,
        &format_input,
        &configuration,
        &dprint_plugin_json::FormatMemory::new(),
    )?;
    cancel.check()?;
    let formatted = result.unwrap_or_else(|| format_input.into_owned());
    let formatted = if adjust_layout {
        fill_number_arrays(formatted, cancel)?
    } else {
        formatted
    };
    Ok(if has_bom {
        format!("\u{feff}{formatted}")
    } else {
        formatted
    })
}

// The reference formatter packs numbers across lines in otherwise unannotated arrays.
fn fill_number_arrays(text: String, cancel: &Cancellation) -> Result<String> {
    let mut scanner = Scanner::new(&text, &Default::default());
    let mut opening = None;
    let mut output = String::new();
    let mut copied = 0;
    while let Some(token) = scanner.scan()? {
        cancel.check()?;
        match token {
            Token::OpenBracket => opening = Some(scanner.token_end()),
            Token::Number(_) | Token::Comma => {}
            Token::CloseBracket => {
                if let Some(start) = opening.take() {
                    let content = &text[start..scanner.token_start()];
                    let values = content.trim();
                    let offset = start + (content.len() - content.trim_start().len());
                    let leading = &text[start..offset];
                    if let Some((_, indent)) = leading.rsplit_once('\n')
                        && !values.is_empty()
                        && !values.lines().any(|line| line.trim().is_empty())
                    {
                        output.push_str(&text[copied..offset]);
                        fill_numbers(values, indent, &mut output);
                        copied = offset + values.len();
                    }
                }
            }
            _ => opening = None,
        }
    }
    if copied == 0 {
        return Ok(text);
    }
    output.push_str(&text[copied..]);
    Ok(output)
}

fn fill_numbers(values: &str, indent: &str, output: &mut String) {
    let trailing = values.ends_with(',');
    let mut numbers = values
        .trim_end_matches(',')
        .split(',')
        .map(str::trim)
        .peekable();
    let mut column = indent.len();
    while let Some(number) = numbers.next() {
        let comma = trailing || numbers.peek().is_some();
        let width = number.len() + usize::from(comma);
        if column > indent.len() {
            if column + 1 + width > LINE_WIDTH {
                output.push('\n');
                output.push_str(indent);
                column = indent.len();
            } else {
                output.push(' ');
                column += 1;
            }
        }
        output.push_str(number);
        if comma {
            output.push(',');
        }
        column += width;
    }
}

// Prettier places a line comment after an opening bracket on its own indented line.
fn move_opening_line_comments<'a>(text: &'a str, cancel: &Cancellation) -> Result<Cow<'a, str>> {
    let mut scanner = Scanner::new(text, &Default::default());
    let mut opening_end = None;
    let mut copied = 0;
    let mut output = None;
    while let Some(token) = scanner.scan()? {
        cancel.check()?;
        let start = scanner.token_start();
        if matches!(token, Token::CommentLine(_))
            && let Some(end) = opening_end
            && !text[end..start].contains(['\n', '\r'])
        {
            let output = output.get_or_insert_with(|| String::with_capacity(text.len()));
            output.push_str(&text[copied..end]);
            output.push('\n');
            copied = start;
        }
        opening_end =
            matches!(token, Token::OpenBrace | Token::OpenBracket).then(|| scanner.token_end());
    }
    Ok(match output {
        None => Cow::Borrowed(text),
        Some(mut output) => {
            output.push_str(&text[copied..]);
            Cow::Owned(output)
        }
    })
}

#[cfg(test)]
mod jsonc_tests {
    use super::*;

    #[test]
    fn scalar_ranges_preserve_duplicate_keys_comments_bom_and_literal_spelling() -> Result<()> {
        let text = "\u{feff}{key: 0xF0, /* 中文 */ key: 'two', other: +.50,}";
        let tree = parse_format(text, "json5")?;
        let literals = tree[0]
            .children
            .iter()
            .map(|&id| &text[tree[id].source_range.clone().unwrap()])
            .collect::<Vec<_>>();
        assert_eq!(literals, ["0xF0", "'two'", "+.50"]);
        let mut edited = text.to_owned();
        let new_value = "'三😀'";
        validate_scalar(new_value, "json5")?;
        edited.replace_range(tree[2].source_range.clone().unwrap(), new_value);
        assert_eq!(
            edited,
            "\u{feff}{key: 0xF0, /* 中文 */ key: '三😀', other: +.50,}"
        );
        assert!(validate_scalar(new_value, "json").is_err());
        assert!(parse_format("{unquoted-key:4}", "json5").is_err());
        let escaped = parse_format(r#"{\u0061:4}"#, "json5")?;
        assert_eq!(escaped[1].key, "a");
        assert!(escaped[1].source_range.is_none());
        for invalid in ["1 //", "[2]", "1, 2", "'unfinished"] {
            assert!(validate_scalar(invalid, "json5").is_err(), "{invalid}");
        }
        Ok(())
    }

    #[test]
    fn syntax_tree_preserves_property_order_and_number_source() -> Result<()> {
        let tree = parse(r#"{"z":1e+02,"a":-0.00,"z":123456789012345678901}"#)?;
        let fields: Vec<_> = tree[0]
            .children
            .iter()
            .map(|index| {
                let field = &tree[*index];
                (field.key.as_str(), field.full_value.as_deref().unwrap())
            })
            .collect();
        assert_eq!(
            fields,
            [
                ("z", "1e+02"),
                ("a", "-0.00"),
                ("z", "123456789012345678901")
            ]
        );
        Ok(())
    }

    #[test]
    fn formatting_follows_zed_spacing_and_keeps_jsonc_comments() -> Result<()> {
        assert_eq!(
            format_document(r#"{"z":[1,2],"a":{"b":true},"c":null}"#)?,
            "{ \"z\": [1, 2], \"a\": { \"b\": true }, \"c\": null }\n"
        );
        let input = "\u{feff}{// keep the note\n\"x\": [\n1,\n2,\n],\n}";
        let expected = "\u{feff}{\n  // keep the note\n  \"x\": [1, 2],\n}\n";
        for path in [
            "example.jsonc",
            "tsconfig.app.json",
            ".zed/settings.json",
            "/repo/.vscode/profile/launch.json",
        ] {
            let path = Path::new(path);
            let cancel = Cancellation::default();
            assert_eq!(format_source(input, path, &cancel)?, expected);
            assert_eq!(format_source(expected, path, &cancel)?, expected);
        }
        assert!(format_document(input).is_err());
        let input = format!(
            "[{}]",
            (10..50)
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join(",")
        );
        let folded = "[\n  10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28,\n  29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47,\n  48, 49\n]\n";
        assert_eq!(format_document(&input)?, folded);
        assert_eq!(format_document(folded)?, folded);
        for invalid in ["[,]", "{\"a\":1 \"b\":2}", "{unquoted: 1}", "['value']"] {
            assert!(parse_jsonc(invalid).is_err());
        }
        Ok(())
    }

    #[test]
    fn comments_do_not_change_strings_and_trailing_commas_are_supported() {
        let nodes = super::parse_jsonc(
            r#"{
            // line comment
            "url": "https://example.invalid/a//b", /* block */
            "literal": "/* text */ \"quoted\"",
            "items": [1, 2,],
        }"#,
        )
        .unwrap();
        assert!(
            nodes
                .iter()
                .any(|node| node.key == "url" && node.value.contains("a//b"))
        );
        assert!(
            nodes
                .iter()
                .any(|node| node.key == "literal" && node.value.contains("/* text */"))
        );
        assert!(super::parse_jsonc("{ /* unfinished").is_err());
        assert!(super::parse("{\"a\":1,}").is_err());
    }
}
