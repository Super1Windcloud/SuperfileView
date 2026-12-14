//! Imports the data portion of VS Code file icon themes into self-contained packages.
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
};

const MANIFEST_LIMIT: u64 = 2 * 1024 * 1024;
const SOURCE_LIMIT: u64 = 32 * 1024 * 1024;
const IMAGE_LIMIT: u64 = 512 * 1024;
const PACKAGE_LIMIT: u64 = 16 * 1024 * 1024;
const LIBRARY_LIMIT: u64 = 48 * 1024 * 1024;
const MAX_THEMES: usize = 16;
const MAX_ICONS: usize = 4096;
const EDGE: u32 = 48;

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Associations {
    file: Option<String>,
    folder: Option<String>,
    folder_expanded: Option<String>,
    file_names: BTreeMap<String, String>,
    file_extensions: BTreeMap<String, String>,
    folder_names: BTreeMap<String, String>,
    folder_names_expanded: BTreeMap<String, String>,
    language_ids: BTreeMap<String, String>,
}

impl Associations {
    fn overlay(mut self, other: Self) -> Self {
        self.file = other.file.or(self.file);
        self.folder = other.folder.or(self.folder);
        self.folder_expanded = other.folder_expanded.or(self.folder_expanded);
        self.file_names.extend(other.file_names);
        self.file_extensions.extend(other.file_extensions);
        self.folder_names.extend(other.folder_names);
        self.folder_names_expanded
            .extend(other.folder_names_expanded);
        self.language_ids.extend(other.language_ids);
        self
    }

    fn normalize(&mut self) {
        for map in [
            &mut self.file_names,
            &mut self.file_extensions,
            &mut self.folder_names,
            &mut self.folder_names_expanded,
            &mut self.language_ids,
        ] {
            *map = std::mem::take(map)
                .into_iter()
                .map(|(key, value)| (key.to_lowercase(), value))
                .collect();
        }
    }

    fn retain_icons(&mut self, png: &BTreeMap<String, String>) {
        for icon in [&mut self.file, &mut self.folder, &mut self.folder_expanded] {
            if icon.as_ref().is_some_and(|id| !png.contains_key(id)) {
                *icon = None;
            }
        }
        for map in [
            &mut self.file_names,
            &mut self.file_extensions,
            &mut self.folder_names,
            &mut self.folder_names_expanded,
            &mut self.language_ids,
        ] {
            map.retain(|_, value| png.contains_key(value));
        }
    }

    fn used(&self) -> impl Iterator<Item = &String> {
        [&self.file, &self.folder, &self.folder_expanded]
            .into_iter()
            .flatten()
            .chain(
                [
                    &self.file_names,
                    &self.file_extensions,
                    &self.folder_names,
                    &self.folder_names_expanded,
                    &self.language_ids,
                ]
                .into_iter()
                .flat_map(BTreeMap::values),
            )
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    name: Option<String>,
    icon_definitions: BTreeMap<String, Definition>,
    #[serde(flatten)]
    base: Associations,
    #[serde(default)]
    light: Associations,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Definition {
    icon_path: Option<String>,
}

#[derive(Deserialize)]
struct Extension {
    contributes: Contribution,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Contribution {
    icon_themes: Vec<ContributionTheme>,
}

#[derive(Deserialize)]
struct ContributionTheme {
    label: String,
    path: String,
}

#[derive(Deserialize, Serialize)]
struct Package {
    name: String,
    variants: [Associations; 2],
    png: BTreeMap<String, String>,
}

pub struct Theme {
    pub id: String,
    pub name: String,
    pub png: BTreeMap<String, Vec<u8>>,
    variants: [Associations; 2],
}

fn lookup<'a>(
    map: &'a BTreeMap<String, String>,
    parent: Option<&str>,
    name: &str,
) -> Option<&'a str> {
    parent
        .and_then(|parent| map.get(&format!("{parent}/{name}")))
        .or_else(|| map.get(name))
        .map(String::as_str)
}

fn filename(path: &Path) -> Option<String> {
    path.file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
}

impl Theme {
    pub fn file(&self, path: &Path, light: bool) -> Option<&str> {
        let theme = &self.variants[usize::from(light)];
        let name = filename(path).unwrap_or_default();
        let parent = path.parent().and_then(filename);
        lookup(&theme.file_names, parent.as_deref(), &name)
            .or_else(|| {
                name.match_indices('.').find_map(|(offset, _)| {
                    lookup(
                        &theme.file_extensions,
                        parent.as_deref(),
                        &name[offset + 1..],
                    )
                })
            })
            .or_else(|| {
                let language = superfile_core::language_for_path(path);
                let language = match language {
                    "plain" => return None,
                    "bash" => "shellscript",
                    _ => language,
                };
                theme.language_ids.get(language).map(String::as_str)
            })
            .or(theme.file.as_deref())
    }

