//! A sync can insert rows above the screen. Keep the same files at the
//! same height while preserving partial rows and any active smooth scroll.
use super::{Entry, Explorer, Lines, MAX_BATCH, px};
use crate::actions::key;

fn shift(before: &[Entry], after: &[Entry], first: usize, columns: usize) -> isize {
    let Some(top) = before.get(first) else {
        return 0;
    };
    if after.get(first).is_some_and(|row| key(row) == key(top)) {
        return 0;
    }
    // A live directory can hold millions of rows. Check only a bounded
    // neighborhood and avoid following a single file that changed sort key.
    let start = first.saturating_sub(MAX_BATCH).min(after.len());
    let end = (first + MAX_BATCH + 3).min(after.len());
    let mut deltas = [0isize; 3];
    let mut found = 0;
    for (i, row) in before[first..].iter().take(3).enumerate() {
        if let Some(at) = after[start..end].iter().position(|r| key(r) == key(row)) {
            deltas[found] = (start + at) as isize - (first + i) as isize;
            found += 1;
        }
    }
    if found < 2 {
        return 0;
    }
    // Two agreeing neighbors distinguish a shift of the whole listing
    // from a rename, deletion or a timestamp update in the first line.
    let [a, b, c] = deltas;
    let delta = if a == b || (found == 3 && a == c) {
        a
    } else if found == 3 && b == c {
        b
    } else {
        return 0;
    };
    // Move the grid only by whole lines, keeping most cards on their row.
    (delta as f64 / columns as f64).round() as isize
}

fn refreshed_top(
    before: &[Entry],
    after: &[Entry],
    lines: Lines,
    top: f64,
    height: f64,
    viewport: f64,
) -> f64 {
    let first = lines.first((top / height).floor() as usize);
    let delta = shift(before, after, first, lines.columns);
    let bottom = (lines.count(after.len()) as f64 * height - viewport).max(0.);
    (top + delta as f64 * height).clamp(0., bottom)
}

impl Explorer {
    pub(crate) fn anchor_refresh(&self, after: &[Entry]) {
        if self.page_keys.target.busy() || self.view_anchor.is_some() || self.preview_open() {
            return;
        }
        let state = self.scroll.0.borrow();
        let handle = &state.base_handle;
        let viewport = handle.bounds().size.height.to_f64();
        let mut offset = handle.offset();
        let top = -offset.y.to_f64();
        // Keep new arrivals visible at the beginning of a folder. A jump
        // requested by the user always wins over a passive correction.
        if (top <= 0. && self.query.offset == 0)
            || viewport <= 0.
            || state.deferred_scroll_to_item.is_some()
        {
            return;
        }
        let next = refreshed_top(
            &self.rows[self.window_range()],
            after,
            self.listing_lines(),
            top,
            f64::from(self.listing_height()),
            viewport,
        );
        let delta = px((next - top) as f32);
        if delta != px(0.) {
            offset.y -= delta;
            handle.set_offset(offset);
            self.smooth.shift_files(delta);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, Lines, refreshed_top, shift};

    fn entries(range: std::ops::Range<i64>) -> Vec<Entry> {
        range
            .map(|id| {
                serde_json::from_value(serde_json::json!({
                    "rootId": 1, "id": id, "name": id.to_string(),
                    "category": "documents", "kind": "file",
                }))
                .unwrap()
            })
            .collect()
    }

    #[test]
    fn insertion_and_deletion_keep_the_same_fraction_of_the_top_file() {
        let before = entries(10..210);
        let after = entries(3..210);
        let lines = Lines::new(0, 1);
        assert_eq!(
            refreshed_top(&before, &after, lines, 1012.5, 25., 300.),
            1187.5
        );
        assert_eq!(
            refreshed_top(&after, &before, lines, 1187.5, 25., 300.),
            1012.5
        );
        assert_eq!(
            refreshed_top(&before, &before[..42], lines, 1012.5, 25., 300.),
            750.
        );
        assert_eq!(refreshed_top(&before, &[], lines, 1012.5, 25., 300.), 0.);
    }

    #[test]
    fn an_isolated_resort_cannot_drag_the_view_to_a_different_screen() {
        let before = entries(10..210);
        let mut after = before.clone();
        after.swap(50, 180);
        assert_eq!(shift(&before, &after, 50, 1), 0);
        after.remove(180);
        after[50].root_id = 2;
        assert_eq!(shift(&before, &after, 50, 1), 0);
        let mut renamed = entries(7..210);
        renamed[53].root_id = 2;
        assert_eq!(shift(&before, &renamed, 50, 1), 3);
    }

    #[test]
    fn gallery_corrections_preserve_most_tiles_and_move_by_whole_lines() {
        let before = entries(20..250);
        let lines = Lines::new(12, 5);
        for (start, delta) in [(12, 2.), (15, 1.), (18, 0.), (21, 0.), (23, -1.)] {
            let after = entries(start..250);
            assert_eq!(
                refreshed_top(&before, &after, lines, 601.25, 100., 500.),
                601.25 + 100. * delta
            );
        }
    }
}
