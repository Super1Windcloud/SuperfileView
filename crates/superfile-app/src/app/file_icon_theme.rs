use anyhow::Context as _;
use gpui_kit::{App, Global, Image, ImageFormat, PathPromptOptions, PromptLevel, Task};
use std::{collections::BTreeMap, path::Path, sync::Arc};
use superfile_services::{
    file_icon_themes,
    locale::tr,
    preferences::{self, FileIconTheme},
};

struct Selection {
    theme: FileIconTheme,
    imported: BTreeMap<String, ImportedTheme>,
    importing: Option<Task<()>>,
    write: Option<Task<()>>,
}
impl Global for Selection {}

struct ImportedTheme {
    theme: file_icon_themes::Theme,
    images: BTreeMap<String, Arc<Image>>,
}

impl ImportedTheme {
    fn new(mut theme: file_icon_themes::Theme) -> Self {
        let images = std::mem::take(&mut theme.png)
            .into_iter()
            .map(|(key, bytes)| (key, Arc::new(Image::from_bytes(ImageFormat::Png, bytes))))
            .collect();
        Self { theme, images }
    }
}

pub(super) fn init(mut theme: FileIconTheme, packages: Vec<file_icon_themes::Theme>, cx: &mut App) {
    let imported: BTreeMap<_, _> = packages
        .into_iter()
        .map(|theme| (theme.id.clone(), ImportedTheme::new(theme)))
        .collect();
    if let FileIconTheme::Imported(id) = &theme
        && !imported.contains_key(id)
    {
        theme = FileIconTheme::default();
    }
    cx.set_global(Selection {
        theme,
        imported,
        importing: None,
        write: None,
    });
}

pub(crate) fn active(cx: &App) -> &FileIconTheme {
    cx.try_global::<Selection>()
        .map_or(&FileIconTheme::AtomMaterial, |selection| &selection.theme)
}

pub(crate) fn choices(cx: &App) -> Vec<(FileIconTheme, String)> {
    let mut imported: Vec<_> = cx
        .try_global::<Selection>()
        .into_iter()
        .flat_map(|state| &state.imported)
        .map(|(id, theme)| {
            (
                FileIconTheme::Imported(id.clone()),
                tr("{theme} (Imported)").replace("{theme}", &theme.theme.name),
            )
        })
        .collect();
    imported.sort_by_cached_key(|(_, name)| name.to_lowercase());
    let mut choices = vec![
        (FileIconTheme::AtomMaterial, tr("Atom Material Icons")),
        (FileIconTheme::Material, tr("Material Icon Theme")),
    ];
    choices.append(&mut imported);
    choices
}

pub(crate) fn image(
    path: &Path,
    folder: Option<bool>,
    light: bool,
    cx: &App,
) -> Option<Arc<Image>> {
    let selection = cx.try_global::<Selection>()?;
    let FileIconTheme::Imported(id) = &selection.theme else {
        return None;
    };
    let imported = selection.imported.get(id)?;
    let icon = match folder {
        Some(open) => imported.theme.folder(path, open, light),
        None => imported.theme.file(path, light),
    }?;
    imported.images.get(icon).cloned()
}

pub(crate) fn importing(cx: &App) -> bool {
    cx.try_global::<Selection>()
        .is_some_and(|state| state.importing.is_some())
}

pub(crate) fn import(cx: &mut App) {
    if importing(cx) || super::updates::busy(cx) {
        return;
    }
    if !cx.has_global::<Selection>() {
        init(FileIconTheme::default(), Vec::new(), cx);
    }
    let selection = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some(tr("Import File Icon Theme…").into()),
    });
    let task = cx.spawn(async move |cx| {
        let result = async {
            let paths = selection.await.context("Cannot open icon theme picker")??;
            let Some(path) = paths.and_then(|paths| paths.into_iter().next()) else {
                return Ok(Vec::new());
            };
            cx.background_executor()
                .spawn(async move { file_icon_themes::import(&path) })
                .await
        }
        .await;
        cx.update(|cx| {
            cx.global_mut::<Selection>().importing = None;
            match result {
                Ok(packages) if !packages.is_empty() => {
                    let id = packages[0].id.clone();
                    cx.global_mut::<Selection>().imported.extend(
                        packages
                            .into_iter()
                            .map(|theme| (theme.id.clone(), ImportedTheme::new(theme))),
                    );
                    select(FileIconTheme::Imported(id), cx);
                }
                Ok(_) => {}
                Err(error) => show_error("Cannot import file icon theme", error, cx),
            }
            cx.refresh_windows();
        });
    });
    cx.global_mut::<Selection>().importing = Some(task);
    cx.refresh_windows();
}

pub(crate) fn select(theme: FileIconTheme, cx: &mut App) {
    if &theme == active(cx) {
        return;
    }
    if !cx.has_global::<Selection>() {
        init(FileIconTheme::default(), Vec::new(), cx);
    }
    let selection = cx.global_mut::<Selection>();
    selection.theme = theme.clone();
    let previous = selection.write.take();
    let write = cx.spawn(async move |cx| {
        if let Some(previous) = previous {
            previous.await;
        }
        let result = cx
            .background_executor()
            .spawn(async move { preferences::save_file_icon_theme(theme) })
            .await;
        if let Err(error) = result {
            cx.update(|cx| show_error("Cannot remember file icon theme", error, cx));
        }
    });
    cx.global_mut::<Selection>().write = Some(write);
    cx.refresh_windows();
}

fn show_error(title: &str, error: anyhow::Error, cx: &mut App) {
    log::warn!("{title}: {error:#}");
    if let Some(handle) = cx.active_window() {
        let _ = handle.update(cx, |_, window, cx| {
            drop(crate::views::prompt::open(
                window,
                PromptLevel::Warning,
                &tr(title),
                Some(&format!("{error:#}")),
                &[tr("OK").as_str()],
                cx,
            ));
        });
    }
}

pub(super) fn take_write(cx: &mut App) -> Option<Task<()>> {
    if !cx.has_global::<Selection>() {
        return None;
    }
    cx.global_mut::<Selection>().write.take()
}
