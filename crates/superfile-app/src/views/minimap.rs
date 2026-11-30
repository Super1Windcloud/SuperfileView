mod geometry;
use self::geometry::{Geometry, Row};
use gpui_kit::{
    component::{
        ActiveTheme,
        input::{EditorState, Rope},
    },
    *,
};
use std::{cell::Cell, rc::Rc};

const RAIL_START: Pixels = px(96.);
// The Windows GPUI backend maps open and closed hands to the default arrow.
const THUMB_CURSOR: CursorStyle = if cfg!(target_os = "windows") {
    CursorStyle::PointingHand
} else {
    CursorStyle::OpenHand
};
const DRAG_CURSOR: CursorStyle = if cfg!(target_os = "windows") {
    CursorStyle::ResizeUpDown
} else {
    CursorStyle::ClosedHand
};

/// An overview of the virtual list's currently loaded rows.
#[derive(Default)]
pub(crate) struct ScrollMinimap {
    bounds: Rc<Cell<Bounds<Pixels>>>,
    dragging: Rc<Cell<Option<MinimapDrag>>>,
}

#[derive(Clone, Copy)]
enum MinimapDrag {
    Overview,
    Rail { grab: Pixels },
}

fn begin_drag(
    active: &Cell<Option<MinimapDrag>>,
    bounds: Bounds<Pixels>,
    position: Point<Pixels>,
    viewport: (f32, f32),
    has_rail: bool,
) -> Option<MinimapDrag> {
    let drag = if has_rail && viewport.1 < 1. && position.x >= bounds.origin.x + RAIL_START {
        let thumb = rail_thumb(bounds, viewport);
        if thumb.hit_bounds(bounds).contains(&position) {
            let grab = position.y - bounds.origin.y - thumb.top;
            active.set(Some(MinimapDrag::Rail { grab }));
            return None;
        }
        MinimapDrag::Rail {
            grab: thumb.height / 2.,
        }
    } else {
        MinimapDrag::Overview
    };
    active.set(Some(drag));
    Some(drag)
}

fn track_drag(
    window: &mut Window,
    active: &Rc<Cell<Option<MinimapDrag>>>,
    seek: impl Fn(Point<Pixels>, MinimapDrag, &mut App) + Clone + 'static,
) {
    if active.get().is_some() {
        window.set_window_cursor_style(DRAG_CURSOR);
    }
    // Window capture receives the remaining drag even outside the minimap.
    let moved = active.clone();
    let seek_move = seek.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase.capture()
            && let Some(drag) = moved.get()
        {
            if event.pressed_button == Some(MouseButton::Left) {
                seek_move(event.position, drag, cx);
                cx.stop_propagation();
            } else {
                moved.set(None);
                window.refresh();
            }
        }
    });
    let released = active.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase.capture()
            && event.button == MouseButton::Left
            && let Some(drag) = released.take()
        {
            seek(event.position, drag, cx);
            window.refresh();
            cx.stop_propagation();
        }
    });
}

