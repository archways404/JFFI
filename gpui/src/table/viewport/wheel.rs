//! Keep a fast wheel or trackpad gesture in full-list coordinates when it
//! would otherwise stop at the edge of the resident window.
use super::*;

fn destination(current: f64, pending: f64, delta: f64, bottom: f64) -> f64 {
    let extra = if pending.signum() == delta.signum() {
        pending
    } else {
        0.
    };
    (current + extra + delta).clamp(0., bottom.max(0.))
}

impl Explorer {
    pub(crate) fn scroll_files(
        &mut self,
        delta: Pixels,
        immediate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let handle = self.scroll.0.borrow().base_handle.clone();
        let queued = self.page_keys.target.goal.take();
        if queued.is_some() {
            cx.notify();
        }
        if (self.more || self.query.offset > 0)
            && self.pending_selection.is_none()
            && self.edit.is_none()
            && !self.selecting_box()
            && !self.preview_open()
        {
            let g = self.geometry();
            let start = g.origin();
            let top = start - handle.offset().y.to_f64();
            let viewport = handle.bounds().size.height.to_f64();
            let pending = match queued {
                Some(goal) if goal.wheel => goal.y(g.columns, g.height) - top,
                _ if immediate => 0.,
                _ => f64::from(self.smooth.pending_down() - self.smooth.pending_up()),
            };
            let bottom = if self.listing_total().is_some() {
                g.height() - viewport
            } else {
                // Don't lose a flick during the first count, or let a bad
                // input value cause an unbounded sequence of fallback reads.
                g.height() - viewport + (MAX_BATCH / g.columns) as f64 * f64::from(g.height)
            };
            let target = destination(top, pending, -delta.to_f64(), bottom);
            let mut goal = Goal::from_y(target, g.columns, g.height);
            let visible = g.visible(goal, viewport);
            if target < start
                || target > start + handle.max_offset().y.to_f64() + 0.01
                || visible.start < g.start
                || visible.end > g.start + self.window_len()
            {
                self.smooth.cancel_files();
                goal.wheel = true;
                self.page_keys.target.goal.set(Some(goal));
                cx.notify();
                return true;
            }
        }
        self.smooth.scroll(
            ("files", Axis::Vertical),
            &handle,
            delta,
            immediate,
            window,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::destination;

    #[test]
    fn large_deltas_accumulate_until_the_real_end_or_a_reversal() {
        assert_eq!(destination(300., 8500.5, 1200., 80_000.), 10_000.5);
        assert_eq!(destination(300., 8500.5, -12., 80_000.), 288.);
        assert_eq!(destination(300., -200., 30., 80_000.), 330.);
        assert_eq!(destination(300., -200., -120., 80_000.), 0.);
        assert_eq!(destination(300., 8000., 900., 8500.), 8500.);
        assert_eq!(destination(0., 0., 40., -123.), 0.);
        assert_eq!(
            destination(72_000_000., 0.25, 0.25, 75_000_000.),
            72_000_000.5
        );
    }
}
