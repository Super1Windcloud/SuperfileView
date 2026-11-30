use gpui_kit::*;
use superfile_services::preferences::{DefaultView, FilePolicy, save_file_policy};

pub(crate) struct Settings {
    policy: FilePolicy,
    write: Option<Task<()>>,
    save_revision: u64,
}
impl Global for Settings {}

impl Settings {
    fn set_policy(&mut self, policy: FilePolicy) {
        if self.policy.save_mode != policy.save_mode {
            self.save_revision = self.save_revision.wrapping_add(1);
        }
        self.policy = policy;
    }
}

#[cfg(test)]
pub(crate) fn set_test_save_mode(mode: superfile_services::preferences::SaveMode, cx: &mut App) {
    let mut policy = current(cx);
    policy.save_mode = mode;
    cx.global_mut::<Settings>().set_policy(policy);
}

pub(crate) fn init(policy: FilePolicy, cx: &mut App) {
    cx.set_global(Settings {
        policy,
        write: None,
        save_revision: 0,
    });
}

pub(crate) fn current(cx: &App) -> FilePolicy {
    cx.try_global::<Settings>()
        .map(|state| state.policy)
        .unwrap_or_default()
}

pub(crate) fn save_revision(cx: &App) -> u64 {
    cx.try_global::<Settings>()
        .map_or(0, |state| state.save_revision)
}

pub(crate) fn change(cx: &mut App, update: impl FnOnce(&mut FilePolicy)) {
    let Some(state) = cx.try_global::<Settings>() else {
        return;
    };
    let mut policy = state.policy;
    update(&mut policy);
    if state.policy == policy {
        return;
    }
    let state = cx.global_mut::<Settings>();
    state.set_policy(policy);
    let previous = state.write.take();
    let task = cx.spawn(async move |cx| {
        if let Some(previous) = previous {
            previous.await;
        }
        if let Err(error) = cx
            .background_executor()
            .spawn(async move { save_file_policy(policy) })
            .await
        {
            log::error!("Cannot remember file preferences: {error:#}");
        }
    });
    cx.global_mut::<Settings>().write = Some(task);
    cx.refresh_windows();
}

pub(super) fn take_write(cx: &mut App) -> Option<Task<()>> {
    cx.global_mut::<Settings>().write.take()
}

pub(crate) fn default_preview(kind: &str, cx: &App) -> bool {
    let policy = current(cx);
    let remembered = cx.try_global::<super::ReaderPreferences>();
    let (mode, last) = match kind {
        "html" => (policy.html, remembered.is_none_or(|r| r.html_preview)),
        "csv" => (policy.csv, remembered.is_none_or(|r| r.csv_preview)),
        _ => (
            policy.markdown,
            remembered.is_none_or(|r| r.markdown_preview),
        ),
    };
    match mode {
        DefaultView::LastUsed => last,
        DefaultView::Preview => true,
        DefaultView::Source => false,
    }
}
