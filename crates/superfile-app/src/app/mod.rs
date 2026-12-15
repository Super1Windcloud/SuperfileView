mod about;
pub mod actions;
mod askpass;
mod assets;
pub(crate) mod atom_material_icons;
pub(crate) mod code_theme;
pub(crate) mod default_applications;
pub(crate) mod diagram_engine;
pub(crate) mod diagram_palette;
pub(crate) mod document_session;
pub(crate) mod edit_session;
pub(crate) mod editor_font;
pub(crate) mod file_icon_theme;
pub(crate) mod file_policy;
#[cfg(target_os = "macos")]
mod icon;
mod image_http;
mod instance;
pub(crate) mod languages;
pub(crate) mod media_prepare;
pub(crate) mod menus;
pub(crate) mod reader_jobs;
#[cfg(feature = "reader-measurements")]
pub(crate) mod reader_measurement;
pub(crate) mod recent_paths;
pub(crate) mod recovery;
pub(crate) mod remote;
mod remote_open;
pub(crate) mod sharing;
pub(crate) mod shortcuts;
pub(crate) mod spreadsheet_prepare;
mod startup_recovery;
pub(crate) mod system_open;
pub(crate) mod telemetry;
pub(crate) mod text_zoom;
pub(crate) mod theme;
pub(crate) mod ui_font_size;
pub(crate) mod updates;
pub(crate) mod workspace_sessions;

use anyhow::Result;
use gpui_kit::*;

use crate::views::{workspace::Workspace, workspace_window::WorkspaceWindow};
use actions::{
    About, AddFolder, CheckForUpdates, CloseWindow, CloseWorkspace, DefaultApplications,
    InstallCli, KeyboardShortcuts, LanguageChinese, LanguageEnglish, LanguageSystem, NavigateBack,
    NavigateForward, NewFile, NewWindow, NextTab, OpenFile, OpenFolder, OpenSettings, OpenThemes,
    PreviousTab, Quit, Refresh, SaveFile, SearchWorkspace, SupportedFormats, ToggleDarkMode,
    TogglePreview, ToggleSidebar, ToggleWordWrap,
};

pub struct ReaderPreferences {
    pub word_wrap: bool,
    pub html_preview: bool,
    pub markdown_preview: bool,
    pub csv_preview: bool,
    pub preview_save_task: Option<Task<()>>,
}
impl Global for ReaderPreferences {}

#[derive(Default)]
struct AppearanceSaveTask(Option<Task<()>>);
impl Global for AppearanceSaveTask {}

#[derive(Default)]
struct WorkspaceSaveTask(Option<Task<()>>);
impl Global for WorkspaceSaveTask {}

#[derive(Default)]
struct ExplorerSaveTask(Option<Task<()>>);
impl Global for ExplorerSaveTask {}

pub(crate) fn remember_explorer(
    roots: Vec<std::path::PathBuf>,
    expanded: superfile_services::preferences::ExplorerExpansion,
    cx: &mut App,
) {
    if !cx.has_global::<ExplorerSaveTask>() {
        return;
    }
    let previous = cx.global_mut::<ExplorerSaveTask>().0.take();
    let task = cx.spawn(async move |cx| {
        if let Some(previous) = previous {
            previous.await;
        }
        let result = cx
            .background_executor()
            .spawn(async move {
                superfile_services::preferences::save_explorer_expansion(&roots, &expanded)
            })
            .await;
        if let Err(error) = result {
            log::error!("Cannot remember file tree: {error:#}");
        }
    });
    cx.global_mut::<ExplorerSaveTask>().0 = Some(task);
}

#[derive(Default)]
pub(crate) struct RecentWorkspaces(pub Vec<superfile_services::preferences::RecentWorkspace>);
impl Global for RecentWorkspaces {}

fn load_recent_workspaces(cx: &mut App) {
    let task = cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async { superfile_services::preferences::recent_workspaces() })
            .await;
        match result {
            Ok(recent) => cx.update(|cx| {
                cx.global_mut::<RecentWorkspaces>().0 = recent;
                cx.refresh_windows();
            }),
            Err(error) => log::error!("Cannot load recent workspaces: {error:#}"),
        }
    });
    cx.global_mut::<WorkspaceSaveTask>().0 = Some(task);
}

pub(crate) fn remember_named_workspace(
    workspace: superfile_services::preferences::RecentWorkspace,
    cx: &mut App,
) {
    let previous = cx.global_mut::<WorkspaceSaveTask>().0.take();
    let task = cx.spawn(async move |cx| {
        if let Some(previous) = previous {
            previous.await;
        }
        let result = cx
            .background_executor()
            .spawn(async move {
                let folders = workspace.folders.clone();
                let remote = superfile_services::remote::is_remote_id(&workspace.id);
                let recent = superfile_services::preferences::remember_recent_workspace(workspace)?;
                if !remote {
                    superfile_services::preferences::save_workspace_folders(&folders)?;
                }
                anyhow::Ok(recent)
            })
            .await;
        match result {
            Ok(recent) => cx.update(|cx| {
                cx.global_mut::<RecentWorkspaces>().0 = recent;
                cx.refresh_windows();
            }),
            Err(error) => log::error!("Cannot remember workspace: {error:#}"),
        }
    });
    cx.global_mut::<WorkspaceSaveTask>().0 = Some(task);
}

pub(crate) fn relocate_recent_workspaces(
    old: std::path::PathBuf,
    new: std::path::PathBuf,
    cx: &mut App,
) {
    if !cx.has_global::<WorkspaceSaveTask>() {
        return;
    }
    let previous = cx.global_mut::<WorkspaceSaveTask>().0.take();
    let task = cx.spawn(async move |cx| {
        if let Some(previous) = previous {
            previous.await;
        }
        let result = cx
            .background_executor()
            .spawn(async move {
                superfile_services::preferences::relocate_recent_workspaces(&old, &new)
            })
            .await;
        match result {
            Ok(recent) => cx.update(|cx| {
                cx.global_mut::<RecentWorkspaces>().0 = recent;
                cx.refresh_windows();
            }),
            Err(error) => log::error!("Cannot update moved workspace paths: {error:#}"),
        }
    });
    cx.global_mut::<WorkspaceSaveTask>().0 = Some(task);
}

pub(crate) fn remove_recent_workspace(id: String, cx: &mut App) {
    cx.global_mut::<RecentWorkspaces>()
        .0
        .retain(|workspace| workspace.id != id);
    cx.refresh_windows();
    let previous = cx.global_mut::<WorkspaceSaveTask>().0.take();
    let task = cx.spawn(async move |cx| {
        if let Some(previous) = previous {
            previous.await;
        }
        let result = cx
            .background_executor()
            .spawn(async move { superfile_services::preferences::remove_recent_workspace(&id) })
            .await;
        match result {
            Ok(recent) => cx.update(|cx| {
                cx.global_mut::<RecentWorkspaces>().0 = recent;
                cx.refresh_windows();
            }),
            Err(error) => log::error!("Cannot remove recent workspace: {error:#}"),
        }
    });
    cx.global_mut::<WorkspaceSaveTask>().0 = Some(task);
}

pub(crate) struct AppearancePreference(pub superfile_services::preferences::Appearance);
impl Global for AppearancePreference {}