impl ScrollMinimap {
    pub(crate) fn render<V: 'static>(
        &self,
        rows: usize,
        scroll: ScrollHandle,
        row_at: impl Fn(usize, &App) -> Option<Row> + 'static,
        cx: &Context<V>,
    ) -> AnyElement {
        let bounds_cell = self.bounds.clone();
        let dragging = self.dragging.clone();
        let seek = {
            let scroll = scroll.clone();
            move |position: Point<Pixels>, drag: MinimapDrag| {
                let bounds = bounds_cell.get();
                let visible = scroll.bounds().size.height;
                let maximum = scroll.max_offset().y;
                let y = position.y - bounds.origin.y;
                let offset = match drag {
                    MinimapDrag::Overview => {
                        let fraction = track_fraction(y, px(minimap_height(bounds, rows)));
                        ((maximum + visible) * fraction - visible / 2.)
                            .max(px(0.))
                            .min(maximum)
                    }
                    MinimapDrag::Rail { grab } => {
                        let viewport = scroll_viewport(visible, maximum, scroll.offset().y);
                        let thumb = rail_thumb(bounds, viewport);
                        maximum * track_fraction(y - grab.min(thumb.height), thumb.travel)
                    }
                };
                scroll.set_offset(point(scroll.offset().x, -offset));
            }
        };
        let down = seek.clone();
        let down_dragging = dragging.clone();
        let pressed_bounds = self.bounds.clone();
        let pressed_scroll = scroll.clone();
        let owner = cx.entity().downgrade();
        let bounds_cell = self.bounds.clone();
        let foreground = cx.theme().muted_foreground.opacity(0.45);
        let viewport = cx.theme().primary.opacity(0.12);
        let current_viewport = move || {
            scroll_viewport(
                scroll.bounds().size.height,
                scroll.max_offset().y,
                scroll.offset().y,
            )
        };
        let prepaint_viewport = current_viewport.clone();
        div()
            .id("minimap")
            .w(px(110.))
            .h_full()
            .flex_shrink_0()
            .bg(cx.theme().background)
            .border_l_1()
            .border_color(cx.theme().border)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, event: &MouseDownEvent, _, cx| {
                    let viewport = scroll_viewport(
                        pressed_scroll.bounds().size.height,
                        pressed_scroll.max_offset().y,
                        pressed_scroll.offset().y,
                    );
                    if viewport.1 >= 1. {
                        return;
                    }
                    if let Some(drag) = begin_drag(
                        &down_dragging,
                        pressed_bounds.get(),
                        event.position,
                        viewport,
                        true,
                    ) {
                        down(event.position, drag);
                    }
                    if down_dragging.get().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(
                canvas(
                    move |bounds, window, _| {
                        bounds_cell.set(bounds);
                        let viewport = prepaint_viewport();
                        (viewport.1 < 1.).then(|| minimap_hitboxes(window, bounds, Some(viewport)))
                    },
                    move |bounds, hitboxes, window, cx| {
                        paint_cursors(window, hitboxes);
                        let seek = seek.clone();
                        let owner = owner.clone();
                        track_drag(window, &dragging, move |position, drag, cx| {
                            seek(position, drag);
                            let _ = owner.update(cx, |_, cx| cx.notify());
                        });
                        let height = minimap_height(bounds, rows);
                        paint_rows(window, bounds, rows, height, foreground, |index| {
                            row_at(index, cx)
                        });
                        let start_and_length = current_viewport();
                        paint_viewport(window, bounds, height, start_and_length, viewport);
                        paint_rail(window, bounds, start_and_length, foreground);
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }

    #[cfg(test)]
    pub(crate) fn bounds(&self) -> Bounds<Pixels> {
        self.bounds.get()
    }
}

pub(crate) fn row_shape(line: &str) -> Row {
    geometry::row_shape(line)
}

fn minimap_height(bounds: Bounds<Pixels>, rows: usize) -> f32 {
    f32::from(bounds.size.height).min(rows.max(1) as f32 * 2.)
}

fn track_fraction(position: Pixels, travel: Pixels) -> f32 {
    if travel <= px(0.) || position <= px(1.) {
        0.
    } else if position >= travel - px(1.) {
        1.
    } else {
        f32::from(position) / f32::from(travel)
    }
}

fn paint_rows(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    rows: usize,
    height: f32,
    color: Hsla,
    row_at: impl Fn(usize) -> Option<Row>,
) {
    let step = (rows as f32 / (height / 2.).max(1.)).ceil().max(1.) as usize;
    for index in (0..rows).step_by(step) {
        if let Some((indent, width)) = row_at(index).filter(|&(_, width)| width != 0) {
            let x = 4. + indent as f32 * 0.7;
            let y = height * index as f32 / rows as f32;
            window.paint_quad(fill(
                Bounds::new(
                    bounds.origin + point(px(x), px(y)),
                    size(px((width as f32 * 0.7).min(86.)), px(1.)),
                ),
                color,
            ));
        }
    }
}

fn scroll_viewport(visible: Pixels, maximum: Pixels, offset: Pixels) -> (f32, f32) {
    let full = f32::from(maximum + visible);
    if full > 0. {
        (-f32::from(offset) / full, f32::from(visible) / full)
    } else {
        (0., 1.)
    }
}

fn paint_viewport(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    height: f32,
    (start, length): (f32, f32),
    color: Hsla,
) {
    window.paint_quad(fill(
        Bounds::new(
            bounds.origin + point(px(0.), px(height * start.min(1.))),
            size(px(96.), px((height * length.min(1.)).max(3.))),
        ),
        color,
    ));
}

struct RailThumb {
    top: Pixels,
    height: Pixels,
    travel: Pixels,
}

impl RailThumb {
    fn hit_bounds(&self, bounds: Bounds<Pixels>) -> Bounds<Pixels> {
        Bounds::new(
            bounds.origin + point(RAIL_START, self.top),
            size((bounds.size.width - RAIL_START).max(px(0.)), self.height),
        )
    }
}

fn minimap_hitboxes(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    rail_viewport: Option<(f32, f32)>,
) -> (Hitbox, Option<Hitbox>) {
    let overview = window.insert_hitbox(bounds, HitboxBehavior::Normal);
    let thumb = rail_viewport
        .filter(|viewport| viewport.1 < 1.)
        .map(|viewport| {
            window.insert_hitbox(
                rail_thumb(bounds, viewport).hit_bounds(bounds),
                HitboxBehavior::Normal,
            )
        });
    (overview, thumb)
}

fn paint_cursors(window: &mut Window, hitboxes: Option<(Hitbox, Option<Hitbox>)>) {
    if let Some((overview, thumb)) = hitboxes {
        window.set_cursor_style(CursorStyle::PointingHand, &overview);
        if let Some(thumb) = thumb {
            window.set_cursor_style(THUMB_CURSOR, &thumb);
        }
    }
}

fn rail_thumb(bounds: Bounds<Pixels>, (start, length): (f32, f32)) -> RailThumb {
    let height = (bounds.size.height * length)
        .max(px(24.))
        .min(bounds.size.height);
    let travel = bounds.size.height - height;
    let progress = if length < 1. {
        (start / (1. - length)).clamp(0., 1.)
    } else {
        0.
    };
    RailThumb {
        top: travel * progress,
        height,
        travel,
    }
}

fn paint_rail(window: &mut Window, bounds: Bounds<Pixels>, viewport: (f32, f32), color: Hsla) {
    let thumb = rail_thumb(bounds, viewport);
    if viewport.1 < 1. {
        window.paint_quad(fill(
            Bounds::new(
                bounds.origin + point(RAIL_START + px(3.), thumb.top),
                size(px(8.), thumb.height),
            ),
            color,
        ));
    }
}

/// A compact document overview with retained, incrementally updated row geometry.
pub struct Minimap {
    source: Entity<EditorState>,
    geometry: Geometry,
    active: bool,
    preview_scroll: ScrollHandle,
    preview: bool,
    preview_list: Option<ListState>,
    code_colors: Option<(Hsla, Hsla)>,
    dragging: Rc<Cell<Option<MinimapDrag>>>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    _subscription: Subscription,
}

impl Minimap {
    pub fn new(
        source: Entity<EditorState>,
        preview_scroll: ScrollHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let geometry = Geometry::new(
            source.read(cx).text(),
            superfile_services::resources::pool().clone(),
        );
        let subscription = cx.observe(&source, |_, _, cx| cx.notify());
        Self {
            source,
            geometry,
            active: true,
            preview_scroll,
            preview: false,
            preview_list: None,
            code_colors: None,
            dragging: Rc::default(),
            bounds: Rc::new(Cell::new(Bounds::default())),
            _subscription: subscription,
        }
    }

    pub fn set_text(&mut self, text: &Rope, cx: &mut Context<Self>) {
        if self.active {
            let _ = self.geometry.update(text);
        } else {
            self.geometry.suspend(text);
        }
        cx.notify();
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        let text = self.source.read(cx).text().clone();
        if active {
            let _ = self.geometry.update(&text);
        } else {
            self.dragging.set(None);
            self.geometry.suspend(&text);
        }
        cx.notify();
    }

    pub fn set_preview_list(&mut self, list: ListState, _cx: &mut Context<Self>) {
        self.preview_list = Some(list);
    }

    pub fn set_preview(&mut self, preview: bool, cx: &mut Context<Self>) {
        if self.preview != preview {
            self.preview = preview;
            self.dragging.set(None);
            cx.notify();
        }
    }

    pub fn set_code_colors(&mut self, colors: Option<(Hsla, Hsla)>, cx: &mut Context<Self>) {
        if self.code_colors != colors {
            self.code_colors = colors;
            cx.notify();
        }
    }

    fn preview_metrics(&self) -> (Pixels, Pixels, Pixels) {
        if let Some(list) = &self.preview_list {
            (
                list.viewport_bounds().size.height,
                list.max_offset_for_scrollbar().y,
                list.scroll_px_offset_for_scrollbar().y,
            )
        } else {
            (
                self.preview_scroll.bounds().size.height,
                self.preview_scroll.max_offset().y,
                self.preview_scroll.offset().y,
            )
        }
    }

    fn viewport(&self, cx: &App) -> (f32, f32) {
        if self.preview {
            let (visible, maximum, offset) = self.preview_metrics();
            scroll_viewport(visible, maximum, offset)
        } else {
            let range = self.source.read(cx).visible_row_range().unwrap_or(0..1);
            let total = self.geometry.len().max(1) as f32;
            (range.start as f32 / total, range.len() as f32 / total)
        }
    }

    fn seek(&self, position: Point<Pixels>, drag: MinimapDrag, cx: &mut Context<Self>) {
        let bounds = self.bounds.get();
        let y = position.y - bounds.origin.y;
        let fraction = match drag {
            MinimapDrag::Overview => {
                track_fraction(y, px(minimap_height(bounds, self.geometry.len())))
            }
            MinimapDrag::Rail { grab } => {
                let thumb = rail_thumb(bounds, self.viewport(cx));
                track_fraction(y - grab.min(thumb.height), thumb.travel)
            }
        };
        if self.preview {
            let (visible, maximum, _) = self.preview_metrics();
            let offset = ((maximum + visible) * fraction - visible / 2.)
                .max(px(0.))
                .min(maximum);
            if let Some(list) = &self.preview_list {
                list.set_offset_from_scrollbar(point(px(0.), -offset));
            } else {
                self.preview_scroll.set_offset(point(px(0.), -offset));
            }
            cx.notify();
        } else {
            let total = self.geometry.len().max(1) as f32;
            self.source.update(cx, |state, cx| {
                let line_height = state.line_height().unwrap_or(px(20.));
                let visible = state.visible_row_range().map_or(1, |r| r.len()) as f32;
                let row = if fraction >= 1. {
                    total
                } else if matches!(drag, MinimapDrag::Rail { .. }) {
                    fraction * (total - visible).max(0.)
                } else {
                    (fraction * total - visible / 2.).max(0.)
                };
                state.set_scroll_offset(point(state.scroll_offset().x, -line_height * row), cx);
            });
        }
    }
}

impl Render for Minimap {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lines = self.geometry.snapshot();
        let line_count = self.geometry.len();
        let bounds_cell = self.bounds.clone();
        let dragging = self.dragging.clone();
        let owner = cx.entity().downgrade();
        let prepaint_owner = owner.clone();
        let preview = self.preview;
        let colors = (!preview).then_some(self.code_colors).flatten();
        let (background, foreground) =
            colors.unwrap_or((cx.theme().background, cx.theme().muted_foreground));
        let foreground = foreground.opacity(0.45);
        let viewport = colors
            .map_or(cx.theme().primary, |(_, ink)| ink)
            .opacity(0.12);
        div()
            .id("minimap")
            .w(px(110.))
            .h_full()
            .bg(background)
            .border_l_1()
            .border_color(cx.theme().border)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &MouseDownEvent, _, cx| {
                    let viewport = view.viewport(cx);
                    if view.preview && viewport.1 >= 1. {
                        return;
                    }
                    if let Some(drag) = begin_drag(
                        &view.dragging,
                        view.bounds.get(),
                        event.position,
                        viewport,
                        !view.preview,
                    ) {
                        view.seek(event.position, drag, cx);
                    }
                    if view.dragging.get().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(
                canvas(
                    move |bounds, window, cx| {
                        bounds_cell.set(bounds);
                        let viewport = prepaint_owner.upgrade()?.read(cx).viewport(cx);
                        // The source editor lays out extra rows outside the viewport.
                        // Its visible row range can include the whole file before it fits.
                        (!preview || viewport.1 < 1.).then(|| {
                            minimap_hitboxes(window, bounds, (!preview).then_some(viewport))
                        })
                    },
                    move |bounds, hitboxes, window, cx| {
                        paint_cursors(window, hitboxes);
                        let owner_drag = owner.clone();
                        track_drag(window, &dragging, move |position, drag, cx| {
                            let _ = owner_drag.update(cx, |view, cx| view.seek(position, drag, cx));
                        });
                        let height = minimap_height(bounds, line_count);
                        paint_rows(window, bounds, line_count, height, foreground, |index| {
                            lines.as_ref().and_then(|lines| lines.get(index))
                        });
                        let (start, length) = owner
                            .upgrade()
                            .map_or((0., 1.), |view| view.read(cx).viewport(cx));
                        paint_viewport(window, bounds, height, (start, length), viewport);
                        if !preview {
                            paint_rail(window, bounds, (start, length), foreground);
                        }
                    },
                )
                .size_full(),
            )
    }
}
