use super::{Command, Picture, Rotation, rotate};
use gpui::{Keystroke, RenderImage, size};
use image::{Delay, Frame, Rgba, RgbaImage};
use std::sync::Arc;

fn picture() -> Picture {
    let frames = [0, 10].map(|base| {
        let pixels = RgbaImage::from_fn(3, 2, |x, y| {
            let n = base + (x + 3 * y) as u8 + 1;
            Rgba([n, n + 1, n + 2, 255 - n])
        });
        Frame::from_parts(
            pixels,
            0,
            0,
            Delay::from_numer_denom_ms(42 + base as u32, 1),
        )
    });
    Arc::new(RenderImage::new(frames.to_vec()))
}

#[test]
fn quarter_turns_preserve_channels_alpha_and_each_frame_delay() {
    let image = picture();
    for (turns, order) in [
        (1, [4, 1, 5, 2, 6, 3]),
        (2, [6, 5, 4, 3, 2, 1]),
        (3, [3, 6, 2, 5, 1, 4]),
    ] {
        let result = rotate(&image, turns).unwrap();
        assert_ne!(result.id, image.id);
        assert_eq!(result.frame_count(), 2);
        let (w, h) = if turns == 2 { (3, 2) } else { (2, 3) };
        for i in 0..2 {
            assert_eq!(result.size(i), size(w.into(), h.into()));
            assert_eq!(result.delay(i), image.delay(i));
            let expected: Vec<_> = order
                .into_iter()
                .flat_map(|n| {
                    let n = n + 10 * i as u8;
                    [n, n + 1, n + 2, 255 - n]
                })
                .collect();
            assert_eq!(result.as_bytes(i).unwrap(), expected);
        }
        let restored = rotate(&result, 4 - turns).unwrap();
        for i in 0..2 {
            assert_eq!(restored.size(i), image.size(i));
            assert_eq!(restored.as_bytes(i), image.as_bytes(i));
        }
    }
}

#[test]
fn invalid_or_over_budget_frames_do_not_rotate() {
    let pixel = Frame::new(RgbaImage::new(1, 1));
    for frames in [
        vec![],
        vec![Frame::new(RgbaImage::new(0, 1))],
        vec![Frame::new(RgbaImage::new(16_385, 1))],
        vec![pixel.clone(), Frame::new(RgbaImage::new(1, 2))],
        vec![pixel; 1001],
    ] {
        let image = Arc::new(RenderImage::new(frames));
        assert!(rotate(&image, 1).is_err());
    }
    assert!(rotate(&picture(), 0).is_err());
    assert!(rotate(&picture(), 4).is_err());
}

#[test]
fn rapid_turns_coalesce_and_only_the_latest_image_can_be_installed() {
    let mut rotation = Rotation::default();
    let mut current = picture();
    let original = current.id;
    rotation.turn(true);
    let first = rotation.request(&current).unwrap();
    let first_result = rotate(&current, first.turns);
    for _ in 0..101 {
        rotation.turn(true);
    }
    assert!(
        rotation
            .install(&mut current, first, first_result)
            .is_none()
    );
    assert_eq!(current.id, original);
    let latest = rotation.request(&current).unwrap();
    assert_eq!(latest.turns, 2);
    let result = rotate(&current, latest.turns);
    let old = rotation.install(&mut current, latest, result).unwrap();
    assert_eq!(old.id, original);
    assert_ne!(current.id, original);
    assert_eq!(Arc::strong_count(&old), 1);
    assert!(rotation.request(&current).is_none());
    rotation.turn(false);
    let left = rotation.request(&current).unwrap();
    let result = rotate(&current, left.turns);
    rotation.turn(true);
    assert!(rotation.install(&mut current, left, result).is_none());
    assert!(rotation.request(&current).is_none());
}

#[test]
fn navigation_invalidates_old_pixels_and_a_failed_turn_is_retryable() {
    let mut rotation = Rotation::default();
    let old = picture();
    rotation.turn(true);
    let stale = rotation.request(&old).unwrap();
    let mut reopened = picture();
    let id = reopened.id;
    rotation = Rotation::default();
    assert!(rotation.request(&reopened).is_none());
    rotation.turn(true);
    let next = rotation.request(&reopened).unwrap();
    assert!(
        rotation
            .install(&mut reopened, stale, rotate(&old, 1))
            .is_none()
    );
    assert_eq!(rotation.request(&reopened), Some(next));
    assert!(
        rotation
            .install(&mut reopened, next, Err("failed".into()))
            .is_none()
    );
    assert_eq!(reopened.id, id);
    assert!(rotation.failed);
    assert!(rotation.request(&reopened).is_none());
    rotation.turn(false);
    assert!(!rotation.failed);
    assert_eq!(rotation.request(&reopened).unwrap().turns, 3);
}

#[test]
fn shortcuts_leave_navigation_and_modified_keys_alone() {
    for (key, command) in [
        ("1", Some(Command::Actual)),
        ("r", Some(Command::Right)),
        ("shift-r", Some(Command::Left)),
        ("shift-1", None),
        ("ctrl-r", None),
        ("alt-r", None),
        ("cmd-1", None),
        ("fn-r", None),
        ("0", None),
        ("left", None),
        ("right", None),
    ] {
        assert_eq!(Command::key(&Keystroke::parse(key).unwrap()), command);
    }
}
