use gpui_kit::{App, Global, Pixels, Task, component::Theme, px};
use superfile_services::preferences::{
    DEFAULT_UI_FONT_SIZE, clamp_ui_font_size, save_ui_font_size,
};

struct UiFontSize {
    size: i16,
    reader_base: Pixels,
    save: fn(i16) -> anyhow::Result<()>,
    write: Option<Task<()>>,
}
impl Global for UiFontSize {}

pub(super) fn init(size: i16, cx: &mut App) {
    install(size, save_ui_font_size, cx);
}

fn install(size: i16, save: fn(i16) -> anyhow::Result<()>, cx: &mut App) {
    let size = clamp_ui_font_size(size);
    let reader_base = Theme::global(cx).font_size;
    cx.set_global(UiFontSize {
        size,
        reader_base,
        save,
        write: None,
    });
    Theme::update(cx, |theme| theme.font_size = px(f32::from(size)));
}

pub(crate) fn current(cx: &App) -> i16 {
    cx.try_global::<UiFontSize>()
        .map_or(DEFAULT_UI_FONT_SIZE, |setting| setting.size)
}

pub(super) fn configured(cx: &App) -> Option<Pixels> {
    cx.try_global::<UiFontSize>()
        .map(|setting| px(f32::from(setting.size)))
}

pub(crate) fn reader_base(cx: &App) -> Pixels {
    cx.try_global::<UiFontSize>().map_or_else(
        || Theme::global(cx).font_size,
        |setting| setting.reader_base,
    )
}

pub(crate) fn set_size(size: i16, cx: &mut App) {
    let size = clamp_ui_font_size(size);
    if size == current(cx) || super::updates::busy(cx) || !cx.has_global::<UiFontSize>() {
        return;
    }
    let setting = cx.global_mut::<UiFontSize>();
    setting.size = size;
    let save = setting.save;
    let previous = setting.write.take();
    let write = cx.spawn(async move |cx| {
        if let Some(previous) = previous {
            previous.await;
        }
        if cx.read_global::<UiFontSize, _>(|setting, _| setting.size) != size {
            return;
        }
        if let Err(error) = cx
            .background_executor()
            .spawn(async move { save(size) })
            .await
        {
            log::error!("Cannot remember interface font size: {error:#}");
        }
    });
    cx.global_mut::<UiFontSize>().write = Some(write);
    Theme::update(cx, |theme| theme.font_size = px(f32::from(size)));
}

pub(super) fn take_write(cx: &mut App) -> Option<Task<()>> {
    cx.global_mut::<UiFontSize>().write.take()
}

#[cfg(test)]
pub(crate) fn init_test(cx: &mut App) {
    install(DEFAULT_UI_FONT_SIZE, |_| Ok(()), cx);
}
