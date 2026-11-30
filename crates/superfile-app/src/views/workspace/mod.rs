mod application_menu;
mod content_search;
mod editing;
mod editor_font_picker;
mod file_operations;
mod gestures;
mod header;
mod loading;
mod reader_actions;
mod remote;
mod render;
mod session;
mod settings;
mod sharing;
mod tabs;
mod text_files;
mod toolbar;
mod updates;
mod usage;
mod workspaces;

use gpui_kit::component::{
    color_picker::{ColorPickerEvent, ColorPickerState},
    input::{InputEvent, InputState},
};
use gpui_kit::*;
use std::path::PathBuf;

use super::{
    explorer::Explorer,
    reader::{Reader, statistics::FileStatistics},
};

pub(super) enum Tab {
    Document(Box<Reader>),
    Start,
    Settings,
    Themes,
    Shortcuts(Entity<crate::app::shortcuts::Shortcuts>),
    About(Entity<crate::views::about::About>),
}

impl Tab {
    pub(super) fn document(reader: Reader) -> Self {
        Self::Document(Box::new(reader))
    }

    pub(super) fn as_reader(&self) -> Option<&Reader> {
        match self {
            Self::Document(reader) => Some(reader),
            _ => None,
        }
    }

    pub(super) fn as_reader_mut(&mut self) -> Option<&mut Reader> {
        match self {
            Self::Document(reader) => Some(reader),
            _ => None,
        }
    }

    pub(super) fn is_dirty(&self) -> bool {
        self.as_reader().is_some_and(Reader::is_dirty)
    }
}

const DEFAULT_SIDEBAR_RATIO: f32 = 0.20;
const SIDEBAR_COLLAPSE_WIDTH: f32 = 120.;

pub struct Workspace {
    community_themes: Entity<super::community_themes::CommunityThemes>,
    integrations: Entity<super::integrations::Integrations>,
    remote: Option<superfile_services::remote::Session>,
    remote_dialog: Option<Entity<remote::RemoteDialog>>,
    remote_disconnected: bool,
    remote_restore: Option<superfile_core::session::WorkspaceSession>,
    remote_open_paths: std::collections::VecDeque<PathBuf>,
    pub(crate) workspace_window: Option<WeakEntity<super::workspace_window::WorkspaceWindow>>,
    workspace_name: Option<String>,
    workspace_rename: Option<(String, Entity<InputState>, Subscription)>,
    recent_id: String,
    restoring_roots: Option<Vec<PathBuf>>,
    focus: FocusHandle,
    empty_home: bool,
    file_fullscreen: bool,
    file_fullscreen_entered_window: bool,
    file_fullscreen_seen_window: bool,
    history: Vec<header::Target>,
    history_cursor: Option<usize>,
    navigating: bool,
    history_swipe: Option<gestures::HistorySwipe>,
    search: Entity<InputState>,
    accent_color: Entity<ColorPickerState>,
    editor_font_picker: Option<Entity<editor_font_picker::EditorFontPicker>>,
    _accent_subscription: Subscription,
    sidebar_visible: bool,
    sidebar_ratio: f32,
    sidebar_window_width: f32,
    sidebar_layout: Entity<gpui_kit::component::resizable::ResizableState>,
    word_wrap: bool,
    preference_task: Option<Task<()>>,
    watch_scan_task: Option<Task<()>>,
    results: Vec<PathBuf>,
    search_offset: usize,
    search_more: bool,
    recent_visible: usize,
    recent_paths_visible: [usize; 2],
    pending_anchor: Option<(PathBuf, String)>,
    search_task: Option<Task<()>>,
    _search_subscription: Subscription,
    _appearance_subscription: Subscription,
    watch: Option<superfile_services::watch::WorkspaceWatch>,
    watch_task: Option<Task<()>>,
    watch_setup: Option<Task<()>>,
    refresh_task: Option<Task<()>>,
    pending_refresh: superfile_services::watch::Changes,
    force_refresh: bool,
    root: Option<PathBuf>,
    roots: Vec<PathBuf>,
    explorer: Option<Entity<Explorer>>,
    subscriptions: Vec<Subscription>,
    tabs: Vec<Tab>,
    active: Option<usize>,
    file_statistics: Entity<FileStatistics>,
    tab_scroll: ScrollHandle,
    error: Option<SharedString>,
    refresh_notice: Option<(SharedString, SharedString)>,
    loading: bool,
    loading_path: Option<PathBuf>,
    preview_origin: Option<header::Target>,
    preview_task: Option<Task<()>>,
    load_task: Option<Task<()>>,
    incoming_files: std::collections::VecDeque<loading::IncomingFile>,
    incoming_file_task: Option<Task<()>>,
    picker_task: Option<Task<()>>,
    file_sharing: sharing::FileSharing,
    picking: bool,
    save_task: Option<Task<()>>,
    save_cancel: Option<superfile_services::work::CancelOnDrop>,
    saving: Option<EntityId>,
    editing_locked: bool,
    usage: Option<usage::Segment>,
    scroll_usage: Option<usage::ScrollUsage>,
    scroll_usage_task: Option<Task<()>>,
    usage_task: Option<Task<()>>,
    usage_activation: Option<Subscription>,
    telemetry_edited: std::collections::HashSet<EntityId>,
    autosave: std::collections::HashMap<EntityId, (Subscription, Option<Task<()>>)>,
    save_queue: std::collections::VecDeque<(EntityId, bool)>,
    confirm_task: Option<Task<()>>,
    close_request: Option<editing::CloseRequest>,
    recovery_keys: std::collections::HashMap<EntityId, String>,
    edit_revision: u64,
    quit_approval: Option<u64>,
    quit_discards: Vec<EntityId>,
    context_menu_task: Option<Task<()>>,
}

