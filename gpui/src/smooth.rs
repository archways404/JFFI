use super::*;
use std::{cell::RefCell, collections::HashMap, time::Instant};

type Key = &'static str;

#[derive(Default)]
pub(crate) struct Smooth {
    handles: RefCell<HashMap<Key, ScrollHandle>>,
    active: RefCell<HashMap<Key, Flight>>,
    scheduled: bool,
}

struct Flight {
    handle: ScrollHandle,
    axis: Axis,
    position: Pixels,
    target: Pixels,
    last: Instant,
}

fn destination(current: Pixels, pending: Option<Pixels>, delta: Pixels, limit: Pixels) -> Pixels {
    // Reversing the wheel should take effect without paying off queued distance.
    let base = pending
        .filter(|end| (*end > current) == (delta > px(0.)))
        .unwrap_or(current);
    (base + delta).clamp(-limit, px(0.))
}

fn advance(current: Pixels, target: Pixels, seconds: f32) -> Pixels {
    // Exponential decay with a 46 ms time constant, independent of display refresh.
    // A missed compositor callback should not consume the entire animation in
    // one jump. Keep the requested destination and ease the remaining distance.
    let step = seconds.min(1. / 30.);
    let next = target + (current - target) * (-step / 0.046).exp();
    if (target - next).abs() < px(0.25) || (seconds > 0. && next == current) {
        target
    } else {
        next
    }
}

fn immediate_input(delta: ScrollDelta, reduced: bool) -> bool {
    reduced || delta.precise()
}

fn distance(delta: ScrollDelta, axis: Axis, line: Pixels) -> Pixels {
    let d = delta.pixel_delta(line);
    // Standalone horizontal strips accept a vertical wheel too.
    if axis == Axis::Horizontal && d.x == px(0.) {
        d.y
    } else {
        d.along(axis)
    }
}

impl Smooth {
    pub fn reset(&self, key: Key) {
        self.active.borrow_mut().remove(key);
        self.handles.borrow_mut().remove(key);
    }

    pub fn pending_down(&self) -> f32 {
        self.active.borrow().get("files").map_or(0., |flight| {
            f32::from(flight.position - flight.target).max(0.)
        })
    }

    pub fn pending_up(&self) -> f32 {
        self.active.borrow().get("files").map_or(0., |flight| {
            f32::from(flight.target - flight.position).max(0.)
        })
    }

    pub fn shift_files(&self, distance: Pixels) {
        if let Some(flight) = self.active.borrow_mut().get_mut("files") {
            flight.position -= distance;
            flight.target -= distance;
        }
    }

    pub fn cancel_files(&self) {
        self.active.borrow_mut().remove("files");
    }

    pub fn vertical(&self, key: Key, el: Stateful<Div>, cx: &Context<Explorer>) -> Stateful<Div> {
        self.panel(key, Axis::Vertical, el, cx)
    }

    /// Keep the system scrollbar outside the scrolling content so it stays
    /// reachable as the user tabs or wheels through a long form.
    pub fn vertical_with_scrollbar(
        &self,
        key: Key,
        el: Stateful<Div>,
        cx: &Context<Explorer>,
    ) -> Div {
        use gpui_component::scroll::ScrollableElement;
        let handle = self.handles.borrow_mut().entry(key).or_default().clone();
        let area = self.bind(
            key,
            Axis::Vertical,
            el.track_scroll(&handle),
            handle.clone(),
            cx,
        );
        div()
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            .child(area)
            .vertical_scrollbar(&handle)
    }

    fn panel(
        &self,
        key: Key,
        axis: Axis,
        el: Stateful<Div>,
        cx: &Context<Explorer>,
    ) -> Stateful<Div> {
        let handle = self.handles.borrow_mut().entry(key).or_default().clone();
        // Hidden overflow bypasses GPUI's default focus scrolling along with
        // wheel input. Reveal newly focused controls on Tab and arrow keys.
        let el = gpui_component::scroll::Scrollbar::bind_scroll_parent(
            el.track_scroll(&handle),
            std::rc::Rc::new(handle.clone()),
            axis.into(),
        );
        self.bind(key, axis, el, handle, cx)
    }

