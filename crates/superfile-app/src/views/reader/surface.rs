//! Application refresh adapter around the independently reusable UI contract.
use gpui_kit::*;
use std::path::Path;
use superfile_services::documents::refresh::RefreshRequest;

pub(super) struct SurfaceEntity<T: 'static>(pub Entity<T>);
impl<T> std::ops::Deref for SurfaceEntity<T> {
    type Target = Entity<T>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

pub(super) trait ReaderSurface: crate::views::reader::contract::ReaderView {
    fn go_to_line(&self, _line: usize, _cx: &mut App) {}
    fn reveal_text_match(&self, line: usize, _offset: Option<u64>, _len: usize, cx: &mut App) {
        self.go_to_line(line, cx);
    }
    fn edit_hint(&self, _cx: &App) -> Option<&'static str> {
        None
    }
    fn set_write_locked(&self, _locked: bool, _cx: &mut App) {}
    fn reading_position(&self, _cx: &App) -> Option<superfile_core::session::ReadingPosition> {
        None
    }
    fn restore_position(
        &self,
        _position: &superfile_core::session::ReadingPosition,
        _cx: &mut App,
    ) {
    }
    fn file_detail(&self, _cx: &App) -> Option<String> {
        None
    }
    fn can_zoom_text(&self, _cx: &App) -> bool {
        false
    }
    fn refresh_request(&self, path: &Path, _force: bool, _cx: &App) -> Option<RefreshRequest> {
        Some(RefreshRequest::Reload(path.to_path_buf()))
    }
    fn refresh_in_place(
        &self,
        _content: &superfile_services::documents::Content,
        _cx: &mut App,
    ) -> bool {
        false
    }
}
