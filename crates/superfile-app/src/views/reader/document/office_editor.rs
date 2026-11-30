use super::DocumentReader;
#[cfg(test)]
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, Sizable,
        button::Button,
        h_flex,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        v_flex,
    },
    prelude::FluentBuilder,
    *,
};
use std::{cell::Cell, path::PathBuf, rc::Rc, sync::Arc};
use superfile_services::{
    locale::tr,
    office_edit::{self, Package, Part},
    work::Cancellation,
};

pub(super) fn open(
    path: PathBuf,
    owner: WeakEntity<DocumentReader>,
    pending_input: Rc<Cell<bool>>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| Form::new(path, owner, pending_input, window, cx));
    let content = view.clone();
    crate::views::dialog_drag::open(window, cx, move |dialog, window, cx, drag| {
        let accept_cancel = content.clone();
        let size = window.viewport_size();
        dialog
            .title(crate::views::dialog_drag::title(
                drag,
                tr("Edit original document"),
                cx,
            ))
            .on_cancel(move |_, _, cx| {
                accept_cancel.update(cx, |form, cx| {
                    if form.field_changed(cx) && !form.saving {
                        form.error =
                            Some(tr("Save or cancel the document field edit before closing."));
                        cx.notify();
                    }
                    !form.saving && !form.field_changed(cx)
                })
            })
            .width((size.width - px(32.)).clamp(px(200.), px(720.)))
            .child(
                div()
                    .h((size.height - px(140.)).clamp(px(180.), px(540.)))
                    .child(content.clone()),
            )
    });
}

struct Form {
    owner: WeakEntity<DocumentReader>,
    package: Option<Arc<Package>>,
    part: Option<Arc<Part>>,
    at: usize,
    selected: Option<usize>,
    query: Entity<InputState>,
    value: Entity<TextareaState>,
    visible: Vec<usize>,
    scroll: UniformListScrollHandle,
    task: Option<Task<()>>,
    saving: bool,
    error: Option<String>,
    pending_input: Rc<Cell<bool>>,
    _subscriptions: [Subscription; 2],
}