    pub fn bind<E: InteractiveElement + Styled>(
        &self,
        key: Key,
        axis: Axis,
        el: E,
        handle: ScrollHandle,
        cx: &Context<Explorer>,
    ) -> E {
        // GPUI's built-in wheel handler runs before on_scroll. A tracked handle
        // still provides bounds, clipping and layout offsets with hidden overflow.
        el.overflow_hidden()
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| {
                if key == "files" && this.edit.is_some_and(|e| e.action == EditAction::Rename) {
                    // A virtual row can't keep keyboard focus once it leaves the viewport.
                    cx.stop_propagation();
                    return;
                }
                if key == "files" && this.selecting_box() {
                    this.cancel_scroll_target();
                    let delta = distance(event.delta, axis, window.line_height());
                    this.smooth
                        .scroll((key, axis), &handle, delta, true, window, cx);
                    cx.stop_propagation();
                    return;
                }
                if key == "files" && this.zoom_files(event, window, cx) {
                    this.cancel_scroll_target();
                    cx.stop_propagation();
                    return;
                }
                let delta = distance(event.delta, axis, window.line_height());
                if delta == px(0.) {
                    return;
                }
                let immediate = immediate_input(
                    event.delta,
                    this.settings.reduce_motion || cx.reduce_motion(),
                );
                let consumed = if key == "files" {
                    this.scroll_files(delta, immediate, window, cx)
                } else {
                    this.smooth
                        .scroll((key, axis), &handle, delta, immediate, window, cx)
                };
                if consumed {
                    cx.stop_propagation();
                }
            }))
    }

    pub fn scroll(
        &mut self,
        (key, axis): (Key, Axis),
        handle: &ScrollHandle,
        delta: Pixels,
        immediate: bool,
        window: &mut Window,
        cx: &mut Context<Explorer>,
    ) -> bool {
        let limit = handle.max_offset().along(axis);
        let offset = handle.offset();
        let position = offset.along(axis);
        let active = self.active.get_mut();
        let old = active.remove(key).filter(|f| f.position == position);
        let pending = old.as_ref().filter(|_| !immediate).map(|f| f.target);
        let target = destination(position, pending, delta, limit);
        if target == position {
            return false;
        }

        if immediate {
            handle.set_offset(offset.apply_along(axis, |_| target));
            cx.notify();
        } else {
            active.insert(
                key,
                Flight {
                    handle: handle.clone(),
                    axis,
                    position,
                    target,
                    last: old.map_or_else(Instant::now, |f| f.last),
                },
            );
            self.schedule(window, cx);
        }
        true
    }

    fn schedule(&mut self, window: &mut Window, cx: &Context<Explorer>) {
        if self.scheduled {
            return;
        }
        self.scheduled = true;
        cx.on_next_frame(window, |this, window, cx| {
            let immediate = this.settings.reduce_motion || cx.reduce_motion();
            let now = Instant::now();
            let smooth = &mut this.smooth;
            smooth.scheduled = false;
            let mut changed = false;
            smooth.active.get_mut().retain(|_, f| {
                let offset = f.handle.offset();
                // A scrollbar drag or programmatic movement supersedes the wheel.
                if offset.along(f.axis) != f.position {
                    return false;
                }
                f.target = f.target.max(-f.handle.max_offset().along(f.axis));
                f.position = if immediate {
                    f.target
                } else {
                    advance(f.position, f.target, (now - f.last).as_secs_f32())
                };
                f.last = now;
                f.handle
                    .set_offset(offset.apply_along(f.axis, |_| f.position));
                changed = true;
                f.position != f.target
            });
            if changed {
                cx.notify();
            }
            if !smooth.active.get_mut().is_empty() {
                smooth.schedule(window, cx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{advance, destination, distance, immediate_input};
    use gpui::{Axis, ScrollDelta, point, px};

    #[test]
    fn elapsed_time_controls_travel_and_rest() {
        let target = px(-240.);
        for hz in [60, 120, 240, 360] {
            let at = (0..hz / 10).fold(px(0.), |pos, _| advance(pos, target, 1. / hz as f32));
            let expected = target * (1. - (-0.1_f32 / 0.046).exp());
            assert!((at - expected).abs() < px(0.001));
            assert!(target < at && at < px(0.));
            assert_eq!(
                (0..hz).fold(at, |pos, _| advance(pos, target, 1. / hz as f32)),
                target
            );
        }
    }

    #[test]
    fn late_callback_keeps_momentum_without_skipping_to_the_end() {
        let target = px(-210.);
        let after = advance(px(0.), target, 0.14);
        assert_eq!(after, advance(px(0.), target, 1. / 30.));
        assert!(after > px(-120.) && after < px(-80.));
        assert_eq!(
            (0..100).fold(after, |pos, _| advance(pos, target, 0.005)),
            target
        );
    }

    #[test]
    fn wheel_accumulates_until_reversal_and_clamps_at_both_edges() {
        let step = |queued, delta| destination(px(-50.), queued, px(delta), px(120.));
        assert_eq!(step(Some(px(-80.)), -20.), px(-100.));
        assert_eq!(step(Some(px(-80.)), 20.), px(-30.));
        assert_eq!(step(Some(px(-80.)), -80.), px(-120.));
        assert_eq!(step(None, 80.), px(0.));
        assert_eq!(destination(px(0.), None, px(-10.), px(0.)), px(0.));
    }

    #[test]
    fn precise_input_and_reduced_motion_bypass_animation() {
        let precise = ScrollDelta::Pixels(point(px(0.), px(-2.75)));
        let wheel = ScrollDelta::Lines(point(0., -3.));
        assert!(immediate_input(precise, false));
        assert!(immediate_input(wheel, true));
        assert!(!immediate_input(wheel, false));
        assert_eq!(distance(precise, Axis::Vertical, px(18.)), px(-2.75));
        assert_eq!(distance(wheel, Axis::Horizontal, px(18.)), px(-54.));
    }
}
