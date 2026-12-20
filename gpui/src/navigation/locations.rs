use super::{Entry, Folder, HashMap, Location, Query, SharedString};
use crate::drives::Drives;
use std::path::{Path, PathBuf};

pub(crate) fn path_label(path: &str, trail: &[Folder]) -> String {
    let mut full = PathBuf::from(path);
    full.extend(trail.iter().map(|f| f.name.as_str()));
    dunce::simplified(&full).to_string_lossy().into_owned()
}

fn join(first: &str, trail: &[Folder]) -> String {
    let mut text = first.to_owned();
    for folder in trail {
        if !text.is_empty() {
            text.push_str("  ›  ");
        }
        text.push_str(&folder.name);
    }
    text
}

// Build these only when roots or mounts change. The virtualized file view can
// render the same location hundreds of times during a single scroll gesture.
#[derive(Default)]
pub(crate) struct Labels {
    roots: HashMap<i64, SharedString>,
    rendered: std::cell::RefCell<Rendered>,
}

#[derive(Default)]
struct Rendered {
    generation: u64,
    width: i32,
    paths: HashMap<(i64, Option<i64>), SharedString>,
}

// Keep complete components on either side of a collapsed path. A very
// long leaf can still use the normal middle ellipsis, plus the full tooltip.
fn shorten(
    full: SharedString,
    root: &str,
    trail: &[Folder],
    fits: impl Fn(&SharedString) -> bool,
) -> SharedString {
    let Some((leaf, ancestors)) = trail.split_last() else {
        return full;
    };
    if fits(&full) || root.is_empty() && ancestors.is_empty() {
        return full;
    }
    if !root.is_empty() {
        let collapsed: SharedString = if ancestors.is_empty() {
            format!("{root} › {}", leaf.name)
        } else {
            format!("{root} › … › {}", leaf.name)
        }
        .into();
        if fits(&collapsed) {
            return collapsed;
        }
    }
    if let Some(parent) = ancestors.last() {
        let tail: SharedString = format!("… › {} › {}", parent.name, leaf.name).into();
        if fits(&tail) {
            return tail;
        }
    }
    let tail: SharedString = format!("… › {}", leaf.name).into();
    if fits(&tail) {
        tail
    } else {
        leaf.name.clone().into()
    }
}

impl Labels {
    pub(crate) fn new(roots: &[Location], drives: &Drives) -> Self {
        let mut counts = HashMap::new();
        for r in roots {
            let name = drives.path_name(dunce::simplified(Path::new(&r.path)));
            *counts.entry(name.to_lowercase()).or_insert(0_usize) += 1;
        }
        Self {
            roots: roots
                .iter()
                .map(|r| {
                    let name = drives.path_name(dunce::simplified(Path::new(&r.path)));
                    let label = if counts[&name.to_lowercase()] == 1 || r.path == "/" {
                        name.into_owned()
                    } else {
                        path_label(&r.path, &[])
                    };
                    (r.root_id, label.into())
                })
                .collect(),
            rendered: Default::default(),
        }
    }

    pub(crate) fn trail(&self, root: i64, folders: &[Folder]) -> SharedString {
        let Some(label) = self.roots.get(&root) else {
            return "Location unavailable".into();
        };
        if folders.is_empty() {
            return label.clone();
        }
        join(label, folders).into()
    }

    pub(crate) fn result_in(
        &self,
        query: &Query,
        entry: &Entry,
        generation: u64,
        width: f32,
        fits: impl Fn(&SharedString) -> bool,
    ) -> SharedString {
        let mut cache = self.rendered.borrow_mut();
        let width = width.floor() as i32;
        if cache.generation != generation || cache.width != width {
            cache.paths.clear();
            cache.generation = generation;
            cache.width = width;
        }
        let key = (entry.root_id, entry.trail.last().map(|f| f.id));
        if let Some(label) = cache.paths.get(&key) {
            return label.clone();
        }
        if cache.paths.len() >= 512 {
            cache.paths.clear();
        }
        let label = self.result(query, entry, fits);
        cache.paths.insert(key, label.clone());
        label
    }

