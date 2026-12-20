use super::{
    Step::{Next, Previous},
    Walk, eligible,
};
use crate::{Entry, Location};

fn file(root: i64, id: i64, name: &str) -> Entry {
    serde_json::from_value(serde_json::json!({
        "rootId":root, "id":id, "kind":"file", "name":name, "category":"other"
    }))
    .unwrap()
}

fn online(root_id: i64) -> Location {
    Location {
        root_id,
        path: String::new(),
        identity: None,
        offline: false,
        indexing: false,
    }
}

#[test]
fn resorting_does_not_skip_or_revisit_renamed_files() {
    let roots = [online(1)];
    let mut rows = vec![
        file(1, 1, "Apple"),
        file(1, 2, "Blue"),
        file(1, 3, "Canvas"),
    ];
    let mut walk = Walk::default();
    assert_eq!(walk.adjacent(Next, 0, &rows, &roots), Some((1, 2)));
    rows[0].name = "Blueberry".into();
    rows.swap(0, 1);
    assert_eq!(walk.adjacent(Next, 0, &rows, &roots), Some((1, 3)));
    assert_eq!(walk.adjacent(Next, 2, &rows, &roots), None);
    assert_eq!(walk.adjacent(Previous, 2, &rows, &roots), Some((1, 2)));
    assert_eq!(walk.adjacent(Previous, 0, &rows, &roots), Some((1, 1)));
    assert_eq!(walk.adjacent(Previous, 1, &rows, &roots), None);
}

#[test]
fn search_uses_qualified_ids_and_skips_unavailable_items() {
    let roots = [
        online(1),
        online(2),
        Location {
            offline: true,
            ..online(3)
        },
        Location {
            indexing: true,
            ..online(4)
        },
    ];
    let rows = [
        file(1, 1, "A"),
        file(3, 1, "B"),
        file(4, 1, "C"),
        Entry {
            kind: "symlink".into(),
            ..file(1, 2, "D")
        },
        file(99, 1, "E"),
        Entry {
            kind: "directory".into(),
            ..file(2, 1, "F")
        },
    ];
    let mut walk = Walk::default();
    assert_eq!(walk.adjacent(Next, 0, &rows, &roots), Some((2, 1)));
    assert_eq!(walk.adjacent(Previous, 5, &rows, &roots), Some((1, 1)));
    assert!(!eligible(&rows[5], &roots[..1]));
}

#[test]
fn a_missing_or_off_page_neighbor_is_never_replaced_by_its_successor() {
    let roots = [online(1)];
    let mut walk = Walk::default();
    let mut rows = vec![file(1, 1, "A"), file(1, 2, "B"), file(1, 3, "C")];
    assert_eq!(walk.adjacent(Next, 0, &rows, &roots), Some((1, 2)));
    rows.remove(1);
    assert_eq!(walk.adjacent(Next, 0, &rows, &roots), Some((1, 2)));
    assert_eq!(walk.adjacent(Previous, 1, &rows, &roots), Some((1, 2)));
    assert_eq!(walk.adjacent(Next, 2, &rows, &roots), None);
}

#[test]
fn pages_added_in_either_direction_extend_the_original_order_only_once() {
    let roots = [online(1)];
    let rows: Vec<_> = (1..=6).map(|id| file(1, id, "")).collect();
    let mut walk = Walk::default();
    assert_eq!(walk.adjacent(Next, 0, &rows[2..4], &roots), Some((1, 4)));
    assert_eq!(walk.adjacent(Next, 1, &rows[2..], &roots), Some((1, 5)));
    assert_eq!(walk.adjacent(Previous, 2, &rows, &roots), Some((1, 2)));
    assert_eq!(walk.adjacent(Next, 1, &rows, &roots), Some((1, 3)));
    assert_eq!(walk.order, (1..=6).map(|i| (1, i)).collect::<Vec<_>>());
}

#[test]
fn distant_rows_at_a_renamed_boundary_do_not_extend_the_walk() {
    let roots = [online(1)];
    let rows = [file(1, 20000, "W"), file(1, 1, "X"), file(1, 20001, "Y")];
    let mut walk = Walk {
        order: vec![(1, 1), (1, 2)],
        reached_start: true,
        ..Default::default()
    };
    assert_eq!(walk.adjacent(Previous, 1, &rows, &roots), None);
    assert_eq!(walk.adjacent(Next, 1, &rows, &roots), Some((1, 2)));
    walk.order.reverse();
    walk.reached_end = true;
    assert_eq!(walk.adjacent(Next, 1, &rows, &roots), None);
    assert_eq!(walk.adjacent(Previous, 1, &rows, &roots), Some((1, 2)));
}

#[test]
fn only_live_ids_are_replaced_on_an_exact_name_match() {
    let rows = [file(1, 3, "New"), file(0, 4, "new"), file(0, 5, "New")];
    let mut walk = Walk {
        order: vec![(0, 1), (1, 1)],
        ..Default::default()
    };
    walk.rekey_live((1, 1), "New", &rows);
    walk.rekey_live((0, 1), "Missing", &rows);
    assert_eq!(walk.order, vec![(0, 1), (1, 1)]);
    walk.rekey_live((0, 1), "New", &rows);
    assert_eq!(walk.order, vec![(0, 5), (1, 1)]);
}
