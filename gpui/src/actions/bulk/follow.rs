//! Follow successful renames across panes without retargeting queued jobs.
//! The engine returns the inverse plan, so new_name is the name just replaced.
use super::{Location, Plan};
use crate::{Explorer, Folder, Query, navigation::pins::Target};
use gpui::{AppContext, Context, Entity, EntityId, EventEmitter, Global};
use std::{collections::HashMap, path::PathBuf};

struct Events;
impl EventEmitter<Renamed> for Events {}
struct Shared(Entity<Events>);
impl Global for Shared {}

struct Renamed {
    source: EntityId,
    database: PathBuf,
    items: Changes,
}

enum Changes {
    Indexed {
        root: i64,
        parent: i64,
        folders: HashMap<i64, String>,
    },
    #[cfg(windows)]
    Live {
        parent: PathBuf,
        folders: HashMap<String, String>,
    },
}

impl Changes {
    fn new(reverse: &Plan) -> Self {
        let folders = reverse.changes.iter().filter(|item| item.is_directory);
        match &reverse.location {
            Location::Indexed((root, parent)) => Self::Indexed {
                root: *root,
                parent: *parent,
                folders: folders
                    .map(|item| (item.entry_id, item.old_name.clone()))
                    .collect(),
            },
            #[cfg(windows)]
            Location::Live(parent) => Self::Live {
                parent: parent.clone(),
                folders: folders
                    .map(|item| (item.new_name.clone(), item.old_name.clone()))
                    .collect(),
            },
        }
    }

    fn trail(&self, root: i64, trail: &mut [Folder]) -> bool {
        let folders = match self {
            Self::Indexed {
                root: changed,
                folders,
                ..
            } if root == *changed => folders,
            _ => return false,
        };
        if let Some((folder, name)) = trail
            .iter_mut()
            .find_map(|f| folders.get(&f.id).map(|name| (f, name)))
            && folder.name != *name
        {
            folder.name.clone_from(name);
            return true;
        }
        false
    }

    #[cfg(windows)]
    fn path(&self, path: &mut PathBuf) -> bool {
        let Self::Live { parent, folders } = self else {
            return false;
        };
        let Ok(tail) = dunce::simplified(path).strip_prefix(dunce::simplified(parent)) else {
            return false;
        };
        let mut parts = tail.components();
        let Some(name) = parts.next().and_then(|c| c.as_os_str().to_str()) else {
            return false;
        };
        let Some(replacement) = folders.get(name) else {
            return false;
        };
        // Match a whole directory component and replace it once, including
        // during case-only renames and simultaneous sibling renames.
        let mut next = parent.join(replacement);
        if !parts.as_path().as_os_str().is_empty() {
            next.push(parts.as_path());
        }
        *path = next;
        true
    }

    fn follow(&self, query: &mut Query) -> bool {
        #[cfg(windows)]
        if let Some(path) = &mut query.live {
            return self.path(path);
        }
        query
            .root
            .is_some_and(|root| self.trail(root, &mut query.trail))
    }

    fn affects_listing(&self, query: &Query) -> bool {
        match self {
            Self::Indexed { root, parent, .. } => {
                if query.searching() {
                    query.global_scope() || query.root == Some(*root)
                } else {
                    query.root == Some(*root) && query.trail.last().map_or(0, |f| f.id) == *parent
                }
            }
            #[cfg(windows)]
            Self::Live { parent, .. } => {
                query.browsing()
                    && query
                        .live
                        .as_deref()
                        .is_some_and(|path| dunce::simplified(path) == dunce::simplified(parent))
            }
        }
    }
}

impl Explorer {
    pub(crate) fn watch_renames(&mut self, cx: &mut Context<Self>) {
        if !cx.has_global::<Shared>() {
            let events = cx.new(|_| Events);
            cx.set_global(Shared(events));
        }
        let events = cx.global::<Shared>().0.clone();
        cx.subscribe(&events, |this, _, event: &Renamed, cx| {
            if event.source == cx.entity_id() || this.engine.db != event.database {
                return;
            }
            let changed = this.follow_rename(&event.items, cx);
            if changed || event.items.affects_listing(&this.query) {
                this.refresh_after_rename(cx);
            }
        })
        .detach();
    }

