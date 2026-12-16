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
    snapshot: Option<Result<super::sharing::ShareSource, String>>,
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
        let local = self.document.remote.is_none() && self.document.draft_directory.is_none();
        let snapshot = if !local || self.is_dirty() {
            Some(self.share_source(cx).map_err(|error| error.to_string()))
        } else {
            None
        };
        let path = if self.document.draft_directory.is_some() {
            PathBuf::from(self.title.as_ref())
        } else {
            self.document.path.clone()
        };
        let title = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let inspector = cx.new(|_| Inspector {
            path,
            snapshot,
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
    fn run(&mut self, action: InspectAction, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        let path = self.path.clone();
        let source = if self.local && !matches!(action, InspectAction::Bytes) {
            None
        } else {
            self.snapshot.clone()
        };
        self.error = None;
        let (cancel, guard) = superfile_services::work::Cancellation::task();
        self.task = Some(cx.spawn(async move |view, cx| {
            let _guard = guard;
            let result = cx
                .background_executor()
                .spawn(async move {
                    let source = source.transpose().map_err(anyhow::Error::msg)?;
                    if matches!(action, InspectAction::Bytes) {
                        let page = match source {
                            Some(source) => source.read_bytes(&cancel)?,
                            None => superfile_services::paged::read_binary_page_cancellable(
                                &path, 0, &cancel,
                            )?,
                        };
                        return Ok::<_, anyhow::Error>((Some(page), path, None));
                    }
                    let file = source.map(|s| s.prepare(&cancel)).transpose()?;
                    let target = file.as_ref().map_or(path.as_path(), |file| file.path());
                    if matches!(action, InspectAction::Open) {
                        anyhow::ensure!(can_open_document(target), "Unsupported document type");
                        superfile_services::platform::open(target)?;
                    }
                    Ok((None, target.to_path_buf(), file))
                })
                .await;
            let _ = view.update(cx, |v, cx| {
                match result {
                    Ok((Some(page), _, _)) => {
                        v.bytes = Some(cx.new(|_| PagedReader::readonly(page)));
                    }
                    Ok((None, path, file)) => {
                        if matches!(action, InspectAction::Reveal) {
                            cx.reveal_path(&path);
                        }
                        if let Some(file) = file {
                            file.keep();
                        }
                    }
                    Err(error) => v.error = Some(error.to_string()),
                }
                v.task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }
}

#[derive(Clone, Copy)]
enum InspectAction {
    Bytes,
    Open,
    Reveal,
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
            .when(!self.local, |v| {
                v.child(tr(
                    "External actions use a temporary copy of the current contents.",
                ))
            })
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("inspect-bytes")
                            .small()
                            .label(tr("File bytes"))
                            .disabled(self.task.is_some())
                            .on_click(cx.listener(|v, _, _, cx| v.run(InspectAction::Bytes, cx))),
                    )
                    .when(
                        can_open_document(
                            self.snapshot
                                .as_ref()
                                .and_then(|source| source.as_ref().ok())
                                .map_or(self.path.as_path(), |s| std::path::Path::new(&s.name)),
                        ),
                        |bar| {
                            bar.child(
                                Button::new("inspect-system")
                                    .small()
                                    .label(tr("Open in default application"))
                                    .disabled(self.task.is_some())
                                    .on_click(
                                        cx.listener(|v, _, _, cx| v.run(InspectAction::Open, cx)),
                                    ),
                            )
                        },
                    )
                    .child(
                        Button::new("inspect-reveal")
                            .small()
                            .label(tr("Show in file manager"))
                            .disabled(self.task.is_some())
                            .on_click(cx.listener(|v, _, _, cx| v.run(InspectAction::Reveal, cx))),
                    ),
            )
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
