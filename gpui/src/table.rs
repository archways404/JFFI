mod adjacent;
mod count;
mod seek;
mod sizes;
mod viewport;
pub(crate) use sizes::FolderSizes;
pub(crate) use viewport::Bookmarks;

use super::*;
use std::collections::HashSet;

pub(crate) fn item_number(n: usize) -> String {
    let mut text = n.to_string();
    let mut i = text.len();
    while i > 3 {
        i -= 3;
        text.insert(i, ',');
    }
    text
}

// Fade the row itself (including hover and selection), leaving the glass untouched.
fn edge_opacity(visible: f64, height: f64) -> f32 {
    let fraction = (visible / height).clamp(0., 1.) as f32;
    fraction * fraction * (3. - 2. * fraction)
}

fn row_visibility(start: f64, height: f64, viewport: f64) -> f32 {
    let visible = (start + height).min(viewport) - start.max(0.);
    edge_opacity(visible, height.min(viewport).max(1.))
}

fn row_opacity(scroll: &UniformListScrollHandle, height: f32) -> impl Fn(usize) -> f32 + use<> {
    let state = scroll.0.borrow();
    let handle = &state.base_handle;
    let viewport = handle.bounds().size.height.to_f64();
    let offset = handle.offset().y.to_f64();
    let height = f64::from(height);
    move |index| row_visibility(index as f64 * height + offset, height, viewport)
}

// A window fetched in Details may start partway through a Gallery line.
// Align cards to their rank in the entire listing, including after a resize.
#[derive(Clone, Copy)]
pub(crate) struct Lines {
    pub(crate) columns: usize,
    pub(crate) leading: usize,
}

impl Lines {
    pub(crate) fn new(start: usize, columns: usize) -> Self {
        let columns = columns.max(1);
        Self {
            columns,
            leading: start % columns,
        }
    }

    pub(crate) fn line(self, local: usize) -> usize {
        (self.leading + local) / self.columns
    }

    pub(crate) fn first(self, line: usize) -> usize {
        (line * self.columns).saturating_sub(self.leading)
    }

    pub(crate) fn count(self, len: usize) -> usize {
        if len == 0 { 0 } else { self.line(len - 1) + 1 }
    }

    fn entries(self, line: usize, len: usize) -> std::ops::Range<usize> {
        self.first(line).min(len)..self.first(line + 1).min(len)
    }
}

// UniformList requests a single row to measure the list during layout and
// prepaint. Its height is already known. Defer those single-row requests
// until prepaint so a real one-row viewport is still fully interactive, but
// measurement never creates thumbnails, handlers, or an offscreen first row.
fn fixed_rows<R: IntoElement + 'static>(
    id: &'static str,
    count: usize,
    height: f32,
    render: impl Fn(std::ops::Range<usize>, &mut Window, &mut App) -> Vec<R> + 'static,
) -> UniformList {
    let render = std::rc::Rc::new(render);
    uniform_list(id, count, move |range, window, cx| {
        if range.len() != 1 {
            return render(range, window, cx)
                .into_iter()
                .map(IntoElement::into_any_element)
                .collect();
        }
        let render = render.clone();
        vec![
            canvas(
                move |bounds, window, cx| {
                    let mut row = render(range, window, cx).pop()?.into_any_element();
                    row.prepaint_as_root(
                        bounds.origin,
                        bounds.size.map(AvailableSpace::Definite),
                        window,
                        cx,
                    );
                    Some(row)
                },
                |_, row, window, cx| {
                    if let Some(mut row) = row {
                        row.paint(window, cx);
                    }
                },
            )
            .h(px(height))
            .w_full()
            .into_any_element(),
        ]
    })
}

// Compare the visible snapshot on the reader thread. A change elsewhere on
// the drive shouldn't discard the UI's selection, dates, or paging cache.
pub(crate) fn refreshed_page(
    previous: &[Entry],
    mut rows: Vec<Entry>,
) -> (Option<Vec<Entry>>, bool) {
    // A window can end on a full gallery line between batch boundaries.
    // Preserve its exact length so unrelated writes never extend the list.
    let limit = previous.len().max(PAGE);
    let more = rows.len() > limit;
    rows.truncate(limit);
    ((rows != previous).then_some(rows), more)
}

