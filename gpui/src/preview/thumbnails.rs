use super::{Explorer, Key, Picture, Preview, media, media_online};
use crate::{
    Engine, Entry, Location,
    indexed_path::{IndexedPath, checked_path},
};
use gpui::{Context, prelude::*};
use std::collections::{HashMap, HashSet, VecDeque};

const BATCH: usize = 64;
const DECODERS: usize = 3;

fn eligible(row: &Entry, large: bool, roots: &[Location]) -> bool {
    media_online(row, roots)
        || large
            && row.kind == "file"
            && row.file_type.as_deref() == Some("pdf")
            && (row.root_id == 0 || roots.iter().any(|r| r.root_id == row.root_id && !r.offline))
}

// Only resolve names for visible items. A synchronous paint can demand dozens
// of thumbnails, including a separate size for the inspector. Collect them
// before issuing a single engine request for that root.
#[derive(Default)]
struct Batch {
    keys: Vec<Key>,
    busy: bool,
}

impl Batch {
    fn request(&mut self, key: Key) -> bool {
        if self.busy
            || self.keys.len() >= BATCH
            || self.keys.first().is_some_and(|prev| prev.root != key.root)
            || self.keys.contains(&key)
        {
            return false;
        }
        self.keys.push(key);
        self.keys.len() == 1
    }
}

fn resolve(engine: &Engine, keys: &[Key]) -> Vec<Option<IndexedPath>> {
    let ids = keys.iter().map(|k| k.id).collect::<Vec<_>>();
    let Some(first) = keys.first() else {
        return vec![];
    };
    let result: crate::engine::Result<Vec<Option<IndexedPath>>> = engine.run(
        "resolve-entries",
        [
            first.root.to_string(),
            serde_json::to_string(&ids).unwrap(),
            "--thumbnails".into(),
        ],
    );
    result
        .ok()
        .filter(|v| v.len() == keys.len())
        .unwrap_or_default()
}

#[derive(Default)]
pub(super) struct Thumbnails {
    gallery_capacity: usize,
    pending: HashSet<Key>,
    cache: HashMap<Key, Option<Picture>>,
    order: VecDeque<Key>,
    batch: Batch,
    ready: HashMap<Key, IndexedPath>,
    generation: u64,
    revision: Option<String>,
}

impl Thumbnails {
    fn start_view(&mut self, generation: u64, revision: &Option<String>) {
        if self.generation == generation && &self.revision == revision {
            return;
        }
        self.generation = generation;
        self.revision.clone_from(revision);
        self.ready.clear();
        // A transient path/provider error should be retried on Refresh.
        self.cache.retain(|_, value| value.is_some());
        self.order.retain(|key| self.cache.contains_key(key));
    }

    fn store(
        &mut self,
        key: Key,
        value: Option<Picture>,
        gallery: bool,
        cx: &mut Context<Explorer>,
    ) {
        self.order.push_back(key.clone());
        self.cache.insert(key, value);
        let capacity = if gallery {
            self.gallery_capacity.max(160)
        } else {
            160
        };
        while self.order.len() > capacity
            && let Some(old) = self.order.pop_front()
        {
            if let Some(Some(image)) = self.cache.remove(&old) {
                cx.drop_image(image, None);
            }
        }
    }
}

impl Preview {
    pub(crate) fn thumbnail_counts(&self) -> (usize, usize) {
        let state = self.thumbnails.borrow();
        (state.cache.len(), state.pending.len())
    }

    pub(crate) fn set_gallery_capacity(&self, capacity: usize) {
        self.thumbnails.borrow_mut().gallery_capacity = capacity;
    }
}

impl Explorer {
    fn resolve_thumbnails(&self, cx: &mut Context<Self>) {
        let generation = self.generation;
        let revision = self.revision.clone();
        cx.spawn(async move |this, cx| {
            let Ok(Some((engine, keys))) = this.update(cx, |this, cx| {
                let batch = &mut this.preview.thumbnails.get_mut().batch;
                let keys = std::mem::take(&mut batch.keys);
                if this.generation != generation
                    || this.revision != revision
                    || !this.settings.thumbnails
                {
                    // A second paint may have joined the scheduled batch.
                    // Give the new listing a chance to submit its own keys.
                    this.repaint_background(cx);
                    return None;
                }
                batch.busy = true;
                Some((this.engine.clone(), keys))
            }) else {
                return;
            };
            let (keys, paths) = cx
                .background_spawn(async move {
                    let paths = resolve(&engine, &keys);
                    (keys, paths)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let state = this.preview.thumbnails.get_mut();
                state.batch.busy = false;
                if this.generation == generation
                    && this.revision == revision
                    && this.settings.thumbnails
                {
                    // Bound stale paths left by scrolling off a previous screen.
                    if state.ready.len() + keys.len() > BATCH * 2 {
                        state.ready.clear();
                    }
                    let mut paths = paths.into_iter();
                    for key in keys {
                        if let Some(file) = paths.next().flatten() {
                            state.ready.insert(key, file);
                        } else {
                            state.store(key, None, this.gallery, cx);
                        }
                    }
                }
                this.repaint_background(cx);
            });
        })
        .detach();
    }

