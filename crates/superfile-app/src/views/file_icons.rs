use crate::app::{atom_material_icons, file_icon_theme};
use gpui_kit::{component::ActiveTheme, *};
use std::path::Path;
use superfile_services::preferences::FileIconTheme;

#[path = "file_icons_data.rs"]
mod associations;

type Association = (&'static str, &'static str, &'static str);

fn lookup(table: &[Association], name: &str, light: bool) -> Option<&'static str> {
    table
        .binary_search_by(|entry| entry.0.cmp(name))
        .ok()
        .map(|index| {
            if light {
                table[index].2
            } else {
                table[index].1
            }
        })
}

fn qualified_name(path: &Path) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) {
        path.replace('\\', "/").to_lowercase()
    } else {
        path.to_lowercase()
    }
}

fn path_suffixes(qualified: &str) -> impl Iterator<Item = &str> {
    std::iter::once(0)
        .chain(qualified.match_indices('/').map(|(offset, _)| offset + 1))
        .map(|start| &qualified[start..])
}

fn icon_name(path: &Path, light: bool) -> &'static str {
    // Some upstream associations are qualified names such as .config/eslintrc
    // or .github/funding.yml. Match whole path components before the basename.
    let qualified = qualified_name(path);
    for suffix in path_suffixes(&qualified) {
        if let Some(icon) = lookup(associations::PATH_NAMES, suffix, light) {
            return icon;
        }
    }
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    if let Some(icon) = lookup(associations::FILE_NAMES, &name, light) {
        return icon;
    }
    if let Some(icon) = contextual_icon(&name, path) {
        return match icon {
            ContextualIcon::Workflow => "github-actions-workflow",
            ContextualIcon::Docker => "docker",
            ContextualIcon::Env => "tune",
        };
    }
    for suffix in extension_suffixes(&name) {
        if let Some(icon) = lookup(associations::EXTENSIONS, suffix, light) {
            return icon;
        }
    }
    associations::DEFAULT
}

fn extension_suffixes(name: &str) -> impl Iterator<Item = &str> {
    // Compound suffixes win over the final extension.
    name.match_indices('.')
        .map(|(offset, _)| &name[offset + 1..])
}

enum ContextualIcon {
    Workflow,
    Docker,
    Env,
}

fn contextual_icon(name: &str, path: &Path) -> Option<ContextualIcon> {
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension)
        .unwrap_or_default();
    if matches!(extension, "yml" | "yaml")
        && path.parent().is_some_and(|parent| {
            parent
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("workflows"))
                && parent
                    .parent()
                    .and_then(Path::file_name)
                    .is_some_and(|name| name.eq_ignore_ascii_case(".github"))
        })
    {
        return Some(ContextualIcon::Workflow);
    }
    if name.starts_with("dockerfile.")
        || name.starts_with("containerfile.")
        || matches!(extension, "yml" | "yaml")
            && (name.starts_with("docker-compose.") || name.starts_with("compose."))
    {
        return Some(ContextualIcon::Docker);
    }
    if name.starts_with(".env.") {
        return Some(ContextualIcon::Env);
    }
    None
}

fn atom_icon_name(path: &Path, light: bool) -> &'static str {
    let theme = atom_material_icons::theme();
    let variant = usize::from(light);
    let qualified = qualified_name(path);
    if let Some(icon) = path_suffixes(&qualified).find_map(|name| theme.file_names.get(name)) {
        return &icon[variant];
    }
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    if let Some(icon) = contextual_icon(&name, path) {
        return match icon {
            ContextualIcon::Workflow => "githubActions",
            ContextualIcon::Docker => "docker",
            ContextualIcon::Env => "envs",
        };
    }
    let parent = path
        .parent()
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().to_lowercase());
    for suffix in extension_suffixes(&name) {
        if let Some(icon) = parent
            .as_ref()
            .and_then(|parent| theme.extensions.get(&format!("{parent}/{suffix}")))
            .or_else(|| theme.extensions.get(suffix))
        {
            return &icon[variant];
        }
    }
    theme.default_file()
}

fn image(path: String) -> Img {
    img(SharedString::from(path)).size(px(16.)).flex_shrink_0()
}

fn atom_image(name: &str) -> Img {
    image(format!("{}{name}.svg", atom_material_icons::PREFIX))
}

pub fn file_icon(path: &Path, cx: &App) -> Img {
    let light = !cx.theme().is_dark();
    match file_icon_theme::active(cx) {
        FileIconTheme::AtomMaterial => atom_image(atom_icon_name(path, light)),
        FileIconTheme::Material => image(format!("file-icons/{}.png", icon_name(path, light))),
        FileIconTheme::Imported(_) => file_icon_theme::image(path, None, light, cx).map_or_else(
            || atom_image(atom_icon_name(path, light)),
            |image| img(image).size(px(16.)).flex_shrink_0(),
        ),
    }
}

pub fn folder_icon(path: &Path, expanded: bool, cx: &App) -> Option<Img> {
    if file_icon_theme::active(cx) == &FileIconTheme::Material {
        return None;
    }
    let light = !cx.theme().is_dark();
    if let Some(image) = file_icon_theme::image(path, Some(expanded), light, cx) {
        return Some(img(image).size(px(16.)).flex_shrink_0());
    }
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    Some(atom_image(
        atom_material_icons::theme().folder_icon(&name, expanded, light),
    ))
}

#[cfg(test)]
mod tests {
    use super::{associations, atom_icon_name, atom_material_icons, icon_name};
    use std::path::Path;

    #[test]
    fn atom_icons_resolve_common_formats_and_context() {
        for (path, icon) in [
            ("Cargo.toml", "cargo"),
            ("data.JSON5", "json5"),
            ("reports/表格.XLSM", "excel"),
            ("documents/pages.pages", "word"),
            ("project/.github/workflows/release.yml", "githubActions"),
            ("project/Dockerfile.build", "docker"),
            ("project/.env.production", "envs"),
            ("project/test/main.java", "testjavafiles"),
            ("filename.unknown-superfile-format", "file"),
        ] {
            assert_eq!(atom_icon_name(Path::new(path), false), icon, "{path}");
        }
        assert_eq!(atom_icon_name(Path::new("readme.md"), true), "readme_dark");
        let theme = atom_material_icons::theme();
        assert_eq!(theme.folder_icon("src", false, false), "folder-src");
        assert_eq!(theme.folder_icon("src", true, false), "folder-src-open");
        assert_eq!(
            theme.folder_icon("unknown-superfile-folder", true, false),
            "folder-folder-open"
        );
    }

    #[test]
    fn declared_filename_and_path_associations_resolve_in_both_themes() {
        for &(name, dark, light) in associations::FILE_NAMES
            .iter()
            .chain(associations::PATH_NAMES)
        {
            for (is_light, expected) in [(false, dark), (true, light)] {
                for path in [
                    name.to_owned(),
                    name.to_uppercase(),
                    format!("/project/{name}"),
                ] {
                    assert_eq!(icon_name(Path::new(&path), is_light), expected, "{path}");
                }
            }
        }
    }

    #[test]
    fn declared_compound_extensions_resolve_without_losing_their_specific_icon() {
        for &(extension, dark, light) in associations::EXTENSIONS {
            for (is_light, expected) in [(false, dark), (true, light)] {
                for extension in [extension.to_owned(), extension.to_uppercase()] {
                    let path = format!("superfile-association-audit.{extension}");
                    assert_eq!(icon_name(Path::new(&path), is_light), expected, "{path}");
                }
            }
        }
    }
}
