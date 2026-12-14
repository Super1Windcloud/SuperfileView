use gpui_kit::*;

// Use GPUI's synchronous test windows so fixtures can borrow local data.
// Mount the same Root as gpui_kit::open_window for dialogs and focus routing.
pub(crate) fn window<V: Render>(
    cx: &mut TestAppContext,
    size: Option<Size<Pixels>>,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
) -> (AnyWindowHandle, Entity<V>) {
    let mut view = None;
    let mount = |window: &mut Window, cx: &mut Context<base::Root>| {
        let content = build(window, cx);
        view = Some(content.clone());
        base::Root::new(content, window, cx)
    };
    let handle = match size {
        Some(size) => cx.open_window(size, mount),
        None => cx.add_window(mount),
    };
    (handle.into(), view.expect("test window was built"))
}
