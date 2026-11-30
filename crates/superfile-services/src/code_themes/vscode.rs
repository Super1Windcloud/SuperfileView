use super::{Appearance, Color, Theme, put, read_resource};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

pub(super) fn read_json(
    path: &Path,
    root: &Path,
    remaining: &mut u64,
    depth: usize,
) -> Result<Value> {
    ensure!(
        depth <= 8 && path.starts_with(root),
        "Code theme include escapes its directory or is too deeply nested"
    );
    let bytes = read_resource(path, remaining)?;
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let mut child: Value = if let Ok(value) = serde_json::from_slice(bytes) {
        value
    } else {
        json5::from_str(std::str::from_utf8(bytes)?)?
    };
    let Some(include) = child.get("include").and_then(Value::as_str) else {
        return Ok(child);
    };
    let include = Path::new(include);
    ensure!(
        !include.is_absolute(),
        "Code theme include must use a relative path"
    );
    let parent = path.parent().context("Theme does not have a parent")?;
    let target = parent.join(include).canonicalize()?;
    let base = read_json(&target, root, remaining, depth + 1)?;
    for key in ["colors", "semanticTokenColors"] {
        if let Some(mut merged) = base.get(key).and_then(Value::as_object).cloned() {
            if let Some(values) = child.get(key).and_then(Value::as_object) {
                merged.extend(values.clone());
            }
            child[key] = Value::Object(merged);
        }
    }
    if let Some(mut rules) = base.get("tokenColors").and_then(Value::as_array).cloned() {
        if let Some(values) = child.get("tokenColors").and_then(Value::as_array) {
            rules.extend(values.iter().cloned());
        }
        child["tokenColors"] = Value::Array(rules);
    }
    if child.get("type").is_none()
        && let Some(appearance) = base.get("type")
    {
        child["type"] = appearance.clone();
    }
    Ok(child)
}

fn color(value: Option<&Value>) -> Option<Color> {
    let value = value?;
    let text = value
        .as_str()
        .or_else(|| value.get("foreground")?.as_str())?;
    let hex = text.strip_prefix('#')?;
    if matches!(hex.len(), 3 | 4) && hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        let expanded: String = std::iter::once('#')
            .chain(hex.chars().flat_map(|ch| [ch, ch]))
            .collect();
        return Color::try_from(expanded).ok();
    }
    Color::try_from(text.to_owned()).ok()
}

const SCOPES: &[(&str, &str)] = &[
    ("comment", "comment"),
    ("comment.line.documentation", "comment.doc"),
    ("string", "string"),
    ("constant.character.escape", "string.escape"),
    ("constant.numeric", "number"),
    ("constant.language", "constant.builtin"),
    ("keyword", "keyword"),
    ("keyword.control", "keyword.control"),
    ("keyword.operator", "operator"),
    ("storage.modifier", "keyword.modifier"),
    ("entity.name.function", "function"),
    ("support.function", "function.builtin"),
    ("entity.name.type", "type"),
    ("support.type", "type.builtin"),
    ("variable", "variable"),
    ("variable.parameter", "variable.parameter"),
    ("variable.other.property", "property"),
    ("entity.name.tag", "tag"),
    ("entity.other.attribute-name", "attribute"),
    ("punctuation", "punctuation"),
    ("punctuation.separator", "punctuation.delimiter"),
];

fn rule_scopes(scope: Option<&Value>) -> impl Iterator<Item = &str> {
    let items = scope
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    scope
        .and_then(Value::as_str)
        .into_iter()
        .chain(items)
        .flat_map(|scopes| scopes.split(',').map(str::trim))
        .filter(|scope| !scope.is_empty() && !scope.contains(char::is_whitespace))
}

