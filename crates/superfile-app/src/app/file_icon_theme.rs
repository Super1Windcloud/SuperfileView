use gpui_kit::{App, Global, PromptLevel, Task};
use superfile_services::{
    locale::tr,
    preferences::{self, FileIconTheme},
};

struct Selection {
    theme: FileIconTheme,
    write: Option<Task<()>>,
}
impl Global for Selection {}

pub(super) fn init(theme: FileIconTheme, cx: &mut App) {
    cx.set_global(Selection { theme, write: None });
}

pub(crate) fn active(cx: &App) -> FileIconTheme {
    cx.try_global::<Selection>()
        .map_or_else(FileIconTheme::default, |selection| selection.theme)
}

pub(crate) fn select(theme: FileIconTheme, cx: &mut App) {
    if theme == active(cx) {
        return;
    }
    if !cx.has_global::<Selection>() {
        init(FileIconTheme::default(), cx);
    }
    let selection = cx.global_mut::<Selection>();
    selection.theme = theme;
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
            log::error!("Cannot remember file icon theme: {error:#}");
            cx.update(|cx| {
                if let Some(handle) = cx.active_window() {
                    let _ = handle.update(cx, |_, window, cx| {
                        drop(window.prompt(
                            PromptLevel::Warning,
                            &tr("Cannot remember file icon theme"),
                            Some(&format!("{error:#}")),
                            &[tr("OK").as_str()],
                            cx,
                        ));
                    });
                }
            });
        }
    });
    cx.global_mut::<Selection>().write = Some(write);
    cx.refresh_windows();
}

pub(super) fn take_write(cx: &mut App) -> Option<Task<()>> {
    if !cx.has_global::<Selection>() {
        return None;
    }
    cx.global_mut::<Selection>().write.take()
}
