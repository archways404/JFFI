use super::{Anchor, ImageLayout, LEVELS, Surface, Zoom, detail_click, wheel_delta};
use gpui::{
    Bounds, ClickEvent, Modifiers, MouseClickEvent, Pixels, Point, ScrollDelta, ScrollEvent, point,
    px, size,
};
use std::time::{Duration, Instant};

fn view() -> Bounds<Pixels> {
    Bounds::new(point(px(150.), px(80.)), size(px(800.), px(400.)))
}

fn near(actual: Point<Pixels>, expected: Point<Pixels>) {
    assert!(
        (actual - expected).magnitude() < 0.002,
        "{actual:?} != {expected:?}"
    );
}

#[test]
fn keyboard_steps_use_the_next_preset_after_fractional_input() {
    let mut zoom = Zoom::default();
    let image = Surface(2.);
    for level in LEVELS.into_iter().skip(1).chain([8.]) {
        zoom.change(1, image);
        assert_eq!(zoom.log_scale, level.log2());
    }
    for level in LEVELS.into_iter().rev().skip(1).chain([1.]) {
        zoom.change(-1, image);
        assert_eq!(zoom.log_scale, level.log2());
    }
    for (step, expected) in [(1, 1.5), (-1, 1.25), (0, 1.)] {
        zoom.log_scale = 1.36_f32.log2();
        zoom.scroll.set_offset(point(px(-40.), px(-90.)));
        zoom.change(step, image);
        assert_eq!(zoom.scale(), expected);
    }
    assert_eq!(zoom.scroll.offset(), Point::default());
}

#[test]
fn plain_scroll_and_other_shortcuts_are_left_to_the_viewport() {
    let mut event = ScrollEvent {
        delta: ScrollDelta::Lines(point(0., -3.)),
        ..Default::default()
    };
    assert_eq!(wheel_delta(&event), None);
    event.modifiers.control = true;
    assert_eq!(wheel_delta(&event), Some(-0.25));
    event.modifiers.shift = true;
    assert_eq!(wheel_delta(&event), None);
    event.modifiers.shift = false;
    event.modifiers.alt = true;
    assert_eq!(wheel_delta(&event), None);
    event.modifiers = Modifiers {
        platform: true,
        ..Default::default()
    };
    event.delta = ScrollDelta::Lines(point(0., 0.5));
    assert_eq!(wheel_delta(&event), Some(0.125));
    event.delta = ScrollDelta::Pixels(point(px(40.), px(0.)));
    assert_eq!(wheel_delta(&event), Some(0.));
    event.delta = ScrollDelta::Pixels(point(px(0.), px(1.75)));
    assert_eq!(wheel_delta(&event), Some(1.75 / 280.));
}

#[test]
fn precise_input_anchors_a_panned_photo_across_repeated_zoom_and_reversal() {
    let mut zoom = Zoom::default();
    let pointer = view().origin + point(px(125.), px(345.));
    let image = Surface(2.);
    zoom.log_scale = 1.;
    zoom.scroll.set_offset(point(px(-50.), px(-30.)));
    for delta in [0.00625, 0.25, 0.5, 0.25, -0.75, -0.25, -0.00625] {
        let anchor = zoom.anchor_at(image, view(), pointer);
        assert!(!zoom.zoom_by(delta, anchor, true, Instant::now()));
        let projected = zoom.scroll.offset() + point(px(87.5), px(187.5)) * zoom.scale();
        near(projected, pointer - view().origin);
    }
    near(zoom.scroll.offset(), point(px(-50.), px(-30.)));
    assert!(zoom.motion.is_none());
}

#[test]
fn reciprocal_pinch_returns_to_fit_before_double_click() {
    let mut zoom = Zoom::default();
    let image = Surface(2.);
    let at = view().origin + point(px(654.), px(82.));
    for ratio in [1.2_f32, 1. / 1.2] {
        let anchor = zoom.anchor_at(image, view(), at);
        assert!(!zoom.zoom_by(ratio.log2(), anchor, true, Instant::now()));
    }
    assert_eq!(zoom.log_scale, 0.);
    assert_eq!(zoom.scroll.offset(), Point::default());
    zoom.toggle_detail(image, view(), at);
    assert_eq!(zoom.scale(), 2.);
    assert_eq!(zoom.scroll.offset(), point(px(-654.), px(-82.)));
}

