use super::PagedReader;
use gpui_kit::{
    component::{
        Disableable, Sizable,
        button::Button,
        h_flex,
        input::{Input, InputEvent, InputState},
    },
    *,
};
use superfile_services::{locale::tr, work::Cancellation};

pub(super) struct FileFind {
    input: Entity<InputState>,
    _subscription: Subscription,
    work: Option<Task<()>>,
    pattern: String,
    last: Option<u64>,
    status: Option<String>,
}

impl FileFind {
    pub(super) fn cancel(&mut self) {
        if self.work.take().is_some() {
            self.status = None;
        }
    }
}
impl PagedReader {
    pub(in crate::views::reader) fn can_find_file(&self) -> bool {
        self.page.source.supports_full_search()
    }

    pub(in crate::views::reader) fn find_in_active_source(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = &self.source_editor
            && editor.is_dirty()
        {
            editor
                .find
                .update(cx, |find, cx| find.show(false, window, cx));
        } else {
            self.show_file_find(window, cx);
        }
    }

    pub(in crate::views::reader) fn show_file_find(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let find = self.file_find.get_or_insert_with(|| {
            let input = cx.new(|cx| InputState::new(window, cx));
            let subscription =
                cx.subscribe_in(
                    &input,
                    window,
                    |view, input, event, window, cx| match event {
                        InputEvent::PressEnter { shift, .. } => view.find_file(*shift, window, cx),
                        InputEvent::Change => {
                            if let Some(find) = &mut view.file_find
                                && input.read(cx).value().as_ref() != find.pattern
                            {
                                find.last = None;
                                find.work = None;
                                find.status = None;
                                cx.notify();
                            }
                        }
                        _ => {}
                    },
                );
            FileFind {
                input,
                _subscription: subscription,
                work: None,
                pattern: String::new(),
                last: None,
                status: None,
            }
        });
        find.input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn find_file(&mut self, backwards: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some()
            || self.saving.get()
            || self
                .source_editor
                .as_ref()
                .is_some_and(|editor| editor.is_dirty())
        {
            return;
        }
        let Some(find) = &mut self.file_find else {
            return;
        };
        let query = find.input.read(cx).value().to_string();
        if query.is_empty() {
            return;
        }
        find.status = Some(tr("Searching…"));
        if find.pattern != query {
            find.last = None;
            find.pattern.clone_from(&query);
        }
        let offset = find.last.map_or(self.page.start, |found| {
            if backwards {
                found
            } else {
                found + query.len() as u64
            }
        });
        let source = self.page.source.clone();
        let revision = self.revision;
        let (cancel, guard) = Cancellation::task();
        let pattern = query.clone();
        let search = cx
            .background_executor()
            .spawn(async move { source.find_literal(&pattern, offset, backwards, &cancel) });
        find.work = Some(cx.spawn_in(window, async move |view, cx| {
            let _guard = guard;
            let result = search.await;
            let _ = view.update_in(cx, |view, window, cx| {
                let Some(find) = &mut view.file_find else {
                    return;
                };
                find.work = None;
                find.status = None;
                if view.revision != revision || find.input.read(cx).value().as_ref() != query {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(Some(offset)) => {
                        find.last = Some(offset);
                        // Prefetch can start while the search is running. Seeking
                        // replaces that window, so its prefetch can be cancelled.
                        if view.continuous.is_some() {
                            view.task = None;
                        }
                        view.reveal_offset(offset, 0..query.len(), window, cx);
                    }
                    Ok(None) => find.status = Some(tr("No matches")),
                    Err(error) => find.status = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn file_find_bar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let find = self.file_find.as_ref()?;
        let busy = find.work.is_some()
            || self.task.is_some()
            || self
                .source_editor
                .as_ref()
                .is_some_and(|editor| editor.is_dirty());
        crate::views::sync_input_placeholder(&find.input, tr("Find in file"), window, cx);
        Some(
            h_flex()
                .px_2()
                .gap_1()
                .w_full()
                .child(Input::new(&find.input).small().flex_1())
                .child(
                    Button::new("page-find-prev")
                        .small()
                        .label(tr("Previous"))
                        .disabled(busy)
                        .on_click(
                            cx.listener(|view, _, window, cx| view.find_file(true, window, cx)),
                        ),
                )
                .child(
                    Button::new("page-find-next")
                        .small()
                        .label(tr("Next"))
                        .disabled(busy)
                        .on_click(
                            cx.listener(|view, _, window, cx| view.find_file(false, window, cx)),
                        ),
                )
                .children(find.status.clone())
                .child(
                    Button::new("page-find-close")
                        .small()
                        .label(tr("Close"))
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.file_find = None;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }
}
