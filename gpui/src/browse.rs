use super::*;
use std::{path::PathBuf, sync::Arc};

mod snapshot;
pub(super) use snapshot::Snapshot;
mod sort;
pub(crate) use sort::natural;

fn browse_error(path: &std::path::Path, why: &str) -> String {
    // Put the actionable reason first. The tooltip can still show the full
    // path even when a narrow pane truncates the status line.
    let code = why.lines().next().unwrap_or("").trim();
    let code = code
        .strip_prefix("error: Indexer command failed: ")
        .unwrap_or(code);
    let status = match code {
        "FileNotFound" | "PathNotFound" => "Folder not found",
        "AccessDenied" | "PermissionDenied" => "Access denied",
        "NotDir" | "NotADirectory" => "This path is no longer a folder",
        "DeviceBusy" | "FileBusy" => "Folder is busy",
        "NetworkUnreachable" | "HostUnreachable" => "Network folder unavailable",
        _ => return format!("Couldn’t read this folder · {why} · {}", path.display()),
    };
    format!("{status} · {}", path.display())
}

fn matches(query: &Query) -> impl Fn(&Entry) -> bool {
    let matches_term = query.term.live_filter(query.matching.fuzzy);
    move |row| {
        (query.category.is_empty() || (row.kind == "file" && row.category == query.category))
            && matches_term(row)
    }
}

fn order(rows: &mut [Entry], query: &Query) {
    if matches!(query.sort, None | Some("name")) {
        sort::by_name(rows, query.descending);
        return;
    }
    let primary = |a: &Entry, b: &Entry| {
        let order = match query.sort {
            Some("size") => a.size.cmp(&b.size),
            Some("modified") => a.modified_ms.cmp(&b.modified_ms),
            Some("extension") => a.extension.cmp(&b.extension),
            Some("type") => a.file_type.cmp(&b.file_type),
            Some("category") => a.category.cmp(&b.category),
            _ => std::cmp::Ordering::Equal,
        };
        (b.kind == "directory")
            .cmp(&(a.kind == "directory"))
            .then(if query.descending {
                order.reverse()
            } else {
                order
            })
    };
    rows.sort_unstable_by(primary);
    // Only ties need a lowercase name. Cache it once per tied entry and
    // break ties by ID so the previous order of a watched folder is immaterial.
    for group in rows.chunk_by_mut(|a, b| primary(a, b).is_eq()) {
        if group.len() > 1 {
            group.sort_by_cached_key(|row| (row.name.to_lowercase(), row.id));
        }
    }
}

impl Engine {
    fn directory(&self, query: &Query) -> engine::Result<Vec<Entry>> {
        let path = query.live.as_ref().ok_or("Missing folder path")?;
        if let Some(result) = self.search.try_browse(self, path) {
            return result.map_err(|why| {
                if self.search.is_current() {
                    browse_error(path, &why)
                } else {
                    why
                }
            });
        }
        self.run("browse", [path])
            .map_err(|why| browse_error(path, &why))
    }

    pub(super) fn browse(&self, query: &Query) -> engine::Result<Vec<Entry>> {
        let mut rows = self.directory(query)?;
        if query.filtered() {
            rows.retain(matches(query));
        }
        order(&mut rows, query);
        Ok(rows)
    }
}

/// A live listing and its change notification are acquired in the same
/// background job. Cancelled filter requests cannot publish either one.
pub(super) struct Listing {
    pub offset: usize,
    pub total: Option<usize>,
    pub rows: engine::Result<Arc<Vec<Entry>>>,
    pub snapshot: Option<Snapshot>,
    pub watch: Option<watch::Directory>,
}

impl Listing {
    pub fn read(engine: &Engine, query: &Query, count: usize, previous: Option<Snapshot>) -> Self {
        if query.browsing() {
            return Self::live(engine, query, previous);
        }
        let mut query = query.clone();
        let page = engine.window_entries(&mut query, count);
        Self {
            offset: query.offset,
            total: page.as_ref().ok().and_then(|p| p.total),
            rows: page.map(|p| Arc::new(p.rows)),
            snapshot: None,
            watch: None,
        }
    }
}

// Dropping thousands of names and type strings between keystrokes can
// consume a frame. Release the last owner away from the render thread.
fn retire(rows: Arc<Vec<Entry>>, cx: &Context<Explorer>) {
    if rows.len() >= 2_000 && Arc::strong_count(&rows) == 1 {
        cx.background_spawn(async move { drop(rows) }).detach();
    }
}

impl Explorer {
    pub(super) fn replace_rows(&mut self, rows: Arc<Vec<Entry>>, cx: &Context<Self>) {
        retire(std::mem::replace(&mut self.rows, rows), cx);
    }

    pub(super) fn replace_snapshot(&mut self, next: Option<Snapshot>, cx: &Context<Self>) {
        if let Some(old) = std::mem::replace(&mut self.live_snapshot, next) {
            retire(old.rows, cx);
        }
    }

    pub(super) fn live_path(&self, row: &Entry) -> Option<PathBuf> {
        (row.root_id == 0)
            .then(|| self.query.live.as_ref().map(|dir| dir.join(&row.name)))
            .flatten()
    }

    pub(super) fn clear_live_filters(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.query.term.clear();
        self.query.set_category("", false);
        self.search
            .update(cx, |input, cx| input.set_value("", w, cx));
        self.focus.focus(w, cx);
        self.refilter(false, cx);
    }

    pub(super) fn browse_folder(&mut self, path: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        self.leave_settings(cx);
        if self.query.live.as_ref() != Some(&path) || self.query.searching() {
            self.remember_folder();
        }
        self.query = Query {
            live: Some(path),
            ..Default::default()
        };
        self.replace_snapshot(None, cx);
        self.clear_live_filters(w, cx);
    }

