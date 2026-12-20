use super::*;
use crate::{
    address,
    navigation::Layout,
    tabs::session::{PER_PANE, RestoredPane},
};
use serde::{Deserialize, Deserializer, Serialize};
use std::path::{Path, PathBuf};

// Store paths rather than transient database IDs. Resolve on Split, so a
// rebuilt index or a folder indexed since setup uses its current identity.
#[derive(Default, Clone, PartialEq, Serialize)]
#[serde(transparent)]
pub(crate) struct Destinations(Vec<PathBuf>);

impl<'de> Deserialize<'de> for Destinations {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut result = Self::default();
        if let serde_json::Value::Array(items) = serde_json::Value::deserialize(d)? {
            for item in items {
                if let serde_json::Value::String(path) = item {
                    result.add(Path::new(&path));
                }
            }
        }
        Ok(result)
    }
}

impl Destinations {
    pub(crate) fn paths(&self) -> &[PathBuf] {
        &self.0
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn full(&self) -> bool {
        self.0.len() >= PER_PANE
    }

    pub(crate) fn add(&mut self, path: &Path) -> bool {
        let path = dunce::simplified(path);
        if self.full()
            || !address::valid_location(path)
            || path.to_str().is_none()
            || self.0.iter().any(|p| p == path)
        {
            return false;
        }
        self.0.push(path.to_owned());
        true
    }

    // Use the rendered path, not a row number that another window can change.
    pub(crate) fn edit(&mut self, path: &Path, offset: Option<isize>) {
        let Some(index) = self.0.iter().position(|p| p == path) else {
            return;
        };
        if let Some(offset) = offset {
            if let Some(next) = index
                .checked_add_signed(offset)
                .filter(|n| *n < self.0.len())
            {
                self.0.swap(index, next);
            }
        } else {
            self.0.remove(index);
        }
    }

    fn resolve(self, engine: Option<&Engine>) -> (Vec<Query>, usize) {
        let count = self.0.len();
        let mut queries = Vec::new();
        for path in self.0 {
            if let Some(query) = address::reopen_folder(path, engine)
                && !queries.iter().any(|q: &Query| {
                    q.root == query.root && q.trail == query.trail && q.live == query.live
                })
            {
                queries.push(query);
            }
        }
        let skipped = count - queries.len();
        (queries, skipped)
    }
}

impl Explorer {
    pub(crate) fn change_destinations(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Destinations),
    ) {
        let mut layout = cx.global::<Layout>().clone();
        change(&mut layout.split_folders);
        if layout.split_folders != cx.global::<Layout>().split_folders {
            self.persist_layout(layout, cx);
        }
    }

    pub(super) fn open_destinations(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let folders = self.layout.split_folders.clone();
        let engine = (!self.roots.is_empty()).then(|| self.engine.clone());
        let work = cx.background_spawn(async move { folders.resolve(engine.as_ref()) });
        self.opening_split = Some(cx.spawn_in(w, async move |this, cx| {
            let (queries, skipped) = work.await;
            let _ = this.update_in(cx, |this, w, cx| {
                this.opening_split = None;
                cx.notify();
                if this.split.is_some()
                    || this.pane_overlay()
                    || this.edit.is_some()
                    || this.section_open()
                {
                    return;
                }
                let Some(destinations) = RestoredPane::destinations(queries, this.layout.gallery)
                else {
                    return this.inform(
                        "No saved folders available. Check Settings → Split view.",
                        cx,
                    );
                };
                // Keep the source selection and keyboard focus for Copy / Move.
                this.create_split(Some(destinations), false, w, cx);
                if skipped > 0 {
                    this.inform(
                        format!(
                            "Skipped {skipped} split {} · Check Settings → Split view",
                            if skipped == 1 { "folder" } else { "folders" }
                        ),
                        cx,
                    );
                }
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::{Destinations, Layout, PER_PANE, RestoredPane};

    #[test]
    fn layout_keeps_unique_absolute_folders_in_order_and_skips_bad_items() {
        let root = std::env::temp_dir();
        let a = root.join("Images");
        let b = root.join("Archive");
        let input = serde_json::json!({"split_folders":[a, null, a, "relative", 12, root.join("../outside"), b], "gallery": true});
        let mut layout: Layout = serde_json::from_value(input).unwrap();
        assert!(layout.gallery);
        let folders = &mut layout.split_folders;
        assert_eq!(folders.paths(), &[a.clone(), b.clone()]);
        folders.edit(&a, Some(-1));
        folders.edit(&b, Some(-1));
        folders.edit(&root, None);
        let data = serde_json::to_string(folders).unwrap();
        let mut saved: Destinations = serde_json::from_str(&data).unwrap();
        assert_eq!(saved.paths(), &[b.clone(), a]);
        saved.edit(&b, None);
        assert!(saved.add(&b));
        for n in 0..PER_PANE {
            saved.add(&root.join(n.to_string()));
        }
        assert_eq!(saved.paths().len(), PER_PANE);
    }

    #[test]
    fn resolves_only_available_directories_in_preference_order() {
        let root = tempfile::tempdir().unwrap();
        let mut folders = Destinations::default();
        let good = root.path().join("Pictures");
        let file = root.path().join("not a directory");
        std::fs::create_dir(&good).unwrap();
        std::fs::write(&file, "").unwrap();
        for path in [
            root.path().join("Missing"),
            good.clone(),
            file,
            root.path().to_owned(),
        ] {
            assert!(folders.add(&path));
        }
        let (tabs, skipped) = folders.resolve(None);
        assert_eq!(skipped, 2);
        assert_eq!(tabs[0].live.as_deref(), Some(good.as_path()));
        assert_eq!(tabs[1].live.as_deref(), Some(root.path()));
        assert!(RestoredPane::destinations(vec![], false).is_none());
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn saved_destinations_follow_the_current_index_and_skip_removed_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = dunce::canonicalize(tmp.path()).unwrap();
        let engine = crate::Engine {
            exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
            db: dir.join("index.sqlite"),
            search: Default::default(),
        };
        let root = dir.join("Indexed");
        let images = root.join("Projects").join("图像");
        let local = dir.join("Local");
        std::fs::create_dir_all(&images).unwrap();
        std::fs::create_dir(&local).unwrap();
        let mut saved = Destinations::default();
        for path in [&dir.join("Missing"), &images, &local, &root] {
            assert!(saved.add(path));
        }

        let _: serde_json::Value = engine.run("scan", [&root]).unwrap();
        let id = engine.roots().unwrap()[0].root_id;
        let (tabs, skipped) = saved.clone().resolve(Some(&engine));
        assert_eq!(skipped, 1);
        assert_eq!(tabs[0].root, Some(id));
        assert_eq!(tabs[0].trail.len(), 2);
        assert_eq!(tabs[0].trail[1].name, "图像");
        assert_eq!(tabs[1].live.as_deref(), Some(local.as_path()));
        assert_eq!(tabs[2].root, Some(id));
        assert!(tabs[2].trail.is_empty());

        // A stale index row must not become the default transfer destination.
        std::fs::remove_dir(&images).unwrap();
        let (tabs, skipped) = saved.resolve(Some(&engine));
        assert_eq!(skipped, 2);
        assert_eq!(tabs[0].live.as_deref(), Some(local.as_path()));
        assert_eq!(tabs[1].root, Some(id));
    }
}
