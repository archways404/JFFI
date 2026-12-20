//! The native list only lays out rows with data. Its scrollbar works in
//! whole-folder coordinates, including when a thumb drag skips many pages.
//! Keep the current frame interactive until a complete destination is ready.
use super::*;
use gpui_component::scroll::ScrollbarHandle;
use std::{cell::Cell, ops::Range, rc::Rc};

mod anchor;
mod pins;
mod wheel;
pub(crate) use pins::{Bookmarks, Pins};
#[cfg(test)]
mod tests;

const MARGIN: usize = 2 * PAGE;
const MAX_BATCH: usize = 900;

#[derive(Clone, Copy, PartialEq, Debug)]
struct Goal {
    first: usize,
    fraction: f32,
    wheel: bool,
}

impl Goal {
    fn from_y(y: f64, columns: usize, height: f32) -> Self {
        let line = y.max(0.) / f64::from(height);
        Self {
            first: (line.floor() as usize).saturating_mul(columns),
            fraction: line.fract() as f32,
            wheel: false,
        }
    }

    fn y(self, columns: usize, height: f32) -> f64 {
        (self.first.div_euclid(columns) as f64 + f64::from(self.fraction)) * f64::from(height)
    }
}

#[derive(Clone, Copy)]
struct Geometry {
    columns: usize,
    height: f32,
    start: usize,
    total: usize,
}

impl Geometry {
    fn height(self) -> f64 {
        self.total.div_ceil(self.columns) as f64 * f64::from(self.height)
    }

    fn origin(self) -> f64 {
        (self.start / self.columns) as f64 * f64::from(self.height)
    }

    fn top(self, goal: Goal, viewport: f64) -> f64 {
        goal.y(self.columns, self.height)
            .min((self.height() - viewport).max(0.))
    }

    fn visible(self, goal: Goal, viewport: f64) -> Range<usize> {
        let top = self.top(goal, viewport);
        let height = f64::from(self.height);
        let start = (top / height).floor() as usize * self.columns;
        let end = ((top + viewport) / height).ceil() as usize * self.columns;
        start..end.min(self.total)
    }

    // One bounded request even for a jump to the last row. Align the
    // window to complete gallery lines and keep spare rows on both sides.
    fn window(self, goal: Goal, viewport: f64) -> Range<usize> {
        let visible = self.visible(goal, viewport);
        let budget = MAX_BATCH.max(visible.len());
        let margin = MARGIN.min((budget - visible.len()) / 2);
        let size = (visible.len() + margin * 2).div_ceil(PAGE) * PAGE;
        let count = size.min(budget);
        let start = visible
            .start
            .saturating_sub(margin)
            .min(self.total.saturating_sub(count))
            / self.columns
            * self.columns;
        // Include the complete final line when the window was rounded
        // down to the grid. A short last line is valid only at the end.
        let end = (start + count).div_ceil(self.columns) * self.columns;
        start..end.min(start + budget).max(visible.end).min(self.total)
    }
}

#[derive(Default)]
pub(super) struct Target {
    goal: Rc<Cell<Option<Goal>>>,
}

impl Target {
    pub(super) fn busy(&self) -> bool {
        self.goal.get().is_some()
    }
}

#[derive(Clone)]
struct Rail {
    scroll: UniformListScrollHandle,
    geometry: Geometry,
    goal: Rc<Cell<Option<Goal>>>,
}

impl ScrollbarHandle for Rail {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.scroll.viewport_bounds()
    }

    fn content_size(&self) -> Size<Pixels> {
        let mut size = self.scroll.content_size();
        size.height = px(self.geometry.height() as f32).max(self.viewport_bounds().size.height);
        size
    }

    fn offset(&self) -> Point<Pixels> {
        let mut point = self.scroll.offset();
        let viewport = self.viewport_bounds().size.height.to_f64();
        let top = self.goal.get().map_or_else(
            || self.geometry.origin() - point.y.to_f64(),
            |goal| self.geometry.top(goal, viewport),
        );
        point.y = px(-top as f32);
        point
    }

    fn set_offset(&self, point: Point<Pixels>) {
        self.goal.set(Some(Goal::from_y(
            -point.y.to_f64(),
            self.geometry.columns,
            self.geometry.height,
        )));
    }
}