pub(crate) fn sync_system_appearance(window: &mut Window, cx: &mut App) {
    if cx
        .try_global::<AppearancePreference>()
        .is_none_or(|preference| {
            preference.0 == superfile_services::preferences::Appearance::System
        })
    {
        gpui_kit::component::Theme::sync_system_appearance(Some(window), cx);
        theme::apply(cx);
    }
}

pub(crate) fn open_recent_workspace(
    workspace: superfile_services::preferences::RecentWorkspace,
    cx: &mut App,
) {
    if updates::busy(cx) {
        return;
    }
    open_workspace_with_session(None, Some(workspace_sessions::restore(workspace, cx)), cx);
}

pub(crate) fn toggle_dark_mode(cx: &mut App) {
    use superfile_services::preferences::Appearance;
    let appearance = if gpui_kit::component::Theme::global(cx).is_dark() {
        Appearance::Light
    } else {
        Appearance::Dark
    };
    set_appearance(appearance, cx);
}

pub(crate) fn set_appearance(
    appearance: superfile_services::preferences::Appearance,
    cx: &mut App,
) {
    if updates::busy(cx) {
        return;
    }
    superfile_services::telemetry::track(
        "theme_changed",
        [(
            "appearance",
            superfile_services::telemetry::text(match appearance {
                superfile_services::preferences::Appearance::System => "system",
                superfile_services::preferences::Appearance::Light => "light",
                superfile_services::preferences::Appearance::Dark => "dark",
            }),
        )],
    );
    cx.global_mut::<AppearancePreference>().0 = appearance;
    apply_appearance(appearance, cx);
    let previous = cx.global_mut::<AppearanceSaveTask>().0.take();
    let task = cx.spawn(async move |cx| {
        // Serialize writes so rapid toggles cannot restore an older preference.
        if let Some(previous) = previous {
            previous.await;
        }
        let result = cx
            .background_executor()
            .spawn(async move { superfile_services::preferences::save_appearance(appearance) })
            .await;
        if let Err(error) = result {
            cx.update(|cx| {
                if let Some((_, handle)) = cx.global::<OpenWorkspaces>().0.last().cloned() {
                    let _ = handle.update(cx, |_, window, cx| {
                        drop(crate::views::prompt::open(
                            window,
                            PromptLevel::Warning,
                            &superfile_services::locale::tr("Cannot remember appearance"),
                            Some(&format!("{error:#}")),
                            &[superfile_services::locale::tr("OK").as_str()],
                            cx,
                        ));
                    });
                }
            });
        }
    });
    cx.global_mut::<AppearanceSaveTask>().0 = Some(task);
}

fn apply_appearance(appearance: superfile_services::preferences::Appearance, cx: &mut App) {
    use gpui_kit::component::{Theme, ThemeMode};
    use superfile_services::preferences::Appearance;
    match appearance {
        Appearance::System => {
            cx.set_window_appearance(None);
            Theme::sync_system_appearance(None, cx);
        }
        Appearance::Light => {
            cx.set_window_appearance(Some(WindowAppearance::Light));
            Theme::change(ThemeMode::Light, None, cx);
        }
        Appearance::Dark => {
            cx.set_window_appearance(Some(WindowAppearance::Dark));
            Theme::change(ThemeMode::Dark, None, cx);
        }
    }
    theme::apply(cx);
}

pub(crate) fn open_workspace_tab(
    cx: &mut App,
    open: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
) {
    if updates::busy(cx) {
        return;
    }
    if !cx
        .global::<OpenWorkspaces>()
        .0
        .iter()
        .any(|(view, _)| view.upgrade().is_some())
    {
        if !cx.has_global::<OpeningWindow>() {
            open_workspace(None, cx);
        }
        after_window_open(cx, move |cx| show_workspace_tab(cx, open));
        return;
    }
    show_workspace_tab(cx, open);
}

fn show_workspace_tab(
    cx: &mut App,
    open: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
) {
    let active = cx.active_window();
    let target = cx
        .global::<OpenWorkspaces>()
        .0
        .iter()
        .rev()
        .find(|(view, handle)| {
            Some(*handle) == active
                && view
                    .upgrade()
                    .is_some_and(|view| view.read(cx).is_visible_workspace(cx))
        })
        .or_else(|| {
            cx.global::<OpenWorkspaces>()
                .0
                .iter()
                .rev()
                .find(|(view, _)| {
                    view.upgrade()
                        .is_some_and(|view| view.read(cx).is_visible_workspace(cx))
                })
        })
        .cloned();
    if let Some((view, handle)) = target {
        let mut callback = Some(open);
        let updated = handle
            .update(cx, |_, window, cx| {
                let open = callback.take().unwrap();
                let _ = view.update(cx, |view, cx| open(view, window, cx));
                window.activate_window();
            })
            .is_ok();
        if updated {
            cx.activate(true);
        } else if let Some(open) = callback {
            cx.defer(move |cx| open_workspace_tab(cx, open));
        }
    }
}

fn show_settings(cx: &mut App) {
    show_preferences(false, cx);
}

fn show_preferences(themes: bool, cx: &mut App) {
    open_workspace_tab(cx, move |view, window, cx| {
        if themes {
            view.show_themes(window, cx);
        } else {
            view.show_settings(window, cx);
        }
    });
}

fn show_about(cx: &mut App) {
    about::open(cx);
}

pub fn print_build_info() {
    println!(
        "{}",
        serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "build": env!("SUPERFILE_BUILD_NUMBER"),
            "telemetry_environment": superfile_services::telemetry::environment(),
            "is_debug": superfile_services::telemetry::is_debug(),
            "debug_assertions": cfg!(debug_assertions),
        })
    );
}

