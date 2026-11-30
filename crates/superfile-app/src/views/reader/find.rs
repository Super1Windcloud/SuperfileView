use gpui_kit::{
    assets::IconName,
    base::{RangeHighlight, RenderedText, TextViewState},
    component::{
        ActiveTheme, Disableable, Icon, Sizable,
        button::{Button, ButtonCustomVariant, ButtonVariants},
        h_flex,
        input::{EditorState, Escape, Input, InputEvent, InputState, Replace, Search},
        tooltip::Tooltip,
        v_flex,
    },
    prelude::FluentBuilder,
    *,
};
use std::{ops::Range, sync::Arc};
use superfile_core::search::SearchMatcher;
use superfile_services::locale::tr;

actions!(reader_find, [NextMatch, PreviousMatch]);

#[derive(Clone)]
pub(super) enum Target {
    Editor(Entity<EditorState>),
    Preview(Entity<TextViewState>),
    Group(PreviewGroup),
}

#[derive(Clone)]
pub(super) struct PreviewGroup {
    pub paragraphs: Arc<[(usize, Entity<TextViewState>)]>,
    pub list: ListState,
    pub focus: FocusHandle,
}

pub(super) struct FindBar {
    target: Target,
    input: Entity<InputState>,
    replacement: Entity<InputState>,
    open: bool,
    replace: bool,
    case_sensitive: bool,
    whole_word: bool,
    regex: bool,
    error: bool,
    matcher: SearchMatcher,
    rendered: Option<RenderedText>,
    group_rendered: Vec<(RenderedText, Range<usize>)>,
    pending: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl FindBar {
    pub fn new(target: Target, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Find")));
        let replacement = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Replace")));
        let mut subscriptions =
            vec![
                cx.subscribe_in(&input, window, |view, _, event, _, cx| match event {
                    InputEvent::Change => view.schedule(cx),
                    InputEvent::PressEnter { shift, .. } => view.step(*shift, cx),
                    _ => {}
                }),
            ];
        subscriptions.push(
            cx.subscribe_in(&replacement, window, |view, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    view.replace_matches(false, window, cx);
                }
            }),
        );
        match &target {
            Target::Editor(editor) => {
                subscriptions.push(cx.subscribe(editor, |view, _, event, cx| {
                    if view.open && matches!(event, InputEvent::Change) {
                        view.schedule(cx);
                    }
                }))
            }
            Target::Preview(text) => subscriptions.push(cx.observe(text, |view, text, cx| {
                if view.open && view.rendered.as_ref() != Some(&text.read(cx).rendered_text()) {
                    view.schedule(cx);
                }
            })),
            Target::Group(group) => {
                for (index, (_, text)) in group.paragraphs.iter().enumerate() {
                    subscriptions.push(cx.observe(text, move |view, text, cx| {
                        if view.open
                            && view
                                .group_rendered
                                .get(index)
                                .is_none_or(|entry| entry.0 != text.read(cx).rendered_text())
                        {
                            view.schedule(cx);
                        }
                    }));
                }
            }
        }
        Self {
            target,
            input,
            replacement,
            open: false,
            replace: false,
            case_sensitive: false,
            whole_word: false,
            regex: false,
            error: false,
            matcher: SearchMatcher::new(),
            rendered: None,
            group_rendered: Vec::new(),
            pending: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn show(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let selected = match &self.target {
            Target::Editor(editor) => editor.read(cx).selected_text().to_string(),
            Target::Preview(text) => text.read(cx).selected_text(),
            Target::Group(group) => group
                .paragraphs
                .iter()
                .map(|(_, text)| text.read(cx).selected_text())
                .find(|text| !text.is_empty())
                .unwrap_or_default(),
        };
        self.open = true;
        self.replace = replace && self.replaceable(cx);
        self.record(
            "find_opened",
            [("replace", superfile_services::telemetry::flag(self.replace))],
        );
        self.input.update(cx, |input, cx| {
            if !selected.is_empty() && !selected.contains('\n') {
                input.set_value(selected, window, cx);
            }
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.refresh(true, cx);
    }

    pub fn current_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.set_placeholder(tr("Find in current page"), window, cx)
        });
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.pending = None;
        match &self.target {
            Target::Editor(editor) => editor.update(cx, |editor, cx| {
                editor.close_search(cx);
                editor.focus(window, cx);
            }),
            Target::Preview(text) => text.update(cx, |text, cx| {
                text.clear_range_highlights(cx);
                text.focus_handle().focus(window, cx);
            }),
            Target::Group(group) => {
                for (_, text) in group.paragraphs.iter() {
                    text.update(cx, |text, cx| text.clear_range_highlights(cx));
                }
                group.focus.focus(window, cx);
            }
        }
        cx.notify();
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        self.pending = Some(cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(120))
                .await;
            let _ = view.update(cx, |view, cx| view.refresh(true, cx));
        }));
        cx.notify();
    }

    fn refresh(&mut self, reveal: bool, cx: &mut Context<Self>) {
        self.pending = None;
        if !self.open {
            return;
        }
        let query = self.input.read(cx).value();
        match &self.target {
            Target::Editor(editor) => {
                let value = editor.read(cx).value().to_string();
                self.matcher.update(&value);
                self.error = self
                    .matcher
                    .update_options(&query, self.case_sensitive, self.whole_word, self.regex)
                    .is_err();
                editor.update(cx, |editor, cx| {
                    if !self.regex && !self.whole_word {
                        editor.set_search_query(query.to_string(), !self.case_sensitive, cx);
                    } else {
                        editor.close_search(cx);
                    }
                    if reveal
                        && let Some(index) = self.matcher.current()
                        && let Some(range) = self.matcher.matched_ranges().get(index)
                    {
                        editor.set_selected_range(range.clone(), cx);
                    }
                });
            }
            Target::Preview(text) => {
                let rendered = text.read(cx).rendered_text();
                self.matcher.update(rendered.as_str());
                self.error = self
                    .matcher
                    .update_options(&query, self.case_sensitive, self.whole_word, self.regex)
                    .is_err();
                self.rendered = Some(rendered);
                self.paint_preview(reveal, cx);
            }
            Target::Group(group) => {
                let mut document = String::new();
                self.group_rendered = group
                    .paragraphs
                    .iter()
                    .map(|(_, text)| {
                        let rendered = text.read(cx).rendered_text();
                        let start = document.len();
                        document.push_str(rendered.as_str());
                        let span = start..document.len();
                        document.push('\n');
                        (rendered, span)
                    })
                    .collect();
                self.matcher.update(&document);
                self.error = self
                    .matcher
                    .update_options(&query, self.case_sensitive, self.whole_word, self.regex)
                    .is_err();
                self.paint_group(group, reveal, cx);
            }
        }
        cx.notify();
    }

    fn paint_preview(&self, reveal: bool, cx: &mut Context<Self>) {
        let Target::Preview(text) = &self.target else {
            return;
        };
        let ranges = self.matcher.matched_ranges();
        let current = self.matcher.current();
        let color = cx.theme().primary;
        text.update(cx, |text, cx| {
            let _ = text.set_range_highlights(
                ranges.iter().enumerate().map(|(index, range)| {
                    RangeHighlight::new(
                        range.clone(),
                        color.opacity(if Some(index) == current { 0.42 } else { 0.18 }),
                    )
                }),
                cx,
            );
            if reveal && let Some(range) = current.and_then(|index| ranges.get(index)) {
                let _ = text.reveal_range(range.clone(), cx);
            }
        });
    }

    fn paint_group(&self, group: &PreviewGroup, reveal: bool, cx: &mut Context<Self>) {
        let ranges = self.matcher.matched_ranges();
        let current = self.matcher.current();
        let color = cx.theme().primary;
        let mut revealed = false;
        for ((item, text), (snapshot, span)) in group.paragraphs.iter().zip(&self.group_rendered) {
            let first = ranges.partition_point(|range| range.end <= span.start);
            let last = ranges.partition_point(|range| range.start < span.end);
            let local_range = |range: &Range<usize>| {
                range.start.max(span.start) - span.start..range.end.min(span.end) - span.start
            };
            text.update(cx, |text, cx| {
                if &text.rendered_text() != snapshot {
                    return;
                }
                if first >= last {
                    text.clear_range_highlights(cx);
                    return;
                }
                let _ = text.set_range_highlights(
                    ranges[first..last]
                        .iter()
                        .enumerate()
                        .map(|(offset, range)| {
                            RangeHighlight::new(
                                local_range(range),
                                color.opacity(if Some(first + offset) == current {
                                    0.42
                                } else {
                                    0.18
                                }),
                            )
                        }),
                    cx,
                );
                if reveal
                    && !revealed
                    && let Some(index) = current.filter(|index| (first..last).contains(index))
                {
                    revealed = true;
                    if group.list.bounds_for_item(*item).is_some() {
                        group.list.scroll_to_reveal_item(*item);
                    } else {
                        group.list.scroll_to(ListOffset {
                            item_ix: *item,
                            offset_in_item: px(0.),
                        });
                    }
                    let _ = text.reveal_range(local_range(&ranges[index]), cx);
                }
            });
        }
    }

    fn step(&mut self, previous: bool, cx: &mut Context<Self>) {
        // Enter during the debounce searches the new query before navigating.
        if self.pending.is_some() {
            self.refresh(true, cx);
            return;
        }
        match &self.target {
            Target::Editor(editor) => {
                if previous {
                    self.matcher.next_back();
                } else {
                    self.matcher.next();
                }
                if let Some(index) = self.matcher.current()
                    && let Some(range) = self.matcher.matched_ranges().get(index)
                {
                    editor.update(cx, |editor, cx| {
                        editor.set_selected_range(range.clone(), cx)
                    });
                }
            }
            Target::Preview(_) | Target::Group(_) => {
                if previous {
                    self.matcher.next_back();
                } else {
                    self.matcher.next();
                }
                if let Target::Group(group) = &self.target {
                    self.paint_group(group, true, cx);
                } else {
                    self.paint_preview(true, cx);
                }
            }
        }
        cx.notify();
    }

    fn replaceable(&self, cx: &App) -> bool {
        matches!(&self.target, Target::Editor(editor) if editor.read(cx).is_replaceable())
    }

    fn replace_matches(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            self.refresh(false, cx);
        }
        if self.error {
            return;
        }
        if let Target::Editor(editor) = &self.target {
            if !self.replaceable(cx) {
                return;
            }
            self.record(
                "replace",
                [("all", superfile_services::telemetry::flag(all))],
            );
            let replacement = self.replacement.read(cx).value();
            if let Some((range, replacement)) = self.matcher.replacement(&replacement, all) {
                editor.update(cx, |editor, cx| {
                    let text = editor.value().to_string();
                    let start = text[..range.start].encode_utf16().count();
                    let end = text[..range.end].encode_utf16().count();
                    editor.replace_text_in_range(Some(start..end), &replacement, window, cx);
                });
            }
        }
        cx.notify();
    }

    fn record(
        &self,
        action: &'static str,
        extra: impl IntoIterator<Item = (&'static str, superfile_services::telemetry::Property)>,
    ) {
        superfile_services::telemetry::reader_feature(
            match &self.target {
                Target::Editor(_) => "source",
                Target::Preview(_) | Target::Group(_) => "text_preview",
            },
            action,
            extra,
        );
    }

    fn control(id: &'static str, label: &str, icon: IconName) -> Button {
        Button::new(id)
            .ghost()
            .small()
            .w(px(28.))
            .h(px(28.))
            .icon(Icon::new(icon).size(px(18.)))
            .tooltip(tr(label))
            .accessibility_label(tr(label))
    }

    fn option(id: &'static str, label: &str, icon: IconName, enabled: bool, cx: &App) -> Button {
        let accent = crate::views::accent(cx);
        Self::control(id, label, icon).toggled(enabled).custom(
            ButtonCustomVariant::new(cx)
                .color(if enabled {
                    accent.opacity(0.12)
                } else {
                    cx.theme().transparent
                })
                .foreground(if enabled {
                    accent
                } else {
                    cx.theme().muted_foreground
                })
                .hover(if enabled {
                    accent.opacity(0.18)
                } else {
                    cx.theme().muted
                })
                .active(accent.opacity(0.22)),
        )
    }
}

