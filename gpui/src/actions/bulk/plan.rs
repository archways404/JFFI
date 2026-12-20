use super::*;
use crate::actions::history::FolderChange;
use std::path::Path;

pub(super) const LIMIT: usize = 2000;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Mode {
    #[default]
    Number,
    Prefix,
    Suffix,
    Replace,
}

impl Mode {
    pub fn fields(self) -> (&'static str, Option<&'static str>) {
        match self {
            Self::Number => ("Base name", Some("Start at")),
            Self::Prefix => ("Text before the name", None),
            Self::Suffix => ("Text after the name", None),
            Self::Replace => ("Find text", Some("Replace with")),
        }
    }

    fn name(self, row: &Entry, offset: usize, first: &str, second: &str) -> engine::Result<String> {
        let stem = if row.kind == "file" {
            Path::new(&row.name)
                .file_stem()
                .and_then(|v| v.to_str())
                .unwrap_or(&row.name)
        } else {
            &row.name
        };
        let extension = &row.name[stem.len()..];
        let value = match self {
            Self::Number => {
                let digits = second.trim();
                if digits.len() > 9 || !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return Err("Enter a starting number with up to 9 digits.".into());
                }
                let start = digits
                    .parse::<usize>()
                    .map_err(|_| "Enter a starting number.")?;
                let width = digits.len();
                format!("{} {:0width$}", first.trim(), start + offset)
            }
            Self::Prefix => format!("{first}{stem}"),
            Self::Suffix => format!("{stem}{first}"),
            Self::Replace => stem.replace(first, second),
        };
        if value.trim().is_empty() {
            return Err(format!("“{}” would have an empty name.", row.name));
        }
        Ok(value + extension)
    }
}

#[derive(Clone, serde::Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub(in crate::actions) struct Change {
    pub entry_id: i64,
    pub old_name: String,
    pub new_name: String,
    pub is_directory: bool,
    pub size: Option<u64>,
    pub modified_ms: Option<i64>,
    pub expected: Option<String>,
    #[serde(skip)]
    pub prior: Option<String>,
}

impl Change {
    fn new(row: &Entry, new_name: String) -> Self {
        Self {
            entry_id: row.id,
            old_name: row.name.clone(),
            new_name,
            is_directory: row.kind == "directory",
            size: row.size,
            modified_ms: row.modified_ms,
            expected: None,
            prior: None,
        }
    }
}

#[derive(Clone, Debug)]
pub(in crate::actions) enum Location {
    Indexed(Key),
    #[cfg(windows)]
    Live(std::path::PathBuf),
}

impl Location {
    #[cfg(windows)]
    pub fn live_mut(&mut self) -> Option<&mut std::path::PathBuf> {
        match self {
            Self::Live(path) => Some(path),
            Self::Indexed(_) => None,
        }
    }

    pub fn indexed_mut(&mut self) -> Option<&mut Key> {
        match self {
            Self::Indexed(folder) => Some(folder),
            #[cfg(windows)]
            Self::Live(_) => None,
        }
    }

    pub fn indexed(&self) -> Option<Key> {
        match self {
            Self::Indexed(folder) => Some(*folder),
            #[cfg(windows)]
            Self::Live(_) => None,
        }
    }
}

#[derive(Clone, Debug)]
pub(in crate::actions) struct Plan {
    pub location: Location,
    pub changes: Vec<Change>,
    pub parent_change: Option<Box<FolderChange>>,
}

fn valid(name: &str) -> bool {
    #[cfg(windows)]
    {
        super::super::live::valid_name(name)
    }
    #[cfg(not(windows))]
    {
        !matches!(name, "" | "." | "..") && !name.contains(['/', '\0']) && name.len() <= 255
    }
}

impl Plan {
    pub(in crate::actions) fn single(
        query: &Query,
        row: &Entry,
        name: String,
    ) -> engine::Result<Self> {
        if !valid(&name) || !matches!(row.kind.as_str(), "directory" | "file") {
            return Err("Enter a valid file or folder name.".into());
        }
        let location = if row.root_id == 0 {
            #[cfg(windows)]
            {
                Location::Live(
                    query
                        .live
                        .clone()
                        .filter(|_| query.browsing())
                        .ok_or("Open the original folder.")?,
                )
            }
            #[cfg(not(windows))]
            return Err("Open an indexed folder to rename items.".into());
        } else {
            // Search results carry their own containing folder, possibly in a
            // different root from the folder that started the search.
            let trail = if query.searching() {
                &row.trail
            } else if query.root == Some(row.root_id) {
                &query.trail
            } else {
                return Err("The original folder changed.".into());
            };
            Location::Indexed((row.root_id, trail.last().map_or(0, |f| f.id)))
        };
        Ok(Self {
            location,
            changes: vec![Change::new(row, name)],
            parent_change: None,
        })
    }

