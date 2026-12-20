use super::{Layout, Saved, Scope, check_folder};
use crate::{Engine, Folder, Location, Query, engine::SearchScope, navigation::pins::Target};
use std::fs;

fn location(path: &std::path::Path, id: i64) -> Location {
    Location {
        root_id: id,
        path: path.to_str().unwrap().to_owned(),
        identity: None,
        offline: false,
        indexing: false,
    }
}

fn indexed() -> Query {
    Query {
        root: Some(12),
        trail: vec![Folder {
            id: 33,
            name: "2025".into(),
        }],
        term: "sunset ext:png modified:7d size:>=1KB".into(),
        sort: Some("modified"),
        descending: true,
        category: "images",
        scope: SearchScope::Folder,
        include_offline: true,
        matching: crate::engine::Matching {
            fuzzy: true,
            hide_noise: true,
        },
        frequent_ids: vec![93].into(),
        offset: 1400,
        ..Default::default()
    }
}

#[test]
fn explicit_pins_keep_sort_scope_and_relative_dates_but_never_pages_or_parsed_times() {
    let dir = tempfile::tempdir().unwrap();
    let roots = [location(dir.path(), 12)];
    let q = indexed();
    let saved = Saved::capture(&q, &roots).unwrap();
    let mut layout = Layout::default();
    layout
        .favorites
        .push(Target::Search(Box::new(saved)).into());
    layout.favorites[0].rename("  This week  ");
    assert_eq!(layout.pinned_search(&q, &roots), Some(0));
    let bytes = serde_json::to_vec(&layout).unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    assert!(text.contains("modified:7d"));
    assert!(!text.contains("modifiedFrom") && !text.contains("offset"));
    let mut decoded: Layout = serde_json::from_slice(&bytes).unwrap();
    decoded.read_favorites(&bytes);
    assert_eq!(decoded.favorites[0].label(), "This week");
    assert_eq!(decoded.indexed_pins().count(), 0);
    let Target::Search(saved) = &decoded.favorites[0].target else {
        panic!()
    };
    let restored = saved.restore(&Query::default(), &roots).unwrap();
    assert_eq!(restored.offset, 0);
    assert_eq!(restored.scope, SearchScope::Folder);
    assert!(restored.include_offline && restored.descending);
    assert_eq!(restored.matching, q.matching);
    assert!(restored.frequent_ids.is_empty());
    assert_eq!(restored.sort, Some("modified"));
    assert_eq!(restored.term.as_str(), q.term.as_str());
    assert_eq!(restored.term.bounds().count(), 3);
    assert_eq!(restored.category, "images");
    assert!(saved.active(&restored, &roots));
    assert!(saved.description().contains("2025"));
    let mut other = restored.clone();
    other.include_offline = false;
    assert!(!saved.active(&other, &roots));
    other = restored.clone();
    other.trail[0].name = "2024".into();
    assert!(!saved.active(&other, &roots));
    other = restored;
    other.descending = false;
    assert!(!saved.active(&other, &roots));
}

#[test]
fn global_bookmark_has_no_origin_path_and_returns_to_the_current_pane_on_clear() {
    let dir = tempfile::tempdir().unwrap();
    let roots = [location(dir.path(), 12)];
    let mut q = indexed();
    q.scope = SearchScope::All;
    let global = Saved::capture(&q, &roots).unwrap();
    assert!(matches!(global.scope, Scope::All));
    assert!(!serde_json::to_string(&global).unwrap().contains("2025"));
    assert!(global.restore(&q, &[]).is_err());
    let live = Query {
        live: Some(dir.path().join("elsewhere")),
        ..Default::default()
    };
    let mut restored = global.restore(&live, &roots).unwrap();
    assert!(restored.searching() && restored.global_scope());
    assert!(global.active(&restored, &roots));
    restored.term.clear();
    restored.set_category("", false);
    assert!(restored.browsing());
    assert_eq!(restored.live, live.live);
}

