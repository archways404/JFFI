#[cfg(windows)]
pub(super) mod imports;

use super::*;
use history::{Direction, Item, Kind, Receipt};
use queue::Progress;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Source {
    root_id: i64,
    entry_id: i64,
    expected_parent_id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_copy: Option<String>,
    #[serde(skip)]
    pub(super) conflict_name: Option<String>,
    #[serde(skip)]
    ancestors: Vec<i64>,
}

impl Source {
    pub(super) fn new((root_id, entry_id): Key, trail: &[Folder]) -> Self {
        Self {
            root_id,
            entry_id,
            expected_parent_id: trail.last().map_or(0, |f| f.id),
            expected_copy: None,
            conflict_name: None,
            ancestors: trail.iter().map(|f| f.id).collect(),
        }
    }

    #[cfg(windows)]
    pub(super) fn from_parent((root_id, entry_id): Key, expected_parent_id: i64) -> Self {
        Self {
            root_id,
            entry_id,
            expected_parent_id,
            expected_copy: None,
            conflict_name: None,
            ancestors: Vec::new(),
        }
    }

    pub(super) fn key(&self) -> Key {
        (self.root_id, self.entry_id)
    }

    pub(super) fn covered_by(&self, folders: &HashSet<Key>) -> bool {
        self.ancestors
            .iter()
            .any(|id| folders.contains(&(self.root_id, *id)))
    }

