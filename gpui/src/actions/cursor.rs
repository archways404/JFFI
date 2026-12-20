//! Keyboard and Shift-click destinations are logical ranks. A sparse
//! selection must never turn two distant files into adjacent rows.
use super::{Explorer, FolderSelection, Key, key};
use crate::{Engine, Entry, PAGE, Query, engine, table};
use gpui::{AppContext, Context, ScrollStrategy};
use std::ops::Range;

const CHANGED: &str = "The listing changed · Select the range again";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Follow {
    Rename,
    Preview,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Cursor {
    pub(super) rank: Rank,
    pub(super) expected: Option<Key>,
    pub(super) extend: bool,
    pub(super) focus_only: bool,
    pub(super) follow: Option<Follow>,
}

// End followed immediately by Up can precede the asynchronous count.
// Keep that distance relative to the end until the total is available.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Rank {
    Row(usize),
    FromEnd(usize),
}

impl Rank {
    fn resolve(self, total: Option<usize>) -> Option<usize> {
        match self {
            Self::Row(i) => Some(i),
            Self::FromEnd(back) => Some(total?.checked_sub(1)?.saturating_sub(back)),
        }
    }

    pub(super) fn step(
        previous: Option<&FolderSelection>,
        current: Option<usize>,
        key: &str,
        jump: usize,
        total: Option<usize>,
    ) -> Self {
        let origin = match previous {
            Some(FolderSelection::At(cursor)) if cursor.is_motion() => Some(cursor.rank),
            Some(FolderSelection::End { .. }) => Some(Self::FromEnd(0)),
            _ => current.map(Self::Row),
        };
        let Some(origin) = origin.or_else(|| (key == "pagedown").then_some(Self::Row(0))) else {
            return Self::Row(0);
        };
        let backwards = matches!(key, "up" | "left" | "pageup");
        let shift = |i: usize, subtract| {
            if subtract {
                i.saturating_sub(jump)
            } else {
                i.saturating_add(jump)
            }
        };
        match origin {
            Self::FromEnd(back) if total.is_none() => Self::FromEnd(shift(back, !backwards)),
            _ => {
                let last = total.map_or(usize::MAX, |n| n.saturating_sub(1));
                let at = origin.resolve(total).unwrap_or(0).min(last);
                Self::Row(shift(at, backwards).min(last))
            }
        }
    }
}

struct SelectionWindow {
    start: usize,
    target: usize,
    rows: Vec<Entry>,
    more: bool,
}

fn bounds(target: usize, anchor: Option<usize>, columns: usize) -> engine::Result<Range<usize>> {
    let anchor = anchor.unwrap_or(target);
    if anchor.abs_diff(target) >= table::SELECTION_LIMIT {
        return Err(table::LIMIT_MESSAGE.into());
    }
    let start = target.min(anchor).saturating_sub(PAGE) / columns * columns;
    let end = target.max(anchor) + PAGE + 1;
    Ok(start..start + (end - start).div_ceil(PAGE) * PAGE)
}

impl Cursor {
    pub(super) fn motion(rank: Rank, extend: bool, focus_only: bool) -> Self {
        Self {
            rank,
            expected: None,
            extend,
            focus_only,
            follow: None,
        }
    }

    fn is_motion(self) -> bool {
        self.expected.is_none() && self.follow.is_none()
    }

    fn retarget(
        self,
        next: Cursor,
        anchor: Option<usize>,
        span: Range<usize>,
        more: bool,
    ) -> Option<usize> {
        if !self.is_motion() || !next.is_motion() || self.extend != next.extend {
            return None;
        }
        let target = next.rank.resolve((!more).then_some(span.end))?;
        if !span.contains(&target)
            || anchor.is_some_and(|at| at.abs_diff(target) >= table::SELECTION_LIMIT)
        {
            return None;
        }
        Some(target)
    }

    fn read(
        self,
        engine: Engine,
        mut query: Query,
        anchor: Option<(usize, Key)>,
        columns: usize,
        known_end: usize,
    ) -> engine::Result<SelectionWindow> {
        let counted = match self.rank {
            Rank::Row(i) if i <= known_end || !self.is_motion() => None,
            _ => Some(engine.listing_size(&query).ok_or(CHANGED)?),
        };
        let mut target = self.rank.resolve(counted).ok_or(CHANGED)?;
        if let Some(total) = counted {
            target = target.min(total.checked_sub(1).ok_or(CHANGED)?);
        }
        let range = bounds(target, anchor.map(|(at, _)| at), columns)?;
        query.offset = range.start;
        let mut rows = engine.loaded_entries(&query, range.len())?;
        let more = rows.len() > range.len();
        rows.truncate(range.len());
        let target_row = rows.get(target - range.start).ok_or(CHANGED)?;
        if self.expected.is_some_and(|id| id != key(target_row))
            || anchor.is_some_and(|(at, id)| rows.get(at - range.start).map(key) != Some(id))
            || counted.is_some_and(|n| {
                if more {
                    n <= range.end
                } else {
                    n != range.start + rows.len()
                }
            })
        {
            return Err(CHANGED.into());
        }
        Ok(SelectionWindow {
            start: range.start,
            target,
            rows,
            more,
        })
    }
}