pub fn run() -> Result<()> {
    if std::env::var_os("SUPERFILE_SSH_ASKPASS").is_some() {
        return remote::askpass();
    }
    #[cfg(feature = "reader-measurements")]
    let startup = reader_measurement::StartupMeasurement::start();

    use superfile_services::cli::{self, CliAction};
    let action = match cli::parse_env_args() {
        Ok(action) => action,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    let options = match action {
        CliAction::Help => {
            println!("{}", cli::help_text(cfg!(feature = "reader-measurements")));
            return Ok(());
        }
        CliAction::Version => {
            println!("{}", cli::version_text());
            return Ok(());
        }
        CliAction::Launch(options) => options,
    };

    let urls = cli::resolve_urls(&options)?;
    let argv0 = std::env::args_os().next();
    if cli::should_detach(&options, argv0.as_deref()) {
        if superfile_services::instance::try_forward(&urls)? {
            return Ok(());
        }
        let executable = std::env::current_exe()?;
        cli::spawn_detached(&executable, &urls)?;
        return Ok(());
    }

    use superfile_services::instance::Launch;
    let Launch::Primary(instance, mut urls) = superfile_services::instance::launch(urls)? else {
        return Ok(());
    };
    superfile_services::diagnostics::initialize()?;
    if let Err(error) = superfile_services::storage::initialize(&instance) {
        log::error!("Cannot initialize application data: {error:#}");
        return startup_recovery::run(instance, urls, format!("{error:#}"));
    }
    let language = superfile_services::preferences::language().unwrap_or_else(|| "system".into());
    superfile_services::locale::set(&language);
    let remote_catalog = superfile_services::remote::load_catalog().unwrap_or_else(|error| {
        log::error!("Cannot load SSH connections: {error:#}");
        Default::default()
    });
    let saved_sessions =
        superfile_services::preferences::workspace_sessions().unwrap_or_else(|error| {
            log::error!("Cannot restore workspace files: {error:#}");
            Default::default()
        });
    let saved_windows =
        superfile_services::preferences::window_sessions().unwrap_or_else(|error| {
            log::error!("Cannot restore workspace windows: {error:#}");
            Default::default()
        });
    let file_policy = superfile_services::preferences::file_policy().unwrap_or_else(|error| {
        log::warn!("Cannot load file preferences: {error:#}");
        Default::default()
    });
    let word_wrap = superfile_services::preferences::word_wrap();
    let shortcut_overrides =
        superfile_services::preferences::shortcut_overrides().unwrap_or_else(|error| {
            log::warn!("Cannot load keyboard shortcuts: {error:#}");
            Default::default()
        });
    let reader_font_offset = superfile_services::preferences::reader_font_offset();
    let ui_font_size = superfile_services::preferences::ui_font_size();
    let appearance = superfile_services::preferences::appearance();
    let file_icon_theme = superfile_services::preferences::file_icon_theme();
    let imported_icon_themes =
        superfile_services::file_icon_themes::load().unwrap_or_else(|error| {
            log::warn!("Cannot load imported file icon themes: {error:#}");
            Vec::new()
        });
    let editor_font = superfile_services::preferences::editor_font_family();
    let imported_fonts = superfile_services::editor_fonts::load().unwrap_or_else(|error| {
        log::warn!("Cannot load imported editor fonts: {error:#}");
        Vec::new()
    });
    let theme_preferences = superfile_services::preferences::theme_preferences();
    let code_themes = superfile_services::code_themes::load().unwrap_or_else(|error| {
        log::warn!("Cannot load code themes: {error:#}");
        Default::default()
    });
    let theme_scheme = theme_preferences
        .scheme
        .as_deref()
        .map(|id| {
            superfile_services::themes::load(id, &Default::default()).map(|package| package.scheme)
        })
        .transpose();
    let html_preview = superfile_services::preferences::preview_mode("html");
    let markdown_preview = superfile_services::preferences::preview_mode("markdown");
    let csv_preview = superfile_services::preferences::preview_mode("csv");
    let telemetry_consent = superfile_services::preferences::telemetry_consent();
    let application = gpui_kit::application().with_assets(assets::Assets);
    let image_client = image_http::ImageHttpClient::new(application.background_executor());
    let application = application.with_http_client(std::sync::Arc::new(image_client));
    let context = std::rc::Rc::new(std::cell::RefCell::new(None::<AsyncApp>));
    let pending = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let open_context = context.clone();
    let open_pending = pending.clone();
    application.on_open_urls(move |urls| {
        if let Some(app) = open_context.borrow().clone() {
            app.clone()
                .foreground_executor()
                .spawn(async move {
                    app.update(|cx| open_system_files(urls, cx));
                })
                .detach();
        } else {
            open_pending.borrow_mut().extend(urls);
        }
    });
    application.on_reopen(instance::activate);
    application.run(move |cx| {
        #[cfg(target_os = "macos")]
        icon::set();
        #[cfg(feature = "reader-measurements")]
        if let Some(startup) = startup {
            startup.observe(cx);
        }
        gpui_kit::init(cx);
        instance::init(instance, cx);
        remote::init(remote_catalog, cx);
        system_open::init(cx);
        remote_open::init(cx);
        telemetry::initialize(telemetry_consent, cx);
        cx.set_quit_mode(QuitMode::Default);
        gpui_kit::component::set_locale(superfile_services::locale::code());
        cx.set_global(LanguageSaveTask::default());
        cx.set_global(LanguagePreference(language));
        cx.set_global(AppearancePreference(appearance));
        theme::init(theme_preferences, theme_scheme, cx);
        code_theme::init(code_themes, cx);
        file_icon_theme::init(file_icon_theme, imported_icon_themes, cx);
        editor_font::init(editor_font, imported_fonts, cx);
        apply_appearance(appearance, cx);
        ui_font_size::init(ui_font_size, cx);
        cx.set_global(AppearanceSaveTask::default());
        cx.set_global(WorkspaceSaveTask::default());
        cx.set_global(ExplorerSaveTask::default());
        cx.set_global(workspace_sessions::SavedWorkspaces {
            sessions: saved_sessions,
            write: None,
            windows: saved_windows,
            window_write: None,
            restoring: false,
        });
        cx.on_app_quit(|cx| {
            let instance = instance::stop(cx);
            sharing::close_clipboard(cx);
            log::info!("application quit requested");
            log::logger().flush();
            let mut reader_writes = Vec::new();
            for (view, _) in OpenWorkspaces::windows(cx) {
                let _ = view.update(cx, |view, cx| {
                    view.flush_usage();
                    view.remember_session(cx);
                    reader_writes.extend(view.take_reader_writes(cx));
                    reader_writes.extend(view.take_preference_write());
                });
            }
            workspace_sessions::checkpoint_windows(cx);
            let window_sessions = cx
                .global_mut::<workspace_sessions::SavedWorkspaces>()
                .window_write
                .take();
            let telemetry = telemetry::shutdown(cx);
            let accent_write = theme::take_write(cx);
            let code_theme_write = code_theme::take_write(cx);
            let text_zoom_write = text_zoom::take_write(cx);
            let policy_write = file_policy::take_write(cx);
            let ui_font_write = ui_font_size::take_write(cx);
            let shortcut_write = shortcuts::take_write(cx);
            let file_icon_theme_write = file_icon_theme::take_write(cx);
            let editor_font_write = editor_font::take_write(cx);
            let recovery = recovery::shutdown(cx);
            let pending = cx.global_mut::<ExplorerSaveTask>().0.take();
            let workspace = cx.global_mut::<WorkspaceSaveTask>().0.take();
            let recent_paths = recent_paths::take_write(cx);
            let associations = default_applications::take_write(cx);
            let (update_task, update_preferences, restart) = updates::shutdown(cx);
            let remote_connections = cx.global_mut::<remote::Connections>().write.take();
            let sessions = cx
                .global_mut::<workspace_sessions::SavedWorkspaces>()
                .write
                .take();
            async move {
                if let Some(write) = accent_write {
                    write.await;
                }
                if let Some(write) = code_theme_write {
                    write.await;
                }
                if let Some(write) = text_zoom_write {
                    write.await;
                }
                if let Some(write) = policy_write {
                    write.await;
                }
                if let Some(write) = ui_font_write {
                    write.await;
                }
                if let Some(write) = shortcut_write {
                    write.await;
                }
                if let Some(write) = file_icon_theme_write {
                    write.await;
                }
                if let Some(write) = editor_font_write {
                    write.await;
                }
                for write in reader_writes {
                    write.await;
                }
                if let Some(recovery) = recovery
                    && let Err(error) = recovery.await
                {
                    log::error!("draft recovery shutdown: {error:#}");
                }
                if let Some(telemetry) = telemetry {
                    telemetry.await;
                }
                if let Some(pending) = pending {
                    pending.await;
                }
                if let Some(workspace) = workspace {
                    workspace.await;
                }
                if let Some(recent_paths) = recent_paths {
                    recent_paths.await;
                }
                if let Some(associations) = associations {
                    associations.await;
                }
                if let Some(connections) = remote_connections {
                    connections.await;
                }
                if let Some(sessions) = sessions {
                    sessions.await;
                }
                if let Some(window_sessions) = window_sessions {
                    window_sessions.await;
                }
                if let Some(task) = update_task {
                    task.await;
                }
                if let Some(task) = update_preferences {
                    task.await;
                }
                // Keep ownership during all shutdown writes, then let the
                // replacement process acquire it before opening a window.
                drop(instance);
                if let Some(executable) = restart
                    && let Err(error) = superfile_services::updates::relaunch(&executable)
                {
                    log::error!("Update restart failed: {error:#}");
                }
            }
        })
        .detach();
        cx.set_global(RecentWorkspaces::default());
        load_recent_workspaces(cx);
        recent_paths::init(cx);
        languages::init();
        file_policy::init(file_policy, cx);
        cx.set_global(ReaderPreferences {
            word_wrap,
            html_preview,
            markdown_preview,
            csv_preview,
            preview_save_task: None,
        });
        text_zoom::init(reader_font_offset, cx);
        cx.set_global(OpenWorkspaces::default());
        remote::monitor_status(cx);
        cx.set_global(QuitSession::default());
        recovery::init(cx);
        updates::init(cx);
        *context.borrow_mut() = Some(cx.to_async());
        gpui_kit::component::Theme::set_scrollbar_mode(
            gpui_kit::component::scroll::ScrollbarMode::Hover,
            cx,
        );
        crate::views::explorer::Explorer::init(cx);
        telemetry::observe_commands(cx);
        cx.bind_keys([
            KeyBinding::new("space", actions::BookNextPage, Some("Ebook")),
            KeyBinding::new("shift-space", actions::BookPreviousPage, Some("Ebook")),
            KeyBinding::new("pagedown", actions::BookNextPage, Some("Ebook")),
            KeyBinding::new("pageup", actions::BookPreviousPage, Some("Ebook")),
            KeyBinding::new("right", actions::BookNextChapter, Some("Ebook")),
            KeyBinding::new("left", actions::BookPreviousChapter, Some("Ebook")),
            shortcuts::binding(
                cx,
                "secondary-shift-t",
                actions::BookContents,
                Some("Ebook"),
            ),
        ]);
        cx.on_action(|_: &Quit, cx| request_quit(cx));
        cx.on_action(|_: &NewWindow, cx| {
            if !updates::busy(cx) {
                open_workspace(None, cx);
            }
        });
        cx.on_action(|_: &DefaultApplications, cx| default_applications::open(cx));
        cx.on_action(|_: &ToggleDarkMode, cx| toggle_dark_mode(cx));
        cx.on_action(|_: &About, cx| show_about(cx));
        cx.on_action(|_: &OpenSettings, cx| show_settings(cx));
        cx.on_action(|_: &OpenThemes, cx| show_preferences(true, cx));
        cx.on_action(|_: &LanguageSystem, cx| change_language("system", cx));
        cx.on_action(|_: &LanguageChinese, cx| change_language("zh-CN", cx));
        cx.on_action(|_: &LanguageEnglish, cx| change_language("en", cx));
        cx.on_action(|_: &KeyboardShortcuts, cx| shortcuts::open(cx));
        cx.on_action(|_: &SupportedFormats, cx| crate::views::supported_formats::open(cx));
        cx.on_action(|_: &InstallCli, cx| install_cli(cx));
        cx.on_action(|_: &CheckForUpdates, cx| updates::open(cx));
        cx.bind_keys([
            shortcuts::binding(cx, "secondary-q", Quit, None),
            shortcuts::binding(cx, "secondary-,", OpenSettings, None),
            shortcuts::binding(cx, "secondary-shift-n", NewWindow, None),
            shortcuts::binding(cx, "secondary-n", NewFile, None),
            shortcuts::binding(cx, "secondary-o", OpenFile, None),
            shortcuts::binding(cx, "secondary-s", SaveFile, None),
            shortcuts::binding(cx, "secondary-shift-s", actions::SaveFileAs, None),
            shortcuts::binding(cx, "secondary-shift-o", OpenFolder, None),
            shortcuts::binding(cx, "secondary-r", Refresh, None),
            shortcuts::binding(cx, "secondary-w", CloseWindow, None),
            shortcuts::binding(cx, "secondary-shift-w", CloseWorkspace, None),
            shortcuts::binding(cx, "secondary-alt-o", AddFolder, None),
            shortcuts::binding(cx, "secondary-p", SearchWorkspace, None),
            shortcuts::binding(cx, "secondary-shift-f", actions::FindInFiles, None),
            shortcuts::binding(cx, "secondary-f", gpui_kit::component::input::Search, None),
            shortcuts::binding(cx, "secondary-g", crate::views::NextMatch, None),
            shortcuts::binding(cx, "secondary-shift-g", crate::views::PreviousMatch, None),
            KeyBinding::new("f3", crate::views::NextMatch, None),
            KeyBinding::new("shift-f3", crate::views::PreviousMatch, None),
            shortcuts::binding(cx, "secondary-b", ToggleSidebar, None),
            shortcuts::binding(cx, "secondary-shift-v", TogglePreview, None),
            KeyBinding::new("alt-z", ToggleWordWrap, None),
            shortcuts::binding(cx, "secondary-c", gpui_kit::component::input::Copy, None),
            KeyBinding::new("ctrl-c", gpui_kit::component::input::Copy, None),
            KeyBinding::new("ctrl-x", gpui_kit::component::input::Cut, Some("Input")),
            KeyBinding::new("ctrl-v", gpui_kit::component::input::Paste, Some("Input")),
            shortcuts::binding(cx, "secondary-shift-]", NextTab, None),
            shortcuts::binding(cx, "secondary-shift-[", PreviousTab, None),
            KeyBinding::new("ctrl-tab", NextTab, None),
            KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
            KeyBinding::new("alt-left", NavigateBack, None),
            KeyBinding::new("alt-right", NavigateForward, None),
            shortcuts::binding(cx, "secondary-alt-t", ToggleDarkMode, None),
            KeyBinding::new("f1", KeyboardShortcuts, None),
        ]);
        shortcuts::install(shortcut_overrides, cx);
        menus::update(cx);
        cx.on_window_closed(|cx, closed| {
            cx.global_mut::<OpenWorkspaces>()
                .0
                .retain(|(_, handle)| handle.window_id() != closed);
            cx.refresh_windows();
        })
        .detach();

        // Preserve the original cold-start workspace behavior for a lone local path.
        let local = if urls.len() == 1 && pending.borrow().is_empty() {
            url::Url::parse(&urls[0])
                .ok()
                .filter(|url| url.scheme() == "file")
                .and_then(|url| url.to_file_path().ok())
        } else {
            None
        };
        if local.is_some() {
            urls.clear();
        }
        urls.append(&mut pending.borrow_mut());
        updates::start_application(local, urls, cx);
    });
    Ok(())
}

pub(crate) fn reveal_existing_file(
    path: &std::path::Path,
    exclude: Option<EntityId>,
    cx: &mut App,
) -> bool {
    reveal_open_file(path, exclude, false, cx)
}

fn reveal_open_file(
    path: &std::path::Path,
    exclude: Option<EntityId>,
    from_system: bool,
    cx: &mut App,
) -> bool {
    let windows = OpenWorkspaces::windows(cx);
    windows
        .into_iter()
        .filter(|(view, _)| Some(view.entity_id()) != exclude)
        .any(|(view, handle)| {
            handle
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        let revealed = view.reveal_file_path(path, window, cx);
                        if revealed && from_system {
                            view.offer_external_association(path, window, cx);
                        }
                        revealed
                    })
                    .unwrap_or(false)
                })
                .unwrap_or(false)
        })
}