    pub(super) fn in_folder(&self, destination: Key) -> bool {
        (self.root_id, self.expected_parent_id) == destination
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Job {
    Move(Key),
    Copy(Key),
    KeepBoth(Key),
    Trash,
    Replay(Direction),
}

#[derive(Deserialize)]
struct Outcome {
    #[serde(rename = "conflictName")]
    conflict_name: Option<String>,
    #[serde(rename = "expectedCopy")]
    expected_copy: Option<String>,
    moved: bool,
    receipt: Option<Receipt>,
    item: Option<Item>,
    error: Option<String>,
}

#[derive(Default)]
struct Report {
    outcomes: Vec<Outcome>,
    interrupted: Option<String>,
}

impl Job {
    #[cfg(test)]
    fn run(self, engine: Engine, items: &[impl Serialize]) -> Report {
        self.run_batches(engine, items, &Progress::default())
    }

    fn run_batches(self, engine: Engine, items: &[impl Serialize], progress: &Progress) -> Report {
        run_batches(items, progress, |batch| {
            let payload = serde_json::to_string(batch).expect("serializable engine arguments");
            match self {
                Self::Move((root, folder)) => engine.run(
                    "move-files",
                    [
                        root.to_string(),
                        folder.to_string(),
                        payload,
                        "--record-undo".into(),
                    ],
                ),
                Self::Copy((root, folder)) | Self::KeepBoth((root, folder)) => {
                    let flag = if matches!(self, Self::KeepBoth(_)) {
                        "--keep-both"
                    } else {
                        "--report-conflicts"
                    };
                    engine.run(
                        "copy-files",
                        [
                            root.to_string(),
                            folder.to_string(),
                            payload,
                            flag.into(),
                            "--record-undo".into(),
                        ],
                    )
                }
                Self::Trash => engine.run("trash-entries", [payload, "--record-undo".into()]),
                Self::Replay(_) => engine.run("undo-moves", [payload, "--record-undo".into()]),
            }
        })
    }
}

fn replay_items(engine: &Engine, items: &[Item], progress: &Progress) -> Report {
    run_batches(items, progress, |batch| {
        let input = serde_json::to_vec(batch).map_err(|e| e.to_string())?;
        engine.request("undo-items", [] as [&str; 0], Some(&input))
    })
}

fn run_batches<T>(
    items: &[T],
    progress: &Progress,
    apply: impl FnMut(&[T]) -> engine::Result<Vec<Outcome>>,
) -> Report {
    let mut report = Report::default();
    report.append_batches(items, progress, apply);
    report
}

impl Report {
    fn append_batches<T>(
        &mut self,
        items: &[T],
        progress: &Progress,
        mut apply: impl FnMut(&[T]) -> engine::Result<Vec<Outcome>>,
    ) {
        // Keep serialized receipts below the Windows command line limit.
        for batch in items.chunks(64) {
            if !progress.before_next() {
                break;
            }
            match apply(batch) {
                Ok(results) if results.len() == batch.len() => {
                    self.outcomes.extend(results);
                    progress.record(self.outcomes.len());
                }
                other => {
                    self.interrupted = Some(
                        other
                            .err()
                            .unwrap_or_else(|| "Incomplete response from the indexer.".into()),
                    );
                    break;
                }
            }
        }
    }
}

impl FileActions {
    fn finish_items(
        &mut self,
        kind: Kind,
        replay: Option<Direction>,
        total: usize,
        mut report: Report,
    ) -> Option<String> {
        let done = report.outcomes.iter().filter(|o| o.moved).count();
        let mut messages = vec![];
        if done > 0 {
            let recorded = self.history.finish_items(
                kind,
                replay,
                report.outcomes.iter_mut().map(|o| (o.moved, o.item.take())),
            );
            if recorded < done {
                let action = if replay == Some(Direction::Undo) {
                    "Redo"
                } else {
                    "Undo"
                };
                messages.push(format!(
                    "{action} unavailable for {} item(s).",
                    done - recorded
                ));
                if (kind == Kind::Trash) == replay.is_none_or(|d| d == Direction::Redo) {
                    messages.push(format!("To restore them, check the {TRASH}."));
                }
            }
        }
        report.message(total, messages)
    }

    fn finish(&mut self, job: Job, sources: &[Source], mut report: Report) -> Option<String> {
        let outcomes = &mut report.outcomes;
        let done = outcomes.iter().filter(|o| o.moved).count();
        let replay = match job {
            Job::Replay(direction) => Some(direction),
            _ => None,
        };
        if let Some(clip) = &mut self.clipboard
            && (job == Job::Trash || (matches!(job, Job::Move(_)) && !clip.copy))
        {
            let changed: HashSet<Key> = sources
                .iter()
                .zip(outcomes)
                .filter(|(_, o)| o.moved)
                .map(|(s, _)| s.key())
                .collect();
            clip.remove_completed(&changed);
            if clip.items.is_empty() {
                self.clipboard = None;
            }
        }
        if let Some(dir) = replay
            && let Some((kind, items)) = self.history.items(dir)
        {
            return self.finish_items(kind, replay, items.len(), report);
        }
        if matches!(job, Job::Trash | Job::Copy(_) | Job::KeepBoth(_)) {
            let kind = if job == Job::Trash {
                Kind::Trash
            } else {
                Kind::Copy
            };
            return self.finish_items(kind, None, sources.len(), report);
        }
        let total = replay.map_or_else(|| sources.len(), |d| self.history.moves(d).len());
        let mut messages = vec![];
        if done > 0 {
            let recorded = self.history.finish_moves(
                replay,
                report
                    .outcomes
                    .iter_mut()
                    .map(|o| (o.moved, o.receipt.take())),
            );
            if recorded < done {
                let action = if replay == Some(Direction::Undo) {
                    "Redo"
                } else {
                    "Undo"
                };
                messages.push(format!(
                    "{action} unavailable for {} moved item(s).",
                    done - recorded
                ));
            }
        }
        report.message(total, messages).map(|message| match replay {
            Some(Direction::Undo) if done == 0 => format!("Couldn’t undo move. {message}"),
            Some(Direction::Redo) if done == 0 => format!("Couldn’t redo move. {message}"),
            _ => message,
        })
    }
}

fn valid_identity(mark: &str) -> bool {
    mark.len() == 16 && mark.bytes().all(|b| b.is_ascii_hexdigit())
}

fn operation_error(code: &str) -> String {
    match code {
        "NameInUse" | "PathAlreadyExists" => "An item with that name already exists.".into(),
        "DestinationInsideSource" => "Choose a destination outside the source folder.".into(),
        "EntryChanged" | "EntryNotFound" | "UndoFileChanged" | "UndoFolderChanged" => {
            "An item or its original folder changed. Refresh and try again.".into()
        }
        "AccessDenied" | "PermissionDenied" => "Access denied by the file system.".into(),
        "CrossDevice" => "Choose a destination on the same volume.".into(),
        "TrashUnavailable" | "InvalidTrashLocation" => {
            format!("The {TRASH} is unavailable. The item was left in place.")
        }
        "RestoreIndexOutOfSync"
        | "TrashIndexOutOfSync"
        | "MoveIndexOutOfSync"
        | "CopyIndexOutOfSync" => "The disk changed. Reindex the affected folders.".into(),
        "UnsupportedCopyEntry" => "Use File Explorer for links and cloud placeholders.".into(),
        "InvalidPath" | "InvalidName" => {
            "Choose a local file or folder with a valid Windows name.".into()
        }
        "EntryUnavailable" | "ContainsIndexedRoot" | "OverlappingRoots" => {
            "This item includes a protected or indexed location.".into()
        }
        "LocationUnavailable" | "IndexBusy" => {
            "A folder is offline or still indexing. Try again when it is available.".into()
        }
        "DestinationNotFolder" | "RootNotFound" | "FileNotFound" => {
            "A file or folder is missing. Refresh and try again.".into()
        }
        "NameTooLong" | "NoAvailableName" => {
            "Could not find a free name. Rename the item and try again.".into()
        }
        "FolderTooDeep" => "The folder is too deeply nested to copy.".into(),
        _ => format!("File operation failed ({code})."),
    }
}

impl Report {
    // The engine reports one ordered result per completed item. Only remove
    // conflicts that can be bound to the exact source for a later retry.
    fn take_conflicts(
        &mut self,
        indexed: &[Source],
        mut take_local: impl FnMut(usize) -> bool,
    ) -> Vec<Source> {
        let mut retry = vec![];
        let mut next = 0;
        self.outcomes.retain(|outcome| {
            let i = next;
            next += 1;
            if outcome.moved
                || !matches!(
                    outcome.error.as_deref(),
                    Some("PathAlreadyExists" | "NameInUse")
                )
            {
                return true;
            }
            let Some(source) = indexed.get(i) else {
                return !take_local(i - indexed.len());
            };
            let Some(mark) = outcome.expected_copy.as_ref().filter(|s| valid_identity(s)) else {
                return true;
            };
            let mut item = source.clone();
            item.expected_copy = Some(mark.clone());
            item.conflict_name = outcome.conflict_name.clone();
            retry.push(item);
            false
        });
        retry
    }

    fn message(self, total: usize, mut messages: Vec<String>) -> Option<String> {
        let Report {
            outcomes,
            interrupted,
        } = self;
        let done = outcomes.iter().filter(|o| o.moved).count();
        if let Some(code) = outcomes.iter().find_map(|o| o.error.as_deref()) {
            messages.push(operation_error(code));
        }
        if let Some(reason) = interrupted {
            messages.push(format!("Operation interrupted. {reason}"));
        }
        if done < total && (total > 1 || messages.is_empty()) {
            messages.insert(0, format!("{done} of {total} changes confirmed."));
        }
        (!messages.is_empty()).then(|| messages.join(" "))
    }
}

impl Explorer {
    pub(super) fn submit(&mut self, job: Job, sources: Vec<Source>, cx: &mut Context<Self>) {
        if self.operation.is_some() {
            return;
        }
        self.operation = Some(match job {
            Job::Move(_) | Job::Copy(_) | Job::KeepBoth(_) => {
                if !sources.is_empty() {
                    self.enqueue(queue::Request::Indexed(job, sources), cx);
                }
                return;
            }
            _ if self.transferring() => return,
            Job::Replay(dir) if self.actions.history.top(dir).is_none() => return,
            Job::Trash => "Moving to trash…",
            Job::Replay(Direction::Undo) => "Undoing…",
            Job::Replay(Direction::Redo) => "Redoing…",
        });
        self.error = None;
        cx.notify();
        self.run_indexed(job, sources, None, cx);
    }

    pub(super) fn run_indexed(
        &mut self,
        job: Job,
        sources: Vec<Source>,
        progress: Option<Arc<Progress>>,
        cx: &mut Context<Self>,
    ) {
        let engine = self.engine.clone();
        let mut receipts = None;
        let mut items = None;
        if let Job::Replay(direction) = job {
            match self.actions.history.top(direction) {
                Some(history::Step::Items(_, entries)) => items = Some(entries.clone()),
                Some(history::Step::Moves(moves)) => receipts = Some(moves.clone()),
                _ => return,
            }
        }
        let queued = progress.is_some();
        let work = cx.background_spawn(async move {
            let progress = progress.unwrap_or_default();
            let report = if let Some(items) = items {
                replay_items(&engine, &items, &progress)
            } else if let Some(receipts) = receipts {
                job.run_batches(engine, &receipts, &progress)
            } else {
                job.run_batches(engine, &sources, &progress)
            };
            let cancelled = progress.cancelled()
                && report.interrupted.is_none()
                && report.outcomes.len() < sources.len();
            let mut report = report;
            let retry = if matches!(job, Job::Copy(_))
                && !progress.cancelled()
                && report.interrupted.is_none()
            {
                report.take_conflicts(&sources, |_| false)
            } else {
                vec![]
            };
            (sources, report, cancelled, retry)
        });
        cx.spawn(async move |this, cx| {
            let (sources, report, cancelled, retry) = work.await;
            let _ = this.update(cx, |this, cx| {
                if let Job::Copy(dest) | Job::KeepBoth(dest) = job {
                    let message = this.actions.finish_items(
                        Kind::Copy,
                        None,
                        sources.len() - retry.len(),
                        report,
                    );
                    let conflicts = (!retry.is_empty())
                        .then_some(queue::Request::Indexed(Job::KeepBoth(dest), retry));
                    return this.finish_copy(conflicts, message, cancelled, cx);
                }
                #[cfg(windows)]
                let export = this
                    .actions
                    .clipboard
                    .as_mut()
                    .map(|clip| std::mem::take(&mut clip.export));
                let message = this.actions.finish(job, &sources, report);
                #[cfg(windows)]
                let message = message.or(this.actions.refresh_export(export).err());
                if queued {
                    let message = if cancelled {
                        Some(format!("Cancelled. {}", message.unwrap_or_default()))
                    } else {
                        message
                    };
                    return this.finish_transfer(message, cx);
                }
                this.operation = None;
                this.refresh_peer(cx);
                this.reload_in_place(cx);
                if let Job::Replay(direction) = job {
                    this.reconcile(cx);
                    if message.is_none() {
                        this.inform(
                            match direction {
                                Direction::Undo => "Undone",
                                Direction::Redo => "Redone",
                            },
                            cx,
                        );
                    }
                }
                this.error = message;
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::Direction::{Redo, Undo};
    use super::history::{Folder as Parent, Receipt};
    use super::{Clipboard, FileActions, Folder, HashSet, Job, Outcome, Report, Source};
    use serde_json::json;

    fn receipt(entry_id: i64, reverse: bool) -> Receipt {
        let mut from = Parent {
            root_id: 1,
            folder_id: None,
        };
        let mut to = Parent {
            root_id: 1,
            folder_id: Some(4),
        };
        if reverse {
            std::mem::swap(&mut from, &mut to);
        }
        Receipt {
            entry_id,
            from,
            to,
            original_folder_inode: "a".repeat(16),
            fingerprint: "b".repeat(16),
            prior_fingerprint: Some("c".repeat(16)),
            source_parent: None,
            destination_parent: None,
        }
    }

    fn ids(state: &FileActions, direction: super::Direction) -> Vec<i64> {
        state
            .history
            .moves(direction)
            .iter()
            .map(|r| r.entry_id)
            .collect()
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn native_move_undo_copy_and_collision() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("files");
        let target = root.join("destination");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(root.join("source.txt"), "test").unwrap();
        let mut engine = super::Engine::with_profile(Some(temp.path())).unwrap();
        engine.exe = std::env::var_os("JFFI_TEST_ENGINE").unwrap().into();
        engine.run::<serde_json::Value>("scan", [&root]).unwrap();
        let id = engine.roots().unwrap()[0].root_id;
        let entries = engine
            .entries(&crate::Query {
                root: Some(id),
                ..Default::default()
            })
            .unwrap();
        let find = |name| entries.iter().find(|r| r.name == name).unwrap().id;
        let sources = [Source::new((id, find("source.txt")), &[])];
        let dest = (id, find("destination"));
        let mut state = FileActions::default();
        for job in [
            Job::Move(dest),
            Job::Replay(Undo),
            Job::Replay(Redo),
            Job::Replay(Undo),
            Job::Copy(dest),
        ] {
            let report = if let Job::Replay(direction) = job {
                assert_eq!(state.history.moves(direction).len(), 1);
                job.run(engine.clone(), state.history.moves(direction))
            } else {
                job.run(engine.clone(), &sources)
            };
            assert_eq!(state.finish(job, &sources, report), None, "{job:?}");
            assert_eq!(
                root.join("source.txt").is_file(),
                !matches!(job, Job::Move(_) | Job::Replay(Redo))
            );
            assert_eq!(
                target.join("source.txt").is_file(),
                job != Job::Replay(Undo)
            );
        }
        let copy = Job::Copy(dest);
        assert_eq!(
            std::fs::read_to_string(target.join("source.txt")).unwrap(),
            "test"
        );
        std::fs::write(target.join("source.txt"), "existing").unwrap();
        let mut report = copy.run(engine.clone(), &sources);
        assert_eq!(
            report.outcomes[0].error.as_deref(),
            Some("PathAlreadyExists")
        );
        let retry = report.take_conflicts(&sources, |_| false);
        assert_eq!(retry.len(), 1);
        assert_eq!(retry[0].conflict_name.as_deref(), Some("source.txt"));
        assert!(report.outcomes.is_empty());
        let again = Job::KeepBoth(dest).run(engine, &retry);
        assert!(again.outcomes[0].moved);
        assert_eq!(
            std::fs::read_to_string(target.join("source (2).txt")).unwrap(),
            "test"
        );
        assert_eq!(
            std::fs::read_to_string(target.join("source.txt")).unwrap(),
            "existing"
        );
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn history_tracks_a_parent_rename_through_moves_and_renames_of_children() {
        use super::{bulk::Plan, history::Step};
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("files");
        let target = root.join("Assets");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(root.join("Notes.txt"), "test").unwrap();
        let mut engine = super::Engine::with_profile(Some(temp.path())).unwrap();
        engine.exe = std::env::var_os("JFFI_TEST_ENGINE").unwrap().into();
        engine.run::<serde_json::Value>("scan", [&root]).unwrap();
        let id = engine.roots().unwrap()[0].root_id;
        let query = crate::Query {
            root: Some(id),
            ..Default::default()
        };
        let entries = engine.entries(&query).unwrap();
        let find = |name| entries.iter().find(|r| r.name == name).unwrap().id;
        let source = [Source::new((id, find("Notes.txt")), &[])];
        let folder = find("Assets");
        let send = Job::Move((id, folder));
        let mut state = FileActions::default();
        let result = send.run(engine.clone(), &source);
        assert!(state.finish(send, &source, result).is_none());
        let inside = crate::Query {
            root: Some(id),
            trail: vec![Folder {
                id: folder,
                name: "Published".into(),
            }],
            ..Default::default()
        };
        for (listing, name) in [(&query, "Published"), (&inside, "Final.txt")] {
            let item = engine.entries(listing).unwrap().pop().unwrap();
            let ready = Plan::single(listing, &item, name.into())
                .unwrap()
                .run(&engine, true)
                .unwrap();
            state
                .history
                .finish_rename(None, ready.run(&engine, false).unwrap());
        }
        let replay = |state: &mut FileActions, direction| {
            match state.history.top(direction).unwrap() {
                Step::Moves(items) => {
                    let job = Job::Replay(direction);
                    let result = job.run(engine.clone(), items);
                    if let Some(error) = state.finish(job, &[], result) {
                        return Err(error);
                    }
                }
                Step::Items(_, _) => unreachable!(),
                Step::Rename(plan) => {
                    let reverse = plan.clone().run(&engine, false)?;
                    state.history.finish_rename(Some(direction), reverse);
                }
            }
            Ok(())
        };
        for _ in 0..2 {
            assert!(root.join("Published/Final.txt").is_file());
            for _ in 0..3 {
                replay(&mut state, Undo).unwrap();
            }
            assert!(root.join("Notes.txt").is_file());
            assert!(target.is_dir());
            for _ in 0..3 {
                replay(&mut state, Redo).unwrap();
            }
        }
        for _ in 0..3 {
            replay(&mut state, Undo).unwrap();
        }
        let external = target.join("Outside edit.txt");
        std::fs::write(&external, "separate change").unwrap();
        replay(&mut state, Redo).unwrap();
        assert!(replay(&mut state, Redo).is_err());
        assert_eq!(
            std::fs::read_to_string(external).unwrap(),
            "separate change"
        );
        assert!(target.join("Notes.txt").is_file());
        assert!(!root.join("Published").exists());
    }

    #[test]
    fn cancellation_finishes_current_batch_and_keeps_unstarted_cut_items() {
        let items: Vec<_> = (1..=65).map(|id| Source::new((1, id), &[])).collect();
        let mut state = FileActions {
            clipboard: Some(Clipboard {
                copy: false,
                items: items.clone(),
                keys: Default::default(),
                #[cfg(windows)]
                export: Default::default(),
            }),
            ..Default::default()
        };
        assert_eq!(state.clipboard.as_ref().unwrap().keys().len(), 65);
        let progress = super::Progress::default();
        let report = super::run_batches(&items, &progress, |batch| {
            progress.cancel();
            Ok(batch
                .iter()
                .map(|item| Outcome {
                    expected_copy: None,
                    conflict_name: None,
                    moved: true,
                    item: None,
                    receipt: Some(receipt(item.entry_id, false)),
                    error: None,
                })
                .collect())
        });
        assert_eq!(progress.count(), 64);
        assert!(report.interrupted.is_none());
        let job = Job::Move((1, 90));
        assert_eq!(
            state.finish(job, &items, report).unwrap(),
            "64 of 65 changes confirmed."
        );
        assert_eq!(state.history.moves(Undo).len(), 64);
        let remaining = &state.clipboard.as_ref().unwrap().items;
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].key(), (1, 65));
        assert_eq!(
            state.clipboard.as_ref().unwrap().keys(),
            &HashSet::from([(1, 65)])
        );
        let report = super::run_batches(&items, &progress, |_| panic!("already cancelled"));
        state.finish(job, &items, report);
        assert_eq!(state.history.moves(Undo).len(), 64);
    }

    #[test]
    fn cut_highlights_follow_remaining_items_across_roots_and_subtrees() {
        let items = vec![
            Source::new((2, 8), &[]),
            Source::new((1, 8), &[]),
            Source::new(
                (2, 9),
                &[Folder {
                    id: 8,
                    name: "Group".into(),
                }],
            ),
            Source::new((2, 12), &[]),
        ];
        let mut clip = Clipboard {
            copy: false,
            items,
            keys: Default::default(),
            #[cfg(windows)]
            export: Default::default(),
        };
        assert_eq!(clip.keys().len(), 4);
        clip.remove_completed(&HashSet::from([(2, 8)]));
        assert_eq!(clip.keys(), &HashSet::from([(1, 8), (2, 12)]));
        assert_eq!(
            clip.items.iter().map(Source::key).collect::<Vec<_>>(),
            [(1, 8), (2, 12)]
        );
        clip.remove_completed(&HashSet::from([(1, 8), (2, 12)]));
        assert!(clip.keys().is_empty());
    }

    #[test]
    fn source_checks_parent_and_root() {
        let s = Source::new(
            (1, 3),
            &[Folder {
                id: 2,
                name: "parent".into(),
            }],
        );
        assert_eq!(
            json!(s),
            json!({"rootId":1,"entryId":3,"expectedParentId":2})
        );
        assert!(s.covered_by(&HashSet::from([(1, 2)])));
        assert!(!s.covered_by(&HashSet::from([(4, 2)])));
    }

    #[test]
    fn partial_move_and_interrupted_undo_keep_retryable_items() {
        let items: Vec<_> = (1..=3).map(|id| Source::new((1, id), &[])).collect();
        let mut state = FileActions {
            clipboard: Some(Clipboard {
                copy: false,
                items: items.clone(),
                keys: Default::default(),
                #[cfg(windows)]
                export: Default::default(),
            }),
            ..Default::default()
        };
        let moved = |id| Outcome {
            expected_copy: None,
            conflict_name: None,
            moved: true,
            item: None,
            receipt: Some(receipt(id, false)),
            error: None,
        };
        let report = Report {
            outcomes: vec![
                moved(1),
                Outcome {
                    expected_copy: None,
                    conflict_name: None,
                    moved: false,
                    error: Some("NameInUse".into()),
                    item: None,
                    receipt: None,
                },
                moved(3),
            ],
            interrupted: None,
        };
        assert!(state.finish(Job::Move((1, 4)), &items, report).is_some());
        assert_eq!(ids(&state, Undo), [1, 3]);
        let remaining = &state.clipboard.as_ref().unwrap().items;
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].key(), (1, 2));
        state.finish(
            Job::Replay(Undo),
            &[],
            Report {
                outcomes: vec![Outcome {
                    item: None,
                    receipt: Some(receipt(1, true)),
                    ..moved(1)
                }],
                interrupted: Some("stopped".into()),
            },
        );
        assert_eq!(ids(&state, Undo), [3]);
        assert_eq!(ids(&state, Redo), [1]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE and explicit JFFI_TEST_NATIVE_TRASH=1"]
    fn restored_tree_keeps_earlier_child_actions_bound_to_new_rows() {
        if std::env::var("JFFI_TEST_NATIVE_TRASH").as_deref() != Ok("1") {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("files");
        let unique = temp.path().file_name().unwrap().to_string_lossy();
        let folder = root.join(format!("jffi-folder-{unique}"));
        let nested = folder.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        let name = format!("jffi-child-{unique}.txt");
        let mut engine = super::Engine::with_profile(Some(temp.path())).unwrap();
        engine.exe = std::env::var_os("JFFI_TEST_ENGINE").unwrap().into();
        engine.run::<serde_json::Value>("scan", [&root]).unwrap();
        let id = engine.roots().unwrap()[0].root_id;
        let [entry]: [crate::engine::Entry; 1] = engine.run("search", ["nested"]).unwrap();
        let mut state = FileActions::default();
        state.record_creation(
            engine
                .run(
                    "create-file",
                    [
                        id.to_string(),
                        entry.id.to_string(),
                        name.clone(),
                        "--record-undo".into(),
                    ],
                )
                .unwrap(),
        );
        let sources = [Source::new((id, entry.trail[0].id), &[])];
        let report = Job::Trash.run(engine.clone(), &sources);
        assert_eq!(state.finish(Job::Trash, &sources, report), None);
        assert!(!folder.exists());
        let mut replay = |direction| {
            let (_, items) = state.history.items(direction).unwrap();
            let report = super::replay_items(&engine, items, &super::Progress::default());
            assert_eq!(state.finish(Job::Replay(direction), &[], report), None);
        };
        replay(Undo);
        assert!(nested.join(&name).is_file());
        replay(Undo);
        assert!(nested.is_dir() && !nested.join(&name).exists());
        replay(Redo);
        assert!(nested.join(&name).is_file());
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE and explicit JFFI_TEST_NATIVE_TRASH=1"]
    fn create_rename_and_trash_can_be_undone_and_redone_in_sequence() {
        use super::{bulk::Plan, history::Step};
        if std::env::var("JFFI_TEST_NATIVE_TRASH").as_deref() != Ok("1") {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("files");
        std::fs::create_dir(&root).unwrap();
        let mut engine = super::Engine::with_profile(Some(temp.path())).unwrap();
        engine.exe = std::env::var_os("JFFI_TEST_ENGINE").unwrap().into();
        engine.run::<serde_json::Value>("scan", [&root]).unwrap();
        let id = engine.roots().unwrap()[0].root_id;
        let query = crate::Query {
            root: Some(id),
            ..Default::default()
        };
        let name = format!(
            "jffi-history-{}.txt",
            temp.path().file_name().unwrap().to_string_lossy()
        );
        let renamed = format!("renamed-{name}");
        let mut state = FileActions::default();
        state.record_creation(
            engine
                .run(
                    "create-file",
                    [
                        id.to_string(),
                        "0".into(),
                        name.clone(),
                        "--record-undo".into(),
                    ],
                )
                .unwrap(),
        );
        let entry = engine.entries(&query).unwrap().pop().unwrap();
        let plan = Plan::single(&query, &entry, renamed.clone())
            .unwrap()
            .run(&engine, true)
            .unwrap();
        state
            .history
            .finish_rename(None, plan.run(&engine, false).unwrap());
        let sources = [Source::new((id, entry.id), &[])];
        let report = Job::Trash.run(engine.clone(), &sources);
        assert_eq!(state.finish(Job::Trash, &sources, report), None);
        let replay =
            |state: &mut FileActions, direction| match state.history.top(direction).unwrap() {
                Step::Rename(plan) => {
                    let reverse = plan.clone().run(&engine, false).unwrap();
                    state.history.finish_rename(Some(direction), reverse);
                }
                Step::Items(_, items) => {
                    let report = super::replay_items(&engine, items, &super::Progress::default());
                    assert_eq!(state.finish(Job::Replay(direction), &[], report), None);
                }
                Step::Moves(_) => unreachable!(),
            };
        for _ in 0..2 {
            assert!(engine.entries(&query).unwrap().is_empty());
            replay(&mut state, Undo);
            assert!(root.join(&renamed).exists());
            replay(&mut state, Undo);
            assert!(root.join(&name).exists());
            replay(&mut state, Undo);
            assert!(engine.entries(&query).unwrap().is_empty());
            replay(&mut state, Redo);
            assert!(root.join(&name).exists());
            replay(&mut state, Redo);
            assert!(root.join(&renamed).exists());
            replay(&mut state, Redo);
        }
        replay(&mut state, Undo);
        assert!(root.join(&renamed).exists());
    }
}
