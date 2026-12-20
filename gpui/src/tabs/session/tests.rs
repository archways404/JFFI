use super::{
    Column, Engine, Folder, Location, PER_PANE, Place, Query, SavedPane, SavedTab, Workspace,
    accessible, load, local_path, read, session_path, write,
};
use std::path::Path;

fn indexed() -> Location {
    Location {
        root_id: 7,
        path: "Workspace".into(),
        identity: None,
        offline: true,
        indexing: false,
    }
}

fn root_tab(index: i64) -> SavedTab {
    SavedTab {
        location: Place::Indexed {
            root: index,
            path: "Workspace".into(),
            trail: vec![],
        },
        gallery: false,
        sort: None,
        descending: false,
    }
}

#[test]
fn only_folder_state_survives_search_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.json");
    let query = Query {
        root: Some(7),
        term: "sensitive-search ext:png".into(),
        category: "images",
        offset: 253,
        include_offline: true,
        sort: Some("modified"),
        descending: true,
        ..Default::default()
    };
    let tab = SavedTab::capture(&query, true, &[indexed()]).unwrap();
    let mut session = Workspace::default();
    session.left.tabs.push(tab);
    write(&path, &session).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    for field in [
        "sensitive-search",
        "images",
        "term",
        "history",
        "selection",
        "offset",
    ] {
        assert!(!text.contains(field));
    }
    let saved = read(&path).unwrap().left.tabs.pop().unwrap();
    let restored = saved.restore(&[indexed()], &Default::default()).unwrap();
    assert!(restored.gallery && restored.query.descending);
    assert_eq!(restored.query.sort, Some("modified"));
    assert_eq!(restored.query.root, Some(7));
    assert!(!restored.query.filtered() && !restored.query.include_offline);
    assert_eq!(restored.query.offset, 0);
    assert!(restored.position.selection.is_empty());
    assert!(restored.back.is_empty() && restored.forward.is_empty());
}

#[test]
fn missing_tabs_do_not_change_the_active_folder_or_duplicate_the_first_tab() {
    for active in 0..4 {
        let mut pane = SavedPane {
            active,
            tabs: vec![root_tab(6), root_tab(7), root_tab(7), root_tab(8)],
        };
        pane.tabs[2].gallery = true;
        let reopened = pane.restore(&[indexed()], &Default::default()).unwrap();
        assert_eq!(reopened.tabs.len(), 2);
        assert_eq!(reopened.active, usize::from(active >= 2));
        assert!(reopened.tabs[1].gallery && !reopened.tabs[0].gallery);
    }
    let changed = Location {
        path: "Other workspace".into(),
        ..indexed()
    };
    assert!(
        root_tab(7)
            .restore(&[changed], &Default::default())
            .is_none()
    );
}

#[test]
fn malformed_or_oversized_sessions_are_ignored_and_failed_writes_keep_the_old_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.json");
    assert!(read(&path).is_err());
    std::fs::write(&path, "{").unwrap();
    assert!(read(&path).is_err());
    let mut session = Workspace::default();
    session.version += 1;
    write(&path, &session).unwrap();
    assert!(read(&path).is_err());
    session.version = super::VERSION;
    session.left.tabs = (0..=PER_PANE).map(|_| root_tab(7)).collect();
    write(&path, &session).unwrap();
    assert!(read(&path).is_err());
    write(&path, &Workspace::default()).unwrap();
    if let Place::Indexed { path, .. } = &mut session.left.tabs[0].location {
        *path = "a".repeat(super::MAX_BYTES);
    }
    assert!(write(&path, &session).is_err());
    assert!(read(&path).unwrap().left.tabs.is_empty());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    std::fs::File::create(&path)
        .unwrap()
        .set_len(super::MAX_BYTES as u64 + 1)
        .unwrap();
    assert!(read(&path).is_err());
}

#[test]
fn unindexed_sessions_accept_available_directories_only() {
    let dir = tempfile::tempdir().unwrap();
    let base = dunce::canonicalize(dir.path()).unwrap();
    let file = base.join("document.txt");
    std::fs::write(&file, "Hello").unwrap();
    assert!(accessible(&base));
    assert!(!accessible(&file));
    assert!(!accessible(&base.join("missing")));
    assert!(!local_path(Path::new("relative")));
    assert!(!local_path(&base.join("..")));
    #[cfg(windows)]
    {
        assert!(!local_path(Path::new(r"\\server\share\team")));
        assert!(!local_path(Path::new(r"\\?\UNC\server\share\team")));
    }
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn native_split_restore_checks_index_trails_and_promotes_a_surviving_pane() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine {
        exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
        db: dir.path().join("index.sqlite"),
        search: Default::default(),
    };
    let root = dir.path().join("Indexed");
    let live = dunce::canonicalize(dir.path()).unwrap().join("Local");
    std::fs::create_dir_all(root.join("Projects")).unwrap();
    std::fs::create_dir_all(&live).unwrap();
    let _: serde_json::Value = engine.run("scan", [&root]).unwrap();
    let mut roots = engine.roots().unwrap();
    let root_id = roots[0].root_id;
    let mut query = Query {
        root: Some(root_id),
        ..Query::default()
    };
    let project = engine.entries(&query).unwrap().remove(0);
    let mut w = Workspace::default();
    w.left
        .tabs
        .push(SavedTab::capture(&query, false, &roots).unwrap());
    query.trail.push(Folder {
        id: project.id,
        name: project.name,
    });
    w.left
        .tabs
        .push(SavedTab::capture(&query, true, &roots).unwrap());
    w.left.active = 1;
    w.right = Some(SavedPane {
        active: 0,
        tabs: vec![SavedTab {
            location: Place::Local(live.clone()),
            gallery: false,
            sort: Some(Column::Name),
            descending: true,
        }],
    });
    w.right_active = true;
    w.ratio = 0.6;
    let path = session_path(&engine);
    write(&path, &w).unwrap();
    roots[0].offline = true;
    let restored = load(&engine, &roots).unwrap().unwrap();
    assert!(restored.right_active && !restored.skipped);
    assert_eq!(restored.ratio, 0.6);
    assert_eq!(restored.first.active, 1);
    let tab = &restored.first.tabs[1];
    assert!(tab.gallery);
    assert_eq!(tab.query.trail[0].name, "Projects");
    assert_eq!(
        restored.second.unwrap().tabs[0].query.live.as_ref(),
        Some(&live)
    );
    // The numeric ID alone is insufficient if an index was rebuilt.
    if let Place::Indexed { trail, .. } = &mut w.left.tabs[1].location {
        trail[0].name = "Different folder".into();
    }
    write(&path, &w).unwrap();
    let restored = load(&engine, &roots).unwrap().unwrap();
    assert!(restored.skipped);
    assert_eq!(restored.first.tabs.len(), 1);
    assert_eq!(restored.first.active, 0);
    let restored = load(&engine, &[]).unwrap().unwrap();
    assert!(restored.skipped && restored.second.is_none());
    assert_eq!(restored.first.tabs[0].query.live.as_ref(), Some(&live));
    let _: serde_json::Value = engine.run("scan", [&live]).unwrap();
    let restored = load(&engine, &engine.roots().unwrap()).unwrap().unwrap();
    let second = restored.second.unwrap();
    let converted = &second.tabs[0].query;
    assert!(converted.live.is_none());
    assert!(converted.root.is_some() && converted.root != Some(root_id));
    drop(engine);
    dir.close().unwrap();
}
