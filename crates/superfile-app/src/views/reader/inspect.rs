use super::{Reader, Renderer, paged::PagedReader};
use gpui_kit::{
    component::{ActiveTheme, Disableable, Sizable, button::Button, h_flex, v_flex},
    prelude::FluentBuilder,
    *,
};
use std::path::PathBuf;
use superfile_services::locale::tr;

struct Inspector {
    path: PathBuf,
    local: bool,
    mode: String,
    access: &'static str,
    bytes: Option<Entity<PagedReader>>,
    task: Option<Task<()>>,
    error: Option<String>,
}

impl Reader {
    pub(crate) fn inspect(&self, window: &mut Window, cx: &mut App) {
        let mode = match &self.renderer {
            Renderer::Surface(surface) => surface.file_detail(cx).unwrap_or_else(|| {
                tr(if surface.is_unavailable() {
                    "Preview unavailable"
                } else {
                    "Read-only preview"
                })
            }),
            Renderer::Paged { view, .. } => view.read(cx).mode_detail(),
            _ if self.mode() == superfile_core::ReaderMode::Preview => tr("Preview"),
            _ => tr("Source"),
        };
        let access = if self
            .editor()
            .is_some_and(|s| s.read(cx).context_menu_capabilities().is_editable())
        {
            "Editable"
        } else if let Renderer::Surface(surface) = &self.renderer {
            surface.edit_hint(cx).unwrap_or("Read-only preview")
        } else {
            "Read-only preview"
        };
        let path = self.document.path.clone();
        let title = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let local = self.document.remote.is_none() && self.document.draft_directory.is_none();
        let inspector = cx.new(|_| Inspector {
            path,
            local,
            mode,
            access,
            bytes: None,
            task: None,
            error: None,
        });
        crate::views::dialog_drag::open(window, cx, move |dialog, window, cx, drag| {
            dialog
                .title(crate::views::dialog_drag::title(drag, title.clone(), cx))
                .width((window.viewport_size().width - px(24.)).min(px(860.)))
                .child(
                    div()
                        .h((window.viewport_size().height * 0.64).max(px(180.)))
                        .child(inspector.clone()),
                )
        });
    }
}

impl Inspector {
    fn load_bytes(&mut self, cx: &mut Context<Self>) {
        if !self.local || self.task.is_some() {
            return;
        }
        self.error = None;
        let path = self.path.clone();
        let (cancel, guard) = superfile_services::work::Cancellation::task();
        self.task = Some(cx.spawn(async move |view, cx| {
            let _guard = guard;
            let result = cx
                .background_executor()
                .spawn(async move {
                    superfile_services::paged::read_binary_page_cancellable(&path, 0, &cancel)
                })
                .await;
            let _ = view.update(cx, |v, cx| {
                match result {
                    Ok(page) => v.bytes = Some(cx.new(|_| PagedReader::readonly(page))),
                    Err(error) => v.error = Some(error.to_string()),
                }
                v.task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn open_default(&mut self, cx: &mut Context<Self>) {
        if !self.local || !can_open_document(&self.path) || self.task.is_some() {
            return;
        }
        let path = self.path.clone();
        self.task = Some(cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { superfile_services::platform::open(path) })
                .await;
            let _ = view.update(cx, |v, cx| {
                v.error = result.err().map(|err| err.to_string());
                v.task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }
}

fn can_open_document(path: &std::path::Path) -> bool {
    use superfile_services::{books, preview};
    preview::supports(path)
        || books::supports(path)
        || path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "txt" | "md" | "csv" | "tsv" | "json" | "json5" | "xml" | "yaml" | "toml"
            )
        })
}

impl Render for Inspector {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .child(self.path.to_string_lossy().into_owned()),
            )
            .child(format!("{} · {}", self.mode, tr(self.access)))
            .when(self.local, |v| {
                v.child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            Button::new("inspect-bytes")
                                .small()
                                .label(tr("File bytes"))
                                .disabled(self.task.is_some())
                                .on_click(cx.listener(|v, _, _, cx| v.load_bytes(cx))),
                        )
                        .when(can_open_document(&self.path), |bar| {
                            bar.child(
                                Button::new("inspect-system")
                                    .small()
                                    .label(tr("Open in default application"))
                                    .disabled(self.task.is_some())
                                    .on_click(cx.listener(|v, _, _, cx| v.open_default(cx))),
                            )
                        })
                        .child(
                            Button::new("inspect-reveal")
                                .small()
                                .label(tr("Show in file manager"))
                                .on_click(cx.listener(|v, _, _, cx| cx.reveal_path(&v.path))),
                        ),
                )
            })
            .children(
                self.error
                    .clone()
                    .map(|e| div().text_color(cx.theme().danger).child(e)),
            )
            .children(
                self.bytes
                    .as_ref()
                    .map(|view| div().flex_1().min_h_0().child(view.clone())),
            )
    }
}
