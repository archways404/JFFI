//! Wake open live folders and the shared profile reader on filesystem changes.
//! Only the listing task consumes a signal, so a filter edit cannot lose it.
use crate::{Explorer, Query};
use gpui::{AppContext, AsyncApp, WeakEntity};
use std::time::Duration;
mod profile;
pub(crate) use profile::Profile;
#[cfg(windows)]
mod registry;
#[cfg(windows)]
mod wake;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use registry::pause;
#[cfg(windows)]
use windows::Notification;
#[cfg(target_os = "macos")]
#[path = "watch/macos.rs"]
mod registry;

#[derive(Clone)]
pub(super) struct Directory(std::sync::Arc<registry::Watch>);

const RETRY: Duration = Duration::from_millis(400);
const COALESCE: Duration = Duration::from_millis(if cfg!(windows) { 4 } else { 16 });

async fn wait_for_batch(cx: &AsyncApp, delay: Duration) {
    if delay.is_zero() {
        return;
    }
    // Keep the normal scheduler for sustained writes and for systems
    // without high-resolution waitable timers.
    #[cfg(windows)]
    if delay <= Duration::from_millis(16) && wake::short_wait(delay).await.is_some() {
        return;
    }
    cx.background_executor().timer(delay).await;
}

fn burst_delay(next: &mut Duration, quiet: Duration) -> Duration {
    // One short delay coalesces a normal save. Under sustained writes,
    // progressively return to the original polling rate.
    let delay = if quiet >= Duration::from_millis(100) {
        COALESCE
    } else {
        *next
    };
    *next = (delay * 2).min(RETRY);
    delay
}

impl Directory {
    pub fn open(path: &std::path::Path) -> Option<Self> {
        registry::Watch::open(path).map(Self)
    }

    pub(super) fn changed(&self) -> Option<bool> {
        self.0.changed()
    }

    // Checking a listing must never consume the observer's pending signal.
    pub fn clean_generation(&self) -> Option<u64> {
        self.0.clean_generation()
    }

    #[cfg(test)]
    pub(crate) fn wait_for_change(&self, duration: Duration) -> bool {
        use event_listener::Listener;
        self.0.listen().unwrap().wait_timeout(duration).is_some()
    }