    pub fn folder(&self, path: &Path, expanded: bool, light: bool) -> Option<&str> {
        let theme = &self.variants[usize::from(light)];
        let name = filename(path).unwrap_or_default();
        let parent = path.parent().and_then(filename);
        if expanded
            && let Some(icon) = lookup(&theme.folder_names_expanded, parent.as_deref(), &name)
        {
            return Some(icon);
        }
        lookup(&theme.folder_names, parent.as_deref(), &name)
            .or({
                if expanded {
                    theme.folder_expanded.as_deref()
                } else {
                    None
                }
            })
            .or(theme.folder.as_deref())
    }
}

fn bounded(input: impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    input.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        "Icon theme resource exceeds its size limit"
    );
    Ok(bytes)
}

fn read_regular(path: &Path, limit: u64) -> Result<Vec<u8>> {
    ensure!(
        path.is_file(),
        "Expected a regular theme resource: {}",
        path.display()
    );
    bounded(File::open(path)?, limit)
}

fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    match serde_json::from_slice(bytes) {
        Ok(value) => Ok(value),
        Err(_) => Ok(json5::from_str(std::str::from_utf8(bytes)?)?),
    }
}

// Use a platform-independent path vocabulary for both local and archive sources.
fn resolve(parent: &str, relative: &str) -> Result<String> {
    ensure!(
        !relative.starts_with('/') && !relative.contains(['\\', ':', '\0']),
        "Theme resource must use a relative path: {relative}"
    );
    let mut parts: Vec<_> = parent.split('/').filter(|part| !part.is_empty()).collect();
    for part in relative.split('/') {
        match part {
            "" | "." => {}
            ".." => ensure!(
                parts.pop().is_some(),
                "Theme resource escapes the theme directory"
            ),
            _ => parts.push(part),
        }
    }
    ensure!(!parts.is_empty(), "Missing theme resource path");
    Ok(parts.join("/"))
}

enum Source {
    Directory(PathBuf),
    Archive(Box<zip::ZipArchive<Cursor<Vec<u8>>>>),
}

impl Source {
    fn read(&mut self, name: &str, limit: u64) -> Result<Option<Vec<u8>>> {
        match self {
            Self::Directory(root) => {
                let path = match root.join(name).canonicalize() {
                    Ok(path) => path,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                    Err(error) => return Err(error.into()),
                };
                ensure!(
                    path.starts_with(&*root),
                    "Theme resource escapes the theme directory"
                );
                Ok(Some(read_regular(&path, limit)?))
            }
            Self::Archive(archive) => match archive.by_name(&format!("extension/{name}")) {
                Ok(file) => {
                    ensure!(
                        file.is_file() && file.size() <= limit,
                        "Invalid icon resource in VSIX"
                    );
                    Ok(Some(bounded(file, limit)?))
                }
                Err(zip::result::ZipError::FileNotFound) => Ok(None),
                Err(error) => Err(error.into()),
            },
        }
    }
}

fn decode_png(bytes: &[u8], edge: u32) -> Result<image::DynamicImage> {
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(edge);
    limits.max_image_height = Some(edge);
    limits.max_alloc = Some(16 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader.decode()?)
}

