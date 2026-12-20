use super::{
    ACTION_LIMIT,
    Direction::{Redo, Undo},
    Folder, History, ITEM_LIMIT, Receipt, Step,
};

fn receipt(id: i64, from: i64, to: i64, prior: &str, current: &str) -> Receipt {
    let folder = |folder_id| Folder {
        root_id: 1,
        folder_id: Some(folder_id),
    };
    Receipt {
        entry_id: id,
        from: folder(from),
        to: folder(to),
        original_folder_inode: "1".repeat(16),
        fingerprint: current.into(),
        prior_fingerprint: Some(prior.into()),
        source_parent: None,
        destination_parent: None,
    }
}

fn action(id: i64) -> Step {
    Step::Moves(vec![receipt(id, 1, 2, "a", "b")])
}

#[test]
fn successive_moves_of_one_entry_can_be_undone_and_redone_in_order() {
    let mut history = History::default();
    history.record(action(1));
    history.record(action(2));
    history.record(Step::Moves(vec![receipt(1, 2, 3, "b", "c")]));
    history.finish_moves(
        Some(Undo),
        [(true, Some(receipt(1, 3, 2, "c", "b2")))].into_iter(),
    );
    assert_eq!(history.moves(Undo)[0].entry_id, 2);
    history.finish_moves(
        Some(Undo),
        [(true, Some(receipt(2, 2, 1, "b", "a2")))].into_iter(),
    );
    assert_eq!(history.moves(Undo)[0].fingerprint, "b2");
    history.finish_moves(
        Some(Undo),
        [(true, Some(receipt(1, 2, 1, "b2", "a2")))].into_iter(),
    );
    assert!(history.top(Undo).is_none());
    history.finish_moves(
        Some(Redo),
        [(true, Some(receipt(1, 1, 2, "a2", "b3")))].into_iter(),
    );
    history.finish_moves(
        Some(Redo),
        [(true, Some(receipt(2, 1, 2, "a2", "b3")))].into_iter(),
    );
    assert_eq!(history.moves(Redo)[0].fingerprint, "b3");
    history.finish_moves(
        Some(Redo),
        [(true, Some(receipt(1, 2, 3, "b3", "c3")))].into_iter(),
    );
    assert!(history.top(Redo).is_none());
    assert_eq!(history.moves(Undo)[0].fingerprint, "c3");
}

#[test]
fn external_edits_and_unrelated_locations_do_not_inherit_the_latest_mark() {
    for (from, prior) in [(2, "changed"), (99, "b")] {
        let mut history = History::default();
        history.record(action(1));
        history.record(Step::Moves(vec![receipt(1, from, 3, prior, "c")]));
        history.finish_moves(
            Some(Undo),
            [(true, Some(receipt(1, 3, from, "c", "b2")))].into_iter(),
        );
        assert_eq!(history.moves(Undo)[0].fingerprint, "b");
    }
}

#[test]
fn unreported_items_and_conflicts_are_retryable_and_new_edits_clear_redo() {
    let mut history = History::default();
    history.record(Step::Moves(
        (1..=4).map(|id| receipt(id, 1, 2, "a", "b")).collect(),
    ));
    let results = [
        (true, Some(receipt(1, 2, 1, "b", "a2"))),
        (false, None),
        (true, None),
    ];
    assert_eq!(history.finish_moves(Some(Undo), results.into_iter()), 1);
    let remaining = history
        .moves(Undo)
        .iter()
        .map(|r| r.entry_id)
        .collect::<Vec<_>>();
    assert_eq!(remaining, [2, 4]);
    assert_eq!(history.moves(Redo)[0].entry_id, 1);
    history.finish_moves(Some(Undo), [(false, None)].into_iter());
    assert_eq!(history.moves(Undo).len(), 2);
    assert_eq!(history.moves(Redo).len(), 1);
    history.record(action(10));
    assert!(history.top(Redo).is_none());
    history.forget(Undo);
    assert_eq!(history.moves(Undo).len(), 2);
}

#[test]
fn history_is_bounded_by_actions_and_items_without_splitting_a_batch() {
    let mut history = History::default();
    for i in 1..=100 {
        history.record(action(i));
    }
    assert_eq!(history.undo.0.len(), ACTION_LIMIT);
    history.record(Step::Moves(vec![receipt(123, 1, 2, "a", "b"); ITEM_LIMIT]));
    assert_eq!(history.undo.0.len(), 1);
    assert_eq!(history.moves(Undo).len(), ITEM_LIMIT);
    history.record(action(101));
    assert_eq!(history.undo.0.len(), 1);
    history.forget(Undo);
    assert!(history.is_empty());
}

