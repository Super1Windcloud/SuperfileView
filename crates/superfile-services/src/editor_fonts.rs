use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use skrifa::{FontRef, MetadataProvider, string::StringId};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

const MAX_FONT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_LIBRARY_BYTES: u64 = 64 * 1024 * 1024;
const MAX_FILES: usize = 64;

pub struct FontFile {
    bytes: Vec<u8>,
    families: Vec<String>,
    id: String,
}

impl FontFile {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn families(&self) -> &[String] {
        &self.families
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn read(path: &Path) -> Result<Self> {
        ensure!(
            path.extension().is_some_and(|suffix| {
                suffix.eq_ignore_ascii_case("ttf") || suffix.eq_ignore_ascii_case("otf")
            }),
            "Choose a TrueType (.ttf) or OpenType (.otf) font"
        );
        Self::read_font(path)
    }

    fn read_font(path: &Path) -> Result<Self> {
        ensure!(
            fs::metadata(path)?.is_file(),
            "The font must be a regular file"
        );
        let input = File::open(path)?;
        let metadata = input.metadata()?;
        ensure!(metadata.is_file(), "The font must be a regular file");
        ensure!(metadata.len() <= MAX_FONT_BYTES, "The font exceeds 16 MiB");
        let mut bytes = Vec::new();
        input.take(MAX_FONT_BYTES + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_FONT_BYTES,
            "The font exceeds 16 MiB"
        );
        let font = FontRef::new(&bytes).context("The file is not a supported OpenType font")?;
        ensure!(
            font.outline_glyphs().iter().next().is_some(),
            "The font contains no outline glyphs"
        );
        let mut families = Vec::new();
        for name_id in [
            StringId::TYPOGRAPHIC_FAMILY_NAME,
            StringId::FAMILY_NAME,
            StringId::WWS_FAMILY_NAME,
        ] {
            let strings = font.localized_strings(name_id);
            for name in strings
                .clone()
                .english_or_first()
                .into_iter()
                .chain(strings)
            {
                let name = name.to_string();
                let name = name.trim();
                if !name.is_empty()
                    && name.len() <= 256
                    && !name.chars().any(char::is_control)
                    && !families
                        .iter()
                        .any(|value: &String| value.eq_ignore_ascii_case(name))
                {
                    families.push(name.to_owned());
                }
            }
        }
        ensure!(!families.is_empty(), "The font has no family name");
        let id = format!("{:x}", Sha256::digest(&bytes));
        Ok(Self {
            bytes,
            families,
            id,
        })
    }

    pub fn stage_save(&self) -> Result<PendingFont<'_>> {
        self.stage_in(&directory()?)
    }

    fn stage_in(&self, directory: &Path) -> Result<PendingFont<'_>> {
        fs::create_dir_all(directory)?;
        let path = directory.join(format!("{}.font", self.id));
        if path.try_exists()? {
            ensure!(
                Self::read_font(&path)?.id == self.id,
                "Stored font does not match its checksum"
            );
            return Ok(PendingFont {
                id: &self.id,
                file: None,
            });
        }
        let files = stored_files(directory)?;
        let total = files
            .iter()
            .fold(self.bytes.len() as u64, |total, (_, size)| {
                total.saturating_add(*size)
            });
        ensure!(
            files.len() < MAX_FILES && total <= MAX_LIBRARY_BYTES,
            "The imported font library is full"
        );
        let mut temp = tempfile::NamedTempFile::new_in(directory)?;
        temp.write_all(&self.bytes)?;
        temp.as_file().sync_all()?;
        Ok(PendingFont {
            id: &self.id,
            file: Some((temp, path)),
        })
    }
}

pub struct PendingFont<'a> {
    id: &'a str,
    file: Option<(tempfile::NamedTempFile, PathBuf)>,
}

impl PendingFont<'_> {
    pub fn publish(self) -> Result<()> {
        let Some((file, path)) = self.file else {
            return Ok(());
        };
        match file.persist_noclobber(&path) {
            Ok(_) => Ok(()),
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                ensure!(
                    FontFile::read_font(&path)?.id == self.id,
                    "Stored font does not match its checksum"
                );
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }
}

fn directory() -> Result<PathBuf> {
    Ok(crate::platform::data_directory()?.join("fonts"))
}

fn stored_files(directory: &Path) -> Result<Vec<(PathBuf, u64)>> {
    let items = match fs::read_dir(directory) {
        Ok(items) => items,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut files = Vec::new();
    for item in items {
        let item = item?;
        let path = item.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "font")
            && path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| {
                    stem.len() == 64 && stem.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
            && item.file_type()?.is_file()
        {
            files.push((path, item.metadata()?.len()));
            if files.len() > MAX_FILES {
                break;
            }
        }
    }
    files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

pub fn load() -> Result<Vec<FontFile>> {
    load_from(&directory()?)
}

fn load_from(directory: &Path) -> Result<Vec<FontFile>> {
    let mut fonts = Vec::new();
    let mut loaded_bytes = 0;
    for (path, len) in stored_files(directory)? {
        if fonts.len() == MAX_FILES {
            break;
        }
        if len > MAX_FONT_BYTES || loaded_bytes + len > MAX_LIBRARY_BYTES {
            continue;
        }
        match FontFile::read_font(&path) {
            Ok(font)
                if path
                    .file_stem()
                    .is_some_and(|stem| stem == font.id.as_str()) =>
            {
                let total = loaded_bytes + font.bytes.len() as u64;
                if total <= MAX_LIBRARY_BYTES {
                    loaded_bytes = total;
                    fonts.push(font);
                }
            }
            Ok(_) => log::warn!(
                "Ignored imported font with incorrect checksum: {}",
                path.display()
            ),
            Err(error) => log::warn!("Cannot load imported font {}: {error:#}", path.display()),
        }
    }
    Ok(fonts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fonts_reopen_from_private_copies_and_are_deduplicated() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("local.TTF");
        fs::write(
            &source,
            include_bytes!("../../../assets/reader-contracts/triangle.ttf"),
        )
        .unwrap();
        let font = FontFile::read(&source).unwrap();
        let library = directory.path().join("fonts");
        let pending = font.stage_in(&library).unwrap();
        assert!(load_from(&library).unwrap().is_empty());
        drop(pending);
        assert_eq!(fs::read_dir(&library).unwrap().count(), 0);
        font.stage_in(&library).unwrap().publish().unwrap();
        font.stage_in(&library).unwrap().publish().unwrap();
        fs::remove_file(source).unwrap();
        let reopened = load_from(&library).unwrap();
        assert_eq!(reopened.len(), 1);
        assert_eq!(reopened[0].id(), font.id());
        assert_eq!(reopened[0].families(), font.families());
        assert_eq!(reopened[0].bytes(), font.bytes());
    }

    #[test]
    fn invalid_font_bytes_are_rejected() {
        let file = tempfile::Builder::new().suffix(".otf").tempfile().unwrap();
        fs::write(file.path(), b"not a font").unwrap();
        assert!(FontFile::read(file.path()).is_err());
    }
}