impl Explorer {
    fn geometry(&self) -> Geometry {
        let end = self.query.offset + self.window_len();
        Geometry {
            columns: self.gallery_cols.max(1),
            height: self.listing_height(),
            start: self.query.offset,
            total: self.listing_total().unwrap_or(end),
        }
    }

    pub(crate) fn visible_items(&self) -> Range<usize> {
        let handle = self.scroll.0.borrow().base_handle.clone();
        let top = (-handle.offset().y.to_f64()).max(0.);
        let viewport = handle.bounds().size.height.to_f64();
        if viewport <= 0. {
            return self.query.offset..self.query.offset;
        }
        let bottom = top + viewport;
        let lines = self.listing_lines();
        let height = f64::from(self.listing_height());
        let first = lines.first((top / height).floor() as usize);
        let end = lines
            .first((bottom / height).ceil() as usize)
            .min(self.window_len());
        self.query.offset + first.min(end)..self.query.offset + end
    }

    pub(crate) fn visible_items_label(&self) -> String {
        let visible = self.visible_items();
        if visible.is_empty() {
            return self.listing_count();
        }
        let start = item_number(visible.start + 1);
        let end = item_number(visible.end);
        let visible = if start == end {
            format!("Item {start}")
        } else {
            format!("Items {start}–{end}")
        };
        match self.listing_total() {
            Some(total) => format!("{visible} of {}", item_number(total)),
            None => format!("{visible} on screen"),
        }
    }

    pub(crate) fn file_scrollbar(&self) -> gpui_component::scroll::Scrollbar {
        use gpui_component::scroll::Scrollbar;
        if !self.more && self.query.offset == 0 {
            return Scrollbar::vertical(&self.scroll);
        }
        Scrollbar::vertical(&self.listing_handle())
    }

    pub(crate) fn listing_handle(&self) -> impl ScrollbarHandle + Clone + use<> {
        Rail {
            scroll: self.scroll.clone(),
            geometry: self.geometry(),
            goal: self.page_keys.target.goal.clone(),
        }
    }

    pub(crate) fn cancel_scroll_target(&self) {
        self.page_keys.target.goal.set(None);
    }

    // When the previous top row is past the new end, show the nearest
    // surviving entries without selecting a replacement file.
    pub(crate) fn clamp_window_start(&mut self, start: usize) {
        if start == self.query.offset {
            return;
        }
        self.query.offset = start;
        self.page_keys.total = None;
        self.scroll_to_last_line();
    }

    pub(crate) fn scroll_to_last_line(&mut self) {
        if self.page_keys.target.busy() || self.pending_selection.is_some() {
            return;
        }
        self.smooth.cancel_files();
        self.view_anchor = None;
        let last = self
            .listing_lines()
            .count(self.window_len())
            .saturating_sub(1);
        self.scroll.scroll_to_item(last, ScrollStrategy::Nearest);
    }

    fn set_viewport_top(&self, top: f64) {
        let mut state = self.scroll.0.borrow_mut();
        state.deferred_scroll_to_item = None;
        state
            .base_handle
            .set_offset(point(px(0.), px(-(top as f32))));
    }