fn install_cli(cx: &mut App) {
    if updates::busy(cx) {
        return;
    }
    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async { superfile_services::cli::install_cli() })
            .await;
        cx.update(|cx| {
            let (success, message) = match result {
                Ok(outcome) => {
                    let path = outcome.path.display().to_string();
                    if outcome.in_path {
                        (
                            true,
                            superfile_services::locale::tr(
                                "Installed 'superfile' command at {path}",
                            )
                            .replace("{path}", &path),
                        )
                    } else {
                        let dir = outcome
                            .path
                            .parent()
                            .map(|dir| dir.display().to_string())
                            .unwrap_or_default();
                        (
                            true,
                            superfile_services::locale::tr(
                                "Installed 'superfile' command at {path}. Add {dir} to PATH to use it from any terminal.",
                            )
                            .replace("{path}", &path)
                            .replace("{dir}", &dir),
                        )
                    }
                }
                Err(error) => {
                    log::error!("Cannot install CLI command: {error:#}");
                    (
                        false,
                        superfile_services::locale::tr(
                            "Could not install 'superfile' command: {error}",
                        )
                        .replace("{error}", &format!("{error:#}")),
                    )
                }
            };
            let target = cx
                .active_window()
                .or_else(|| cx.windows().into_iter().next());
            if let Some(window) = target {
                let _ = window.update(cx, |_, window, cx| {
                    use gpui_kit::component::{WindowExt, notification::Notification};
                    let notification = if success {
                        Notification::success(message)
                    } else {
                        Notification::error(message)
                    };
                    window.push_notification(notification, cx);
                });
            }
        });
    })
    .detach();
}

