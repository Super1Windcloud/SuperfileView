//! Keep decision delivery separate from dismissal of the modal surface.
use futures_channel::oneshot;
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme, Disableable, button::Button, h_flex, v_flex},
    prelude::FluentBuilder,
    *,
};
use std::{cell::Cell, rc::Rc};
use superfile_services::locale::tr;

pub(crate) fn open<T: Clone + Into<PromptButton>>(
    window: &mut Window,
    level: PromptLevel,
    message: &str,
    detail: Option<&str>,
    actions: &[T],
    cx: &mut App,
) -> oneshot::Receiver<usize> {
    show(window, level, message, detail, actions, cx, false)
}

/// The caller may destroy the parent window once it receives an answer.
pub(crate) fn before_closing<T: Clone + Into<PromptButton>>(
    window: &mut Window,
    level: PromptLevel,
    message: &str,
    detail: Option<&str>,
    actions: &[T],
    cx: &mut App,
) -> oneshot::Receiver<usize> {
    show(window, level, message, detail, actions, cx, true)
}

fn show<T: Clone + Into<PromptButton>>(
    window: &mut Window,
    level: PromptLevel,
    message: &str,
    detail: Option<&str>,
    actions: &[T],
    cx: &mut App,
    before_closing: bool,
) -> oneshot::Receiver<usize> {
    let (sender, receiver) = oneshot::channel();
    let sender = Rc::new(Cell::new(Some(sender)));
    let selected = Rc::new(Cell::new(None));
    let title = message.to_owned();
    let detail = detail.map(str::to_owned);
    let choices: Vec<PromptButton> = actions.iter().cloned().map(Into::into).collect();
    super::dialog_drag::open(window, cx, move |dialog, window, cx, drag| {
        let mut body = v_flex().gap_3();
        if let Some(detail) = &detail {
            body = body.child(detail.clone());
        }
        if choices.len() > 1 {
            let buttons = choices.iter().enumerate().map(|(i, choice)| {
                let selected = selected.clone();
                let sender = sender.clone();
                Button::new(("prompt-choice", i))
                    .outline()
                    .disabled(!before_closing && selected.get().is_some())
                    .label(choice.label().clone())
                    .when(selected.get() == Some(i), |button| {
                        button.icon(IconName::Check)
                    })
                    .on_click(move |_, window, _| {
                        if before_closing {
                            selected.set(Some(i));
                        } else if let Some(sender) = sender.take() {
                            selected.set(Some(i));
                            let _ = sender.send(i);
                        }
                        window.refresh();
                    })
            });
            body = body.child(h_flex().gap_2().flex_wrap().children(buttons));
            if before_closing {
                body = body.child(div().text_sm().text_color(cx.theme().muted_foreground).child(tr(
                    "Choose an action, then press Esc or click × to continue. Closing without a selection cancels.",
                )));
            }
        }
        let selected = selected.clone();
        let sender = sender.clone();
        let heading = div()
            .when(level == PromptLevel::Critical, |v| {
                v.text_color(cx.theme().danger)
            })
            .when(level == PromptLevel::Warning, |v| {
                v.text_color(cx.theme().warning)
            })
            .child(title.clone());
        dialog
            .width((window.viewport_size().width - px(32.)).clamp(px(1.), px(520.)))
            .title(super::dialog_drag::title(drag, heading, cx))
            .child(body)
            .on_close(move |_, _, _| {
                if let Some(sender) = sender.take()
                    && let Some(i) = selected.get()
                {
                    let _ = sender.send(i);
                }
            })
    });
    receiver
}