fn raster(bytes: &[u8], svg: bool) -> Result<Vec<u8>> {
    if !svg {
        let image = decode_png(bytes, 1024)?.thumbnail(EDGE, EDGE);
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png)?;
        return Ok(png.into_inner());
    }
    let mut resolvers = resvg::usvg::Resolvers::default();
    // Inline vector markup is sufficient. Do not read local or embedded image references.
    resolvers.image_href.resolve_string = Box::new(|_, _, _| None);
    resolvers.image_href.resolve_data = Box::new(|_, _, _, _| None);
    let tree = resvg::usvg::Tree::from_data(bytes, &Default::default(), &resolvers)?;
    let size = tree.size();
    let ratio = EDGE as f32 / size.width().max(size.height());
    let mut pixmap = resvg::tiny_skia::Pixmap::new(
        (size.width() * ratio).ceil().clamp(1., EDGE as f32) as u32,
        (size.height() * ratio).ceil().clamp(1., EDGE as f32) as u32,
    )
    .context("Invalid icon size")?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(ratio, ratio),
        &mut pixmap.as_mut(),
    );
    ensure!(
        pixmap.pixels().iter().any(|pixel| pixel.alpha() != 0),
        "Icon contains no visible vector graphics"
    );
    Ok(pixmap.encode_png()?)
}

fn build(
    source: &mut Source,
    theme_path: &str,
    fallback: String,
    source_bytes: &mut u64,
) -> Result<Package> {
    let raw = source
        .read(theme_path, MANIFEST_LIMIT)?
        .context("Cannot find the icon theme manifest")?;
    *source_bytes += raw.len() as u64;
    ensure!(
        *source_bytes <= SOURCE_LIMIT,
        "Icon theme resources exceed their total size limit"
    );
    let mut theme: Manifest = parse(&raw)?;
    let name = theme
        .name
        .take()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(fallback);
    ensure!(
        name.chars().count() <= 120
            && !name.trim().is_empty()
            && !name.chars().any(char::is_control),
        "Invalid icon theme name"
    );
    theme.base.normalize();
    theme.light.normalize();
    let mut variants = [theme.base.clone(), theme.base.overlay(theme.light)];
    let used: BTreeSet<_> = variants
        .iter()
        .flat_map(Associations::used)
        .cloned()
        .collect();
    ensure!(
        used.len() <= MAX_ICONS && theme.icon_definitions.len() <= MAX_ICONS,
        "Too many icon definitions"
    );
    let parent = theme_path.rsplit_once('/').map_or("", |(parent, _)| parent);
    let mut images = BTreeMap::<String, Option<String>>::new();
    let mut png = BTreeMap::new();
    let mut output_bytes = 0;
    for id in used {
        let Some(path) = theme
            .icon_definitions
            .get(&id)
            .and_then(|definition| definition.icon_path.as_deref())
        else {
            continue;
        };
        let path = resolve(parent, path)?;
        let extension = path
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase());
        if !matches!(extension.as_deref(), Some("png" | "svg")) {
            continue;
        }
        if !images.contains_key(&path) {
            let image = if let Some(bytes) = source.read(&path, IMAGE_LIMIT)? {
                *source_bytes += bytes.len() as u64;
                ensure!(
                    *source_bytes <= SOURCE_LIMIT,
                    "Icon theme assets exceed their total size limit"
                );
                match raster(&bytes, extension.as_deref() == Some("svg")) {
                    Ok(png) => Some(STANDARD.encode(png)),
                    Err(error) => {
                        log::warn!("Ignoring unsupported theme icon {path}: {error:#}");
                        None
                    }
                }
            } else {
                log::warn!("Missing theme icon {path}");
                None
            };
            images.insert(path.clone(), image);
        }
        if let Some(image) = &images[&path] {
            output_bytes += image.len() as u64;
            ensure!(
                output_bytes <= PACKAGE_LIMIT,
                "Prepared icon theme exceeds its size limit"
            );
            png.insert(id, image.clone());
        }
    }
    ensure!(!png.is_empty(), "The theme has no usable SVG or PNG icons");
    for variant in &mut variants {
        variant.retain_icons(&png);
    }
    Ok(Package {
        name,
        variants,
        png,
    })
}

