//! Opt-in folder tabs for the last window. The session file itself is the
//! preference so disabling it removes saved paths in one operation.
use super::{Explorer, Tab, Tabs};
use crate::{
    Engine, Folder, Location, Query,
    navigation::{Column, Pin},
};
use gpui::{App, Context, Global, Window};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

pub(crate) const PER_PANE: usize = 32;
const MAX_BYTES: usize = 512 * 1024;
const VERSION: u8 = 1;

struct Remember(bool);
impl Global for Remember {}

#[derive(Serialize, Deserialize)]
struct Workspace {
    version: u8,
    left: SavedPane,
    right: Option<SavedPane>,
    right_active: bool,
    ratio: f32,
}

#[derive(Default, Serialize, Deserialize)]
struct SavedPane {
    active: usize,
    tabs: Vec<SavedTab>,
}

// Keep a whitelist of durable fields. Search terms, selection, file names
// from previews, history and operations never enter the session file.
#[derive(Serialize, Deserialize)]
struct SavedTab {
    location: Place,
    gallery: bool,
    sort: Option<Column>,
    descending: bool,
}

#[derive(Serialize, Deserialize)]
enum Place {
    Indexed {
        root: i64,
        path: String,
        trail: Vec<Folder>,
    },
    Local(PathBuf),
}

pub(crate) struct RestoredPane {
    tabs: Vec<Tab>,
    active: usize,
}

pub(crate) struct Restored {
    first: RestoredPane,
    second: Option<RestoredPane>,
    right_active: bool,
    ratio: f32,
    skipped: bool,
}

fn session_path(engine: &Engine) -> PathBuf {
    engine.db.with_file_name("gpui-session.json")
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            version: VERSION,
            left: SavedPane::default(),
            right: None,
            right_active: false,
            ratio: 0.5,
        }
    }
}

fn write(path: &Path, workspace: &Workspace) -> io::Result<()> {
    let bytes = serde_json::to_vec(workspace)?;
    if bytes.len() > MAX_BYTES {
        return Err(io::Error::other("Too many long folder paths"));
    }
    let mut temp =
        tempfile::NamedTempFile::new_in(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    temp.write_all(&bytes)?;
    temp.persist(path)?;
    Ok(())
}

fn read(path: &Path) -> io::Result<Workspace> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() > MAX_BYTES as u64 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![];
    fs::File::open(path)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let workspace: Workspace = serde_json::from_slice(&bytes)?;
    if workspace.version != VERSION
        || workspace.left.tabs.len() > PER_PANE
        || workspace
            .right
            .as_ref()
            .is_some_and(|p| p.tabs.len() > PER_PANE)
        || !workspace.ratio.is_finite()
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(workspace)
}

fn local_path(path: &Path) -> bool {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return false;
        };
        if !matches!(prefix.kind(), Prefix::Disk(_)) {
            return false;
        }
    }
    #[cfg(target_os = "macos")]
    if path.starts_with("/Volumes") || path.starts_with("/Network") || path.starts_with("/net") {
        return false;
    }
    true
}

// Called only on a background worker. Avoid reopening network shares or
// following links and cloud recall points as a side effect of startup.
fn accessible(path: &Path) -> bool {
    if !local_path(path) {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        use windows::{Win32::Storage::FileSystem::GetDriveTypeW, core::PCWSTR};
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return false;
        };
        let Prefix::Disk(drive) = prefix.kind() else {
            return false;
        };
        let root = [drive as u16, 58, 92, 0];
        // The buffer is a NUL-terminated drive root, live for the duration of this call.
        if !matches!(unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) }, 2 | 3 | 6) {
            return false;
        }
    }
    let mut dir = PathBuf::new();
    for part in path.components() {
        dir.push(part);
        if !matches!(part, std::path::Component::Normal(_)) {
            continue;
        }
        let Ok(meta) = dir.symlink_metadata() else {
            return false;
        };
        if !meta.is_dir() {
            return false;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            use windows::Win32::Storage::FileSystem::*;
            if meta.file_attributes()
                & (FILE_ATTRIBUTE_REPARSE_POINT.0
                    | FILE_ATTRIBUTE_OFFLINE.0
                    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0
                    | FILE_ATTRIBUTE_RECALL_ON_OPEN.0)
                != 0
            {
                return false;
            }
        }
    }
    true
}

