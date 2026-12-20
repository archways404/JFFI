use super::{Engine, Entry, Location, Mode, Plan};
use std::fs;

fn rows(names: &[&str]) -> Vec<Entry> {
    names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            serde_json::from_value(serde_json::json!({
                "rootId": 1, "id": i+1, "name": name, "kind": "file", "category":"other",
            }))
            .unwrap()
        })
        .collect()
}

#[test]
fn numbering_uses_visible_order_and_preserves_extensions_and_dotted_directories() {
    let mut source = rows(&["Release.1", "Archive.tar.gz", "Notes.MD", ".env"]);
    source[0].kind = "directory".into();
    let plan = Plan::build(
        Location::Indexed((1, 0)),
        &source,
        Mode::Number,
        "Photo",
        "008",
    )
    .unwrap();
    let names = plan
        .changes
        .iter()
        .map(|c| c.new_name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        ["Photo 008", "Photo 009.gz", "Photo 010.MD", "Photo 011"]
    );
    let plan = Plan::build(Location::Indexed((1, 0)), &source, Mode::Suffix, "-A", "").unwrap();
    assert_eq!(plan.changes[0].new_name, "Release.1-A");
    assert_eq!(plan.changes[1].new_name, "Archive.tar-A.gz");
}

#[test]
fn replacement_is_literal_and_skips_untouched_names_and_rejects_collisions() {
    let source = rows(&["summer.Å.txt", "summer.B.txt", "winter.txt"]);
    let plan = |a, b| Plan::build(Location::Indexed((1, 0)), &source, Mode::Replace, a, b);
    let change = plan(".Å", " 1").unwrap();
    assert_eq!(change.changes.len(), 1);
    assert_eq!(change.changes[0].new_name, "summer 1.txt");
    assert!(plan("txt", "md").is_err());
    assert!(plan("summer", "../").is_err());
    assert!(plan("winter", "").is_err());
    let source = rows(&["file-A.txt", "file-AA.txt"]);
    assert!(Plan::build(Location::Indexed((1, 0)), &source, Mode::Replace, "A", "").is_err());
    assert!(Plan::build(Location::Indexed((1, 0)), &source, Mode::Number, "x", "-1").is_err());
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn native_rename_checks_large_request_and_rejects_stale_undo() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("folder");
    fs::create_dir(&root).unwrap();
    let mut engine = Engine::with_profile(Some(temp.path())).unwrap();
    engine.exe = std::env::var_os("JFFI_TEST_ENGINE").unwrap().into();
    for i in 0..310 {
        fs::write(root.join(format!("Photo {i:03}.txt")), "temp").unwrap();
    }
    engine.run::<serde_json::Value>("scan", [&root]).unwrap();
    let id = engine.roots().unwrap()[0].root_id;
    let query = crate::Query {
        root: Some(id),
        ..Default::default()
    };
    let entries = engine.loaded_entries(&query, 400).unwrap();
    let plan = Plan::build(Location::Indexed((id, 0)), &entries, Mode::Prefix, "Å-", "").unwrap();
    let checked = plan.run(&engine, true).unwrap();
    assert!(root.join("Photo 000.txt").exists());
    let reverse = checked.run(&engine, false).unwrap();
    assert!(root.join("Å-Photo 309.txt").exists());
    let redo = reverse.run(&engine, false).unwrap();
    assert!(root.join("Photo 309.txt").exists());
    fs::write(root.join("Photo 309.txt"), "updated data").unwrap();
    assert!(redo.run(&engine, false).is_err());
    assert!(root.join("Photo 000.txt").exists());
}

