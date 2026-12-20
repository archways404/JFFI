//! Live IDs include the parent path. An ancestor rename changes the IDs of
//! all children, even when the selected files themselves have not changed.
//! These hints belong to the view only. They are never used as file handles
//! or as identities for transfers or undo.
use super::{EntryKey, Position};
use crate::{Entry, actions::key};
use std::collections::{HashMap, HashSet};

#[derive(Clone)]
pub(super) struct Hint {
    previous: EntryKey,
    name: String,
    directory: bool,
    size: Option<u64>,
    modified: Option<i64>,
}

impl Hint {
    fn matches(&self, row: &Entry) -> bool {
        row.root_id == 0
            && row.kind == if self.directory { "directory" } else { "file" }
            && row.size == self.size
            && row.modified_ms == self.modified
    }
}

impl Position {
    pub(super) fn capture_live(&mut self, rows: &[Entry], cursor: Option<usize>) {
        let mut remember = |row: &Entry| {
            if row.root_id == 0 && matches!(row.kind.as_str(), "file" | "directory") {
                self.live.push(Hint {
                    previous: key(row),
                    name: row.name.clone(),
                    directory: row.kind == "directory",
                    size: row.size,
                    modified: row.modified_ms,
                });
            }
        };
        // Do not scan a large folder just to remember a single cursor.
        if self.selection.is_empty()
            || self.selection.len() == 1 && self.cursor.is_some_and(|k| self.selection.contains(&k))
        {
            if let Some(row) = cursor.and_then(|i| rows.get(i)) {
                remember(row);
            }
            return;
        }
        for row in rows {
            let id = key(row);
            if self.selection.contains(&id) || Some(id) == self.cursor || Some(id) == self.anchor {
                remember(row);
            }
        }
    }

    pub(super) fn trim_live(&mut self) {
        self.live.retain(|hint| Some(hint.previous) == self.cursor);
        self.live.shrink_to_fit();
    }

    pub(super) fn restore_live(&mut self, rows: &[Entry], keys: &HashSet<EntryKey>) {
        let mut missing: HashMap<_, _> = self
            .live
            .iter()
            .filter(|hint| !keys.contains(&hint.previous))
            .map(|hint| (hint.name.as_str(), hint))
            .collect();
        if missing.is_empty() {
            return;
        }
        for row in rows {
            if let Some(hint) = missing.remove(row.name.as_str())
                && hint.matches(row)
            {
                let current = key(row);
                if self.selection.remove(&hint.previous) {
                    self.selection.insert(current);
                }
                for slot in [&mut self.anchor, &mut self.cursor, &mut self.top] {
                    if *slot == Some(hint.previous) {
                        *slot = Some(current);
                    }
                }
            }
            if missing.is_empty() {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, Position, key};

    fn file(id: i64, name: &str) -> Entry {
        serde_json::from_value(serde_json::json!({
            "rootId":0,"id":id,"name":name,"kind":"file","category":"other","size":50,"modifiedMs":123
        })).unwrap()
    }

    #[test]
    fn an_ancestor_rename_preserves_the_cursor_range_and_selected_children() {
        let rows = [file(1, "A"), file(2, "B"), file(3, "C")];
        let mut position = Position {
            selection: [(0, 1), (0, 3)].into(),
            cursor: Some((0, 3)),
            anchor: Some((0, 1)),
            top: Some((0, 1)),
            ..Default::default()
        };
        position.capture_live(&rows, Some(2));
        let updated = [file(4, "A"), file(5, "C"), file(6, "B")];
        position.restore_live(&updated, &updated.iter().map(key).collect());
        assert_eq!(position.selection, [(0, 4), (0, 5)].into());
        assert_eq!(position.cursor, Some((0, 5)));
        assert_eq!(position.anchor, Some((0, 4)));
        assert_eq!(position.top, Some((0, 4)));
    }

    #[test]
    fn never_substitutes_a_neighbor_or_a_changed_file_or_directory() {
        let rows = [file(1, "Original")];
        let mut position = Position {
            selection: [(0, 1)].into(),
            cursor: Some((0, 1)),
            ..Default::default()
        };
        position.capture_live(&rows, Some(0));
        for candidate in [
            file(9, "Different"),
            Entry {
                size: Some(51),
                ..file(9, "Original")
            },
            Entry {
                modified_ms: Some(124),
                ..file(9, "Original")
            },
            Entry {
                kind: "directory".into(),
                ..file(9, "Original")
            },
            Entry {
                root_id: 3,
                ..file(9, "Original")
            },
        ] {
            let keys = [key(&candidate)].into();
            let mut p = position.clone();
            p.restore_live(&[candidate], &keys);
            assert!(p.selection.is_disjoint(&keys));
            assert_eq!(p.cursor, Some((0, 1)));
        }
    }
}