#[test]
fn letterboxed_axes_keep_the_original_point_until_there_is_room_to_pan() {
    let mut zoom = Zoom::default();
    let image = Surface(0.5);
    let at = view().origin + point(px(425.), px(120.));
    for factor in [1.25_f32, 2., 3., 4.] {
        let anchor = zoom.anchor_at(image, view(), at);
        zoom.apply(factor.log2(), anchor);
        assert_eq!(zoom.scroll.offset().x, px(0.));
    }
    // At fit the image starts at x=300. The pointer is over x=125 in it.
    let anchor = zoom.anchor_at(image, view(), at);
    zoom.apply(3., anchor);
    assert_eq!(zoom.scroll.offset(), point(px(-575.), px(-840.)));
    let wide = Surface(4.);
    let anchor = Anchor::new(
        wide,
        view().size,
        point(px(665.), px(220.)),
        Point::default(),
        1.,
    );
    assert_eq!(anchor.offset(1.5).y, px(0.));
    assert_eq!(anchor.offset(3.).y, px(-140.));
}

#[test]
fn changing_the_pointer_or_panning_reanchors_to_visible_content() {
    let mut zoom = Zoom::default();
    let image = Surface(2.);
    let first = zoom.anchor_at(image, view(), view().origin + point(px(100.), px(50.)));
    zoom.apply(1., first);
    let pointer = view().origin + point(px(500.), px(250.));
    let second = zoom.anchor_at(image, view(), pointer);
    zoom.apply(2., second);
    assert_eq!(zoom.scroll.offset(), point(px(-700.), px(-350.)));
    zoom.cancel_gesture();
    zoom.scroll.set_offset(point(px(-800.), px(-450.)));
    let third = zoom.anchor_at(image, view(), pointer);
    zoom.apply(1., third);
    assert_eq!(zoom.scroll.offset(), point(px(-150.), px(-100.)));
}

#[test]
fn fit_shows_an_entire_page_at_any_viewport_aspect_ratio() {
    for aspect in [210. / 297., 297. / 210., 1., 0.25, 4.] {
        let page = Surface(aspect);
        for view in [
            view().size,
            size(px(375.), px(691.)),
            size(px(768.), px(768.)),
        ] {
            let rect = page.rect(view, 1.);
            assert!(rect.size.width <= view.width && rect.size.height <= view.height);
            assert!(rect.size.width == view.width || rect.size.height == view.height);
            near(rect.center(), view.center());
            assert!((rect.size.width / rect.size.height - aspect).abs() < 0.001);
            let wide = page.rect(view, page.width_scale(view));
            assert!((wide.size.width - view.width).abs() < px(0.01));
        }
    }
}

#[test]
fn pdf_width_mode_and_zoom_keep_the_reading_position_until_fit_page() {
    let page = Surface(0.5);
    let start = point(px(0.), px(-600.));
    let width = page.width_scale(view().size);
    assert_eq!(width, 4.);
    for at in [view().size.center(), point(px(712.), px(82.))] {
        let anchor = Anchor::new(page, view().size, at, start, width);
        let enlarged = anchor.offset(width * 2.);
        assert_eq!(enlarged, start * 2. - at);
        let back = Anchor::new(page, view().size, at, enlarged, width * 2.);
        assert_eq!(back.offset(width), start);
        assert_eq!(back.offset(1.), Point::default());
    }
}

#[test]
fn wheel_eases_to_a_bounded_target_and_cancels_on_page_change() {
    let mut zoom = Zoom::default();
    assert_eq!(zoom.settled_zoom(), None);
    let now = Instant::now();
    let at = point(px(600.), px(300.));
    let anchor = zoom.anchor_at(Surface(2.), view(), view().origin + at);
    for tick in 0..4 {
        assert_eq!(zoom.zoom_by(0.25, anchor, false, now), tick == 0);
    }
    assert!(zoom.advance(now + Duration::from_millis(16), false));
    assert!((1. ..2.).contains(&zoom.scale()));
    assert_eq!(zoom.settled_zoom(), None);
    near(zoom.scroll.offset() + at * zoom.scale(), at);
    assert!(!zoom.advance(now + Duration::from_secs(1), false));
    assert_eq!(zoom.scale(), 2.);
    assert_eq!(zoom.settled_zoom(), Some(2.));
    assert_eq!(zoom.scroll.offset(), at * -1.);
    assert!(zoom.zoom_by(10., anchor, false, now));
    assert!(!zoom.advance(now, true));
    assert_eq!(zoom.scale(), 8.);
    assert!(zoom.zoom_by(-0.25, anchor, false, now));
    assert_eq!(zoom.settled_zoom(), None);
    zoom.reset_scroll();
    assert!(!zoom.advance(now + Duration::from_secs(1), false));
    assert_eq!(zoom.scale(), 8.);
    assert_eq!(zoom.settled_zoom(), Some(8.));
    assert_eq!(zoom.scroll.offset(), Point::default());
}

