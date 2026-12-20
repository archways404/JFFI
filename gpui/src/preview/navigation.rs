use crate::engine::Entry;

const LOOKAHEAD: usize = 5;
// A search page can contain only directories or links. Never walk the whole
// result set for a single keypress, even when it contains no more files.
const PAGE_BUDGET: u8 = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Paging {
    #[default]
    Idle,
    Prefetch,
    Seeking {
        forward: bool,
        left: u8,
    },
    Failed,
    Paused,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    Stay,
    Show(usize),
    Append,
    Prepend,
}

// Keep only indices into Explorer's loaded rows. Appends index the new tail,
// while a listing refresh finds the same file again by its stable identity.
#[derive(Default)]
pub(super) struct Files {
    pub file: (i64, i64),
    order: Vec<usize>,
    position: Option<usize>,
    loaded: usize,
    offset: usize,
    generation: u64,
    revision: Option<String>,
    paging: Paging,
}

impl Files {
    pub fn sync(
        &mut self,
        rows: &[Entry],
        generation: u64,
        revision: Option<&str>,
        offset: usize,
    ) -> bool {
        let added = self.offset.saturating_sub(offset);
        // Prepending shifts every local index. Retain the intent to step
        // backward only when the old cursor still has the same identity.
        let replaced = self.generation != generation
            || self.revision.as_deref() != revision
            || offset > self.offset
            || self.loaded + added > rows.len()
            || self.row().is_some_and(|i| {
                rows.get(i + added)
                    .is_none_or(|r| r.kind != "file" || (r.root_id, r.id) != self.file)
            });
        if replaced {
            self.generation = generation;
            self.revision = revision.map(str::to_owned);
            self.paging = Paging::Idle;
        }
        if replaced || added > 0 {
            self.order.clear();
            self.loaded = 0;
            self.position = None;
        }
        self.offset = offset;
        let fresh = (replaced || added == 0) && self.loaded == 0 && !rows.is_empty();
        for (i, row) in rows.iter().enumerate().skip(self.loaded) {
            if row.kind == "file" {
                if (row.root_id, row.id) == self.file {
                    self.position = Some(self.order.len());
                }
                self.order.push(i);
            }
        }
        self.loaded = rows.len();
        fresh
    }

    // Drop distant rows only between steps. Keep the lookahead in both
    // directions and any non-file pages already searched for a neighbor.
    // Rebasing here avoids treating our own eviction as a folder change.
    pub fn trim(&mut self) -> Option<std::ops::Range<usize>> {
        if self.loaded <= 9 * crate::PAGE || self.paging != Paging::Idle {
            return None;
        }
        let p = self.position?;
        let cursor = self.order[p];
        let before = p.checked_sub(LOOKAHEAD).map_or(0, |i| self.order[i]);
        let after = self.order.get(p + LOOKAHEAD).map_or(self.loaded, |i| i + 1);
        let start = cursor.saturating_sub(2 * crate::PAGE).min(before);
        let end = (cursor + 2 * crate::PAGE + 1).max(after).min(self.loaded);
        if start == 0 && end == self.loaded {
            return None;
        }
        let first = self.order.partition_point(|&i| i < start);
        let last = self.order.partition_point(|&i| i < end);
        self.order = self.order[first..last].iter().map(|&i| i - start).collect();
        self.position = Some(p - first);
        self.offset += start;
        self.loaded = end - start;
        Some(start..end)
    }

    pub fn select(&mut self, rows: &[Entry], i: usize) {
        self.position = self.order.binary_search(&i).ok();
        self.file = (rows[i].root_id, rows[i].id);
        self.paging = Paging::Idle;
    }

    pub fn row(&self) -> Option<usize> {
        self.position.map(|p| self.order[p])
    }

    pub fn label(&self, more: bool, total: Option<usize>) -> String {
        match self.position {
            // The skipped pages may contain folders and links. The item
            // rank is known even when the file-only rank is unknowable.
            Some(p) if self.offset > 0 || (more && total.is_some()) => {
                let rank = crate::table::item_number(self.offset + self.order[p] + 1);
                match total {
                    Some(total) => format!("Item {rank} of {}", crate::table::item_number(total)),
                    None => format!("Item {rank}"),
                }
            }
            Some(p) => format!(
                "{} of {}{}",
                p + 1,
                self.order.len(),
                if more { "+" } else { "" }
            ),
            None => "Outside current view".into(),
        }
    }

