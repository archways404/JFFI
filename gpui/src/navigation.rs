mod history;
mod locations;
pub(crate) mod pins;
mod recovery;
pub(crate) mod saved;
use super::*;
pub(crate) use locations::{Labels, path_label};
use pins::{Favorite, Target};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    column_version: u8,
    #[serde(deserialize_with = "pins::read_items")]
    pub(crate) favorites: Vec<Favorite>,
    pub(crate) files: crate::dashboard::Files,
    pub(crate) split_folders: crate::panes::Destinations,
    pub gallery: bool,
    pub gallery_size: view::GallerySize,
    pub inspector: bool,
    pub columns: [Vec<Column>; 2],
    pub widths: [HashMap<Column, u16>; 2],
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
pub struct Pin {
    #[serde(rename = "rootId")]
    pub root: i64,
    pub id: i64,
    pub trail: Vec<Folder>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
pub enum Column {
    Name,
    Type,
    Size,
    Modified,
    Category,
    Extension,
    Location,
}

impl Column {
    pub const ALL: [Self; 7] = [
        Self::Name,
        Self::Type,
        Self::Modified,
        Self::Size,
        Self::Extension,
        Self::Category,
        Self::Location,
    ];
    pub fn defaults(search: bool) -> Vec<Self> {
        if search {
            vec![Self::Name, Self::Location, Self::Modified, Self::Size]
        } else {
            vec![Self::Name, Self::Size, Self::Type, Self::Modified]
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Type => "Type",
            Self::Size => "Size",
            Self::Modified => "Modified",
            Self::Extension => "Extension",
            Self::Category => "Category",
            Self::Location => "Location",
        }
    }
    pub fn sort(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Type => "type",
            Self::Size => "size",
            Self::Modified => "modified",
            Self::Extension => "extension",
            Self::Category => "category",
            Self::Location => "location",
        }
    }
    pub fn width(self) -> f32 {
        match self {
            Self::Name | Self::Location => 0.,
            Self::Modified => 150.,
            Self::Size => 90.,
            Self::Category | Self::Extension => 110.,
            Self::Type => 94.,
        }
    }
}

impl Global for Layout {}

// Replace only after a complete write. A failed save must leave the
// existing pins, labels and view preferences intact.
fn write_layout(path: &std::path::Path, layout: &Layout) -> std::io::Result<()> {
    use std::io::{ErrorKind, Write};
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().ok_or(ErrorKind::InvalidInput)?)?;
    temp.write_all(&serde_json::to_vec(layout)?)?;
    temp.persist(path)?;
    Ok(())
}

impl Layout {
    fn copy_pins(&mut self, source: &Self) -> bool {
        if self.favorites == source.favorites {
            return false;
        }
        self.favorites.clone_from(&source.favorites);
        true
    }

    pub fn shared(engine: &Engine, cx: &mut Context<Explorer>) -> Self {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::load(engine));
        }
        cx.observe_global::<Self>(|view, cx| {
            let shared = cx.global::<Self>();
            let updated = view.layout.files != shared.files;
            let destinations_changed = view.layout.split_folders != shared.split_folders;
            if destinations_changed {
                view.layout.split_folders.clone_from(&shared.split_folders);
                view.opening_split = None;
            }
            if updated {
                view.layout.files.clone_from(&shared.files);
            }
            if view.layout.copy_pins(shared) || updated || destinations_changed {
                view.validate_pin_editor();
                cx.notify();
            }
        })
        .detach();
        cx.global::<Self>().clone()
    }

    pub fn load(engine: &Engine) -> Self {
        let bytes = std::fs::read(engine.db.with_file_name("gpui-layout.json")).unwrap_or_default();
        let mut layout: Self = serde_json::from_slice(&bytes).unwrap_or_default();
        layout.read_favorites(&bytes);
        for (i, columns) in layout.columns.iter_mut().enumerate() {
            let mut seen = Vec::new();
            columns.retain(|c| {
                if seen.contains(c) || (i == 0 && *c == Column::Location) {
                    return false;
                }
                seen.push(*c);
                true
            });
            // Migrate the original order once. Widths are keyed by column
            // and remain valid even if the user resized the old layout.
            let previous_default = i == 0
                && layout.column_version == 0
                && columns.as_slice()
                    == [Column::Name, Column::Type, Column::Modified, Column::Size];
            if previous_default || !columns.contains(&Column::Name) {
                *columns = Column::defaults(i == 1);
            }
        }
        layout.column_version = 1;
        layout
    }
}

#[derive(Clone)]
pub(crate) struct Visit {
    pub query: Query,
    position: tabs::Position,
}

fn push_visit(history: &mut Vec<Visit>, visit: Visit) {
    if history.len() >= 64 {
        history.remove(0);
    }
    history.push(visit);
}

impl Explorer {
    pub(crate) fn remember_folder(&mut self) {
        self.forward.clear();
        if self.query.live.is_none() && self.query.root.is_none() {
            return;
        }
        let position = self.take_position().for_history();
        push_visit(
            &mut self.back,
            Visit {
                query: self.query.clone(),
                position,
            },
        );
    }

