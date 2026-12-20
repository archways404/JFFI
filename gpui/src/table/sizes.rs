use crate::{Entry, Explorer, PAGE, engine};
use gpui::{AppContext, Context};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

// Current indexes return totals on the row, including search results. Only
// keep a second copy for legacy pages read before the first writer migrates.
#[derive(Default)]
pub(crate) struct FolderSizes {
    pub(crate) values: HashMap<i64, u64>,
    legacy: bool,
    running: bool,
    task: Option<gpui::Task<()>>,
    missing: bool,
    dirty: bool,
    refresh_after: Option<Instant>,
}

impl FolderSizes {
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    fn sync(&mut self, rows: &[Entry]) {
        if !rows.iter().any(needs_total) {
            self.reset();
            return;
        }
        let mut previous = std::mem::take(&mut self.values);
        for row in rows.iter().filter(|r| needs_total(r)) {
            if let Some(size) = previous.remove(&row.id) {
                self.values.insert(row.id, size);
            }
        }
        self.missing = true;
        self.dirty = true;
    }

    fn start(&mut self, rows: &[Entry], now: Instant) -> Vec<i64> {
        let refresh = self.dirty && self.refresh_after.is_none_or(|t| t <= now);
        if self.running || !(refresh || self.missing) {
            return Vec::new();
        }
        self.missing = false;
        self.dirty &= !refresh;
        let mut ids = Vec::new();
        self.legacy = false;
        for row in rows.iter().filter(|r| needs_total(r)) {
            self.legacy = true;
            if refresh || !self.values.contains_key(&row.id) {
                ids.push(row.id);
            }
        }
        self.running = !ids.is_empty();
        ids
    }

    fn finish(
        &mut self,
        now: Instant,
        elapsed: Duration,
        result: engine::Result<HashMap<i64, u64>>,
    ) -> bool {
        self.running = false;
        // Cheap reads can run on the next sync tick. A drive-wide recursive
        // sum gets a longer rest, even when revisions arrive continuously.
        let delay = (elapsed * 20).min(Duration::from_secs(60));
        let next = now + delay;
        self.refresh_after = Some(self.refresh_after.map_or(next, |t| t.max(next)));
        let Ok(values) = result else {
            self.dirty = true;
            return false;
        };
        let mut changed = false;
        for (id, value) in values {
            changed |= self.values.insert(id, value) != Some(value);
        }
        changed
    }
}

fn needs_total(row: &Entry) -> bool {
    row.size.is_none() && row.kind == "directory"
}

impl Entry {
    pub(crate) fn display_size(&self, sizes: &HashMap<i64, u64>, searching: bool) -> Option<u64> {
        if !searching && needs_total(self) {
            sizes.get(&self.id).copied()
        } else {
            self.size
        }
    }
}

impl Explorer {
    pub(crate) fn refresh_folder_sizes(&mut self, rows_changed: bool, cx: &mut Context<Self>) {
        if self.query.searching() || self.bench.is_some() || self.query.root.is_none() {
            return;
        }
        if rows_changed {
            self.sizes.sync(&self.rows);
        } else if self.sizes.legacy {
            self.sizes.dirty = true;
        }
        self.poll_folder_sizes(cx);
    }

    pub(crate) fn folder_sizes(&mut self, cx: &mut Context<Self>) {
        if self.query.searching() || self.bench.is_some() || self.query.root.is_none() {
            return;
        }
        self.sizes.missing = true;
        self.poll_folder_sizes(cx);
    }

