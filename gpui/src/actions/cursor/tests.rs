use super::{Cursor, FolderSelection, Follow, Rank, bounds};

fn pending(rank: Rank) -> FolderSelection {
    FolderSelection::At(Cursor::motion(rank, false, false))
}

#[test]
fn repeated_keys_accumulate_from_the_pending_rank_and_reverse() {
    let mut rank = Rank::Row(99);
    for (key, step, expected) in [
        ("down", 1, 100),
        ("down", 1, 101),
        ("pagedown", 20, 121),
        ("up", 1, 120),
        ("pageup", 20, 100),
        ("left", 1, 99),
        ("right", 1, 100),
        ("down", 7, 107),
        ("up", 7, 100),
        ("pagedown", 500, 399),
        ("pageup", 500, 0),
    ] {
        rank = Rank::step(Some(&pending(rank)), Some(99), key, step, Some(400));
        assert_eq!(rank, Rank::Row(expected));
    }
    assert_eq!(Rank::step(None, None, "down", 7, None), Rank::Row(0));
    assert_eq!(Rank::step(None, None, "pagedown", 42, None), Rank::Row(42));
}

#[test]
fn end_before_the_count_keeps_the_number_of_steps_back() {
    let end = FolderSelection::End {
        extend: false,
        focus_only: false,
    };
    let rank = Rank::step(Some(&end), Some(10), "up", 7, None);
    assert_eq!(rank, Rank::FromEnd(7));
    let next = Rank::step(Some(&pending(rank)), Some(10), "pageup", 35, None);
    assert_eq!(next.resolve(Some(1000)), Some(957));
    assert_eq!(next.resolve(Some(20)), Some(0));
    assert_eq!(
        Rank::step(Some(&pending(next)), Some(10), "down", 7, Some(1000)),
        Rank::Row(964)
    );
    assert_eq!(
        Rank::step(Some(&pending(rank)), Some(10), "down", 14, None),
        Rank::FromEnd(0)
    );
}

#[test]
fn a_repeated_motion_reuses_only_verified_rows_and_anchors() {
    let first = Cursor::motion(Rank::Row(19990), true, false);
    let mut next = first;
    let anchor = Some(0);
    let span = 0..20100;
    next.rank = Rank::Row(19999);
    assert_eq!(
        first.retarget(next, anchor, span.clone(), true),
        Some(19999)
    );
    next.rank = Rank::Row(20000);
    assert_eq!(first.retarget(next, anchor, span.clone(), true), None);
    next.rank = Rank::Row(20100);
    assert_eq!(first.retarget(next, None, span.clone(), true), None);
    next.rank = Rank::Row(19999);
    next.expected = Some((11, 42));
    next.follow = Some(Follow::Rename);
    assert_eq!(first.retarget(next, anchor, span.clone(), true), None);
    let request = FolderSelection::At(next);
    assert_eq!(
        Rank::step(Some(&request), Some(44), "up", 1, None),
        Rank::Row(43)
    );
}

#[test]
fn shift_ranges_include_both_endpoints_in_either_direction() {
    for (start, end) in [
        (0, 98),
        (26_019, 7_000),
        (7000, 26_019),
        (1_000_000, 1_000_000),
    ] {
        let range = bounds(end, Some(start), 7).unwrap();
        assert!(range.contains(&end) && range.contains(&start));
        assert_eq!(range.start % 7, 0);
        assert_eq!(range.len() % 100, 0);
        assert!(range.len() <= end.abs_diff(start) + 310);
    }
    assert!(bounds(20_000, Some(1), 1).is_ok());
    assert!(bounds(20_000, Some(0), 1).is_err());
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn a_keyboard_burst_keeps_exact_rows_across_reads_and_checks_the_anchor() {
    use crate::{Engine, Query};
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
    for query in [
        Query {
            root: Some(root),
            ..Default::default()
        },
        Query {
            term: "Note".into(),
            ..Default::default()
        },
    ] {
        let anchor = (99, super::key(&engine.entries(&query).unwrap()[99]));
        let first = Cursor::motion(Rank::Row(100), true, false);
        let page = first
            .read(engine.clone(), query.clone(), Some(anchor), 7, 100)
            .unwrap();
        let mut rank = first.rank;
        for _ in 0..6 {
            rank = Rank::step(Some(&pending(rank)), Some(99), "down", 7, None);
        }
        let target = first
            .retarget(
                Cursor::motion(rank, true, false),
                Some(99),
                page.start..page.start + page.rows.len(),
                page.more,
            )
            .unwrap();
        assert_eq!(page.rows[target - page.start].name, "Note-142.txt");
        assert!(
            first
                .read(
                    engine.clone(),
                    query.clone(),
                    Some((99, (root, -1))),
                    7,
                    100
                )
                .is_err()
        );
        for (rank, filename) in [
            (Rank::FromEnd(12), "Note-444.txt"),
            (Rank::Row(503), "Note-456.txt"),
        ] {
            let page = Cursor::motion(rank, false, false)
                .read(engine.clone(), query.clone(), None, 1, 100)
                .unwrap();
            assert_eq!(page.rows[page.target - page.start].name, filename);
            assert!(!page.more);
        }
    }
    drop(engine);
    temp.close().unwrap();
}