fn read_packages(path: &Path) -> Result<Vec<Package>> {
    let extension = path
        .extension()
        .and_then(|suffix| suffix.to_str())
        .unwrap_or_default();
    let mut source_bytes = 0;
    if extension.eq_ignore_ascii_case("vsix") {
        let raw = read_regular(path, SOURCE_LIMIT)?;
        let raw = if raw.starts_with(b"\x1f\x8b") {
            bounded(flate2::read::GzDecoder::new(raw.as_slice()), SOURCE_LIMIT)?
        } else {
            raw
        };
        let mut source = Source::Archive(Box::new(zip::ZipArchive::new(Cursor::new(raw))?));
        let manifest: Extension = parse(
            &source
                .read("package.json", MANIFEST_LIMIT)?
                .context("Missing VSIX extension manifest")?,
        )?;
        let themes = manifest.contributes.icon_themes;
        ensure!(
            !themes.is_empty() && themes.len() <= MAX_THEMES,
            "Expected a VSIX with file icon themes"
        );
        let mut packages = Vec::new();
        let mut encoded_size = 0;
        for theme in themes {
            let package = build(
                &mut source,
                &resolve("", &theme.path)?,
                theme.label,
                &mut source_bytes,
            )?;
            encoded_size += package
                .png
                .values()
                .map(|bytes| bytes.len() as u64)
                .sum::<u64>();
            ensure!(
                encoded_size <= LIBRARY_LIMIT,
                "Prepared icon themes exceed the library size limit"
            );
            packages.push(package);
        }
        Ok(packages)
    } else {
        ensure!(
            extension.eq_ignore_ascii_case("json") || extension.eq_ignore_ascii_case("jsonc"),
            "Choose a VS Code file icon theme JSON or VSIX"
        );
        let path = path.canonicalize()?;
        let parent = path.parent().context("Missing theme directory")?;
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .context("Invalid manifest filename")?;
        let fallback = path
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or("File Icon Theme");
        Ok(vec![build(
            &mut Source::Directory(parent.to_path_buf()),
            name,
            fallback.to_owned(),
            &mut source_bytes,
        )?])
    }
}

fn directory() -> Result<PathBuf> {
    Ok(crate::themes::package_directory()?.join("file-icons"))
}

fn existing(directory: &Path) -> Result<BTreeMap<String, u64>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(error) => return Err(error.into()),
    };
    let mut packages = BTreeMap::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if let Some(id) = path.file_stem().and_then(|stem| stem.to_str())
            && path.extension().is_some_and(|ext| ext == "json")
            && id.len() == 64
            && id.bytes().all(|byte| byte.is_ascii_hexdigit())
            && entry.file_type()?.is_file()
        {
            packages.insert(id.to_owned(), entry.metadata()?.len());
            ensure!(
                packages.len() <= MAX_THEMES,
                "The icon theme library is full"
            );
        }
    }
    Ok(packages)
}

