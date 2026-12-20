//! Windows selection actions. Paths are text here, so a selected folder must
//! not suppress a selected descendant as it would during a file transfer.
use super::*;
use std::{
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT,
};

impl FileActions {
    pub(super) fn invalidate_paths(&mut self) {
        self.path_request = self.path_request.wrapping_add(1);
    }

    // A watcher refresh or a change away from and back to the same selection
    // can happen without navigation. A newer copy must also supersede this one.
    pub(super) fn path_stamp(&self, generation: u64) -> (u64, u64) {
        (generation, self.path_request)
    }

    fn single_file(&self, row: &Entry) -> bool {
        row.kind == "file" && self.selected.len() == 1 && self.selected.contains(&key(row))
    }
}

fn selected_rows<'a>(
    rows: &'a [Entry],
    selected: &HashSet<Key>,
    available: impl Fn(&Entry) -> bool,
) -> Option<Vec<&'a Entry>> {
    let rows: Vec<_> = rows
        .iter()
        .filter(|row| selected.contains(&key(row)))
        .collect();
    (!rows.is_empty() && rows.len() == selected.len() && rows.iter().all(|row| available(row)))
        .then_some(rows)
}

fn check_item(path: &Path, directory: bool, open_with: bool) -> engine::Result<()> {
    if !path.is_absolute() || (open_with && directory) {
        return Err("Select an available file to open.".into());
    }
    let meta = path
        .symlink_metadata()
        .map_err(|e| format!("Cannot access the selected item. {e}"))?;
    let flags = meta.file_attributes();
    let matches_kind = if directory {
        meta.is_dir()
    } else {
        meta.is_file()
    };
    if !matches_kind || flags & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err("Selection changed on disk. Refresh and try again.".into());
    }
    let offline = FILE_ATTRIBUTE_OFFLINE
        | FILE_ATTRIBUTE_RECALL_ON_OPEN
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
    if open_with && flags & offline.0 != 0 {
        return Err("Select an available local file to open.".into());
    }
    Ok(())
}

enum Targets {
    Live(Vec<(PathBuf, bool)>),
    Indexed(Vec<Key>),
}

impl Targets {
    fn resolve(self, engine: &Engine, open_with: bool) -> engine::Result<Vec<PathBuf>> {
        match self {
            Self::Live(items) => items
                .into_iter()
                .map(|(path, directory)| {
                    check_item(&path, directory, open_with)?;
                    Ok(path)
                })
                .collect(),
            Self::Indexed(keys) => shell::resolve_keys(engine, keys.into_iter())?
                .into_iter()
                .map(|(_, path)| {
                    if open_with {
                        check_item(&path, false, true)?;
                    }
                    Ok(path)
                })
                .collect(),
        }
    }
}

enum Prepared {
    Open(PathBuf),
    Copy(shell::PathText, u32),
}

impl Explorer {
    fn path_available(&self, row: &Entry) -> bool {
        if row.root_id == 0 {
            self.query.browsing()
                && matches!(row.kind.as_str(), "file" | "directory")
                && valid_name(&row.name)
        } else {
            self.movable(row)
        }
    }

    pub(super) fn can_open_with(&self, row: &Entry) -> bool {
        self.actions.single_file(row) && self.path_available(row)
    }

    pub(super) fn selected_path_rows(&self) -> Option<Vec<&Entry>> {
        selected_rows(&self.rows, &self.actions.selected, |row| {
            self.path_available(row)
        })
    }

    fn path_targets(&self, command: Command) -> Option<Targets> {
        let rows = match command {
            // Breadcrumbs can point at an indexed folder outside the row list.
            Command::CopyPath(id) if id.0 != 0 => {
                return self.available(id.0).then(|| Targets::Indexed(vec![id]));
            }
            Command::CopyPath(id) => vec![
                self.rows
                    .iter()
                    .find(|row| key(row) == id && self.path_available(row))?,
            ],
            Command::OpenWith(id) => vec![
                self.rows
                    .iter()
                    .find(|row| key(row) == id && self.can_open_with(row))?,
            ],
            Command::CopyAsPath => self.selected_path_rows()?,
            _ => return None,
        };
        if self.query.browsing() {
            let items = rows
                .into_iter()
                .map(|row| Some((self.live_path(row)?, row.kind == "directory")))
                .collect::<Option<_>>()?;
            Some(Targets::Live(items))
        } else {
            Some(Targets::Indexed(rows.into_iter().map(key).collect()))
        }
    }