#[test]
fn wheel_reversal_undoes_one_notch_and_discards_excess_momentum() {
    let mut zoom = Zoom::default();
    let start = Instant::now();
    let anchor = zoom.anchor_at(Surface(2.), view(), view().center());
    zoom.apply(1., anchor);
    for burst in [1, 4] {
        for _ in 0..burst {
            zoom.zoom_by(0.25, anchor, false, start);
        }
        let mid = start + Duration::from_millis(12);
        assert!(zoom.advance(mid, false));
        let visible = zoom.log_scale;
        zoom.zoom_by(-0.25, anchor, false, mid);
        assert!(!zoom.advance(mid + Duration::from_secs(1), false));
        assert!(zoom.log_scale < visible);
        if burst == 1 {
            assert_eq!(zoom.scale(), 2.);
            assert_eq!(zoom.scroll.offset(), view().size.center() * -1.);
        }
    }
}

#[test]
fn rapid_click_pairs_toggle_and_drags_do_not() {
    let mut mouse = MouseClickEvent::default();
    for count in 1..=4 {
        mouse.up.click_count = count;
        assert_eq!(
            detail_click(&ClickEvent::Mouse(mouse.clone())),
            count == 2 || count == 4
        );
    }
    mouse.up.modifiers.control = true;
    assert!(!detail_click(&ClickEvent::Mouse(mouse.clone())));
    mouse.up.modifiers.control = false;
    mouse.up.position.y = px(15.);
    assert!(!detail_click(&ClickEvent::Mouse(mouse)));
}

#[test]
fn photo_double_click_ignores_margins_and_toggles_detail_back_to_fit() {
    let mut zoom = Zoom::default();
    let image = Surface(1.);
    zoom.toggle_detail(image, view(), view().origin + point(px(125.), px(80.)));
    assert_eq!(zoom.scale(), 1.);
    let position = view().origin + point(px(450.), px(310.));
    zoom.toggle_detail(image, view(), position);
    assert_eq!(zoom.scale(), 2.);
    assert_eq!(zoom.scroll.offset(), point(px(0.), px(-310.)));
    zoom.toggle_detail(image, view(), position);
    assert_eq!(zoom.scale(), 1.);
    assert_eq!(zoom.scroll.offset(), Point::default());
}

fn layout(w: i32, h: i32, dpi: f32) -> ImageLayout {
    ImageLayout::new(size(w.into(), h.into()), view().size, dpi).unwrap()
}

#[test]
fn actual_pixels_are_exact_at_fractional_dpi_even_inside_or_beyond_the_presets() {
    for (w, h) in [
        (1, 1),
        (113, 51),
        (800, 400),
        (801, 401),
        (4287, 3263),
        (16_384, 1),
    ] {
        for dpi in [1., 1.25, 1.5, 1.75, 2., 2.5] {
            let mut zoom = Zoom::default();
            let image = layout(w, h, dpi);
            zoom.reflow(image, false, 0);
            assert!(zoom.is_fit());
            zoom.toggle_actual();
            assert!(zoom.actual && !zoom.is_fit());
            let rect = image.rect(zoom.scale(), zoom.actual);
            assert_eq!(rect.size.to_device_pixels(dpi), size(w.into(), h.into()));
            near(rect.center() + zoom.scroll.offset(), view().size.center());
            assert_eq!(zoom.image_label(), "Actual pixels");
            let (min, max) = zoom.limits();
            assert!((min..=max).contains(&zoom.log_scale));
            zoom.toggle_actual();
            assert!(zoom.is_fit());
            assert_eq!(zoom.scroll.offset(), Point::default());
        }
    }
}

#[test]
fn invalid_or_zero_measurements_never_enter_the_zoom_math() {
    let source = size(100.into(), 100.into());
    for bad in [0., -1., f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
        assert!(ImageLayout::new(source, view().size, bad).is_none());
        assert!(ImageLayout::new(source, size(px(bad), px(100.)), 1.).is_none());
        assert!(ImageLayout::new(source, size(px(100.), px(bad)), 1.).is_none());
    }
    assert!(ImageLayout::new(size(0.into(), 1.into()), view().size, 1.).is_none());
    assert!(ImageLayout::new(size(2.into(), 0.into()), view().size, 1.).is_none());
    let mut zoom = Zoom::default();
    zoom.toggle_actual();
    assert!(zoom.is_fit());
}

#[test]
fn narrow_panoramas_stay_visible_at_fit_in_both_orientations() {
    for (w, h) in [(16_384, 1), (1, 16_384)] {
        for dpi in [1., 1.25, 1.5, 2.] {
            let image = layout(w, h, dpi);
            assert!(image.subpixel_fit());
            let fit = image.rect(1., false);
            let display = fit.size.to_device_pixels(dpi);
            assert_eq!(display.width.0.min(display.height.0), 1);
            near(fit.center(), view().size.center());
            assert!(fit.size.width <= view().size.width && fit.size.height <= view().size.height);
        }
    }
    assert!(!layout(640, 480, 1.25).subpixel_fit());
}

