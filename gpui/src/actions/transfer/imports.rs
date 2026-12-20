//! Windows paths may mix indexed files with files from ordinary local folders.
//! Resolve both before queueing and keep them together for pause and cancellation.
use super::{
    Arc, Context, Engine, Explorer, Job, Key, Progress, Report, Source, engine, operation_error,
    queue, shell,
};
use gpui::AppContext;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::path::PathBuf;

#[derive(Deserialize)]
struct Check {
    expected: Option<String>,
    error: Option<String>,
}

#[derive(Clone, Serialize)]
struct Checked {
    path: PathBuf,
    expected: String,
}

pub(in crate::actions) struct Selection {
    indexed: Vec<Source>,
    local: Vec<Checked>,
    keep_both: bool,
}

fn request<T: DeserializeOwned>(
    engine: &Engine,
    (root, folder): Key,
    mode: &str,
    keep_both: bool,
    items: &[impl Serialize],
) -> engine::Result<T> {
    let input = serde_json::to_vec(items).map_err(|e| e.to_string())?;
    let mut args = vec![root.to_string(), folder.to_string(), mode.to_owned()];
    if keep_both {
        args.push("--keep-both".into());
    }
    if mode == "--checked" {
        args.push("--record-undo".into());
    }
    engine.request("import-files", args, Some(&input))
}

impl Selection {
    pub(in crate::actions) fn len(&self) -> usize {
        self.indexed.len() + self.local.len()
    }

    pub(in crate::actions) fn conflict_name(&self, index: usize) -> Option<&str> {
        if let Some(item) = self.indexed.get(index) {
            item.conflict_name.as_deref()
        } else {
            self.local
                .get(index - self.indexed.len())?
                .path
                .file_name()?
                .to_str()
        }
    }

    pub(in crate::actions) fn retain_conflicts(
        &mut self,
        skipped: &std::collections::HashSet<usize>,
    ) {
        queue::retain_selected(&mut self.local, self.indexed.len(), skipped);
        queue::retain_selected(&mut self.indexed, 0, skipped);
    }

    fn prepare(engine: &Engine, dest: Key, paths: &[PathBuf]) -> engine::Result<Self> {
        let (indexed, paths) = shell::split_sources(engine, paths)?;
        if indexed.iter().any(|source| source.key() == dest) {
            return Err("Choose a different destination folder.".into());
        }
        let mut local = Vec::with_capacity(paths.len());
        for batch in paths.chunks(64) {
            let results: Vec<Check> = request(engine, dest, "--check", false, batch)?;
            if results.len() != batch.len() {
                return Err("The indexer did not check every source.".into());
            }
            for (path, result) in batch.iter().zip(results) {
                if let Some(code) = result.error
                    && code != "PathAlreadyExists"
                {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    return Err(format!("“{name}” · {}", operation_error(&code)));
                }
                let expected = result
                    .expected
                    .filter(|s| super::valid_identity(s))
                    .ok_or("Missing file identity. Refresh and try again.")?;
                local.push(Checked {
                    path: path.clone(),
                    expected,
                });
            }
        }
        Ok(Self {
            indexed,
            local,
            keep_both: false,
        })
    }

    fn take_conflicts(&self, report: &mut Report) -> Option<Self> {
        if self.keep_both || report.interrupted.is_some() {
            return None;
        }
        let mut local = vec![];
        let indexed = report.take_conflicts(&self.indexed, |i| {
            let Some(item) = self.local.get(i) else {
                return false;
            };
            local.push(item.clone());
            true
        });
        (!local.is_empty() || !indexed.is_empty()).then_some(Self {
            indexed,
            local,
            keep_both: true,
        })
    }

    fn copy(&self, engine: Engine, dest: Key, progress: &Progress) -> Report {
        let job = if self.keep_both {
            Job::KeepBoth(dest)
        } else {
            Job::Copy(dest)
        };
        let mut report = job.run_batches(engine.clone(), &self.indexed, progress);
        if report.interrupted.is_none() {
            report.append_batches(&self.local, progress, |batch| {
                request(&engine, dest, "--checked", self.keep_both, batch)
            });
        }
        report
    }
}

