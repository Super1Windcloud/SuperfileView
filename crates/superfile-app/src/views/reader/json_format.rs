use crate::app::reader_jobs::{self, JobClass, Priority};
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, Sizable, WindowExt,
        button::Button,
        h_flex,
        input::EditorState,
        menu::{PopupMenu, PopupMenuItem},
        native_menu::NativeMenu,
        notification::Notification,
    },
    *,
};
use superfile_services::locale::tr;

actions!(structured_document, [OpenGraph, FormatJson]);

#[derive(Clone, Copy)]
pub(super) struct JsonMenu {
    graph_disabled: bool,
    format_disabled: Option<bool>,
}

impl JsonMenu {
    pub(super) fn native(self, menu: NativeMenu) -> NativeMenu {
        let menu = menu.separator().menu_with_disabled(
            tr("Interactive graph"),
            self.graph_disabled,
            Box::new(OpenGraph),
        );
        match self.format_disabled {
            Some(disabled) => menu.menu_with_disabled(tr("Format"), disabled, Box::new(FormatJson)),
            None => menu,
        }
    }

    pub(super) fn popup(self, menu: PopupMenu, controls: WeakEntity<JsonFormat>) -> PopupMenu {
        let graph = controls.clone();
        let menu = menu.item(
            PopupMenuItem::new(tr("Interactive graph"))
                .disabled(self.graph_disabled)
                .on_click(move |_, window, cx| {
                    let _ = graph.update(cx, |view, cx| view.toggle_graph(window, cx));
                }),
        );
        match self.format_disabled {
            Some(disabled) => menu.item(
                PopupMenuItem::new(tr("Format"))
                    .disabled(disabled)
                    .on_click(move |_, window, cx| {
                        let _ = controls.update(cx, |view, cx| view.format(window, cx));
                    }),
            ),
            None => menu,
        }
    }
}

pub(super) struct JsonFormat {
    editor: Option<Entity<EditorState>>,
    path: std::path::PathBuf,
    pub(super) menu_only: bool,
    graph: Option<Entity<super::xmind::GraphReader>>,
    pub(super) visible: bool,
    focus: Option<FocusHandle>,
    pub(super) blocked: bool,
    graph_task: Option<Task<()>>,
    cancel: Option<superfile_services::work::CancelOnDrop>,
    task: Option<Task<()>>,
    error: Option<String>,
}
impl JsonFormat {
    pub fn new(path: std::path::PathBuf, editor: Option<Entity<EditorState>>) -> Self {
        let menu_only =
            superfile_services::documents::presentation::TextPresentation::for_path(&path)
                .json_dialect
                .is_some()
                || superfile_services::json::can_format(&path);
        Self {
            editor,
            path,
            menu_only,
            graph: None,
            visible: false,
            focus: None,
            blocked: false,
            graph_task: None,
            cancel: None,
            task: None,
            error: None,
        }
    }
    pub(super) fn menu(&self, cx: &App) -> Option<JsonMenu> {
        (self.menu_only && !self.visible).then(|| JsonMenu {
            graph_disabled: self.blocked,
            format_disabled: self
                .editor
                .as_ref()
                .filter(|_| superfile_services::json::can_format(&self.path))
                .map(|editor| {
                    self.task.is_some()
                        || !editor.read(cx).context_menu_capabilities().is_editable()
                }),
        })
    }
    pub(super) fn close_graph(&mut self) {
        self.visible = false;
        self.graph = None;
        self.cancel = None;
        self.graph_task = None;
    }

