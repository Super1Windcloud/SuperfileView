use gpui_kit::*;

pub fn open(cx: &mut App) {
    super::open_workspace_tab(cx, |view, window, cx| view.show_about(window, cx));
}

#[cfg(test)]
mod tests {
    use gpui_kit::{
        AppContext, TestAppContext, component::WindowExt, px, size, test::TestWindowExt,
    };

    #[gpui_kit::test]
    fn about_opens_without_workspace_and_reopens_after_close(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(|cx| {
            crate::app::remote::init(Default::default(), cx);
            cx.set_global(super::super::OpenWorkspaces::default());
            cx.on_action(|_: &crate::app::actions::SupportedFormats, cx| {
                crate::views::supported_formats::open(cx);
            });
            super::super::show_about(cx);
        });
        cx.run_until_parked();
        let first = cx.update(|cx| {
            assert_eq!(cx.windows().len(), 1);
            cx.windows()[0]
        });
        cx.update_window(first, |_, window, cx| {
            window.render_frame(cx);
            assert!(!window.has_active_dialog(cx));
            assert!(
                window
                    .within("document-tabs")
                    .find(("close-tab", 0usize))
                    .visible()
            );
            assert!(window.within("about-page").find("about-github").visible());
            window.within("about-page").click("about-github", cx);
            window
                .within("document-tabs")
                .click(("close-tab", 0usize), cx);
            window.render_frame(cx);
            assert!(window.try_find("about-github").is_none());
        })
        .unwrap();
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://github.com/Super1Windcloud/SuperfileView")
        );
        cx.simulate_window_resize(first, size(px(580.), px(520.)));
        cx.update(super::super::show_about);
        cx.update_window(first, |_, window, cx| {
            assert_eq!(cx.windows(), vec![first]);
            window.render_frame(cx);
            let viewport = window.viewport_size();
            for button in ["about-github", "about-formats", "about-releases"] {
                let action = window.within("about-page").find(button);
                assert!(action.visible(), "{button} is clipped");
                assert!(
                    action.bounds().right() <= viewport.width
                        && action.bounds().bottom() <= viewport.height,
                    "{button} overflows"
                );
            }
            window.within("about-page").click("about-releases", cx);
            window.within("about-page").click("about-formats", cx);
        })
        .unwrap();
        assert_eq!(
            cx.opened_url().as_deref(),
            Some(superfile_services::updates::release_page().as_str())
        );
        cx.update_window(first, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.has_active_dialog(cx));
        })
        .unwrap();
        cx.update_window(first, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        cx.update(super::super::show_about);
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(cx.windows().len(), 1);
            assert_ne!(cx.windows()[0], first);
        });
    }
}
