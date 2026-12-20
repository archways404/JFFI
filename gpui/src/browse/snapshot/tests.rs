use super::{Directory, Engine, Entry, Listing, MAX_ROWS, Query, Snapshot, fits};
use std::{fs, path::Path, sync::Arc, time::Duration};

fn query(path: &Path) -> Query {
    Query {
        live: Some(path.to_owned()),
        ..Default::default()
    }
}

fn engine(temp: &tempfile::TempDir) -> Engine {
    Engine {
        exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
        db: temp.path().join("profile").join("index.sqlite"),
        search: Default::default(),
    }
}

fn names(rows: &[Entry]) -> Vec<&str> {
    rows.iter().map(|r| r.name.as_str()).collect()
}

// FSEvents can finish delivering the fixture's creation batch during
// the first listing. As in Directory::observe, only cache a quiet read.
fn settled(engine: &Engine, q: &Query, mut listing: Listing) -> Listing {
    for _ in 0..10 {
        let watch = listing.watch.clone().expect("folder observer");
        if !watch.wait_for_change(Duration::from_millis(45)) {
            break;
        }
        watch.changed();
        listing = Listing::refresh(engine, q, Some(watch));
    }
    listing
}

fn wait_until_dirty(snapshot: &Snapshot, request: &Query) {
    for _ in 0..100 {
        if !snapshot.current(request) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("Expected a folder change");
}

#[test]
fn cache_budget_includes_allocated_capacity_and_variable_names() {
    let mut rows = Vec::new();
    assert!(fits(&rows));
    rows.reserve(MAX_ROWS + 1);
    let sample = Entry {
        id: 2,
        root_id: 0,
        name: "𐐀.TXT".into(),
        kind: "file".into(),
        file_type: None,
        extension: Some("txt".into()),
        category: "documents".into(),
        size: Some(0),
        modified_ms: None,
        trail: vec![],
    };
    rows.resize(MAX_ROWS, sample.clone());
    assert!(fits(&rows));
    rows.push(sample);
    assert!(!fits(&rows));
    rows.truncate(1);
    rows[0].name.reserve(super::MAX_BYTES);
    assert!(!fits(&rows));
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn refilter_uses_the_watched_source_and_recovers_all_entries_in_both_directions() {
    let temp = tempfile::tempdir().unwrap();
    let mut reader = engine(&temp);
    for (name, data) in [
        ("Årsbok-2.PNG", "abc"),
        ("Årsbok-10.png", "ab"),
        ("third.txt", "a"),
    ] {
        fs::write(temp.path().join(name), data).unwrap();
    }
    fs::create_dir(temp.path().join("Pictures")).unwrap();
    let mut q = query(temp.path());
    let first = settled(&reader, &q, Listing::read(&reader, &q, 100, None));
    let source = first.snapshot.unwrap();
    let full = first.rows.unwrap();
    assert!(Arc::ptr_eq(&full, &source.rows));
    assert_eq!(
        names(&full),
        ["Pictures", "third.txt", "Årsbok-2.PNG", "Årsbok-10.png"]
    );

    // No executable is available for any of the edits below.
    reader.exe = temp.path().join("missing.exe");
    q.set_category("images", false);
    q.set_search_term("ÅRSBOK size:>=3 ext:png".into());
    let filtered = Listing::read(&reader, &q, 100, Some(source));
    assert_eq!(names(&filtered.rows.unwrap()), ["Årsbok-2.PNG"]);
    q.set_search_term(String::new());
    q.descending = true;
    let desc = Listing::read(&reader, &q, 100, filtered.snapshot);
    assert_eq!(
        names(&desc.rows.unwrap()),
        ["Årsbok-10.png", "Årsbok-2.PNG"]
    );
    q.set_category("", false);
    q.sort = Some("size");
    let sorted = Listing::read(&reader, &q, 100, desc.snapshot);
    assert_eq!(
        names(sorted.rows.as_ref().unwrap()),
        ["Pictures", "Årsbok-2.PNG", "Årsbok-10.png", "third.txt"]
    );
    let latest = sorted.snapshot.unwrap();
    assert!(Arc::ptr_eq(&latest.rows, &sorted.rows.unwrap()));
    assert_eq!(
        names(&full),
        ["Pictures", "third.txt", "Årsbok-2.PNG", "Årsbok-10.png"]
    );
    q.live = Some(temp.path().join("Pictures"));
    assert!(Listing::read(&reader, &q, 100, Some(latest)).rows.is_err());
    assert!(!reader.db.exists());
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn pending_consumed_and_interrupted_watches_cannot_resurrect_stale_rows() {
    let temp = tempfile::tempdir().unwrap();
    let engine = engine(&temp);
    let mut q = query(temp.path());
    q.set_search_term("photo".into());
    fs::write(temp.path().join("other.txt"), "").unwrap();
    let initial = settled(&engine, &q, Listing::read(&engine, &q, 100, None));
    assert!(initial.rows.unwrap().is_empty());
    let old = initial.snapshot.unwrap();
    fs::write(temp.path().join("photo.jpg"), "1").unwrap();
    wait_until_dirty(&old, &q);
    let new = settled(
        &engine,
        &q,
        Listing::read(&engine, &q, 100, Some(old.clone())),
    );
    assert_eq!(names(&new.rows.unwrap()), ["photo.jpg"]);
    // The test for freshness did not consume the observer's signal.
    assert!(old.watch.clean_generation().is_none());
    assert_eq!(old.watch.changed(), Some(true));
    for _ in 0..50 {
        if old.watch.clean_generation().is_some() {
            break;
        }
        assert_eq!(old.watch.changed(), Some(true));
    }
    assert!(old.watch.clean_generation().is_some());
    assert!(!old.current(&q));
    let current = new.snapshot.unwrap();
    #[cfg(windows)]
    {
        let pause = crate::watch::pause([temp.path().to_owned()].into_iter()).unwrap();
        assert!(!current.current(&q));
        drop(pause);
        assert!(!current.current(&q));
    }
    fs::remove_file(temp.path().join("photo.jpg")).unwrap();
    wait_until_dirty(&current, &q);
    let refreshed = Listing::read(&engine, &q, 100, Some(current));
    assert!(refreshed.rows.unwrap().is_empty());
    assert!(!engine.db.exists());
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn an_unavailable_watch_never_retains_a_directory_and_refresh_refetches_every_filter() {
    let temp = tempfile::tempdir().unwrap();
    let engine = engine(&temp);
    let mut q = query(temp.path());
    fs::write(temp.path().join("one.txt"), "a").unwrap();
    let watch = Directory::open(temp.path()).unwrap();
    let no_watch = Listing::refresh(&engine, &q, None);
    assert!(no_watch.snapshot.is_none());
    assert_eq!(names(&no_watch.rows.unwrap()), ["one.txt"]);
    q.set_search_term("two".into());
    let result = settled(&engine, &q, Listing::refresh(&engine, &q, Some(watch)));
    assert!(result.rows.unwrap().is_empty());
    let snapshot = result.snapshot.unwrap();
    assert_eq!(names(&snapshot.rows), ["one.txt"]);
    q.set_search_term("ext:txt".into());
    let matching = Listing::read(&engine, &q, 100, Some(snapshot));
    let snapshot = matching.snapshot.unwrap();
    // The initial filtered read did not sort the full source.
    q.set_search_term(String::new());
    let full = Listing::read(&engine, &q, 100, Some(snapshot));
    let snapshot = full.snapshot.unwrap();
    q.set_search_term("ext:txt".into());
    let matching = Listing::read(&engine, &q, 100, Some(snapshot.clone()));
    assert!(Arc::ptr_eq(&full.rows.unwrap(), &matching.rows.unwrap()));
    q.set_search_term(String::new());
    assert_eq!(
        names(
            &Listing::read(&engine, &q, 100, Some(snapshot))
                .rows
                .unwrap()
        ),
        ["one.txt"]
    );
}