#[test]
fn small_pictures_shrink_below_fit_without_pan_and_can_zoom_back_in() {
    let image = layout(100, 50, 2.);
    let mut zoom = Zoom::default();
    zoom.reflow(image, false, 0);
    zoom.toggle_actual();
    assert_eq!(zoom.scale(), 1. / 16.);
    assert_eq!(
        image.rect(zoom.scale(), true).origin,
        point(px(375.), px(187.5))
    );
    zoom.change(-1, image.surface());
    assert!(zoom.actual);
    for expected in [0.125, 0.25, 0.5, 1., 1.25] {
        zoom.change(1, image.surface());
        assert_eq!(zoom.scale(), expected);
        assert!(!zoom.actual);
        assert_eq!(zoom.scroll.offset(), Point::default());
    }
    zoom.toggle_actual();
    let outside = view().origin + point(px(350.), px(200.));
    zoom.toggle_detail(image.surface(), view(), outside);
    assert!(zoom.actual);
    zoom.toggle_detail(image.surface(), view(), view().center());
    assert!(zoom.is_fit());
}

#[test]
fn actual_pixels_survive_rotation_resize_and_monitor_changes_around_the_same_detail() {
    let mut zoom = Zoom::default();
    let initial = layout(2400, 1600, 1.25);
    zoom.reflow(initial, false, 0);
    zoom.toggle_actual();
    // The center is at 40% across and 60% down in the source.
    let panned = point(px(-368.), px(-568.));
    zoom.scroll.set_offset(panned);
    zoom.rotate(1);
    let rotated = layout(1600, 2400, 1.25);
    assert_eq!(zoom.image, Some(rotated));
    near(zoom.scroll.offset(), point(px(-112.), px(-568.)));
    zoom.rotate(3);
    assert_eq!(zoom.image, Some(initial));
    near(zoom.scroll.offset(), panned);
    let resized =
        ImageLayout::new(size(2400.into(), 1600.into()), size(px(600.), px(300.)), 2.).unwrap();
    zoom.reflow(resized, zoom.actual, 0);
    assert!(zoom.actual);
    assert!((zoom.scale() - 800. / 300.).abs() < 0.00001);
    near(zoom.scroll.offset(), point(px(-180.), px(-330.)));
    zoom.rotate(2);
    near(zoom.scroll.offset(), point(px(-420.), px(-170.)));
    zoom.change(0, resized.surface());
    assert!(zoom.is_fit());
    zoom.rotate(1);
    assert!(zoom.is_fit());
    assert_eq!(zoom.scroll.offset(), Point::default());
}

#[test]
fn wheel_and_presets_can_leave_one_to_one_above_eight_times_fit() {
    let mut zoom = Zoom::default();
    let image = layout(12_800, 2400, 1.);
    zoom.reflow(image, false, 0);
    zoom.toggle_actual();
    assert_eq!(zoom.scale(), 16.);
    let pointer = view().origin + point(px(500.), px(250.));
    let original = zoom.scroll.offset();
    let anchor = zoom.anchor_at(image.surface(), view(), pointer);
    let now = Instant::now();
    assert!(!zoom.zoom_by(-0.25, anchor, true, now));
    assert!(!zoom.actual);
    assert!((8. ..16.).contains(&zoom.scale()));
    assert!(!zoom.zoom_by(0.25, anchor, true, now));
    assert_eq!(zoom.scale(), 16.);
    near(zoom.scroll.offset(), original);
    zoom.change(-1, image.surface());
    assert_eq!(zoom.scale(), 8.);
    zoom.change(1, image.surface());
    assert_eq!(zoom.scale(), 16.);
}

#[test]
fn rotating_or_toggling_actual_interrupts_easing_and_drag_without_stale_anchors() {
    let mut zoom = Zoom::default();
    let image = layout(3200, 2400, 1.);
    zoom.reflow(image, false, 0);
    for actual in [true, false] {
        let now = Instant::now();
        let anchor = zoom.anchor_at(image.surface(), view(), view().center());
        assert!(zoom.zoom_by(0.25, anchor, false, now));
        zoom.drag = Some(view().center());
        if actual {
            zoom.toggle_actual();
        } else {
            zoom.rotate(1);
        }
        assert!(zoom.anchor.is_none() && zoom.drag.is_none());
        assert!(!zoom.advance(now + Duration::from_secs(1), false));
    }
}