impl Workspace {
    pub(super) fn readers(&self) -> impl Iterator<Item = &Reader> {
        self.tabs.iter().filter_map(Tab::as_reader)
    }

    pub(super) fn readers_mut(&mut self) -> impl Iterator<Item = &mut Reader> {
        self.tabs.iter_mut().filter_map(Tab::as_reader_mut)
    }

    fn open_or_activate_tab(
        &mut self,
        matches: impl Fn(&Tab) -> bool,
        create: impl FnOnce(&mut Window, &mut Context<Self>) -> Tab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.empty_home = false;
        self.results.clear();
        self.search_task = None;
        let index = if let Some(index) = self.tabs.iter().position(matches) {
            index
        } else {
            let tab = create(window, cx);
            self.tabs.insert(0, tab);
            0
        };
        self.activate_tab(index, window, cx);
    }

    pub(crate) fn show_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.community_themes.update(cx, |view, cx| view.reload(cx));
        self.open_or_activate_tab(
            |tab| matches!(tab, Tab::Themes),
            |_, _| Tab::Themes,
            window,
            cx,
        );
    }

    pub(crate) fn show_shortcuts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let already_open = self.tabs.iter().any(|tab| matches!(tab, Tab::Shortcuts(_)));
        if !already_open {
            superfile_services::telemetry::track("shortcuts_opened", []);
        }
        self.open_or_activate_tab(
            |tab| matches!(tab, Tab::Shortcuts(_)),
            |window, cx| {
                Tab::Shortcuts(cx.new(|cx| crate::app::shortcuts::Shortcuts::new_tab(window, cx)))
            },
            window,
            cx,
        );
    }

    pub(crate) fn show_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let already_open = self.tabs.iter().any(|tab| matches!(tab, Tab::About(_)));
        if !already_open {
            superfile_services::telemetry::track("about_opened", []);
        }
        self.open_or_activate_tab(
            |tab| matches!(tab, Tab::About(_)),
            |window, cx| Tab::About(cx.new(|cx| crate::views::about::About::new(window, cx))),
            window,
            cx,
        );
    }

    pub(crate) fn set_editing_locked(&mut self, locked: bool, cx: &mut Context<Self>) {
        self.editing_locked = locked;
        if locked {
            self.refresh_task = None;
        }
        for reader in self.readers_mut() {
            reader.set_editing_locked(locked, cx);
        }
        cx.notify();
    }
    pub(crate) fn unlock_and_refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_editing_locked(false, cx);
        self.refresh(window, cx);
        // Finish removing trashed readers before resuming paused autosaves.
        let view = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            let _ = view.update(cx, |view, cx| view.resume_queued_saves(window, cx));
        });
    }

    pub(crate) fn recent_visible(&self) -> usize {
        self.recent_visible
    }
    pub(crate) fn recent_paths_visible(&self, kind: crate::app::recent_paths::Kind) -> usize {
        self.recent_paths_visible[kind as usize]
    }
    pub(crate) fn show_more_recent_paths(
        &mut self,
        kind: crate::app::recent_paths::Kind,
        cx: &mut Context<Self>,
    ) {
        self.recent_paths_visible[kind as usize] += 5;
        cx.notify();
    }
    pub(crate) fn show_more_recent(&mut self, cx: &mut Context<Self>) {
        self.recent_visible = self
            .recent_visible
            .saturating_add(superfile_services::limits::WORKSPACE_RECENT_WORKSPACES);
        cx.notify();
    }

    pub(crate) fn matches_recent_workspace(
        &self,
        workspace: &superfile_services::preferences::RecentWorkspace,
    ) -> bool {
        self.recent_id == workspace.id
            || (!superfile_services::remote::is_remote_id(&workspace.id)
                && !superfile_services::remote::is_remote_id(&self.recent_id)
                && !workspace.folders.is_empty()
                && (self.roots == workspace.folders
                    || self.restoring_roots.as_ref() == Some(&workspace.folders)))
    }

    pub(crate) fn show_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor_font_picker.get_or_insert_with(|| {
            cx.new(|cx| editor_font_picker::EditorFontPicker::new(window, cx))
        });
        superfile_services::telemetry::track("settings_opened", []);
        self.integrations.update(cx, |view, cx| view.reload(cx));
        self.open_or_activate_tab(
            |tab| matches!(tab, Tab::Settings),
            |_, _| Tab::Settings,
            window,
            cx,
        );
    }

    pub(crate) fn refresh_language(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| {
            search.set_placeholder(
                superfile_services::locale::tr("Search files in workspace…"),
                window,
                cx,
            )
        });
        cx.notify();
    }

    pub fn new(path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.on_release(|view, _| {
            view.flush_usage();
            superfile_services::telemetry::track(
                "window_closed",
                [
                    (
                        "open_tabs",
                        superfile_services::telemetry::number(view.tabs.len() as u64),
                    ),
                    (
                        "workspace_folders",
                        superfile_services::telemetry::number(view.roots.len() as u64),
                    ),
                ],
            );
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(superfile_services::locale::tr("Search files in workspace…"))
        });
        let subscription = cx.subscribe_in(&search, window, |view, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                view.search_files(window, cx);
            }
        });
        let appearance_subscription = window.observe_window_appearance(|window, cx| {
            crate::app::sync_system_appearance(window, cx);
        });
        let accent_color = cx.new(|cx| {
            ColorPickerState::new(window, cx).default_value(rgb(crate::app::theme::color(cx).rgb()))
        });
        let accent_subscription = cx.subscribe(&accent_color, |_, _, event, cx| {
            let ColorPickerEvent::Change(value) = event;
            let color = value.map_or_else(Default::default, |color| {
                let rgb = color.to_rgb();
                let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u32;
                superfile_services::preferences::AccentColor::from_rgb(
                    channel(rgb.r) << 16 | channel(rgb.g) << 8 | channel(rgb.b),
                )
            });
            crate::app::theme::set_color(color, cx);
        });
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            if crate::app::updates::intercept_last_window_close(cx) {
                return false;
            }
            weak.update(cx, |v, cx| {
                if v.has_unsaved() || v.is_saving() {
                    v.request_close_window(window, cx);
                    false
                } else {
                    true
                }
            })
            .unwrap_or(true)
        });
        let mut workspace = Self {
            file_statistics: cx
                .new(|_| FileStatistics::new(crate::app::reader_jobs::shared_scheduler())),
            community_themes: cx
                .new(|cx| super::community_themes::CommunityThemes::new(window, cx)),
            integrations: cx.new(|_| super::integrations::Integrations::default()),
            remote: None,
            remote_dialog: None,
            remote_disconnected: false,
            remote_restore: None,
            remote_open_paths: Default::default(),
            workspace_window: None,
            workspace_name: None,
            workspace_rename: None,
            recent_id: format!(
                "{}-{:?}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos(),
                cx.entity_id(),
            ),
            restoring_roots: None,
            history: Vec::new(),
            history_cursor: None,
            navigating: false,
            history_swipe: None,
            sidebar_visible: true,
            sidebar_ratio: DEFAULT_SIDEBAR_RATIO,
            sidebar_window_width: 0.,
            sidebar_layout: cx.new(|_| gpui_kit::component::resizable::ResizableState::default()),
            empty_home: true,
            file_fullscreen: false,
            file_fullscreen_entered_window: false,
            file_fullscreen_seen_window: false,
            word_wrap: cx
                .try_global::<crate::app::ReaderPreferences>()
                .is_some_and(|p| p.word_wrap),
            preference_task: None,
            watch_scan_task: None,
            search,
            accent_color,
            editor_font_picker: None,
            _accent_subscription: accent_subscription,
            results: Vec::new(),
            search_offset: 0,
            search_more: false,
            recent_visible: superfile_services::limits::WORKSPACE_RECENT_WORKSPACES,
            recent_paths_visible: [5; 2],
            pending_anchor: None,
            search_task: None,
            _search_subscription: subscription,
            _appearance_subscription: appearance_subscription,
            watch: None,
            watch_task: None,
            watch_setup: None,
            refresh_task: None,
            pending_refresh: Default::default(),
            force_refresh: false,
            focus,
            root: None,
            roots: Vec::new(),
            explorer: None,
            subscriptions: Vec::new(),
            tabs: Vec::new(),
            active: None,
            tab_scroll: ScrollHandle::new(),
            error: None,
            refresh_notice: None,
            loading: false,
            loading_path: None,
            preview_origin: None,
            preview_task: None,
            load_task: None,
            incoming_files: std::collections::VecDeque::new(),
            incoming_file_task: None,
            picker_task: None,
            file_sharing: sharing::FileSharing::default(),
            picking: false,
            save_task: None,
            save_cancel: None,
            saving: None,
            editing_locked: crate::app::workspace_editors_locked(cx),
            usage: None,
            scroll_usage: None,
            scroll_usage_task: None,
            usage_task: None,
            usage_activation: None,
            telemetry_edited: Default::default(),
            autosave: Default::default(),
            save_queue: Default::default(),
            confirm_task: None,
            close_request: None,
            recovery_keys: Default::default(),
            edit_revision: 0,
            quit_approval: None,
            quit_discards: Vec::new(),
            context_menu_task: None,
        };
        workspace
            .subscriptions
            .push(cx.observe_window_bounds(window, |view, window, cx| {
                if !view.file_fullscreen {
                    return;
                }
                if window.is_fullscreen() {
                    view.file_fullscreen_seen_window = true;
                } else if view.file_fullscreen_seen_window {
                    view.set_file_fullscreen(false, window);
                    view.sidebar_window_width = 0.;
                    cx.notify();
                }
            }));

        let mut save_revision = crate::app::file_policy::save_revision(cx);
        workspace
            .subscriptions
            .push(cx.observe_global_in::<crate::app::file_policy::Settings>(
                window,
                move |view, window, cx| {
                    let next = crate::app::file_policy::save_revision(cx);
                    if next != save_revision {
                        save_revision = next;
                        view.reschedule_autosaves(window, cx);
                    }
                },
            ));

        workspace.usage_activation =
            Some(cx.observe_window_activation(window, |view, window, cx| {
                view.update_usage(window, cx);
                if window.is_window_active() && matches!(view.active_tab(), Some(Tab::Settings)) {
                    view.integrations.update(cx, |view, cx| view.reload(cx));
                }
                cx.notify();
            }));
        workspace.start_usage_timer(window, cx);
        if let Some(path) = path {
            workspace.open_path(path, window, cx);
        }
        workspace
    }
}

impl Workspace {
    pub(crate) fn is_home(&self) -> bool {
        match self.active_tab() {
            Some(Tab::Start) => true,
            Some(_) => false,
            None => self.empty_home,
        }
    }

    pub(crate) fn show_home(&mut self, cx: &mut Context<Self>) {
        self.preview_origin = None;
        self.preview_task = None;
        self.empty_home = true;
        if !self.tabs.is_empty() {
            let index =
                if let Some(index) = self.tabs.iter().position(|tab| matches!(tab, Tab::Start)) {
                    index
                } else {
                    self.tabs.insert(0, Tab::Start);
                    0
                };
            self.active = Some(index);
            self.tab_scroll.scroll_to_item(index);
        }
        if let Some(explorer) = &self.explorer {
            explorer.update(cx, |view, cx| view.clear_clicked_selection(cx));
        }
        self.sync_workspace(cx);
        cx.notify();
    }
}