    pub(super) fn cached_thumbnail(
        &self,
        i: usize,
        large: bool,
        cx: &mut Context<Self>,
    ) -> Option<Picture> {
        let row = self.rows.get(i)?;
        if !eligible(row, large, &self.roots) {
            return None;
        }
        let key = Key::new(row, large);
        let mut state = self.preview.thumbnails.borrow_mut();
        state.start_view(self.generation, &self.revision);
        if let Some(picture) = state.cache.get(&key) {
            return picture.clone();
        }
        if state.pending.len() >= DECODERS || state.pending.contains(&key) {
            return None;
        }

        // Re-check the native path in the worker immediately before decoding.
        // Entries scrolled off screen never consume a decoder slot.
        let live = self.live_path(row);
        let file = state.ready.remove(&key);
        if file.is_none() && key.root != 0 {
            if state.batch.request(key) {
                self.resolve_thumbnails(cx);
            }
            return None;
        }
        let generation = self.generation;
        state.pending.insert(key.clone());
        let task = cx.background_spawn(async move {
            let path = match file {
                Some(file) => checked_path(file).ok()?,
                None => live?,
            };
            media::thumb(path, large)
        });
        cx.spawn(async move |this, cx| {
            let picture = task.await;
            let _ = this.update(cx, |this, cx| {
                let state = this.preview.thumbnails.get_mut();
                state.pending.remove(&key);
                if this.settings.thumbnails && (generation == this.generation || picture.is_some())
                {
                    state.store(key, picture, this.gallery, cx);
                }
                this.repaint_background(cx);
            });
        })
        .detach();
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BATCH, Batch, Engine, Entry, Key, Location, Thumbnails, checked_path, eligible, resolve,
    };

    fn key(id: i64) -> Key {
        Key {
            id,
            root: 1,
            name: format!("{id}.png"),
            size: Some(10),
            modified: Some(123),
            large: false,
        }
    }

    #[test]
    fn one_worker_accepts_distinct_visible_keys_for_one_location_only() {
        let mut batch = Batch::default();
        assert!(batch.request(key(0)));
        assert!(!batch.request(key(0)));
        assert!(!batch.request(Key { root: 2, ..key(1) }));
        assert_eq!(batch.keys.len(), 1);
        for id in 1..120 {
            assert!(!batch.request(key(id)));
        }
        assert_eq!(batch.keys.len(), BATCH);
        batch.busy = true;
        batch.keys.clear();
        assert!(!batch.request(key(0)));
        assert!(batch.keys.is_empty());
    }

    #[test]
    fn refresh_or_revision_retries_missing_thumbnails() {
        let mut state = Thumbnails::default();
        for (generation, revision) in [
            (1, None),
            (1, Some("fresh".into())),
            (2, Some("fresh".into())),
        ] {
            state.cache.insert(key(1), None);
            state.order.push_back(key(1));
            state.start_view(generation, &revision);
            assert!(state.cache.is_empty() && state.order.is_empty());
        }
    }

    #[test]
    fn pdf_reads_require_a_large_thumbnail_and_an_available_file() {
        let mut row: Entry = serde_json::from_value(serde_json::json!({
            "rootId": 2, "id": 12, "kind": "file", "name": "photo.pdf", "category": "documents", "fileType": "pdf"
        })).unwrap();
        let mut roots = [Location {
            root_id: 2,
            path: String::new(),
            identity: None,
            offline: false,
            indexing: false,
        }];
        assert!(!eligible(&row, false, &roots));
        assert!(eligible(&row, true, &roots));
        roots[0].offline = true;
        assert!(!eligible(&row, true, &roots));
        row.root_id = 0;
        assert!(eligible(&row, true, &roots));
        row.kind = "sym_link".into();
        assert!(!eligible(&row, true, &roots));
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn native_batch_preserves_order_and_handles_missing_entries_independently() {
        let temp = tempfile::tempdir().unwrap();
        let engine = Engine {
            exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
            db: temp.path().join("index.sqlite"),
            search: Default::default(),
        };
        let folder = temp.path().join("Gallery");
        std::fs::create_dir(&folder).unwrap();
        for i in 0..BATCH {
            std::fs::write(folder.join(format!("Photo {i}.png")), [42]).unwrap();
        }
        let _: serde_json::Value = engine.run("scan", [&folder]).unwrap();
        let root = engine.roots().unwrap()[0].root_id;
        let rows = engine
            .entries(&crate::Query {
                root: Some(root),
                ..Default::default()
            })
            .unwrap();
        let mut keys = rows
            .iter()
            .rev()
            .map(|row| Key::new(row, true))
            .collect::<Vec<_>>();
        keys[3].id = i64::MAX;
        let mut paths = resolve(&engine, &keys);
        assert_eq!(paths.len(), BATCH);
        assert!(paths[3].is_none());
        for i in [0, 4, BATCH - 1] {
            let path = checked_path(paths[i].take().unwrap()).unwrap();
            assert_eq!(path.file_name().unwrap().to_str().unwrap(), keys[i].name);
        }
    }
}