    pub fn save_layout(&mut self, cx: &mut Context<Self>) {
        if self.secondary {
            cx.notify();
            return;
        }
        let mut next = self.layout.clone();
        next.copy_pins(cx.global::<Layout>());
        next.files.clone_from(&cx.global::<Layout>().files);
        next.split_folders
            .clone_from(&cx.global::<Layout>().split_folders);
        self.persist_layout(next, cx);
    }

    // A pin in another pane must not persist its
    // temporary gallery, inspector or column choices as the startup layout.
    pub fn save_pins(&mut self, cx: &mut Context<Self>) {
        self.validate_pin_editor();
        let mut next = cx.global::<Layout>().clone();
        next.copy_pins(&self.layout);
        self.persist_layout(next, cx);
    }

    pub(crate) fn persist_layout(&mut self, next: Layout, cx: &mut Context<Self>) {
        let path = self.engine.db.with_file_name("gpui-layout.json");
        if let Err(e) = write_layout(&path, &next) {
            self.error = Some(format!("Couldn’t save the sidebar and layout. {e}"));
        }
        cx.set_global(next);
        cx.notify();
    }

    pub fn columns(&self) -> &[Column] {
        &self.layout.columns[self.query.searching() as usize]
    }
    pub fn toggle_column(&mut self, col: Column, cx: &mut Context<Self>) {
        if col == Column::Name {
            return;
        }
        let columns = &mut self.layout.columns[self.query.searching() as usize];
        if columns.contains(&col) {
            columns.retain(|c| *c != col);
        } else {
            columns.push(col);
        }
        self.save_layout(cx);
    }
    pub fn move_column(&mut self, src: Column, dst: Column, cx: &mut Context<Self>) {
        let columns = &mut self.layout.columns[self.query.searching() as usize];
        if let (Some(a), Some(b)) = (
            columns.iter().position(|c| *c == src),
            columns.iter().position(|c| *c == dst),
        ) {
            columns.remove(a);
            columns.insert(b, src);
            self.save_layout(cx);
        }
    }

    pub fn shortcut(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        self.toggle_favorite(Target::Local(path), cx);
    }

    fn toggle_favorite(&mut self, target: Target, cx: &mut Context<Self>) {
        if let Some(i) = self.layout.favorite_index(&target) {
            self.layout.favorites.remove(i);
            self.inform("Folder unpinned", cx);
        } else {
            self.layout.favorites.push(target.into());
            self.inform("Folder pinned", cx);
        }
        self.save_pins(cx);
    }

    pub fn entry_pinned(&self, row: &Entry) -> bool {
        if row.root_id == 0 {
            self.live_path(row)
                .is_some_and(|path| self.layout.local_pinned(&path))
        } else {
            self.is_pinned(row.root_id, row.id)
        }
    }

    pub(crate) fn folder_pinned(&self) -> Option<bool> {
        if self.query.searching() {
            return None;
        }
        if let Some(path) = self.query.live.as_ref() {
            return Some(self.layout.local_pinned(path));
        }
        Some(self.is_pinned(self.query.root?, self.query.trail.last()?.id))
    }

    pub(crate) fn toggle_current_pin(&mut self, cx: &mut Context<Self>) {
        if self.query.searching() {
            return;
        }
        if let Some(path) = self.query.live.clone() {
            self.shortcut(path, cx);
        } else if let Some(root) = self.query.root {
            self.toggle_trail(root, self.query.trail.clone(), cx);
        }
    }

    pub fn toggle_pin(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(i).filter(|r| r.kind == "directory") else {
            return;
        };
        if row.root_id == 0 {
            if let Some(path) = self.live_path(row) {
                self.shortcut(path, cx);
            }
            return;
        }
        let mut trail = if self.query.searching() {
            row.trail.clone()
        } else {
            self.query.trail.clone()
        };
        trail.push(Folder {
            id: row.id,
            name: row.name.clone(),
        });
        self.toggle_trail(row.root_id, trail, cx);
    }

    pub fn toggle_trail(&mut self, root: i64, trail: Vec<Folder>, cx: &mut Context<Self>) {
        let Some(id) = trail.last().map(|f| f.id) else {
            return;
        };
        self.toggle_favorite(Target::Indexed(Pin { root, id, trail }), cx);
    }

    pub fn is_pinned(&self, root: i64, id: i64) -> bool {
        self.layout
            .indexed_pins()
            .any(|p| p.root == root && p.id == id)
    }

