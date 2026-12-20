//! Wake the shared status reader after an index commit. Notifications
//! are hints only. The revision marker remains the source of truth.
use super::Directory;
use gpui::{AppContext, AsyncApp};
use std::{
    future::poll_fn,
    path::Path,
    pin::pin,
    task::Poll,
    time::{Duration, Instant},
};

// WAL writes can wake the directory monitor just before the revision is
// published. Leave room for a prompt follow-up after the first snapshot.
const FIRST: Duration = Duration::from_millis(if cfg!(windows) { 2 } else { 8 });

#[derive(Default)]
pub(crate) struct Profile {
    directory: Option<Directory>,
    delay: Duration,
}

impl Profile {
    pub(crate) async fn attach(&mut self, database: &Path, cx: &AsyncApp) {
        if self.directory.is_none()
            && let Some(path) = database.parent()
        {
            let path = path.to_owned();
            self.directory = cx
                .background_spawn(async move { Directory::open(&path) })
                .await;
        }
    }

    fn coalesce(&mut self, quiet: Duration) -> Duration {
        // A whole-drive index can publish several revisions per second.
        // Slow the reader during sustained activity and recover after a lull.
        self.delay = if self.delay.is_zero() || quiet >= Duration::from_millis(250) {
            FIRST
        } else {
            (self.delay * 2).min(Duration::from_millis(400))
        };
        self.delay
    }

    pub(crate) async fn wait(&mut self, due: Instant, cx: &AsyncApp) {
        let armed = Instant::now();
        let timer = cx
            .background_executor()
            .timer(due.saturating_duration_since(armed));
        let signal = self.directory.as_ref().and_then(|watch| watch.0.listen());
        if let Some(signal) = signal {
            if signalled(signal, timer).await {
                let delay = self
                    .coalesce(armed.elapsed())
                    .min(due.saturating_duration_since(Instant::now()));
                super::wait_for_batch(cx, delay).await;
            }
            // Re-arm before taking the snapshot so a later write stays pending.
            if self
                .directory
                .as_ref()
                .and_then(Directory::changed)
                .is_none()
            {
                self.directory = None;
            }
        } else {
            // Fall back to the regular status check. Retry attachment there.
            self.directory = None;
            timer.await;
        }
    }
}

async fn signalled(signal: impl Future<Output = ()>, timeout: impl Future<Output = ()>) -> bool {
    let mut signal = pin!(signal);
    let mut timeout = pin!(timeout);
    poll_fn(|cx| {
        if timeout.as_mut().poll(cx).is_ready() {
            return Poll::Ready(false);
        }
        signal.as_mut().poll(cx).map(|()| true)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::{Duration, FIRST, Profile, signalled};
    use std::{
        future::{pending, ready},
        pin::pin,
        task::{Context, Poll, Waker},
    };

    #[test]
    fn sustained_profile_writes_back_off_and_quiet_resets_the_delay() {
        let mut profile = Profile::default();
        let delays: &[u64] = if cfg!(windows) {
            &[2, 4, 8, 16, 32, 64, 128, 256, 400, 400]
        } else {
            &[8, 16, 32, 64, 128, 256, 400, 400]
        };
        for &ms in delays {
            assert_eq!(
                profile.coalesce(Duration::from_millis(30)),
                Duration::from_millis(ms)
            );
        }
        assert_eq!(profile.coalesce(Duration::from_millis(250)), FIRST);
    }

    #[test]
    fn directory_notifications_wake_early_without_starving_maintenance() {
        let cx = &mut Context::from_waker(Waker::noop());
        assert_eq!(
            pin!(signalled(ready(()), pending())).poll(cx),
            Poll::Ready(true)
        );
        assert_eq!(
            pin!(signalled(pending(), ready(()))).poll(cx),
            Poll::Ready(false)
        );
        assert_eq!(
            pin!(signalled(ready(()), ready(()))).poll(cx),
            Poll::Ready(false)
        );
        assert!(pin!(signalled(pending(), pending())).poll(cx).is_pending());
    }
}
