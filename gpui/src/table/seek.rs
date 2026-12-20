//! Jump to a small window around a result in a large indexed directory.
//! The query offset tracks the first resident, contiguous row. Selected
//! identities outside that span are excluded from layout and page reads.
use super::{Engine, Entry, Explorer, PAGE, Query, item_number};
use crate::{
    actions::{FolderSelection, Reveal},
    engine,
};
use gpui::{Context, ScrollStrategy, prelude::*};
use serde::{Deserialize, Serialize};

const CONTEXT: usize = 2 * PAGE;
const CHUNK: usize = 2 * CONTEXT + PAGE;
pub(super) const CHANGED: &str = "Folder changed · Refresh and try again";

#[derive(Deserialize)]
struct Located {
    id: Option<i64>,
    offset: Option<usize>,
    total: usize,
}

struct WindowRows {
    total: usize,
    offset: usize,
    rows: Vec<Entry>,
    more: bool,
    index: usize,
}

fn bounds(index: usize, total: usize) -> (usize, usize) {
    // Preserve the entire listing for ordinary folders. For a distant
    // target, leave room for scrolling in both directions immediately.
    if total <= 900 {
        return (0, total);
    }
    let start = (index / PAGE * PAGE)
        .saturating_sub(CONTEXT)
        .min((total - CHUNK) / PAGE * PAGE);
    // Near the end, include the partial last page too.
    let count = if total - start < CHUNK + PAGE {
        total - start
    } else {
        CHUNK
    };
    (start, count)
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Locate<'a> {
    Id(i64),
    Name(&'a str),
    Prefix { text: &'a str, after: Option<i64> },
    End {},
}

impl<'a> Locate<'a> {
    fn target(query: &Query, request: &'a FolderSelection) -> Option<Self> {
        if query.searching() || query.browsing() {
            return None;
        }
        let root = query.root?;
        match request {
            FolderSelection::Reveal(Reveal::Indexed((r, id))) if *r == root => Some(Self::Id(*id)),
            FolderSelection::Reveal(Reveal::Saved(name)) => Some(Self::Name(name)),
            FolderSelection::Prefix { text, after } => Some(Self::Prefix {
                text,
                after: *after,
            }),
            FolderSelection::End { extend: false, .. } => Some(Self::End {}),
            _ => None,
        }
    }

    // Older engines only support locate on the command line.
    fn args(&self, query: &Query) -> Option<Vec<String>> {
        let (_, mut args) = query.listing_args()?;
        match self {
            Self::Id(id) => args.extend(["--locate".into(), id.to_string()]),
            Self::Name(name) => args.extend(["--locate-name".into(), name.to_string()]),
            Self::Prefix { text, after } => {
                args.extend(["--locate-prefix".into(), text.to_string()]);
                if let Some(after) = after {
                    args.extend(["--after".into(), after.to_string()]);
                }
            }
            Self::End {} => args.push("--locate-end".into()),
        }
        Some(args)
    }
}

impl Engine {
    fn locate(&self, query: &Query, request: &FolderSelection) -> engine::Result<Located> {
        // Count on this reader so the engine can read the last page
        // backwards in the same order, even after a distant jump.
        if query.searching() && matches!(request, FolderSelection::End { extend: false, .. }) {
            let total = self.search.count(self, query)?;
            return Ok(Located {
                id: None,
                offset: Some(total.checked_sub(1).ok_or(CHANGED)?),
                total,
            });
        }
        let target = Locate::target(query, request).ok_or("Select an indexed folder first")?;
        if let Some(result) = self
            .search
            .try_locate(self, query, serde_json::json!(target))
        {
            return result;
        }
        self.run("list", target.args(query).ok_or("Missing folder location")?)
    }

    pub(super) fn folder_count(&self, query: &Query) -> Option<usize> {
        self.locate(
            query,
            &FolderSelection::End {
                extend: false,
                focus_only: false,
            },
        )
        .ok()
        .map(|location| location.total)
    }

    fn locate_window(
        &self,
        mut query: Query,
        request: &FolderSelection,
    ) -> engine::Result<Option<WindowRows>> {
        let location = self.locate(&query, request)?;
        let Some(index) = location.offset.filter(|i| *i < location.total) else {
            if matches!(request, FolderSelection::Prefix { .. }) {
                return Ok(None);
            }
            return Err(if query.filtered() {
                "The current filter hides this item"
            } else {
                "Item not found · Refresh to see the latest folder contents"
            }
            .into());
        };
        let (offset, count) = bounds(index, location.total);
        query.offset = offset;
        let mut rows = self.page(&query, count + 1)?;
        let more = rows.len() > count;
        rows.truncate(count);
        let index = index - offset;
        // The two reads can straddle a sync. Never select a neighbor from
        // the old rank if the file was moved or a duplicate name appeared.
        let valid = match request {
            FolderSelection::Reveal(target) => {
                rows.get(index).is_some_and(|row| target.matches(row))
            }
            FolderSelection::Prefix { .. } => rows
                .get(index)
                .is_some_and(|r| Some(r.id) == location.id && Some(r.root_id) == query.root),
            FolderSelection::End { .. } => !more && rows.len() == index + 1,
            _ => false,
        };
        if !valid {
            return Err(CHANGED.into());
        }
        Ok(Some(WindowRows {
            total: location.total,
            offset,
            rows,
            more,
            index,
        }))
    }
}

fn previous(offset: usize, columns: usize, selecting: bool) -> (usize, usize) {
    let count = if selecting {
        900
    } else {
        // Whole gallery lines keep thumbnails in the same columns.
        let columns = columns.clamp(1, PAGE);
        CONTEXT.div_ceil(columns) * columns
    }
    .min(offset);
    (offset - count, count)
}

fn known_total(end: usize, more: bool, located: Option<usize>) -> Option<usize> {
    if more {
        located.filter(|&total| total > end)
    } else {
        Some(end)
    }
}

impl Explorer {
    pub(crate) fn listing_total(&self) -> Option<usize> {
        known_total(
            self.query.offset + self.window_len(),
            self.more,
            self.page_keys.total,
        )
    }

    pub(crate) fn listing_count(&self) -> String {
        if self.rows.is_empty() {
            return "0 items".into();
        }
        let end = self.query.offset + self.window_len();
        match self.listing_total() {
            Some(1) => "1 item".into(),
            Some(total) => format!("{} items", item_number(total)),
            None if self.query.offset > 0 => format!("{}–{end}+", self.query.offset + 1),
            None => format!("{}+ items", item_number(end)),
        }
    }

    pub(crate) fn locate_selection(&mut self, request: FolderSelection, cx: &mut Context<Self>) {
        self.pending_selection = Some(request.clone());
        // When an ordinary page is already in transit, its completion will
        // re-apply the new intent against the extended listing.
        if self.appending {
            return;
        }
        self.appending = true;
        self.error = None;
        let query = self.query.clone();
        let engine = self.engine.begin_read();
        let generation = self.generation;
        let started = std::time::Instant::now();
        let work = cx.background_spawn(async move {
            let result = engine.locate_window(query, &request);
            (request, result)
        });
        cx.spawn(async move |this, cx| {
            let (request, result) = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.appending = false;
                cx.notify();
                let Some(intent) = this.pending_selection.take() else {
                    return;
                };
                if request != intent {
                    this.apply_folder_selection(intent, cx);
                    return;
                }
                if this.edit.is_some() || this.renaming_many() || this.preview_open() {
                    return;
                }
                match result {
                    Ok(None) => this.no_prefix_match(cx),
                    Ok(Some(page)) => {
                        this.record_page(started.elapsed());
                        this.generation += 1;
                        this.clear_before_jump(matches!(intent, FolderSelection::Prefix { .. }));
                        this.rows = std::sync::Arc::new(page.rows);
                        this.listing_failed = false;
                        this.query.offset = page.offset;
                        this.more = page.more;
                        this.page_keys = super::PageKeys {
                            total: Some(page.total),
                            ..Default::default()
                        };
                        this.sizes.reset();
                        this.view_anchor = None;
                        this.smooth.cancel_files();
                        if matches!(
                            intent,
                            FolderSelection::End {
                                focus_only: true,
                                ..
                            }
                        ) {
                            this.selected = Some(page.index);
                        } else {
                            this.select_row(page.index, false, false);
                        }
                        this.scroll_to_row(page.index, ScrollStrategy::Center);
                        this.folder_sizes(cx);
                    }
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

    pub(crate) fn prepend_page(&mut self, cx: &mut Context<Self>) {
        if self.query.offset == 0
            || self.appending
            || self.loading
            || self
                .edit
                .is_some_and(|e| e.action != crate::EditAction::Rename)
            || self.renaming_many()
        {
            return;
        }
        let (_, count) = previous(
            self.query.offset,
            self.gallery_cols,
            self.pending_selection.is_some(),
        );
        self.extend_window(count, true, cx);
    }

    pub(super) fn prefetch_listing(
        &mut self,
        range: &std::ops::Range<usize>,
        columns: usize,
        height: f32,
        cx: &mut Context<Self>,
    ) {
        if let Some(bench) = &mut self.bench {
            bench.visible_rows(range.len() * columns);
        }
        if self.appending
            || self.loading
            || self.page_keys.failure.is_some()
            || self.preview_open()
            || self.page_keys.target.busy()
        {
            return;
        }
        // fixed_rows performs single-row measurement without invoking us.
        // Prepend enough complete rows to absorb a rapid wheel reversal.
        if self.query.offset > 0
            && self.listing_lines().first(range.start)
                <= (range.len().max(4) * 2 * columns
                    + (self.smooth.pending_up() / height).ceil() as usize * columns)
                    .min(PAGE)
        {
            self.prepend_page(cx);
        } else if self.more
            && super::near_end(
                range,
                columns,
                height,
                self.smooth.pending_down(),
                self.window_len() + self.listing_lines().leading,
            )
        {
            self.append_page(cx);
        }
    }
}

#[cfg(test)]
mod tests;
