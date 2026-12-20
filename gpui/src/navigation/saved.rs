//! Only explicit bookmarks are persisted. Store the words, not the parsed
//! dates, so "today" and other relative filters follow the local calendar.
use super::{Column, Layout, pins::Target};
use crate::{Engine, Explorer, Folder, Location, Query, address, engine::SearchScope, view};
use gpui::{AppContext, Context, Window};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Scope {
    All,
    Local(PathBuf),
    Indexed {
        root: i64,
        path: String,
        trail: Vec<Folder>,
        recursive: bool,
    },
}

#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Saved {
    pub scope: Scope,
    text: String,
    category: String,
    include_offline: bool,
    #[serde(default)]
    matching: crate::engine::Matching,
    sort: Option<Column>,
    descending: bool,
}

impl Saved {
    fn capture(query: &Query, roots: &[Location]) -> Option<Self> {
        if !query.filtered() {
            return None;
        }
        let scope = if query.global_scope() {
            Scope::All
        } else if let Some(path) = &query.live {
            Scope::Local(path.clone())
        } else {
            let root = query.root?;
            Scope::Indexed {
                root,
                path: roots.iter().find(|r| r.root_id == root)?.path.clone(),
                trail: query.trail.clone(),
                recursive: query.scope == SearchScope::Folder,
            }
        };
        let saved = Self {
            scope,
            text: query.term.as_str().to_owned(),
            category: query.category.to_string(),
            matching: query.matching,
            include_offline: query.searching() && query.include_offline,
            sort: query
                .sort
                .and_then(|key| Column::ALL.into_iter().find(|col| col.sort() == key)),
            descending: query.descending,
        };
        saved.valid().then_some(saved)
    }

    pub(super) fn valid(&self) -> bool {
        (!self.text.trim().is_empty() || !self.category.is_empty())
            && self.text.trim() == self.text
            && !self.text.contains(['\n', '\r', '\0'])
            && view::category_key(&self.category).is_some()
            && self.sort != Some(Column::Location)
            && match &self.scope {
                Scope::All => true,
                Scope::Local(path) => path.is_absolute(),
                Scope::Indexed {
                    root, path, trail, ..
                } => {
                    *root > 0
                        && Path::new(path).is_absolute()
                        && trail.iter().all(|f| {
                            f.id > 0 && Path::new(&f.name).file_name() == Some(f.name.as_ref())
                        })
                }
            }
    }

    pub(super) fn name(&self) -> &str {
        if self.text.is_empty() {
            view::category_info(&self.category).0
        } else {
            &self.text
        }
    }

    // Two pins can display "Images" while one filters by file type and
    // the other searches for that literal word. Keep their menus separate.
    pub(crate) fn key(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut state = DefaultHasher::new();
        self.hash(&mut state);
        state.finish()
    }

    pub(crate) fn description(&self) -> String {
        let scope = match &self.scope {
            Scope::All => "All indexed locations".to_owned(),
            Scope::Local(path) => path.display().to_string(),
            Scope::Indexed {
                path,
                trail,
                recursive,
                ..
            } => {
                let folder = address::full_path(path, trail);
                let children = if *recursive { " and subfolders" } else { "" };
                format!("{}{children}", dunce::simplified(&folder).display())
            }
        };
        let mut parts = vec![self.name().to_owned()];
        if !self.category.is_empty() && !self.text.is_empty() {
            parts.push(view::category_info(&self.category).0.into());
        }
        parts.push(scope);
        if self.matching.fuzzy {
            parts.push("Fuzzy matching".into());
        }
        if self.matching.hide_noise {
            parts.push("Caches and dependencies hidden".into());
        }
        if self.include_offline {
            parts.push("Includes offline drives".into());
        }
        if let Some(sort) = self.sort {
            parts.push(format!(
                "{} {}",
                sort.label(),
                if self.descending { "↓" } else { "↑" }
            ));
        }
        parts.join(" · ")
    }

    pub(crate) fn active(&self, query: &Query, roots: &[Location]) -> bool {
        query.filtered()
            && self.text == query.term.as_str()
            && self.category == query.category
            && self.sort.map(Column::sort) == query.sort
            && self.descending == query.descending
            && self.matching == query.matching
            && self.include_offline == (query.searching() && query.include_offline)
            && match &self.scope {
                Scope::All => query.global_scope(),
                Scope::Local(path) => query.browsing() && query.live.as_ref() == Some(path),
                Scope::Indexed {
                    path,
                    trail,
                    recursive,
                    ..
                } => {
                    !query.global_scope()
                        && query.live.is_none()
                        && *recursive == (query.scope == SearchScope::Folder)
                        && roots
                            .iter()
                            .any(|r| Some(r.root_id) == query.root && &r.path == path)
                        && same_names(trail, &query.trail)
                }
            }
    }