    pub(super) fn format(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.clone() else {
            return;
        };
        if !superfile_services::json::can_format(&self.path)
            || self.task.is_some()
            || !editor.read(cx).context_menu_capabilities().is_editable()
        {
            return;
        }
        let original = editor.read(cx).value().to_string();
        let requested = original.clone();
        let path = self.path.clone();
        self.error = None;
        let (cancel, guard) = superfile_services::work::Cancellation::task();
        let work = reader_jobs::run(
            cx.background_executor().clone(),
            JobClass::Projection,
            Priority::Interactive,
            cancel,
            move |cancel| superfile_services::json::format_source(&requested, &path, cancel),
        );
        self.task = Some(cx.spawn_in(window, async move |view, cx| {
            let _guard = guard;
            let result = work.await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.task = None;
                match result {
                    Ok(formatted) => {
                        // Do not overwrite typing or a new read-only state while work ran.
                        let Some(editor_entity) = view.editor.clone() else {
                            return;
                        };
                        let editor = editor_entity.read(cx);
                        if editor.value().as_ref() == original
                            && editor.context_menu_capabilities().is_editable()
                        {
                            if formatted != original {
                                editor_entity.update(cx, |editor, cx| {
                                    editor.replace_all(formatted, window, cx)
                                });
                            }
                        } else {
                            view.error = Some(tr("Content changed; click Format again."));
                        }
                    }
                    Err(error) => view.error = Some(format!("{}: {error}", tr("Invalid JSON"))),
                }
                if view.menu_only
                    && let Some(error) = view.error.take()
                {
                    window.push_notification(Notification::error(error), cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}
impl JsonFormat {
    pub(super) fn toggle_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.visible {
            self.close_graph();
            if let Some(editor) = &self.editor {
                editor.update(cx, |editor, cx| editor.focus(window, cx));
            }
            cx.notify();
            return;
        }
        if self.blocked {
            return;
        }
        self.visible = true;
        let focus = self.focus.get_or_insert_with(|| cx.focus_handle());
        window.focus(focus, cx);
        self.error = None;
        self.graph = None;
        let text = self
            .editor
            .as_ref()
            .map(|editor| editor.read(cx).value().to_string());
        let original = text.clone();
        let path = self.path.clone();
        let (cancel, guard) = superfile_services::work::Cancellation::task();
        self.cancel = Some(guard);
        let work = reader_jobs::run(
            cx.background_executor().clone(),
            JobClass::Projection,
            Priority::Interactive,
            cancel,
            move |cancel| superfile_services::graph::read(&path, text, cancel),
        );
        self.graph_task = Some(cx.spawn(async move |view, cx| {
            let result = work.await;
            let _ = view.update(cx, |view, cx| {
                view.graph_task = None;
                view.cancel = None;
                if !view.visible { return; }
                if let (Some(editor), Some(original)) = (&view.editor, original)
                    && editor.read(cx).value().as_ref() != original {
                        view.error = Some(tr("Content changed; reopen the graph."));
                        cx.notify();
                        return;
                }
                match result {
                    Ok(document) => view.graph = Some(cx.new(|_| super::xmind::GraphReader::embedded(document, super::host()))),
                    Err(_) => view.error = Some(tr("Cannot visualize this content. Check syntax or use Source for larger files.")),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}
impl Render for JsonFormat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.menu_only && !self.visible {
            return div().into_any_element();
        }
        let mut buttons = h_flex().gap_2().items_center().child(
            Button::new("graph-mode")
                .small()
                .disabled(self.blocked && !self.visible)
                .label(tr(if self.visible {
                    "Back to document"
                } else {
                    "Interactive graph"
                }))
                .on_click(cx.listener(|view, _, window, cx| view.toggle_graph(window, cx))),
        );
        if let Some(graph) = self.graph.clone().filter(|_| self.visible) {
            for (id, label, action) in [
                ("graph-out", "−", 0),
                ("graph-in", "+", 1),
                ("graph-reset", "Reset view", 2),
                ("graph-fold", "Collapse all", 3),
                ("graph-expand", "Expand all", 4),
                ("graph-copy", "Copy", 5),
            ] {
                let graph = graph.clone();
                buttons = buttons.child(Button::new(id).small().label(tr(label)).on_click(
                    move |_, _, cx| {
                        graph.update(cx, |graph, cx| match action {
                            0 => graph.change_zoom(-0.1, cx),
                            1 => graph.change_zoom(0.1, cx),
                            2 => graph.reset_view(cx),
                            3 => graph.fold_all(true, cx),
                            4 => graph.fold_all(false, cx),
                            _ => graph.copy_selected(cx),
                        });
                    },
                ));
            }
        }
        if self.blocked && !self.visible {
            buttons = buttons.child(
                div()
                    .text_sm()
                    .child(tr("Save changes before visualizing paged content.")),
            );
        }
        if let Some(error) = self.error.clone() {
            buttons = buttons.child(
                div()
                    .max_w(px(480.))
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(error),
            );
        }
        let toolbar = super::controls::floating("structured-controls", buttons, cx);
        if !self.visible {
            return toolbar.into_any_element();
        }
        let focus = self.focus.get_or_insert_with(|| cx.focus_handle()).clone();
        div()
            .track_focus(&focus)
            .absolute()
            .inset_0()
            .bg(super::editor_paper(cx))
            .child(match &self.graph {
                Some(graph) => graph.clone().into_any_element(),
                None if self.graph_task.is_some() => super::preview_loading(cx),
                None => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_6()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.error.clone().unwrap_or_default())
                    .into_any_element(),
            })
            .child(toolbar)
            .into_any_element()
    }
}