fn recent_workspace_for(
    path: &std::path::Path,
    cx: &App,
) -> Option<superfile_services::preferences::RecentWorkspace> {
    cx.try_global::<RecentWorkspaces>()?
        .0
        .iter()
        .find(|workspace| workspace.folders.as_slice() == [path.to_path_buf()])
        .cloned()
}

fn active_visible_workspace(cx: &App) -> Option<(Entity<Workspace>, AnyWindowHandle)> {
    let active = cx.active_window();
    let mut windows = OpenWorkspaces::windows(cx);
    windows.sort_by_key(|(_, handle)| Some(*handle) == active);
    windows.into_iter().rev().find_map(|(weak, handle)| {
        let view = weak.upgrade()?;
        view.read(cx)
            .is_visible_workspace(cx)
            .then_some((view, handle))
    })
}

fn open_file_in_active_workspace(path: std::path::PathBuf, cx: &mut App) {
    let windows = OpenWorkspaces::windows(cx);
    let reused = windows.iter().rev().any(|(view, handle)| {
        handle
            .update(cx, |_, window, cx| {
                view.update(cx, |v, cx| {
                    !v.is_remote_workspace()
                        && v.is_visible_workspace(cx)
                        && v.open_system_file(path.clone(), window, cx)
                })
                .unwrap_or(false)
            })
            .unwrap_or(false)
    });
    if reused {
        cx.activate(true);
    } else {
        open_external_workspace(path, cx);
    }
}

fn open_files_in_new_window(paths: Vec<std::path::PathBuf>, cx: &mut App) {
    if paths.is_empty() {
        return;
    }
    with_local_workspace(cx, move |view, window, cx| {
        for path in paths {
            view.open_system_file(path, window, cx);
        }
    });
}

fn url_file_path(url: &url::Url) -> Option<std::path::PathBuf> {
    (url.scheme() == "file")
        .then(|| url.to_file_path().ok())
        .flatten()
        .map(|path| std::fs::canonicalize(&path).unwrap_or(path))
}

fn open_cli_url(url: &url::Url, cx: &mut App) -> bool {
    let Ok(Some(request)) = superfile_services::cli::decode_open_cli_url(url) else {
        return false;
    };
    let mut file_paths = Vec::new();
    let mut other_urls = Vec::new();
    for value in request.urls {
        if let Ok(parsed) = url::Url::parse(&value)
            && let Some(path) = url_file_path(&parsed)
        {
            file_paths.push(path);
        } else {
            other_urls.push(value);
        }
    }

    if request.add {
        let (folders, files): (Vec<_>, Vec<_>) = file_paths
            .into_iter()
            .partition(|path| path.is_dir() && !superfile_services::preview::is_iwork(path));
        let add = move |view: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
            view.add_folder_paths(folders, window, cx);
            for file in files {
                view.open_system_file(file, window, cx);
            }
        };
        if !request.new_window
            && let Some((view, handle)) = active_visible_workspace(cx)
            && !view.read(cx).is_remote_workspace()
        {
            let _ = handle.update(cx, |_, window, cx| {
                view.update(cx, |view, cx| add(view, window, cx));
                window.activate_window();
            });
            cx.activate(true);
        } else {
            with_local_workspace(cx, add);
        }
    } else if request.new_window {
        if file_paths.is_empty() && other_urls.is_empty() {
            open_workspace(None, cx);
        } else {
            let (folders, files): (Vec<_>, Vec<_>) = file_paths
                .into_iter()
                .partition(|path| path.is_dir() && !superfile_services::preview::is_iwork(path));
            for folder in folders {
                open_workspace(Some(folder), cx);
            }
            open_files_in_new_window(files, cx);
        }
    }

    if !other_urls.is_empty() {
        open_system_files(other_urls, cx);
    }
    true
}

fn open_system_files(urls: Vec<String>, cx: &mut App) {
    updates::interrupt_for_files(cx);
    if updates::queue_files(&urls, cx) {
        return;
    }
    for value in urls {
        // Resolve the destination after earlier requests have registered their tabs.
        after_window_open(cx, move |cx| {
            let Ok(url) = url::Url::parse(&value) else {
                return;
            };
            if remote_open::receive(&url, cx)
                || open_cli_url(&url, cx)
                || system_open::receive(&url, cx)
            {
                return;
            }
            if let Some(path) = url_file_path(&url) {
                if path.is_dir() && !superfile_services::preview::is_iwork(&path) {
                    open_folder_workspace(path.clone(), recent_workspace_for(&path, cx), cx);
                } else if !reveal_open_file(&path, None, true, cx) {
                    open_file_in_active_workspace(path, cx);
                }
            }
        });
    }
}

fn open_external_workspace(path: std::path::PathBuf, cx: &mut App) {
    with_local_workspace(cx, move |view, window, cx| {
        view.open_system_file(path, window, cx);
    });
}

