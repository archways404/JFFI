//! Keep selected identities when their surrounding rows leave the viewport.
//! The rows vector stays in file order for commands and the inspector. Only
//! the middle, contiguous slice participates in layout and ordinary reads.
use super::*;
use crate::actions::key;

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pins {
    before: Vec<usize>,
    after: Vec<usize>,
}

impl Pins {
    pub(crate) fn range(&self, len: usize) -> Range<usize> {
        self.before.len()..len - self.after.len()
    }

    // A complete last page supersedes any saved ranks beyond the end.
    fn trim_tail(&mut self, rows: &mut Vec<Entry>) {
        rows.truncate(rows.len() - self.after.len());
        self.after.clear();
    }

    pub(crate) fn empty(&self) -> bool {
        self.before.is_empty() && self.after.is_empty()
    }

    pub(crate) fn absolute(&self, start: usize, len: usize, index: usize) -> usize {
        let span = self.range(len);
        if index < span.start {
            self.before[index]
        } else if index >= span.end {
            self.after[index - span.end]
        } else {
            start + index - span.start
        }
    }

    // Keep at most one copy of each row. A sync may have moved a selected
    // entry into the new window since it was pinned.
    pub(super) fn keep(
        &self,
        start: usize,
        old: &[Entry],
        selected: &HashSet<(i64, i64)>,
        cursor: Option<usize>,
        offset: usize,
        rows: &mut Vec<Entry>,
    ) -> Self {
        let mut next = Self::default();
        if selected.is_empty() && cursor.is_none() {
            return next;
        }
        let end = offset + rows.len();
        let mut prefix = Vec::new();
        let mut suffix = Vec::new();
        let mut present = None;
        for (i, row) in old.iter().enumerate() {
            if Some(i) != cursor && !selected.contains(&key(row)) {
                continue;
            }
            let at = self.absolute(start, old.len(), i);
            if (offset..end).contains(&at) {
                continue;
            }
            let keys = present.get_or_insert_with(|| rows.iter().map(key).collect::<HashSet<_>>());
            if keys.contains(&key(row)) {
                continue;
            }
            if at < offset {
                next.before.push(at);
                prefix.push(row.clone());
            } else {
                next.after.push(at);
                suffix.push(row.clone());
            }
        }
        if !prefix.is_empty() {
            rows.splice(..0, prefix);
        }
        rows.extend(suffix);
        next
    }
}

impl Explorer {
    pub(crate) fn window_range(&self) -> Range<usize> {
        self.page_keys.pins.range(self.rows.len())
    }

    pub(crate) fn window_len(&self) -> usize {
        self.window_range().len()
    }

    pub(crate) fn row_position(&self, index: usize) -> usize {
        self.page_keys
            .pins
            .absolute(self.query.offset, self.rows.len(), index)
    }

    pub(crate) fn local_row(&self, index: usize) -> Option<usize> {
        let span = self.window_range();
        span.contains(&index).then(|| index - span.start)
    }

    pub(crate) fn scroll_to_row(&self, index: usize, strategy: ScrollStrategy) {
        self.cancel_scroll_target();
        if let Some(local) = self.local_row(index) {
            self.scroll
                .scroll_to_item(self.listing_lines().line(local), strategy);
        } else if index < self.rows.len() {
            let at = self.row_position(index);
            self.page_keys.target.goal.set(Some(Goal {
                first: at,
                fraction: 0.,
                wheel: false,
            }));
        }
    }

    pub(crate) fn install_window(
        &mut self,
        offset: usize,
        mut rows: Vec<Entry>,
        cx: &mut Context<Self>,
    ) {
        let mut pins = self.page_keys.pins.keep(
            self.query.offset,
            &self.rows,
            &self.actions.selected,
            self.selected,
            offset,
            &mut rows,
        );
        if !self.more {
            pins.trim_tail(&mut rows);
        }
        self.retain_selection(&rows);
        self.query.offset = offset;
        self.page_keys.refreshed(pins);
        self.replace_rows(Arc::new(rows), cx);
        self.dates = Default::default();
        self.view_anchor = None;
        self.refresh_folder_sizes(true, cx);
    }
}

// Preserve only ranks and identities across a tab switch or history entry.
// A refresh may move/delete a file. Never transfer its selection to another
// entry just because the old rank still exists.
type Identity = (i64, i64);

#[derive(Clone, Default)]
pub(crate) struct Bookmarks(Vec<(usize, Identity)>);

impl Explorer {
    pub(crate) fn bookmarks(&self, selected: &HashSet<Identity>) -> Bookmarks {
        let span = self.window_range();
        Bookmarks(
            (0..span.start)
                .chain(span.end..self.rows.len())
                .filter_map(|index| {
                    let item = key(&self.rows[index]);
                    (self.selected == Some(index) || selected.contains(&item))
                        .then(|| (self.row_position(index), item))
                })
                .collect(),
        )
    }
}

