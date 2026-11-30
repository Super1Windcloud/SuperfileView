use gpui_kit::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use superfile_core::session::{SessionTab, WorkspaceSession};
use superfile_services::preferences::RecentWorkspace;

pub(crate) struct SavedWorkspaces {
    pub sessions: BTreeMap<String, WorkspaceSession>,
    pub write: Option<Task<()>>,
    pub windows: BTreeMap<String, Vec<WorkspaceSession>>,
    pub window_write: Option<Task<()>>,
    pub restoring: bool,
}
impl Global for SavedWorkspaces {}

pub(crate) fn remember(mut session: WorkspaceSession, cx: &mut App) {
    let Some(id) = session.workspace_id.clone() else {
        return;
    };
    if !cx.has_global::<SavedWorkspaces>() {
        return;
    }
    session.window_group = None;
    session.window_active = false;
    let saved = cx.global_mut::<SavedWorkspaces>();
    if saved.sessions.get(&id) == Some(&session) {
        return;
    }
    saved.sessions.insert(id, session);
    persist_sessions(cx);
}

fn persist_sessions(cx: &mut App) {
    let saved = cx.global_mut::<SavedWorkspaces>();
    let sessions = saved.sessions.clone();
    let previous = saved.write.take();
    let task = cx.spawn(async move |cx| {
        if let Some(previous) = previous {
            previous.await;
        }
        if let Err(error) = cx
            .background_executor()
            .spawn(
                async move { superfile_services::preferences::save_workspace_sessions(&sessions) },
            )
            .await
        {
            log::error!("Cannot remember workspace files: {error:#}");
        }
    });
    cx.global_mut::<SavedWorkspaces>().write = Some(task);
}

pub(crate) fn relocate(old: &std::path::Path, new: &std::path::Path, cx: &mut App) {
    let Some(_) = cx.try_global::<SavedWorkspaces>() else {
        return;
    };
    let saved = cx.global_mut::<SavedWorkspaces>();
    let rebase = |session: &mut WorkspaceSession| {
        if session
            .workspace_id
            .as_deref()
            .is_some_and(superfile_services::remote::is_remote_id)
        {
            return;
        }
        for path in session
            .roots
            .iter_mut()
            .chain(session.tabs.iter_mut().map(|tab| match tab {
                SessionTab::File { path, .. } | SessionTab::Playlist { path, .. } => path,
            }))
        {
            if let Some(next) = superfile_services::workspace::relocated_path(path, old, new) {
                *path = next;
            }
        }
    };
    saved.sessions.values_mut().for_each(rebase);
    saved.windows.values_mut().flatten().for_each(rebase);
    persist_sessions(cx);
    persist_windows(cx);
}

pub(crate) fn restore(workspace: RecentWorkspace, cx: &App) -> WorkspaceSession {
    let mut session = cx
        .try_global::<SavedWorkspaces>()
        .and_then(|saved| saved.sessions.get(&workspace.id))
        .cloned()
        .unwrap_or_default();
    session.roots = workspace.folders;
    session.workspace_id = Some(workspace.id);
    session.name = workspace.name;
    session.window_group = None;
    session.window_active = false;
    session.show_home = false;
    session
}

pub(crate) fn remember_window(group: String, sessions: Vec<WorkspaceSession>, cx: &mut App) {
    if !cx.has_global::<SavedWorkspaces>() {
        return;
    }
    let saved = cx.global_mut::<SavedWorkspaces>();
    if saved.restoring {
        return;
    }
    // A second saved group would restore as another OS window.
    let current = saved.windows.len() == 1 && saved.windows.get(&group) == Some(&sessions);
    if current {
        return;
    }
    saved.windows.retain(|key, _| key == &group);
    saved.windows.insert(group, sessions);
    persist_windows(cx);
}

fn persist_windows(cx: &mut App) {
    let saved = cx.global_mut::<SavedWorkspaces>();
    let windows = saved.windows.clone();
    let previous = saved.window_write.take();
    let task = cx.spawn(async move |cx| {
        if let Some(previous) = previous {
            previous.await;
        }
        if let Err(error) = cx
            .background_executor()
            .spawn(async move { superfile_services::preferences::save_window_sessions(&windows) })
            .await
        {
            log::error!("Cannot remember workspace windows: {error:#}");
        }
    });
    cx.global_mut::<SavedWorkspaces>().window_write = Some(task);
}

pub(crate) fn restore_windows(cx: &mut App) -> bool {
    let Some(saved) = cx.try_global::<SavedWorkspaces>() else {
        return false;
    };
    let windows = saved.windows.clone();
    restore_groups(windows, cx)
}

