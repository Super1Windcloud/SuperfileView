use serde::Deserialize;
use std::{collections::BTreeMap, sync::LazyLock};

const IMAGES: &[u8] = include_bytes!("../../../../assets/atom-material-icons/icons.svgpack");
pub(super) const LICENSE: &[u8] = include_bytes!("../../../../assets/atom-material-icons/LICENSE");
pub(crate) const PREFIX: &str = "atom-material-icons/";

#[derive(Deserialize)]
pub(crate) struct Theme {
    assets: BTreeMap<String, (usize, usize)>,
    file: String,
    folder: String,
    expanded_folder: String,
    pub(crate) file_names: BTreeMap<String, [String; 2]>,
    pub(crate) extensions: BTreeMap<String, [String; 2]>,
    folders: BTreeMap<String, [String; 2]>,
    expanded_folders: BTreeMap<String, [String; 2]>,
}

pub(crate) fn theme() -> &'static Theme {
    static THEME: LazyLock<Theme> = LazyLock::new(|| {
        serde_json::from_str(include_str!(
            "../../../../assets/atom-material-icons/manifest.json"
        ))
        .expect("invalid bundled Atom Material icon manifest")
    });
    &THEME
}

impl Theme {
    pub(crate) fn default_file(&self) -> &str {
        &self.file
    }

    pub(crate) fn folder_icon(&self, name: &str, expanded: bool, light: bool) -> &str {
        let (folders, fallback) = if expanded {
            (&self.expanded_folders, &self.expanded_folder)
        } else {
            (&self.folders, &self.folder)
        };
        folders
            .get(name)
            .map_or(fallback, |pair| &pair[usize::from(light)])
    }

    pub(super) fn svg(&self, name: &str) -> Option<&'static [u8]> {
        let &(offset, length) = self.assets.get(name)?;
        IMAGES.get(offset..offset.checked_add(length)?)
    }

    pub(super) fn asset_names(&self) -> impl Iterator<Item = &str> {
        self.assets.keys().map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::SvgRenderer;
    use std::sync::Arc;

    #[test]
    fn all_associations_reference_embedded_svgs() {
        let theme = theme();
        let mut next_offset = 0;
        for (name, &(offset, length)) in &theme.assets {
            assert_eq!(offset, next_offset, "{name}");
            let svg = theme.svg(name).unwrap();
            let svg = std::str::from_utf8(svg).unwrap();
            assert!(
                svg.contains("<svg") && svg.contains("width=\"24\" height=\"24\""),
                "{name}"
            );
            next_offset += length;
        }
        assert_eq!(next_offset, IMAGES.len());
        let icons = [
            theme.file.as_str(),
            theme.folder.as_str(),
            theme.expanded_folder.as_str(),
            "githubActions",
            "docker",
            "envs",
        ];
        for icon in icons.into_iter().chain(
            [
                &theme.file_names,
                &theme.extensions,
                &theme.folders,
                &theme.expanded_folders,
            ]
            .into_iter()
            .flat_map(|map| map.values().flatten().map(String::as_str)),
        ) {
            assert!(theme.svg(icon).is_some(), "{icon}");
        }
    }

    #[test]
    fn embedded_atom_icons_rasterize_with_visible_pixels() {
        let renderer = SvgRenderer::new(Arc::new(super::super::assets::Assets));
        for name in [
            "rust",
            "json5",
            "excel",
            "file",
            "folder-src",
            "folder-src-open",
        ] {
            let image = renderer
                .render_single_frame(theme().svg(name).unwrap(), 1.)
                .unwrap_or_else(|error| panic!("Cannot rasterize {name}: {error}"));
            let size = image.size(0);
            assert_eq!(size.width, 48.into(), "{name}");
            assert_eq!(size.height, 48.into(), "{name}");
            let (pixels, _) = image.as_bytes(0).unwrap().as_chunks::<4>();
            assert!(pixels.iter().any(|pixel| pixel[3] != 0), "{name}");
        }
    }
}