impl Render for FindBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return Empty.into_any_element();
        }
        crate::views::sync_input_placeholder(&self.input, tr("Find"), window, cx);
        crate::views::sync_input_placeholder(&self.replacement, tr("Replace"), window, cx);
        let matcher = &self.matcher;
        let label = matcher.label();
        let empty = matcher.is_empty() || self.pending.is_some() || self.error;
        let query_empty = self.input.read(cx).value().is_empty();
        let focused = self.input.read(cx).focus_handle(cx).is_focused(window)
            || self
                .replacement
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
        let status = if self.error {
            div()
                .id("find-error")
                .flex()
                .justify_center()
                .child(Icon::new(IconName::CircleAlert).size(px(18.)))
                .tooltip(|window, cx| {
                    Tooltip::new(tr("Invalid regular expression")).build(window, cx)
                })
                .role(Role::Status)
                .aria_label(tr("Invalid regular expression"))
                .into_any_element()
        } else {
            div()
                .id("find-count")
                .truncate()
                .child(if query_empty {
                    String::new()
                } else if self.pending.is_some() {
                    "…".to_owned()
                } else {
                    label.clone()
                })
                .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
                .into_any_element()
        };
        let options = h_flex()
            .gap(px(1.))
            .child(
                Self::option(
                    "find-case",
                    "Match case",
                    IconName::CaseSensitive,
                    self.case_sensitive,
                    cx,
                )
                .on_click(cx.listener(|view, _, _, cx| {
                    view.case_sensitive = !view.case_sensitive;
                    view.refresh(true, cx);
                })),
            )
            .child(
                Self::option(
                    "find-word",
                    "Match whole word",
                    IconName::WholeWord,
                    self.whole_word,
                    cx,
                )
                .on_click(cx.listener(|view, _, _, cx| {
                    view.whole_word = !view.whole_word;
                    view.refresh(true, cx);
                })),
            )
            .child(
                Self::option(
                    "find-regex",
                    "Use regular expression",
                    IconName::Regex,
                    self.regex,
                    cx,
                )
                .on_click(cx.listener(|view, _, _, cx| {
                    view.regex = !view.regex;
                    view.refresh(true, cx);
                })),
            );
        let panel = v_flex()
            .id("reader-find")
            .w(px(480.))
            .max_w(relative(1.))
            .p(px(6.))
            .gap(px(4.))
            .occlude()
            .bg(cx.theme().popover)
            .text_color(cx.theme().foreground)
            .font_family(cx.theme().font_family.clone())
            .text_size(rems(0.8125))
            .border_1()
            .border_color(if focused {
                crate::views::accent(cx).opacity(0.5)
            } else {
                cx.theme().border
            })
            .rounded(px(6.))
            .shadow_sm()
            .on_action(cx.listener(|view, _: &Escape, window, cx| view.close(window, cx)))
            .on_action(cx.listener(|view, _: &Search, window, cx| view.show(false, window, cx)))
            .on_action(cx.listener(|view, _: &Replace, window, cx| view.show(true, window, cx)))
            .on_action(cx.listener(|view, _: &NextMatch, _, cx| view.step(false, cx)))
            .on_action(cx.listener(|view, _: &PreviousMatch, _, cx| view.step(true, cx)))
            .child(
                h_flex()
                    .w_full()
                    .gap(px(4.))
                    .when(self.replaceable(cx), |row| {
                        row.child(
                            Self::control(
                                "find-replace-toggle",
                                "Toggle replace",
                                if self.replace {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                },
                            )
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.replace = !view.replace;
                                cx.notify();
                            })),
                        )
                    })
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.input)
                                .small()
                                .appearance(false)
                                .bordered(false)
                                .suffix(options),
                        ),
                    )
                    .child(
                        div()
                            .w(px(54.))
                            .flex_shrink_0()
                            .text_center()
                            .text_color(
                                if self.error
                                    || (matcher.is_empty()
                                        && !query_empty
                                        && self.pending.is_none())
                                {
                                    cx.theme().danger
                                } else {
                                    cx.theme().muted_foreground
                                },
                            )
                            .child(status),
                    )
                    .child(
                        Self::control(
                            "find-prev",
                            "Previous match · Shift+Enter",
                            IconName::ArrowUp,
                        )
                        .disabled(empty)
                        .on_click(cx.listener(|view, _, _, cx| view.step(true, cx))),
                    )
                    .child(
                        Self::control("find-next", "Next match · Enter", IconName::ArrowDown)
                            .disabled(empty)
                            .on_click(cx.listener(|view, _, _, cx| view.step(false, cx))),
                    )
                    .child(
                        Self::control("find-close", "Close find · Esc", IconName::X)
                            .on_click(cx.listener(|view, _, window, cx| view.close(window, cx))),
                    ),
            )
            .when(self.replace && self.replaceable(cx), |panel| {
                panel.child(
                    h_flex()
                        .gap(px(4.))
                        .child(div().w(px(28.)))
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&self.replacement)
                                    .small()
                                    .appearance(false)
                                    .bordered(false),
                            ),
                        )
                        .child(
                            h_flex()
                                .w(px(150.))
                                .flex_shrink_0()
                                .gap(px(4.))
                                .child(
                                    Self::control("find-replace-one", "Replace", IconName::Replace)
                                        .disabled(empty)
                                        .on_click(cx.listener(|view, _, window, cx| {
                                            view.replace_matches(false, window, cx)
                                        })),
                                )
                                .child(
                                    Self::control(
                                        "find-replace-all",
                                        "Replace all",
                                        IconName::ReplaceAll,
                                    )
                                    .disabled(empty)
                                    .on_click(cx.listener(
                                        |view, _, window, cx| {
                                            view.replace_matches(true, window, cx)
                                        },
                                    )),
                                ),
                        ),
                )
            })
            .into_any_element();
        div()
            .absolute()
            .top(px(12.))
            .left(px(12.))
            .right(px(12.))
            .flex()
            .justify_end()
            .child(panel)
            .into_any_element()
    }
}

pub(super) fn wrap(content: impl IntoElement, find: &Entity<FindBar>) -> AnyElement {
    let search = find.clone();
    let replace = find.clone();
    let next = find.clone();
    let previous = find.clone();
    let close = find.clone();
    div()
        .relative()
        .size_full()
        .on_action(move |_: &Search, window, cx| {
            search.update(cx, |view, cx| view.show(false, window, cx))
        })
        .on_action(move |_: &Replace, window, cx| {
            replace.update(cx, |view, cx| view.show(true, window, cx))
        })
        .on_action(move |_: &Escape, window, cx| {
            close.update(cx, |view, cx| {
                if view.open {
                    view.close(window, cx);
                } else {
                    cx.propagate();
                }
            })
        })
        .on_action(move |_: &NextMatch, _, cx| {
            next.update(cx, |view, cx| {
                if view.open {
                    view.step(false, cx);
                } else {
                    cx.propagate();
                }
            })
        })
        .on_action(move |_: &PreviousMatch, _, cx| {
            previous.update(cx, |view, cx| {
                if view.open {
                    view.step(true, cx);
                } else {
                    cx.propagate();
                }
            })
        })
        .child(content)
        .child(find.clone())
        .into_any_element()
}
