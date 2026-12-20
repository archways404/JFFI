use super::{Engine, Result, SUPERSEDED};
use crate::engine::{PAGE, Query};
use std::{
    io::{Read, Write},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(5);

fn pane() -> Engine {
    Engine {
        exe: Default::default(),
        db: Default::default(),
        search: Default::default(),
    }
    .for_pane()
}

#[test]
fn snapshots_cannot_supersede_a_newer_load_or_start_a_fallback() {
    let mut left = pane();
    let mut right = left.clone().for_pane();
    let peer = right.begin_read();
    let initial = left.begin_read();
    let refresh = left.clone();
    let page = left.begin_read();
    assert!(!refresh.search.is_current());
    let latest = left.begin_read();
    let folder = Query {
        root: Some(1),
        ..Default::default()
    };
    for mut old in [initial, refresh, page] {
        // Even a late attempt to issue a fresh read from a snapshot cannot
        // invalidate the interactive request or run the one-shot list CLI.
        let delayed = old.begin_read();
        assert!(!delayed.search.is_current());
        assert_eq!(delayed.entries(&folder).err().as_deref(), Some(SUPERSEDED));
        assert!(latest.search.is_current());
        assert!(peer.search.is_current());
    }
    drop(left);
    assert!(!latest.search.is_current());
    assert!(peer.search.is_current());
}

fn fixture() -> (tempfile::TempDir, Engine, Query, Query) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Workspace");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("needle.txt"), "test").unwrap();
    let mut engine = pane();
    engine.exe = std::env::var_os("JFFI_TEST_ENGINE").unwrap().into();
    engine.db = temp.path().join("index.sqlite");
    engine.run::<serde_json::Value>("scan", [&root]).unwrap();
    let folder = Query {
        root: Some(engine.roots().unwrap()[0].root_id),
        ..Default::default()
    };
    let search = Query {
        term: "needle".into(),
        ..folder.clone()
    };
    (temp, engine, folder, search)
}

// Hold the real server in a pipe read by withholding the line terminator.
// No sleep or particular database size is needed to force an overlap.
fn block_read(snapshot: Engine) -> mpsc::Receiver<Result<()>> {
    let (ready, started) = mpsc::channel();
    let (finished, result) = mpsc::channel();
    thread::spawn(move || {
        let read = snapshot.search.read(&snapshot, true, |server| {
            server.input.write_all(b"{").map_err(|e| e.to_string())?;
            ready.send(()).unwrap();
            server
                .output
                .read_exact(&mut [0])
                .map_err(|e| e.to_string())
        });
        let _ = finished.send(read);
    });
    started.recv_timeout(TIMEOUT).unwrap();
    result
}

fn idle_pid(engine: &Engine) -> Option<u32> {
    let idle = engine.search.pane.idle.lock().unwrap();
    idle.as_ref().map(|(process, _)| process.0.id())
}

