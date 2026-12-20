use super::{DragItems, Motion, Payload, Source, speed};
use gpui::{Bounds, Pixels, Point, point, px, size};
use std::time::{Duration, Instant};

fn at(x: f32, y: f32) -> Point<Pixels> {
    point(px(x), px(y))
}

fn listing(x: f32, height: f32) -> Bounds<Pixels> {
    Bounds::new(at(x, 120.), size(px(420.), px(height)))
}

fn travel(start: Pixels, limit: Pixels, velocity: f32, frames: u32, dt: Duration) -> Pixels {
    let now = Instant::now();
    let mut motion = Motion::new(now);
    assert_eq!(motion.advance(start, limit, velocity, now), start);
    (1..=frames).fold(start, |offset, frame| {
        motion.advance(offset, limit, velocity, now + dt * frame)
    })
}

#[test]
fn drag_scroll_and_drop_require_the_same_nonempty_file_payload() {
    let items = DragItems::default();
    assert!(items.payload().is_none());
    assert!(items.0.get().is_none());
    for (payload, eligible) in [
        (Payload::Indexed(vec![]), false),
        (Payload::Local(vec![]), false),
        (Payload::Indexed(vec![Source::new((1, 42), &[])]), true),
        (Payload::Local(vec!["folder".into()]), true),
    ] {
        let drag = DragItems(payload.into());
        assert_eq!(drag.payload().is_some(), eligible);
    }
}

#[test]
fn drag_accelerates_towards_each_edge_with_a_stationary_middle() {
    let bounds = listing(80., 400.);
    let velocity = |y| speed(bounds, at(234., y), px(-200.), px(900.));
    assert!(velocity(120.) > velocity(126.));
    assert!(velocity(126.) > velocity(152.));
    assert!(velocity(152.) > 0.);
    for y in [160., 320., 480.] {
        assert_eq!(velocity(y), 0.);
    }
    for inset in [1., 5., 20., 39.] {
        assert_eq!(velocity(120. + inset), -velocity(520. - inset));
    }
    assert!(velocity(519.) < velocity(518.));
}

#[test]
fn split_panes_ignore_the_header_divider_sidebar_and_footer() {
    let left = listing(80., 400.);
    let right = listing(508., 400.);
    let active = |p| [left, right].map(|bounds| speed(bounds, p, px(-10.), px(100.)) != 0.);
    assert_eq!(active(at(499., 121.)), [true, false]);
    assert_eq!(active(at(508., 519.)), [false, true]);
    for p in [
        at(79., 121.),
        at(120., 119.),
        at(500., 519.),
        at(507., 121.),
        at(300., 520.),
        at(928., 130.),
        at(550., 1000.),
    ] {
        assert_eq!(active(p), [false, false]);
    }
}

#[test]
fn empty_short_and_tiny_views_do_not_spin_or_overlap_edges() {
    let bounds = listing(80., 24.);
    let velocity = |y, limit| speed(bounds, at(200., y), px(-5.), px(limit));
    assert_eq!(speed(Bounds::default(), at(0., 0.), px(-5.), px(200.)), 0.);
    assert_eq!(velocity(121., 0.), 0.);
    assert_eq!(velocity(143., 0.), 0.);
    assert!(velocity(121., 100.) > 0.);
    assert_eq!(velocity(132., 100.), 0.);
    assert!(velocity(143., 100.) < 0.);
}

#[test]
fn clamped_edges_resume_only_when_paging_adds_space() {
    let bounds = listing(80., 400.);
    let top = at(200., 121.);
    let bottom = at(200., 519.);
    let limit = px(320.);
    let dt = Duration::from_millis(16);
    for (pointer, from, to) in [(top, px(-0.4), px(0.)), (bottom, px(-319.8), -limit)] {
        let next = travel(from, limit, speed(bounds, pointer, from, limit), 1, dt);
        assert_eq!(next, to);
        assert_eq!(speed(bounds, pointer, next, limit), 0.);
    }
    // Appending raises the limit. Prepending shifts the offset by the page height.
    let page = px(3600.);
    assert!(speed(bounds, bottom, -limit, limit + page) < 0.);
    assert_eq!(speed(bounds, top, -page, limit), 0.);
    assert!(speed(bounds, top, -page, limit + page) > 0.);
}

#[test]
fn travel_depends_on_elapsed_time_and_a_stall_cannot_skip_a_screen() {
    let limit = px(4_000.);
    let velocity = speed(listing(80., 400.), at(240., 510.), px(-50.), limit);
    for hz in [30, 60, 120, 144, 240, 360] {
        let dt = Duration::from_secs_f64(1. / f64::from(hz));
        let final_y = travel(px(-50.), limit, velocity, hz, dt);
        assert!((final_y - px(-50. + velocity)).abs() < px(0.01));
    }
    assert_eq!(
        travel(px(-50.), limit, velocity, 1, Duration::ZERO),
        px(-50.)
    );
    assert_eq!(
        travel(px(-50.), limit, velocity, 1, Duration::from_secs(2)),
        travel(px(-50.), limit, velocity, 1, Duration::from_millis(40))
    );
}

#[test]
fn subpixel_motion_deep_in_a_listing_survives_high_refresh_rates() {
    let start = px(-2_000_000.);
    let limit = px(2_500_000.);
    let velocity = speed(listing(80., 400.), at(200., 155.), start, limit);
    for hz in [30, 144, 360] {
        let dt = Duration::from_secs_f64(1. / f64::from(hz));
        let end = travel(start, limit, velocity, hz, dt);
        assert_eq!(end, start + px(velocity));
    }
}