    pub fn status(&self) -> Option<&'static str> {
        match self.paging {
            Paging::Seeking { forward: true, .. } => Some("Finding next file…"),
            Paging::Seeking { forward: false, .. } => Some("Finding previous file…"),
            Paging::Failed if self.position.is_none() => {
                Some("Couldn’t locate this file after the folder changed.")
            }
            Paging::Failed => Some("Couldn’t load more files. Press the arrow again to retry."),
            Paging::Paused => Some("No nearby files. Press the arrow again to look farther."),
            _ => None,
        }
    }

    pub fn has_previous(&self) -> bool {
        !matches!(self.paging, Paging::Seeking { forward: false, .. })
            && self.position.is_some_and(|p| p > 0 || self.offset > 0)
    }

    pub fn can_advance(&self, more: bool) -> bool {
        !matches!(self.paging, Paging::Seeking { forward: true, .. })
            && self
                .position
                .is_some_and(|p| p + 1 < self.order.len() || more)
    }

    pub fn prefetch(&mut self, more: bool) -> Step {
        let step = if self.offset > 0 && self.position.is_some_and(|p| p < LOOKAHEAD) {
            Step::Prepend
        } else if more
            && self
                .position
                .is_none_or(|p| self.order.len() - p <= LOOKAHEAD)
        {
            Step::Append
        } else {
            return Step::Stay;
        };
        self.paging = Paging::Prefetch;
        step
    }

    fn adjacent(&self, forward: bool) -> Option<usize> {
        let p = self.position?;
        let i = if forward { p + 1 } else { p.checked_sub(1)? };
        self.order.get(i).copied()
    }

    fn seek(&mut self, forward: bool, left: u8) -> Step {
        self.paging = Paging::Seeking { forward, left };
        if forward { Step::Append } else { Step::Prepend }
    }

    pub fn step(&mut self, forward: bool, more: bool, held: bool) -> Step {
        if let Some(i) = self.adjacent(forward) {
            self.paging = Paging::Idle;
            return Step::Show(i);
        }
        if matches!(self.paging, Paging::Seeking { forward: old, .. } if old != forward) {
            self.paging = Paging::Idle;
        }
        let can_step = if forward {
            self.can_advance(more)
        } else {
            self.has_previous()
        };
        if !can_step || held && matches!(self.paging, Paging::Failed | Paging::Paused) {
            return Step::Stay;
        }
        self.seek(forward, PAGE_BUDGET - 1)
    }

    pub fn settled(&mut self, more: bool, failed: bool) -> Step {
        if !matches!(self.paging, Paging::Seeking { .. } | Paging::Prefetch) {
            return Step::Stay;
        }
        if failed {
            self.paging = Paging::Failed;
            return Step::Stay;
        }
        let Paging::Seeking { forward, left } = std::mem::take(&mut self.paging) else {
            return Step::Stay;
        };
        if let Some(next) = self.adjacent(forward) {
            return Step::Show(next);
        }
        if self.position.is_none() || (forward && !more) || (!forward && self.offset == 0) {
            return Step::Stay;
        }
        if left == 0 {
            self.paging = Paging::Paused;
            return Step::Stay;
        }
        self.seek(forward, left - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(root: i64, id: i64, kind: &str) -> Entry {
        Entry {
            root_id: root,
            id,
            kind: kind.into(),
            name: "same".into(),
            file_type: None,
            extension: None,
            category: String::new(),
            size: None,
            modified_ms: None,
            trail: vec![],
        }
    }

    fn open(rows: &[Entry], index: usize) -> Files {
        let mut files = Files::default();
        assert!(files.sync(rows, 1, None, 0));
        files.select(rows, index);
        files
    }

    #[test]
    fn long_preview_walks_release_rows_without_changing_the_visible_file() {
        let all: Vec<_> = (0..10_003)
            .map(|id| {
                row(
                    id % 3,
                    id,
                    match id % 17 {
                        1 => "directory",
                        5 => "sym_link",
                        _ => "file",
                    },
                )
            })
            .collect();
        let wanted = all
            .iter()
            .enumerate()
            .filter_map(|(i, r)| (r.kind == "file").then_some(i))
            .collect::<Vec<_>>();
        let mut start = 0;
        let mut end = 100;
        let mut files = open(&all[start..end], 0);
        for (forward, expected) in wanted
            .iter()
            .skip(1)
            .map(|&i| (true, i))
            .chain(wanted.iter().rev().skip(1).map(|&i| (false, i)))
        {
            let Step::Show(index) = files.step(forward, end < all.len(), false) else {
                panic!("missed the neighbor at {expected}");
            };
            assert_eq!(start + index, expected);
            files.select(&all[start..end], index);
            match files.prefetch(end < all.len()) {
                Step::Prepend => start = start.saturating_sub(200),
                Step::Append => end = (end + 100).min(all.len()),
                Step::Stay => (),
                Step::Show(_) => unreachable!(),
            }
            assert!(!files.sync(&all[start..end], 1, None, start));
            assert_eq!(files.settled(end < all.len(), false), Step::Stay);
            if let Some(keep) = files.trim() {
                end = start + keep.end;
                start += keep.start;
                assert!(!files.sync(&all[start..end], 1, None, start));
            }
            assert!(end - start <= 900);
            assert_eq!(files.file, (all[expected].root_id, all[expected].id));
            assert_eq!(files.row().unwrap() + start, expected);
            assert_eq!(
                files.order.len(),
                all[start..end].iter().filter(|r| r.kind == "file").count()
            );
        }
    }

    #[test]
    fn trimming_preserves_sparse_neighbors_and_the_budget_for_a_pending_seek() {
        let mut rows: Vec<_> = (0..2400).map(|id| row(1, id, "directory")).collect();
        for i in (0..20).chain([1200, 2230]) {
            rows[i] = row(1, i as i64, "file");
        }
        let mut files = open(&rows, 1200);
        let keep = files.trim().unwrap();
        assert_eq!(keep, 15..2400);
        assert_eq!(files.label(true, Some(2500)), "Item 1,201 of 2,500");
        assert_eq!(files.step(true, true, false), Step::Show(2230 - 15));
        files.select(&rows[keep], 2230 - 15);
        assert_eq!(files.step(true, true, false), Step::Append);
        assert_eq!(files.trim(), None);
        assert_eq!(files.settled(true, false), Step::Append);
        assert_eq!(files.step(false, true, false), Step::Show(1200 - 15));
    }

    #[test]
    fn navigation_respects_visible_order_root_and_boundaries() {
        let rows = [
            row(1, 8, "directory"),
            row(1, 7, "file"),
            row(1, 9, "directory"),
            row(2, 7, "file"),
            row(2, 6, "sym_link"),
            row(2, 1, "file"),
        ];
        let mut files = open(&rows, 1);
        assert_eq!(files.label(false, None), "1 of 3");
        assert!(!files.has_previous());
        assert_eq!(files.step(false, false, false), Step::Stay);
        assert_eq!(files.step(true, false, false), Step::Show(3));
        files.select(&rows, 3);
        assert_eq!(files.file, (2, 7));
        assert_eq!(files.step(false, false, false), Step::Show(1));
        assert_eq!(files.step(true, false, false), Step::Show(5));
        files.select(&rows, 5);
        assert!(files.has_previous());
        assert_eq!(files.step(false, false, false), Step::Show(3));
        assert!(!files.can_advance(false));
        assert_eq!(files.step(true, false, false), Step::Stay);
    }

    #[test]
    fn prefetch_is_near_the_file_boundary_and_never_moves_the_cursor() {
        let mut rows: Vec<_> = (0..100).map(|id| row(1, id, "file")).collect();
        let mut files = open(&rows, 94);
        assert_eq!(files.prefetch(true), Step::Stay);
        files.select(&rows, 95);
        assert_eq!(files.prefetch(true), Step::Append);
        rows.extend((100..200).map(|id| row(2, id, "file")));
        assert!(!files.sync(&rows, 1, None, 0));
        assert_eq!(files.settled(true, false), Step::Stay);
        assert_eq!(files.row(), Some(95));
        assert_eq!(files.label(true, None), "96 of 200+");
        assert_eq!(files.prefetch(true), Step::Stay);
        assert!(!files.sync(&rows, 1, None, 0));
        assert_eq!(files.order.len(), 200);
    }

    #[test]
    fn queued_next_coalesces_repeats_and_skips_non_file_rows_across_pages() {
        let mut rows = vec![row(2, 9, "file")];
        let mut files = open(&rows, 0);
        assert_eq!(files.prefetch(true), Step::Append);
        assert!(files.can_advance(true));
        assert_eq!(files.step(true, true, false), Step::Append);
        assert!(!files.can_advance(true));
        assert_eq!(files.step(true, true, true), Step::Stay);
        assert_eq!(files.step(true, true, false), Step::Stay);
        rows.push(row(2, 3, "directory"));
        files.sync(&rows, 1, None, 0);
        assert_eq!(files.settled(true, false), Step::Append);
        rows.extend([row(3, 5, "sym_link"), row(3, 9, "file"), row(3, 10, "file")]);
        files.sync(&rows, 1, None, 0);
        assert_eq!(files.settled(false, false), Step::Show(3));
        assert_eq!(files.settled(false, false), Step::Stay);
        files.select(&rows, 3);
        assert_eq!(files.label(false, None), "2 of 3");
        assert_eq!(files.step(false, false, false), Step::Show(0));
    }

    #[test]
    fn failed_prefetch_and_explicit_append_allow_retry_without_a_loading_loop() {
        let mut rows = vec![row(1, 1, "file")];
        let mut files = open(&rows, 0);
        assert_eq!(files.prefetch(true), Step::Append);
        for _ in 0..2 {
            assert_eq!(files.settled(true, true), Step::Stay);
            assert_eq!(files.paging, Paging::Failed);
            assert!(files.status().is_some());
            assert!(files.can_advance(true));
            assert_eq!(files.step(true, true, true), Step::Stay);
            assert_eq!(files.step(true, true, false), Step::Append);
        }
        rows.push(row(1, 2, "file"));
        files.sync(&rows, 1, None, 0);
        assert_eq!(files.settled(false, false), Step::Show(1));
        assert_eq!(files.status(), None);
    }

    #[test]
    fn reversing_or_replacing_the_listing_cancels_the_waiting_move() {
        let mut rows = vec![row(1, 1, "file"), row(1, 2, "file")];
        let mut files = open(&rows, 1);
        assert_eq!(files.step(true, true, false), Step::Append);
        assert_eq!(files.step(false, true, false), Step::Show(0));
        rows.push(row(1, 3, "file"));
        files.sync(&rows, 1, None, 0);
        assert_eq!(files.settled(false, false), Step::Stay);
        files.select(&rows, 2);
        assert_eq!(files.step(true, true, false), Step::Append);
        files.sync(&[], 2, None, 0);
        assert_eq!(files.row(), None);
        assert!(!files.can_advance(true));
        rows.reverse();
        files.sync(&rows, 2, None, 0);
        assert_eq!(files.row(), Some(0));
        assert_eq!(files.file, (1, 3));
        assert_eq!(files.settled(true, false), Step::Stay);
    }

    #[test]
    fn refresh_can_move_or_temporarily_remove_the_same_identity() {
        let mut rows = vec![row(1, 7, "file"), row(2, 7, "file")];
        let mut files = open(&rows, 1);
        rows.swap(0, 1);
        assert!(files.sync(&rows, 1, Some("a"), 0));
        assert_eq!(files.row(), Some(0));
        rows[0] = row(3, 7, "file");
        assert!(files.sync(&rows, 1, Some("b"), 0));
        assert_eq!(files.row(), None);
        assert_eq!(files.step(true, true, false), Step::Stay);
        assert_eq!(files.file, (2, 7));
        assert_eq!(files.prefetch(true), Step::Append);
        rows.push(row(2, 7, "file"));
        files.sync(&rows, 1, Some("b"), 0);
        assert_eq!(files.settled(false, false), Step::Stay);
        assert_eq!(files.row(), Some(2));
        assert_eq!(files.label(false, None), "3 of 3");
    }

    #[test]
    fn directory_only_pages_have_a_bounded_budget_and_a_real_end() {
        let mut rows = vec![row(1, 1, "file")];
        let mut files = open(&rows, 0);
        assert_eq!(files.step(true, true, false), Step::Append);
        for n in 1..=PAGE_BUDGET {
            rows.push(row(2, n.into(), "directory"));
            files.sync(&rows, 1, None, 0);
            let expected = if n < PAGE_BUDGET {
                Step::Append
            } else {
                Step::Stay
            };
            assert_eq!(files.settled(true, false), expected);
        }
        assert_eq!(files.paging, Paging::Paused);
        assert_eq!(files.step(true, true, true), Step::Stay);
        assert_eq!(files.step(true, true, false), Step::Append);
        assert_eq!(files.settled(false, false), Step::Stay);
        assert_eq!(files.status(), None);
        assert!(!files.can_advance(false));
    }

    #[test]
    fn previous_crosses_an_earlier_page_by_identity_without_changing_the_rank() {
        let mut files = Files::default();
        let mut rows = vec![
            row(2, 102, "directory"),
            row(2, 103, "file"),
            row(2, 104, "file"),
        ];
        files.sync(&rows, 9, None, 100);
        files.select(&rows, 1);
        assert!(files.has_previous());
        assert_eq!(files.label(false, Some(103)), "Item 102 of 103");
        assert_eq!(files.prefetch(false), Step::Prepend);
        assert_eq!(files.step(false, false, false), Step::Prepend);
        assert_eq!(files.step(false, false, true), Step::Stay);
        assert!(!files.has_previous());
        rows.splice(0..0, [row(2, 100, "file"), row(2, 101, "sym_link")]);
        assert!(!files.sync(&rows, 9, None, 98));
        assert_eq!(files.row(), Some(3));
        assert_eq!(files.label(false, Some(103)), "Item 102 of 103");
        assert_eq!(files.settled(false, false), Step::Show(0));
        files.select(&rows, 0);
        assert_eq!(files.step(true, false, false), Step::Show(3));
    }

    #[test]
    fn previous_skips_directory_pages_and_stops_at_the_beginning() {
        let mut files = Files::default();
        let mut rows = vec![row(1, 3, "file")];
        files.sync(&rows, 1, None, 2);
        files.select(&rows, 0);
        assert_eq!(files.step(false, false, false), Step::Prepend);
        rows.insert(0, row(1, 2, "directory"));
        files.sync(&rows, 1, None, 1);
        assert_eq!(files.settled(false, false), Step::Prepend);
        rows.insert(0, row(1, 1, "directory"));
        files.sync(&rows, 1, None, 0);
        assert_eq!(files.settled(false, false), Step::Stay);
        assert!(!files.has_previous());
        assert_eq!(files.row(), Some(2));
        assert_eq!(files.prefetch(false), Step::Stay);
    }

    #[test]
    fn reverse_prefetch_retries_explicitly_and_respects_direction_changes() {
        let mut files = Files::default();
        let mut rows = vec![row(1, 2, "file"), row(1, 3, "file")];
        files.sync(&rows, 1, None, 1);
        files.select(&rows, 0);
        assert_eq!(files.prefetch(false), Step::Prepend);
        assert_eq!(files.settled(false, true), Step::Stay);
        assert_eq!(files.step(false, false, true), Step::Stay);
        assert_eq!(files.step(false, false, false), Step::Prepend);
        assert_eq!(files.step(true, false, false), Step::Show(1));
        files.select(&rows, 1);
        rows.insert(0, row(1, 1, "file"));
        files.sync(&rows, 1, None, 0);
        assert_eq!(files.settled(false, false), Step::Stay);
        assert_eq!(files.row(), Some(2));
    }
}