fn close(engine: Engine) {
    let pane = Arc::downgrade(&engine.search.pane);
    drop(engine);
    let start = Instant::now();
    while pane.strong_count() > 0 {
        assert!(start.elapsed() < TIMEOUT, "search worker did not stop");
        thread::yield_now();
    }
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
#[cfg(windows)]
fn sorted_window_carries_the_full_count_and_rechecks_after_writes() {
    let (temp, mut engine, folder, mut query) = fixture();
    let directory = temp.path().join("Workspace");
    let reindex = |reader: &Engine| {
        reader
            .run::<serde_json::Value>("reindex", [folder.root.unwrap().to_string()])
            .unwrap();
    };
    for i in 0..PAGE + 5 {
        std::fs::write(directory.join(format!("needle-{i}.txt")), b"").unwrap();
    }
    reindex(&engine);
    query.sort = Some("modified");
    let page = engine
        .begin_read()
        .window_entries(&mut query, PAGE)
        .unwrap();
    assert_eq!(page.rows.len(), PAGE + 1);
    assert_eq!(page.total, Some(PAGE + 6));
    let worker = idle_pid(&engine).unwrap();
    std::fs::remove_file(directory.join("needle.txt")).unwrap();
    reindex(&engine);
    query.offset = PAGE;
    let page = engine
        .begin_read()
        .window_entries(&mut query, PAGE)
        .unwrap();
    assert_eq!(page.rows.len(), 5);
    assert_eq!(page.total, Some(PAGE + 5));
    query.offset = 5000;
    let page = engine
        .begin_read()
        .window_entries(&mut query, PAGE)
        .unwrap();
    assert_eq!(query.offset, 5);
    assert_eq!(page.rows.len(), PAGE);
    assert_eq!(idle_pid(&engine), Some(worker));
    close(engine);
    temp.close().unwrap();
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
#[cfg(windows)]
fn ranked_windows_use_complete_totals_and_leave_prefix_counts_open() {
    let (temp, mut engine, folder, mut query) = fixture();
    let directory = temp.path().join("Workspace");
    for i in 0..PAGE + 5 {
        std::fs::write(directory.join(format!("needle-{i}.txt")), b"").unwrap();
    }
    engine
        .run::<serde_json::Value>("reindex", [folder.root.unwrap().to_string()])
        .unwrap();
    let prefix = engine
        .begin_read()
        .window_entries(&mut query, PAGE)
        .unwrap();
    assert_eq!(prefix.rows.len(), PAGE + 1);
    assert_eq!(prefix.total, None);

    query.set_search_term("txt needle".into());
    query.recent_ids = [prefix.rows[PAGE].id].into();
    let ranked = engine
        .begin_read()
        .window_entries(&mut query, PAGE)
        .unwrap();
    assert_eq!(ranked.rows.len(), PAGE + 1);
    assert_eq!(ranked.rows[0].id, prefix.rows[PAGE].id);
    assert_eq!(ranked.total, Some(PAGE + 6));
    close(engine);
    temp.close().unwrap();
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn counting_a_search_uses_an_independent_snapshot_and_cancels_on_close() {
    let (temp, mut engine, _, mut query) = fixture();
    let mut counter = engine.clone().for_pane();
    query.set_search_term("needle ext:txt".into());
    query.offset = 9832;
    query.sort = Some("modified");
    let request = counter.begin_read();
    assert_eq!(request.search.count(&request, &query), Ok(1));
    query.set_search_term("needle ext:jpg".into());
    assert_eq!(request.search.count(&request, &query), Ok(0));
    let blocked = block_read(request);
    query.set_search_term("needle".into());
    assert_eq!(engine.begin_read().entries(&query).unwrap().len(), 1);
    let primary = idle_pid(&engine).unwrap();
    close(counter);
    assert_eq!(
        blocked.recv_timeout(TIMEOUT).unwrap(),
        Err(SUPERSEDED.into())
    );
    assert_eq!(engine.begin_read().entries(&query).unwrap().len(), 1);
    assert_eq!(idle_pid(&engine), Some(primary));
    close(engine);
    temp.close().unwrap();
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn missing_indexed_folder_keeps_the_reader_ready_for_its_parent() {
    let (temp, mut engine, root, _) = fixture();
    let path = temp.path().join("Workspace");
    let child = path.join("subfolder");
    std::fs::create_dir(&child).unwrap();
    engine.run::<serde_json::Value>("scan", [&path]).unwrap();
    let original = engine.begin_read().entries(&root).unwrap();
    let folder = original.iter().find(|r| r.name == "subfolder").unwrap();
    let mut query = Query {
        trail: vec![crate::engine::Folder {
            id: folder.id,
            name: folder.name.clone(),
        }],
        ..root.clone()
    };
    let worker = idle_pid(&engine).unwrap();
    std::fs::remove_dir(&child).unwrap();
    engine.run::<serde_json::Value>("scan", [&path]).unwrap();
    for scoped in [false, true] {
        if scoped {
            query.set_scope(crate::engine::SearchScope::Folder);
            query.set_search_term("needle".into());
        }
        assert_eq!(
            engine
                .begin_read()
                .loaded_entries(&query, PAGE)
                .err()
                .as_deref(),
            Some("FolderNotFound")
        );
        assert_eq!(idle_pid(&engine), Some(worker));
    }
    assert_eq!(engine.begin_read().entries(&root).unwrap().len(), 1);
    assert_eq!(idle_pid(&engine), Some(worker));
    close(engine);
    temp.close().unwrap();
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn live_folders_share_the_indexed_worker_without_reusing_old_directory_rows() {
    let (temp, mut engine, indexed, _) = fixture();
    let dir = temp.path().join("Workspace");
    let query = Query {
        live: Some(dir.clone()),
        ..Default::default()
    };
    let first = engine.begin_read();
    let original = first.browse(&query).unwrap();
    assert_eq!(original.len(), 1);
    let worker = idle_pid(&engine).expect("live listing started a worker");
    let missing = Query {
        live: Some(dir.join("missing")),
        ..Default::default()
    };
    let error = engine.begin_read().browse(&missing).err().unwrap();
    assert!(error.starts_with("Folder not found"), "{error}");
    assert_eq!(idle_pid(&engine), Some(worker));
    std::fs::write(dir.join("Ä Ö 📷.txt"), b"new").unwrap();
    assert_eq!(engine.begin_read().browse(&query).unwrap().len(), 2);
    assert_eq!(idle_pid(&engine), Some(worker));
    assert_eq!(first.browse(&query).err().as_deref(), Some(SUPERSEDED));
    assert_eq!(engine.begin_read().entries(&indexed).unwrap().len(), 1);
    assert_eq!(idle_pid(&engine), Some(worker));
    std::fs::remove_file(dir.join("needle.txt")).unwrap();
    let latest = engine.begin_read().browse(&query).unwrap();
    assert_eq!(latest.len(), 1);
    assert_eq!(latest[0].name, "Ä Ö 📷.txt");
    assert_eq!(idle_pid(&engine), Some(worker));
    drop(first);
    close(engine);
}

#[test]
#[cfg(windows)]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn streamed_folder_matches_every_cli_field_across_pipe_buffers() {
    let (temp, mut engine, indexed, _) = fixture();
    let dir = temp.path().join("Workspace");
    std::fs::create_dir(dir.join("Folder.jpg")).unwrap();
    for name in [
        ".env",
        "Å 📷.JpEg",
        "one.tar.GZ",
        "no type",
        "part.测试",
        "empty.rs",
    ] {
        std::fs::write(dir.join(name), []).unwrap();
    }
    for i in 0..800 {
        std::fs::write(dir.join(format!("Photo {i}.PNG")), [42; 9]).unwrap();
    }
    let mut expected = engine.run::<Vec<crate::Entry>>("browse", [&dir]).unwrap();
    let snapshot = engine.begin_read();
    let mut actual = snapshot
        .search
        .try_browse(&snapshot, &dir)
        .unwrap()
        .unwrap();
    drop(snapshot);
    assert_eq!(actual.len(), 808);
    expected.sort_unstable_by_key(|r| r.id);
    actual.sort_unstable_by_key(|r| r.id);
    assert!(actual == expected);
    let worker = idle_pid(&engine).unwrap();
    assert_eq!(engine.begin_read().entries(&indexed).unwrap().len(), 1);
    assert_eq!(idle_pid(&engine), Some(worker));
    close(engine);
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn live_directory_fallback_does_not_wait_for_busy_metadata_or_create_an_index() {
    let temp = tempfile::tempdir().unwrap();
    let mut engine = pane();
    engine.exe = std::env::var_os("JFFI_TEST_ENGINE").unwrap().into();
    engine.db = temp.path().join("missing/index.sqlite");
    let q = Query {
        live: Some(temp.path().to_owned()),
        ..Default::default()
    };
    assert!(engine.begin_read().browse(&q).unwrap().is_empty());
    assert!(idle_pid(&engine).is_some());
    let active = block_read(engine.clone());
    std::fs::write(temp.path().join("second.txt"), "test").unwrap();
    // A one-shot CLI fallback must finish even while the pane pipe is busy.
    let reader = engine.clone();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(reader.browse(&q));
    });
    let rows = rx
        .recv_timeout(TIMEOUT)
        .expect("busy pane blocked browse")
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "second.txt");
    assert!(!engine.db.exists());
    assert!(matches!(active.try_recv(), Err(mpsc::TryRecvError::Empty)));
    engine.begin_read();
    assert_eq!(
        active.recv_timeout(TIMEOUT).unwrap(),
        Err(SUPERSEDED.into())
    );
    close(engine);
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn metadata_reuses_the_listing_worker_and_observes_committed_changes() {
    let (temp, mut engine, folder, search) = fixture();
    let directory = temp.path().join("Workspace").join("Pictures");
    std::fs::create_dir(&directory).unwrap();
    let root = folder.root.unwrap();
    let reindex = |reader: &Engine| {
        reader
            .run::<serde_json::Value>("reindex", [root.to_string()])
            .unwrap();
    };
    reindex(&engine);
    let rows = engine.begin_read().entries(&folder).unwrap();
    let id = rows.iter().find(|row| row.name == "Pictures").unwrap().id;
    let worker = idle_pid(&engine).unwrap();
    assert_eq!(engine.sync_roots().unwrap()[0].root_id, root);
    assert_eq!(
        engine.folder_locations(&[id]).unwrap()[0].trail[0].name,
        "Pictures"
    );
    assert_eq!(engine.folder_sizes(root, &[id]).unwrap()[&id], 0);
    std::fs::write(directory.join("photo.png"), b"new").unwrap();
    reindex(&engine);
    assert_eq!(engine.folder_sizes(root, &[id]).unwrap()[&id], 3);
    assert_eq!(engine.entries(&search).unwrap().len(), 1);
    assert_eq!(idle_pid(&engine), Some(worker));
    let old = engine.clone();
    let active = block_read(old.clone());
    let next = engine.begin_read();
    assert_eq!(
        active.recv_timeout(TIMEOUT).unwrap(),
        Err(SUPERSEDED.into())
    );
    assert_eq!(old.folder_sizes(root, &[id]).unwrap_err(), SUPERSEDED);
    assert_eq!(next.entries(&search).unwrap().len(), 1);
    drop((next, old));
    close(engine);
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn blocked_refresh_yields_to_paging_and_preserves_the_peer_and_directory_fallback() {
    let (_temp, mut left, folder, search) = fixture();
    let mut right = left.clone().for_pane();
    for pane in [&mut left, &mut right] {
        let rows = pane.begin_read().loaded_entries(&search, PAGE).unwrap();
        assert_eq!(rows[0].name, "needle.txt");
    }
    let peer_pid = idle_pid(&right).unwrap();
    assert_ne!(idle_pid(&left), Some(peer_pid));
    let refresh = block_read(left.clone());
    assert_eq!(right.begin_read().entries(&search).unwrap().len(), 1);
    assert_eq!(idle_pid(&right), Some(peer_pid));
    assert_eq!(left.entries(&folder).unwrap()[0].name, "needle.txt");
    assert!(matches!(refresh.try_recv(), Err(mpsc::TryRecvError::Empty)));

    let page = left.begin_read();
    assert_eq!(
        refresh.recv_timeout(TIMEOUT).unwrap(),
        Err(SUPERSEDED.into())
    );
    assert!(idle_pid(&left).is_none());
    assert_eq!(page.page(&search, PAGE + 1).unwrap().len(), 1);
    drop(page);
    let replacement = idle_pid(&left).unwrap();
    for _ in 0..8 {
        assert_eq!(left.begin_read().entries(&folder).unwrap().len(), 1);
        assert_eq!(left.begin_read().entries(&search).unwrap().len(), 1);
        assert_eq!(idle_pid(&left), Some(replacement));
    }
    close(left);
    assert_eq!(right.entries(&search).unwrap().len(), 1);
    assert_eq!(idle_pid(&right), Some(peer_pid));
    close(right);
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn closing_a_pane_interrupts_a_blocked_page_even_with_live_snapshots() {
    let (_temp, mut engine, _, search) = fixture();
    let pending = block_read(engine.begin_read());
    let snapshot = engine.clone();
    drop(engine);
    assert_eq!(
        pending.recv_timeout(TIMEOUT).unwrap(),
        Err(SUPERSEDED.into())
    );
    assert_eq!(snapshot.entries(&search).err().as_deref(), Some(SUPERSEDED));
    close(snapshot);
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn closing_a_benchmark_releases_its_profile_with_pending_or_idle_readers() {
    for busy in [true, false] {
        let (temp, mut engine, _, search) = fixture();
        let snapshot = engine.begin_read();
        assert_eq!(snapshot.entries(&search).unwrap().len(), 1);
        let pending = busy.then(|| block_read(snapshot.clone()));
        engine.search.close_and_wait();
        assert!(idle_pid(&snapshot).is_none());
        assert!(!snapshot.search.is_current());
        if let Some(result) = pending {
            assert_eq!(
                result.recv_timeout(TIMEOUT).unwrap(),
                Err(SUPERSEDED.into())
            );
        }
        temp.close().expect("SQLite files still open");
    }
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn queued_reads_and_coalesced_interrupts_cannot_cancel_the_latest_request() {
    let (_temp, mut engine, _, search) = fixture();
    let first = block_read(engine.begin_read());
    let pending: Vec<_> = (0..256).map(|_| engine.begin_read()).collect();
    let latest = engine.begin_read();
    assert_eq!(first.recv_timeout(TIMEOUT).unwrap(), Err(SUPERSEDED.into()));
    let current = block_read(latest);
    for delayed in pending.into_iter().rev() {
        assert_eq!(
            delayed.loaded_entries(&search, 2 * PAGE).err().as_deref(),
            Some(SUPERSEDED)
        );
    }
    assert!(matches!(current.try_recv(), Err(mpsc::TryRecvError::Empty)));
    let next = engine.begin_read();
    assert_eq!(
        current.recv_timeout(TIMEOUT).unwrap(),
        Err(SUPERSEDED.into())
    );
    // A valid rejection is still a complete response. A malformed reply
    // must discard the process before the next request.
    assert_eq!(
        next.page(&search, 0).err().as_deref(),
        Some("InvalidArguments")
    );
    let worker = idle_pid(&next).unwrap();
    assert_eq!(next.entries(&search).unwrap()[0].name, "needle.txt");
    assert_eq!(idle_pid(&next), Some(worker));
    let invalid = next.search.read(&next, true, |server| {
        server.reply::<bool>(&serde_json::json!({"read":{"roots":{}}}))
    });
    assert!(invalid.is_err());
    assert!(idle_pid(&next).is_none());
    assert_eq!(next.entries(&search).unwrap()[0].name, "needle.txt");
    drop(next);
    close(engine);
}
