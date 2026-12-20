//! Resolve folder identities across tabs without broadening a lost search.
use super::{Pin, Query};
use crate::engine::Result;
use std::collections::HashMap;

pub(super) struct References {
    pub ids: Vec<i64>,
    // Keep only IDs on the UI thread. A successful leaf lookup already
    // supplies its entire up-to-date trail in a single request.
    ancestors: Vec<(i64, i64)>,
}

impl References {
    pub fn new<'a>(
        pins: impl Iterator<Item = i64>,
        queries: impl Iterator<Item = &'a Query>,
    ) -> Self {
        let mut ids = pins.collect::<Vec<_>>();
        let mut ancestors = Vec::new();
        for q in queries {
            if q.live.is_none()
                && let Some((leaf, parents)) = q.trail.split_last()
            {
                ids.push(leaf.id);
                ancestors.extend(parents.iter().map(|p| (leaf.id, p.id)));
            }
        }
        ids.sort_unstable();
        ids.dedup();
        Self { ids, ancestors }
    }

    pub fn resolve(
        &self,
        mut lookup: impl FnMut(&[i64]) -> Result<Vec<Pin>>,
    ) -> Result<HashMap<i64, Pin>> {
        let mut found = HashMap::new();
        for batch in self.ids.chunks(100) {
            found.extend(lookup(batch)?.into_iter().map(|p| (p.id, p)));
        }
        if found.len() != self.ids.len() {
            let mut candidates: Vec<_> = self
                .ancestors
                .iter()
                .filter(|(leaf, parent)| {
                    !found.contains_key(leaf) && self.ids.binary_search(parent).is_err()
                })
                .map(|&(_, parent)| parent)
                .collect();
            candidates.sort_unstable();
            candidates.dedup();
            for batch in candidates.chunks(100) {
                found.extend(lookup(batch)?.into_iter().map(|p| (p.id, p)));
            }
        }
        Ok(found)
    }
}

impl Query {
    pub(crate) fn missing_folder(&self, error: &str) -> bool {
        error == "FolderNotFound"
            && self.live.is_none()
            && !self.trail.is_empty()
            && (!self.searching() || self.scoped())
    }

