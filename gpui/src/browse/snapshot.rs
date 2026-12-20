//! Reuse one watched directory per pane for local sorts and filter edits.
//! The rows are shared with an unfiltered view. A narrow filter only clones
//! matches. Navigation, explicit refresh and file operations bypass this path.
use super::{Engine, Entry, Listing, Query, matches, order};
use crate::watch::Directory;
use std::{path::PathBuf, sync::Arc};

const MAX_ROWS: usize = 50_000;
const MAX_BYTES: usize = 24 * 1024 * 1024;

fn fits(rows: &Vec<Entry>) -> bool {
    if rows.len() > MAX_ROWS {
        return false;
    }
    let mut bytes = rows.capacity() * size_of::<Entry>();
    for r in rows {
        // Live rows never have an indexed trail.
        bytes += r.name.capacity()
            + r.kind.capacity()
            + r.category.capacity()
            + r.file_type.as_ref().map_or(0, String::capacity)
            + r.extension.as_ref().map_or(0, String::capacity);
        if bytes > MAX_BYTES || r.trail.capacity() != 0 {
            return false;
        }
    }
    bytes <= MAX_BYTES
}

#[derive(Clone)]
pub(crate) struct Snapshot {
    path: PathBuf,
    watch: Directory,
    generation: u64,
    pub(super) rows: Arc<Vec<Entry>>,
    order: Option<(&'static str, bool)>,
}

impl Snapshot {
    fn current(&self, query: &Query) -> bool {
        query.browsing()
            && query
                .live
                .as_ref()
                .is_some_and(|p| p.as_os_str() == self.path.as_os_str())
            && self.watch.clean_generation() == Some(self.generation)
    }

    fn select(&mut self, query: &Query) -> Arc<Vec<Entry>> {
        let wanted = Some((query.sort.unwrap_or("name"), query.descending));
        if !query.filtered() {
            if self.order != wanted {
                order(Arc::make_mut(&mut self.rows).as_mut_slice(), query);
                self.order = wanted;
            }
            return self.rows.clone();
        }
        let visible = matches(query);
        // A category, extension or size filter often matches a whole
        // directory. Share it unchanged when it already has the right order.
        let first_miss = self.rows.iter().position(|row| !visible(row));
        if first_miss.is_none() && self.order == wanted {
            return self.rows.clone();
        }
        let mut rows = match first_miss {
            None => self.rows.as_ref().clone(),
            Some(index) => {
                let mut selected = self.rows[..index].to_vec();
                selected.extend(
                    self.rows[index + 1..]
                        .iter()
                        .filter(|row| visible(row))
                        .cloned(),
                );
                selected
            }
        };
        if self.order != wanted {
            order(&mut rows, query);
        }
        Arc::new(rows)
    }
}

impl Listing {
    pub(super) fn live(engine: &Engine, query: &Query, previous: Option<Snapshot>) -> Self {
        if let Some(mut snapshot) = previous.filter(|s| s.current(query)) {
            let rows = snapshot.select(query);
            // Changes can arrive while a wide filter is being sorted.
            if snapshot.current(query) {
                return Self {
                    offset: 0,
                    total: None,
                    rows: Ok(rows),
                    watch: Some(snapshot.watch.clone()),
                    snapshot: Some(snapshot),
                };
            }
        }
        let watch = query.live.as_deref().and_then(Directory::open);
        Self::refresh(engine, query, watch)
    }

    pub(crate) fn refresh(engine: &Engine, query: &Query, watch: Option<Directory>) -> Self {
        let generation = watch.as_ref().and_then(Directory::clean_generation);
        let mut snapshot = None;
        let rows = engine.directory(query).map(|mut entries| {
            if let (Some(watch), Some(generation)) = (&watch, generation)
                && fits(&entries)
                && watch.clean_generation() == Some(generation)
            {
                let mut source = Snapshot {
                    path: query.live.clone().expect("live listing"),
                    watch: watch.clone(),
                    generation,
                    rows: Arc::new(entries),
                    order: None,
                };
                let rows = source.select(query);
                snapshot = Some(source);
                rows
            } else {
                if query.filtered() {
                    entries.retain(matches(query));
                }
                order(&mut entries, query);
                Arc::new(entries)
            }
        });
        Self {
            offset: 0,
            total: None,
            rows,
            snapshot,
            watch,
        }
    }
}

#[cfg(test)]
mod tests;
