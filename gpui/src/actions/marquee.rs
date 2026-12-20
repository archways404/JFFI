//! Selection stays virtual until mouse-up. The cursor, anchor and selected
//! keys are untouched during a drag, so Escape also works across page loads.
use super::*;

#[cfg(test)]
mod tests;
use std::ops::Range;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Replace,
    Add,
    Toggle,
}

impl Mode {
    fn apply(self, selected: bool, hit: bool) -> bool {
        match self {
            Self::Replace => hit,
            Self::Add => selected || hit,
            Self::Toggle => selected != hit,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Press {
    at: Point<Pixels>,
    mode: Mode,
}

#[derive(Clone, PartialEq, Eq, Default)]
struct Cells {
    lines: Range<usize>,
    cols: Range<usize>,
    stride: usize,
    leading: usize,
    len: usize,
}

fn intersecting(a: f32, b: f32, step: f32, gap: f32, count: usize) -> Range<usize> {
    let low = a.min(b);
    let high = a.max(b).max(low + 0.5);
    let first = ((low + gap) / step).floor().max(0.) as usize;
    let end = (((high - gap) / step).ceil().max(0.) as usize).min(count);
    first.min(end)..end
}

impl Cells {
    fn hit(&self, i: usize) -> bool {
        let slot = i + self.leading;
        i < self.len
            && self.lines.contains(&(slot / self.stride))
            && self.cols.contains(&(slot % self.stride))
    }

    fn line(&self, line: usize) -> Range<usize> {
        let start = line * self.stride;
        let local = |col: usize| (start + col).saturating_sub(self.leading).min(self.len);
        local(self.cols.start)..local(self.cols.end)
    }

    fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.lines.clone().flat_map(|line| self.line(line))
    }

    fn count(&self) -> usize {
        if self.lines.is_empty() || self.cols.is_empty() {
            return 0;
        }
        let first = self.line(self.lines.start).len();
        if self.lines.len() == 1 {
            return first;
        }
        first + (self.lines.len() - 2) * self.cols.len() + self.line(self.lines.end - 1).len()
    }

    // Either edge can be partial after switching the number of columns.
    fn corner(&self, bottom: bool, right: bool) -> Option<usize> {
        if self.cols.is_empty() {
            return None;
        }
        let mut ranges = self.lines.clone().map(|line| self.line(line));
        let mut edge = if bottom {
            ranges.rfind(|range| !range.is_empty())
        } else {
            ranges.find(|range| !range.is_empty())
        }?;
        if right { edge.next_back() } else { edge.next() }
    }

    fn preview_count(&self, mode: Mode, rows: &[Entry], selected: &HashSet<Key>) -> usize {
        let n = self.count();
        if mode == Mode::Replace || selected.is_empty() {
            return n;
        }
        let common = self
            .indices()
            .filter(|&i| selected.contains(&key(&rows[i])))
            .count();
        selected.len() + n
            - if mode == Mode::Toggle {
                2 * common
            } else {
                common
            }
    }
}

pub(super) struct Marquee {
    drag: EntityId,
    press: Press,
    end: Point<Pixels>,
    cells: Cells,
    visible: Bounds<Pixels>,
    count: usize,
    last_frame: Instant,
}

impl Marquee {
    pub(super) fn selected(&self, i: usize, selected: bool) -> bool {
        self.press.mode.apply(selected, self.cells.hit(i))
    }

    fn update(
        &mut self,
        handle: &ScrollHandle,
        pointer: Point<Pixels>,
        grid: Grid,
        rows: &[Entry],
        selected: &HashSet<Key>,
    ) {
        let size = handle.bounds().size;
        let offset = handle.offset();
        let start = self.press.at;
        let end = clamped(pointer - handle.bounds().origin, size) - offset;
        self.end = end;
        let a = clamped(start + offset, size);
        let b = clamped(end + offset, size);
        let left = a.x.min(b.x);
        let top = a.y.min(b.y);
        self.visible = Bounds::from_corners(point(left, top), point(a.x.max(b.x), a.y.max(b.y)));
        let cells = grid.hits(start, end, rows.len());
        if cells != self.cells {
            self.count = cells.preview_count(self.press.mode, rows, selected);
            self.cells = cells;
        }
    }

    fn commit(self, actions: &mut FileActions, cursor: &mut Option<usize>, rows: &[Entry]) {
        let mode = self.press.mode;
        let cells = self.cells;
        actions.selection_changed();
        if mode == Mode::Replace {
            actions.selected.clear();
            actions.anchor = None;
            *cursor = None;
        }
        for i in cells.indices() {
            let id = key(&rows[i]);
            if !actions.selected.insert(id) && mode == Mode::Toggle {
                actions.selected.remove(&id);
            }
        }
        let down = self.end.y >= self.press.at.y;
        let right = self.end.x >= self.press.at.x;
        if let Some(i) = cells.corner(down, right) {
            *cursor = Some(i);
            if mode != Mode::Add || actions.anchor.is_none() {
                actions.anchor = cells.corner(!down, !right).map(|from| key(&rows[from]));
            }
        }
    }
}

fn clamped(at: Point<Pixels>, bounds: Size<Pixels>) -> Point<Pixels> {
    point(
        at.x.max(px(0.)).min(bounds.width),
        at.y.max(px(0.)).min(bounds.height),
    )
}

struct Grid {
    gallery: bool,
    cols: usize,
    leading: usize,
    height: f32,
    width: f32,
}

impl Grid {
    fn hits(&self, a: Point<Pixels>, b: Point<Pixels>, len: usize) -> Cells {
        let (cols, gap) = if self.gallery {
            // Eight pixels outside the grid and four around each card.
            let step = (self.width - 16.).max(1.) / self.cols as f32;
            (
                intersecting(
                    f32::from(a.x) - 8.,
                    f32::from(b.x) - 8.,
                    step,
                    4.,
                    self.cols,
                ),
                4.,
            )
        } else {
            (0..1, 0.)
        };
        Cells {
            lines: intersecting(
                a.y.into(),
                b.y.into(),
                self.height,
                gap,
                (len + self.leading).div_ceil(self.cols),
            ),
            cols,
            stride: self.cols,
            leading: self.leading,
            len,
        }
    }
}

// Accelerate towards either edge and cap the speed when dragging outside.
fn edge_speed(bounds: Bounds<Pixels>, pointer: Point<Pixels>) -> f32 {
    if pointer.x < bounds.left() - px(16.) || pointer.x > bounds.right() + px(16.) {
        return 0.;
    }
    let edge = (f32::from(bounds.size.height) / 3.).clamp(1., 40.);
    let ramp = |distance: Pixels| (1. - f32::from(distance) / edge).clamp(0., 1.4).powi(2);
    850. * (ramp(pointer.y - bounds.top()) - ramp(bounds.bottom() - pointer.y))
}

struct BoxDrag;

impl Explorer {
    pub(crate) fn selecting_box(&self) -> bool {
        self.actions.marquee.is_some()
    }

    pub(crate) fn cancel_box(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.actions.marquee.take().is_some() {
            cx.stop_active_drag(w);
            cx.notify();
        }
    }

    pub(crate) fn shift_box(&mut self, count: usize, shift: Pixels) {
        let grid = self.listing_lines();
        if let Some(band) = &mut self.actions.marquee {
            band.press.at.y += shift;
            band.end.y += shift;
            let lines = grid.line(count);
            band.cells.leading = grid.leading;
            band.cells.lines.start += lines;
            band.cells.lines.end += lines;
            band.cells.len += count;
        }
    }

    pub(crate) fn box_source(&self, area: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        if self.rows.is_empty() || self.edit.is_some() {
            return area;
        }
        let pane = cx.weak_entity();
        area.on_drag(BoxDrag, move |_, _, w, cx| {
            let owner = pane.clone();
            let preview = cx.new(|cx| {
                let id = cx.entity_id();
                cx.on_release(move |_: &mut EmptyView, cx| {
                    // Also handles mouse-up outside the pane.
                    cx.defer(move |cx| {
                        let _ = owner.update(cx, |pane, cx| {
                            if pane.actions.marquee.as_ref().is_some_and(|b| b.drag == id) {
                                pane.finish_box(cx);
                            }
                        });
                    });
                })
                .detach();
                EmptyView
            });
            let _ = pane.update(cx, |this, cx| {
                let Some(press) = this.actions.press.take() else {
                    return;
                };
                this.pending_selection = None;
                this.info = None;
                this.info_timer = None;
                this.cancel_typeahead();
                this.smooth.cancel_files();
                this.focus.focus(w, cx);
                this.actions.marquee = Some(Marquee {
                    drag: preview.entity_id(),
                    press,
                    end: press.at,
                    cells: Cells::default(),
                    visible: Bounds::default(),
                    count: 0,
                    last_frame: Instant::now(),
                });
                this.update_box(w, false);
                cx.notify();
            });
            preview
        })
    }

    pub(super) fn box_surface(&self, area: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        self.box_source(area, cx)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, _| {
                    let state = this.scroll.0.borrow();
                    let handle = &state.base_handle;
                    this.actions.press = handle.bounds().contains(&e.position).then(|| Press {
                        at: e.position - handle.bounds().origin - handle.offset(),
                        mode: if e.modifiers.control || e.modifiers.platform {
                            Mode::Toggle
                        } else if e.modifiers.shift {
                            Mode::Add
                        } else {
                            Mode::Replace
                        },
                    });
                }),
            )
            .on_drag_move(cx.listener(|this, _: &DragMoveEvent<BoxDrag>, _, cx| {
                if this.selecting_box() {
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|this, _: &BoxDrag, w, cx| {
                this.update_box(w, false);
                this.finish_box(cx);
            }))
    }

    fn finish_box(&mut self, cx: &mut Context<Self>) {
        if let Some(band) = self.actions.marquee.take() {
            let span = self.window_range();
            let replace = band.press.mode == Mode::Replace;
            let mut cursor = None;
            band.commit(&mut self.actions, &mut cursor, &self.rows[span.clone()]);
            if replace || cursor.is_some() {
                self.selected = cursor.map(|i| span.start + i);
            }
            cx.notify();
        }
    }

    pub(crate) fn update_box(&mut self, w: &mut Window, scroll: bool) {
        if !self.selecting_box() {
            return;
        }
        let handle = self.scroll.0.borrow().base_handle.clone();
        let grid = Grid {
            gallery: self.gallery,
            cols: self.gallery_cols.max(1),
            leading: self.listing_lines().leading,
            height: self.listing_height(),
            width: handle.bounds().size.width.into(),
        };
        let span = self.window_range();
        let band = self.actions.marquee.as_mut().unwrap();
        let pointer = w.mouse_position();
        if scroll {
            let speed = edge_speed(handle.bounds(), pointer);
            let now = Instant::now();
            let dt = (now - band.last_frame).as_secs_f32().min(0.04);
            band.last_frame = now;
            if speed != 0. {
                let mut offset = handle.offset();
                let y = (offset.y + px(speed * dt)).clamp(-handle.max_offset().y, px(0.));
                if offset.y != y {
                    offset.y = y;
                    handle.set_offset(offset);
                    w.request_animation_frame();
                }
            }
        }
        band.update(
            &handle,
            pointer,
            grid,
            &self.rows[span],
            &self.actions.selected,
        );
    }

    pub(crate) fn box_overlay(&self) -> Option<Div> {
        let bounds = self.actions.marquee.as_ref()?.visible;
        let color = self.palette().accent << 8;
        Some(
            div()
                .absolute()
                .left(bounds.left())
                .top(bounds.top())
                .w(bounds.size.width.max(px(1.)))
                .h(bounds.size.height.max(px(1.)))
                .border_1()
                .border_color(rgba(color | 0xb0))
                .bg(rgba(color | 0x20))
                .rounded(px(3.)),
        )
    }

    pub(crate) fn box_status(&self) -> Option<String> {
        self.actions
            .marquee
            .as_ref()
            .map(|b| format!("{} selected · Esc to cancel", table::item_number(b.count)))
    }
}