pub(crate) struct ReadFailure {
    pub(crate) message: String,
    earlier: bool,
}

// Build lazily on the first extension. Subsequent reads only hash incoming rows.
// Standalone live folders and small indexed folders need no auxiliary index.
#[derive(Default)]
pub(crate) struct PageKeys {
    seen: HashSet<(i64, i64)>,
    // A jump already knows the total. Regular listings can fetch it
    // after first paint. Replacing the listing cancels the pending task.
    total: Option<usize>,
    counting: Option<Task<()>>,
    // Only a failed read blocks automatic prefetch. File action notices
    // must neither freeze scrolling nor be cleared by a successful read.
    pub(crate) failure: Option<ReadFailure>,
    pub(crate) pins: viewport::Pins,
    target: viewport::Target,
}

impl PageKeys {
    pub(crate) fn refreshed(&mut self, pins: viewport::Pins) {
        self.seen.clear();
        self.failure = None;
        self.pins = pins;
    }

    // A sort-key change can move a file across a boundary without changing
    // the rank of the boundary file. Reject the entire batch in that case.
    fn accepts(&mut self, loaded: &[Entry], page: &[Entry]) -> bool {
        if self.seen.is_empty() {
            self.seen.extend(loaded.iter().map(actions::key));
        }
        if page.iter().all(|row| self.seen.insert(actions::key(row))) {
            return true;
        }
        self.seen.clear();
        false
    }
}

fn near_end(
    range: &std::ops::Range<usize>,
    columns: usize,
    height: f32,
    pending: f32,
    loaded: usize,
) -> bool {
    // Look ahead one viewport plus the outstanding wheel movement. Bound the
    // extra work so an isolated wheel burst cannot request an entire folder.
    let lead = range
        .len()
        .max(if columns == 1 { 16 } else { 2 })
        .saturating_add((pending / height).ceil() as usize);
    let remaining = loaded.saturating_sub(range.end.saturating_mul(columns));
    remaining <= lead.saturating_mul(columns).min(PAGE)
}

impl Engine {
    // A scroll can be the first request that reaches the end of a
    // prefix group and learns the exact size of the whole search.
    fn indexed_page(&self, query: &Query, limit: usize) -> engine::Result<search::Page> {
        if cfg!(windows) && query.searching() {
            return self.search.page_with_total(self, query, limit);
        }
        self.page(query, limit)
            .map(|rows| search::Page { rows, total: None })
    }

    /// A sync can shrink a listing below the top of a saved viewport.
    /// Clamp a view to the new end. Selection reads still use exact ranks.
    pub(crate) fn window_entries(
        &self,
        query: &mut Query,
        count: usize,
    ) -> engine::Result<search::Page> {
        let read = |q: &Query| {
            if !q.browsing() && count <= 900 {
                return self.indexed_page(q, count.max(PAGE) + 1);
            }
            self.loaded_entries(q, count)
                .map(|rows| search::Page { rows, total: None })
        };
        let page = read(query)?;
        if query.offset == 0 || !page.rows.is_empty() || query.browsing() {
            return Ok(page);
        }
        let total = page
            .total
            .or_else(|| self.listing_size(query))
            .ok_or(seek::CHANGED)?;
        query.offset = total.saturating_sub(count.max(PAGE)).min(query.offset);
        if total == 0 {
            return Ok(search::Page::default());
        }
        // Only one retry. Sustained changes must not trap a reader in a loop.
        let page = read(query)?;
        if page.rows.is_empty() && query.offset != 0 {
            return Err(seek::CHANGED.into());
        }
        Ok(page)
    }