    pub async fn observe(self, query: Query, this: WeakEntity<Explorer>, cx: &mut AsyncApp) {
        let mut dirty = false;
        let mut next = COALESCE;
        loop {
            let delay = if !dirty && let Some(signal) = self.0.listen() {
                let armed = std::time::Instant::now();
                signal.await;
                burst_delay(&mut next, armed.elapsed())
            } else {
                // A deferred edit or interrupted watch needs a retry even
                // without further changes. Also covers thread pool failure.
                RETRY
            };
            wait_for_batch(cx, delay).await;
            let Some(changed) = self.changed() else {
                #[cfg(windows)]
                if self.0.interrupted() {
                    if self.0.blocked() {
                        continue;
                    }
                    // Success usually replaced this task via the new path.
                    // A failed operation must also restart the old watch.
                    let _ = this.update(cx, |view, cx| view.refresh_after_rename(cx));
                }
                return;
            };
            dirty |= changed;
            if !dirty {
                continue;
            }
            let Ok(Some(engine)) = this.update(cx, |view, _| {
                (view.operation.is_none()
                    && view.edit.is_none()
                    && !view.renaming_many()
                    && !view.selecting_box()
                    && !view.preview_open())
                .then(|| view.engine.clone())
            }) else {
                continue;
            };
            let request = query.clone();
            let watch = self.clone();
            let listing = cx
                .background_spawn(async move {
                    crate::browse::Listing::refresh(&engine, &request, Some(watch))
                })
                .await;
            #[cfg(windows)]
            if self.0.interrupted() {
                continue;
            }
            let Ok(applied) = this.update(cx, |view, cx| {
                if view.operation.is_some()
                    || view.edit.is_some()
                    || view.renaming_many()
                    || view.selecting_box()
                    || view.preview_open()
                {
                    return false;
                }
                view.replace_snapshot(listing.snapshot, cx);
                match listing.rows {
                    Ok(rows) => {
                        view.anchor_refresh(&rows);
                        view.retain_selection(&rows);
                        view.replace_rows(rows, cx);
                        view.listing_failed = false;
                        view.dates = Default::default();
                    }
                    Err(e) => {
                        view.listing_failed = true;
                        view.error = Some(e);
                    }
                }
                cx.notify();
                true
            }) else {
                return;
            };
            dirty = !applied;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{COALESCE, Directory, RETRY, burst_delay};
    use event_listener::Listener;
    use std::{fs, time::Duration};

    const TIMEOUT: Duration = Duration::from_secs(3);

    #[test]
    fn coalesce_short_bursts_but_bound_the_rate_in_busy_folders() {
        let mut next = COALESCE;
        let delays: &[u64] = if cfg!(windows) {
            &[4, 8, 16, 32, 64, 128, 256, 400, 400]
        } else {
            &[16, 32, 64, 128, 256, 400, 400]
        };
        for &ms in delays {
            assert_eq!(
                burst_delay(&mut next, Duration::ZERO),
                Duration::from_millis(ms)
            );
        }
        assert_eq!(next, RETRY);
        assert_eq!(burst_delay(&mut next, Duration::from_millis(150)), COALESCE);
        assert_eq!(next, COALESCE * 2);
    }

    fn quiet_generation(watch: &Directory) -> u64 {
        // Creation and metadata events may arrive in consecutive FSEvents
        // batches. An observer consumes the whole burst before caching.
        #[cfg(target_os = "macos")]
        for _ in 0..10 {
            if !watch.wait_for_change(COALESCE * 3)
                && let Some(generation) = watch.clean_generation()
            {
                return generation;
            }
            watch.changed();
        }
        watch.clean_generation().unwrap()
    }

    #[test]
    fn wakes_for_changes_before_and_after_arming_without_consuming_the_signal() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let watch = Directory::open(dir).unwrap();
        let first = quiet_generation(&watch);
        let event = watch.0.listen().unwrap();
        fs::write(dir.join("first"), b"one").unwrap();
        event.wait_timeout(TIMEOUT).expect("missed first wake");
        assert_eq!(watch.clean_generation(), None);
        assert_eq!(watch.changed(), Some(true));
        let next = quiet_generation(&watch);
        assert_ne!(first, next);

        // A refresh did not have a wait armed while it read the directory.
        fs::write(dir.join("second"), b"two").unwrap();
        watch
            .0
            .listen()
            .unwrap()
            .wait_timeout(TIMEOUT)
            .expect("missed pending wake");
        assert_eq!(watch.changed(), Some(true));
        assert_ne!(quiet_generation(&watch), next);
    }

    #[test]
    fn cancelling_a_listener_and_reusing_the_watch_preserves_pending_changes() {
        let temp = tempfile::tempdir().unwrap();
        let watch = Directory::open(temp.path()).unwrap();
        quiet_generation(&watch);
        let cancelled = watch.0.listen().unwrap();
        drop(cancelled);
        fs::create_dir(temp.path().join("created")).unwrap();
        let replacement = watch.0.listen().unwrap();
        replacement
            .wait_timeout(TIMEOUT)
            .expect("missed change after cancellation");
        assert_eq!(watch.changed(), Some(true));
        quiet_generation(&watch);
        assert_eq!(
            watch
                .0
                .listen()
                .unwrap()
                .wait_timeout(Duration::from_millis(50)),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn pausing_wakes_the_listing_and_releases_the_rename_handle() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("before");
        let renamed = temp.path().join("after");
        fs::create_dir(&folder).unwrap();
        let watch = Directory::open(&folder).unwrap();
        let waiting = watch.0.listen().unwrap();
        let guard = super::pause([folder.clone()].into_iter()).unwrap();
        waiting.wait_timeout(TIMEOUT).expect("missed pause");
        assert!(watch.0.interrupted() && watch.0.blocked());
        assert!(watch.0.listen().is_none());
        fs::rename(&folder, &renamed).unwrap();
        drop(guard);
        assert!(!watch.0.blocked());
        assert!(Directory::open(&renamed).unwrap().0.listen().is_some());
    }

    #[test]
    fn dropping_a_signalled_wait_does_not_leave_directory_handles_open() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("active");
        for _ in 0..64 {
            fs::create_dir(&dir).unwrap();
            let watch = Directory::open(&dir).unwrap();
            let waiting = watch.0.listen().unwrap();
            let child = dir.join("child");
            fs::create_dir(&child).unwrap();
            drop(watch);
            waiting.wait_timeout(TIMEOUT).expect("missed close");
            fs::remove_dir(&child).unwrap();
            fs::remove_dir(&dir).unwrap();
        }
    }

    #[cfg(windows)]
    #[test]
    fn only_affected_watches_pause_and_all_overlapping_guards_must_finish() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("Library");
        let nested = folder.join("Albums");
        let sibling = temp.path().join("Library copy");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir(&sibling).unwrap();
        let active = Directory::open(&nested).unwrap();
        let unaffected = Directory::open(&sibling).unwrap();
        let a = super::pause([folder.canonicalize().unwrap()].into_iter()).unwrap();
        let b = super::pause([nested.clone()].into_iter()).unwrap();
        let arriving = Directory::open(&nested).unwrap();
        assert!(active.0.interrupted() && active.0.blocked());
        assert!(arriving.0.interrupted() && arriving.0.blocked());
        assert_eq!(unaffected.changed(), Some(false));
        drop(a);
        assert!(active.0.blocked());
        drop(b);
        assert!(!active.0.blocked());
        assert!(!arriving.0.blocked());
        assert_eq!(Directory::open(&nested).unwrap().changed(), Some(false));
        assert_eq!(unaffected.changed(), Some(false));
    }

    #[test]
    fn changes_rearm_without_monitoring_descendants() {
        let temp = tempfile::tempdir().unwrap();
        let child = temp.path().join("child");
        // A write directly under child can update its directory timestamp,
        // a legitimate non-recursive notification on Windows. Go one level
        // deeper and open child to settle its own metadata before arming.
        let nested = child.join("grandchild");
        std::fs::create_dir_all(&nested).unwrap();
        assert_eq!(std::fs::read_dir(&child).unwrap().count(), 1);
        let watch = Directory::open(temp.path()).unwrap();
        quiet_generation(&watch);
        for n in 0..2 {
            std::fs::write(temp.path().join(n.to_string()), b"abc").unwrap();
            assert!(watch.wait_for_change(TIMEOUT), "missed change {n}");
            assert_eq!(watch.changed(), Some(true));
            quiet_generation(&watch);
        }
        drop(watch);
        let watch = Directory::open(temp.path()).unwrap();
        quiet_generation(&watch);
        std::fs::write(nested.join("nested"), b"abc").unwrap();
        assert!(!watch.wait_for_change(Duration::from_millis(120)));
        assert_eq!(watch.changed(), Some(false));
    }
}
