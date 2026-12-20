//! Paired reads on synthetic Windows folders. Only the test binary includes this module.
use crate::{
    Engine, Entry, Query, browse,
    engine::{Folder, PAGE},
};
use serde_json::{Value, json};
use std::{fs, path::Path, time::Instant};

type Row = (String, bool, Option<u64>);

fn direct(path: &Path) -> Vec<Row> {
    let mut rows = Vec::new();
    for child in fs::read_dir(path).unwrap() {
        let child = child.unwrap();
        let info = child.metadata().unwrap();
        assert!(info.is_dir() || info.is_file());
        rows.push((
            child.file_name().into_string().unwrap(),
            info.is_dir(),
            info.is_file().then_some(info.len()),
        ));
    }
    rows.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| browse::natural(&a.0, &b.0)));
    rows
}

fn walk(path: &Path) -> u64 {
    let mut bytes = 0;
    for child in fs::read_dir(path).unwrap() {
        let child = child.unwrap();
        let info = child.metadata().unwrap();
        if info.is_dir() {
            bytes += walk(&child.path());
        } else {
            assert!(info.is_file());
            bytes += info.len();
        }
    }
    bytes
}

fn verify(rows: Vec<Entry>, expected: &[Row]) {
    assert_eq!(rows.len(), expected.len());
    for (row, (name, dir, len)) in rows.into_iter().zip(expected) {
        assert_eq!(&row.name, name);
        assert_eq!(row.kind, if *dir { "directory" } else { "file" });
        if !dir {
            assert_eq!(row.size, *len);
        }
    }
}

fn timed<T>(us: &mut f64, read: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = read();
    *us = start.elapsed().as_nanos() as f64 / 1000.;
    result
}

// Start the process and open the index by reading the parent. The worker
// has never seen the test folder. Request exactly the pages used by normal
// scrolling, keeping the time of each page, including any sort it triggers.
fn first_pass(engine: &Engine, indexed: &Query, expected: &[Row]) -> Vec<f64> {
    let reader = Engine {
        exe: engine.exe.clone(),
        db: engine.db.clone(),
        search: Default::default(),
    };
    let parent = Query {
        root: indexed.root,
        ..Default::default()
    };
    let folders = reader.entries(&parent).unwrap();
    assert_eq!(folders.len(), 1);
    assert_eq!(folders[0].id, indexed.trail[0].id);
    let mut query = indexed.clone();
    let mut us = vec![0.; expected.len().div_ceil(PAGE)];
    for elapsed in &mut us {
        let rows = timed(elapsed, || reader.entries(&query).unwrap());
        let end = (query.offset + PAGE + 1).min(expected.len());
        verify(rows, &expected[query.offset..end]);
        query.offset += PAGE;
    }
    us
}

fn compare(files: usize, folders: usize, rounds: usize) -> Value {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Tree");
    let path = root.join("Items");
    fs::create_dir_all(&path).unwrap();
    for i in 0..folders {
        fs::create_dir(path.join(format!("Set-{i}"))).unwrap();
    }
    let mut bytes = 0;
    for i in 0..files {
        let dir = if folders == 0 {
            path.clone()
        } else {
            path.join(format!("Set-{}", i % folders))
        };
        let len = (i % 251) + 1;
        fs::write(dir.join(format!("Document-{i}.txt")), &[42; 251][..len]).unwrap();
        bytes += len as u64;
    }
    let engine = Engine {
        exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
        db: temp.path().join("index.sqlite"),
        search: Default::default(),
    };
    let report: Value = engine.run("scan", [&root]).unwrap();
    assert_eq!(report["skipped"], 0);
    assert_eq!(report["entries"], files + folders + 1);
    let id = report["rootId"].as_i64().unwrap();
    let rows = engine
        .entries(&Query {
            root: Some(id),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(rows.len(), 1);
    let child = rows[0].id;
    let indexed = Query {
        root: Some(id),
        trail: vec![Folder {
            id: child,
            name: "Items".into(),
        }],
        ..Default::default()
    };
    let live = Query {
        live: Some(path.clone()),
        ..Default::default()
    };
    // A real pane reuses its reader. Keep this worker separate so a live
    // request cannot inherit a warmed database or open an index by mistake.
    let pane = engine.clone().for_pane();
    let expected = direct(&path);
    let count = expected.len();
    assert_eq!(count, if folders == 0 { files } else { folders });
    let mut samples = Vec::new();
    for round in 0..=rounds {
        let mut us = [0.; 6];
        // Rotate first position. Correctness checks stay outside each timer.
        for offset in 0..us.len() {
            let op = (round + offset) % us.len();
            let elapsed = &mut us[op];
            match op {
                0..=2 => {
                    let limit = if op == 0 { PAGE } else { count };
                    let (reader, query) = if op == 2 {
                        (&pane, &live)
                    } else {
                        (&engine, &indexed)
                    };
                    let rows = timed(elapsed, || reader.loaded_entries(query, limit).unwrap());
                    verify(rows, &expected[..count.min(limit + 1)]);
                }
                3 => assert_eq!(timed(elapsed, || direct(&path)), expected),
                4 => {
                    let map = timed(elapsed, || engine.folder_sizes(id, &[child]).unwrap());
                    assert_eq!(map[&child], bytes);
                }
                5 => assert_eq!(timed(elapsed, || walk(&path)), bytes),
                _ => unreachable!(),
            }
        }
        if round != 0 {
            samples.push(us);
        }
    }
    drop(pane);
    let mut result =
        json!({"files":files, "subfolders":folders, "bytes":bytes, "samples_us":samples});
    if count > PAGE {
        let pages: Vec<_> = (0..rounds)
            .map(|_| first_pass(&engine, &indexed, &expected))
            .collect();
        result["pages_us"] = json!(pages);
    }
    drop(engine);
    temp.close().unwrap();
    result
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn windows_folder_reads() {
    // The usual debug test suite still checks ordering across a page boundary.
    let (n, rounds) = if cfg!(debug_assertions) {
        (128, 1)
    } else {
        (8192, 24)
    };
    let results = json!({
        "page": PAGE,
        "columns": ["first_page", "indexed", "live", "direct", "indexed_size", "walk_size"],
        "cases": [compare(16, 0, rounds), compare(n, 0, rounds), compare(n, 64, rounds)],
    });
    println!("Folder measurements {results}");
}

// Pair the pane's live reader with another file manager's full listing.
// Each read goes back to disk. The worker stays open, but no snapshot,
// index, window or previously sorted rows can answer the request.
#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn windows_live_listing() {
    let temp = tempfile::tempdir().unwrap();
    let folder = std::env::var_os("JFFI_BENCHMARK_LIST")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            let path = temp.path().join("Examples");
            fs::create_dir_all(path.join("Projects")).unwrap();
            for name in ["Image 12.jpg", "image 2.jpg", "Résumé.txt"] {
                fs::write(path.join(name), name).unwrap();
            }
            path
        });
    let engine = Engine {
        exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
        db: temp.path().join("unused.sqlite"),
        search: Default::default(),
    }
    .for_pane();
    let expected = direct(&folder);
    let query = Query {
        live: Some(folder),
        ..Default::default()
    };
    verify(engine.browse(&query).unwrap(), &expected);
    let mut samples = [0.; 9];
    for elapsed in &mut samples {
        let rows = timed(elapsed, || engine.browse(&query).unwrap());
        verify(rows, &expected);
    }
    assert!(!engine.db.exists());
    let report = json!({"items":expected.len(), "samples_us":samples});
    println!("Live listing {report}");
}
