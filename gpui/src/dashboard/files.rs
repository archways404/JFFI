//! Dashboard shortcuts are paths, not database row IDs. Rebuilding the index
//! must never make an old shortcut open an unrelated file with a reused ID.
use crate::Explorer;
use crate::{address, engine::Entry, navigation::Layout};
use gpui::{AppContext, Context};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

const RECENT_LIMIT: usize = 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct FileLink {
    pub(super) path: PathBuf,
    pub(super) category: String,
    // A ranking hint only. The path remains the sole source of truth for
    // opening a shortcut, including after an index reset or file replacement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hint: Option<i64>,
}

impl FileLink {
    fn valid(&self) -> bool {
        self.path.is_absolute()
            && self.path.file_name().is_some()
            && self.path.to_str().is_some_and(|s| !s.contains('\0'))
            && !self.path.components().any(|c| c == Component::ParentDir)
    }

    pub(super) fn name(&self) -> &str {
        self.path
            .file_name()
            .and_then(|v| v.to_str())
            .unwrap_or("File")
    }

    fn same(&self, other: &Self) -> bool {
        let key = crate::navigation::pins::pin_path;
        key(&self.path) == key(&other.path)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Recent {
    pub file: FileLink,
    pub opened: i64,
}

#[derive(Default, Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Files {
    pub(super) pinned: Vec<FileLink>,
    pub(super) recent: Vec<Recent>,
}

impl<'de> Deserialize<'de> for Files {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // A malformed or newer shortcut should not discard the rest of the layout.
        let mut data = serde_json::Value::deserialize(d)?;
        let mut files = Self::default();
        if let Some(items) = data.get_mut("pinned").and_then(|v| v.as_array_mut()) {
            for value in items {
                if let Ok(file) = serde_json::from_value::<FileLink>(value.take())
                    && file.valid()
                    && !files.contains(&file)
                {
                    files.pinned.push(file);
                }
            }
        }
        if let Some(items) = data.get_mut("recent").and_then(|v| v.as_array_mut()) {
            for value in items {
                if let Ok(recent) = serde_json::from_value::<Recent>(value.take())
                    && recent.file.valid()
                    && !files.recent.iter().any(|r| r.file.same(&recent.file))
                {
                    files.recent.push(recent);
                    if files.recent.len() == RECENT_LIMIT {
                        break;
                    }
                }
            }
        }
        Ok(files)
    }
}

impl Files {
    pub(crate) fn contains(&self, file: &FileLink) -> bool {
        self.pinned.iter().any(|f| f.same(file))
    }

    fn pin(&mut self, mut file: FileLink, pinned: bool) {
        file.hint = None;
        self.pinned.retain(|f| !f.same(&file));
        if pinned {
            self.pinned.insert(0, file);
        }
    }

    fn record(&mut self, mut file: FileLink, opened: i64) {
        if file.hint.is_none() {
            file.hint = self
                .recent
                .iter()
                .find(|r| r.file.same(&file))
                .and_then(|r| r.file.hint);
        }
        self.recent.retain(|r| !r.file.same(&file));
        self.recent.insert(0, Recent { file, opened });
        self.recent.truncate(RECENT_LIMIT);
    }

    pub(crate) fn rename(&mut self, parent: &Path, names: &std::collections::HashMap<&str, &str>) {
        let parent = dunce::simplified(parent);
        // Use the pre-rename component exactly once, including for swaps.
        for file in self
            .pinned
            .iter_mut()
            .chain(self.recent.iter_mut().map(|r| &mut r.file))
        {
            let Ok(tail) = dunce::simplified(&file.path).strip_prefix(parent) else {
                continue;
            };
            let mut components = tail.components();
            if let Some(original) = components.next().and_then(|c| c.as_os_str().to_str())
                && let Some(replacement) = names.get(original)
            {
                let mut next = parent.join(replacement);
                if !components.as_path().as_os_str().is_empty() {
                    next.push(components.as_path());
                }
                file.path = next;
            }
        }
    }
}

// Keep folder activity in memory only. Repeated visits in the last 64
// navigations count, with the most recently visited folder winning ties.
#[derive(Default)]
struct Visits(std::collections::VecDeque<i64>);

impl gpui::Global for Visits {}

impl Visits {
    fn record(&mut self, id: i64) {
        self.0.push_front(id);
        self.0.truncate(64);
    }

