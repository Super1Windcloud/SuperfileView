use super::*;

impl Reader {
    pub fn can_find(&self, cx: &App) -> bool {
        if self.projection.as_ref().is_some_and(Projection::visible) {
            return self
                .projection
                .as_ref()
                .is_some_and(|view| view.find(false, cx));
        }
        match &self.renderer {
            Renderer::Surface(view) => view.can_find(cx),
            Renderer::Paged {
                html: Some((view, true)),
                ..
            } => view.read(cx).can_find(),
            Renderer::Paged { view, .. } => view.read(cx).can_find_file(),
            _ => self.source().is_some(),
        }
    }

    pub fn find(&self, window: &mut Window, cx: &mut App) {
        if !self.can_find(cx) {
            return;
        }
        if let Some(view) = &self.projection
            && view.visible()
        {
            view.find(true, cx);
            return;
        }
        match &self.renderer {
            Renderer::Surface(view) => {
                view.find(window, cx);
                return;
            }
            Renderer::Paged {
                html: Some((view, true)),
                ..
            } => {
                view.update(cx, |view, cx| view.show_find(window, cx));
                return;
            }
            Renderer::Paged { view, .. } => {
                view.update(cx, |view, cx| view.find_in_active_source(window, cx));
                return;
            }
            _ => {}
        }
        let find = match &self.renderer {
            Renderer::Markup(m) if m.preview => &m.find,
            _ => &self.source().expect("searchable source").find,
        };
        find.update(cx, |find, cx| find.show(false, window, cx));
    }
    pub fn preview_text_state(&self) -> Option<Entity<gpui_kit::base::TextViewState>> {
        match &self.renderer {
            Renderer::Markup(markup) if markup.preview => Some(markup.state.clone()),
            _ => None,
        }
    }
    pub(crate) fn refresh_dependencies(&mut self, cx: &mut App) {
        if let Renderer::Markup(markup) = &mut self.renderer {
            markup.refresh_dependencies(cx);
        }
    }
    pub fn set_task_toggle_handler(&mut self, handler: ToggleTask, cx: &App) {
        let editable = self
            .editor()
            .is_some_and(|editor| editor.read(cx).context_menu_capabilities().is_editable());
        if let Renderer::Markup(markup) = &mut self.renderer {
            markup.task_toggle = editable.then_some(handler);
        }
    }
    pub fn toggle_task(
        &mut self,
        range: std::ops::Range<usize>,
        checked: bool,
        revision: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        if let Renderer::Markup(markup) = &mut self.renderer {
            markup.toggle_task(range, checked, revision, window, cx)
        } else {
            false
        }
    }
    pub(super) fn source(&self) -> Option<&SourceReader> {
        match &self.renderer {
            Renderer::Source(s) => Some(s),
            Renderer::Markup(m) => Some(&m.source),
            _ => None,
        }
    }
    pub fn inherit_view(&mut self, old: &Self, window: &mut Window, cx: &mut App) {
        if let Some(extension) = old.document.text_mode {
            self.set_text_mode(Some(extension), window, cx);
        }
        self.document.inherit_identity(&old.document);
        if let Some(projection) = &old.projection {
            self.set_preview(projection.visible(), cx);
        }
        if let Renderer::Paged {
            html: Some((_, visible)),
            ..
        } = &old.renderer
        {
            self.set_preview(*visible, cx);
        }
        match (&mut self.renderer, &old.renderer) {
            (Renderer::Source(s), Renderer::Source(o)) => s.inherit(o, cx),
            (Renderer::Markup(s), Renderer::Markup(o)) => {
                s.source.inherit(&o.source, cx);
                s.preview = o.preview;
                s.inherit_preview_scroll(o, cx);
            }
            _ => {}
        }
    }
    pub fn can_word_wrap(&self) -> bool {
        self.source().is_some()
    }
    pub fn set_word_wrap(&self, enabled: bool, window: &mut Window, cx: &mut App) {
        if let Some(source) = self.source() {
            source
                .edit
                .editor()
                .update(cx, |s, cx| s.set_soft_wrap(enabled, window, cx));
        }
    }
    pub fn horizontal_offsets(&self, cx: &App) -> Option<Vec<Pixels>> {
        if self.projection.as_ref().is_some_and(Projection::visible) {
            return Some(Vec::new());
        }
        match &self.renderer {
            Renderer::Paged { .. } => None,
            Renderer::Markup(m) if m.preview && m.html => None,
            Renderer::Markup(m) if m.preview => Some(vec![m.scroll.offset().x]),
            _ => Some(
                self.source()
                    .map(|s| vec![s.edit.editor().read(cx).scroll_offset().x])
                    .unwrap_or_default(),
            ),
        }
    }
    pub fn focus_source(&self, window: &mut Window, cx: &mut App) {
        if let Some(source) = self.source() {
            source.edit.editor().update(cx, |s, cx| s.focus(window, cx));
        }
    }
    pub fn table_format(&self) -> Option<TableFormat> {
        self.projection.as_ref().and_then(Projection::table_format)
    }
    pub fn is_csv(&self) -> bool {
        self.table_format().is_some_and(TableFormat::is_delimited)
    }
    pub(super) fn geo_format(&self) -> Option<&'static str> {
        self.table_format().and_then(TableFormat::geo_name)
    }
    pub fn is_json(&self) -> bool {
        self.projection.as_ref().is_some_and(Projection::is_json)
    }
    pub fn is_openapi(&self) -> bool {
        self.projection.as_ref().is_some_and(Projection::is_openapi)
    }
    pub(super) fn restore_default_preview(&mut self, cx: &mut App) {
        if self.projection.is_none() || self.is_json() {
            return;
        }
        let preview = crate::app::file_policy::default_preview(
            self.preview_preference().unwrap_or("markdown"),
            cx,
        );
        if preview {
            self.set_preview(true, cx);
        }
    }
    pub fn preview_preference(&self) -> Option<&'static str> {
        if matches!(&self.renderer, Renderer::Paged { html: Some(_), .. }) {
            return Some("html");
        }
        if self.is_json() {
            return None;
        }
        if self.is_csv() {
            return Some("csv");
        }
        if self.geo_format().is_some() {
            return Some("markdown");
        }
        match &self.renderer {
            Renderer::Markup(m) => Some(if m.html { "html" } else { "markdown" }),
            _ => None,
        }
    }
    pub fn can_preview(&self) -> bool {
        self.projection.is_some()
            || matches!(
                self.renderer,
                Renderer::Markup(_) | Renderer::Paged { html: Some(_), .. }
            )
    }
    pub(crate) fn restore_session_preview(&mut self, preview: bool, cx: &mut App) {
        // Old sessions may have saved the JSON tree merely because it was the default.
        self.set_preview(preview && !self.is_json(), cx);
    }
    pub fn set_preview(&mut self, preview: bool, cx: &mut App) {
        if !preview && superfile_services::diagnostics::failure(&self.document.path).is_some() {
            superfile_services::diagnostics::retry(&self.document.path);
        }
        if preview
            && self.is_dirty()
            && let Renderer::Paged { view, .. } = &self.renderer
        {
            view.update(cx, |page, cx| page.request_save_before_preview(cx));
            return;
        }
        if let Renderer::Paged {
            html: Some((browser, visible)),
            ..
        } = &mut self.renderer
        {
            *visible = preview;
            if preview {
                browser.update(cx, |browser, cx| browser.open(cx));
            } else {
                browser.update(cx, |browser, _| browser.hide());
            }
        }
        let text = if preview {
            self.projection.as_ref().and_then(|projection| {
                self.source().map(|source| {
                    projection.snapshot(source.edit.editor().read(cx).text().chunks(), cx)
                })
            })
        } else {
            None
        };
        if let Some(projection) = &mut self.projection {
            if preview && let Some(controls) = &self.structured_controls {
                controls.update(cx, |controls, _| controls.close_graph());
            }
            projection.set_visible(preview, text, cx);
        }
        if let Renderer::Markup(m) = &mut self.renderer {
            if preview {
                m.sync_preview(cx);
            }
            m.preview = preview;
            if !preview {
                m.set_images_active(false, cx);
            }
        }
    }
    pub fn mode(&self) -> ReaderMode {
        if self.projection.as_ref().is_some_and(Projection::visible)
            || matches!(
                &self.renderer,
                Renderer::Paged {
                    html: Some((_, true)),
                    ..
                }
            )
            || matches!(&self.renderer, Renderer::Markup(m) if m.preview)
        {
            ReaderMode::Preview
        } else {
            ReaderMode::Source
        }
    }
    pub fn reveal_anchor(&mut self, anchor: &str, window: &mut Window, cx: &mut App) {
        if let Some(value) = anchor.strip_prefix("superfile-source-line-") {
            let mut fields = value.split('/');
            let Some(line) = fields.next().and_then(|field| field.parse::<usize>().ok()) else {
                return;
            };
            let offset = fields.next().and_then(|field| field.parse::<u64>().ok());
            let columns = fields
                .next()
                .and_then(|field| field.parse::<usize>().ok())
                .zip(fields.next().and_then(|field| field.parse::<usize>().ok()))
                .map(|(start, end)| start..end);
            if let Some(source) = self.source() {
                use gpui_kit::component::input::RopeExt;
                source.edit.editor().update(cx, |editor, cx| {
                    let row = line
                        .saturating_sub(1)
                        .min(editor.text().lines_len().saturating_sub(1));
                    let start = editor.text().line_start_offset(row);
                    let end = editor.text().line_end_offset(row);
                    let line = editor.text().slice(start..end).to_string();
                    let range = columns
                        .clone()
                        .filter(|range| line.get(range.clone()).is_some())
                        .map_or(start..end, |range| {
                            (start + range.start)..(start + range.end)
                        });
                    editor.set_selected_range(range, cx);
                    let height = editor.line_height().unwrap_or(px(20.));
                    editor.set_scroll_offset(point(px(0.), -height * row as f32), cx);
                });
                self.set_preview(false, cx);
            } else if let Renderer::Surface(view) = &self.renderer {
                view.reveal_text_match(line, offset, columns.map_or(0, |range| range.len()), cx);
            } else if let Renderer::Paged { view, .. } = &self.renderer
                && let Some(offset) = offset
            {
                view.update(cx, |v, cx| {
                    v.reveal_offset(offset, columns.unwrap_or_default(), window, cx)
                });
                self.set_preview(false, cx);
            }
            return;
        }
        if let Renderer::Paged {
            html: Some((browser, _)),
            ..
        } = &self.renderer
        {
            browser.update(cx, |browser, _| browser.reveal_html_anchor(anchor));
            self.set_preview(true, cx);
            return;
        }
        if let Renderer::Markup(m) = &mut self.renderer {
            m.sync_preview(cx);
            m.reveal(anchor, cx);
        } else if let Some(source) = self.source()
            && let Some(line) = anchor
                .strip_prefix('L')
                .and_then(|s| s.split('-').next())
                .and_then(|s| s.parse::<usize>().ok())
        {
            source.edit.editor().update(cx, |s, cx| {
                let height = s.line_height().unwrap_or(px(20.));
                s.set_scroll_offset(point(px(0.), -height * line.saturating_sub(1) as f32), cx);
            });
        }
    }
}
