use super::{Cells, FileActions, Grid, Marquee, Mode, Press, edge_speed, key};
use crate::Entry;
use gpui::{Bounds, Pixels, Point, point, px, size};
use std::collections::HashSet;
use std::time::Instant;

fn at(x: f32, y: f32) -> Point<Pixels> {
    point(px(x), px(y))
}

fn gallery() -> Grid {
    Grid {
        cols: 4,
        leading: 0,
        height: 100.,
        width: 416.,
        gallery: true,
    }
}

fn drag(cells: Cells, mode: Mode, start: Point<Pixels>, end: Point<Pixels>) -> Marquee {
    Marquee {
        drag: 1u64.into(),
        press: Press { at: start, mode },
        end,
        cells,
        visible: Bounds::default(),
        count: 0,
        last_frame: Instant::now(),
    }
}

fn entries() -> Vec<Entry> {
    (0..10)
        .map(|i| {
            serde_json::from_value(serde_json::json!({
        "rootId": 1 + i/5, "id": 1 + i%5, "kind": "file", "name": i.to_string(), "category": "other"
    })).unwrap()
        })
        .collect()
}

#[test]
fn empty_gallery_margins_and_gaps_do_not_select_neighbours() {
    let grid = gallery();
    for (a, b) in [
        (at(0., 0.), at(11., 160.)),
        (at(104., 20.), at(112., 230.)),
        (at(4., 196.), at(315., 204.)),
        (at(210., 201.), at(415., 280.)),
        (at(0., 305.), at(415., 490.)),
    ] {
        let cells = grid.hits(a, b, 10);
        assert_eq!(cells.count(), 0);
        assert_eq!(cells.indices().next(), None);
        assert_eq!(cells.corner(true, true), None);
    }
}

#[test]
fn a_drag_selects_intersecting_cards_in_each_direction_and_ignores_missing_tiles() {
    let grid = gallery();
    for (a, b, first, last) in [
        (at(108., 4.), at(260., 299.), 1, 9),
        (at(260., 299.), at(108., 4.), 9, 1),
        (at(260., 4.), at(108., 299.), 2, 9),
        (at(108., 299.), at(260., 4.), 9, 2),
    ] {
        let cells = grid.hits(a, b, 10);
        assert_eq!(cells.indices().collect::<Vec<_>>(), [1, 2, 5, 6, 9]);
        assert_eq!(cells.count(), 5);
        let rows = entries();
        let mut actions = FileActions::default();
        let mut cursor = None;
        drag(cells, Mode::Replace, a, b).commit(&mut actions, &mut cursor, &rows);
        assert_eq!(cursor, Some(last));
        assert_eq!(actions.anchor, Some(key(&rows[first])));
    }
    let right = grid.hits(at(208., 4.), at(415., 289.), 10);
    assert_eq!(right.corner(true, true), Some(7));
    assert_eq!(right.corner(true, false), Some(6));
}

#[test]
fn preview_matches_commit_for_modifier_drags_across_roots_and_partial_rows() {
    let grid = gallery();
    let rows = entries();
    let original = HashSet::from([(1, 1), (1, 3), (2, 2), (2, 5)]);
    for mode in [Mode::Replace, Mode::Add, Mode::Toggle] {
        for x in [9., 106., 201., 209., 312., 415.] {
            for y in [10., 95., 100., 184., 201., 251., 317.] {
                let a = at(x, y);
                let b = at(208., 195.);
                let mut actions = FileActions {
                    selected: original.clone(),
                    anchor: Some((1, 1)),
                    ..Default::default()
                };
                let band = drag(grid.hits(a, b, rows.len()), mode, a, b);
                let preview: HashSet<_> = rows
                    .iter()
                    .enumerate()
                    .filter(|(i, r)| band.selected(*i, actions.selected.contains(&key(r))))
                    .map(|(_, r)| key(r))
                    .collect();
                assert_eq!(actions.selected, original);
                assert_eq!(
                    band.cells.preview_count(mode, &rows, &original),
                    preview.len()
                );
                let mut cursor = Some(0);
                band.commit(&mut actions, &mut cursor, &rows);
                assert_eq!(actions.selected, preview);
                if mode == Mode::Add {
                    assert_eq!(actions.anchor, Some((1, 1)));
                }
            }
        }
    }
}

#[test]
fn details_drag_uses_the_fractional_scroll_offset_and_compact_height() {
    for height in [28., 36.] {
        let grid = Grid {
            cols: 1,
            leading: 0,
            height,
            gallery: false,
            width: 750.,
        };
        let a = at(5., 97. * height + 12.5);
        let b = at(5., 102. * height);
        let cells = grid.hits(a, b, 150);
        assert_eq!(cells.indices().collect::<Vec<_>>(), [97, 98, 99, 100, 101]);
        assert_eq!(cells.count(), 5);
        assert_eq!(grid.hits(b, a, 100).count(), 3);
        assert!(!cells.hit(102));
    }
}

#[test]
fn drag_selection_skips_both_incomplete_edges_after_gallery_reflow() {
    for leading in 0..4 {
        let grid = Grid {
            leading,
            ..gallery()
        };
        for len in 1..=15 {
            for first in 0..4 {
                for last in first..4 {
                    let a = at(58. + first as f32 * 100., 12.);
                    let b = at(58. + last as f32 * 100., 501.);
                    let cells = grid.hits(a, b, len);
                    let hits: Vec<_> = (0..len)
                        .filter(|&i| (first..=last).contains(&((i + leading) % 4)))
                        .collect();
                    assert_eq!(cells.count(), hits.len());
                    assert_eq!(cells.indices().collect::<Vec<_>>(), hits);
                    assert_eq!(cells.corner(false, false), hits.first().copied());
                    assert_eq!(cells.corner(true, true), hits.last().copied());
                    for i in 0..len {
                        assert_eq!(cells.hit(i), hits.contains(&i));
                    }
                }
            }
        }
    }
}

#[test]
fn edge_scrolling_accelerates_and_stops_over_the_other_pane() {
    let bounds = Bounds::new(at(100., 100.), size(px(500.), px(400.)));
    let speed = |x, y| edge_speed(bounds, at(x, y));
    assert_eq!(speed(110., 300.), 0.);
    assert!(speed(110., 120.) > 0.);
    assert!(speed(110., 120.) < speed(110., 101.));
    assert_eq!(speed(110., 101.), -speed(110., 499.));
    assert_eq!(speed(110., 530.), speed(110., 800.));
    assert_eq!(speed(640., 510.), 0.);
    assert_eq!(speed(20., 100.), 0.);
}
