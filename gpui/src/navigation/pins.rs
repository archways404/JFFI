use super::{Layout, Pin};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Target {
    Indexed(Pin),
    Local(PathBuf),
    Search(Box<super::saved::Saved>),
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Favorite {
    pub target: Target,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<crate::view::FolderIcon>,
}

// Skip unrecognized newer pin types without losing the complete layout.
pub(super) fn read_items<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<Favorite>, D::Error> {
    Ok(Vec::<serde_json::Value>::deserialize(d)?
        .into_iter()
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect())
}

impl From<Target> for Favorite {
    fn from(target: Target) -> Self {
        Self {
            target,
            alias: None,
            icon: None,
        }
    }
}

impl Favorite {
    pub fn name(&self) -> &str {
        match &self.target {
            Target::Search(search) => search.name(),
            Target::Indexed(pin) => pin.trail.last().map_or("", |last| &last.name),
            Target::Local(path) => path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_str()
                .unwrap_or("Folder"),
        }
    }

    pub fn label(&self) -> &str {
        self.alias.as_deref().unwrap_or_else(|| self.name())
    }

    pub fn rename(&mut self, text: &str) {
        let label: String = text
            .chars()
            .filter(|ch| !ch.is_control())
            .take(80)
            .collect();
        let label = label.trim();
        self.alias = (!label.is_empty() && label != self.name()).then(|| label.to_string());
    }
}

// Rust canonical paths on Windows use the extended-length prefix. The
// engine stores ordinary drive and UNC paths. Compare only the spelling,
// keeping the original path for actual filesystem access and preserving case.
pub(crate) fn pin_path(path: &Path) -> std::borrow::Cow<'_, Path> {
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(prefix)) = path.components().next()
        && let Some(text) = path.to_str()
    {
        match prefix.kind() {
            std::path::Prefix::VerbatimDisk(_) => {
                return Path::new(&text[4..]).into();
            }
            std::path::Prefix::VerbatimUNC(..) => {
                return PathBuf::from(format!(r"\\{}", &text[8..])).into();
            }
            _ => {}
        }
    }
    path.into()
}

fn under_root(path: &Path, root: &str) -> bool {
    let root = pin_path(Path::new(root));
    if path.starts_with(&root) {
        return true;
    }
    // This is only a prefilter. The engine resolves every component and
    // returns the actual indexed identity, including on case-sensitive disks.
    #[cfg(windows)]
    if let (Some(path), Some(root)) = (path.to_str(), root.to_str()) {
        return Path::new(&path.to_lowercase()).starts_with(root.to_lowercase());
    }
    false
}

impl Target {
    // Folder identities outlive renames. Never use a stale menu/drag index
    // after another window changes the shared order.
    pub fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Search(a), Self::Search(b)) => a == b,
            (Self::Local(a), Self::Local(b)) => pin_path(a) == pin_path(b),
            (Self::Indexed(a), Self::Indexed(b)) => (a.root, a.id) == (b.root, b.id),
            _ => false,
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Legacy {
    shortcuts: Vec<PathBuf>,
    pins: Vec<Pin>,
}

impl Layout {
    pub(crate) fn local_paths(&self) -> Vec<PathBuf> {
        self.favorites
            .iter()
            .filter_map(|favorite| match &favorite.target {
                Target::Local(path) => Some(path.clone()),
                _ => None,
            })
            .collect()
    }

    // Reconnect by path once a replacement index is available. Query the
    // index only, without opening protected folders from the UI process.
    pub(crate) fn lookup_pins(
        engine: &crate::Engine,
        paths: Vec<PathBuf>,
        roots: &[crate::Location],
    ) -> Vec<(PathBuf, Pin)> {
        #[derive(Deserialize)]
        struct Match {
            #[serde(rename = "rootId")]
            root: i64,
            trail: Vec<crate::Folder>,
        }
        paths
            .into_iter()
            .filter_map(|path| {
                let lookup = pin_path(&path);
                if !roots
                    .iter()
                    .any(|r| !r.offline && !r.indexing && under_root(&lookup, &r.path))
                {
                    return None;
                }
                let Match { root, trail } = engine.run("lookup-folder", [lookup.as_ref()]).ok()?;
                if !roots
                    .iter()
                    .any(|r| r.root_id == root && !r.offline && !r.indexing)
                {
                    return None;
                }
                let id = trail.last()?.id;
                Some((path, Pin { root, id, trail }))
            })
            .collect()
    }

    pub(crate) fn reconnect_pins(&mut self, matches: Vec<(PathBuf, Pin)>) -> bool {
        let mut changed = false;
        for (path, pin) in matches {
            if let Some(index) = self.favorite_index(&Target::Local(path)) {
                let indexed = Target::Indexed(pin);
                if self.favorite_index(&indexed).is_none() {
                    self.favorites[index].target = indexed;
                } else {
                    self.favorites.remove(index);
                }
                changed = true;
            }
        }
        changed
    }