fn restore_groups(windows: BTreeMap<String, Vec<WorkspaceSession>>, cx: &mut App) -> bool {
    if windows.is_empty() {
        return false;
    }
    let was_restoring = cx.global::<SavedWorkspaces>().restoring;
    cx.global_mut::<SavedWorkspaces>().restoring = true;
    let mut merged = Vec::new();
    for (group, mut sessions) in windows {
        if sessions.is_empty() {
            sessions.push(WorkspaceSession {
                show_home: true,
                window_group: Some(group.clone()),
                ..Default::default()
            });
        }
        for mut session in sessions {
            if session.window_group.is_none() {
                session.window_group = Some(group.clone());
            }
            merged.push(session);
        }
    }
    // Retain the previously selected workspace and tab during consolidation.
    let active = merged
        .iter()
        .rposition(|session| session.window_active)
        .unwrap_or(merged.len() - 1);
    let canonical = merged[active]
        .window_group
        .clone()
        .unwrap_or_else(|| "window".into());
    let (mut merged, active) = merge_local_sessions(merged, active);
    for (index, session) in merged.iter_mut().enumerate() {
        session.window_group = Some(canonical.clone());
        session.window_active = index == active;
    }
    let already_open = super::OpenWorkspaces::windows(cx)
        .into_iter()
        .any(|(view, _)| {
            view.upgrade()
                .and_then(|view| view.read(cx).workspace_window.as_ref()?.upgrade())
                .is_some_and(|host| host.read(cx).group == canonical)
        });
    if !already_open {
        for session in merged.clone() {
            super::open_restored_workspace_with_session(session, cx);
        }
        for (view, handle) in super::OpenWorkspaces::windows(cx) {
            let host = view
                .upgrade()
                .and_then(|view| view.read(cx).workspace_window.as_ref()?.upgrade());
            if let Some(host) = host
                && host.read(cx).group == canonical
            {
                let _ = handle.update(cx, |_, window, cx| {
                    host.update(cx, |host, cx| host.restore_selection(active, window, cx));
                });
                break;
            }
        }
    }
    let saved = cx.global_mut::<SavedWorkspaces>();
    let windows = BTreeMap::from([(canonical, merged)]);
    let compacted = saved.windows != windows;
    saved.windows = windows;
    saved.restoring = was_restoring;
    if compacted && !already_open {
        persist_windows(cx);
    }
    true
}

fn merge_local_sessions(
    mut sessions: Vec<WorkspaceSession>,
    active: usize,
) -> (Vec<WorkspaceSession>, usize) {
    let local = sessions
        .iter()
        .enumerate()
        .filter_map(|(index, session)| (!is_remote_session(session)).then_some(index))
        .collect::<Vec<_>>();
    let [first, ..] = local.as_slice() else {
        return (sessions, active);
    };
    if local.len() == 1 {
        return (sessions, active);
    }
    let selected = if local.contains(&active) {
        active
    } else {
        *first
    };
    let mut combined = sessions[selected].clone();
    combined.roots.clear();
    combined.tabs.clear();
    combined.active = None;
    let mut roots = HashSet::new();
    let mut tabs = HashMap::new();
    for index in local.iter().copied() {
        let session = std::mem::take(&mut sessions[index]);
        for root in session.roots {
            if roots.insert(root.clone()) {
                combined.roots.push(root);
            }
        }
        for (position, tab) in session.tabs.into_iter().enumerate() {
            let key = (
                tab.path().to_path_buf(),
                matches!(tab, SessionTab::Playlist { .. }),
            );
            let slot = *tabs.entry(key).or_insert_with(|| {
                combined.tabs.push(tab.clone());
                combined.tabs.len() - 1
            });
            if index == selected {
                combined.tabs[slot] = tab;
                if session.active == Some(position) {
                    combined.active = Some(slot);
                }
            }
        }
    }
    sessions[*first] = combined;
    let active = if local.contains(&active) {
        *first
    } else {
        active
    };
    let active = active
        - local
            .iter()
            .skip(1)
            .filter(|index| **index < active)
            .count();
    for index in local.into_iter().skip(1).rev() {
        sessions.remove(index);
    }
    (sessions, active)
}

pub(crate) fn is_remote_session(session: &WorkspaceSession) -> bool {
    session
        .workspace_id
        .as_deref()
        .is_some_and(superfile_services::remote::is_remote_id)
}

