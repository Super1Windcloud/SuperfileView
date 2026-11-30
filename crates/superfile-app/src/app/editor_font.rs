use anyhow::{Context as _, Result};
use gpui_kit::{component::ActiveTheme, *};
use std::{borrow::Cow, collections::HashSet, rc::Rc, sync::Arc};
use superfile_services::{editor_fonts::FontFile, locale::tr, preferences};

pub(crate) const PREFERRED: [&str; 3] = ["JetBrains Mono", "Cascadia Mono", "Fira Code"];

struct EditorFonts {
    system: Arc<[String]>,
    choices: Rc<[SharedString]>,
    registered: HashSet<String>,
    selection: Option<SharedString>,
    import: Option<Task<()>>,
    write: Option<Task<()>>,
}
impl Global for EditorFonts {}

pub(super) fn init(selection: Option<String>, fonts: Vec<FontFile>, cx: &mut App) {
    let text_system = cx.text_system();
    let system: Arc<[String]> = text_system.all_font_names().into();
    let mut registered = HashSet::new();
    for font in &fonts {
        match register(font, &system, &registered, text_system) {
            Ok(()) => {
                registered.insert(font.id().to_owned());
            }
            Err(error) => log::warn!("Cannot register imported editor font: {error:#}"),
        }
    }
    let choices = if fonts.is_empty() {
        sorted_choices(system.to_vec())
    } else {
        sorted_choices(text_system.all_font_names())
    };
    let selection = selection.and_then(|wanted| {
        choices
            .iter()
            .find(|name| name.eq_ignore_ascii_case(&wanted))
            .cloned()
    });
    cx.set_global(EditorFonts {
        system,
        choices,
        registered,
        selection,
        import: None,
        write: None,
    });
}

fn matching_name<'a>(names: &'a [String], aliases: &[String]) -> Option<&'a str> {
    aliases.iter().find_map(|alias| {
        names
            .iter()
            .find(|name| name.eq_ignore_ascii_case(alias))
            .map(String::as_str)
    })
}

fn register(
    font: &FontFile,
    system: &[String],
    registered: &HashSet<String>,
    text_system: &TextSystem,
) -> Result<()> {
    if matching_name(system, font.families()).is_none() && !registered.contains(font.id()) {
        text_system.add_fonts(vec![Cow::Owned(font.bytes().to_vec())])?;
    }
    Ok(())
}

fn sorted_choices(mut names: Vec<String>) -> Rc<[SharedString]> {
    names.retain(|name| {
        !name.trim().is_empty() && !name.starts_with('.') && !name.chars().any(char::is_control)
    });
    names.sort_unstable_by_key(|name| {
        let rank = PREFERRED
            .iter()
            .position(|favorite| name.eq_ignore_ascii_case(favorite));
        (rank.unwrap_or(PREFERRED.len()), name.to_lowercase())
    });
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names.into_iter().map(SharedString::from).collect()
}

pub(crate) fn choices(cx: &App) -> Rc<[SharedString]> {
    cx.try_global::<EditorFonts>()
        .map_or_else(Rc::default, |fonts| fonts.choices.clone())
}

pub(crate) fn selected(cx: &App) -> Option<&SharedString> {
    cx.try_global::<EditorFonts>()?.selection.as_ref()
}

pub(crate) fn family(cx: &App) -> SharedString {
    selected(cx)
        .cloned()
        .unwrap_or_else(|| cx.theme().mono_font_family.clone())
}

pub(crate) fn select(selection: Option<SharedString>, cx: &mut App) {
    let Some(fonts) = cx.try_global::<EditorFonts>() else {
        return;
    };
    if selection == fonts.selection
        || selection
            .as_ref()
            .is_some_and(|name| !fonts.choices.contains(name))
    {
        return;
    }
    let fonts = cx.global_mut::<EditorFonts>();
    fonts.selection = selection.clone();
    let previous = fonts.write.take();
    let write = cx.spawn(async move |cx| {
        if let Some(previous) = previous {
            previous.await;
        }
        if let Err(error) = cx
            .background_executor()
            .spawn(async move { preferences::save_editor_font_family(selection.as_deref()) })
            .await
        {
            log::error!("Cannot remember editor font: {error:#}");
            cx.update(|cx| show_error("Cannot remember editor font", error, cx));
        }
    });
    cx.global_mut::<EditorFonts>().write = Some(write);
    cx.refresh_windows();
}

pub(crate) fn importing(cx: &App) -> bool {
    cx.try_global::<EditorFonts>()
        .is_some_and(|fonts| fonts.import.is_some())
}

pub(crate) fn import(cx: &mut App) {
    if importing(cx) || super::updates::busy(cx) {
        return;
    }
    let Some(fonts) = cx.try_global::<EditorFonts>() else {
        return;
    };
    let system = fonts.system.clone();
    let registered = fonts.registered.clone();
    let text_system = cx.text_system().clone();
    let selection = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some(tr("Import Font…").into()),
    });
    let task = cx.spawn(async move |cx| {
        let result = async {
            let paths = selection.await.context("Cannot open font picker")??;
            let Some(path) = paths.and_then(|paths| paths.into_iter().next()) else {
                return Ok(None);
            };
            cx.background_executor()
                .spawn(async move {
                    let font = FontFile::read(&path)?;
                    let pending = font.stage_save()?;
                    register(&font, &system, &registered, &text_system)?;
                    let names = text_system.all_font_names();
                    let name = matching_name(&system, font.families())
                        .or_else(|| matching_name(&names, font.families()))
                        .context("The platform could not register this font family")?
                        .to_owned();
                    pending.publish()?;
                    Ok(Some((name, font.id().to_owned())))
                })
                .await
        }
        .await;
        cx.update(move |cx| {
            cx.global_mut::<EditorFonts>().import = None;
            match result {
                Ok(Some((name, id))) => {
                    let fonts = cx.global_mut::<EditorFonts>();
                    fonts.registered.insert(id);
                    if !fonts
                        .choices
                        .iter()
                        .any(|choice| choice.eq_ignore_ascii_case(&name))
                    {
                        let mut names = fonts
                            .choices
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>();
                        names.push(name.clone());
                        fonts.choices = sorted_choices(names);
                    }
                    let name = fonts
                        .choices
                        .iter()
                        .find(|choice| choice.eq_ignore_ascii_case(&name))
                        .cloned();
                    if let Some(name) = name {
                        select(Some(name), cx);
                    }
                }
                Ok(None) => {}
                Err(error) => show_error("Cannot import font", error, cx),
            }
            cx.refresh_windows();
        });
    });
    cx.global_mut::<EditorFonts>().import = Some(task);
    cx.refresh_windows();
}

fn show_error(title: &str, error: anyhow::Error, cx: &mut App) {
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
    cx.global_mut::<EditorFonts>().write.take()
}

#[cfg(test)]
mod tests {
    use super::sorted_choices;
    use gpui_kit::SharedString;

    #[test]
    fn preferred_system_families_are_ordered_and_deduplicated() {
        let names = sorted_choices(
            [
                ".Hidden",
                "Zed",
                "Fira Code",
                "Cascadia Mono",
                "JetBrains Mono",
                "Fira Code",
            ]
            .map(str::to_owned)
            .to_vec(),
        );
        let names = names.iter().map(SharedString::as_ref).collect::<Vec<_>>();
        assert_eq!(
            names,
            ["JetBrains Mono", "Cascadia Mono", "Fira Code", "Zed"]
        );
    }
}