    /// Keep a one-item lookahead so a full page does not imply another page.
    pub fn loaded_entries(&self, q: &Query, count: usize) -> engine::Result<Vec<Entry>> {
        if q.browsing() {
            return self.browse(q);
        }
        let count = count.max(PAGE);
        if count <= 900 {
            return self.page(q, count + 1);
        }
        // Retry one interrupted restoration. A second shift must never turn
        // a contiguous range selection into a selection with a missing item.
        let read = || {
            adjacent::contiguous(count, |offset, limit| {
                let mut query = q.clone();
                query.offset += offset;
                self.page(&query, limit)
            })
        };
        if let Some(entries) = read()? {
            return Ok(entries);
        }
        read()?.ok_or_else(|| seek::CHANGED.into())
    }
}

// Explicit folder-wide commands can read larger batches. Bound automatic
// paging independently of scrolling and never silently select a partial set.
pub(crate) const SELECTION_LIMIT: usize = 20_000;
pub(crate) const LIMIT_MESSAGE: &str =
    "Over 20,000 items · Filter the folder to narrow the selection";

fn selection_batch(loaded: usize) -> usize {
    SELECTION_LIMIT.saturating_sub(loaded).min(900)
}

impl Explorer {
    pub(crate) fn listing_lines(&self) -> Lines {
        Lines::new(self.query.offset, self.gallery_cols)
    }

    pub(crate) fn retry_listing_read(&mut self, cx: &mut Context<Self>) {
        if let Some(failure) = self.page_keys.failure.take() {
            if failure.earlier {
                self.prepend_page(cx);
            } else {
                self.append_page(cx);
            }
        }
    }

    pub fn append_page(&mut self, cx: &mut Context<Self>) {
        if self.appending || !self.more || self.loading {
            return;
        }
        let batch = if self.pending_selection.is_some() {
            selection_batch(self.window_len())
        } else {
            PAGE
        };
        if batch == 0 {
            self.pending_selection = None;
            return self.inform(LIMIT_MESSAGE, cx);
        }
        self.extend_window(batch, false, cx);
    }

