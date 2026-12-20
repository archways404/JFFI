use super::{Engine, FolderSelection, Locate, Query, Reveal, bounds, previous};
use crate::{Folder, PAGE};

#[test]
fn jumps_keep_the_requested_row_inside_one_bounded_fetch() {
    for size in [1, 100, 900, 901, 980, 1100, 20001, 25007, 100003] {
        for position in 0..size {
            let (start, count) = bounds(position, size);
            assert!(start <= position && position < start + count);
            assert_eq!(start % PAGE, 0);
            assert!(count <= 900 && start + count <= size);
            if position == size - 1 {
                assert_eq!(start + count, size);
            }
        }
    }
}

#[test]
fn earlier_pages_use_full_gallery_lines_until_the_first_entry() {
    for columns in 1..=16 {
        let mut start = 20500;
        while start > 0 {
            let (offset, count) = previous(start, columns, false);
            assert!(offset < start);
            assert_eq!(offset + count, start);
            if offset > 0 {
                assert_eq!(count % columns, 0);
            }
            start = offset;
        }
    }
    assert_eq!(previous(2400, 7, true), (1500, 900));
    assert_eq!(previous(490, 3, true), (0, 490));
}

#[test]
fn lookup_retains_folder_order_and_filters_and_omits_paging() {
    let mut query = Query {
        root: Some(9),
        trail: vec![Folder {
            id: 41,
            name: "Art".into(),
        }],
        category: "images",
        term: "ext:.Jpg".into(),
        scope: crate::engine::SearchScope::Direct,
        sort: Some("modified"),
        descending: true,
        offset: 1024,
        ..Default::default()
    };
    let locate = FolderSelection::Reveal(Reveal::Indexed((9, 77)));
    assert_eq!(
        Locate::target(&query, &locate)
            .unwrap()
            .args(&query)
            .unwrap(),
        [
            "9",
            "--parent",
            "41",
            "--category",
            "images",
            "--extension",
            "Jpg",
            "--sort",
            "modified",
            "--direction",
            "desc",
            "--locate",
            "77"
        ]
    );
    assert!(Locate::target(&query, &FolderSelection::Reveal(Reveal::Indexed((10, 77)))).is_none());
    query.term = "global".into();
    assert!(Locate::target(&query, &locate).is_none());
    query.live = Some("Local".into());
    query.term.clear();
    assert!(Locate::target(&query, &locate).is_none());
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn counts_and_jumps_reuse_the_open_reader_even_from_a_distant_page() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("Sample");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("Åre.txt"), []).unwrap();
    let mut engine = Engine {
        exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
        db: temp.path().join("index.sqlite"),
        search: Default::default(),
    };
    let _: serde_json::Value = engine.run("scan", [&folder]).unwrap();
    let root = engine.roots().unwrap()[0].root_id;
    let mut query = Query {
        root: Some(root),
        ..Default::default()
    };
    let id = engine.entries(&query).unwrap()[0].id;
    // Neither a CLI fallback nor another server can start now.
    engine.exe = temp.path().join("unavailable");
    query.offset = 20000;
    assert_eq!(engine.folder_count(&query), Some(1));
    for request in [
        FolderSelection::Reveal(Reveal::Saved("Åre.txt".into())),
        FolderSelection::Reveal(Reveal::Indexed((root, id))),
        FolderSelection::Prefix {
            text: "år".into(),
            after: Some(id),
        },
        FolderSelection::End {
            extend: false,
            focus_only: true,
        },
    ] {
        let page = engine
            .locate_window(query.clone(), &request)
            .unwrap()
            .unwrap();
        assert_eq!((page.index, page.total, page.rows[0].id), (0, 1, id));
    }
    drop(engine);
    temp.close().unwrap();
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn range_filters_agree_across_pages_jumps_and_live_folders() {
    use crate::engine::SearchScope;
    use std::{
        fs,
        time::{Duration, UNIX_EPOCH},
    };
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("Reports");
    fs::create_dir(&folder).unwrap();
    let engine = Engine {
        exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
        db: temp.path().join("index.sqlite"),
        search: Default::default(),
    };
    let mut expected = Vec::new();
    for i in 0..445 {
        let name = format!("Report-{i}.txt");
        let file = fs::File::create(folder.join(&name)).unwrap();
        file.set_len(if i % 2 == 0 { 2048 } else { 1023 }).unwrap();
        let january = i % 3 != 0;
        file.set_modified(
            UNIX_EPOCH
                + Duration::from_secs(if january {
                    1_705_320_000
                } else {
                    1_708_084_800
                }),
        )
        .unwrap();
        if january && i % 2 == 0 {
            expected.push(name);
        }
    }
    let _: serde_json::Value = engine.run("scan", [&folder]).unwrap();
    let root = engine.roots().unwrap()[0].root_id;
    let mut q = Query {
        root: Some(root),
        term: "ext:TXT size:1KB..2KB modified:2024-01-01..2024-01-31".into(),
        scope: SearchScope::Direct,
        sort: Some("name"),
        ..Default::default()
    };
    let names = |rows: Vec<crate::Entry>| rows.into_iter().map(|r| r.name).collect::<Vec<_>>();
    assert_eq!(expected.len(), 148);
    assert_eq!(engine.folder_count(&q), Some(expected.len()));
    let end = engine
        .locate_window(
            q.clone(),
            &FolderSelection::End {
                extend: false,
                focus_only: false,
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(end.index, expected.len() - 1);
    assert_eq!(names(end.rows), expected);
    let prefix = engine
        .locate_window(
            q.clone(),
            &FolderSelection::Prefix {
                text: "Report-4".into(),
                after: None,
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(prefix.rows[prefix.index].name, "Report-4.txt");
    for scope in [SearchScope::Direct, SearchScope::All, SearchScope::Folder] {
        q.set_scope(scope);
        for (page, chunk) in expected.chunks(PAGE).enumerate() {
            q.offset = PAGE * page;
            assert_eq!(
                names(engine.search.entries(&engine, &q, PAGE).unwrap()),
                chunk
            );
            let (action, args) = q.page_args(PAGE).unwrap();
            assert_eq!(names(engine.run(action, args).unwrap()), chunk);
        }
    }
    q.limit_to_folder();
    q.live = Some(folder);
    assert_eq!(names(engine.browse(&q).unwrap()), expected);
    drop(engine);
    temp.close().unwrap();
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn native_reveal_and_end_load_only_the_requested_part_of_the_ordered_folder() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("Batch");
    std::fs::create_dir(&folder).unwrap();
    for i in 1..=1289 {
        std::fs::write(folder.join(format!("Photo {i}.jpg")), []).unwrap();
    }
    let engine = Engine {
        exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
        db: temp.path().join("index.sqlite"),
        search: Default::default(),
    };
    let _: serde_json::Value = engine.run("scan", [&folder]).unwrap();
    let root = engine.roots().unwrap()[0].root_id;
    let mut query = Query {
        root: Some(root),
        sort: Some("name"),
        ..Default::default()
    };
    assert_eq!(engine.folder_count(&query), Some(1289));
    let named = FolderSelection::Reveal(Reveal::Saved("Photo 643.jpg".into()));
    let page = engine
        .locate_window(query.clone(), &named)
        .unwrap()
        .unwrap();
    assert_eq!(page.total, 1289);
    assert_eq!(page.offset + page.index, 642);
    assert!(page.more && page.rows.len() == 500);
    assert_eq!(page.rows[page.index].name, "Photo 643.jpg");
    let prefix = |text: &str, after| FolderSelection::Prefix {
        text: text.into(),
        after,
    };
    for (text, after, offset) in [
        ("pHotO 112", None, 111),
        ("Photo 64", Some(page.rows[page.index].id), 643),
        ("Photo 643", Some(page.rows[page.index].id), 642),
    ] {
        let located = engine
            .locate_window(query.clone(), &prefix(text, after))
            .unwrap()
            .unwrap();
        assert_eq!(located.offset + located.index, offset);
    }
    assert!(
        engine
            .locate_window(query.clone(), &prefix("Nothing", None))
            .unwrap()
            .is_none()
    );
    let key = FolderSelection::Reveal(Reveal::Indexed((root, page.rows[page.index].id)));
    query.offset = page.offset;
    query.descending = true;
    let reversed = engine.locate_window(query.clone(), &key).unwrap().unwrap();
    assert_eq!(reversed.offset + reversed.index, 1289 - 643);
    assert_eq!(reversed.rows[reversed.index].id, page.rows[page.index].id);
    let last = engine
        .locate_window(
            query.clone(),
            &FolderSelection::End {
                extend: false,
                focus_only: false,
            },
        )
        .unwrap()
        .unwrap();
    assert!(!last.more);
    assert_eq!(last.offset + last.index, 1288);
    assert_eq!(last.rows[last.index].name, "Photo 1.jpg");
    // End in search uses the complete match count. In either direction
    // the preceding page must include the first row as its lookahead.
    let mut search = query.clone();
    search.set_search_term("Photo ext:jpg".into());
    for (descending, last_name) in [(false, "Photo 1289.jpg"), (true, "Photo 1.jpg")] {
        search.descending = descending;
        let last = engine
            .locate_window(
                search.clone(),
                &FolderSelection::End {
                    extend: false,
                    focus_only: false,
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(last.total, 1289);
        assert!(last.offset > 0 && !last.more && last.rows.len() < 900);
        assert_eq!(last.offset + last.index, 1288);
        assert_eq!(last.rows[last.index].name, last_name);
        let (offset, count) = previous(last.offset, 1, false);
        search.offset = offset;
        let earlier = engine.page(&search, count + 1).unwrap();
        assert_eq!(earlier[count].id, last.rows[0].id);
    }
    query.category = "archives";
    query.scope = crate::engine::SearchScope::Direct;
    assert_eq!(engine.folder_count(&query), Some(0));
    assert!(engine.locate_window(query, &key).is_err());
    drop(engine);
    temp.close().unwrap();
}

#[test]
fn loaded_range_supersedes_stale_location_counts() {
    assert_eq!(super::known_total(20400, true, Some(25007)), Some(25007));
    assert_eq!(super::known_total(25007, false, Some(25009)), Some(25007));
    assert_eq!(super::known_total(300, true, Some(300)), None);
    assert_eq!(super::known_total(300, true, None), None);
    assert_eq!(super::known_total(0, false, None), Some(0));
}

#[test]
fn footer_counts_group_large_numbers() {
    for (n, expected) in [
        (0, "0"),
        (1, "1"),
        (999, "999"),
        (1000, "1,000"),
        (1000000, "1,000,000"),
    ] {
        assert_eq!(crate::table::item_number(n), expected);
    }
}
