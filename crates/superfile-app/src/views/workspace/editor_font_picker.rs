use crate::app::{editor_font, updates};
use gpui_kit::{
    component::{
        Disableable, IndexPath, Sizable,
        button::Button,
        h_flex,
        select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
    },
    *,
};
use std::rc::Rc;
use superfile_services::locale::tr;

#[derive(Clone)]
struct Choice {
    family: Option<SharedString>,
    missing: Option<&'static str>,
}

impl SelectItem for Choice {
    type Value = Option<SharedString>;

    fn title(&self) -> SharedString {
        if let Some(name) = self.missing {
            tr("{font} (not installed)").replace("{font}", name).into()
        } else {
            self.family
                .clone()
                .unwrap_or_else(|| tr("Default editor font").into())
        }
    }

    fn value(&self) -> &Self::Value {
        &self.family
    }

    fn disabled(&self) -> bool {
        self.missing.is_some()
    }
}

fn choices(families: &[SharedString]) -> Vec<Choice> {
    std::iter::once(Choice {
        family: None,
        missing: None,
    })
    .chain(editor_font::PREFERRED.into_iter().map(|name| {
        let family = families
            .iter()
            .find(|family| family.eq_ignore_ascii_case(name));
        Choice {
            family: family.cloned(),
            missing: family.is_none().then_some(name),
        }
    }))
    .chain(
        families
            .iter()
            .filter(|family| {
                !editor_font::PREFERRED
                    .iter()
                    .any(|name| family.eq_ignore_ascii_case(name))
            })
            .map(|family| Choice {
                family: Some(family.clone()),
                missing: None,
            }),
    )
    .collect()
}

type FontSelect = SelectState<SearchableVec<Choice>>;

pub(super) struct EditorFontPicker {
    select: Entity<FontSelect>,
    families: Rc<[SharedString]>,
    _selection: Subscription,
}

impl EditorFontPicker {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let families = editor_font::choices(cx);
        let choices = choices(&families);
        let index = choices.iter().position(|choice| {
            !choice.disabled() && choice.family.as_ref() == editor_font::selected(cx)
        });
        let select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(choices),
                index.map(IndexPath::new),
                window,
                cx,
            )
            .searchable(true)
        });
        let selection = cx.subscribe(
            &select,
            |_, _, event: &SelectEvent<SearchableVec<Choice>>, cx| {
                if let SelectEvent::Confirm(Some(family)) = event {
                    editor_font::select(family.clone(), cx);
                }
            },
        );
        Self {
            select,
            families,
            _selection: selection,
        }
    }
}

impl Render for EditorFontPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let families = editor_font::choices(cx);
        let selected = editor_font::selected(cx).cloned();
        let items_changed =
            !Rc::ptr_eq(&families, &self.families) && families.as_ref() != self.families.as_ref();
        if items_changed || self.select.read(cx).selected_value() != Some(&selected) {
            self.select.update(cx, |select, cx| {
                if items_changed {
                    select.set_items(SearchableVec::new(choices(&families)), window, cx);
                }
                select.set_selected_value(&selected, window, cx);
            });
            self.families = families;
        }
        let busy = updates::busy(cx) || editor_font::importing(cx);
        h_flex()
            .gap_2()
            .child(
                Select::new(&self.select)
                    .id("settings-editor-font")
                    .accessibility_label(tr("Editor font"))
                    .search_placeholder(tr("Search fonts…"))
                    .disabled(busy)
                    .small()
                    .w(px(168.)),
            )
            .child(
                Button::new("import-editor-font")
                    .small()
                    .disabled(busy)
                    .label(tr("Import Font…"))
                    .on_click(|_, _, cx| editor_font::import(cx)),
            )
    }
}
