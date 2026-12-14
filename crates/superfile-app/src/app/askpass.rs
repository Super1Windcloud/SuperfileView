//! OpenSSH authentication uses a small GPUI window on every platform.
use gpui_kit::{
    component::{
        Disableable, TitleBar,
        button::{Button, ButtonVariants},
        h_flex,
        input::{Input, InputState},
        v_flex,
    },
    *,
};
use std::{cell::RefCell, rc::Rc};

struct Prompt {
    question: String,
    confirmation: bool,
    focus: FocusHandle,
    input: Entity<InputState>,
    answer: Rc<RefCell<Option<String>>>,
}
impl Prompt {
    fn new(
        question: String,
        confirmation: bool,
        answer: Rc<RefCell<Option<String>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let input = cx.new(|cx| InputState::new(window, cx).masked(!confirmation));
        if confirmation {
            window.focus(&focus, cx);
        } else {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        Self {
            question,
            confirmation,
            focus,
            input,
            answer,
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        *self.answer.borrow_mut() = Some(if self.confirmation {
            "yes".into()
        } else {
            self.input.read(cx).value().to_string()
        });
        window.focus(&self.focus, cx);
        cx.notify();
    }
}
impl Render for Prompt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use superfile_services::locale::tr;
        let confirmed = self.answer.borrow().is_some();
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .capture_key_down(|event, window, cx| {
                if event.keystroke.key == "escape" && event.keystroke.modifiers == Modifiers::none()
                {
                    cx.stop_propagation();
                    window.remove_window();
                }
            })
            .child(TitleBar::new().child("Superfile · SSH"))
            .child(
                v_flex()
                    .flex_1()
                    .p_4()
                    .gap_4()
                    .child(
                        h_flex()
                            .items_start()
                            .gap_2()
                            .child(
                                div()
                                    .id("ssh-question")
                                    .flex_1()
                                    .min_w_0()
                                    .max_h(px(120.))
                                    .overflow_y_scroll()
                                    .whitespace_normal()
                                    .child(self.question.clone()),
                            )
                            .child(
                                crate::views::icon_button(
                                    "ssh-auth-close",
                                    gpui_kit::assets::IconName::X,
                                    tr("Close"),
                                )
                                .ghost()
                                .on_click(|_, window, _| window.remove_window()),
                            ),
                    )
                    .children(
                        (!self.confirmation).then(|| Input::new(&self.input).disabled(confirmed)),
                    )
                    .child(div().text_sm().child(tr(
                        "Select Connect, then press Esc or click × to send the SSH response.",
                    )))
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("cancel")
                                    .label(tr("Cancel"))
                                    .disabled(!confirmed)
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.answer.borrow_mut().take();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("confirm")
                                    .primary()
                                    .label(tr("Connect"))
                                    .disabled(confirmed)
                                    .on_click(
                                        cx.listener(|v, _, window, cx| v.confirm(window, cx)),
                                    ),
                            ),
                    ),
            )
    }
}
pub(super) fn run() -> anyhow::Result<()> {
    superfile_services::locale::initialize();
    let question = std::env::args().nth(1).unwrap_or_default();
    let confirmation = std::env::var("SSH_ASKPASS_PROMPT").as_deref() == Ok("confirm")
        || question.contains("yes/no");
    let answer = Rc::new(RefCell::new(None));
    let selected = answer.clone();
    gpui_kit::application()
        .with_assets(super::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.set_quit_mode(QuitMode::LastWindowClosed);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(480.), px(320.)),
                    cx,
                ))),
                ..TitleBar::window_options()
            };
            let created = gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Prompt::new(question, confirmation, selected, window, cx))
            });
            cx.spawn(async move |cx| match created.await {
                Ok(_) => cx.update(|cx| cx.activate(true)),
                Err(error) => {
                    eprintln!("Cannot open SSH authentication: {error:#}");
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    let selected = answer
        .borrow_mut()
        .take()
        .ok_or_else(|| anyhow::anyhow!("SSH authentication cancelled"))?;
    use std::io::Write;
    let mut output = std::io::stdout().lock();
    writeln!(output, "{selected}")?;
    output.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Prompt;
    use gpui_kit::{AppContext, TestAppContext, test::TestWindowExt};
    use std::{cell::RefCell, rc::Rc};

    #[gpui_kit::test]
    fn ssh_answer_can_be_revoked_before_closing_with_escape(cx: &mut TestAppContext) {
        let answer = Rc::new(RefCell::new(None));
        cx.update(|cx| {
            gpui_kit::init(cx);
        });
        let (window, _) = crate::test_support::window(cx, None, |window, cx| {
            cx.new(|cx| Prompt::new("Trust host?".into(), true, answer.clone(), window, cx))
        });
        cx.update_window(window, |_, window, cx| {
            window.press("enter", cx);
            assert!(answer.borrow().is_none());
            window.click("confirm", cx);
            assert_eq!(answer.borrow().as_deref(), Some("yes"));
            window.click("cancel", cx);
            assert!(answer.borrow().is_none());
            window.press("escape", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(!cx.update(|cx| cx.windows().contains(&window)));
    }

    #[gpui_kit::test]
    fn escape_closes_the_ssh_password_prompt_with_input_focused(cx: &mut TestAppContext) {
        let answer = Rc::new(RefCell::new(None));
        cx.update(|cx| {
            gpui_kit::init(cx);
        });
        let (handle, _) = crate::test_support::window(cx, None, |window, cx| {
            cx.new(|cx| Prompt::new("Password:".into(), false, answer.clone(), window, cx))
        });
        cx.update_window(handle, |_, window, cx| window.press("escape", cx))
            .unwrap();
        cx.run_until_parked();
        assert!(!cx.update(|cx| cx.windows().contains(&handle)));
        assert!(answer.borrow().is_none());
    }
}
