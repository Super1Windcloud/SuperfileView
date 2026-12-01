use crate::app::actions::SupportedFormats;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme, Icon,
        button::{Button, ButtonVariants},
        h_flex, v_flex,
    },
    *,
};
use superfile_services::locale::tr;

const GITHUB_URL: &str = "https://github.com/Super1Windcloud/SuperfileView";

pub(crate) struct About {
    focus: FocusHandle,
}

impl About {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        cx.on_release(|_, _| superfile_services::telemetry::track("about_closed", []))
            .detach();
        Self { focus }
    }
}

impl Render for About {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("about-page")
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .track_focus(&self.focus)
            .items_center()
            .p_6()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(660.))
                    .flex_shrink_0()
                    .gap_5()
                    .child(
                        h_flex()
                            .gap_4()
                            .items_center()
                            .child(
                                img("branding/superfile.png")
                                    .size(px(64.))
                                    .flex_shrink_0(),
                            )
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_3xl()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("Superfile"),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(concat!(
                                                "v",
                                                env!("CARGO_PKG_VERSION"),
                                                " · Windows / macOS / Linux"
                                            )),
                                    ),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_2()
                            .child(
                                div().text_xl().font_weight(FontWeight::SEMIBOLD).child(tr(
                                    "Read documents, edit data, and explore code in one workspace.",
                                )),
                            )
                            .child(div().text_color(cx.theme().muted_foreground).child(tr(
                                "Open a project folder and move between files in tabs. Reopen the workspace to pick up where you left off.",
                            ))),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("about-github")
                                    .primary()
                                    .icon(Icon::empty().path("navigation/github.svg").size(px(16.)))
                                    .label(tr("Star on GitHub"))
                                    .tooltip(format!(
                                        "{} · {GITHUB_URL}",
                                        tr("View project on GitHub")
                                    ))
                                    .on_click(|_, _, cx| cx.open_url(GITHUB_URL)),
                            )
                            .child(
                                Button::new("about-formats")
                                    .outline()
                                    .label(tr("Supported File Formats"))
                                    .on_click(|_, window, cx| {
                                        window.dispatch_action(Box::new(SupportedFormats), cx);
                                    }),
                            )
                            .child(
                                Button::new("about-releases")
                                    .ghost()
                                    .icon(IconName::ArrowUpRight)
                                    .label(tr("Release notes"))
                                    .on_click(|_, _, cx| {
                                        cx.open_url(&superfile_services::updates::release_page());
                                    }),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_4()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .pt_4()
                            .child(feature(
                                IconName::Search,
                                tr("Find the right page"),
                                tr("Search inside a PDF, jump to a match, and return to your last page when you reopen it."),
                                cx,
                            ))
                            .child(feature(
                                IconName::FileText,
                                tr("Edit data in place"),
                                tr("Double-click a CSV cell to edit it. Save supported SQLite cell edits directly to the database."),
                                cx,
                            ))
                            .child(feature(
                                IconName::Code,
                                tr("Navigate large JSON files"),
                                tr("Read and search the original text. Use the minimap to jump through the file."),
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "{} · {}",
                                tr("Maintained by {name}")
                                    .replace("{name}", env!("CARGO_PKG_AUTHORS")),
                                tr("Open source")
                            )),
                    ),
            )
    }
}

fn feature(icon: IconName, title: String, detail: String, cx: &App) -> impl IntoElement {
    h_flex()
        .items_start()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(32.))
                .flex_shrink_0()
                .rounded_md()
                .bg(cx.theme().secondary)
                .child(Icon::new(icon).size(px(16.))),
        )
        .child(
            v_flex()
                .min_w_0()
                .gap_1()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(detail),
                ),
        )
}
