use super::{Geometry, Goal, Pins};
use crate::{Entry, actions::key};
use std::collections::HashSet;

fn entry(id: i64) -> Entry {
    serde_json::from_value(serde_json::json!({
        "rootId": 1, "id": id, "name": id.to_string(), "category": "documents", "kind": "file",
    }))
    .unwrap()
}

#[test]
fn jumps_cover_the_requested_viewport_in_both_layouts() {
    for columns in [1, 2, 3, 5, 11] {
        let height = if columns == 1 { 36. } else { 145. };
        for total in [1, 109, 1024, 100_003, 2_500_001] {
            let g = Geometry {
                columns,
                height,
                start: 0,
                total,
            };
            for at in [0., 0.0001, 0.25, 0.6, 0.99999, 1.] {
                let goal = Goal::from_y(g.height() * at, columns, height);
                let visible = g.visible(goal, 617.5);
                let range = g.window(goal, 617.5);
                assert_eq!(range.start % columns, 0);
                assert!(range.len() <= 900);
                assert!(range.start <= visible.start && range.end >= visible.end);
                assert!(range.end <= total);
                if at == 1. {
                    assert_eq!(visible.end, total);
                }
            }
        }
    }
}

#[test]
fn selection_is_retained_in_display_order_without_intervening_rows() {
    let old: Vec<_> = (0..100).map(entry).collect();
    let selected = HashSet::from([(1, 22), (1, 98)]);
    let mut bottom: Vec<_> = (999_800..1_000_000).map(entry).collect();
    let pins = Pins::default().keep(0, &old, &selected, Some(99), 999_800, &mut bottom);
    assert_eq!(pins.range(bottom.len()), 3..203);
    assert_eq!(pins.absolute(999_800, bottom.len(), 1), 98);
    assert_eq!(pins.absolute(999_800, bottom.len(), 202), 999_999);
    let mut top = old;
    let selected = HashSet::from([(1, 22), (1, 999_900)]);
    let pins = pins.keep(999_800, &bottom, &selected, None, 0, &mut top);
    assert_eq!(pins.range(top.len()), 0..100);
    assert_eq!(pins.absolute(0, top.len(), 100), 999_900);
    assert_eq!(key(top.last().unwrap()), (1, 999_900));
}

#[test]
fn a_moved_selected_entry_is_never_duplicated() {
    let old = [entry(6), entry(7)];
    let mut shifted = vec![entry(7), entry(8)];
    let pins = Pins::default().keep(0, &old, &HashSet::from([(1, 7)]), None, 200, &mut shifted);
    assert!(pins.empty());
    assert_eq!(shifted.len(), 2);
}

#[test]
fn eviction_keeps_the_view_and_buffer_on_complete_lines() {
    for columns in [1, 2, 3, 5, 11, 16, 29] {
        for first in (0..5_000).step_by(columns) {
            let visible = first..(first + 50).min(5_000);
            let keep = super::trim_range(visible.clone(), 5_000, columns);
            assert_eq!(keep.start % columns, 0);
            assert!(keep.end == 5_000 || keep.end.is_multiple_of(columns));
            assert!(keep.start <= visible.start.saturating_sub(200));
            assert!(keep.end >= (visible.end + 200).min(5_000));
            assert!(keep.len() <= visible.len() + 2 * (300 + columns * 2));
            let local = (visible.start - keep.start)..(visible.end - keep.start);
            assert_eq!(super::trim_range(local, keep.len(), columns), 0..keep.len());
        }
    }
}