fn open_folder_workspace(
    path: std::path::PathBuf,
    recent: Option<superfile_services::preferences::RecentWorkspace>,
    cx: &mut App,
) {
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    updates::interrupt_for_files(cx);
    if let Ok(url) = url::Url::from_directory_path(&path)
        && updates::queue_files(&[url.to_string()], cx)
    {
        return;
    }
    let mut windows = OpenWorkspaces::windows(cx);
    for (view, handle) in &windows {
        let Some(view) = view.upgrade() else { continue };
        let Some(host) = view
            .read(cx)
            .workspace_window
            .as_ref()
            .and_then(|host| host.upgrade())
        else {
            continue;
        };
        let id = host.read(cx).slots.iter().find_map(|slot| {
            let workspace = slot.view.read(cx).workspace_descriptor();
            (!superfile_services::remote::is_remote_id(&workspace.id)
                && workspace.folders.contains(&path))
            .then_some(workspace.id)
        });
        if let Some(id) = id {
            let _ = handle.update(cx, |_, window, cx| {
                host.update(cx, |host, cx| host.select(&id, window, cx));
                window.activate_window();
            });
            cx.activate(true);
            return;
        }
    }
    let active = cx.active_window();
    windows.sort_by_key(|(_, handle)| Some(*handle) == active);
    for (view, handle) in windows.into_iter().rev() {
        let Some(view) = view.upgrade() else { continue };
        let Some(host) = view
            .read(cx)
            .workspace_window
            .as_ref()
            .and_then(|host| host.upgrade())
        else {
            continue;
        };
        let _ = handle.update(cx, |_, window, cx| {
            host.update(cx, |host, cx| {
                if let Some(recent) = recent {
                    host.open(recent, window, cx);
                } else {
                    host.append(Some(path), None, window, cx);
                }
            });
            window.activate_window();
        });
        cx.activate(true);
        return;
    }
    if let Some(recent) = recent {
        open_recent_workspace(recent, cx);
    } else {
        open_workspace(Some(path), cx);
    }
}

fn open_workspace(path: Option<std::path::PathBuf>, cx: &mut App) {
    open_workspace_with_session(path, None, cx);
}
fn open_workspace_with_session(
    path: Option<std::path::PathBuf>,
    session: Option<superfile_core::session::WorkspaceSession>,
    cx: &mut App,
) {
    with_workspace_host(cx, move |host, window, cx| {
        let restore = session.is_none()
            && path.is_none()
            && host.read(cx).slots.is_empty()
            && cx.has_global::<workspace_sessions::SavedWorkspaces>();
        let workspace = host.update(cx, |host, cx| host.append(path, session, window, cx));
        if restore {
            workspace.update(cx, |view, cx| view.restore_workspace(window, cx));
        }
    });
}

fn with_local_workspace(
    cx: &mut App,
    open: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
) {
    with_workspace_host(cx, move |host, window, cx| {
        let view = host.update(cx, |host, cx| host.append(None, None, window, cx));
        view.update(cx, |view, cx| open(view, window, cx));
    });
}

fn existing_workspace_host(cx: &App) -> Option<(Entity<WorkspaceWindow>, AnyWindowHandle)> {
    let active = cx.active_window();
    let mut fallback = None;
    for (view, handle) in OpenWorkspaces::windows(cx) {
        let Some(view) = view.upgrade() else {
            continue;
        };
        let Some(host) = view
            .read(cx)
            .workspace_window
            .as_ref()
            .and_then(|host| host.upgrade())
        else {
            continue;
        };
        if Some(handle) == active {
            return Some((host, handle));
        }
        if fallback.is_none() {
            fallback = Some((host, handle));
        }
    }
    fallback
}

// GPUI opens windows on a later turn. Serialize requests arriving before the
// first window is registered so they share its workspace and retain their order.
type WindowAction = Box<dyn FnOnce(&mut App)>;
#[derive(Default)]
struct OpeningWindow(Vec<WindowAction>);
impl Global for OpeningWindow {}

fn after_window_open(cx: &mut App, action: impl FnOnce(&mut App) + 'static) {
    if cx.has_global::<OpeningWindow>() {
        cx.global_mut::<OpeningWindow>().0.push(Box::new(action));
    } else {
        action(cx);
    }
}

fn with_workspace_host(
    cx: &mut App,
    open: impl FnOnce(&Entity<WorkspaceWindow>, &mut Window, &mut App) + 'static,
) {
    if cx.has_global::<OpeningWindow>() {
        after_window_open(cx, move |cx| with_workspace_host(cx, open));
        return;
    }
    if let Some((host, handle)) = existing_workspace_host(cx) {
        if let Err(error) = handle.update(cx, |_, window, cx| {
            open(&host, window, cx);
            window.activate_window();
        }) {
            log::error!("Cannot reuse the Superfile window: {error:#}");
        } else {
            cx.activate(true);
        }
        return;
    }

    cx.set_global(OpeningWindow::default());
    let created = gpui_kit::open_window(workspace_window_options(cx), cx, move |window, cx| {
        let host = cx.new(WorkspaceWindow::new);
        open(&host, window, cx);
        host
    });
    cx.spawn(async move |cx| {
        let result = created.await;
        cx.update(|cx| {
            let pending = cx.remove_global::<OpeningWindow>();
            if let Err(error) = result {
                log::error!("Cannot open Superfile window: {error:#}");
                return;
            }
            superfile_services::telemetry::track("window_opened", []);
            cx.activate(true);
            for action in pending.0 {
                action(cx);
            }
        });
    })
    .detach();
}

fn workspace_window_options(cx: &App) -> WindowOptions {
    // Use the usable screen rectangle directly. Maximized invokes macOS zoom,
    // which toggles an already full-size initial frame back to a smaller one.
    let bounds = cx
        .primary_display()
        .map(|display| display.visible_bounds())
        .unwrap_or_else(|| Bounds::centered(None, size(px(1100.), px(760.)), cx));
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(800.), px(480.))),
        app_id: Some("superfile".into()),
        #[cfg(target_os = "linux")]
        icon: image::load_from_memory(include_bytes!("../../../../assets/branding/superfile.png"))
            .ok()
            .map(|image| std::sync::Arc::new(image.into_rgba8())),
        titlebar: Some(TitlebarOptions {
            title: Some("Superfile".into()),
            // Center macOS traffic lights in the workspace's 40px title bar.
            traffic_light_position: Some(point(px(9.), px(13.))),
            ..gpui_kit::component::TitleBar::title_bar_options()
        }),
        ..gpui_kit::component::TitleBar::window_options()
    }
}

pub(crate) fn register_workspace(view: &Entity<Workspace>, handle: AnyWindowHandle, cx: &mut App) {
    let windows = &mut cx.global_mut::<OpenWorkspaces>().0;
    windows.retain(|(view, _)| view.upgrade().is_some());
    windows.push((view.downgrade(), handle));
}