    pub(super) fn confirm_index(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.query.live.clone() else {
            return;
        };
        let answer = w.prompt(
            PromptLevel::Info,
            "Index this folder and its subfolders?",
            Some(&path.display().to_string()),
            &[
                PromptButton::cancel("Cancel"),
                PromptButton::new("Index folder"),
            ],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if matches!(answer.await, Ok(1)) {
                let _ = this.update(cx, |this, cx| {
                    this.refresh(Some(("scan", path.into_os_string())), cx)
                });
            }
        })
        .detach();
    }

    pub(super) fn pick_folder(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open folder".into()),
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = picker.await;
            let _ = this.update_in(cx, |this, w, cx| match result {
                Ok(Ok(Some(mut items))) => {
                    if let Some(path) = items.pop() {
                        this.visit(path, w, cx);
                    }
                }
                Ok(Err(e)) => {
                    this.error = Some(e.to_string());
                    cx.notify();
                }
                _ => {}
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use crate::{Engine, Entry, PAGE, Query};
    use std::fs;

    #[test]
    fn unavailable_folders_lead_with_the_reason_and_keep_the_path() {
        let path = std::path::Path::new("Family/Trips/Photos");
        for (code, message) in [
            (
                "error: Indexer command failed: FileNotFound",
                "Folder not found",
            ),
            ("AccessDenied", "Access denied"),
            ("FileBusy", "Folder is busy"),
        ] {
            assert_eq!(
                super::browse_error(path, code),
                format!("{message} · {}", path.display())
            );
        }
        let other = super::browse_error(path, "unexpected response");
        assert!(other.contains("unexpected response") && other.contains("Photos"));
    }

    fn test_engine(temp: &tempfile::TempDir) -> Engine {
        Engine {
            exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
            db: temp.path().join("index.sqlite"),
            search: Default::default(),
        }
    }

    fn names(rows: Vec<Entry>) -> Vec<String> {
        rows.into_iter().map(|r| r.name).collect()
    }

    #[test]
    fn column_sorts_break_ties_by_folded_name_then_id_in_either_direction() {
        let row = |id, name: &str, kind: &str, size| Entry {
            id,
            root_id: 0,
            name: name.into(),
            kind: kind.into(),
            size,
            modified_ms: None,
            file_type: None,
            extension: None,
            category: "other".into(),
            trail: vec![],
        };
        let mut rows = [
            row(4, "Å", "file", Some(1)),
            row(1, "z", "directory", None),
            row(3, "å", "file", Some(1)),
            row(5, "a", "file", Some(2)),
            row(2, "Z", "file", Some(1)),
            row(6, "b", "file", None),
        ];
        for (descending, ids) in [(true, [1, 5, 2, 3, 4, 6]), (false, [1, 6, 2, 3, 4, 5])] {
            super::order(
                &mut rows,
                &Query {
                    sort: Some("size"),
                    descending,
                    ..Default::default()
                },
            );
            assert_eq!(rows.each_ref().map(|r| r.id), ids);
            rows.reverse();
        }
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn live_and_indexed_name_order_agree_across_pages() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("folder");
        fs::create_dir(&root).unwrap();
        let engine = test_engine(&temp);
        let mut folders = ["Folder-2", "Folder-10"].map(String::from);
        let mut files: Vec<_> = (1..=PAGE + 3).map(|i| format!("Sample-{i}.txt")).collect();
        files.insert(2, "sample-02.txt".into());
        files.extend([
            format!("Sample-{}.txt", "9".repeat(60)),
            format!("Sample-1{}.txt", "0".repeat(60)),
        ]);
        for name in &folders {
            fs::create_dir(root.join(name)).unwrap();
        }
        for name in &files {
            fs::write(root.join(name), []).unwrap();
        }
        let _: serde_json::Value = engine.run("scan", [&root]).unwrap();
        let root_id = engine.roots().unwrap()[0].root_id;
        for descending in [false, true] {
            if descending {
                folders.reverse();
                files.reverse();
            }
            let expected: Vec<_> = folders.iter().chain(&files).cloned().collect();
            let mut query = Query {
                live: Some(root.clone()),
                sort: descending.then_some("name"),
                descending,
                ..Default::default()
            };
            assert_eq!(
                names(engine.loaded_entries(&query, PAGE).unwrap()),
                expected
            );
            query.live = None;
            query.root = Some(root_id);
            for page in expected.chunks(PAGE) {
                assert_eq!(names(engine.page(&query, PAGE).unwrap()), page);
                query.offset += PAGE;
            }
        }
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn browse_without_index_supports_large_folders_filters_and_sorting() {
        let temp = tempfile::tempdir().unwrap();
        let engine = test_engine(&temp);
        for i in 0..110 {
            fs::write(temp.path().join(format!("photo-{i:03}.JPG")), [0]).unwrap();
        }
        fs::write(temp.path().join("photo.txt"), [0]).unwrap();
        let mut query = Query {
            live: Some(temp.path().into()),
            ..Default::default()
        };
        let rows = engine.loaded_entries(&query, 100).unwrap();
        assert_eq!(rows.len(), 111);
        query.set_category("images", false);
        query.set_search_term("PHOTO-10".into());
        query.sort = Some("name");
        query.descending = true;
        let filtered = engine.loaded_entries(&query, 100).unwrap();
        assert_eq!(filtered.len(), 10);
        assert_eq!(filtered[0].name, "photo-109.JPG");
        query.set_category("", false);
        query.set_search_term("photo ext:.tXt".into());
        let exact = engine.loaded_entries(&query, 100).unwrap();
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].name, "photo.txt");
        query.set_category("images", true);
        assert!(query.searching());
        assert!(!engine.db.exists());
    }
}