#[derive(Default)]
struct Folders {
    indexed: HashMap<i64, Pin>,
    local: HashMap<PathBuf, Option<Query>>,
}

impl SavedTab {
    fn capture(query: &Query, gallery: bool, roots: &[Location]) -> Option<Self> {
        let location = if let Some(path) = &query.live {
            let path = dunce::simplified(path);
            if !local_path(path) || path.to_str().is_none() {
                return None;
            }
            Place::Local(path.to_owned())
        } else {
            let root = roots.iter().find(|r| Some(r.root_id) == query.root)?;
            Place::Indexed {
                root: root.root_id,
                path: root.path.clone(),
                trail: query.trail.clone(),
            }
        };
        let sort = Column::ALL
            .into_iter()
            .find(|c| *c != Column::Location && Some(c.sort()) == query.sort);
        Some(Self {
            location,
            gallery,
            sort,
            descending: query.descending,
        })
    }

    fn restore(self, roots: &[Location], folders: &Folders) -> Option<Tab> {
        let mut query = Query::default();
        match self.location {
            Place::Indexed { root, path, trail } => {
                if !roots.iter().any(|r| r.root_id == root && r.path == path) {
                    return None;
                }
                if let Some(leaf) = trail.last() {
                    let actual = folders.indexed.get(&leaf.id)?;
                    if actual.root != root || actual.trail != trail {
                        return None;
                    }
                }
                query.root = Some(root);
                query.trail = trail;
            }
            Place::Local(path) => query = folders.local.get(&path)?.clone()?,
        }
        query.sort = self
            .sort
            .filter(|c| *c != Column::Location)
            .map(Column::sort);
        query.descending = self.descending;
        Some(Tab {
            query,
            gallery: self.gallery,
            ..Tab::default()
        })
    }
}

impl SavedPane {
    fn capture(pane: &Explorer) -> Self {
        let tabs = &pane.tabs;
        let mut saved = Self::default();
        let start = tabs
            .active
            .saturating_sub(PER_PANE / 2)
            .min(tabs.count().saturating_sub(PER_PANE));
        for (i, slot) in tabs.slots.iter().enumerate().skip(start).take(PER_PANE) {
            if i == tabs.active {
                saved.active = saved.tabs.len();
            }
            let (query, gallery) = slot
                .as_ref()
                .map_or((&pane.query, pane.gallery), |tab| (&tab.query, tab.gallery));
            if let Some(tab) = SavedTab::capture(query, gallery, &pane.roots) {
                saved.tabs.push(tab);
            }
        }
        saved.active = saved.active.min(saved.tabs.len().saturating_sub(1));
        saved
    }

    fn restore(self, roots: &[Location], folders: &Folders) -> Option<RestoredPane> {
        let mut tabs = vec![];
        let mut active = 0;
        for (i, tab) in self.tabs.into_iter().enumerate() {
            if i == self.active {
                active = tabs.len();
            }
            if let Some(tab) = tab.restore(roots, folders) {
                tabs.push(tab);
            }
        }
        if tabs.is_empty() {
            return None;
        }
        Some(RestoredPane {
            active: active.min(tabs.len() - 1),
            tabs,
        })
    }
}

impl RestoredPane {
    pub(crate) fn destinations(folders: Vec<Query>, gallery: bool) -> Option<Self> {
        if folders.is_empty() {
            return None;
        }
        let tabs = folders
            .into_iter()
            .map(|query| Tab {
                query,
                gallery,
                ..Tab::default()
            })
            .collect();
        Some(Self { tabs, active: 0 })
    }

    pub(crate) fn install(self, pane: &mut Explorer) {
        let mut slots: Vec<_> = self.tabs.into_iter().map(Some).collect();
        let current = slots[self.active].take().unwrap();
        pane.seed_tab(current);
        pane.seeded = true;
        pane.tabs = Tabs {
            slots,
            active: self.active,
            ..Tabs::default()
        };
        pane.tabs.reveal(self.active);
    }
}