pub(super) fn checkpoint_windows(cx: &mut App) {
    let mut groups = std::collections::HashSet::new();
    for (view, _) in super::OpenWorkspaces::windows(cx) {
        let host = view.upgrade().and_then(|view| {
            view.read(cx)
                .workspace_window
                .as_ref()
                .and_then(|host| host.upgrade())
        });
        if let Some(host) = host
            && groups.insert(host.entity_id())
        {
            host.update(cx, |host, cx| host.remember_window(cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SavedWorkspaces, restore_windows};
    use gpui_kit::TestAppContext;
    use std::collections::BTreeMap;
    use superfile_core::session::{SessionTab, WorkspaceSession};
    use superfile_services::preferences::RecentWorkspace;

    #[gpui_kit::test]
    fn startup_restores_selected_workspace_and_home_without_reordering_recents(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        cx.update(|cx| crate::app::remote::init(Default::default(), cx));
        let temp = tempfile::tempdir().unwrap();
        let roots = [temp.path().join("dev"), temp.path().join("other")];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        let sessions = roots
            .iter()
            .enumerate()
            .map(|(index, root)| WorkspaceSession {
                roots: vec![root.clone()],
                workspace_id: Some(if index == 0 { "dev" } else { "other" }.into()),
                window_active: index == 0,
                show_home: index == 0,
                ..Default::default()
            })
            .collect::<Vec<_>>();
        cx.update(|cx| {
            cx.set_global(super::super::OpenWorkspaces::default());
            cx.set_global(super::super::RecentWorkspaces(vec![
                RecentWorkspace {
                    id: "other".into(),
                    folders: vec![roots[1].clone()],
                    name: None,
                },
                RecentWorkspace {
                    id: "dev".into(),
                    folders: vec![roots[0].clone()],
                    name: None,
                },
            ]));
            cx.set_global(SavedWorkspaces {
                sessions: BTreeMap::new(),
                write: None,
                windows: BTreeMap::from([("test-window".into(), sessions)]),
                window_write: None,
                restoring: true,
            });
            assert!(restore_windows(cx));
            // Keep this fixture from persisting application state as background loads finish.
            cx.remove_global::<SavedWorkspaces>();
        });
        cx.run_until_parked();
        cx.update(|cx| {
            let (view, _) = super::super::OpenWorkspaces::windows(cx)
                .into_iter()
                .next()
                .unwrap();
            let host = view
                .upgrade()
                .unwrap()
                .read(cx)
                .workspace_window
                .as_ref()
                .unwrap()
                .upgrade()
                .unwrap();
            let window = host.read(cx);
            assert_eq!(window.active, 0);
            assert_eq!(
                window
                    .slots
                    .iter()
                    .map(|s| s.workspace.id.as_str())
                    .collect::<Vec<_>>(),
                ["dev"]
            );
            assert_eq!(
                window.slots[0].view.read(cx).workspace_descriptor().folders,
                roots.map(|root| root.canonicalize().unwrap())
            );
            let active = window.slots[0].view.read(cx).update_session(cx);
            assert!(active.window_active);
            assert!(active.show_home);
            assert_eq!(
                cx.global::<super::super::RecentWorkspaces>()
                    .0
                    .iter()
                    .map(|r| r.id.as_str())
                    .collect::<Vec<_>>(),
                ["other", "dev"]
            );
        });
    }

    #[gpui_kit::test]
    fn startup_merges_saved_tabs_into_one_local_workspace(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(|cx| crate::app::remote::init(Default::default(), cx));
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let paths = ["older.txt", "shared.txt", "newer.txt"].map(|name| dir.join(name));
        for path in &paths {
            std::fs::write(path, "saved file").unwrap();
        }
        let tab = |index: usize| SessionTab::File {
            position: None,
            path: paths[index].clone(),
            preview: false,
        };
        let older_session = WorkspaceSession {
            tabs: vec![tab(0), tab(1)],
            workspace_id: Some("older".into()),
            window_group: Some("window-1".into()),
            window_active: true,
            ..Default::default()
        };
        let newer_session = WorkspaceSession {
            tabs: vec![tab(1), tab(2)],
            active: Some(0),
            workspace_id: Some("newer".into()),
            window_group: Some("window-2".into()),
            window_active: true,
            ..Default::default()
        };
        let view = cx.update(|cx| {
            cx.set_global(super::super::OpenWorkspaces::default());
            cx.set_global(SavedWorkspaces {
                sessions: BTreeMap::new(),
                write: None,
                windows: BTreeMap::from([
                    ("window-1".into(), vec![older_session]),
                    ("window-2".into(), vec![newer_session]),
                ]),
                window_write: None,
                restoring: true,
            });
            assert!(restore_windows(cx));
            assert_eq!(cx.windows().len(), 1);
            assert_eq!(
                cx.global::<SavedWorkspaces>()
                    .windows
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>(),
                vec!["window-2".to_string()]
            );
            let saved = &cx.global::<SavedWorkspaces>().windows["window-2"];
            assert_eq!(saved.len(), 1);
            assert_eq!(saved[0].tabs, [tab(0), tab(1), tab(2)]);
            assert_eq!(saved[0].active, Some(1));
            let (view, _) = super::super::OpenWorkspaces::windows(cx)
                .into_iter()
                .next()
                .unwrap();
            let view = view.upgrade().unwrap();
            let host = view
                .read(cx)
                .workspace_window
                .as_ref()
                .unwrap()
                .upgrade()
                .unwrap();
            let window = host.read(cx);
            assert_eq!(window.group, "window-2");
            assert_eq!(window.active, 0);
            assert_eq!(
                window
                    .slots
                    .iter()
                    .map(|slot| slot.workspace.id.as_str())
                    .collect::<Vec<_>>(),
                ["newer"]
            );
            cx.remove_global::<SavedWorkspaces>();
            view
        });
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(view.read(cx).open_document_paths(), paths);
            assert_eq!(view.read(cx).update_session(cx).active, Some(1));
        });
    }
}