    fn gallery_tile(
        &self,
        i: usize,
        cuts: actions::CutRows<'_>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let entry = &self.rows[i];
        let p = self.palette();
        let name = SharedString::from(entry.name.clone());
        let selected = self.row_highlighted(i);
        let tile = div()
            .id(("tile", i))
            .size_full()
            .flex()
            .flex_col()
            .p_2()
            .gap_1()
            .rounded_lg()
            .border_1()
            .border_color(transparent_black())
            .cursor_pointer()
            .when(selected, |s| s.bg(p.file_selection()))
            .when(!selected, |s| {
                s.hover(move |s| s.bg(rgba((p.text << 8) | 0x12)))
            })
            .when(self.selected == Some(i) && !self.selecting_box(), |s| {
                s.border_color(rgb(p.accent))
            })
            .child(self.entry_art(i, self.layout.gallery_size.art(), cx));
        if self.edit.is_some_and(|edit| edit.renaming(entry)) {
            return tile.cursor(CursorStyle::Arrow).child(self.name_field(
                "Rename",
                self.file_width / self.gallery_cols.max(1) as f32 >= 236.,
                cx,
            ));
        }
        let tile = tile
            .aria_label(name.clone())
            .aria_selected(selected)
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_ellipsis_middle()
                    .text_center()
                    .text_xs()
                    .child(name.clone()),
            )
            .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(name.clone()).build(w, cx));
        self.row_actions(tile, i, 1., cuts, cx)
    }

    pub(crate) fn file_row_height(&self) -> f32 {
        self.settings
            .zoom
            .scale(if self.settings.compact { 28. } else { 36. })
            .round()
    }

    fn scrollable_files(&self, list: UniformList, cx: &Context<Self>) -> UniformList {
        self.smooth
            .bind(
                "files",
                Axis::Vertical,
                list.track_scroll(&self.scroll),
                self.scroll.0.borrow().base_handle.clone(),
                cx,
            )
            .flex_1()
            .min_h_0()
            .w_full()
    }

    pub(crate) fn gallery_list(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let lines = self.listing_lines();
        let columns = lines.columns;
        let height = self.listing_height();
        let view = cx.entity();
        fixed_rows(
            "gallery",
            lines.count(self.window_len()),
            height,
            move |range, _, cx| {
                view.update(cx, |this, cx| {
                    // Keep one spare row and the inspector in the thumbnail cache.
                    this.preview
                        .set_gallery_capacity((range.len() + 1) * columns + 1);
                    this.prefetch_listing(&range, columns, height, cx);
                    let opacity = row_opacity(&this.scroll, height);
                    let cuts = this.actions.cut_rows();
                    range
                        .map(|line| {
                            let span = this.window_range();
                            let entries = lines.entries(line, span.len()).map(|i| span.start + i);
                            div()
                                .flex()
                                .w_full()
                                .h(px(height))
                                .opacity(opacity(line))
                                .px(px(8.))
                                .when(line == 0 && lines.leading != 0, |row| {
                                    row.child(
                                        div()
                                            .flex_shrink_0()
                                            .w(relative(lines.leading as f32 / columns as f32)),
                                    )
                                })
                                .children(entries.map(|i| {
                                    // Relative widths keep the final, incomplete row aligned.
                                    div()
                                        .w(relative(1. / columns as f32))
                                        .min_w_0()
                                        .h_full()
                                        .p(px(4.))
                                        .child(this.gallery_tile(i, cuts, cx))
                                }))
                        })
                        .collect()
                })
            },
        )
        .map(|list| self.scrollable_files(list, cx))
    }

    pub fn file_list(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity();
        let height = self.file_row_height();
        fixed_rows(
            "files",
            self.window_len(),
            height,
            move |range, window, cx| {
                view.update(cx, |this, cx| {
                    this.prefetch_listing(&range, 1, height, cx);
                    let opacity = row_opacity(&this.scroll, height);
                    let cuts = this.actions.cut_rows();
                    let pointer = window.mouse_position();
                    let hovered = {
                        let state = this.scroll.0.borrow();
                        let handle = &state.base_handle;
                        let bounds = handle.bounds();
                        bounds.contains(&pointer).then(|| {
                            let top =
                                (pointer.y - bounds.top()).to_f64() - handle.offset().y.to_f64();
                            (top / f64::from(height)).floor() as usize
                        })
                    };
                    let span = this.window_range();
                    range
                        .filter(|&i| i < span.len())
                        .map(|i| {
                            this.file_row(
                                span.start + i,
                                window,
                                !this.selecting_box()
                                    && (hovered == Some(i)
                                        || this.selected == Some(span.start + i)),
                                opacity(i),
                                cuts,
                                cx,
                            )
                        })
                        .collect()
                })
            },
        )
        .map(|list| self.scrollable_files(list, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{Lines, PageKeys, edge_opacity, near_end, row_visibility};

    #[test]
    fn sync_ignores_only_unchanged_visible_rows_and_checks_the_lookahead() {
        let row: super::Entry = serde_json::from_value(serde_json::json!({
            "rootId": 1, "id": 9, "name": "readme.md", "kind": "file",
            "size": 20, "category": "documents", "trail": [{"id": 8, "name": "docs"}]
        }))
        .unwrap();
        let page = vec![row.clone(); super::PAGE];
        let mut next = page.clone();
        next.push(row);
        let (unchanged, more) = super::refreshed_page(&page, next);
        assert!(unchanged.is_none() && more);
        let (unchanged, more) = super::refreshed_page(&page, page.clone());
        assert!(unchanged.is_none() && !more);
        let gallery = vec![page[0].clone(); 504];
        let mut next = gallery.clone();
        next.push(page[0].clone());
        let (unchanged, more) = super::refreshed_page(&gallery, next);
        assert!(unchanged.is_none() && more);
        let mut moved = page.clone();
        moved[0].trail[0].name = "archive".into();
        assert!(super::refreshed_page(&page, moved).0.is_some());
        let mut edited = page.clone();
        edited[0].size = Some(21);
        assert!(super::refreshed_page(&page, edited).0.is_some());
        assert!(super::refreshed_page(&page, vec![]).0.unwrap().is_empty());
    }

    #[test]
    fn explicit_folder_paging_stops_at_the_budget() {
        assert_eq!(super::selection_batch(100), 900);
        assert_eq!(super::selection_batch(19_800), 200);
        assert_eq!(super::selection_batch(20_000), 0);
        assert_eq!(super::selection_batch(21_000), 0);
    }

    #[test]
    fn prefetch_accounts_for_wheel_motion_and_gallery_width() {
        assert!(!near_end(&(50..70), 1, 28., 0., 100));
        assert!(near_end(&(50..70), 1, 28., 280., 100));
        assert!(near_end(&(10..14), 6, 154., 0., 100));
        assert!(!near_end(&(0..1), 6, 154., 0., 100));
        assert!(!near_end(&(0..20), 1, 28., 50000., 200));
    }

    #[test]
    fn rejects_entire_overlapping_batches_on_both_sides_of_the_window() {
        let row = |root: i64, id: i64| {
            serde_json::from_value(serde_json::json!({
                "rootId": root, "id": id, "name": id.to_string(),
                "category": "other", "kind": "file",
            }))
            .unwrap()
        };
        let mut keys = PageKeys::default();
        let mut rows = vec![row(1, 1)];
        assert!(!keys.accepts(&rows, &[row(2, 1), row(2, 1)]));
        assert!(!keys.accepts(&rows, &[row(1, 2), row(1, 1)]));
        assert!(keys.accepts(&rows, &[row(2, 1), row(1, 2)]));
        rows.extend([row(2, 1), row(1, 2)]);
        assert!(!keys.accepts(&rows, &[row(2, 1)]));
        assert!(keys.accepts(&rows, &[row(1, 0)]));
    }

    #[test]
    fn both_edges_fade_in_details_and_gallery_while_full_rows_stay_solid() {
        for height in [28., 36., 154.] {
            let viewport = height * 3.;
            for fraction in [0., 0.1, 0.5, 0.9, 1.] {
                let top = row_visibility(-fraction * height, height, viewport);
                let bottom =
                    row_visibility(viewport - height + fraction * height, height, viewport);
                assert!((top - bottom).abs() < 0.0001);
            }
            assert_eq!(row_visibility(height, height, viewport), 1.);
            assert_eq!(row_visibility(-height, height, viewport), 0.);
            assert_eq!(row_visibility(-1., height, height / 2.), 1.);
        }
    }

    #[test]
    fn only_clipped_rows_fade() {
        for height in [28., 36., 154.] {
            assert_eq!(edge_opacity(0., height), 0.);
            assert_eq!(edge_opacity(height / 2., height), 0.5);
            assert_eq!(edge_opacity(height, height), 1.);
            assert_eq!(edge_opacity(height * 2., height), 1.);
        }
    }

    #[test]
    fn gallery_keeps_indices_when_a_page_fills_a_partial_row() {
        let lines = Lines::new(0, 6);
        assert_eq!(lines.entries(16, 100), 96..100);
        assert_eq!(lines.entries(16, 200), 96..102);
        assert_eq!(lines.entries(17, 200), 102..108);
        assert_eq!(lines.entries(17, 0), 0..0);
    }

    #[test]
    fn gallery_reflow_uses_the_same_columns_as_a_full_listing() {
        for start in [0, 1, 200, 3939, 18_742, 1_003_001] {
            for columns in 1..=24 {
                let lines = Lines::new(start, columns);
                for len in [0, 1, 3, 99, 500] {
                    let items = (0..lines.count(len)).flat_map(|line| lines.entries(line, len));
                    assert!(items.eq(0..len));
                    for local in 0..len {
                        assert_eq!(
                            start / columns + lines.line(local),
                            (start + local) / columns
                        );
                        assert!(lines.entries(lines.line(local), len).contains(&local));
                    }
                }
            }
        }
    }
}