    fn restore(&self, current: &Query, roots: &[Location]) -> Result<Query, &'static str> {
        if !self.valid() {
            return Err("Invalid pinned search");
        }
        let mut query = Query {
            term: self.text.as_str().into(),
            category: view::category_key(&self.category).ok_or("Unknown file type")?,
            sort: self.sort.map(Column::sort),
            descending: self.descending,
            include_offline: self.include_offline,
            matching: self.matching,
            ..Default::default()
        };
        match &self.scope {
            Scope::All => {
                let first = roots
                    .first()
                    .ok_or("No indexed locations available for this search")?;
                // Esc returns to the underlying folder in this pane.
                if current.available(roots) {
                    query.root = current.root;
                    query.live.clone_from(&current.live);
                    query.trail.clone_from(&current.trail);
                } else {
                    query.root = Some(first.root_id);
                }
                query.scope = SearchScope::All;
            }
            Scope::Local(path) => {
                query.live = Some(path.clone());
                query.scope = SearchScope::Direct;
            }
            Scope::Indexed {
                path,
                trail,
                recursive,
                ..
            } => {
                let location = roots
                    .iter()
                    .find(|r| &r.path == path)
                    .ok_or("The location for this search is no longer indexed")?;
                query.root = Some(location.root_id);
                query.trail.clone_from(trail);
                query.scope = if *recursive {
                    SearchScope::Folder
                } else {
                    SearchScope::Direct
                };
            }
        }
        Ok(query)
    }
}

fn same_names(a: &[Folder], b: &[Folder]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.name == b.name)
}

// A full rescan or a removed root can reuse an entry ID. Validate the
// complete path before restoring a scoped query, including offline indexes.
fn check_folder(engine: &Engine, mut query: Query, root: &str) -> Result<Query, &'static str> {
    let Some(folder) = query.trail.last() else {
        return Ok(query);
    };
    let pins: Vec<super::Pin> = engine
        .run("folder-locations", [format!("[{}]", folder.id)])
        .map_err(|_| "Couldn’t check the folder for this search")?;
    if let Some(pin) = pins.first()
        && Some(pin.root) == query.root
        && same_names(&pin.trail, &query.trail)
    {
        query.trail.clone_from(&pin.trail);
        return Ok(query);
    }
    let path = address::full_path(root, &query.trail);
    let current = address::reopen_folder(path, Some(engine))
        .filter(|q| q.root == query.root && same_names(&q.trail, &query.trail))
        .ok_or("The folder for this search is unavailable or has moved")?;
    query.trail = current.trail;
    Ok(query)
}

impl Layout {
    pub(crate) fn pinned_search(&self, query: &Query, roots: &[Location]) -> Option<usize> {
        if !query.filtered() {
            return None;
        }
        self.favorites.iter().position(
            |pin| matches!(&pin.target, Target::Search(saved) if saved.active(query, roots)),
        )
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Open {
    Here,
    Tab,
    Window,
    NewPane,
}

impl Explorer {
    pub(crate) fn toggle_search_pin(&mut self, cx: &mut Context<Self>) {
        if let Some(i) = self.layout.pinned_search(&self.query, &self.roots) {
            self.layout.favorites.remove(i);
            self.inform("Search unpinned", cx);
        } else if let Some(saved) = Saved::capture(&self.query, &self.roots) {
            self.layout
                .favorites
                .push(Target::Search(Box::new(saved)).into());
            self.inform("Search pinned", cx);
        } else {
            return self.inform("Enter a search or apply a filter first", cx);
        }
        self.save_pins(cx);
    }

    pub(crate) fn open_search_pin(
        &mut self,
        saved: &Saved,
        open: Open,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.edit.is_some() || self.renaming_many() || self.preview_open() {
            return;
        }
        self.opening_search = None;
        let query = match saved.restore(&self.query, &self.roots) {
            Ok(q) => q,
            Err(error) => return self.inform(error, cx),
        };
        if let Scope::Indexed { path, trail, .. } = &saved.scope
            && !trail.is_empty()
        {
            let engine = self.engine.clone();
            let root = path.clone();
            let generation = self.generation;
            let target = Target::Search(Box::new(saved.clone()));
            self.opening_search = Some(cx.spawn_in(w, async move |this, cx| {
                let result = cx
                    .background_spawn(async move { check_folder(&engine, query, &root) })
                    .await;
                let _ = this.update_in(cx, |pane, w, cx| {
                    if pane.generation != generation
                        || pane.layout.favorite_index(&target).is_none()
                    {
                        return;
                    }
                    match result {
                        Ok(query) => pane.show_search_pin(query, open, w, cx),
                        Err(error) => pane.inform(error, cx),
                    }
                });
            }));
        } else {
            self.show_search_pin(query, open, w, cx);
        }
    }

    fn show_search_pin(
        &mut self,
        query: Query,
        open: Open,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.edit.is_some() || self.renaming_many() || self.preview_open() {
            return;
        }
        match open {
            Open::Tab => self.open_query_tab(query, w, cx),
            Open::Window => self.open_query_window(query, cx),
            Open::NewPane => {
                if self.secondary || self.split.is_some() {
                    return;
                }
                self.leave_settings(cx);
                self.create_split(None, true, w, cx);
                if let Some(other) = self.split.clone() {
                    other.update(cx, |pane, cx| {
                        pane.show_search_pin(query, Open::Here, w, cx);
                    });
                }
            }
            Open::Here => {
                self.leave_settings(cx);
                self.remember_folder();
                self.query = query;
                self.search.update(cx, |input, cx| {
                    input.set_value(self.query.term.as_str().to_owned(), w, cx)
                });
                self.focus.focus(w, cx);
                self.load(false, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests;
