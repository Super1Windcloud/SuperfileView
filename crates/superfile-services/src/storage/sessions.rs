use super::*;
use std::collections::BTreeMap;
use superfile_core::session::{ReadingPosition, SessionTab, WorkspaceSession};
type Positions = Vec<BTreeMap<PathBuf, ReadingPosition>>;

pub(crate) fn save(
    db: &Connection,
    scope: &str,
    groups: &BTreeMap<String, Vec<WorkspaceSession>>,
) -> Result<()> {
    db.execute("DELETE FROM session_groups WHERE scope=?1", [scope])?;
    let position_kind = format!("reading-positions-{scope}");
    db.execute("DELETE FROM records WHERE kind=?1", [&position_kind])?;
    for (owner, sessions) in groups {
        let positions: Positions = sessions
            .iter()
            .map(|s| {
                s.tabs
                    .iter()
                    .filter_map(|tab| match tab {
                        SessionTab::File {
                            path,
                            position: Some(position),
                            ..
                        } => Some((path.clone(), position.clone())),
                        _ => None,
                    })
                    .collect()
            })
            .collect();
        if positions.iter().any(|values| !values.is_empty()) {
            set_record(
                db,
                &position_kind,
                owner,
                &serde_json::to_string(&positions)?,
            )?;
        }
        db.execute(
            "INSERT INTO session_groups(scope,id) VALUES(?1,?2)",
            (scope, owner),
        )?;
        for (position, session) in sessions.iter().enumerate() {
            ensure!(
                session.active.is_none_or(|i| i < session.tabs.len()),
                "Invalid active session tab"
            );
            db.execute("INSERT INTO sessions(scope,owner,position,workspace_id,name,window_group,active,window_active,show_home) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)", rusqlite::params![scope,owner,position as i64,session.workspace_id,session.name,session.window_group,session.active.map(|v| v as i64),session.window_active,session.show_home])?;
            let id = db.last_insert_rowid();
            for (position, path) in session.roots.iter().enumerate() {
                db.execute(
                    "INSERT INTO session_roots VALUES(?1,?2,?3)",
                    (id, position as i64, path_text(path)?),
                )?;
            }
            for (position, tab) in session.tabs.iter().enumerate() {
                let (kind, path, flag) = match tab {
                    SessionTab::File { path, preview, .. } => ("file", path, *preview),
                    SessionTab::Playlist { path, shuffle } => ("playlist", path, *shuffle),
                };
                db.execute(
                    "INSERT INTO session_tabs VALUES(?1,?2,?3,?4,?5)",
                    (id, position as i64, kind, path_text(path)?, flag),
                )?;
            }
        }
    }
    Ok(())
}
pub(crate) fn load(
    db: &Connection,
    scope: &str,
) -> Result<BTreeMap<String, Vec<WorkspaceSession>>> {
    let snapshot = db.unchecked_transaction()?;
    let db = &snapshot;
    let owners = db
        .prepare("SELECT id FROM session_groups WHERE scope=?1 ORDER BY id")?
        .query_map([scope], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut groups = BTreeMap::new();
    for owner in owners {
        let positions: Positions = record(db, &format!("reading-positions-{scope}"), &owner)?
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        let mut statement = db.prepare("SELECT id,workspace_id,name,window_group,active,window_active,show_home FROM sessions WHERE scope=?1 AND owner=?2 ORDER BY position")?;
        let mut rows = statement.query((scope, &owner))?;
        let mut sessions = Vec::new();
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let roots = db
                .prepare("SELECT path FROM session_roots WHERE session=?1 ORDER BY position")?
                .query_map([id], |r| Ok(PathBuf::from(r.get::<_, String>(0)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let tabs = db
                .prepare(
                    "SELECT kind,path,flag FROM session_tabs WHERE session=?1 ORDER BY position",
                )?
                .query_map([id], |r| {
                    let path = PathBuf::from(r.get::<_, String>(1)?);
                    Ok(if r.get::<_, String>(0)? == "file" {
                        SessionTab::File {
                            position: positions
                                .get(sessions.len())
                                .and_then(|tabs| tabs.get(&path))
                                .cloned(),
                            path,
                            preview: r.get(2)?,
                        }
                    } else {
                        SessionTab::Playlist {
                            path,
                            shuffle: r.get(2)?,
                        }
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let active = row.get::<_, Option<i64>>(4)?.map(|v| v as usize);
            ensure!(
                active.is_none_or(|i| i < tabs.len()),
                "Invalid stored active session tab"
            );
            sessions.push(WorkspaceSession {
                roots,
                tabs,
                active,
                workspace_id: row.get(1)?,
                name: row.get(2)?,
                window_group: row.get(3)?,
                window_active: row.get(5)?,
                show_home: row.get(6)?,
            });
        }
        groups.insert(owner, sessions);
    }
    snapshot.commit()?;
    Ok(groups)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn positions_survive_reopen_and_are_removed_with_closed_tabs() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let open = || crate::storage::open_at(directory.path());
        let file = |path: &str, position| SessionTab::File {
            path: path.into(),
            preview: false,
            position,
        };
        let session = WorkspaceSession {
            tabs: vec![
                file(
                    "a.txt",
                    Some(ReadingPosition::Text {
                        encoding: Some(superfile_core::text_format::Encoding::Gbk),
                        cursor: 7,
                        horizontal: -3,
                        vertical: -40,
                    }),
                ),
                file(
                    "b.pdf",
                    Some(ReadingPosition::Pdf {
                        page: 9,
                        fit_page: true,
                        follow_theme: false,
                    }),
                ),
                file(
                    "large.json",
                    Some(ReadingPosition::FullSource { row: 7003 }),
                ),
            ],
            ..Default::default()
        };
        let mut group = BTreeMap::from([("window".to_owned(), vec![session])]);
        save(&open()?, "window", &group)?;
        assert_eq!(load(&open()?, "window")?, group);
        group.get_mut("window").unwrap()[0].tabs = vec![file("new.txt", None)];
        save(&open()?, "window", &group)?;
        assert_eq!(load(&open()?, "window")?, group);
        assert!(crate::storage::record(&open()?, "reading-positions-window", "window")?.is_none());
        let old: SessionTab =
            serde_json::from_str(r#"{"kind":"file","path":"old","preview":true}"#)?;
        assert!(matches!(old, SessionTab::File { position: None, .. }));
        Ok(())
    }
}
