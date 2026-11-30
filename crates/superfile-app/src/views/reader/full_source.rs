use super::{contract::ReaderView, paged::text_row, surface::SurfaceEntity};
use crate::views::minimap::{ScrollMinimap, row_shape};
use gpui_kit::{component::h_flex, *};
use superfile_services::documents::full_source::FullSource;

pub(super) struct FullSourceReader {
    source: FullSource,
    scroll: UniformListScrollHandle,
    minimap: ScrollMinimap,
    row_height: Option<Pixels>,
}

impl FullSourceReader {
    pub(super) fn new(source: FullSource) -> Self {
        Self {
            source,
            scroll: UniformListScrollHandle::new(),
            minimap: ScrollMinimap::default(),
            row_height: None,
        }
    }
}

impl Render for FullSourceReader {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base_size = crate::app::ui_font_size::reader_base(cx) * 0.875;
        let font_size = crate::app::text_zoom::font_size(base_size, cx);
        let row_height = px(22.) * (f32::from(font_size) / f32::from(base_size));
        let scroll = self.scroll.0.borrow().base_handle.clone();
        if let Some(previous) = self.row_height.replace(row_height)
            && previous != row_height
        {
            let ratio = f32::from(row_height) / f32::from(previous);
            let offset = scroll.offset();
            scroll.set_offset(point(offset.x * ratio, offset.y * ratio));
        }
        let rows = self.source.row_count();
        let reader = cx.entity().downgrade();
        let minimap = self.minimap.render(
            rows,
            scroll,
            move |row, cx| reader.upgrade()?.read(cx).source.row(row).map(row_shape),
            cx,
        );
        h_flex()
            .size_full()
            .min_h_0()
            .child(
                uniform_list(
                    "full-json-source",
                    rows,
                    cx.processor(move |view, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|row| {
                                text_row(
                                    view.source.row(row).unwrap_or(""),
                                    row_height,
                                    font_size,
                                    cx,
                                )
                            })
                            .collect()
                    }),
                )
                .with_width_from_item(self.source.widest_row)
                .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                .track_scroll(&self.scroll)
                .flex_1()
                .min_w_0()
                .h_full(),
            )
            .child(minimap)
    }
}

impl ReaderView for SurfaceEntity<FullSourceReader> {
    fn kind(&self) -> &'static str {
        "full-source"
    }

    fn render(&mut self, _: &mut App) -> AnyElement {
        self.0.clone().into_any_element()
    }
}

impl super::surface::ReaderSurface for SurfaceEntity<FullSourceReader> {
    fn file_detail(&self, _: &App) -> Option<String> {
        Some(superfile_services::locale::tr("Read-only preview"))
    }

    fn can_zoom_text(&self, _: &App) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::FullSourceReader;
    use gpui_kit::{
        AppContext, Bounds, TestAppContext, WindowBounds, WindowOptions, point, px, size,
        test::TestWindowExt,
    };
    use superfile_services::documents::{Content, read_content};

    #[gpui_kit::test]
    fn minimap_thumb_reaches_both_ends_of_read_only_json(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large.json");
        let value = "a".repeat(superfile_services::limits::TEXT_LINE_BYTES * 32);
        std::fs::write(&path, format!("{{\n  \"long\": \"{value}\"\n}}")).unwrap();
        let Content::FullSource(source) = read_content(&path).unwrap() else {
            panic!("long JSON should use the read-only source view");
        };
        let (handle, reader) = cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(640.), px(360.)),
                    ))),
                    ..Default::default()
                },
                cx,
                |_, cx| cx.new(|_| FullSourceReader::new(source)),
            )
            .unwrap()
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("edit-current-text-page").is_none());
            let reader = reader.read(cx);
            let bounds = reader.minimap.bounds();
            let scroll = reader.scroll.0.borrow().base_handle.clone();
            let maximum = scroll.max_offset().y;
            let visible = scroll.bounds().size.height;
            assert!(maximum > px(0.));
            assert!(
                bounds.size.height * (f32::from(visible) / f32::from(maximum + visible)) < px(24.)
            );
            scroll.set_offset(point(px(-30.), -maximum / 2.));
            let middle_thumb = bounds.origin + point(px(102.), bounds.size.height / 2.);
            window.drag(middle_thumb, bounds.origin + point(px(102.), px(12.)), cx);
            assert_eq!(scroll.offset(), point(px(-30.), px(0.)));
            window.drag(
                bounds.origin + point(px(102.), px(12.)),
                bounds.origin + point(px(102.), bounds.size.height - px(12.)),
                cx,
            );
            assert_eq!(scroll.offset().y, -maximum);
            window.drag(
                bounds.origin + point(px(102.), bounds.size.height - px(2.)),
                bounds.origin + point(px(-12.), px(-4.)),
                cx,
            );
            assert_eq!(scroll.offset(), point(px(-30.), px(0.)));
        })
        .unwrap();
    }
}