#[derive(Default)]
struct OpenWorkspaces(Vec<(WeakEntity<Workspace>, AnyWindowHandle)>);
impl Global for OpenWorkspaces {}
impl OpenWorkspaces {
    fn windows(cx: &App) -> Vec<(WeakEntity<Workspace>, AnyWindowHandle)> {
        let windows = cx.windows();
        cx.try_global::<Self>()
            .map(|v| {
                v.0.iter()
                    .filter(|(view, handle)| view.upgrade().is_some() && windows.contains(handle))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }
}

pub(crate) fn open_document_paths(cx: &App) -> Vec<std::path::PathBuf> {
    OpenWorkspaces::windows(cx)
        .into_iter()
        .filter_map(|(view, _)| view.upgrade())
        .flat_map(|view| view.read(cx).open_document_paths())
        .collect()
}

pub(crate) fn any_other_saving(exclude: EntityId, cx: &App) -> bool {
    cx.global::<OpenWorkspaces>().0.iter().any(|(v, _)| {
        v.upgrade()
            .is_some_and(|v| v.entity_id() != exclude && v.read(cx).is_saving())
    })
}
#[derive(Default)]
struct QuitSession(bool);
impl Global for QuitSession {}

#[cfg(test)]
mod window_tests {
    use super::{NewFile, OpenWorkspaces, QuitSession, Workspace, request_quit, shortcuts};
    use gpui_kit::{AppContext, TestAppContext, px, size, test::TestWindowExt};

    #[gpui_kit::test]
    fn unnamed_folderless_workspace_is_reachable_from_home(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::app::remote::init(Default::default(), cx);
            cx.set_global(OpenWorkspaces::default());
            super::open_workspace(None, cx);
        });
        cx.run_until_parked();
        let (view, handle) = cx.update(|cx| super::active_visible_workspace(cx).unwrap());
        cx.update_window(handle, |_, window, cx| {
            assert!(view.read(cx).is_home());
            let id = format!("workspace-{}", view.read(cx).workspace_descriptor().id);
            window.render_frame(cx);
            let row = window.find(id.clone());
            assert_eq!(
                row.label(),
                Some(superfile_services::locale::tr("Workspace").as_str())
            );
            assert!(row.bounds().origin.y >= window.find("start-navigation").bounds().bottom());
            assert_eq!(
                window
                    .within("start-navigation")
                    .find("navigation-label")
                    .bounds()
                    .origin
                    .x,
                window
                    .within(id.clone())
                    .find("navigation-label")
                    .bounds()
                    .origin
                    .x,
            );
            window.click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(cx.update(|cx| !view.read(cx).is_home()));
    }

    #[gpui_kit::test]
    fn cold_start_queues_files_in_one_window(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ["first.txt", "second.txt"].map(|name| {
            let path = dir.path().join(name);
            std::fs::write(&path, name).unwrap();
            path.canonicalize().unwrap()
        });
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::app::remote::init(Default::default(), cx);
            crate::app::recent_paths::init(cx);
            cx.set_global(OpenWorkspaces::default());
            for path in &paths {
                let url = superfile_services::instance::launch_url(path).unwrap();
                super::open_system_files(vec![url], cx);
            }
        });
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(cx.windows().len(), 1);
            assert_eq!(OpenWorkspaces::windows(cx).len(), 1);
            // Each newly opened file takes the leftmost tab.
            let [first, second] = paths;
            assert_eq!(super::open_document_paths(cx), [second, first]);
        });
    }

    #[gpui_kit::test]
    fn cli_directory_open_and_add_preserve_existing_workspace_tabs(cx: &mut TestAppContext) {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let dir_a_path = std::fs::canonicalize(dir_a.path()).unwrap();
        let dir_b_path = std::fs::canonicalize(dir_b.path()).unwrap();
        let alpha_path = dir_a_path.join("alpha.txt");
        std::fs::write(&alpha_path, "alpha").unwrap();
        std::fs::write(dir_b_path.join("beta.txt"), "beta").unwrap();

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::app::remote::init(Default::default(), cx);
            crate::app::recent_paths::init(cx);
            crate::app::updates::init(cx);
            cx.set_global(OpenWorkspaces::default());
            cx.set_global(super::RecentWorkspaces::default());
            super::open_workspace(Some(dir_a_path.clone()), cx);
        });
        cx.run_until_parked();
        let (view, _handle) = cx.update(|cx| {
            OpenWorkspaces::windows(cx)
                .into_iter()
                .next()
                .map(|(view, handle)| (view.upgrade().unwrap(), handle))
                .unwrap()
        });
        cx.run_until_parked();

        // Open a file tab inside dir_a, then re-open dir_a via CLI; tabs must stay intact.
        let alpha_url = superfile_services::instance::launch_url(&alpha_path).unwrap();
        cx.update(|cx| super::open_system_files(vec![alpha_url], cx));
        cx.run_until_parked();
        assert_eq!(
            cx.update(|cx| view.read(cx).open_document_paths()),
            vec![alpha_path.clone()]
        );

        let url_a = superfile_services::instance::launch_url(&dir_a_path).unwrap();
        cx.update(|cx| super::open_system_files(vec![url_a], cx));
        cx.run_until_parked();
        assert_eq!(
            cx.update(|cx| view.read(cx).open_document_paths()),
            vec![alpha_path.clone()]
        );

        // A second folder adds a root and keeps dir_a's tabs in the same workspace.
        let url_b = superfile_services::instance::launch_url(&dir_b_path).unwrap();
        cx.update(|cx| super::open_system_files(vec![url_b], cx));
        cx.run_until_parked();
        let slots = cx.update(|cx| {
            view.read(cx)
                .workspace_window
                .as_ref()
                .unwrap()
                .upgrade()
                .unwrap()
                .read(cx)
                .slots
                .len()
        });
        assert_eq!(slots, 1);
        assert_eq!(
            cx.update(|cx| view.read(cx).workspace_descriptor().folders),
            [dir_a_path.clone(), dir_b_path.clone()]
        );
        assert_eq!(
            cx.update(|cx| view.read(cx).open_document_paths()),
            vec![alpha_path.clone()]
        );

        // `--add` adds a folder root into the currently active workspace rather than creating a slot.
        let add_dir = tempfile::tempdir().unwrap();
        let add_path = std::fs::canonicalize(add_dir.path()).unwrap();
        let add_url = superfile_services::cli::encode_open_cli_url(
            &superfile_services::cli::CliOpenRequest {
                new_window: false,
                add: true,
                urls: vec![superfile_services::instance::launch_url(&add_path).unwrap()],
            },
        )
        .unwrap();
        cx.update(|cx| super::open_system_files(vec![add_url], cx));
        cx.run_until_parked();
        let active_folders = cx.update(|cx| {
            let (active, _) = super::active_visible_workspace(cx).unwrap();
            active.read(cx).workspace_descriptor().folders
        });
        assert!(active_folders.contains(&add_path));

        // A legacy `--new` file request opens another tab in the same workspace.
        let beta_path = dir_b_path.join("beta.txt");
        let windows_before = cx.update(|cx| cx.windows().len());
        let slots_before = cx.update(|cx| {
            view.read(cx)
                .workspace_window
                .as_ref()
                .unwrap()
                .upgrade()
                .unwrap()
                .read(cx)
                .slots
                .len()
        });
        let new_url = superfile_services::cli::encode_open_cli_url(
            &superfile_services::cli::CliOpenRequest {
                new_window: true,
                add: false,
                urls: vec![superfile_services::instance::launch_url(&beta_path).unwrap()],
            },
        )
        .unwrap();
        cx.update(|cx| super::open_system_files(vec![new_url], cx));
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| cx.windows().len()), windows_before);
        assert_eq!(
            cx.update(|cx| {
                view.read(cx)
                    .workspace_window
                    .as_ref()
                    .unwrap()
                    .upgrade()
                    .unwrap()
                    .read(cx)
                    .slots
                    .len()
            }),
            slots_before
        );
        assert_eq!(
            cx.update(|cx| view.read(cx).open_document_paths()),
            [beta_path, alpha_path]
        );
    }

    #[gpui_kit::test]
    fn canceling_quit_in_another_window_keeps_previously_approved_drafts(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            crate::app::remote::init(Default::default(), cx);
            cx.set_global(OpenWorkspaces::default());
            cx.set_global(QuitSession::default());
            cx.bind_keys([shortcuts::binding(cx, "secondary-n", NewFile, None)]);
        });
        let mut views = Vec::new();
        let mut handles = Vec::new();
        for text in ["first unsaved note", "second unsaved note"] {
            let (handle, view) =
                crate::test_support::window(cx, Some(size(px(1000.), px(700.))), |window, cx| {
                    cx.new(|cx| Workspace::new(None, window, cx))
                });
            cx.update(|cx| {
                super::register_workspace(&view, handle, cx);
            });
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.press("secondary-n", cx);
                window.render_frame(cx);
                window.input(text, cx);
            })
            .unwrap();
            cx.run_until_parked();
            assert!(cx.update(|cx| view.read(cx).has_unsaved()));
            views.push(view);
            handles.push(handle);
        }
        cx.update(request_quit);
        cx.run_until_parked();
        cx.update_window(handles[0], |_, window, cx| {
            window.click(("prompt-choice", 1usize), cx);
            window.click("close", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handles[1], |_, window, cx| window.click("close", cx))
            .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(!cx.global::<QuitSession>().0);
            assert!(views.iter().all(|view| view.read(cx).has_unsaved()));
        });
    }
}

