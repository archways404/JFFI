use super::{Console, DEFAULT_HEIGHT, Dock, panel};
use crate::{
    settings::Zoom,
    window_frame::{self, Frame, Rect},
};
use gpui::{App, Task, Window};

#[derive(Default)]
pub(super) struct Expansion {
    change: Option<Change>,
    pending: Option<Task<()>>,
    pub(super) fitted: Option<(Dock, f32)>,
}

#[derive(Clone, Copy)]
struct Change {
    before: Rect,
    after: Rect,
    work: Rect,
}

impl Change {
    // Don't undo a manual move, resize, or change of display. AppKit may
    // snap a fractional origin to a nearby backing pixel.
    fn restore(&self, current: Rect, work: Rect) -> Option<Rect> {
        (self.work == work
            && [
                current.x - self.after.x,
                current.y - self.after.y,
                current.width - self.after.width,
                current.height - self.after.height,
            ]
            .iter()
            .all(|n| n.abs() < 1.))
        .then_some(self.before)
    }
}

fn grow(base: Rect, work: Rect, dock: Dock, requested: f64) -> (Rect, f64) {
    let mut next = base;
    let available = if dock == Dock::Bottom {
        work.height - base.height
    } else {
        work.width - base.width
    };
    let amount = requested.round().min(available).max(0.);
    if amount == 0. {
        return (base, 0.);
    }
    // Preserve the explorer's on-screen coordinates if the chosen edge is
    // clear. Move only along that axis when we meet the menu bar or Dock.
    if dock == Dock::Bottom {
        next.height += amount;
        next.y = base
            .y
            .clamp(work.y, work.y + (work.height - next.height).max(0.));
    } else {
        next.width += amount;
        let x = if dock == Dock::Left {
            base.x - amount
        } else {
            base.x
        };
        next.x = x.clamp(work.x, work.x + (work.width - next.width).max(0.));
    }
    (next, amount)
}

impl Console {
    pub(super) fn fit_window(
        &mut self,
        preferred: Dock,
        expand: bool,
        zoom: Zoom,
        w: &Window,
        cx: &App,
    ) {
        let state = &mut self.expansion;
        state.pending = None;
        state.fitted = None;
        let prior = state.change.take();
        if (!self.open || !expand) && prior.is_none() || w.is_fullscreen() {
            return;
        }
        let Some(Frame {
            bounds,
            work,
            scale,
            apply,
        }) = window_frame::read(w)
        else {
            return;
        };
        let original = prior.and_then(|change| change.restore(bounds, work));
        if original.is_none() && w.is_maximized() {
            return;
        }
        let base = original.unwrap_or(bounds);
        let mut target = base;
        if self.open && expand {
            let unit = scale * f64::from(zoom.scale(1.));
            // Include the desktop frame in monitor maths but use the actual
            // client area to decide whether a side panel would fit.
            let chrome = bounds.width - f64::from(w.viewport_size().width.as_f32()) * scale;
            let fit_width = (work.width - chrome) / unit;
            let edge = if fit_width < f64::from(panel::MIN_WIDTH + panel::MIN_FILES) {
                Dock::Bottom
            } else {
                preferred
            };
            let requested = match edge {
                Dock::Bottom => self.height.unwrap_or(DEFAULT_HEIGHT),
                Dock::Left | Dock::Right => self.width.unwrap_or(panel::DEFAULT_WIDTH),
            };
            let (after, growth) = grow(base, work, edge, f64::from(requested) * unit);
            if growth > 0. {
                state.change = Some(Change {
                    before: base,
                    after,
                    work,
                });
                // A slightly smaller panel may still leave the original content
                // intact. The UI enforces a usable minimum on small monitors.
                state.fitted = Some((edge, (growth / unit) as f32));
                target = after;
            }
        }
        if target != bounds {
            // Like GPUI's platform resize, run outside the current input
            // callback. Native frame changes synchronously notify GPUI.
            state.pending = Some(cx.foreground_executor().spawn(async move {
                apply(target);
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Change, Dock, Rect, grow};
    const WORK: Rect = Rect {
        x: -1800.,
        y: -900.,
        width: 1800.,
        height: 900.,
    };
    const BASE: Rect = Rect {
        x: -1400.,
        y: -820.,
        width: 960.,
        height: 560.,
    };

    #[test]
    fn growth_preserves_file_coordinates_and_can_be_reversed_on_another_monitor() {
        for edge in Dock::ALL {
            let (after, amount) = grow(BASE, WORK, edge, 248.);
            assert_eq!(amount, 248.);
            assert_eq!(after.y, BASE.y);
            assert_eq!(
                after.x + if edge == Dock::Left { amount } else { 0. },
                BASE.x
            );
            if edge == Dock::Bottom {
                assert_eq!(after.height, BASE.height + amount);
                assert_eq!(after.width, BASE.width);
            } else {
                assert_eq!(after.width, BASE.width + amount);
                assert_eq!(after.height, BASE.height);
            }
            let change = Change {
                before: BASE,
                after,
                work: WORK,
            };
            assert_eq!(change.restore(after, WORK), Some(BASE));
            assert_eq!(
                change.restore(
                    Rect {
                        width: after.width - 80.,
                        ..after
                    },
                    WORK
                ),
                None
            );
            assert_eq!(
                change.restore(
                    Rect {
                        x: after.x + 100.,
                        ..after
                    },
                    WORK
                ),
                None
            );
            assert_eq!(change.restore(after, Rect { x: 0., ..WORK }), None);
        }
    }

    #[test]
    fn growth_shifts_only_as_needed_and_never_exceeds_available_space() {
        let (_, amount) = grow(WORK, WORK, Dock::Bottom, 240.);
        assert_eq!(amount, 0.);
        let (shifted, amount) = grow(Rect { y: -600., ..BASE }, WORK, Dock::Bottom, 240.);
        assert_eq!(amount, 240.);
        assert_eq!(shifted.y, -800.);
        let (left, _) = grow(Rect { x: -1790., ..BASE }, WORK, Dock::Left, 320.);
        assert_eq!(left.x, -1800.);
        let (right, _) = grow(Rect { x: -970., ..BASE }, WORK, Dock::Right, 320.);
        assert_eq!(right.x + right.width, 0.);
        let (clamped, amount) = grow(BASE, WORK, Dock::Right, 999.);
        assert_eq!(amount, WORK.width - BASE.width);
        assert_eq!(clamped.width, WORK.width);
    }
}
