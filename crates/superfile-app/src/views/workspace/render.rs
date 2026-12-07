use super::{DEFAULT_SIDEBAR_RATIO, SIDEBAR_COLLAPSE_WIDTH, Tab, Workspace};
use crate::{
    app::actions::{
        AddFolder, CloseWindow, CloseWorkspace, ManageConnections, NavigateBack, NavigateForward,
        NewFile, NextTab, OpenFile, OpenFolder, OpenRemote, OpenSettings, OpenThemes, PreviousTab,
        Refresh, SaveFile, SearchWorkspace, TogglePreview, ToggleSidebar, ToggleWordWrap,
    },
    views::welcome::welcome,
};
use gpui_kit::{
    base::InteractiveElementExt as _,
    component::{
        ActiveTheme, Disableable, Icon, Sizable, WindowExt,
        button::{Button, ButtonCustomVariant, ButtonVariants},
        h_flex,
        menu::{ContextMenuExt, DropdownMenu, PopupMenuItem},
        resizable::{h_resizable, resizable_panel},
        v_flex,
    },
    prelude::FluentBuilder,
    *,
};

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.update_usage(window, cx);
        if self.active_reader().is_none() {
            self.set_file_fullscreen(false, window);
        }
        for (index, tab) in self.tabs.iter().enumerate() {
            let active = self.active == Some(index);
            match tab {
                Tab::Document(reader) => {
                    if active {
                        reader.activate(cx);
                    } else {
                        reader.deactivate(cx);
                    }
                }
                Tab::Shortcuts(shortcuts) => {
                    if !active {
                        shortcuts.update(cx, |view, cx| view.deactivate(cx));
                    }
                }
                Tab::Start | Tab::Settings | Tab::Themes | Tab::About(_) => {}
            }
        }
        let notice = self
            .error
            .clone()
            .map(|message| {
                (
                    superfile_services::locale::tr("Operation incomplete").into(),
                    message,
                    true,
                )
            })
            .or_else(|| {
                self.refresh_notice
                    .clone()
                    .map(|(title, message)| (title, message, false))
            });
        let header = self.header(cx);
        let tab_bar = self.tab_bar(cx);
        let view = cx.entity().downgrade();
        let open: crate::views::reader::OpenLink =
            std::sync::Arc::new(move |path, anchor, window, cx| {
                let _ = view.update(cx, |v, cx| {
                    v.open_path(path.clone(), window, cx);
                    if let Some(anchor) = anchor {
                        if let Some(i) = v.active.filter(|i| {
                            v.tabs[*i]
                                .as_reader()
                                .is_some_and(|r| r.document.path == path)
                        }) && let Some(reader) = v.tabs[i].as_reader_mut()
                        {
                            reader.reveal_anchor(&anchor, window, cx);
                        } else {
                            v.pending_anchor = Some((path, anchor));
                        }
                    }
                    cx.notify();
                });
            });
        let window_width = f32::from(window.viewport_size().width);
        let sidebar_width = window_width * self.sidebar_ratio;
        if (self.sidebar_window_width - window_width).abs() > 0.5 {
            self.sidebar_window_width = window_width;
            let layout = self.sidebar_layout.clone();
            window.defer(cx, move |window, cx| {
                layout.update(cx, |state, cx| {
                    state.resize_panel(0, px(sidebar_width), window, cx)
                });
            });
        }
        let task_workspace = cx.entity().downgrade();
        let toggle_task: crate::views::reader::ToggleTask =
            std::sync::Arc::new(move |editor, range, checked, revision, window, cx| {
                let _ = task_workspace.update(cx, |workspace, cx| {
                    workspace.toggle_markdown_task(editor, range, checked, revision, window, cx);
                });
            });
        let archive_owner = cx.entity().downgrade();
        let archive_action_kind = if self.picking {
            super::reader_actions::ToolbarAction::CancelExtract
        } else {
            super::reader_actions::ToolbarAction::Extract
        };
        let archive_label = superfile_services::locale::tr(if self.picking {
            "Extracting… · Cancel"
        } else {
            "Extract…"
        });
        let archive_action: crate::views::reader::ArchiveAction =
            std::sync::Arc::new(move |window, cx| {
                let _ = archive_owner.update(cx, |v, cx| {
                    v.run_toolbar_action(archive_action_kind, window, cx)
                });
            });
        let content = match self.active.and_then(|i| self.tabs.get_mut(i)) {
            Some(Tab::Document(reader)) => {
                reader.set_archive_action(archive_label, archive_action, cx);
                reader.set_task_toggle_handler(toggle_task, cx);
                reader.render(open, cx)
            }
            Some(Tab::Start) => welcome(self, cx.entity_id(), cx).into_any_element(),
            Some(Tab::Settings) => self.settings_page(window, cx),
            Some(Tab::Themes) => self.community_themes.clone().into_any_element(),
            Some(Tab::Shortcuts(view)) => view.clone().into_any_element(),
            Some(Tab::About(view)) => view.clone().into_any_element(),
            None => welcome(self, cx.entity_id(), cx).into_any_element(),
        };
        // Preview actions use the same live capabilities and dispatcher as the
        // toolbar. Text editors keep their selection-aware editing menu.
        let content = if self.active_reader().is_some_and(|reader| {
            reader.is_archive()
                || (reader.can_preview() && reader.mode() == superfile_core::ReaderMode::Preview)
        }) {
            let workspace = cx.entity().downgrade();
            div()
                .size_full()
                .child(content)
                .context_menu(move |mut menu, _, cx| {
                    if let Some(workspace) = workspace.upgrade() {
                        if let Some(state) = workspace
                            .read(cx)
                            .active_reader()
                            .and_then(|reader| reader.preview_text_state())
                        {
                            menu = super::reader_actions::preview_text_menu(menu, state, cx);
                        }
                        for item in workspace.read(cx).reader_actions(cx) {
                            let action = item.action;
                            let workspace = workspace.downgrade();
                            menu = menu.item(
                                PopupMenuItem::new(superfile_services::locale::tr(item.label))
                                    .disabled(!item.enabled)
                                    .checked(item.selected)
                                    .on_click(move |_, window, cx| {
                                        let _ = workspace.update(cx, |workspace, cx| {
                                            workspace.run_toolbar_action(action, window, cx)
                                        });
                                    }),
                            );
                        }
                        if let Some(reader) = workspace.read(cx).active_reader() {
                            menu = reader.json_preview_menu(menu, cx);
                        }
                    }
                    menu
                })
                .into_any_element()
        } else {
            content
        };
        let document_page = self.active_reader().is_some();
        self.file_statistics.update(cx, |view, cx| {
            view.set_reader(self.active_reader(), cx);
        });
        let zoom_view = cx.entity().downgrade();
        let gesture_view = cx.entity().downgrade();
        let viewer = v_flex()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .bg(cx.theme().background)
            .when(
                (!self.tabs.is_empty() || self.pending_open_path().is_some())
                    && !self.file_fullscreen,
                |view| view.child(tab_bar),
            )
            .when_some(
                self.active_reader()
                    .filter(|reader| reader.document.source_missing)
                    .map(|reader| reader.is_dirty()),
                |viewer, dirty| {
                    let tr = superfile_services::locale::tr;
                    viewer.child(
                        h_flex()
                            .id("source-missing")
                            .px_3()
                            .py_1()
                            .gap_2()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .text_sm()
                                    .flex_1()
                                    .child(tr("The original file is missing.")),
                            )
                            .child(
                                Button::new("locate-source")
                                    .small()
                                    .label(tr("Locate File…"))
                                    .disabled(dirty || self.picking)
                                    .on_click(
                                        cx.listener(|v, _, w, cx| v.locate_missing_source(w, cx)),
                                    ),
                            ),
                    )
                },
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        // Zoom must intercept the wheel before readers with their own
                        // capture handlers, such as the two-axis CSV table.
                        canvas(
                            |bounds, window, _| {
                                window.insert_hitbox(bounds, HitboxBehavior::Normal)
                            },
                            move |_, hitbox, window, _| {
                                let view = zoom_view.clone();
                                window.on_mouse_event(
                                    move |event: &ScrollWheelEvent, phase, window, cx| {
                                        if document_page
                                            && phase == DispatchPhase::Capture
                                            && hitbox.should_handle_scroll(window)
                                            && !window.has_active_dialog(cx)
                                        {
                                            let _ = view.update(cx, |view, cx| {
                                                if view.zoom_document_text(event, cx) {
                                                    cx.stop_propagation();
                                                }
                                            });
                                        }
                                    },
                                );
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(content)
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                let view = gesture_view.clone();
                                window.on_mouse_event(
                                    move |event: &ScrollWheelEvent, phase, window, cx| {
                                        if document_page
                                            && phase == DispatchPhase::Capture
                                            && bounds.contains(&event.position)
                                        {
                                            let _ = view.update(cx, |v, cx| {
                                                v.record_scroll(event, window, cx);
                                                v.history_swipe(event, window, cx)
                                            });
                                        }
                                    },
                                );
                            },
                        )
                        .absolute()
                        .size_full(),
                    ),
            )
            .child(self.file_statistics.clone());
        let panel_content = self
            .explorer
            .as_ref()
            .map(|v| v.clone().into_any_element())
            .unwrap_or_else(|| div().into_any_element());
        let nav_height = 32.;
        let navigation = |id: &'static str, icon, label: &'static str, selected: bool| {
            let background = if selected {
                crate::views::selection_background(cx)
            } else {
                cx.theme().sidebar
            };
            Button::new(id)
                .custom(
                    ButtonCustomVariant::new(cx)
                        .color(background)
                        .hover(background.blend(cx.theme().foreground.opacity(0.06)))
                        .active(background.blend(cx.theme().foreground.opacity(0.10))),
                )
                // Override the component's translucent idle custom fill.
                .bg(background)
                .font_weight(if selected {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .w_full()
                .h(px(nav_height))
                .px_3()
                .rounded(px(5.))
                .justify_start()
                .accessibility_label(superfile_services::locale::tr(label))
                .child(super::workspaces::navigation_label(
                    Icon::new(icon).size(px(16.)).flex_shrink_0(),
                    superfile_services::locale::tr(label),
                ))
        };
        let start = navigation(
            "start-navigation",
            gpui_kit::assets::IconName::House,
            "Start",
            self.is_home(),
        );
        let sidebar = v_flex()
            .size_full()
            .px_2()
            .py_2()
            .gap_1()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().border.opacity(0.6))
            .child(start.on_click(cx.listener(|view, _, _, cx| {
                view.show_home(cx);
                cx.notify();
            })))
            .child(self.workspace_navigation(cx))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .pt_2()
                    .pb_1()
                    .pl_3()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(superfile_services::locale::tr("Folders")),
                    )
                    .child(self.workspace_actions_button(cx)),
            )
            .child(div().flex_1().min_h_0().w_full().child(panel_content))
            .id("workspace-sidebar");
        let sidebar = if self.explorer.is_none() {
            sidebar
                .context_menu(|menu, _, _| {
                    menu.item(
                        PopupMenuItem::new(superfile_services::locale::tr(
                            "Add Folder to Workspace…",
                        ))
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(AddFolder), cx);
                        }),
                    )
                })
                .into_any_element()
        } else {
            sidebar.into_any_element()
        };
        let body = if self.file_fullscreen {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(viewer)
                .into_any_element()
        } else {
            h_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(
                    div().flex_1().min_w_0().h_full().child(
                        h_resizable("workspace-panels")
                            .with_state(&self.sidebar_layout)
                            .on_resize(cx.listener(
                                |view,
                                 state: &Entity<gpui_kit::component::resizable::ResizableState>,
                                 window,
                                 cx| {
                                    if let Some(width) = state.read(cx).sizes().first().copied() {
                                        if f32::from(width) <= SIDEBAR_COLLAPSE_WIDTH {
                                            view.sidebar_visible = false;
                                            view.sidebar_window_width = 0.;
                                        } else {
                                            view.sidebar_ratio = (f32::from(width)
                                                / f32::from(window.viewport_size().width))
                                            .min(0.5);
                                        }
                                        cx.notify();
                                    }
                                },
                            ))
                            .with_handle_appearance({
                                let appearance =
                                    gpui_kit::component::resizable::resize_handle_appearance();
                                let layout = self.sidebar_layout.clone();
                                let workspace = cx.entity().downgrade();
                                std::rc::Rc::new(move |handle, window, cx| {
                                    if handle.is_active()
                                        && layout.read(cx).sizes().first().is_some_and(|size| {
                                            f32::from(*size) <= SIDEBAR_COLLAPSE_WIDTH
                                        })
                                    {
                                        let workspace = workspace.clone();
                                        cx.defer(move |cx| {
                                            let _ = workspace.update(cx, |view, cx| {
                                                view.sidebar_visible = false;
                                                view.sidebar_window_width = 0.;
                                                cx.notify();
                                            });
                                        });
                                    }
                                    appearance(handle, window, cx).map(|line| {
                                        let layout = layout.clone();
                                        let workspace = workspace.clone();
                                        // Keep the visible line inset, but use the full drag band for double clicks.
                                        div()
                                            .id("workspace-sidebar-resize-handle")
                                            .cursor_col_resize()
                                            .flex()
                                            .justify_center()
                                            .w(px(9.))
                                            .ml(px(-4.))
                                            .h_full()
                                            .pt(px(14.))
                                            .pb(px(14.))
                                            .child(line)
                                            .on_double_click(move |_, window, cx| {
                                                let _ = workspace.update(cx, |view, cx| {
                                                    view.sidebar_ratio = DEFAULT_SIDEBAR_RATIO;
                                                    cx.notify();
                                                });
                                                layout.update(cx, |state, cx| {
                                                    state.resize_panel(
                                                        0,
                                                        window.viewport_size().width
                                                            * DEFAULT_SIDEBAR_RATIO,
                                                        window,
                                                        cx,
                                                    );
                                                });
                                                cx.stop_propagation();
                                            })
                                            .into_any_element()
                                    })
                                })
                            })
                            .child(
                                resizable_panel()
                                    .visible(self.sidebar_visible)
                                    .size(px(sidebar_width))
                                    .flex_none()
                                    .size_range(px(80.)..px(window_width * 0.5))
                                    .child(sidebar),
                            )
                            .child(
                                resizable_panel()
                                    .size_range(px(280.)..px(10000.))
                                    .child(viewer),
                            ),
                    ),
                )
                .into_any_element()
        };
        v_flex()
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().foreground)
            .when(!self.file_fullscreen, |view| view.child(header))
            .when(self.file_fullscreen, |view| {
                view.child(
                    deferred(
                        h_flex()
                            .absolute()
                            .top(px(8.))
                            .right(px(12.))
                            .rounded(px(6.))
                            .bg(cx.theme().title_bar)
                            .occlude()
                            .children(self.text_file_menu(cx))
                            .children(self.share_file_button(cx))
                            .child(self.application_menu(cx)),
                    )
                    .with_priority(2),
                )
            })
            .capture_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key != "escape"
                    || view.remote_dialog.is_some()
                    || window.has_active_dialog(cx)
                {
                    return;
                }
                if view.preview_origin.is_some()
                    || view.active_reader().is_some_and(|r| r.document.temporary)
                {
                    view.preview_task = None;
                    let origin = view.preview_origin.take();
                    if let Some(index) = view
                        .tabs
                        .iter()
                        .position(|tab| tab.as_reader().is_some_and(|r| r.document.temporary))
                    {
                        view.close_tab(index, window, cx);
                    }
                    if let Some(index) = origin.and_then(|origin| {
                        view.tabs
                            .iter()
                            .position(|tab| super::header::Target::from_tab(tab) == origin)
                    }) {
                        view.activate_tab(index, window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                if view.file_fullscreen {
                    view.set_file_fullscreen(false, window);
                    view.sidebar_window_width = 0.;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|v, _, w, cx| {
                    v.history_swipe = None;
                    v.navigate(false, w, cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|v, _, w, cx| {
                    v.history_swipe = None;
                    v.navigate(true, w, cx);
                    cx.stop_propagation();
                }),
            )
            .on_action(cx.listener(|v, _: &OpenSettings, window, cx| {
                v.show_settings(window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|v, _: &OpenThemes, window, cx| {
                v.show_themes(window, cx);
                cx.stop_propagation();
            }))
            .on_action(
                cx.listener(|v, _: &crate::app::actions::InspectFile, w, cx| {
                    if let Some(reader) = v.active_reader() {
                        reader.inspect(w, cx);
                    }
                }),
            )
            .on_action(
                cx.listener(|v, _: &crate::app::actions::FindInFiles, w, cx| {
                    v.search_contents(w, cx)
                }),
            )
            .on_action(
                cx.listener(|v, _: &crate::app::actions::CompareOpenFiles, w, cx| {
                    v.compare_open_files(w, cx)
                }),
            )
            .on_action(cx.listener(|v, _: &SearchWorkspace, w, cx| {
                v.search.update(cx, |search, cx| search.focus(w, cx));
                cx.notify();
            }))
            .on_action(
                cx.listener(|v, _: &gpui_kit::component::input::Search, window, cx| {
                    if let Some(reader) = v.active_reader() {
                        reader.find(window, cx);
                    }
                }),
            )
            .on_action(cx.listener(|v, _: &ToggleSidebar, _, cx| {
                v.sidebar_visible = !v.sidebar_visible;
                v.sidebar_window_width = 0.;
                cx.notify();
            }))
            .on_action(cx.listener(|v, _: &TogglePreview, w, cx| {
                if let Some(reader) = v.active_reader().filter(|reader| reader.can_preview()) {
                    let preview = reader.mode() != superfile_core::ReaderMode::Preview;
                    v.set_reader_preview(preview, w, cx);
                }
            }))
            .on_action(
                cx.listener(|v, _: &crate::app::actions::EditDocument, w, cx| {
                    if v.editing_locked || crate::app::workspace_editors_locked(cx) {
                        return;
                    }
                    if let Some(reader) = v.active.and_then(|i| v.tabs[i].as_reader_mut())
                        && reader.document.remote.is_none()
                        && reader.document.user_readonly
                    {
                        reader.set_user_readonly(false, false, cx);
                        reader.set_preview(false, cx);
                        reader.focus_source(w, cx);
                        cx.notify();
                    }
                }),
            )
            .on_action(cx.listener(|v, _: &ToggleWordWrap, w, cx| v.toggle_word_wrap(w, cx)))
            .on_action(
                cx.listener(|v, _: &gpui_kit::component::input::Copy, _, cx| {
                    if !v
                        .active_reader()
                        .is_some_and(|reader| reader.copy_image(cx))
                    {
                        cx.propagate();
                    }
                }),
            )
            .on_action(cx.listener(|v, _: &NextTab, w, cx| {
                if !v.tabs.is_empty() {
                    v.activate_tab((v.active.unwrap_or(0) + 1) % v.tabs.len(), w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &PreviousTab, w, cx| {
                if !v.tabs.is_empty() {
                    v.activate_tab(
                        (v.active.unwrap_or(0) + v.tabs.len() - 1) % v.tabs.len(),
                        w,
                        cx,
                    );
                }
            }))
            .on_action(cx.listener(|v, _: &NavigateBack, w, cx| v.navigate(false, w, cx)))
            .on_action(cx.listener(|v, _: &NavigateForward, w, cx| v.navigate(true, w, cx)))
            .on_action(cx.listener(|v, _: &CloseWorkspace, w, cx| {
                v.request_close_window(w, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|v, _: &AddFolder, w, cx| v.choose_add_folder(w, cx)))
            .on_action(cx.listener(|v, _: &NewFile, w, cx| v.choose_new_file(w, cx)))
            .on_action(cx.listener(|v, _: &OpenFile, w, cx| v.choose_path(false, w, cx)))
            .on_action(cx.listener(|v, _: &OpenFolder, w, cx| v.choose_path(true, w, cx)))
            .on_action(
                cx.listener(|v, _: &OpenRemote, w, cx| v.show_remote(None, false, false, w, cx)),
            )
            .on_action(cx.listener(|v, _: &ManageConnections, w, cx| {
                v.show_remote(None, true, false, w, cx)
            }))
            .on_action(cx.listener(|v, _: &Refresh, w, cx| v.refresh(w, cx)))
            .on_action(cx.listener(|v, _: &SaveFile, w, cx| v.save_active(w, cx)))
            .on_action(
                cx.listener(|v, _: &crate::app::actions::SaveFileAs, w, cx| {
                    v.save_as_active(w, cx)
                }),
            )
            .on_action(cx.listener(|v, _: &CloseWindow, w, cx| {
                if let Some(i) = v.active {
                    v.close_tab(i, w, cx);
                } else {
                    v.request_close_window(w, cx);
                }
                cx.stop_propagation();
            }))
            .child(body)
            .children(self.remote_dialog.clone())
            .when_some(notice, |view, (title, error, danger)| {
                view.child(
                    deferred(
                        v_flex()
                            .absolute()
                            .right(px(16.))
                            .bottom(px(16.))
                            .w(px(420.))
                            .max_w(relative(0.9))
                            .p_3()
                            .gap_2()
                            .rounded_lg()
                            .bg(cx.theme().background)
                            .border_1()
                            .border_color(cx.theme().border)
                            .shadow_lg()
                            .occlude()
                            .child(
                                h_flex()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(if danger {
                                                cx.theme().danger
                                            } else {
                                                cx.theme().foreground
                                            })
                                            .child(title),
                                    )
                                    .child(
                                        Button::new("dismiss-error")
                                            .ghost()
                                            .icon(
                                                Icon::new(gpui_kit::assets::IconName::X)
                                                    .size(px(14.)),
                                            )
                                            .tooltip(superfile_services::locale::tr(
                                                "Dismiss error",
                                            ))
                                            .accessibility_label(superfile_services::locale::tr(
                                                "Dismiss error",
                                            ))
                                            .on_click(cx.listener(|v, _, _, cx| {
                                                v.error = None;
                                                v.refresh_notice = None;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .id("workspace-error-message")
                                    .max_h(px(160.))
                                    .overflow_y_scroll()
                                    .text_sm()
                                    .whitespace_normal()
                                    .text_color(cx.theme().foreground)
                                    .child(error),
                            ),
                    )
                    .with_priority(2),
                )
            })
    }
}

impl Workspace {
    fn workspace_actions_button(&self, cx: &mut Context<Self>) -> AnyElement {
        Button::new("workspace-actions")
            .custom(
                ButtonCustomVariant::new(cx)
                    .foreground(cx.theme().muted_foreground)
                    .hover(cx.theme().foreground.opacity(0.04))
                    .active(cx.theme().foreground.opacity(0.08)),
            )
            .small()
            .icon(gpui_kit::assets::IconName::Plus)
            .tooltip(superfile_services::locale::tr("Add Folder to Workspace…"))
            .accessibility_label(superfile_services::locale::tr("Add Folder to Workspace…"))
            .dropdown_menu({
                let remote = superfile_services::remote::is_remote_id(&self.recent_id);
                let has_roots = !self.roots.is_empty();
                let owner = cx.entity().downgrade();
                move |menu, _, _| {
                    let file_owner = owner.clone();
                    let folder_owner = owner.clone();
                    let add_owner = owner.clone();
                    menu.item(
                        PopupMenuItem::new(superfile_services::locale::tr("New File"))
                            .disabled(remote)
                            .on_click(move |_, window, cx| {
                                let _ = file_owner
                                    .update(cx, |view, cx| view.choose_new_file(window, cx));
                            }),
                    )
                    .item(
                        PopupMenuItem::new(superfile_services::locale::tr("New Folder…"))
                            .disabled(remote || !has_roots)
                            .on_click(move |_, window, cx| {
                                let _ = folder_owner
                                    .update(cx, |view, cx| view.choose_new_folder(window, cx));
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new(superfile_services::locale::tr(
                            "Add Folder to Workspace…",
                        ))
                        .on_click(move |_, window, cx| {
                            let _ =
                                add_owner.update(cx, |view, cx| view.choose_add_folder(window, cx));
                        }),
                    )
                }
            })
            .into_any_element()
    }
}