    pub(crate) fn poll_folder_sizes(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.query.root else { return };
        let started = Instant::now();
        let ids = self.sizes.start(&self.rows, started);
        if ids.is_empty() {
            return;
        }
        let engine = self.engine.clone();
        let generation = self.generation;
        let work = cx.background_spawn(async move {
            let mut sizes = HashMap::new();
            for batch in ids.chunks(PAGE) {
                sizes.extend(engine.folder_sizes(root, batch)?);
            }
            Ok::<_, String>(sizes)
        });
        self.sizes.task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                if this.sizes.finish(Instant::now(), started.elapsed(), result) {
                    this.actions.summary.take();
                    this.repaint_background(cx);
                }
                // A page or sync revision may have arrived during the read.
                this.poll_folder_sizes(cx);
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(id: i64) -> Entry {
        serde_json::from_value(serde_json::json!({
            "rootId": 1, "id": id, "name": id.to_string(), "category": "other", "kind": "directory"
        }))
        .unwrap()
    }

    #[test]
    fn only_different_totals_require_a_repaint() {
        let now = Instant::now();
        let mut sizes = FolderSizes::default();
        let apply = |s: &mut FolderSizes, value| {
            s.finish(now, Duration::ZERO, Ok(HashMap::from([(1, value)])))
        };
        assert!(apply(&mut sizes, 42));
        assert!(!apply(&mut sizes, 42));
        assert!(apply(&mut sizes, 0));
        assert!(!sizes.finish(now, Duration::ZERO, Err("busy".into())));
        assert_eq!(sizes.values[&1], 0);
    }

    #[test]
    fn sync_keeps_visible_totals_until_replacements_arrive() {
        let mut sizes = FolderSizes::default();
        sizes.values.extend([(1, 42), (2, 0), (3, 50)]);
        sizes.sync(&[folder(2), folder(4), folder(1)]);
        assert_eq!(sizes.values, HashMap::from([(1, 42), (2, 0)]));
    }

    #[test]
    fn navigating_during_a_drive_total_never_queues_the_new_folder_behind_it() {
        let now = Instant::now();
        let mut sizes = FolderSizes::default();
        sizes.sync(&[folder(1)]);
        assert_eq!(sizes.start(&[folder(1)], now), [1]);
        sizes.reset();
        sizes.sync(&[folder(2)]);
        assert_eq!(sizes.start(&[folder(2)], now), [2]);
    }

    #[test]
    fn slow_reads_coalesce_revisions_but_still_refresh_without_another_event() {
        let now = Instant::now();
        let rows = [folder(1)];
        let mut sizes = FolderSizes::default();
        sizes.sync(&rows);
        assert_eq!(sizes.start(&rows, now), [1]);
        for _ in 0..5 {
            sizes.sync(&rows);
            assert!(sizes.start(&rows, now).is_empty());
        }
        sizes.finish(now, Duration::from_secs(4), Ok(HashMap::from([(1, 42)])));
        sizes.sync(&rows);
        assert!(sizes.start(&rows, now + Duration::from_secs(2)).is_empty());
        assert_eq!(sizes.values[&1], 42);
        let later = now + Duration::from_secs(60);
        assert_eq!(sizes.start(&rows, later), [1]);
        sizes.finish(
            later,
            Duration::from_millis(6),
            Ok(HashMap::from([(1, 75)])),
        );
        assert_eq!(sizes.values[&1], 75);
        assert!(
            sizes
                .start(&rows, later + Duration::from_secs(2))
                .is_empty()
        );
        sizes.sync(&rows);
        assert_eq!(sizes.start(&rows, later + Duration::from_secs(2)), [1]);
    }

    #[test]
    fn indexed_sizes_replace_legacy_reads_immediately_even_during_cooldown() {
        let now = Instant::now();
        let mut sizes = FolderSizes::default();
        let mut row = folder(1);
        sizes.finish(now, Duration::from_secs(3), Ok(HashMap::from([(1, 137)])));
        row.size = Some(0);
        assert_eq!(row.display_size(&sizes.values, false), Some(0));
        row.size = Some(247);
        sizes.sync(std::slice::from_ref(&row));
        assert!(sizes.start(std::slice::from_ref(&row), now).is_empty());
        assert!(sizes.values.is_empty() && !sizes.legacy);
        assert_eq!(row.display_size(&sizes.values, true), Some(247));
    }

    #[test]
    fn new_folders_load_during_cooldown_and_failed_reads_keep_previous_sizes() {
        let now = Instant::now();
        let mut sizes = FolderSizes::default();
        sizes.finish(now, Duration::from_secs(3), Ok(HashMap::from([(1, 137)])));
        let mut sorted = folder(3);
        sorted.size = Some(42);
        let rows = [folder(1), folder(2), sorted];
        sizes.sync(&rows);
        assert_eq!(sizes.start(&rows, now), [2]);
        assert_eq!(rows[2].display_size(&sizes.values, false), Some(42));
        sizes.finish(now, Duration::from_millis(15), Err("busy".into()));
        assert_eq!(sizes.values[&1], 137);
        assert!(sizes.start(&rows, now + Duration::from_secs(2)).is_empty());
        assert_eq!(sizes.start(&rows, now + Duration::from_secs(60)), [1, 2]);
        sizes.reset();
        assert!(sizes.values.is_empty());
        assert!(!sizes.dirty);
    }
}
