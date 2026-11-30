pub(crate) mod about;
pub(crate) mod code_themes;
pub(crate) mod community_themes;
mod context_menu;
pub(crate) mod dialog_drag;
pub mod explorer;
mod minimap;
pub(crate) mod prompt;
mod reader;
#[cfg(feature = "reader-measurements")]
pub(crate) use reader::Reader;
pub(crate) use reader::{NextMatch, PreviousMatch};
mod welcome;
pub mod workspace;
pub(crate) mod workspace_window;

mod file_icons;
pub(crate) mod integrations;
pub(crate) mod software_update;
pub(crate) mod supported_formats;

/// Update translated hints without changing input contents or notifying every frame.
pub(crate) fn sync_input_placeholder(
    input: &gpui_kit::Entity<gpui_kit::component::input::InputState>,
    placeholder: String,
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
) {
    let placeholder = gpui_kit::SharedString::from(placeholder);
    if input.read(cx).presentation().placeholder() != &placeholder {
        input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx)
        });
    }
}

/// Shared configurable accent, adapted for the current appearance.
fn accent(cx: &gpui_kit::App) -> gpui_kit::Hsla {
    crate::app::theme::accent(cx)
}

pub(crate) fn icon_button(
    id: impl Into<gpui_kit::ElementId>,
    icon: gpui_kit::assets::IconName,
    label: String,
) -> gpui_kit::component::button::Button {
    use gpui_kit::{
        component::{Icon, Sizable, button::Button},
        *,
    };
    Button::new(id)
        .small()
        .w(px(28.))
        .h(px(28.))
        .icon(Icon::new(icon).size(px(16.)))
        .tooltip(label.clone())
        .accessibility_label(label)
}

/// Opaque theme selection shared by sidebar navigation and file-tree rows.
fn selection_background(cx: &gpui_kit::App) -> gpui_kit::Hsla {
    use gpui_kit::component::ActiveTheme;
    cx.theme().sidebar.blend(cx.theme().list_active).opacity(1.)
}

fn connection_color(connected: bool, cx: &gpui_kit::App) -> gpui_kit::Hsla {
    use gpui_kit::component::ActiveTheme;
    if connected {
        accent(cx)
    } else {
        cx.theme().danger
    }
}

fn loading_icon(
    id: impl Into<gpui_kit::ElementId>,
    icon_size: gpui_kit::Pixels,
    label: String,
    cx: &gpui_kit::App,
) -> gpui_kit::AnyElement {
    use gpui_kit::{
        component::{Sizable, spinner::Spinner, tooltip::Tooltip},
        *,
    };
    div()
        .id(id)
        .size(icon_size)
        .flex_shrink_0()
        .role(Role::Status)
        .aria_label(label.clone())
        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
        .child(Spinner::new().with_size(icon_size).color(accent(cx)))
        .into_any_element()
}

fn connection_icon(
    id: impl Into<gpui_kit::ElementId>,
    connected: bool,
    icon_size: gpui_kit::Pixels,
    cx: &gpui_kit::App,
) -> gpui_kit::AnyElement {
    use gpui_kit::{
        component::{Icon, tooltip::Tooltip},
        *,
    };
    let status = superfile_services::locale::tr(if connected {
        "Connected"
    } else {
        "Not connected"
    });
    div()
        .id(id)
        .size(icon_size)
        .relative()
        .flex_shrink_0()
        .role(Role::Status)
        .aria_label(status.clone())
        .tooltip(move |window, cx| Tooltip::new(status.clone()).build(window, cx))
        .child(
            Icon::new(gpui_kit::assets::IconName::Globe)
                .absolute()
                .top(px(-1.))
                .left(px(-1.))
                .size(icon_size + px(2.))
                .text_color(connection_color(connected, cx)),
        )
        .into_any_element()
}

pub(crate) use reader::{
    BookContents, BookNextChapter, BookNextPage, BookPreviousChapter, BookPreviousPage,
};
