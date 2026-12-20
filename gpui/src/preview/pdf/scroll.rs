use super::*;
use std::time::{Duration, Instant};

// A trackpad delivers dozens of deltas, including momentum after the fingers
// lift. Turn a single page per swipe. A wheel notch or arrow is a discrete step.
#[derive(Default)]
pub(super) struct Swipe {
    last: Option<Instant>,
    distance: f32,
    turned: bool,
}

impl Swipe {
    fn turn(&mut self, phase: TouchPhase, dy: f32, edge: bool, now: Instant) -> bool {
        if matches!(phase, TouchPhase::Started | TouchPhase::Cancelled)
            || self
                .last
                .is_none_or(|t| now.duration_since(t) > Duration::from_millis(180))
        {
            *self = Self::default();
        }
        self.last = Some(now);
        if matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            self.turned = true;
        }
        if self.turned || !edge || self.distance.signum() != dy.signum() {
            self.distance = 0.;
        }
        if self.turned || !edge || !dy.is_finite() {
            return false;
        }
        self.distance += dy;
        self.turned = self.distance.abs() >= 32.;
        self.turned
    }
}

fn at_edge(offset: Pixels, limit: Pixels, delta: Pixels) -> bool {
    if delta < px(0.) {
        offset <= -limit + px(0.5)
    } else {
        offset >= px(-0.5)
    }
}

impl Explorer {
    pub(in crate::preview) fn pdf_scroll(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        if event.modifiers.modified() {
            return;
        }
        let delta = event.delta.pixel_delta(window.line_height());
        if delta.x.abs() > delta.y.abs() {
            if let Some(dialog) = &self.preview.dialog {
                let scroll = &dialog.zoom.scroll;
                scroll.set_offset(scroll.offset() + point(delta.x, px(0.)));
                cx.notify();
            }
            return;
        }
        self.scroll_document(
            delta.y,
            event.delta.precise().then_some(event.touch_phase),
            window,
            cx,
        );
    }

    pub(in crate::preview) fn scroll_document(
        &mut self,
        dy: Pixels,
        phase: Option<TouchPhase>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = &mut self.preview.dialog else {
            return;
        };
        let Some(Ok(Content::Pdf { page, total, .. })) = &dialog.result else {
            return;
        };
        let scroll = &dialog.zoom.scroll;
        let edge = at_edge(scroll.offset().y, scroll.max_offset().y, dy);
        let turn = phase.map_or(edge, |phase| {
            dialog
                .page
                .swipe
                .turn(phase, dy.into(), edge, Instant::now())
        });
        if dy == px(0.) || dialog.page.pending.is_some() {
            return;
        }
        dialog.zoom.cancel_gesture();
        if !edge {
            self.smooth.scroll(
                ("preview-body", Axis::Vertical),
                &dialog.zoom.scroll,
                dy,
                phase.is_some() || self.settings.reduce_motion || cx.reduce_motion(),
                window,
                cx,
            );
        } else if turn {
            let previous = dy > px(0.);
            let direction = if previous { "pageup" } else { "pagedown" };
            if let Some(number) = destination(direction, *page, *total) {
                self.preview_page(number, previous, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, Instant, Swipe, TouchPhase, at_edge, px};

    #[test]
    fn one_turn_per_swipe_including_momentum_and_quick_reversal() {
        let mut swipe = Swipe::default();
        let start = Instant::now();
        let mut step =
            |phase, d, edge, ms| swipe.turn(phase, d, edge, start + Duration::from_millis(ms));
        assert!(!step(TouchPhase::Started, -2., true, 0));
        assert!(!step(TouchPhase::Moved, -22., true, 10));
        assert!(step(TouchPhase::Moved, -12., true, 20));
        assert!(!step(TouchPhase::Moved, -70., true, 30));
        assert!(!step(TouchPhase::Ended, 0., true, 40));
        assert!(!step(TouchPhase::Moved, -80., true, 50));
        assert!(step(TouchPhase::Started, 50., true, 60));
        assert!(!step(TouchPhase::Moved, 50., true, 100));
        assert!(step(TouchPhase::Moved, 50., true, 400));
    }

    #[test]
    fn short_drifts_and_scrolls_within_the_page_do_not_trigger_a_turn() {
        let mut swipe = Swipe::default();
        let now = Instant::now();
        assert!(!swipe.turn(TouchPhase::Moved, -100., false, now));
        assert!(!swipe.turn(TouchPhase::Moved, -12., true, now));
        assert!(!swipe.turn(TouchPhase::Moved, 24., true, now));
        assert!(!swipe.turn(TouchPhase::Cancelled, 100., true, now));
        assert!(!swipe.turn(TouchPhase::Moved, 200., true, now));
        for dy in [px(-1.), px(1.)] {
            assert!(at_edge(px(0.), px(0.), dy));
            assert!(!at_edge(px(-45.), px(100.), dy));
        }
        assert!(at_edge(px(-99.9), px(100.), px(-1.)));
        assert!(!at_edge(px(-99.9), px(100.), px(1.)));
        assert!(at_edge(px(0.), px(100.), px(1.)));
    }
}