pub(crate) fn request_quit(cx: &mut App) {
    if updates::prepare_quit(cx) {
        return;
    }
    if cx.global::<QuitSession>().0 {
        return;
    }
    if OpenWorkspaces::windows(cx).iter().any(|(view, _)| {
        view.upgrade()
            .is_some_and(|view| !view.read(cx).can_begin_quit())
    }) {
        return;
    }
    reset_quit_approvals(cx);
    cx.global_mut::<QuitSession>().0 = true;
    continue_quit(cx);
}
pub(crate) fn cancel_quit(cx: &mut App) {
    updates::quit_cancelled(cx);
    reset_quit_approvals(cx);
}
fn reset_quit_approvals(cx: &mut App) {
    cx.global_mut::<QuitSession>().0 = false;
    for (view, _) in OpenWorkspaces::windows(cx) {
        if let Some(view) = view.upgrade() {
            view.update(cx, |view, _| view.reset_quit_approval());
        }
    }
}
pub(crate) fn continue_quit(cx: &mut App) {
    if !cx.global::<QuitSession>().0 {
        return;
    }
    if updates::busy(cx) {
        cancel_quit(cx);
        return;
    }
    let windows = OpenWorkspaces::windows(cx);
    let target = windows
        .iter()
        .find(|(view, _)| view.upgrade().is_some_and(|view| view.read(cx).is_saving()))
        .or_else(|| {
            windows.iter().find(|(view, _)| {
                view.upgrade().is_some_and(|view| {
                    let view = view.read(cx);
                    view.has_unsaved() && !view.quit_is_approved()
                })
            })
        });
    if let Some((view, handle)) = target {
        if handle
            .update(cx, |_, window, cx| {
                let _ = view.update(cx, |view, cx| view.request_quit(window, cx));
            })
            .is_err()
        {
            cancel_quit(cx);
        }
    } else {
        // No drafts are removed until every participating window has approved.
        for (view, _) in windows {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| view.commit_quit(cx));
            }
        }
        cx.quit();
    }
}

#[derive(Default)]
struct WorkspaceEditorLock(bool);
impl Global for WorkspaceEditorLock {}
pub(crate) fn workspace_editors_locked(cx: &App) -> bool {
    updates::busy(cx)
        || cx
            .try_global::<WorkspaceEditorLock>()
            .is_some_and(|lock| lock.0)
}
pub(crate) fn lock_workspace_editors(
    exclude: EntityId,
    path: &std::path::Path,
    cx: &mut App,
) -> Result<()> {
    anyhow::ensure!(
        !workspace_editors_locked(cx),
        superfile_services::locale::tr("Another file operation is in progress")
    );
    let windows = cx
        .try_global::<OpenWorkspaces>()
        .map(|w| w.0.clone())
        .unwrap_or_default();
    let others = windows
        .into_iter()
        .filter_map(|(v, _)| v.upgrade())
        .filter(|v| v.entity_id() != exclude)
        .collect::<Vec<_>>();
    anyhow::ensure!(
        others.iter().all(|v| !v.read(cx).is_saving()),
        superfile_services::locale::tr(
            "A file is being saved. Wait for it to finish before moving this item to Trash."
        )
    );
    anyhow::ensure!(
        others
            .iter()
            .all(|view| !view.read(cx).has_unsaved_in(path)),
        superfile_services::locale::tr(
            "An open file in this item has unsaved changes. Save it before moving this item to Trash."
        )
    );
    cx.set_global(WorkspaceEditorLock(true));
    for view in others {
        view.update(cx, |v, cx| v.set_editing_locked(true, cx));
    }
    Ok(())
}
pub(crate) fn local_workspace_root_under(
    path: &std::path::Path,
    exclude: EntityId,
    cx: &App,
) -> bool {
    OpenWorkspaces::windows(cx).iter().any(|(view, _)| {
        view.upgrade().is_some_and(|view| {
            view.entity_id() != exclude && view.read(cx).has_local_root_under(path)
        })
    })
}

#[derive(Clone)]
pub(crate) enum FileChange {
    Deleted(std::path::PathBuf),
    Moved(std::path::PathBuf, std::path::PathBuf),
}
pub(crate) fn finish_file_operation(exclude: EntityId, change: Option<FileChange>, cx: &mut App) {
    cx.set_global(WorkspaceEditorLock(false));
    for (view, handle) in OpenWorkspaces::windows(cx) {
        if let Some(view) = view.upgrade()
            && view.entity_id() != exclude
        {
            let change = change.clone();
            // Other workspaces may share the window currently dispatching this operation.
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        view.set_editing_locked(false, cx);
                        match change {
                            Some(FileChange::Deleted(path)) => view.did_trash(&path, window, cx),
                            Some(FileChange::Moved(old, new)) => {
                                view.did_move(&old, &new, window, cx)
                            }
                            None => {}
                        }
                        view.unlock_and_refresh(window, cx);
                    });
                });
            });
        }
    }
}

pub(crate) struct LanguagePreference(pub String);
impl Global for LanguagePreference {}

#[derive(Default)]
struct LanguageSaveTask(Option<Task<()>>);
impl Global for LanguageSaveTask {}
pub(crate) fn change_language(language: &'static str, cx: &mut App) {
    if updates::busy(cx) {
        return;
    }
    superfile_services::telemetry::track(
        "language_changed",
        [("language", superfile_services::telemetry::text(language))],
    );
    cx.global_mut::<LanguagePreference>().0 = language.to_owned();
    superfile_services::locale::set(language);
    gpui_kit::component::set_locale(superfile_services::locale::code());
    menus::update(cx);
    for (view, handle) in cx.global::<OpenWorkspaces>().0.clone() {
        if let Some(view) = view.upgrade() {
            let _ = handle.update(cx, |_, window, cx| {
                view.update(cx, |view, cx| view.refresh_language(window, cx))
            });
        }
    }
    cx.refresh_windows();
    let previous = cx.global_mut::<LanguageSaveTask>().0.take();
    let task = cx.spawn(async move |cx| {
        if let Some(previous) = previous {
            previous.await;
        }
        let result = cx
            .background_executor()
            .spawn(async move { superfile_services::preferences::save_language(language) })
            .await;
        if let Err(error) = result {
            log::error!("Cannot remember language: {error:#}");
        }
    });
    cx.global_mut::<LanguageSaveTask>().0 = Some(task);
}