#[test]
fn direct_and_local_filters_never_broaden_to_the_tree_or_other_locations() {
    let dir = tempfile::tempdir().unwrap();
    let roots = [location(dir.path(), 12)];
    let mut q = indexed();
    q.term.clear();
    q.set_category("images", false);
    let direct = Saved::capture(&q, &roots).unwrap();
    assert_eq!(direct.name(), "Images");
    let restored = direct.restore(&Query::default(), &roots).unwrap();
    assert!(!restored.searching());
    assert_eq!(restored.args().unwrap().0, "list");
    assert_eq!(restored.trail.last().unwrap().id, 33);
    assert!(
        direct
            .restore(&q, &[location(&dir.path().join("new"), 12)])
            .is_err()
    );
    assert!(direct.restore(&q, &[]).is_err());
    let rebound = direct.restore(&q, &[location(dir.path(), 9)]).unwrap();
    assert_eq!(rebound.root, Some(9));

    let live = Query {
        live: Some(dir.path().join("local")),
        term: "draft".into(),
        ..Default::default()
    };
    let local = Saved::capture(&live, &[]).unwrap();
    let restored = local.restore(&q, &roots).unwrap();
    assert!(restored.browsing() && !restored.searching());
    assert_eq!(restored.live, live.live);
    assert!(local.active(&restored, &[]));
    assert!(Saved::capture(&Query::default(), &[]).is_none());
}

#[test]
fn similar_labels_have_distinct_menu_ids_and_duplicate_searches_load_once() {
    let by_name = Query {
        term: "Images".into(),
        scope: SearchScope::All,
        ..Default::default()
    };
    let by_type = Query {
        category: "images",
        scope: SearchScope::All,
        ..Default::default()
    };
    let word = Saved::capture(&by_name, &[]).unwrap();
    let kind = Saved::capture(&by_type, &[]).unwrap();
    assert_eq!(word.name(), kind.name());
    assert_ne!(word.key(), kind.key());
    let mut layout = Layout::default();
    for search in [word.clone(), kind, word] {
        layout
            .favorites
            .push(Target::Search(Box::new(search)).into());
    }
    layout.read_favorites(b"{}");
    assert_eq!(layout.favorites.len(), 2);
    assert_eq!(layout.pinned_search(&by_name, &[]), Some(0));
    assert_eq!(layout.pinned_search(&by_type, &[]), Some(1));
}

#[test]
fn unknown_or_invalid_bookmarks_do_not_discard_other_favorites_and_columns() {
    let dir = tempfile::tempdir().unwrap();
    let data = serde_json::json!({
        "gallery": true,
        "favorites": [
            {"target": {"unknownField": 123}},
            {"target": dir.path()},
            {"target": {"scope":"all","category":"bad","text":"sunset","sort":null,"includeOffline":false,"descending":false}},
            {"target": {"scope":"all","category":"images","text":"","sort":null,"includeOffline":false,"descending":false}},
        ]
    });
    let bytes = serde_json::to_vec(&data).unwrap();
    let mut layout: Layout = serde_json::from_slice(&bytes).unwrap();
    layout.read_favorites(&bytes);
    assert!(layout.gallery);
    assert_eq!(layout.favorites.len(), 2);
    assert!(layout.local_pinned(dir.path()));
    assert_eq!(layout.favorites[1].name(), "Images");
    let target = layout.favorites[1].target.clone();
    assert!(layout.reorder_pin(&target, 0));
    assert_eq!(layout.favorite_index(&target), Some(0));
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn a_reused_directory_id_is_checked_against_the_stored_path() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = dir.path().join("Library");
    let one = root.join("First");
    let two = root.join("Second");
    for folder in [&data, &one, &two] {
        fs::create_dir_all(folder).unwrap();
    }
    let engine = Engine {
        exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
        db: data.join("index.sqlite"),
        search: Default::default(),
    };
    let _: serde_json::Value = engine.run("scan", [&root]).unwrap();
    let mut q = crate::address::reopen_folder(one, Some(&engine)).unwrap();
    let two = crate::address::reopen_folder(two, Some(&engine)).unwrap();
    let id = q.trail[0].id;
    let path = root.to_str().unwrap();
    q.set_category("images", false);
    assert_eq!(
        check_folder(&engine, q.clone(), path).unwrap().trail[0].id,
        id
    );
    q.trail[0].id = two.trail[0].id;
    assert_ne!(q.trail[0].id, id);
    assert_eq!(
        check_folder(&engine, q.clone(), path).unwrap().trail[0].id,
        id
    );
    q.trail[0].name = "Removed".into();
    assert!(check_folder(&engine, q, path).is_err());
}