impl Explorer {
    fn selection_origin(&self) -> Option<usize> {
        self.actions
            .anchor
            .and_then(|id| self.rows.iter().position(|row| key(row) == id))
            .or(self.selected)
            .filter(|&i| i < self.rows.len())
    }

    // An inline editor needs its real row, as does Quick Look's neighbor
    // order. Wait for the selected file to return and verify its identity.
    pub(crate) fn reveal_for(&mut self, i: usize, follow: Follow, cx: &mut Context<Self>) {
        self.go_to_cursor(
            Cursor {
                rank: Rank::Row(self.row_position(i)),
                expected: Some(key(&self.rows[i])),
                extend: false,
                focus_only: true,
                follow: Some(follow),
            },
            cx,
        );
    }

    fn finish_cursor(&mut self, goal: Cursor, rank: usize, cx: &mut Context<Self>) {
        let i = self.window_range().start + (rank - self.query.offset);
        if !goal.focus_only || goal.extend {
            self.select_row(i, goal.extend, goal.focus_only);
        }
        self.selected = Some(i);
        self.smooth.cancel_files();
        self.scroll_to_row(i, ScrollStrategy::Nearest);
        if let Some(action) = goal.follow {
            let pane = cx.weak_entity();
            let window = self.window_handle;
            let generation = self.generation;
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, w, cx| {
                    let _ = pane.update(cx, |view, cx| {
                        if view.generation != generation
                            || view.section_open()
                            || view.edit.is_some()
                            || view.preview_open()
                            || !view.pane_focused(w, cx)
                        {
                            return;
                        }
                        let Some(i) = view.selected.filter(|&i| {
                            view.local_row(i).is_some()
                                && view.rows.get(i).map(key) == goal.expected
                        }) else {
                            return;
                        };
                        match action {
                            Follow::Rename => view.start_edit(crate::EditAction::Rename, w, cx),
                            Follow::Preview => view.show_preview(i, cx),
                        }
                    });
                });
            });
        }
    }

    pub(super) fn go_to_cursor(&mut self, goal: Cursor, cx: &mut Context<Self>) {
        self.cancel_scroll_target();
        self.pending_selection = None;
        let anchor = goal
            .extend
            .then(|| self.selection_origin())
            .flatten()
            .map(|i| (self.row_position(i), key(&self.rows[i])));
        let span = self.query.offset..self.query.offset + self.window_len();
        let total = self.listing_total();
        if let Some(rank) = goal.rank.resolve(total)
            && span.contains(&rank)
            && anchor.is_none_or(|(at, _)| span.contains(&at))
        {
            let i = self.window_range().start + (rank - self.query.offset);
            if goal.expected.is_some_and(|id| id != key(&self.rows[i])) {
                return self.inform(CHANGED, cx);
            }
            self.finish_cursor(goal, rank, cx);
            return;
        }
        if self.query.browsing() || self.loading {
            return;
        }
        let request = FolderSelection::At(goal);
        self.pending_selection = Some(request.clone());
        if self.appending {
            return;
        }
        self.appending = true;
        self.error = None;
        let generation = self.generation;
        let engine = self.engine.begin_read();
        let columns = self.gallery_cols.max(1);
        let query = self.query.clone();
        let started = std::time::Instant::now();
        let known_end = total.map_or(span.end, |n| n.saturating_sub(1));
        let task = cx
            .background_spawn(async move { goal.read(engine, query, anchor, columns, known_end) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.appending = false;
                cx.notify();
                let Some(intent) = this.pending_selection.take() else {
                    return;
                };
                if this.edit.is_some()
                    || this.renaming_many()
                    || this.preview_open()
                    || this.selecting_box()
                {
                    return;
                }
                // A burst of repeated keys can land inside the very first
                // read. Use it directly when it covers the same anchor.
                let (goal, result) = if request == intent {
                    (goal, result)
                } else if let FolderSelection::At(next) = intent
                    && let Ok(mut page) = result
                    && let Some(target) = goal.retarget(
                        next,
                        anchor.map(|(at, _)| at),
                        page.start..page.start + page.rows.len(),
                        page.more,
                    )
                {
                    page.target = target;
                    (next, Ok(page))
                } else {
                    this.apply_folder_selection(intent, cx);
                    return;
                };
                match result {
                    Ok(page) => {
                        this.record_page(started.elapsed());
                        this.more = page.more;
                        this.install_window(page.start, page.rows, cx);
                        this.finish_cursor(goal, page.target, cx);
                        if this.listing_total().is_none() {
                            this.count_listing(cx);
                        }
                    }
                    Err(e) if e == table::LIMIT_MESSAGE || e == CHANGED => this.inform(e, cx),
                    Err(e) => {
                        if this.query.missing_folder(&e) {
                            this.reconcile(cx);
                        }
                        this.error = Some(e);
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