    pub(super) fn in_folder(&self, query: &Query) -> bool {
        if query.searching() {
            return false;
        }
        match &self.location {
            Location::Indexed((root, parent)) => {
                query.root == Some(*root) && query.trail.last().map_or(0, |f| f.id) == *parent
            }
            #[cfg(windows)]
            Location::Live(dir) => query.live.as_ref() == Some(dir),
        }
    }

    pub(super) fn build(
        location: Location,
        rows: &[Entry],
        mode: Mode,
        first: &str,
        second: &str,
    ) -> engine::Result<Self> {
        if rows.is_empty() || rows.len() > LIMIT {
            return Err("Select up to 2,000 files or folders.".into());
        }
        if first.is_empty() || (mode == Mode::Number && first.trim().is_empty()) {
            return Err(format!("Enter {}.", mode.fields().0.to_lowercase()));
        }
        // Avoid allocating an arbitrarily large replacement string for each file.
        if first.len() > 1024 || second.len() > 1024 {
            return Err("The text is too long for a file name.".into());
        }
        let mut changes = Vec::new();
        let mut names = HashSet::new();
        for (i, row) in rows.iter().enumerate() {
            let new_name = mode.name(row, i, first, second)?;
            if new_name == row.name {
                continue;
            }
            if !valid(&new_name) {
                return Err(format!(
                    "“{}” would have an invalid or overly long name.",
                    row.name
                ));
            }
            let key = if cfg!(windows) {
                new_name.to_uppercase()
            } else {
                new_name.clone()
            };
            if !names.insert(key) {
                return Err(format!("More than one item would be named “{new_name}”."));
            }
            changes.push(Change::new(row, new_name));
        }
        if changes.is_empty() {
            return Err("No names would change.".into());
        }
        Ok(Self {
            location,
            changes,
            parent_change: None,
        })
    }

    // Preview receives the identities to require on apply. Apply receives the
    // post-rename identities and reverses the plan for a guarded replay.
    pub fn run(mut self, engine: &Engine, check: bool) -> engine::Result<Self> {
        let marks = match &self.location {
            Location::Indexed((root, parent)) => {
                let request = serde_json::to_vec(&self.changes).map_err(|e| e.to_string())?;
                let flag = if check { "--check" } else { "--record-undo" };
                let args = [root.to_string(), parent.to_string(), flag.into()];
                if check {
                    engine
                        .request::<Vec<String>>("rename-batch", args, Some(&request))
                        .map_err(|err| engine_message(&err))?
                } else {
                    #[derive(serde::Deserialize)]
                    struct Applied {
                        marks: Vec<String>,
                        parent: Option<Box<FolderChange>>,
                    }
                    let result = engine
                        .request::<Applied>("rename-batch", args, Some(&request))
                        .map_err(|err| engine_message(&err))?;
                    self.parent_change = result.parent;
                    result.marks
                }
            }
            #[cfg(windows)]
            Location::Live(path) => {
                super::super::live::rename_batch(engine, path, &self.changes, check)?
            }
        };
        if marks.len() != self.changes.len()
            || marks
                .iter()
                .any(|m| !matches!(m.len(), 16 | 32) || !m.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("Incomplete rename response. Refresh the folder.".into());
        }
        for (change, mark) in self.changes.iter_mut().zip(marks) {
            change.prior = change.expected.replace(mark);
            if !check {
                std::mem::swap(&mut change.old_name, &mut change.new_name);
                change.modified_ms = None;
                change.size = None;
            }
        }
        Ok(self)
    }
}

fn engine_message(error: &str) -> String {
    for (tag, message) in [
        (
            "PathAlreadyExists",
            "An item with that name already exists. Choose another name.",
        ),
        ("NameInUse", "A destination already exists in the index."),
        (
            "EntryChanged",
            "An item changed. Refresh the folder and try again.",
        ),
        ("FileNotFound", "An item is missing. Refresh the folder."),
        (
            "EntryNotFound",
            "An item left this folder. Refresh and try again.",
        ),
        (
            "IndexBusy",
            "Index busy. Wait for the scan to finish and retry.",
        ),
        (
            "ContainsIndexedRoot",
            "A selected folder contains another indexed location.",
        ),
        (
            "RenameIndexOutOfSync",
            "Rollback was incomplete. Check the files and reindex this location.",
        ),
        (
            "AccessDenied",
            "Access denied. Close open files and check folder permissions.",
        ),
        ("FileBusy", "A file is in use. Close it and retry."),
        ("LocationUnavailable", "The location is offline."),
        ("InvalidName", "One or more names are invalid."),
    ] {
        if error.contains(tag) {
            return message.into();
        }
    }
    format!(
        "Rename failed. {}",
        error.lines().last().unwrap_or("Refresh and try again.")
    )
}