    pub(super) fn repair_trail(&mut self, ids: &[i64], found: &HashMap<i64, Pin>) -> bool {
        let Some((leaf, parents)) = self.trail.split_last() else {
            return false;
        };
        if self.live.is_some() || ids.binary_search(&leaf.id).is_err() {
            return false;
        }
        if let Some(new) = found.get(&leaf.id) {
            if self.root == Some(new.root) && self.trail == new.trail {
                return false;
            }
            self.trail.clone_from(&new.trail);
            self.root = Some(new.root);
        } else {
            let parent = parents.iter().rev().find_map(|p| found.get(&p.id));
            let global_offset = (self.global_scope() && self.searching()).then_some(self.offset);
            self.fall_back_to_root(parent.map(|p| p.root).or(self.root));
            if let Some(p) = parent {
                self.trail.clone_from(&p.trail);
            }
            if let Some(offset) = global_offset {
                self.offset = offset;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Pin, Query, References};
    use crate::engine::{Folder, SearchScope};

    fn trail(ids: &[i64]) -> Vec<Folder> {
        ids.iter()
            .map(|&id| Folder {
                id,
                name: format!("folder-{id}"),
            })
            .collect()
    }

    fn nested(ids: &[i64]) -> Query {
        Query {
            root: Some(1),
            trail: trail(ids),
            offset: 500,
            ..Default::default()
        }
    }

    fn location(root: i64, ids: &[i64]) -> Pin {
        Pin {
            root,
            id: *ids.last().unwrap(),
            trail: trail(ids),
        }
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn removing_an_open_subtree_returns_to_its_surviving_parent() {
        let temp = tempfile::tempdir().unwrap();
        let engine = crate::engine::Engine {
            exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
            db: temp.path().join("index.sqlite"),
            search: Default::default(),
        };
        let root = temp.path().join("workspace");
        let parent = root.join("projects");
        let subtree = parent.join("working");
        let folder = subtree.join("draft");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(parent.join("keep.txt"), "keep").unwrap();
        std::fs::write(folder.join("missing.txt"), "gone").unwrap();
        engine.run::<serde_json::Value>("scan", [&root]).unwrap();
        let hit = engine
            .entries(&Query {
                term: "missing.txt".into(),
                ..Default::default()
            })
            .unwrap()
            .pop()
            .unwrap();
        let mut query = Query {
            root: Some(hit.root_id),
            trail: hit.trail,
            ..Default::default()
        };
        assert_eq!(query.trail.len(), 3);
        std::fs::remove_file(folder.join("missing.txt")).unwrap();
        std::fs::remove_dir(&folder).unwrap();
        std::fs::remove_dir(&subtree).unwrap();
        engine.run::<serde_json::Value>("scan", [&root]).unwrap();
        let error = engine.loaded_entries(&query, 100).err().unwrap();
        assert!(query.missing_folder(&error));
        let refs = References::new(std::iter::empty(), [&query].into_iter());
        let map = refs.resolve(|ids| engine.folder_locations(ids)).unwrap();
        assert!(query.repair_trail(&refs.ids, &map));
        assert_eq!(query.trail.len(), 1);
        assert_eq!(query.trail[0].name, "projects");
        assert_eq!(engine.entries(&query).unwrap()[0].name, "keep.txt");
        drop(engine);
        temp.close().unwrap();
    }

    #[test]
    fn shared_tabs_only_look_up_ancestors_when_a_leaf_disappears() {
        let mut current = nested(&[1, 2, 3, 4]);
        let mut parked = nested(&[1, 2, 7]);
        let mut history = nested(&[1, 2, 3, 4]);
        current.set_scope(SearchScope::Folder);
        current.set_search_term("draft ext:txt".into());
        current.offset = 200;
        history.set_category("images", false);
        let refs = References::new(
            [7, 9].into_iter(),
            [&current, &parked, &history].into_iter(),
        );
        let mut calls = vec![];
        let found = refs
            .resolve(|ids| {
                calls.push(ids.to_vec());
                Ok(match ids {
                    [4, 7, 9] => vec![location(1, &[1, 7]), location(1, &[9])],
                    [1, 2, 3] => vec![location(1, &[1]), location(1, &[8, 2])],
                    _ => panic!("unexpected lookup"),
                })
            })
            .unwrap();
        assert_eq!(calls.len(), 2);
        for q in [&mut current, &mut history] {
            assert!(q.missing_folder("FolderNotFound"));
            assert!(q.repair_trail(&refs.ids, &found));
            assert!(q.trail == trail(&[8, 2]));
            assert_eq!(q.offset, 0);
            assert!(!q.filtered());
        }
        assert!(parked.repair_trail(&refs.ids, &found));
        assert!(parked.trail == trail(&[1, 7]));
        assert_eq!(parked.offset, 500);
        assert!(!parked.repair_trail(&refs.ids, &found));
    }

    #[test]
    fn invalid_breadcrumb_does_not_change_a_global_search_or_a_live_folder() {
        let mut global = nested(&[2, 3]);
        global.set_category("images", true);
        global.offset = 400;
        assert!(!global.missing_folder("FolderNotFound"));
        let mut live = nested(&[2, 3]);
        live.live = Some("Other".into());
        assert!(!live.missing_folder("FolderNotFound"));
        let refs = References::new(std::iter::empty(), [&global, &live].into_iter());
        let found = refs.resolve(|_| Ok(vec![])).unwrap();
        assert!(!live.repair_trail(&refs.ids, &found));
        assert!(live.trail == trail(&[2, 3]));
        assert!(global.repair_trail(&refs.ids, &found));
        assert!(global.searching() && global.global_scope());
        assert_eq!(global.category, "images");
        assert_eq!(global.offset, 400);
        assert!(global.trail.is_empty());
        assert_eq!(global.root, Some(1));
    }

    #[test]
    fn successful_leaf_lookups_need_one_pass_and_failures_leave_locations_intact() {
        let mut query = nested(&[4, 6, 8]);
        let refs = References::new(1..=201, [&query].into_iter());
        let mut calls = 0;
        let found = refs
            .resolve(|ids| {
                calls += 1;
                assert!(ids.len() <= 100);
                Ok(ids.iter().map(|id| location(2, &[*id])).collect())
            })
            .unwrap();
        assert_eq!(calls, 3);
        assert!(!query.missing_folder("IndexBusy"));
        let mut unrelated = nested(&[42, 205]);
        assert!(!unrelated.repair_trail(&refs.ids, &found));
        assert!(query.repair_trail(&refs.ids, &found));
        assert_eq!(query.root, Some(2));
        assert!(query.trail == trail(&[8]));
        let refs = References::new(std::iter::empty(), [&unrelated].into_iter());
        let result = refs.resolve(|ids| match ids {
            [205] => Ok(vec![]),
            _ => Err("IndexBusy".into()),
        });
        assert_eq!(result.err().as_deref(), Some("IndexBusy"));
        assert!(unrelated.trail == trail(&[42, 205]));
    }
}