    fn frequent(&self) -> std::sync::Arc<[i64]> {
        let mut counts = std::collections::HashMap::new();
        for (i, &id) in self.0.iter().enumerate() {
            counts.entry(id).or_insert((0usize, i)).0 += 1;
        }
        let mut sorted: Vec<_> = counts.into_iter().filter(|(_, (n, _))| *n >= 2).collect();
        sorted.sort_unstable_by_key(|(_, (n, index))| (std::cmp::Reverse(*n), *index));
        sorted.into_iter().take(8).map(|(id, _)| id).collect()
    }
}

impl Explorer {
    // Keep an active page stable when a file opens in another pane. Clearing
    // activity is different: discard the snapshots in every open window,
    // including the ones held by parked tabs and their back/forward history.
    pub(crate) fn watch_search_activity(cx: &mut Context<Self>) {
        cx.observe_global::<Visits>(|this, cx| {
            if this.dashboard.open {
                cx.notify();
            }
            if !cx.global::<Visits>().0.is_empty() {
                return;
            }
            for query in this
                .back
                .iter_mut()
                .chain(&mut this.forward)
                .map(|v| &mut v.query)
                .chain(this.tabs.parked_mut())
            {
                query.recent_ids = Default::default();
                query.frequent_ids = Default::default();
            }
            if this.query.recent_ids.is_empty() && this.query.frequent_ids.is_empty() {
                return;
            }
            this.query.recent_ids = Default::default();
            this.query.frequent_ids = Default::default();
            if this.query.searching() && this.edit.is_none() && !this.renaming_many() {
                this.query.offset = 0;
                this.refilter(false, cx);
            }
        })
        .detach();
    }

    pub(super) fn has_folder_visits(cx: &Context<Self>) -> bool {
        cx.try_global::<Visits>().is_some_and(|v| !v.0.is_empty())
    }

    pub(crate) fn visit_indexed_folder(&self, id: i64, cx: &mut Context<Self>) {
        if self.settings.remember_files && id > 0 {
            cx.default_global::<Visits>().record(id);
        }
    }

    pub(crate) fn snapshot_preferences_for_search(&mut self, cx: &Context<Self>) {
        let q = &mut self.query;
        if self.settings.remember_files
            && q.searching()
            && q.sort.is_none()
            && !q.term.name().is_empty()
        {
            q.recent_ids = cx
                .global::<Layout>()
                .files
                .recent
                .iter()
                .filter_map(|r| r.file.hint.filter(|&id| id > 0))
                .collect();
            q.frequent_ids = cx
                .try_global::<Visits>()
                .map(Visits::frequent)
                .unwrap_or_default();
        } else {
            q.recent_ids = Default::default();
            q.frequent_ids = Default::default();
        }
    }

    pub(crate) fn file_link(&self, row: &Entry) -> Option<FileLink> {
        if row.kind != "file" {
            return None;
        }
        let path = if row.root_id == 0 {
            self.live_path(row)?
        } else {
            let location = self.roots.iter().find(|r| r.root_id == row.root_id)?;
            let trail = if self.query.searching() {
                &row.trail
            } else {
                &self.query.trail
            };
            address::full_path(&location.path, trail).join(&row.name)
        };
        // Display names with replacement characters are potentially lossy.
        // Never reconstruct a file handle from one.
        let file = FileLink {
            path,
            category: row.category.clone(),
            hint: (row.root_id > 0 && row.id > 0).then_some(row.id),
        };
        (file.valid() && !file.path.to_str()?.contains(char::REPLACEMENT_CHARACTER)).then_some(file)
    }