#[cfg(windows)]
#[test]
fn native_live_rename_undo_collision_and_replacement() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("files");
    fs::create_dir(&root).unwrap();
    let engine = Engine::with_profile(Some(&temp.path().join("profile"))).unwrap();
    fs::write(root.join("File.md"), "data").unwrap();
    fs::create_dir(root.join("Folder")).unwrap();
    let mut source = rows(&["File.md", "Folder"]);
    source[1].kind = "directory".into();
    let plan = Plan::build(
        Location::Live(root.clone()),
        &source,
        Mode::Prefix,
        "Work-",
        "",
    )
    .unwrap();
    let ready = plan.run(&engine, true).unwrap();
    fs::write(root.join("Work-Folder"), "keep").unwrap();
    assert!(ready.clone().run(&engine, false).is_err());
    assert!(root.join("File.md").exists());
    fs::remove_file(root.join("Work-Folder")).unwrap();
    let undo = ready.run(&engine, false).unwrap();
    assert!(root.join("Work-Folder").is_dir());
    let redo = undo.run(&engine, false).unwrap();
    fs::write(root.join("File.md"), "changed").unwrap();
    assert!(redo.run(&engine, false).is_err());
    assert!(root.join("Folder").is_dir());
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn native_rename_and_move_history_follows_one_file_and_stops_at_external_edits() {
    use crate::actions::{
        Source,
        history::{
            Direction::{Redo, Undo},
            History, Step,
        },
    };
    use serde_json::Value;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let target = root.join("Next");
    fs::create_dir_all(&target).unwrap();
    fs::write(root.join("Notes.txt"), "first").unwrap();
    let mut engine = Engine::with_profile(Some(temp.path())).unwrap();
    engine.exe = std::env::var_os("JFFI_TEST_ENGINE").unwrap().into();
    engine.run::<Value>("scan", [&root]).unwrap();
    let root_id = engine.roots().unwrap()[0].root_id;
    let entries = engine
        .entries(&crate::Query {
            root: Some(root_id),
            ..Default::default()
        })
        .unwrap();
    let source = entries.iter().find(|r| r.name == "Notes.txt").unwrap();
    let folder = entries.iter().find(|r| r.name == "Next").unwrap().id;
    let rename = |history: &mut History, parent, name: &str, prefix| {
        let mut row = source.clone();
        row.name = name.to_string();
        let plan = Plan::build(
            Location::Indexed((root_id, parent)),
            &[row],
            Mode::Prefix,
            prefix,
            "",
        )
        .unwrap();
        let checked = plan.run(&engine, true).unwrap();
        history.finish_rename(None, checked.run(&engine, false).unwrap());
    };
    let transfer = |history: &mut History, replay| {
        let result: Vec<Value> = if let Some(direction) = replay {
            engine.run(
                "undo-moves",
                [
                    serde_json::to_string(history.moves(direction)).unwrap(),
                    "--record-undo".into(),
                ],
            )
        } else {
            engine.run(
                "move-files",
                [
                    root_id.to_string(),
                    folder.to_string(),
                    serde_json::to_string(&[Source::new((root_id, source.id), &[])]).unwrap(),
                    "--record-undo".into(),
                ],
            )
        }
        .unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0]["moved"], true, "{result:?}");
        let receipt = serde_json::from_value(result[0]["receipt"].clone()).unwrap();
        assert_eq!(
            history.finish_moves(replay, [(true, Some(receipt))].into_iter()),
            1
        );
    };
    let replay = |history: &mut History, direction| {
        match history.top(direction).unwrap() {
            Step::Items(_, _) => unreachable!(),
            Step::Moves(_) => transfer(history, Some(direction)),
            Step::Rename(plan) => {
                let reverse = plan.clone().run(&engine, false)?;
                history.finish_rename(Some(direction), reverse);
            }
        }
        Ok::<(), String>(())
    };
    let mut history = History::default();
    rename(&mut history, 0, "Notes.txt", "My ");
    transfer(&mut history, None);
    rename(&mut history, folder, "My Notes.txt", "2026 ");
    for _ in 0..2 {
        assert!(target.join("2026 My Notes.txt").is_file());
        replay(&mut history, Undo).unwrap();
        assert!(target.join("My Notes.txt").is_file());
        replay(&mut history, Undo).unwrap();
        assert!(root.join("My Notes.txt").is_file());
        replay(&mut history, Undo).unwrap();
        assert_eq!(fs::read_to_string(root.join("Notes.txt")).unwrap(), "first");
        assert!(history.top(Undo).is_none());
        for _ in 0..3 {
            replay(&mut history, Redo).unwrap();
        }
        assert!(history.top(Redo).is_none());
    }
    replay(&mut history, Undo).unwrap();
    replay(&mut history, Undo).unwrap();
    fs::write(root.join("My Notes.txt"), "outside edit").unwrap();
    transfer(&mut history, None);
    assert!(history.top(Redo).is_none());
    replay(&mut history, Undo).unwrap();
    assert!(replay(&mut history, Undo).is_err());
    assert!(matches!(history.top(Undo), Some(Step::Rename(_))));
    assert_eq!(
        fs::read_to_string(root.join("My Notes.txt")).unwrap(),
        "outside edit"
    );
}

#[test]
fn single_rename_takes_the_parent_from_each_result_and_keeps_the_typed_extension() {
    use crate::{Folder, Query};
    let mut row = rows(&["Plan.txt"]).pop().unwrap();
    row.root_id = 3;
    row.trail = vec![
        Folder {
            id: 7,
            name: "One".into(),
        },
        Folder {
            id: 9,
            name: "Inside".into(),
        },
    ];
    let mut query = Query {
        root: Some(1),
        term: "Plan".into(),
        ..Default::default()
    };
    let plan = Plan::single(&query, &row, "Notes.md".into()).unwrap();
    assert_eq!(plan.location.indexed(), Some((3, 9)));
    assert_eq!(plan.changes[0].new_name, "Notes.md");
    assert!(!plan.in_folder(&query));
    query.term.clear();
    assert!(Plan::single(&query, &row, "Notes.md".into()).is_err());
    query.root = Some(3);
    query.trail.clone_from(&row.trail);
    row.trail.clear();
    assert!(plan.in_folder(&query));
    assert_eq!(
        Plan::single(&query, &row, "Notes.md".into())
            .unwrap()
            .location
            .indexed(),
        Some((3, 9))
    );
    assert!(Plan::single(&query, &row, "../other.txt".into()).is_err());
}