    fn result(
        &self,
        query: &Query,
        entry: &Entry,
        fits: impl Fn(&SharedString) -> bool,
    ) -> SharedString {
        if query.root == Some(entry.root_id)
            && query.scoped()
            && let Some(relative) = entry.trail.strip_prefix(query.trail.as_slice())
        {
            return if relative.is_empty() {
                "This folder".into()
            } else {
                shorten(join("", relative).into(), "", relative, fits)
            };
        }
        let Some(root) = self.roots.get(&entry.root_id) else {
            return "Location unavailable".into();
        };
        shorten(
            self.trail(entry.root_id, &entry.trail),
            root,
            &entry.trail,
            fits,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, Folder, Labels, Location, Query, path_label};
    use crate::engine::SearchScope;

    fn root(root_id: i64, path: &str) -> Location {
        Location {
            root_id,
            path: path.into(),
            identity: None,
            indexing: false,
            offline: true,
        }
    }

    fn folder(id: i64, name: &str) -> Folder {
        Folder {
            id,
            name: name.into(),
        }
    }

    #[test]
    fn short_trails_hide_ancestors_but_full_labels_keep_them() {
        let path = "/data/archive/Photos";
        let trail = [folder(1, "Åre"), folder(7, "Summer")];
        let labels = Labels::new(&[root(1, path), root(2, "/")], &Default::default());
        assert_eq!(labels.trail(1, &trail), "Photos  ›  Åre  ›  Summer");
        assert_eq!(labels.trail(1, &[]), "Photos");
        assert_eq!(labels.trail(2, &[]), "/");
        assert_eq!(
            std::path::Path::new(&path_label(path, &trail)),
            std::path::Path::new("/data/archive/Photos/Åre/Summer")
        );
    }

    #[test]
    fn disambiguates_locations_on_different_volumes() {
        let labels = Labels::new(
            &[root(1, "/one/Photos"), root(2, "/two/photos")],
            &Default::default(),
        );
        assert_eq!(labels.trail(1, &[]), "/one/Photos");
        assert_eq!(labels.trail(2, &[]), "/two/photos");
        assert_eq!(labels.trail(3, &[]), "Location unavailable");
    }

    #[test]
    fn only_a_matching_scoped_trail_can_be_relative() {
        let labels = Labels::new(
            &[root(1, "/one/Photos"), root(2, "/two/Albums")],
            &Default::default(),
        );
        let mut query = Query {
            root: Some(1),
            trail: vec![folder(7, "Summer")],
            scope: SearchScope::Folder,
            term: "jpg".into(),
            ..Default::default()
        };
        let mut row: Entry = serde_json::from_value(serde_json::json!({
            "rootId": 1, "id": 55, "kind": "file", "name": "a.jpg", "category": "images"
        }))
        .unwrap();
        row.trail = query.trail.clone();
        assert_eq!(labels.result(&query, &row, |_| true), "This folder");
        row.trail.push(folder(13, "Weekend"));
        assert_eq!(labels.result(&query, &row, |_| true), "Weekend");
        row.root_id = 2;
        assert_eq!(
            labels.result(&query, &row, |_| true),
            "Albums  ›  Summer  ›  Weekend"
        );
        row.root_id = 1;
        query.trail[0].id = 4;
        assert_eq!(
            labels.result(&query, &row, |_| true),
            "Photos  ›  Summer  ›  Weekend"
        );
        query.trail[0].id = 7;
        query.scope = SearchScope::All;
        assert_eq!(
            labels.result(&query, &row, |_| true),
            "Photos  ›  Summer  ›  Weekend"
        );
    }
    #[test]
    fn short_locations_prioritize_the_whole_leaf_and_keep_the_root_when_it_fits() {
        let labels = Labels::new(&[root(1, "/data/Workspace")], &Default::default());
        let query = Query::default();
        let mut row: Entry = serde_json::from_value(serde_json::json!({
            "rootId": 1, "id": 55, "kind": "file", "name": "a.jpg", "category": "images"
        }))
        .unwrap();
        row.trail = vec![folder(1, "Long directory name"), folder(2, "Projects")];
        let at = |room| labels.result(&query, &row, |s| s.chars().count() <= room);
        assert_eq!(at(80), "Workspace  ›  Long directory name  ›  Projects");
        assert_eq!(at(24), "Workspace › … › Projects");
        assert_eq!(at(14), "… › Projects");
        assert_eq!(at(4), "Projects");
        let text = labels.result_in(&query, &row, 3, 200., |_| true);
        row.id += 1;
        assert_eq!(
            labels.result_in(&query, &row, 3, 200., |_| panic!("same folder")),
            text
        );
        assert_eq!(
            labels.result_in(&query, &row, 3, 110., |_| false),
            "Projects"
        );
        row.trail[1].name = "Edited".into();
        assert_eq!(labels.result_in(&query, &row, 4, 110., |_| false), "Edited");
        row.trail = vec![folder(7, "東 京")];
        assert_eq!(
            labels.result(&query, &row, |s| s.chars().count() <= 15),
            "Workspace › 東 京"
        );
    }
}
