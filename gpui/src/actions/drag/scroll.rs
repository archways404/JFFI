use super::*;
use std::time::Instant;

#[cfg(test)]
mod tests;

// GPUI owns a single drag across all windows, but each window caches its
// own mouse position. Only the window receiving the drag can scroll.
struct FileDrag {
    window: WindowId,
    label: Option<WeakEntity<DragLabel>>,
}

impl Global for FileDrag {}

#[cfg(windows)]
fn external_in(window: WindowId, cx: &App) -> bool {
    cx.try_global::<FileDrag>()
        .is_some_and(|drag| drag.window == window && drag.label.is_none())
}

fn active(window: WindowId, cx: &App) -> Option<&FileDrag> {
    if !cx.has_active_drag() {
        return None;
    }
    cx.try_global::<FileDrag>().filter(|drag| {
        drag.window == window
            && drag
                .label
                .as_ref()
                .is_none_or(|label| label.upgrade().is_some())
    })
}

pub(super) fn begin(label: &Entity<DragLabel>, w: &Window, cx: &mut App) {
    cx.set_global(FileDrag {
        window: w.window_handle().window_id(),
        label: Some(label.downgrade()),
    });
}

pub(super) fn track_window(shell: Div, window: WindowId, cx: &App) -> Div {
    // A native drop target can receive OLE drag events without being the
    // active window or receiving a regular mouse-enter event.
    #[cfg(windows)]
    let shell = shell.on_drag_move(|_: &DragMoveEvent<ExternalPaths>, w, cx| {
        let window = w.window_handle().window_id();
        if !external_in(window, cx) {
            cx.set_global(FileDrag {
                window,
                label: None,
            });
        }
    });
    let Some(drag) = active(window, cx) else {
        return shell;
    };
    if let Some(label) = drag.label.clone() {
        return shell.capture_key_down(move |e: &KeyDownEvent, w, cx| {
            if e.keystroke.key == "escape" && label.upgrade().is_some() && cx.stop_active_drag(w) {
                cx.stop_propagation();
            }
        });
    }
    #[cfg(windows)]
    let shell = shell
        .capture_any_mouse_up(|_, w, cx| end_external(w, cx))
        .on_file_drop_exit(|_, w, cx| end_external(w, cx));
    shell
}

#[cfg(windows)]
fn end_external(w: &Window, cx: &mut App) {
    if external_in(w.window_handle().window_id(), cx) {
        cx.remove_global::<FileDrag>();
    }
}

fn speed(bounds: Bounds<Pixels>, pointer: Point<Pixels>, offset: Pixels, limit: Pixels) -> f32 {
    // Prepending shifts the offset before the next layout raises the limit.
    // Let that layout finish instead of snapping back to the old limit.
    if !bounds.contains(&pointer) || limit <= px(0.) || offset < -limit || offset > px(0.) {
        return 0.;
    }
    let edge = (f32::from(bounds.size.height) / 3.).min(40.);
    let ramp = |distance: Pixels| (1. - f32::from(distance) / edge).max(0.).powi(2);
    let velocity = 850. * (ramp(pointer.y - bounds.top()) - ramp(bounds.bottom() - pointer.y));
    if velocity > 0. && offset < px(0.) || velocity < 0. && offset > -limit {
        velocity
    } else {
        0.
    }
}

struct Motion {
    last: Instant,
    remainder: f64,
}

impl Motion {
    fn new(now: Instant) -> Self {
        Self {
            last: now,
            remainder: 0.,
        }
    }

    fn advance(&mut self, offset: Pixels, limit: Pixels, speed: f32, now: Instant) -> Pixels {
        let last = std::mem::replace(&mut self.last, now);
        // GPUI stores f32 offsets. A slow step deep in a long list can be
        // smaller than the spacing between two representable offsets.
        let dy = f64::from(speed) * (now - last).as_secs_f64().min(0.04);
        let y = (offset.to_f64() + self.remainder + dy).clamp(-limit.to_f64(), 0.);
        let rounded = Pixels::from(y);
        self.remainder = y - rounded.to_f64();
        rounded
    }
}

// Only a typed, hovered listing reaches this callback. GPUI has already
// measured the uniform list, including any newly prepended/appended page.
fn hover(pane: &WeakEntity<Explorer>, w: &mut Window, cx: &mut App) {
    let Some(view) = pane.upgrade() else { return };
    let this = view.read(cx);
    let handle = this.scroll.0.borrow().base_handle.clone();
    if speed(
        handle.bounds(),
        w.mouse_position(),
        handle.offset().y,
        handle.max_offset().y,
    ) == 0.
    {
        return;
    }
    this.smooth.cancel_files();
    let generation = this.generation;
    let pane = pane.clone();
    // Keep the clock only across consecutive edge frames in this pane.
    // Move before the next layout so the painted rows and drop hitboxes agree.
    let motion = w.use_keyed_state(("file-drag", view.entity_id()), cx, |_, _| {
        Motion::new(Instant::now())
    });
    w.on_next_frame(move |w, cx| {
        let Some(view) = pane.upgrade() else { return };
        let this = view.read(cx);
        if this.generation != generation || !this.can_scroll_drag(cx) {
            return;
        }
        let mut offset = handle.offset();
        let limit = handle.max_offset().y;
        let velocity = speed(handle.bounds(), w.mouse_position(), offset.y, limit);
        if velocity == 0. {
            return;
        }
        offset.y = motion.update(cx, |motion, _| {
            motion.advance(offset.y, limit, velocity, Instant::now())
        });
        handle.set_offset(offset);
        cx.notify(view.entity_id());
    });
}

impl Explorer {
    fn can_scroll_drag(&self, cx: &App) -> bool {
        active(self.window_handle.window_id(), cx).is_some()
            && !self.rows.is_empty()
            && !self.at_home()
            && self.edit.is_none()
            && self.operation.is_none()
    }

    pub(super) fn scroll_on_file_drag(
        &self,
        area: Stateful<Div>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        if !self.can_scroll_drag(cx) {
            return area;
        }
        let pane = cx.weak_entity();
        let area = area.drag_over::<DragItems>(move |s, items, w, cx| {
            if items.payload().is_some() {
                hover(&pane, w, cx);
            }
            s
        });
        #[cfg(windows)]
        let area = {
            let pane = cx.weak_entity();
            area.drag_over::<ExternalPaths>(move |s, files, w, cx| {
                if !files.paths().is_empty() {
                    hover(&pane, w, cx);
                }
                s
            })
        };
        area
    }
}