pub(crate) fn load(engine: &Engine, roots: &[Location]) -> io::Result<Option<Restored>> {
    let saved = read(&session_path(engine))?;
    let mut ids = Vec::new();
    let mut folders = Folders::default();
    for tab in saved
        .left
        .tabs
        .iter()
        .chain(saved.right.iter().flat_map(|p| &p.tabs))
    {
        match &tab.location {
            Place::Indexed { trail, .. } => {
                if let Some(folder) = trail.last() {
                    ids.push(folder.id);
                }
            }
            Place::Local(path) => {
                // A duplicated folder needs only one availability and membership check.
                folders.local.entry(path.clone()).or_insert_with(|| {
                    if !accessible(path) {
                        return None;
                    }
                    crate::address::reopen_folder(
                        path.clone(),
                        (!roots.is_empty()).then_some(engine),
                    )
                });
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();

    if !ids.is_empty() && !roots.is_empty() {
        let pins: Vec<Pin> = engine
            .run("folder-locations", [serde_json::to_string(&ids)?])
            .map_err(io::Error::other)?;
        folders
            .indexed
            .extend(pins.into_iter().map(|pin| (pin.id, pin)));
    }
    let expected = saved.left.tabs.len() + saved.right.as_ref().map_or(0, |p| p.tabs.len());
    let left = saved.left.restore(roots, &folders);
    let right = saved.right.and_then(|p| p.restore(roots, &folders));
    let (first, second) = match (left, right) {
        (Some(first), second) => (first, second),
        (None, Some(first)) => (first, None),
        (None, None) if expected == 0 => return Ok(None),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Saved folders are unavailable",
            ));
        }
    };
    let skipped = first.tabs.len() + second.as_ref().map_or(0, |p| p.tabs.len()) < expected;
    Ok(Some(Restored {
        first,
        second,
        right_active: saved.right_active,
        ratio: saved.ratio.clamp(0.1, 0.9),
        skipped,
    }))
}

impl Explorer {
    pub(crate) fn init_session(&self, cx: &mut Context<Self>) -> bool {
        if !cx.has_global::<Remember>() {
            cx.set_global(Remember(session_path(&self.engine).is_file()));
        }
        cx.observe_global::<Remember>(|_, cx| cx.notify()).detach();
        !self.seeded && Self::remember_tabs(cx)
    }

    pub(crate) fn remember_tabs(cx: &App) -> bool {
        cx.try_global::<Remember>().is_some_and(|r| r.0)
    }

    pub(crate) fn set_remember_tabs(&mut self, value: bool, cx: &mut Context<Self>) {
        let path = session_path(&self.engine);
        let result = if value {
            write(&path, &Workspace::default())
        } else {
            fs::remove_file(&path).or_else(|e| {
                if e.kind() == io::ErrorKind::NotFound {
                    Ok(())
                } else {
                    Err(e)
                }
            })
        };
        match result {
            Ok(()) => cx.set_global(Remember(value)),
            Err(e) => self.error = Some(format!("Couldn’t update saved tabs. {e}")),
        }
        cx.notify();
    }

    pub(crate) fn save_last_window(&mut self, cx: &mut Context<Self>) {
        if !Self::remember_tabs(cx) || self.generation == 0 || cx.windows().len() > 1 {
            return;
        }
        let path = session_path(&self.engine);
        // Another instance may have disabled restore since we launched.
        if !path.is_file() {
            return;
        }
        let workspace = Workspace {
            version: VERSION,
            left: SavedPane::capture(self),
            right: self
                .split
                .as_ref()
                .map(|other| SavedPane::capture(other.read(cx))),
            ratio: self.split_ratio,
            right_active: self.right_active,
        };
        if let Err(e) = write(&path, &workspace) {
            eprintln!("Couldn’t save folder tabs. {e}");
        }
    }

    pub(crate) fn restore_session(
        &mut self,
        result: io::Result<Option<Restored>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !Self::remember_tabs(cx)
            || self.generation != 0
            || self.in_split()
            || self.tabs.multiple()
            || self.query.filtered()
        {
            return;
        }
        let session = match result {
            Ok(Some(s)) => s,
            Ok(None) => return,
            Err(_) => return self.inform("Couldn’t restore the previous folders", cx),
        };
        session.first.install(self);
        if let Some(other) = session.second {
            self.split_ratio = session.ratio;
            self.create_split(Some(other), session.right_active, w, cx);
        }
        if session.skipped {
            self.inform("Skipped unavailable folders while restoring tabs", cx);
        }
    }
}

#[cfg(test)]
mod tests;
