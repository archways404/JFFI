//! Read one overlapping row when extending the listing. An insertion can
//! repeat a row, but a deletion can silently skip one. Check both directions
//! before changing the resident window or completing a range selection.
use super::{Entry, Explorer, PAGE, seek::CHANGED};
use crate::{actions::key, engine};
use gpui::{AppContext, Context};
use std::{sync::Arc, time::Instant};

type Identity = (i64, i64);

// A multi-request restore already has a lookahead. Check it against the
// next batch without asking the engine for another row or counting twice.
pub(super) fn contiguous(
    count: usize,
    mut read: impl FnMut(usize, usize) -> engine::Result<Vec<Entry>>,
) -> engine::Result<Option<Vec<Entry>>> {
    let mut entries = Vec::new();
    let mut expected = None;
    loop {
        let batch = (count - entries.len()).min(900);
        let mut rows = read(entries.len(), batch + 1)?;
        if let Some(id) = expected
            && rows.first().map(key) != Some(id)
        {
            return Ok(None);
        }
        if rows.len() <= batch || entries.len() + batch >= count {
            entries.append(&mut rows);
            return Ok(Some(entries));
        }
        expected = rows.pop().as_ref().map(key);
        entries.append(&mut rows);
    }
}

#[derive(Clone, Copy)]
struct Boundary {
    offset: usize,
    count: usize,
    earlier: bool,
    overlap: Identity,
}

impl Boundary {
    fn new(start: usize, rows: &[Entry], count: usize, earlier: bool) -> Option<Self> {
        let (offset, row) = if earlier {
            (start.checked_sub(count)?, rows.first()?)
        } else {
            (start + rows.len().checked_sub(1)?, rows.last()?)
        };
        Some(Self {
            offset,
            count,
            earlier,
            overlap: key(row),
        })
    }

    fn limit(self) -> usize {
        // The preceding batch already has a next row. Only a forward
        // read needs an extra lookahead beyond the overlap.
        self.count + 1 + usize::from(!self.earlier)
    }

    fn checked(self, mut rows: Vec<Entry>) -> Option<(Vec<Entry>, bool)> {
        if self.earlier {
            if rows.len() != self.limit() || key(rows.last()?) != self.overlap {
                return None;
            }
            rows.pop();
            Some((rows, false))
        } else {
            if key(rows.first()?) != self.overlap {
                return None;
            }
            rows.remove(0);
            let more = rows.len() > self.count;
            rows.truncate(self.count);
            Some((rows, more))
        }
    }
}

impl Explorer {
    pub(super) fn extend_window(&mut self, count: usize, earlier: bool, cx: &mut Context<Self>) {
        let Some(boundary) = Boundary::new(
            self.query.offset,
            &self.rows[self.window_range()],
            count,
            earlier,
        ) else {
            return;
        };
        self.appending = true;
        self.page_keys.failure = None;
        let mut query = self.query.clone();
        query.offset = boundary.offset;
        let engine = self.engine.begin_read();
        let generation = self.generation;
        let started = Instant::now();
        let task = cx.background_spawn(async move {
            let page = engine.indexed_page(&query, boundary.limit())?;
            Ok::<_, String>(
                boundary
                    .checked(page.rows)
                    .map(|(rows, more)| (rows, more, page.total)),
            )
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.appending = false;
                cx.notify();
                if earlier
                    && (this
                        .edit
                        .is_some_and(|e| e.action != crate::EditAction::Rename)
                        || this.renaming_many())
                {
                    this.pending_selection = None;
                    return;
                }
                let span = this.window_range();
                let (rows, more, total) = match result {
                    Ok(Some((rows, more, total)))
                        if this.page_keys.accepts(&this.rows[span], &rows) =>
                    {
                        (rows, more, total)
                    }
                    Ok(_) => return this.refresh_shifted_window(earlier, cx),
                    Err(error) => return this.page_error(earlier, error, cx),
                };
                if !earlier {
                    this.more = more;
                }
                let empty = rows.is_empty();
                this.join_page(rows, earlier, cx);
                if total.is_some() || this.listing_total().is_none() {
                    this.count_page(total, cx);
                }
                this.record_page(started.elapsed());
                this.folder_sizes(cx);
                if let Some(intent) = this.pending_selection.take() {
                    if empty {
                        this.inform(CHANGED, cx);
                    } else {
                        this.apply_folder_selection(intent, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn page_error(&mut self, earlier: bool, error: String, cx: &mut Context<Self>) {
        self.pending_selection = None;
        if self.query.missing_folder(&error) {
            self.reconcile(cx);
        }
        self.page_keys.failure = Some(super::ReadFailure {
            earlier,
            message: error,
        });
    }

    fn window_busy(&self) -> bool {
        self.edit.is_some()
            || self.renaming_many()
            || self.selecting_box()
            || self.operation.is_some()
            || self.transferring()
    }

    // Leave the last complete frame on screen while the engine re-reads
    // this window. Prefetch can resume from its new edges on the next frame.
    fn refresh_shifted_window(&mut self, earlier: bool, cx: &mut Context<Self>) {
        if self.window_busy() {
            return self.page_error(earlier, CHANGED.into(), cx);
        }
        let count = self.window_len().max(PAGE);
        let mut query = self.query.clone();
        let bookmarks = self.bookmarks(&self.actions.selected);
        let engine = self.engine.begin_read();
        let generation = self.generation;
        self.appending = true;
        let task = cx.background_spawn(async move {
            let page = engine.window_entries(&mut query, count)?;
            let mut rows = page.rows;
            let more = rows.len() > count;
            rows.truncate(count);
            let pins = bookmarks.restore(&engine, &query, &mut rows)?;
            Ok::<_, String>((rows, more, pins, query.offset, page.total))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.appending = false;
                cx.notify();
                if this.window_busy() {
                    return this.page_error(earlier, CHANGED.into(), cx);
                }
                let (rows, more, pins, start, total) = match result {
                    Ok(result) => result,
                    Err(error) => return this.page_error(earlier, error, cx),
                };
                if this.pending_selection.take().is_some() {
                    this.inform("Folder changed · Make the selection again", cx);
                }
                if start == this.query.offset {
                    this.anchor_refresh(&rows[pins.range(rows.len())]);
                }
                this.retain_selection(&rows);
                this.replace_rows(Arc::new(rows), cx);
                this.generation += 1;
                this.page_keys = super::PageKeys {
                    pins,
                    target: std::mem::take(&mut this.page_keys.target),
                    ..Default::default()
                };
                this.more = more;
                this.clamp_window_start(start);
                this.listing_failed = false;
                this.dates = Default::default();
                this.sizes.reset();
                this.folder_sizes(cx);
                this.count_page(total, cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests;