pub(super) fn convert(value: &Value, fallback: &str) -> Result<Theme> {
    let editor = value.get("colors");
    let mut colors = BTreeMap::new();
    for (source, target) in [
        ("editor.background", "editor.background"),
        ("editor.foreground", "editor.foreground"),
        ("editor.selectionBackground", "editor.selection"),
        ("editorCursor.foreground", "editor.caret"),
        (
            "editor.lineHighlightBackground",
            "editor.active_line.background",
        ),
        ("editorGutter.background", "editor.gutter.background"),
        ("editorLineNumber.foreground", "editor.line_number"),
        ("editorWhitespace.foreground", "editor.invisible"),
    ] {
        put(
            &mut colors,
            target,
            color(editor.and_then(|editor| editor.get(source))),
        );
    }
    let mut syntax = BTreeMap::new();
    for rule in value
        .get("tokenColors")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(color) = color(rule.get("settings")) else {
            continue;
        };
        for scope in rule_scopes(rule.get("scope")) {
            let capture = SCOPES
                .iter()
                .filter(|(prefix, _)| {
                    scope == *prefix
                        || scope
                            .strip_prefix(prefix)
                            .is_some_and(|rest| rest.starts_with('.'))
                })
                .max_by_key(|(prefix, _)| prefix.len());
            if let Some(&(prefix, capture)) = capture {
                let specificity = scope.len() - prefix.len();
                if syntax
                    .get(capture)
                    .is_none_or(|(best, _)| specificity <= *best)
                {
                    syntax.insert(capture, (specificity, color));
                }
            }
        }
    }
    for (capture, (_, color)) in syntax {
        put(&mut colors, &format!("syntax.{capture}"), Some(color));
    }
    if let Some(semantic) = value.get("semanticTokenColors") {
        for (token, capture) in [
            ("class", "type"),
            ("enum", "type"),
            ("type", "type"),
            ("parameter", "variable.parameter"),
            ("property", "property"),
            ("variable", "variable"),
            ("function", "function"),
            ("method", "function.method"),
            ("comment", "comment"),
            ("keyword", "keyword"),
            ("number", "number"),
            ("string", "string"),
        ] {
            put(
                &mut colors,
                &format!("syntax.{capture}"),
                color(semantic.get(token)),
            );
        }
    }
    let appearance = match value.get("type").and_then(Value::as_str) {
        Some("light" | "hcLight") => Appearance::Light,
        Some("dark" | "hcDark" | "hc") => Appearance::Dark,
        _ if colors
            .get("editor.background")
            .is_some_and(|Color([r, g, b, _])| {
                u32::from(*r) * 299 + u32::from(*g) * 587 + u32::from(*b) * 114 >= 150_000
            }) =>
        {
            Appearance::Light
        }
        _ => Appearance::Dark,
    };
    let theme = Theme {
        name: value
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(fallback)
            .to_owned(),
        appearance,
        colors,
    };
    theme.validate()?;
    Ok(theme)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn vscode_jsonc_import_keeps_color_appearance_and_mapped_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("sample.jsonc");
        fs::write(
            dir.path().join("base.json"),
            r##"{
            "type":"light",
            "colors":{"editor.background":"#fff","editor.foreground":"#1234"},
            "tokenColors":[{"scope":"keyword","settings":{"foreground":"#abc"}}]
        }"##,
        )
        .unwrap();
        fs::write(&root, r##"{
            // My overrides
            "include": "./base.json",
            "name": "VS Code sample",
            "colors": {"editor.selectionBackground": "#AABBCCDD"},
            "tokenColors": [{"scope":["keyword.control","comment"],"settings":{"foreground":"#666"}}],
            "semanticTokenColors": {"parameter": {"foreground": "#225588"}},
        }"##).unwrap();
        let imported = crate::code_themes::import(&root).unwrap();
        let theme = &imported[0];
        assert_eq!(theme.appearance, Appearance::Light);
        assert_eq!(theme.colors["editor.foreground"], Color([17, 34, 51, 68]));
        assert_eq!(
            theme.colors["editor.selection"],
            Color([170, 187, 204, 221])
        );
        assert_eq!(
            theme.colors["syntax.keyword.control"],
            Color([102, 102, 102, 255])
        );
        assert_eq!(
            theme.colors["syntax.variable.parameter"],
            Color([34, 85, 136, 255])
        );
        fs::write(&root, r#"{"include":"sample.jsonc"}"#).unwrap();
        assert!(crate::code_themes::import(&root).is_err());
    }
}