    // Pin IDs belong to a particular index. Recover their absolute paths
    // before replacing the root list so removing an index keeps the sidebar.
    pub(crate) fn preserve_removed_pins(
        &mut self,
        before: &[crate::Location],
        after: &[crate::Location],
    ) -> bool {
        let mut changed = false;
        let mut paths = std::collections::HashSet::new();
        self.favorites.retain_mut(|favorite| {
            if let Target::Indexed(pin) = &favorite.target
                && !after.iter().any(|root| root.root_id == pin.root)
                && let Some(root) = before.iter().find(|root| root.root_id == pin.root)
            {
                favorite.target = Target::Local(crate::address::full_path(&root.path, &pin.trail));
                changed = true;
            }
            match &favorite.target {
                Target::Local(path) => paths.insert(pin_path(path).into_owned()),
                _ => true,
            }
        });
        changed
    }

    pub(super) fn read_favorites(&mut self, bytes: &[u8]) {
        // Old layouts displayed local folders before indexed folders.
        if self.favorites.is_empty()
            && let Ok(old) = serde_json::from_slice::<Legacy>(bytes)
        {
            self.favorites.extend(
                old.shortcuts
                    .into_iter()
                    .map(Target::Local)
                    .chain(old.pins.into_iter().map(Target::Indexed))
                    .map(Favorite::from),
            );
        }
        let mut indexed = std::collections::HashSet::new();
        let mut local = std::collections::HashSet::new();
        let mut searches = std::collections::HashSet::new();
        self.favorites.retain_mut(|favorite| {
            if let Some(alias) = favorite.alias.take() {
                favorite.rename(&alias);
            }
            match &favorite.target {
                Target::Search(search) => search.valid() && searches.insert(search.clone()),
                Target::Local(path) => {
                    path.is_absolute() && local.insert(pin_path(path).into_owned())
                }
                Target::Indexed(pin) => {
                    pin.root > 0
                        && pin.id > 0
                        && pin.trail.last().is_some_and(|last| last.id == pin.id)
                        && indexed.insert((pin.root, pin.id))
                }
            }
        });
    }

    pub(crate) fn favorite_index(&self, target: &Target) -> Option<usize> {
        self.favorites
            .iter()
            .position(|pin| pin.target.same(target))
    }

    pub(crate) fn local_pinned(&self, path: &Path) -> bool {
        self.favorites
            .iter()
            .any(|pin| matches!(&pin.target, Target::Local(p) if pin_path(p) == pin_path(path)))
    }

    pub(crate) fn indexed_pins(&self) -> impl Iterator<Item = &Pin> {
        self.favorites.iter().filter_map(|pin| match &pin.target {
            Target::Indexed(folder) => Some(folder),
            Target::Local(_) | Target::Search(_) => None,
        })
    }

    pub(crate) fn reorder_pin(&mut self, target: &Target, to: usize) -> bool {
        let Some(from) = self.favorite_index(target) else {
            return false;
        };
        if from == to || to >= self.favorites.len() {
            return false;
        }
        let item = self.favorites.remove(from);
        self.favorites.insert(to, item);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Layout, Pin, Target};
    use crate::Folder;

    fn folder(id: i64, name: &str) -> Target {
        Target::Indexed(Pin {
            root: 1,
            id,
            trail: vec![Folder {
                id,
                name: name.into(),
            }],
        })
    }

    #[cfg(windows)]
    #[test]
    fn windows_pin_lookup_matches_extended_drive_and_unc_spellings_only() {
        use std::path::Path;
        for (verbatim, normal, root) in [
            (r"\\?\D:\Photos\Été", r"D:\Photos\Été", r"d:\PHOTOS"),
            (r"\\?\UNC\server\Art\A", r"\\server\Art\A", r"\\server\art"),
        ] {
            let path = super::pin_path(Path::new(verbatim));
            assert_eq!(path, Path::new(normal));
            assert!(super::under_root(&path, root));
            assert!(Target::Local(verbatim.into()).same(&Target::Local(normal.into())));
        }
        assert!(!super::under_root(Path::new(r"D:\Photos2\A"), r"D:\Photos"));
        assert!(!Target::Local(r"D:\Photos\A".into()).same(&Target::Local(r"D:\Photos\a".into())));
        let device = Path::new(r"\\?\Volume{test}\Photos");
        assert_eq!(super::pin_path(device), device);
    }