    pub(super) fn publish_rename(&mut self, reverse: &Plan, cx: &mut Context<Self>) -> bool {
        let items = Changes::new(reverse);
        // File shortcuts store actual paths, including the parent directories.
        // Match the exact parent of the operation, even from a search result.
        let parent = match &reverse.location {
            Location::Indexed((root, parent)) => self
                .roots
                .iter()
                .find(|r| r.root_id == *root)
                .and_then(|location| {
                    let trail = if reverse.in_folder(&self.query) {
                        &self.query.trail
                    } else if self.query.searching() {
                        &self
                            .rows
                            .iter()
                            .find(|row| {
                                row.root_id == *root
                                    && row.trail.last().map_or(0, |f| f.id) == *parent
                            })?
                            .trail
                    } else {
                        return None;
                    };
                    Some(crate::address::full_path(&location.path, trail))
                }),
            #[cfg(windows)]
            Location::Live(path) => Some(path.clone()),
        };
        if let Some(parent) = parent {
            let names = reverse
                .changes
                .iter()
                .map(|change| (change.new_name.as_str(), change.old_name.as_str()))
                .collect();
            self.edit_files(cx, |files| files.rename(&parent, &names));
        }
        // Only the source persists pins. Layout already propagates them to
        // the other windows without changing their local view preferences.
        let mut changed = false;
        for favorite in &mut self.layout.favorites {
            changed |= match &mut favorite.target {
                Target::Indexed(pin) => items.trail(pin.root, &mut pin.trail),
                Target::Search(search) => {
                    use crate::navigation::saved::Scope;
                    match &mut search.scope {
                        Scope::Indexed {
                            root, path, trail, ..
                        } if self
                            .roots
                            .iter()
                            .any(|r| r.root_id == *root && r.path == *path) =>
                        {
                            items.trail(*root, trail)
                        }
                        #[cfg(windows)]
                        Scope::Local(path) => items.path(path),
                        _ => false,
                    }
                }
                #[cfg(windows)]
                Target::Local(path) => items.path(path),
                #[cfg(not(windows))]
                Target::Local(_) => false,
            };
        }
        if changed {
            self.save_pins(cx);
        }
        let refresh = self.follow_rename(&items, cx) || items.affects_listing(&self.query);
        let event = Renamed {
            database: self.engine.db.clone(),
            source: cx.entity_id(),
            items,
        };
        cx.global::<Shared>()
            .0
            .clone()
            .update(cx, |_, cx| cx.emit(event));
        refresh
    }

    fn follow_rename(&mut self, items: &Changes, cx: &mut Context<Self>) -> bool {
        // Old folder-locations responses must not overwrite the new trails.
        self.location_revision += 1;
        let mut changed = false;
        for query in self
            .back
            .iter_mut()
            .chain(&mut self.forward)
            .map(|v| &mut v.query)
            .chain(self.tabs.parked_mut())
        {
            changed |= items.follow(query);
        }
        #[cfg(windows)]
        for path in self.actions.history.live_folders() {
            items.path(path);
        }
        let current = items.follow(&mut self.query);
        if current {
            self.caption = None;
            // A live watch uses the old absolute directory for future reads.
            if self.query.browsing() && !self.loading {
                self.request = None;
            }
        }
        if current || changed {
            cx.notify();
        }
        current
    }

    fn can_refresh_after_rename(&self) -> bool {
        self.operation.is_none()
            && !self.transferring()
            && self.edit.is_none()
            && !self.renaming_many()
            && !self.preview_open()
            && !self.selecting_box()
            && self.pending_selection.is_none()
            && self.name_walk.is_none()
    }

    pub(crate) fn refresh_after_rename(&mut self, cx: &mut Context<Self>) {
        if self.can_refresh_after_rename() {
            let error = self.error.take();
            self.reload_in_place(cx);
            self.error = error;
        } else if self.rename_refresh.is_none() {
            // Do not tear down an editor, preview or in-progress transfer in
            // another pane. Switching folders cancels this one-shot refresh.
            self.rename_refresh = Some(cx.observe(&cx.entity(), |this, _, cx| {
                if this.can_refresh_after_rename() {
                    this.rename_refresh = None;
                    this.refresh_after_rename(cx);
                }
            }));
        }
    }
}

#[cfg(test)]
mod tests;