    // Folder IDs survive renames and moves. Resolve saved trails together so a
    // change in another window cannot leave breadcrumbs pointing at old parents.
    pub fn reconcile(&mut self, cx: &mut Context<Self>) {
        self.location_revision += 1;
        let revision = self.location_revision;
        let valid = |id: i64| self.roots.iter().any(|r| r.root_id == id);
        self.back
            .retain(|v| v.query.live.is_some() || v.query.root.is_some_and(valid));
        self.forward
            .retain(|v| v.query.live.is_some() || v.query.root.is_some_and(valid));
        let references = recovery::References::new(
            self.layout.indexed_pins().map(|p| p.id),
            self.back
                .iter()
                .chain(&self.forward)
                .map(|v| &v.query)
                .chain(self.tabs.parked())
                .chain([&self.query]),
        );
        if references.ids.is_empty() || self.roots.is_empty() {
            return;
        }
        let engine = self.engine.clone();
        let generation = self.generation;
        let work = cx.background_spawn(async move {
            let map = references.resolve(|ids| engine.folder_locations(ids))?;
            Ok::<_, String>((map, references.ids))
        });
        cx.spawn(async move |this, cx| {
            let Ok((map, ids)) = work.await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation || this.location_revision != revision {
                    return;
                }
                let mut changed = false;
                this.layout.favorites.retain_mut(|favorite| {
                    let Target::Indexed(p) = &mut favorite.target else {
                        return true;
                    };
                    if ids.binary_search(&p.id).is_err() {
                        return true;
                    }
                    if let Some(new) = map.get(&p.id) {
                        if p != new {
                            p.clone_from(new);
                            changed = true;
                        }
                        true
                    } else {
                        changed = true;
                        false
                    }
                });
                if changed {
                    this.save_pins(cx);
                }
                let current_lost = this.query.trail.last().is_some_and(|folder| {
                    this.query.live.is_none()
                        && ids.binary_search(&folder.id).is_ok()
                        && !map.contains_key(&folder.id)
                });
                let filtered = this.query.filtered();
                let old_root = this.query.root;
                for q in this
                    .back
                    .iter_mut()
                    .chain(&mut this.forward)
                    .map(|v| &mut v.query)
                    .chain(this.tabs.parked_mut())
                    .chain([&mut this.query])
                {
                    changed |= q.repair_trail(&ids, &map);
                }
                if (current_lost || old_root != this.query.root)
                    && (!this.query.searching() || this.query.scoped())
                {
                    this.load(false, cx);
                    if filtered && !this.query.filtered() {
                        this.lost_search_scope(cx);
                    } else if current_lost {
                        this.inform("Previous folder is no longer indexed", cx);
                    }
                }
                if changed {
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Layout, Pin, Query, Visit, push_visit};

    #[test]
    fn existing_widths_follow_size_and_a_later_reorder_survives_reload() {
        use super::Column::*;
        let tmp = tempfile::tempdir().unwrap();
        let engine = crate::Engine {
            db: tmp.path().join("index.sqlite"),
            exe: Default::default(),
            search: Default::default(),
        };
        let path = tmp.path().join("gpui-layout.json");
        let original = vec![Name, Type, Modified, Size];
        let custom = vec![Name, Extension, Size, Modified];
        let mut old = Layout {
            columns: [original.clone(), vec![Location, Name]],
            ..Default::default()
        };
        old.widths[0].insert(Size, 95);
        super::write_layout(&path, &old).unwrap();
        let mut updated = Layout::load(&engine);
        assert_eq!(updated.columns[0], [Name, Size, Type, Modified]);
        assert_eq!(updated.columns[1], old.columns[1]);
        assert_eq!(updated.widths, old.widths);
        updated.columns[0] = original.clone();
        super::write_layout(&path, &updated).unwrap();
        assert_eq!(Layout::load(&engine).columns[0], original);
        old.columns[0] = custom.clone();
        super::write_layout(&path, &old).unwrap();
        assert_eq!(Layout::load(&engine).columns[0], custom);
    }

    #[test]
    fn navigation_keeps_the_latest_visits_in_order() {
        let mut history = vec![];
        for root in 1..=90 {
            push_visit(
                &mut history,
                Visit {
                    query: Query {
                        root: Some(root),
                        ..Default::default()
                    },
                    position: Default::default(),
                },
            );
        }
        assert_eq!(history.len(), 64);
        assert_eq!(history.first().unwrap().query.root, Some(27));
        assert_eq!(history.pop().unwrap().query.root, Some(90));
    }

    #[test]
    fn sharing_pins_keeps_pane_preferences_independent() {
        let mut left = Layout {
            gallery: true,
            ..Default::default()
        };
        let mut right = Layout {
            inspector: true,
            ..Default::default()
        };
        right
            .favorites
            .push(super::Target::Local("Projects".into()).into());
        right.favorites.push(
            super::Target::Indexed(Pin {
                root: 3,
                id: 8,
                trail: vec![],
            })
            .into(),
        );
        assert!(left.copy_pins(&right));
        assert!(left.gallery && !left.inspector);
        assert_eq!(left.indexed_pins().next().unwrap().id, 8);
        assert!(left.favorites == right.favorites);
        assert!(!left.copy_pins(&right));
        right.favorites.clear();
        assert!(left.copy_pins(&right));
        assert!(left.favorites.is_empty());
    }
}