impl Explorer {
    pub(in crate::actions) fn copy_from_paths(
        &mut self,
        paths: Vec<PathBuf>,
        dest: Key,
        clipboard: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        if self.operation.is_some() || paths.is_empty() {
            return;
        }
        if !self.available(dest.0) {
            return self.inform("The destination is unavailable or still indexing", cx);
        }
        self.operation = Some("Checking files…");
        self.error = None;
        cx.notify();
        let engine = self.engine.clone();
        let generation = self.generation;
        let work = cx.background_spawn(async move { Selection::prepare(&engine, dest, &paths) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.operation = None;
                cx.notify();
                if generation != this.generation || !this.available(dest.0) {
                    this.error = Some("The location changed. Try copying again.".into());
                    return;
                }
                if clipboard.is_some_and(|seq| !shell::matches_sequence(seq, shell::sequence())) {
                    this.error = Some("The clipboard changed. Paste again.".into());
                    return;
                }
                match result {
                    Ok(items) if items.local.is_empty() => {
                        this.transfer(items.indexed, dest, true, cx)
                    }
                    Ok(items) => this.enqueue(queue::Request::Import(dest, items), cx),
                    Err(message) => this.error = Some(message),
                }
            });
        })
        .detach();
    }

    pub(in crate::actions) fn run_import(
        &mut self,
        dest: Key,
        items: Selection,
        progress: Arc<Progress>,
        cx: &mut Context<Self>,
    ) {
        let engine = self.engine.clone();
        let work = cx.background_spawn(async move {
            let mut report = items.copy(engine, dest, &progress);
            let cancelled = progress.cancelled()
                && report.interrupted.is_none()
                && report.outcomes.len() < items.len();
            let retry = if progress.cancelled() {
                None
            } else {
                items.take_conflicts(&mut report)
            };
            let total = items.len() - retry.as_ref().map_or(0, Selection::len);
            (retry, report, total, cancelled)
        });
        cx.spawn(async move |this, cx| {
            let (retry, report, total, cancelled) = work.await;
            let _ = this.update(cx, |this, cx| {
                let message = this
                    .actions
                    .finish_items(super::Kind::Copy, None, total, report);
                this.finish_copy(
                    retry.map(|items| queue::Request::Import(dest, items)),
                    message,
                    cancelled,
                    cx,
                )
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Engine, Progress, Selection, shell};
    use std::{fs, path::PathBuf};

    fn fixture() -> (tempfile::TempDir, Engine, i64, PathBuf, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("Data");
        let indexed = temp.path().join("Indexed");
        let local = temp.path().join("Local");
        for folder in [&data, &local, &indexed] {
            fs::create_dir(folder).unwrap();
        }
        let engine = Engine {
            exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
            db: data.join("index.sqlite"),
            search: Default::default(),
        };
        fs::create_dir(indexed.join("Folder")).unwrap();
        fs::write(indexed.join("Folder/internal.txt"), "indexed").unwrap();
        let _: serde_json::Value = engine.run("scan", [&indexed]).unwrap();
        let root = engine.roots().unwrap()[0].root_id;
        (temp, engine, root, indexed, local)
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn mixed_selection_checks_every_batch_and_reports_one_progress_total() {
        let (_temp, engine, root, indexed, local) = fixture();
        let dest = (root, 0);
        let mut paths = vec![indexed.join("Folder/internal.txt")];
        for i in 1..=65 {
            let item = local.join(format!("Åland {i}.txt"));
            fs::write(&item, format!("{i}")).unwrap();
            paths.push(item);
        }
        let selection = Selection::prepare(&engine, dest, &paths).unwrap();
        assert_eq!(selection.indexed.len(), 1);
        assert_eq!(selection.local.len(), 65);
        assert_eq!(fs::read_dir(&indexed).unwrap().count(), 1);
        let progress = Progress::default();
        progress.cancel();
        let cancelled = selection.copy(engine.clone(), dest, &progress);
        assert!(cancelled.outcomes.is_empty());
        assert_eq!(fs::read_dir(&indexed).unwrap().count(), 1);
        let progress = Progress::default();
        let report = selection.copy(engine.clone(), dest, &progress);
        assert_eq!(progress.count(), 66);
        assert_eq!(report.message(66, vec![]), None);
        for path in &paths {
            let target = indexed.join(path.file_name().unwrap());
            assert_eq!(fs::read(target).unwrap(), fs::read(path).unwrap());
        }
        let rows = engine
            .entries(&crate::Query {
                root: Some(root),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(rows.len(), 67);
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn mixed_conflicts_keep_the_correct_names_across_the_index_boundary() {
        let (_temp, engine, root, indexed, local) = fixture();
        let paths = [
            indexed.join("Folder/internal.txt"),
            local.join("skip.txt"),
            local.join("keep.txt"),
        ];
        for path in &paths[1..] {
            fs::write(path, "new").unwrap();
        }
        let dest = (root, 0);
        let items = Selection::prepare(&engine, dest, &paths).unwrap();
        assert_eq!(
            items
                .copy(engine.clone(), dest, &Progress::default())
                .message(3, vec![]),
            None
        );
        let mut report = items.copy(engine.clone(), dest, &Progress::default());
        let mut retry = items.take_conflicts(&mut report).unwrap();
        assert_eq!(retry.conflict_name(0), Some("internal.txt"));
        assert_eq!(retry.conflict_name(1), Some("skip.txt"));
        assert_eq!(retry.conflict_name(2), Some("keep.txt"));
        retry.retain_conflicts(&std::collections::HashSet::from([0, 1]));
        assert_eq!(retry.len(), 1);
        assert_eq!(
            retry
                .copy(engine, dest, &Progress::default())
                .message(1, vec![]),
            None
        );
        assert!(!indexed.join("internal (2).txt").exists());
        assert!(!indexed.join("skip (2).txt").exists());
        assert_eq!(
            fs::read_to_string(indexed.join("keep (2).txt")).unwrap(),
            "new"
        );
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn queued_local_copies_recheck_sources_and_preserve_collisions() {
        let (_temp, engine, root, indexed, local) = fixture();
        let dest = (root, 0);
        let paths = ["old.txt", "taken.txt", "fine.txt"].map(|name| local.join(name));
        for file in &paths {
            fs::write(file, "first").unwrap();
        }
        let selection = Selection::prepare(&engine, dest, &paths).unwrap();
        fs::write(&paths[0], "edited after preflight").unwrap();
        fs::write(indexed.join("taken.txt"), "keep this").unwrap();
        let report = selection.copy(engine.clone(), dest, &Progress::default());
        assert_eq!(report.outcomes[0].error.as_deref(), Some("EntryChanged"));
        assert_eq!(
            report.outcomes[1].error.as_deref(),
            Some("PathAlreadyExists")
        );
        assert!(report.outcomes[2].moved);
        assert!(report.message(3, vec![]).unwrap().starts_with("1 of 3"));
        assert!(!indexed.join("old.txt").exists());
        assert_eq!(
            fs::read_to_string(indexed.join("taken.txt")).unwrap(),
            "keep this"
        );
        assert_eq!(
            fs::read_to_string(indexed.join("fine.txt")).unwrap(),
            "first"
        );
        let items = Selection::prepare(&engine, dest, &paths).unwrap();
        let mut report = items.copy(engine.clone(), dest, &Progress::default());
        let retry = items.take_conflicts(&mut report).unwrap();
        assert_eq!(retry.len(), 2);
        assert!(report.message(1, vec![]).is_none());
        fs::write(&paths[2], "edited after conflict").unwrap();
        let mut retry_report = retry.copy(engine, dest, &Progress::default());
        assert!(retry.take_conflicts(&mut retry_report).is_none());
        assert!(retry_report.outcomes[0].moved);
        assert_eq!(
            retry_report.outcomes[1].error.as_deref(),
            Some("EntryChanged")
        );
        assert!(!indexed.join("old (2).txt").exists());
        assert!(!indexed.join("fine (2).txt").exists());
        assert_eq!(
            fs::read_to_string(indexed.join("taken.txt")).unwrap(),
            "keep this"
        );
        assert_eq!(
            fs::read_to_string(indexed.join("taken (2).txt")).unwrap(),
            "first"
        );
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn stale_index_entries_and_ambiguous_path_sets_are_refused_before_writing() {
        let (_temp, engine, root, indexed, local) = fixture();
        let indexed_file = indexed.join("Folder/internal.txt");
        let outside = local.join("INTERNAL.TXT");
        fs::write(&outside, "external").unwrap();
        let missing = indexed.join("not-indexed.txt");
        fs::write(&missing, "new").unwrap();
        for paths in [
            vec![outside.clone(), indexed_file],
            vec![outside.clone(), local],
            vec![outside.clone(), outside.clone()],
            vec![missing, outside],
        ] {
            assert!(shell::split_sources(&engine, &paths).is_err());
            assert!(Selection::prepare(&engine, (root, 0), &paths).is_err());
        }
        assert_eq!(fs::read_dir(indexed).unwrap().count(), 2);
    }
}
