use super::{Boundary, Entry, contiguous, key};

fn items(start: usize, n: usize) -> Vec<Entry> {
    (start..start + n)
        .map(|id| {
            serde_json::from_value(serde_json::json!({
                "rootId": 1, "id": id, "name": id.to_string(),
                "category": "documents", "kind": "file",
            }))
            .unwrap()
        })
        .collect()
}

#[test]
fn forward_boundary_checks_the_full_identity_and_keeps_exact_lookahead() {
    let edge = Boundary::new(1_000_000, &items(0, 100), 100, false).unwrap();
    assert_eq!((edge.offset, edge.limit()), (1_000_099, 102));
    for len in [0, 1, 99, 100, 101] {
        let (rows, more) = edge.checked(items(99, len + 1)).unwrap();
        assert!(rows == items(100, len.min(100)));
        assert_eq!(more, len > 100);
    }
    let mut other = items(99, 102);
    other[0].root_id = 2;
    assert!(edge.checked(other).is_none());
    assert!(edge.checked(Vec::new()).is_none());
    assert!(edge.checked(items(100, 102)).is_none());
    assert!(edge.checked(items(98, 102)).is_none());
}

#[test]
fn backward_boundary_rejects_a_short_or_displaced_preceding_batch() {
    let edge = Boundary::new(300, &items(300, 100), 200, true).unwrap();
    assert_eq!((edge.offset, edge.limit()), (100, 201));
    assert!(edge.checked(items(100, 201)).unwrap().0 == items(100, 200));
    for (first, len) in [(101, 200), (99, 201), (101, 201)] {
        assert!(edge.checked(items(first, len)).is_none());
    }
}

#[test]
fn larger_restores_validate_each_lookahead_before_accepting_a_range() {
    for size in [899, 900, 901, 1200, 1800, 1801, 2000, 2001] {
        let result = contiguous(2000, |offset, limit| {
            Ok(items(offset, limit.min(size - offset)))
        })
        .unwrap()
        .unwrap();
        assert!(result == items(0, size));
    }
    for change in [-1, 1] {
        let result = contiguous(1801, |offset, limit| {
            let at = if offset == 1800 {
                offset.checked_add_signed(change).unwrap()
            } else {
                offset
            };
            Ok(items(at, limit))
        })
        .unwrap();
        assert!(result.is_none());
    }
    assert!(
        contiguous(901, |offset, limit| {
            Ok(items(offset, if offset == 0 { limit } else { 0 }))
        })
        .unwrap()
        .is_none()
    );
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn moving_an_earlier_match_cannot_skip_a_file_or_repeat_it_on_scroll() {
    use crate::{Engine, Query};
    use std::fs;
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("Sample");
    fs::create_dir(&folder).unwrap();
    for i in 0..360 {
        fs::write(folder.join(format!("Note-{i:03}.txt")), []).unwrap();
    }
    let engine = Engine {
        exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
        db: temp.path().join("index.sqlite"),
        search: Default::default(),
    };
    let _: serde_json::Value = engine.run("scan", [&folder]).unwrap();
    let root = engine.roots().unwrap()[0].root_id;
    for query in [
        Query {
            root: Some(root),
            ..Default::default()
        },
        Query {
            term: "Note".into(),
            sort: Some("name"),
            ..Default::default()
        },
    ] {
        let original = engine.page(&query, 400).unwrap();
        assert_eq!(original.len(), 360);
        let rename = |name: &str| {
            let _: serde_json::Value = engine
                .run(
                    "rename",
                    [root.to_string(), original[0].id.to_string(), name.into()],
                )
                .unwrap();
        };
        let read = |rows: &[Entry], earlier: bool| {
            let edge = Boundary::new(100, &rows[100..200], 100, earlier).unwrap();
            let mut query = query.clone();
            query.offset = edge.offset;
            edge.checked(engine.page(&query, edge.limit()).unwrap())
        };
        assert!(read(&original, false).unwrap().0 == original[200..300]);
        assert!(read(&original, true).unwrap().0 == original[..100]);
        rename("Z-file.txt");
        let changed = engine.page(&query, 400).unwrap();
        assert_eq!(key(&changed[199]), key(&original[200]));
        assert!(read(&original, false).is_none());
        assert!(read(&original, true).is_none());
        assert!(read(&changed, false).unwrap().0 == changed[200..300]);
        rename("Note-000.txt");
        assert!(read(&changed, false).is_none());
        assert!(read(&changed, true).is_none());
        assert!(read(&original, false).unwrap().0 == original[200..300]);
    }
    drop(engine);
    temp.close().unwrap();
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
#[cfg(windows)]
fn an_overlapping_search_page_can_supply_the_first_exact_total() {
    use crate::{Engine, PAGE, Query};
    use std::fs;
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("Sample");
    fs::create_dir(&folder).unwrap();
    for i in 0..3 * PAGE {
        let prefix = if i < PAGE + 5 { "" } else { "other-" };
        fs::write(folder.join(format!("{prefix}note-{i:03}.txt")), []).unwrap();
    }
    let engine = Engine {
        exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
        db: temp.path().join("index.sqlite"),
        search: Default::default(),
    };
    let _: serde_json::Value = engine.run("scan", [&folder]).unwrap();
    let mut query = Query {
        term: "note".into(),
        ..Default::default()
    };
    let first = engine.window_entries(&mut query, PAGE).unwrap();
    assert_eq!(first.total, None);
    let edge = Boundary::new(0, &first.rows[..PAGE], PAGE, false).unwrap();
    query.offset = edge.offset;
    let page = engine.indexed_page(&query, edge.limit()).unwrap();
    let (rows, more) = edge.checked(page.rows).unwrap();
    assert!(more);
    assert_eq!(rows.len(), PAGE);
    assert_eq!(key(&rows[0]), key(&first.rows[PAGE]));
    assert_eq!(page.total, Some(3 * PAGE));
    drop(engine);
    temp.close().unwrap();
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn expired_scroll_offsets_clamp_to_the_last_surviving_window_only_for_view_reads() {
    use crate::{Engine, Query, browse::Listing};
    use std::fs;
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("Sample");
    fs::create_dir(&folder).unwrap();
    for i in 0..457 {
        fs::write(folder.join(format!("Note-{i:03}.txt")), []).unwrap();
    }
    let engine = Engine {
        exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
        db: temp.path().join("index.sqlite"),
        search: Default::default(),
    };
    let _: serde_json::Value = engine.run("scan", [&folder]).unwrap();
    let root = engine.roots().unwrap()[0].root_id;
    for term in ["", "Note", "Note-45", "missing"] {
        let query = Query {
            root: Some(root),
            term: term.into(),
            sort: Some("name"),
            offset: 1_500_000,
            ..Default::default()
        };
        let mut full = query.clone();
        full.offset = 0;
        let expected = engine.page(&full, 600).unwrap();
        assert_eq!(
            expected.len(),
            match term {
                "Note-45" => 7,
                "missing" => 0,
                _ => 457,
            }
        );
        for count in [100, 203, 500] {
            let listing = Listing::read(&engine, &query, count, None);
            let start = expected.len().saturating_sub(count);
            assert_eq!(listing.offset, start);
            assert!(listing.rows.unwrap().as_slice() == &expected[start..]);
            assert!(engine.loaded_entries(&query, count).unwrap().is_empty());
        }
    }
    drop(engine);
    temp.close().unwrap();
}