#[test]
#[ignore = "requires JFFI_TEST_ENGINE"]
fn native_single_result_rename_reclassifies_and_undo_preserves_identity() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("files").join("Nested");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("Äpple.txt"), "first").unwrap();
    fs::write(dir.join("Existing.md"), "existing").unwrap();
    let mut engine = Engine::with_profile(Some(temp.path())).unwrap();
    engine.exe = std::env::var_os("JFFI_TEST_ENGINE").unwrap().into();
    engine
        .run::<serde_json::Value>("scan", [dir.parent().unwrap()])
        .unwrap();
    let query = crate::Query {
        term: "pple".into(),
        ..Default::default()
    };
    let entry = engine.entries(&query).unwrap().pop().unwrap();
    let plan = |name: &str| Plan::single(&query, &entry, name.into()).unwrap();
    assert!(plan("Existing.md").run(&engine, true).is_err());
    let reverse = plan("Äpple.png")
        .run(&engine, true)
        .unwrap()
        .run(&engine, false)
        .unwrap();
    let renamed = engine.entries(&query).unwrap().pop().unwrap();
    assert_eq!(
        (renamed.id, renamed.name.as_str(), renamed.category.as_str()),
        (entry.id, "Äpple.png", "images")
    );
    let redo = reverse.run(&engine, false).unwrap();
    assert_eq!(engine.entries(&query).unwrap()[0].id, entry.id);
    assert_eq!(fs::read_to_string(dir.join("Äpple.txt")).unwrap(), "first");
    fs::write(dir.join("Äpple.txt"), "outside edit").unwrap();
    assert!(redo.run(&engine, false).is_err());
    assert_eq!(
        fs::read_to_string(dir.join("Existing.md")).unwrap(),
        "existing"
    );
}

#[cfg(windows)]
#[test]
fn live_folder_rename_and_undo_release_descendant_watches_even_after_a_collision() {
    use crate::watch::Directory;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("files");
    let original = dir.join("Assets");
    let renamed = dir.join("Source media");
    fs::create_dir_all(original.join("Summer")).unwrap();
    fs::write(original.join("Summer/note.txt"), "keep").unwrap();
    let engine = Engine::with_profile(Some(&temp.path().join("profile"))).unwrap();
    let query = crate::Query {
        live: Some(dir.clone()),
        ..Default::default()
    };
    let mut row = rows(&["Assets"]).pop().unwrap();
    row.root_id = 0;
    row.kind = "directory".into();
    row.size = None;
    row.modified_ms = None;
    let ready = Plan::single(&query, &row, "Source media".into())
        .unwrap()
        .run(&engine, true)
        .unwrap();
    let _inside = Directory::open(&original.join("Summer")).unwrap();
    let _self_watch = Directory::open(&original).unwrap();
    fs::create_dir(&renamed).unwrap();
    assert!(ready.clone().run(&engine, false).is_err());
    fs::remove_dir(&renamed).unwrap();
    let _retry = Directory::open(&original.join("Summer")).unwrap();
    let undo = ready.run(&engine, false).unwrap();
    assert_eq!(fs::read(renamed.join("Summer/note.txt")).unwrap(), b"keep");
    let _after = Directory::open(&renamed.join("Summer")).unwrap();
    undo.run(&engine, false).unwrap();
    assert_eq!(fs::read(original.join("Summer/note.txt")).unwrap(), b"keep");
    assert!(!renamed.exists());
}

#[cfg(windows)]
#[test]
fn live_single_rename_checks_selection_case_collision_and_disk_changes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("files");
    fs::create_dir(&dir).unwrap();
    let engine = Engine::with_profile(Some(&temp.path().join("profile"))).unwrap();
    let query = crate::Query {
        live: Some(dir.clone()),
        ..Default::default()
    };
    let mut row = rows(&["Åland.txt"]).pop().unwrap();
    row.root_id = 0;
    row.size = Some(4);
    fs::write(dir.join("Åland.txt"), "test").unwrap();
    fs::write(dir.join("two.txt"), "keep").unwrap();
    let plan = |name: &str| Plan::single(&query, &row, name.into()).unwrap();
    assert!(plan("TWO.txt").run(&engine, true).is_err());
    assert_eq!(fs::read(dir.join("two.txt")).unwrap(), b"keep");
    let ready = plan("åLAND.TXT").run(&engine, true).unwrap();
    assert!(ready.in_folder(&query));
    let undo = ready.run(&engine, false).unwrap();
    let names = || {
        dir.read_dir()
            .unwrap()
            .map(|r| r.unwrap().file_name().to_string_lossy().to_string())
            .collect::<Vec<_>>()
    };
    assert!(names().iter().any(|name| name == "åLAND.TXT"));
    let redo = undo.run(&engine, false).unwrap();
    assert!(names().iter().any(|name| name == "Åland.txt"));
    let checked = plan("Notes.md").run(&engine, true).unwrap();
    fs::write(dir.join("Åland.txt"), "changed").unwrap();
    assert!(plan("another.txt").run(&engine, true).is_err());
    assert!(checked.run(&engine, false).is_err());
    assert!(redo.run(&engine, false).is_err());
}