impl Form {
    fn new(
        path: PathBuf,
        owner: WeakEntity<DocumentReader>,
        pending_input: Rc<Cell<bool>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx));
        let value = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 10));
        let value_subscription = cx.observe(&value, |form, _, cx| {
            form.pending_input.set(form.field_changed(cx))
        });
        let subscription = cx.subscribe(&query, |form, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                form.filter(cx);
            }
        });
        let mut form = Self {
            owner,
            package: None,
            part: None,
            at: 0,
            selected: None,
            query,
            value,
            visible: vec![],
            scroll: UniformListScrollHandle::new(),
            task: None,
            saving: false,
            error: None,
            pending_input,
            _subscriptions: [subscription, value_subscription],
        };
        form.open_package(path, 0, cx);
        form
    }

    fn open_package(&mut self, path: PathBuf, at: usize, cx: &mut Context<Self>) {
        self.package = None;
        self.part = None;
        self.selected = None;
        self.pending_input.set(false);
        let (cancel, guard) = Cancellation::task();
        let work = cx
            .background_executor()
            .spawn(async move { office_edit::open(&path, &cancel) });
        self.task = Some(cx.spawn(async move |form, cx| {
            let _guard = guard;
            let result = work.await;
            let _ = form.update(cx, |form, cx| {
                form.task = None;
                match result {
                    Ok(package) => {
                        form.package = Some(Arc::new(package));
                        form.load(at, cx);
                    }
                    Err(err) => form.error = Some(format!("{err:#}")),
                }
                cx.notify();
            });
        }));
    }

    fn load(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(package) = self.package.clone() else {
            return;
        };
        if index >= package.parts.len() {
            return;
        }
        self.at = index;
        self.part = None;
        self.selected = None;
        self.pending_input.set(false);
        self.visible.clear();
        self.error = None;
        let (cancel, guard) = Cancellation::task();
        let work = cx
            .background_executor()
            .spawn(async move { package.part(index, &cancel) });
        self.task = Some(cx.spawn(async move |form, cx| {
            let _guard = guard;
            let result = work.await;
            let _ = form.update(cx, |form, cx| {
                form.task = None;
                match result {
                    Ok(part) => {
                        form.part = Some(Arc::new(part));
                        form.filter(cx);
                    }
                    Err(err) => form.error = Some(format!("{err:#}")),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn filter(&mut self, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value();
        self.visible = self.part.as_ref().map_or_else(Vec::new, |part| {
            part.fields
                .iter()
                .enumerate()
                .filter(|(_, f)| {
                    f.label.contains(query.as_ref()) || f.value.contains(query.as_ref())
                })
                .map(|(index, _)| index)
                .collect()
        });
        self.scroll = UniformListScrollHandle::new();
        cx.notify();
    }
    fn field_changed(&self, cx: &App) -> bool {
        self.selected
            .and_then(|index| self.part.as_ref()?.fields.get(index))
            .is_some_and(|field| self.value.read(cx).value().as_ref() != field.value.as_str())
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(owner), Some(package), Some(part), Some(index)) = (
            self.owner.upgrade(),
            self.package.clone(),
            self.part.clone(),
            self.selected,
        ) else {
            return;
        };
        if owner.read(cx).office_locked
            || owner.read(cx).office_writing.get()
            || self.task.is_some()
        {
            return;
        }
        let Some(authorization) = owner.read(cx).office_guard.clone() else {
            return;
        };
        let permission = owner.read(cx).office_permission.clone();
        let writing = owner.read(cx).office_writing.clone();
        writing.set(true);
        self.saving = true;
        let (cancel, guard) = Cancellation::task();
        let cancel = cancel.linked(&permission);
        let value = self.value.read(cx).value().to_string();
        self.error = None;
        let work = cx
            .background_executor()
            .spawn(async move { package.save(&part, index, &value, &cancel) });
        let form = cx.entity();
        let write = cx.spawn_in(window, async move |_, cx| {
            let _guard = (guard, authorization);
            let result = work.await;
            writing.set(false);
            let _ = form.update_in(cx, |form, _, cx| {
                form.saving = false;
                match result {
                    Ok(()) => {
                        if let Some(owner) = form.owner.upgrade() {
                            let path = owner.read(cx).path.clone();
                            owner.update(cx, |doc, cx| doc.reload_office(cx));
                            form.open_package(path, form.at, cx);
                        }
                    }
                    Err(err) => form.error = Some(format!("{err:#}")),
                }
                cx.notify();
            });
        });
        owner.update(cx, |doc, cx| {
            doc.office_write = Some(write);
            cx.notify();
        });
        cx.notify();
    }
}

impl Drop for Form {
    fn drop(&mut self) {
        self.pending_input.set(false);
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.task.is_some() || self.saving;
        let mut body = v_flex().size_full().min_h_0().gap_2();
        if let Some(package) = &self.package {
            body = body.child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("office-prev-part")
                            .label(tr("Previous"))
                            .disabled(busy || self.selected.is_some() || self.at == 0)
                            .on_click(cx.listener(|form, _, _, cx| {
                                form.load(form.at.saturating_sub(1), cx)
                            })),
                    )
                    .child(div().min_w_0().flex_1().truncate().child(format!(
                        "{} / {} · {}",
                        self.at + 1,
                        package.parts.len(),
                        package.part_label(self.at)
                    )))
                    .child(
                        Button::new("office-next-part")
                            .label(tr("Next page"))
                            .disabled(
                                busy || self.selected.is_some()
                                    || self.at + 1 >= package.parts.len(),
                            )
                            .on_click(cx.listener(|form, _, _, cx| form.load(form.at + 1, cx))),
                    ),
            );
        }
        let editable = self
            .owner
            .upgrade()
            .is_some_and(|owner| !owner.read(cx).office_locked);
        body = body.when_some(self.error.clone(), |body, err| {
            body.child(div().text_sm().text_color(cx.theme().danger).child(err))
        });
        if busy {
            return body.child(tr("Loading…")).into_any_element();
        }
        let Some(part) = self.part.clone() else {
            return body.into_any_element();
        };
        if let Some(index) = self.selected {
            return body
                .child(part.fields[index].label.clone())
                .child(Textarea::new(&self.value).aria_label(tr("Edit original document")))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("office-cancel-field")
                                .label(tr("Cancel"))
                                .on_click(cx.listener(|form, _, _, cx| {
                                    form.selected = None;
                                    form.pending_input.set(false);
                                    form.error = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("office-save-field")
                                .label(tr("Save"))
                                .disabled(!editable)
                                .on_click(cx.listener(|form, _, window, cx| form.save(window, cx))),
                        ),
                )
                .into_any_element();
        }
        body.child(
            h_flex()
                .gap_2()
                .child(tr("Filter"))
                .child(Input::new(&self.query).small().flex_1()),
        )
        .when(self.visible.is_empty(), |body| {
            body.child(tr("No editable values in this selection."))
        })
        .child(
            uniform_list(
                "office-fields",
                self.visible.len(),
                cx.processor(|form, range: std::ops::Range<usize>, _, cx| {
                    let part = form.part.as_ref().unwrap();
                    range
                        .map(|row| {
                            let index = form.visible[row];
                            let field = &part.fields[index];
                            let element =
                                h_flex()
                                    .id(("office-value", index))
                                    .h(px(32.))
                                    .gap_2()
                                    .cursor_pointer()
                                    .child(div().w(px(112.)).truncate().child(field.label.clone()))
                                    .child(
                                        div().min_w_0().flex_1().truncate().child(
                                            field.value.chars().take(160).collect::<String>(),
                                        ),
                                    )
                                    .on_click(cx.listener(move |form, _, window, cx| {
                                        let field = &form.part.as_ref().unwrap().fields[index];
                                        form.value.update(cx, |input, cx| {
                                            input.set_value(field.value.clone(), window, cx);
                                            input.set_selected_range(0..field.value.len(), cx);
                                            input.focus(window, cx);
                                        });
                                        form.selected = Some(index);
                                        form.error = None;
                                        cx.notify();
                                    }));
                            #[cfg(test)]
                            let element = element.test_support();
                            element
                        })
                        .collect()
                }),
            )
            .track_scroll(&self.scroll)
            .flex_1()
            .min_h_0(),
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::DocumentReader;
    use crate::views::reader::{
        contract::ReaderPersistence, document::DocumentSurface, surface::ReaderSurface,
    };
    use gpui_kit::{AppContext, TestAppContext, WindowOptions, test::TestWindowExt};
    use std::{fs::File, io::Write};
    use superfile_services::office_edit;

    #[gpui_kit::test]
    fn wide_docx_preview_opens_edit_dialog_and_reloads_the_saved_cell(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wide.docx");
        let cells = (0..16)
            .map(|n| format!("<w:tc><w:p><w:r><w:t>Cell{n}</w:t></w:r></w:p></w:tc>"))
            .collect::<String>();
        let columns = "<w:gridCol w:w='1440'/>".repeat(16);
        let xml = format!(
            "<w:document xmlns:w='http://schemas.openxmlformats.org/wordprocessingml/2006/main'><w:body><w:tbl><w:tblGrid>{columns}</w:tblGrid><w:tr>{cells}</w:tr></w:tbl></w:body></w:document>"
        );
        let mut package = zip::ZipWriter::new(File::create(&path).unwrap());
        for (name, text) in [
            (
                "[Content_Types].xml",
                "<Types xmlns='http://schemas.openxmlformats.org/package/2006/content-types'><Override PartName='/word/document.xml' ContentType='application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml'/></Types>",
            ),
            (
                "_rels/.rels",
                "<Relationships xmlns='http://schemas.openxmlformats.org/package/2006/relationships'><Relationship Id='rId1' Type='http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument' Target='word/document.xml'/></Relationships>",
            ),
            ("word/document.xml", &xml),
        ] {
            package
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            package.write_all(text.as_bytes()).unwrap();
        }
        drop(package.finish().unwrap());
        let (window, reader) = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|cx| DocumentReader::new(path.clone(), false, false, cx))
            })
            .unwrap()
        });
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            assert!(
                reader.read(cx).word.is_some(),
                "wide table should open in continuous Word layout"
            );
            window.render_frame(cx);
            window.click("edit-office-original", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(("office-value", 1usize), cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.simulate_input(window, "Updated");
        let write = cx
            .update_window(window, |_, window, cx| {
                let surface = DocumentSurface::new(reader.clone(), cx);
                window.click("office-save-field", cx);
                assert!(surface.is_persisting());
                surface.set_write_locked(true, cx);
                surface
                    .take_write(cx)
                    .expect("shutdown can drain the accepted save")
            })
            .unwrap();
        cx.run_until_parked();
        assert!(!cx.update(|cx| DocumentSurface::new(reader.clone(), cx).is_persisting()));
        drop(write);
        let parsed = office_edit::open(&path, &Default::default())
            .unwrap()
            .part(0, &Default::default())
            .unwrap();
        assert_eq!(parsed.fields.len(), 16);
        assert_eq!(parsed.fields[0].value, "Cell0");
        assert_eq!(parsed.fields[1].value, "Updated");
        assert!(cx.update(|cx| reader.read(cx).word.is_some()));
    }
}
