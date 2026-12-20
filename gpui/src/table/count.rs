//! Exact totals for paged listings. The page itself always wins over a
//! count. No count is requested when the full set is already loaded.
use super::{Engine, Explorer, Query};
use gpui::{AppContext, Context};
use std::time::Duration;

#[derive(Debug, PartialEq, Eq)]
enum Count {
    Retry,
    Ready(Option<usize>),
}

fn reconcile(end: usize, total: Option<usize>, current: bool) -> Count {
    if !current {
        return Count::Retry;
    }
    // A one-row lookahead proves there are more than `end` rows. A
    // concurrent removal could have made the separate count smaller.
    Count::Ready(total.filter(|&n| n > end))
}

impl Engine {
    pub(crate) fn listing_size(&self, query: &Query) -> Option<usize> {
        if query.searching() {
            self.search.count(self, query).ok()
        } else {
            self.folder_count(query)
        }
    }
}

impl Explorer {
    // A sort that visited every match can supply a count in the same
    // snapshot as the rows. It supersedes any older background count.
    pub(crate) fn count_page(&mut self, total: Option<usize>, cx: &mut Context<Self>) {
        let end = self.query.offset + self.window_len();
        if self.more
            && let Count::Ready(Some(n)) = reconcile(end, total, true)
        {
            self.page_keys.counting = None;
            if self.page_keys.total != Some(n) {
                self.page_keys.total = Some(n);
                self.repaint_background(cx);
            }
        } else {
            self.count_listing(cx);
        }
    }

    pub(crate) fn count_listing(&mut self, cx: &mut Context<Self>) {
        if !self.more || self.query.browsing() || self.page_keys.counting.is_some() {
            return;
        }
        let generation = self.generation;
        let searching = self.query.searching();
        let mut delay = if searching && self.page_keys.total.is_some() {
            // Many unrelated revisions can arrive while a drive is syncing.
            Duration::from_secs(2)
        } else {
            Duration::from_millis(if searching { 120 } else { 16 })
        };
        self.page_keys.counting = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(delay).await;
                let Ok(Some((query, reader, revision))) = this.read_with(cx, |this, _| {
                    (this.generation == generation && this.more).then(|| {
                        let engine = this.engine.clone();
                        // A broad search may visit millions of entries. Give it
                        // a disposable reader so scrolling keeps its warm pipe.
                        // Dropping the owner on cancellation interrupts the read.
                        let reader = if searching { engine.for_pane() } else { engine };
                        (this.query.clone(), reader, this.revision.clone())
                    })
                }) else {
                    break;
                };
                let snapshot = reader.clone();
                let total = cx
                    .background_spawn(async move { snapshot.listing_size(&query) })
                    .await;
                let retry = this.update(cx, |this, cx| {
                    if this.generation != generation || !this.more {
                        return false;
                    }
                    let current = reader.search.is_current() && this.revision == revision;
                    let end = this.query.offset + this.window_len();
                    let Count::Ready(updated) = reconcile(end, total, current) else {
                        return true;
                    };
                    if this.page_keys.total != updated {
                        this.page_keys.total = updated;
                        this.repaint_background(cx);
                    }
                    false
                });
                if !matches!(retry, Ok(true)) {
                    break;
                }
                // Retry a superseded folder count after the next page, or
                // coalesce revisions that landed during a long search count.
                if searching {
                    delay = Duration::from_secs(2);
                }
            }
            let _ = this.update(cx, |this, _| {
                if this.generation == generation {
                    this.page_keys.counting = None;
                }
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::{Count, reconcile};

    #[test]
    fn cancelled_pages_or_changed_revisions_need_a_fresh_read() {
        assert_eq!(reconcile(100, Some(1234), false), Count::Retry);
        assert_eq!(reconcile(200, None, false), Count::Retry);
        assert_eq!(reconcile(100, Some(1234), true), Count::Ready(Some(1234)));
    }

    #[test]
    fn failures_and_counts_contradicting_the_lookahead_stay_unknown() {
        for total in [None, Some(0), Some(299), Some(300)] {
            assert_eq!(reconcile(300, total, true), Count::Ready(None));
        }
        assert_eq!(reconcile(300, Some(301), true), Count::Ready(Some(301)));
    }
}