impl Bookmarks {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn retain_cursor(&mut self, cursor: Option<Identity>) {
        self.0.retain(|(_, id)| Some(*id) == cursor);
        self.0.shrink_to_fit();
    }

    pub(crate) fn restore(
        &self,
        engine: &Engine,
        query: &Query,
        rows: &mut Vec<Entry>,
    ) -> engine::Result<Pins> {
        self.restore_with(query.offset, rows, |offset, limit| {
            let mut query = query.clone();
            query.offset = offset;
            engine.page(&query, limit)
        })
    }

    fn restore_with(
        &self,
        start: usize,
        rows: &mut Vec<Entry>,
        mut page: impl FnMut(usize, usize) -> engine::Result<Vec<Entry>>,
    ) -> engine::Result<Pins> {
        let mut pins = Pins::default();
        if self.0.is_empty() || rows.is_empty() {
            return Ok(pins);
        }
        let mut wanted: HashSet<_> = self.0.iter().map(|(_, id)| *id).collect();
        for row in rows.iter() {
            wanted.remove(&key(row));
        }
        let end = start + rows.len();
        let mut prefix = Vec::new();
        // Coalesce nearby ranks, including a little tolerance for inserts
        // and deletions. A distant pin never requires reading the gap.
        let mut remaining = self
            .0
            .iter()
            .filter(|(_, id)| wanted.contains(id))
            .map(|(at, _)| *at)
            .peekable();
        let mut found = HashSet::new();
        let mut through = 0;
        while let Some(at) = remaining.next() {
            let first = at.saturating_sub(16).max(through);
            let mut last = at;
            while let Some(next) = remaining.next_if(|next| *next < first + 880) {
                last = next;
            }
            through = last + 17;
            for (i, row) in page(first, through - first)?.into_iter().enumerate() {
                let rank = first + i;
                if (start..end).contains(&rank)
                    || !wanted.contains(&key(&row))
                    || !found.insert(key(&row))
                {
                    continue;
                }
                if rank < start {
                    pins.before.push(rank);
                    prefix.push(row);
                } else {
                    pins.after.push(rank);
                    rows.push(row);
                }
            }
        }
        if !prefix.is_empty() {
            rows.splice(..0, prefix);
        }
        Ok(pins)
    }
}

#[cfg(test)]
mod tests {
    use super::{Bookmarks, Entry, key};
    fn entry(id: i64) -> Entry {
        serde_json::from_value(serde_json::json!({
            "rootId": 2, "id": id, "name": id.to_string(), "category": "documents", "kind": "file",
        }))
        .unwrap()
    }

    #[test]
    fn a_shortened_listing_drops_stale_tail_pins_but_keeps_earlier_selections() {
        let old: Vec<_> = (0..100).map(entry).collect();
        let mut rows: Vec<_> = (50..75).map(entry).collect();
        let mut pins = super::Pins::default().keep(
            0,
            &old,
            &[(2, 4), (2, 55), (2, 95)].into(),
            Some(97),
            50,
            &mut rows,
        );
        assert_eq!(pins.after, [95, 97]);
        pins.trim_tail(&mut rows);
        assert!(pins.after.is_empty());
        assert_eq!(pins.before, [4]);
        assert_eq!(pins.range(rows.len()), 1..26);
        assert_eq!(key(rows.last().unwrap()), (2, 74));
    }

    #[test]
    fn revalidates_sparse_selections_without_reading_the_intervening_files() {
        let marks = Bookmarks(vec![
            (10, (2, 10)),
            (40, (2, 40)),
            (41, (2, 41)),
            (2_000_000, (2, 2_000_000)),
        ]);
        let mut view: Vec<_> = (1200..1240).map(entry).collect();
        let mut calls = Vec::new();
        let pins = marks
            .restore_with(1200, &mut view, |offset, count| {
                calls.push((offset, count));
                // An insertion before the selection, and a replacement at rank 41.
                Ok((offset..offset + count)
                    .map(|i| entry(if i == 42 { 1000 } else { i as i64 - 1 }))
                    .collect())
            })
            .unwrap();
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().all(|(_, len)| *len <= 64));
        assert_eq!(pins.before, [11, 41]);
        assert_eq!(pins.after, [2_000_001]);
        assert_eq!(pins.range(view.len()), 2..42);
        assert_eq!(key(&view[1]), (2, 40));
        assert_eq!(key(&view[2]), (2, 1200));
        assert_eq!(key(view.last().unwrap()), (2, 2_000_000));
        assert!(!view.iter().any(|r| r.id == 1000));
    }

    #[test]
    fn restored_selection_already_in_the_window_needs_no_query() {
        let marks = Bookmarks(vec![(10, (2, 10))]);
        let mut view = vec![entry(10), entry(11)];
        let pins = marks
            .restore_with(11, &mut view, |_, _| panic!("redundant query"))
            .unwrap();
        assert!(pins.empty());
        assert_eq!(view.len(), 2);
    }
}