    pub(crate) fn follow_scrollbar(&mut self, cx: &mut Context<Self>) {
        let Some(goal) = self.page_keys.target.goal.get() else {
            return;
        };
        if self.loading
            || self.edit.is_some()
            || self.renaming_many()
            || self.selecting_box()
            || self.preview_open()
            || self.pending_selection.is_some()
        {
            self.cancel_scroll_target();
            return;
        }
        self.smooth.cancel_files();
        let geometry = self.geometry();
        let viewport = self.scroll.viewport_bounds().size.height.to_f64();
        // Keep a flick that arrived before the count. Read only the next
        // batch until the exact end becomes known.
        if goal.wheel
            && self.listing_total().is_none()
            && goal.y(geometry.columns, geometry.height) + viewport > geometry.height()
        {
            if self.page_keys.failure.is_some() {
                self.cancel_scroll_target();
            } else {
                self.append_page(cx);
            }
            return;
        }
        let visible = geometry.visible(goal, viewport);
        let end = geometry.start + self.window_len();
        if visible.start >= geometry.start && visible.end <= end {
            self.set_viewport_top(geometry.top(goal, viewport) - geometry.origin());
            self.cancel_scroll_target();
            return;
        }
        if self.appending || visible.is_empty() {
            return;
        }
        self.request_window(geometry.window(goal, viewport), cx);
    }

    fn request_window(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let mut query = self.query.clone();
        query.offset = range.start;
        let generation = self.generation;
        let engine = self.engine.begin_read();
        let count = range.len();
        self.appending = true;
        let started = std::time::Instant::now();
        let task = cx.background_spawn(async move {
            let page = engine.window_entries(&mut query, count)?;
            Ok::<_, String>((query.offset, page.rows, page.total))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.appending = false;
                cx.notify();
                if let Some(intent) = this.pending_selection.take() {
                    this.cancel_scroll_target();
                    this.apply_folder_selection(intent, cx);
                    return;
                }
                let Some(goal) = this.page_keys.target.goal.get() else {
                    return;
                };
                if this.edit.is_some()
                    || this.renaming_many()
                    || this.selecting_box()
                    || this.preview_open()
                {
                    this.cancel_scroll_target();
                    return;
                }
                let geometry = this.geometry();
                let viewport = this.scroll.viewport_bounds().size.height.to_f64();
                let desired = geometry.visible(goal, viewport);
                // A thumb can cross thousands of rows during one read.
                // Coalesce all intermediate positions into the latest one.
                if desired.start < range.start || desired.end > range.end {
                    return;
                }
                this.cancel_scroll_target();
                let (start, mut rows, total) = match result {
                    Ok(page) => page,
                    Err(error) => {
                        if this.query.missing_folder(&error) {
                            this.reconcile(cx);
                        }
                        this.error = Some(error);
                        return;
                    }
                };
                this.more = rows.len() > count;
                rows.truncate(count);
                this.install_window(start, rows, cx);
                if total.is_some() || this.listing_total().is_none() {
                    this.count_page(total, cx);
                }
                let actual = this.geometry();
                this.set_viewport_top((actual.top(goal, viewport) - actual.origin()).max(0.));
                this.record_page(started.elapsed());
            });
        })
        .detach();
    }
}

// Keep at least two pages on either side of the screen. Evict in batches
// so normal scrolling doesn't reallocate or renumber rows on every frame.
fn trim_range(visible: Range<usize>, len: usize, columns: usize) -> Range<usize> {
    let margin = MARGIN.div_ceil(columns) * columns;
    let first = visible.start.saturating_sub(margin) / columns * columns;
    let end = (visible.end + margin).div_ceil(columns) * columns;
    let start = if first >= PAGE { first } else { 0 };
    let end = if end + PAGE <= len { end } else { len };
    start..end
}

impl Explorer {
    // A long Shift selection, Select All or a preview can fetch many rows
    // without another page read afterwards. Release those rows as soon as
    // they are no longer needed, even if the user stops scrolling.
    pub(crate) fn release_distant_rows(&mut self, cx: &mut Context<Self>) {
        if self.loading
            || self.appending
            || self.query.browsing()
            || self.bench.is_some()
            || self.pending_selection.is_some()
            || self.edit.is_some()
            || self.renaming_many()
            || self.preview_open()
            || self.selecting_box()
            || self.page_keys.target.busy()
        {
            return;
        }
        if self.window_len() > MAX_BATCH {
            self.trim_window(cx);
        }
        if self.page_keys.pins.empty() {
            return;
        }
        let span = self.window_range();
        let cursor = self
            .selected
            .filter(|&i| !span.contains(&i) && !self.row_selected(i));
        if self.rows.len() - span.len()
            > self.actions.selected.len() + usize::from(cursor.is_some())
        {
            self.install_window(self.query.offset, self.rows[span].to_vec(), cx);
        }
    }

