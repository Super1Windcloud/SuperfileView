use anyhow::Result;
use std::{collections::BTreeMap, process::Command};
use superfile_core::session::{SessionTab, WorkspaceSession};
use superfile_services::{instance, preferences, recent_paths, storage};

#[test]
fn only_the_initialized_desktop_profile_persists_sessions_and_history() -> Result<()> {
    // Exercise a real restart without changing the parallel test runner's environment.
    const STEP: &str = "SUPERFILE_PROFILE_TEST_STEP";
    let Ok(step) = std::env::var(STEP) else {
        let root = tempfile::Builder::new()
            .prefix("superfile-profile-")
            .tempdir()?;
        for step in ["save", "uninitialized", "restart"] {
            let output = Command::new(std::env::current_exe()?)
                .args([
                    "--exact",
                    "only_the_initialized_desktop_profile_persists_sessions_and_history",
                ])
                .current_dir(root.path())
                .env(STEP, step)
                .env("SUPERFILE_DATA_DIR", root.path().join("profile"))
                .env("SUPERFILE_CACHE_DIR", root.path().join("cache"))
                .output()?;
            assert!(
                output.status.success(),
                "profile test failed at {step}: {output:?}"
            );
        }
        return Ok(());
    };
    let profile = superfile_services::platform::data_directory()?;
    assert_eq!(profile.file_name().unwrap(), "profile");
    assert_eq!(
        profile.parent().unwrap().canonicalize()?,
        std::env::current_dir()?.canonicalize()?
    );
    let file = profile.join("document.txt");
    if step == "uninitialized" {
        // Simulate GPUI background jobs running outside the desktop lifecycle.
        // They may have a disposable test database or fail closed.
        std::thread::spawn(move || {
            let _ = preferences::save_window_sessions(&BTreeMap::new());
            let _ = preferences::save_workspace_sessions(&BTreeMap::new());
            let _ = recent_paths::remember(recent_paths::Kind::File, &profile.join("alpha.txt"));
            let _ = recent_paths::remember(recent_paths::Kind::Directory, &profile.join("dev"));
        })
        .join()
        .unwrap();
        return Ok(());
    }
    let instance::Launch::Primary(owner, _) = instance::launch(Vec::new())? else {
        anyhow::bail!("test profile unexpectedly in use");
    };
    storage::initialize(&owner)?;
    let session = WorkspaceSession {
        workspace_id: Some("real".into()),
        roots: vec![profile.clone()],
        tabs: vec![SessionTab::File {
            path: file.clone(),
            preview: true,
            position: None,
        }],
        active: Some(0),
        ..Default::default()
    };
    let sessions = BTreeMap::from([("real".into(), session.clone())]);
    let mut windows = BTreeMap::from([("main".into(), vec![session])]);
    if step == "save" {
        recent_paths::remember(recent_paths::Kind::File, &file)?;
        recent_paths::remember(recent_paths::Kind::Directory, &profile)?;
        preferences::save_update_sessions(&sessions, &windows)?;
        windows.get_mut("main").unwrap()[0].active = Some(1);
        assert!(preferences::save_update_sessions(&BTreeMap::new(), &windows).is_err());
    } else {
        assert_eq!(preferences::workspace_sessions()?, sessions);
        assert_eq!(preferences::window_sessions()?, windows);
        let recent = recent_paths::load()?;
        assert_eq!(recent.files, [file]);
        assert_eq!(recent.directories, [profile]);
    }
    Ok(())
}