#[test]
fn parent_changes_must_be_continuous_and_match_the_indexed_root() {
    let pair = |root, before: &str, after: &str| {
        (
            (root, 1),
            Some(Box::new(super::FolderChange {
                before: before.into(),
                after: after.into(),
            })),
        )
    };
    for (second, expected) in [
        (pair(1, "b2", "b3"), "b3"),
        (pair(1, "changed", "b3"), "b"),
        (pair(2, "b2", "b3"), "b"),
        (((1, 1), None), "b"),
    ] {
        let mut history = History::default();
        history.record(action(1));
        history.follow_parents([pair(1, "b", "b2"), second].into_iter());
        assert_eq!(history.moves(Undo)[0].fingerprint, expected);
    }
}

fn item(id: i64, current: &str, prior: Option<&str>, trash: bool) -> super::Item {
    super::Item {
        entry_id: id,
        folder: Folder {
            root_id: 1,
            folder_id: None,
        },
        name: "notes.txt".into(),
        directory: false,
        folder_inode: "0011223344556677".into(),
        fingerprint: current.into(),
        contents: "0000000000000000".into(),
        trash_path: trash.then(|| "original trash URL".into()),
        prior_fingerprint: prior.map(str::to_owned),
        parent_change: None,
        descendants: None,
    }
}

#[test]
fn partial_item_undo_keeps_failures_and_unreported_entries_for_retry() {
    use super::Kind;
    let mut history = History::default();
    history.finish_items(
        Kind::Copy,
        None,
        (1..=4).map(|id| (true, Some(item(id, "published", None, false)))),
    );
    let trashed = item(2, "recycled", Some("published"), true);
    let count = history.finish_items(
        Kind::Copy,
        Some(Undo),
        [(false, None), (true, Some(trashed)), (true, None)].into_iter(),
    );
    assert_eq!(count, 1);
    let ids = |history: &History, dir| {
        history
            .items(dir)
            .unwrap()
            .1
            .iter()
            .map(|i| i.entry_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&history, Undo), [1, 4]);
    assert_eq!(ids(&history, Redo), [2]);
    // A successful new action invalidates redo even when its provider
    // returns no usable path for the item it recycled.
    history.finish_items(Kind::Trash, None, [(true, None)].into_iter());
    assert!(history.top(Redo).is_none());
    assert_eq!(ids(&history, Undo), [1, 4]);
}

#[test]
fn unrelated_receipts_cannot_become_redo_actions() {
    use super::Kind;
    for mut inverse in [
        item(7, "bin", Some("different"), true),
        item(8, "bin", Some("original"), true),
        item(7, "new", Some("original"), false),
    ] {
        let mut history = History::default();
        history.finish_items(
            Kind::Create,
            None,
            [(true, Some(item(7, "original", None, false)))].into_iter(),
        );
        inverse.parent_change = None;
        assert_eq!(
            history.finish_items(
                Kind::Create,
                Some(Undo),
                [(true, Some(inverse))].into_iter()
            ),
            0
        );
        assert!(history.is_empty());
    }
}

#[test]
fn restoring_an_externally_changed_item_keeps_the_older_guard_stale() {
    use super::Kind;
    let mut history = History::default();
    history.finish_items(
        Kind::Copy,
        None,
        [(true, Some(item(1, "original", None, false)))].into_iter(),
    );
    history.finish_items(
        Kind::Trash,
        None,
        [(true, Some(item(1, "bin", Some("edited"), true)))].into_iter(),
    );
    history.finish_items(
        Kind::Trash,
        Some(Undo),
        [(true, Some(item(2, "restored", Some("bin"), false)))].into_iter(),
    );
    let older = &history.items(Undo).unwrap().1[0];
    assert_eq!(older.entry_id, 2);
    assert_eq!(older.fingerprint, "original");
}

#[test]
fn restoring_a_different_tree_never_retargets_older_child_actions() {
    use super::{Descendants, Kind};
    let mut history = History::default();
    let mut child = item(2, "child", None, false);
    child.folder.folder_id = Some(1);
    history.record(Step::Items(Kind::Create, vec![child]));
    let mut bin = item(1, "bin", Some("before"), true);
    bin.directory = true;
    bin.descendants = Some(Box::new(Descendants {
        shape: "old structure".into(),
        ids: vec![2],
    }));
    history.record(Step::Items(Kind::Trash, vec![bin]));
    let mut restored = item(3, "after", Some("bin"), false);
    restored.directory = true;
    restored.descendants = Some(Box::new(Descendants {
        shape: "new structure".into(),
        ids: vec![4],
    }));
    history.finish_items(
        Kind::Trash,
        Some(Undo),
        [(true, Some(restored))].into_iter(),
    );
    let old = &history.items(Undo).unwrap().1[0];
    assert_eq!(old.folder.folder_id, Some(3));
    assert_eq!(old.entry_id, 2);
}