    pub(in crate::table) fn trim_window(&mut self, cx: &mut Context<Self>) {
        let span = self.window_range();
        if self.query.browsing()
            || span.len() < 2 * MARGIN + PAGE
            || self.pending_selection.is_some()
            || self.edit.is_some()
            || self.renaming_many()
            || self.preview_open()
            || self.selecting_box()
            || self.page_keys.target.goal.get().is_some()
        {
            return;
        }
        let lines = self.listing_lines();
        let columns = lines.columns;
        let height = f64::from(self.listing_height());
        let state = self.scroll.0.borrow();
        let handle = state.base_handle.clone();
        let viewport = handle.bounds().size.height.to_f64();
        if viewport <= 0. || state.deferred_scroll_to_item.is_some() {
            return;
        }
        drop(state);
        let top = -handle.offset().y.to_f64();
        let first = (top / height).floor() as usize * columns;
        let end = ((top + viewport) / height).ceil() as usize * columns;
        let padded = span.len() + lines.leading;
        if first >= padded {
            return;
        }
        let slots = trim_range(first..end, padded, columns);
        let keep = slots.start.saturating_sub(lines.leading)..slots.end - lines.leading;
        if keep == (0..span.len()) {
            return;
        }
        // Never retire a Select All. Its rows are explicitly requested,
        // already needed for operations and cannot yield any memory here.
        if self.actions.selected.len() == self.rows.len() {
            return;
        }
        self.retain_window(keep.clone(), cx);
        if keep.start != 0 {
            let shift = px(lines.line(keep.start) as f32 * self.listing_height());
            let mut offset = handle.offset();
            offset.y += shift;
            handle.set_offset(offset);
            self.smooth.shift_files(-shift);
        }
    }

    // The list anchors the visible viewport. Quick Look anchors the file
    // being previewed, which can be many screens away from that viewport.
    pub(crate) fn retain_window(&mut self, keep: Range<usize>, cx: &mut Context<Self>) {
        let span = self.window_range();
        let after = self.query.offset + span.len();
        if !self.more {
            self.page_keys.total = Some(after);
        }
        let rows = self.rows[span.start + keep.start..span.start + keep.end].to_vec();
        self.more |= keep.end < span.len();
        self.install_window(self.query.offset + keep.start, rows, cx);
    }

    pub(in crate::table) fn join_page(
        &mut self,
        rows: Vec<Entry>,
        earlier: bool,
        cx: &mut Context<Self>,
    ) {
        let count = rows.len();
        let span = self.window_range();
        if self.page_keys.pins.empty() {
            if earlier {
                self.query.offset -= count;
                Arc::make_mut(&mut self.rows).splice(0..0, rows);
                self.selected = self.selected.map(|i| i + count);
            } else {
                Arc::make_mut(&mut self.rows).extend(rows);
            }
        } else {
            let mut combined = self.rows[span].to_vec();
            let start = if earlier {
                combined.splice(0..0, rows);
                self.query.offset - count
            } else {
                combined.extend(rows);
                self.query.offset
            };
            self.install_window(start, combined, cx);
        }
        if earlier {
            let shift = px(self.listing_lines().line(count) as f32 * self.listing_height());
            let handle = self.scroll.0.borrow().base_handle.clone();
            let mut offset = handle.offset();
            offset.y -= shift;
            handle.set_offset(offset);
            self.smooth.shift_files(shift);
            self.shift_box(count, shift);
            self.view_anchor = None;
        }
        // Include the rows briefly present before retiring a distant batch.
        if let Some(bench) = &mut self.bench {
            bench.resident_rows(self.rows.len());
        }
        self.trim_window(cx);
    }
}
