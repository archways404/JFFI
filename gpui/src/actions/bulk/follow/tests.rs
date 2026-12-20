use super::Changes;
use crate::{Folder, Query, engine::SearchScope};

#[test]
fn indexed_paths_follow_ids_in_the_correct_root() {
    let changes = Changes::Indexed {
        root: 1,
        parent: 8,
        folders: [(12, "Beta".into())].into(),
    };
    let mut query = Query {
        root: Some(2),
        trail: vec![
            Folder {
                id: 12,
                name: "Alpha".into(),
            },
            Folder {
                id: 31,
                name: "Photos".into(),
            },
        ],
        term: "ext:jpg".into(),
        scope: SearchScope::Folder,
        offset: 200,
        ..Default::default()
    };
    assert!(!changes.follow(&mut query));
    assert!(!changes.affects_listing(&query));
    query.root = Some(1);
    assert!(changes.follow(&mut query));
    assert!(changes.affects_listing(&query));
    assert!(!changes.follow(&mut query));
    assert_eq!(query.trail[0].name, "Beta");
    assert_eq!(query.trail[1].name, "Photos");
    assert_eq!(query.offset, 200);
    assert_eq!(query.term.as_str(), "ext:jpg");
}

#[test]
fn refreshes_the_containing_folder_and_searches_without_reloading_unrelated_folders() {
    let changes = Changes::Indexed {
        root: 1,
        parent: 8,
        folders: Default::default(),
    };
    let mut query = Query {
        root: Some(1),
        ..Default::default()
    };
    assert!(!changes.affects_listing(&query));
    query.trail.push(Folder {
        id: 8,
        name: "Summer".into(),
    });
    assert!(changes.affects_listing(&query));
    query.root = Some(7);
    assert!(!changes.affects_listing(&query));
    query.set_search_term("beach".into());
    assert!(changes.affects_listing(&query));
    query.set_scope(SearchScope::Folder);
    assert!(!changes.affects_listing(&query));
}

#[cfg(windows)]
#[test]
fn live_renames_change_exact_components_and_preserve_descendants() {
    use std::path::PathBuf;
    let changes = Changes::Live {
        parent: r"C:\Photos".into(),
        folders: [
            ("Summer".into(), "SUMMER".into()),
            ("Winter".into(), "Snow".into()),
        ]
        .into(),
    };
    for (before, after) in [
        (r"C:\Photos\Summer", r"C:\Photos\SUMMER"),
        (
            r"C:\Photos\Winter\Maps\Winter",
            r"C:\Photos\Snow\Maps\Winter",
        ),
        (r"\\?\C:\Photos\Summer\August", r"C:\Photos\SUMMER\August"),
    ] {
        let mut path = PathBuf::from(before);
        assert!(changes.path(&mut path));
        assert_eq!(path, PathBuf::from(after));
    }
    for path in [
        r"C:\Photos",
        r"C:\Photos\Summertime",
        r"C:\Photos 2\Winter",
        r"C:\Photos\March\Summer",
        r"D:\Photos\Winter",
    ] {
        let mut query = Query {
            live: Some(path.into()),
            ..Default::default()
        };
        assert!(!changes.follow(&mut query));
        assert_eq!(query.live.as_deref(), Some(std::path::Path::new(path)));
        assert_eq!(changes.affects_listing(&query), path == r"C:\Photos");
    }
}