    pub(crate) fn edit_files(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Files)) {
        // Start from the shared state so two open windows can't overwrite one
        // another's pins or the result of a late file-open callback.
        let mut next = cx.global::<Layout>().clone();
        edit(&mut next.files);
        if next.files != cx.global::<Layout>().files {
            self.layout.files.clone_from(&next.files);
            self.persist_layout(next, cx);
        }
    }

    pub(crate) fn set_file_pin(&mut self, file: FileLink, pinned: bool, cx: &mut Context<Self>) {
        self.edit_files(cx, |files| files.pin(file, pinned));
        self.inform(
            if pinned {
                "File pinned to Dashboard"
            } else {
                "File unpinned"
            },
            cx,
        );
    }

    pub(crate) fn record_file(&mut self, file: FileLink, cx: &mut Context<Self>) {
        if self.settings.remember_files && file.valid() {
            self.edit_files(cx, |files| {
                files.record(file, chrono::Local::now().timestamp_millis())
            });
        }
    }

    pub(crate) fn clear_recent_files(&mut self, cx: &mut Context<Self>) {
        self.edit_files(cx, |files| files.recent.clear());
        cx.set_global(Visits::default());
    }

    pub(super) fn forget_file(&mut self, file: &FileLink, cx: &mut Context<Self>) {
        self.edit_files(cx, |files| files.recent.retain(|r| !r.file.same(file)));
    }

    pub(crate) fn launch_file(
        &mut self,
        root: i64,
        id: i64,
        live: Option<PathBuf>,
        category: String,
        cx: &mut Context<Self>,
    ) {
        let engine = self.engine.clone();
        let task = cx.background_spawn(async move { engine.open(root, id, live) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(path) => this.record_file(
                    FileLink {
                        path,
                        category,
                        hint: (root > 0 && id > 0).then_some(id),
                    },
                    cx,
                ),
                Err(message) => {
                    this.error = Some(message);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(name: &str) -> FileLink {
        FileLink {
            path: std::env::temp_dir().join(name),
            category: "documents".into(),
            hint: None,
        }
    }

    #[test]
    fn visits_require_repetition_break_ties_by_recency_and_age_out() {
        let mut visits = Visits::default();
        for id in [5, 7, 5, 7, 3, 5, 1, 1] {
            visits.record(id);
        }
        assert_eq!(&*visits.frequent(), &[5, 1, 7]);
        for id in 8..72 {
            visits.record(id);
        }
        assert!(visits.frequent().is_empty());
    }

    #[test]
    fn recent_ids_follow_shortcuts_but_are_not_part_of_pins() {
        let mut files = Files::default();
        let mut photo = file("Studio/Photo.jpg");
        photo.hint = Some(99);
        files.pin(photo.clone(), true);
        files.record(photo, 1);
        files.record(file("Studio/Photo.jpg"), 2);
        let saved = serde_json::to_value(&files).unwrap();
        assert_eq!(saved["recent"][0]["file"]["hint"], 99);
        assert!(saved["pinned"][0].get("hint").is_none());
    }

    #[test]
    fn history_is_bounded_deduplicated_and_independent_of_pins() {
        let mut files = Files::default();
        let pinned = file("Studio/Notes.txt");
        files.pin(pinned.clone(), true);
        files.record(pinned.clone(), 1);
        for n in 1..=RECENT_LIMIT {
            files.record(file(&format!("Other/{n}.txt")), n as i64);
        }
        assert_eq!(files.recent.len(), RECENT_LIMIT);
        assert!(files.contains(&pinned));
        files.record(file("Other/1.txt"), 30);
        assert_eq!(files.recent[0].opened, 30);
        assert_eq!(files.recent[1].file, file("Other/20.txt"));
        files.record(file("Other/Notes.txt"), 31);
        files.record(pinned.clone(), 32);
        assert_eq!(files.recent[1].file, file("Other/Notes.txt"));
        files.recent.clear();
        assert_eq!(files.pinned, [pinned]);
    }

    #[test]
    fn bad_links_cannot_erase_valid_pins_or_open_relative_paths() {
        let valid = file("Pictures/coast.jpg");
        let value = serde_json::json!({"pinned":[{},valid,valid,null,
            {"path":"../relative.txt","category":"documents"}],
            "recent":[{"file":valid,"opened":3},{"file":valid,"opened":2}]});
        let files: Files = serde_json::from_value(value).unwrap();
        assert_eq!(files.pinned.len(), 1);
        assert!(files.contains(&valid));
        assert_eq!(files.recent.len(), 1);
        assert_eq!(files.recent[0].opened, 3);
        assert_eq!(
            serde_json::from_slice::<Files>(&serde_json::to_vec(&files).unwrap()).unwrap(),
            files
        );
    }

    #[test]
    fn batch_rename_updates_descendants_and_file_names_once() {
        let mut files = Files::default();
        files.pin(file("One/Notes.txt"), true);
        files.record(file("Two/Notes.txt"), 4);
        files.rename(
            &std::env::temp_dir(),
            &[("One", "Two"), ("Two", "One")].into(),
        );
        files.rename(
            &std::env::temp_dir().join("One"),
            &[("Notes.txt", "Report.txt")].into(),
        );
        assert_eq!(files.recent[0].file, file("One/Report.txt"));
        assert_eq!(files.pinned, [file("Two/Notes.txt")]);
    }
}