    #[test]
    fn removing_an_index_keeps_pinned_paths_aliases_and_icons() {
        let dir = tempfile::tempdir().unwrap();
        let roots = [crate::Location {
            root_id: 1,
            path: dir.path().to_str().unwrap().into(),
            identity: None,
            offline: false,
            indexing: false,
        }];
        let mut layout = Layout::default();
        let art = dir.path().join("Art");
        layout.favorites = vec![folder(2, "Art").into(), Target::Local(art.clone()).into()];
        layout.favorites[0].rename("My artwork");
        layout.favorites[0].icon = Some(crate::view::FolderIcon::Images);
        assert!(!layout.preserve_removed_pins(&roots, &roots));
        assert!(layout.preserve_removed_pins(&roots, &[]));
        assert_eq!(layout.favorites.len(), 1);
        assert!(layout.local_pinned(&art));
        assert_eq!(layout.favorites[0].label(), "My artwork");
        assert_eq!(
            layout.favorites[0].icon,
            Some(crate::view::FolderIcon::Images)
        );
        assert!(!layout.preserve_removed_pins(&roots, &[]));
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn a_fresh_scan_reattaches_the_pin_without_reusing_old_ids() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().canonicalize().unwrap().join("Drive");
        let art = root.join("Artwork");
        std::fs::create_dir_all(&art).unwrap();
        let engine = crate::Engine {
            exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
            db: parent.path().join("index.sqlite"),
            search: Default::default(),
        };
        let mut layout = Layout::default();
        layout.favorites.push(Target::Local(art.clone()).into());
        layout.favorites[0].rename("Design");
        let index = |layout: &mut Layout| {
            let _: serde_json::Value = engine.run("scan", [&root]).unwrap();
            let roots = engine.roots().unwrap();
            let matches = Layout::lookup_pins(&engine, layout.local_paths(), &roots);
            assert!(layout.reconnect_pins(matches));
            let pin = layout.indexed_pins().next().unwrap();
            (roots, pin.id)
        };
        let (before, id) = index(&mut layout);
        assert!(engine.run::<bool>("reset-index", ["--confirm"]).unwrap());
        assert!(layout.preserve_removed_pins(&before, &engine.roots().unwrap()));
        assert!(layout.local_pinned(&art));
        let (after, new_id) = index(&mut layout);
        assert_ne!(before[0].root_id, after[0].root_id);
        assert_ne!(id, new_id);
        assert_eq!(layout.favorites.len(), 1);
        assert_eq!(layout.favorites[0].label(), "Design");
    }

    #[test]
    fn old_pin_groups_load_in_their_display_order_and_round_trip_mixed() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("Music");
        let input = serde_json::to_vec(&serde_json::json!({
            "gallery": true,
            "shortcuts": [path, path, ""],
            "pins": [
                {"rootId":1,"id":2,"trail":[{"id":2,"name":"Art"}]},
                {"rootId":1,"id":2,"trail":[{"id":2,"name":"Stale"}]},
                {"rootId":1,"id":3,"trail":[]}
            ]
        }))
        .unwrap();
        let mut layout: Layout = serde_json::from_slice(&input).unwrap();
        layout.read_favorites(&input);
        assert!(layout.gallery);
        assert_eq!(layout.favorites.len(), 2);
        assert_eq!(layout.favorites[0].name(), "Music");
        assert_eq!(layout.favorites[1].name(), "Art");
        assert_eq!(layout.favorites[1].icon, None);
        layout.favorites[1].icon = Some(crate::view::FolderIcon::Images);
        layout.favorites[1].rename("  Artwork  ");
        assert!(layout.reorder_pin(&folder(2, "Art"), 0));
        let saved = serde_json::to_vec(&layout).unwrap();
        let mut restored: Layout = serde_json::from_slice(&saved).unwrap();
        restored.read_favorites(&saved);
        assert_eq!(restored.favorites[0].label(), "Artwork");
        assert_eq!(
            restored.favorites[0].icon,
            Some(crate::view::FolderIcon::Images)
        );
        assert!(restored.local_pinned(&path));
        assert_eq!(restored.indexed_pins().next().unwrap().id, 2);
        assert_eq!(restored.favorites[1].name(), "Music");
    }

    #[test]
    fn rename_only_changes_the_label_and_a_stale_drag_cannot_move_another_pin() {
        let mut layout = Layout::default();
        let a = folder(1, "Photos");
        let b = folder(2, "Other");
        layout.favorites = vec![a.clone().into(), b.clone().into()];
        layout.favorites[0].rename("My\npictures");
        layout.favorites[0].target = folder(1, "Summer");
        assert_eq!(layout.favorites[0].label(), "Mypictures");
        assert!(layout.reorder_pin(&a, 1));
        layout.favorites[1].rename(" ");
        assert_eq!(layout.favorites[1].label(), "Summer");
        assert!(!layout.reorder_pin(&a, 2));
        layout.favorites.remove(1);
        assert!(!layout.reorder_pin(&a, 0));
        assert!(layout.favorites[0].target.same(&b));
    }
}