fn theme_id(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn unpack(package: Package, id: String) -> Result<Theme> {
    let png = package
        .png
        .into_iter()
        .map(|(name, bytes)| {
            let bytes = STANDARD.decode(bytes)?;
            let (width, height) =
                image::ImageReader::with_format(Cursor::new(&bytes), image::ImageFormat::Png)
                    .into_dimensions()?;
            ensure!(
                (1..=EDGE).contains(&width) && (1..=EDGE).contains(&height),
                "Invalid installed icon"
            );
            Ok((name, bytes))
        })
        .collect::<Result<_>>()?;
    Ok(Theme {
        id,
        name: package.name,
        variants: package.variants,
        png,
    })
}

pub fn import(path: &Path) -> Result<Vec<Theme>> {
    install(read_packages(path)?, &directory()?)
}

fn install(packages: Vec<Package>, directory: &Path) -> Result<Vec<Theme>> {
    let mut existing = existing(directory)?;
    let mut prepared = Vec::new();
    for package in packages {
        let bytes = serde_json::to_vec(&package)?;
        ensure!(
            bytes.len() as u64 <= PACKAGE_LIMIT,
            "Prepared icon theme exceeds its size limit"
        );
        let id = theme_id(&bytes);
        existing.insert(id.clone(), bytes.len() as u64);
        prepared.push((unpack(package, id)?, bytes));
    }
    let total = existing
        .values()
        .fold(0_u64, |sum, size| sum.saturating_add(*size));
    ensure!(
        existing.len() <= MAX_THEMES && total <= LIBRARY_LIMIT,
        "The icon theme library is full"
    );
    fs::create_dir_all(directory)?;
    for (theme, bytes) in &prepared {
        let path = directory.join(format!("{}.json", theme.id));
        if !path.try_exists()? {
            let mut file = tempfile::NamedTempFile::new_in(directory)?;
            file.write_all(bytes)?;
            file.as_file().sync_all()?;
            match file.persist_noclobber(&path) {
                Ok(_) => continue,
                Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        ensure!(
            theme_id(&read_regular(&path, PACKAGE_LIMIT)?) == theme.id,
            "Installed icon theme does not match its checksum"
        );
    }
    Ok(prepared.into_iter().map(|(theme, _)| theme).collect())
}

pub fn load() -> Result<Vec<Theme>> {
    load_from(&directory()?)
}

fn load_from(directory: &Path) -> Result<Vec<Theme>> {
    let mut result = Vec::new();
    let mut total = 0;
    for (id, size) in existing(directory)? {
        if size > PACKAGE_LIMIT || total + size > LIBRARY_LIMIT {
            continue;
        }
        let path = directory.join(format!("{id}.json"));
        let packaged = (|| {
            let bytes = read_regular(&path, PACKAGE_LIMIT)?;
            ensure!(
                theme_id(&bytes) == id && total + bytes.len() as u64 <= LIBRARY_LIMIT,
                "Invalid installed icon theme"
            );
            total += bytes.len() as u64;
            unpack(serde_json::from_slice(&bytes)?, id)
        })();
        match packaged {
            Ok(theme) => result.push(theme),
            Err(error) => log::warn!("Cannot load icon theme {}: {error:#}", path.display()),
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="red"/></svg>"#;

    const MANIFEST: &str = r#"{
        // JSONC is common in extension source repositories.
        "name": "Import sample",
        "iconDefinitions": {
            "file": {"iconPath": "./icons/red.svg"},
            "light": {"iconPath": "./icons/light.png"},
            "folder": {"iconPath": "./icons/red.svg"},
            "src-open": {"iconPath": "./icons/light.png"},
        },
        "file": "file",
        "folder": "folder",
        "fileNames": { "Build/config.json": "file" },
        "fileExtensions": { "d.ts": "file", "ts": "light" },
        "folderNamesExpanded": { "src": "src-open" },
        "light": { "file": "light" }
    }"#;

    #[test]
    fn jsonc_theme_resolves_variants_and_reopens_without_source_assets() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        fs::create_dir_all(source.join("icons")).unwrap();
        let file = source.join("icon-theme.jsonc");
        fs::write(&file, MANIFEST).unwrap();
        fs::write(source.join("icons/red.svg"), SVG).unwrap();
        fs::write(source.join("icons/light.png"), raster(SVG, true).unwrap()).unwrap();
        let library = dir.path().join("library");
        let themes = install(read_packages(&file).unwrap(), &library).unwrap();
        let saved = &themes[0];
        assert_eq!(saved.file(Path::new("Awk.D.TS"), false), Some("file"));
        assert_eq!(saved.file(Path::new("Awk.TS"), false), Some("light"));
        assert_eq!(saved.file(Path::new("unknown"), true), Some("light"));
        assert_eq!(
            saved.file(Path::new("Build/CONFIG.JSON"), true),
            Some("file")
        );
        assert_eq!(
            saved.folder(Path::new("Src"), true, false),
            Some("src-open")
        );
        install(read_packages(&file).unwrap(), &library).unwrap();
        drop(themes);
        fs::remove_file(source.join("icons/red.svg")).unwrap();
        let restored = load_from(&library).unwrap();
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].png.len(), 4);
        assert!(restored[0].png["file"].starts_with(b"\x89PNG"));
    }

    #[test]
    fn vsix_reads_manifest_relative_images_without_extracting_an_extension() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.vsix");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        for (name, bytes) in [
            ("extension/package.json", br#"{"contributes":{"iconThemes":[{"label":"Extension sample","path":"./dist/icons.json"}]}}"#.as_slice()),
            ("extension/dist/icons.json", br#"{"iconDefinitions":{"file":{"iconPath":"../icons/red.svg"}},"file":"file"}"#.as_slice()),
            ("extension/icons/red.svg", SVG),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        drop(zip.finish().unwrap());
        let packages = read_packages(&path).unwrap();
        assert_eq!(packages[0].name, "Extension sample");
        assert_eq!(packages[0].png.len(), 1);
    }

    #[test]
    fn resource_paths_cannot_escape_the_theme_root() {
        for path in [
            "../icon.svg",
            "C:/icon.svg",
            "/icon.svg",
            "https://example.com/icon.svg",
            "..\\icon.svg",
        ] {
            assert!(resolve("", path).is_err(), "{path}");
        }
        assert!(resolve("dist", "../../icon.svg").is_err());
    }
}