    pub(super) fn windows_path_action(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.edit.is_some() || self.renaming_many() || self.preview_open() || self.address_open()
        {
            return;
        }
        self.actions.invalidate_paths();
        let open_with = matches!(command, Command::OpenWith(_));
        let quoted = matches!(command, Command::CopyAsPath);
        let before = (!open_with).then(shell::sequence);
        let Some(targets) = self.path_targets(command) else {
            return self.inform("Select available files or folders first", cx);
        };
        self.focus.focus(window, cx);
        let stamp = self.actions.path_stamp(self.generation);
        let engine = self.engine.clone();
        let work = cx.background_spawn(async move {
            let paths = targets.resolve(&engine, open_with)?;
            if let Some(sequence) = before {
                let text = shell::PathText::new(&paths, quoted)?;
                Ok::<_, String>(Prepared::Copy(text, sequence))
            } else {
                let [path] = paths.try_into().map_err(|_| "Select one file to open.")?;
                Ok(Prepared::Open(path))
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let Ok(Some(dialog)) = this.update_in(cx, |this, window, cx| {
                if stamp != this.actions.path_stamp(this.generation)
                    || !this.focus.is_focused(window)
                    || !window.is_window_active()
                    || this.operation.is_some()
                    || this.edit.is_some()
                    || this.preview_open()
                    || this.renaming_many()
                    || this.address_open()
                {
                    return None;
                }
                this.error = None;
                cx.notify();
                match result {
                    Ok(Prepared::Open(path)) => return Some(shell::open_with(path, cx)),
                    Ok(Prepared::Copy(text, sequence)) => match text.publish(sequence) {
                        Ok(()) => {
                            this.actions.clipboard = None;
                            this.actions.cut = None;
                            this.inform(
                                if quoted && this.actions.selected.len() > 1 {
                                    "Paths copied"
                                } else {
                                    "Path copied"
                                },
                                cx,
                            );
                        }
                        Err(e) => this.error = Some(e),
                    },
                    Err(e) => this.error = Some(e),
                }
                None
            }) else {
                return;
            };
            if let Err(e) = dialog.await {
                let _ = this.update(cx, |this, cx| {
                    if stamp == this.actions.path_stamp(this.generation) {
                        this.error = Some(e);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, FileActions, Folder, HashSet, check_item, key, selected_rows};

    fn row(root: i64, id: i64, kind: &str) -> Entry {
        serde_json::from_value(serde_json::json!({
            "rootId": root, "id": id, "kind": kind, "name": id.to_string(), "category": "other"
        }))
        .unwrap()
    }

    #[test]
    fn path_selection_keeps_nested_rows_in_view_order_and_requires_every_item() {
        let mut rows = [
            row(2, 1, "file"),
            row(1, 2, "file"),
            row(1, 3, "file"),
            row(1, 1, "directory"),
        ];
        rows[1].trail.push(Folder {
            id: 1,
            name: "parent".into(),
        });
        let mut selected = HashSet::from([(1, 1), (2, 1), (1, 2)]);
        let visible = selected_rows(&rows, &selected, |_| true).unwrap();
        assert_eq!(
            visible.into_iter().map(key).collect::<Vec<_>>(),
            [(2, 1), (1, 2), (1, 1)]
        );
        assert!(selected_rows(&rows, &selected, |row| row.root_id == 1).is_none());
        selected.insert((1, 42));
        assert!(selected_rows(&rows, &selected, |_| true).is_none());
        assert!(selected_rows(&rows, &HashSet::new(), |_| true).is_none());
    }

    #[test]
    fn open_with_needs_exactly_one_selected_regular_file() {
        let rows = [
            row(0, 1, "file"),
            row(1, 1, "directory"),
            row(2, 1, "sym_link"),
        ];
        let mut state = FileActions::default();
        assert!(!state.single_file(&rows[0]));
        state.select(&rows, None, 0, false, false);
        assert!(state.single_file(&rows[0]));
        assert!(!state.single_file(&row(1, 1, "file")));
        state.select(&rows, Some(0), 1, false, true);
        assert!(!state.single_file(&rows[0]));
        for i in [1, 2] {
            state.select(&rows, None, i, false, false);
            assert!(!state.single_file(&rows[i]));
        }
    }

    #[test]
    fn changed_view_selection_or_newer_request_invalidates_a_pending_action() {
        let rows = [row(1, 1, "file"), row(2, 1, "file")];
        let mut state = FileActions::default();
        state.select(&rows, None, 0, false, false);
        let started = state.path_stamp(10);
        assert_eq!(started, state.path_stamp(10));
        assert_ne!(started, state.path_stamp(11));
        state.select(&rows, Some(0), 1, false, false);
        state.select(&rows, Some(1), 0, false, false);
        assert_ne!(started, state.path_stamp(10));
        let second = state.path_stamp(10);
        state.invalidate_paths();
        assert_ne!(second, state.path_stamp(10));
        let third = state.path_stamp(10);
        state.invert(&rows);
        assert_ne!(third, state.path_stamp(10));
    }

    #[test]
    fn live_paths_refuse_missing_entries_and_type_changes_before_publication() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("Åland + 📁.txt");
        std::fs::write(&file, "test").unwrap();
        assert!(check_item(&file, false, true).is_ok());
        assert!(check_item(temp.path(), true, false).is_ok());
        assert!(check_item(temp.path(), true, true).is_err());
        std::fs::remove_file(&file).unwrap();
        assert!(check_item(&file, false, false).is_err());
        std::fs::create_dir(&file).unwrap();
        assert!(check_item(&file, false, true).is_err());
    }
}
