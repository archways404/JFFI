//! One status reader per open profile. Slow panes skip superseded revisions
//! without holding up another pane or queuing unbounded refresh requests.
use super::{Status, status};
use event_listener::Event;
use gpui::{App, AppContext, AsyncApp, Global, Task};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

const MAINTENANCE: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Profiles(HashMap<PathBuf, Weak<Monitor>>);
impl Global for Profiles {}

struct Monitor {
    latest: Rc<Latest>,
    _task: Task<()>,
}

#[derive(Default)]
struct Latest {
    value: RefCell<Option<Rc<Status>>>,
    changed: Event,
}

impl Latest {
    fn publish(&self, status: Status, maintenance: bool) {
        // SQLite, the session and the layout also write to this directory.
        // Equal status only needs delivery on the periodic tick, e.g. for
        // a pane that had to defer an update during an edit or a transfer.
        if !maintenance && self.value.borrow().as_deref() == Some(&status) {
            return;
        }
        self.value.replace(Some(Rc::new(status)));
        self.changed.notify(usize::MAX);
    }

    async fn next(&self, seen: &mut Option<Rc<Status>>) -> Rc<Status> {
        loop {
            // Both the publisher and the receivers run on the GPUI thread.
            if let Some(value) = self.value.borrow().as_ref()
                && seen.as_ref().is_none_or(|old| !Rc::ptr_eq(old, value))
            {
                *seen = Some(value.clone());
                return value.clone();
            }
            self.changed.listen().await;
        }
    }
}

pub(crate) struct Updates {
    monitor: Rc<Monitor>,
    seen: Option<Rc<Status>>,
}

impl Updates {
    pub(crate) fn subscribe(db: &Path, cx: &mut App) -> Self {
        let profiles = &mut cx.default_global::<Profiles>().0;
        profiles.retain(|_, entry| entry.strong_count() > 0);
        let monitor = if let Some(existing) = profiles.get(db).and_then(Weak::upgrade) {
            existing
        } else {
            let latest = Rc::new(Latest::default());
            let publisher = latest.clone();
            let database = db.to_owned();
            let task = cx.spawn(async move |cx| publish(database, publisher, cx).await);
            let monitor = Rc::new(Monitor {
                latest,
                _task: task,
            });
            cx.global_mut::<Profiles>()
                .0
                .insert(db.to_owned(), Rc::downgrade(&monitor));
            monitor
        };
        Self {
            monitor,
            seen: None,
        }
    }

    pub(crate) async fn next(&mut self) -> Rc<Status> {
        self.monitor.latest.next(&mut self.seen).await
    }
}

async fn publish(database: PathBuf, latest: Rc<Latest>, cx: &mut AsyncApp) {
    let mut due = Instant::now();
    let mut changes = crate::watch::Profile::default();
    loop {
        let db = database.clone();
        let maintenance = Instant::now() >= due;
        if maintenance {
            changes.attach(&database, cx).await;
        }
        let current = cx.background_spawn(async move { status(&db) }).await;
        latest.publish(
            current.unwrap_or(Status {
                state: "unavailable",
                revision: None,
                recovery: None,
                #[cfg(target_os = "macos")]
                waiting_for_access: false,
            }),
            maintenance,
        );
        if maintenance {
            due = Instant::now() + MAINTENANCE;
        }
        changes.wait(due, cx).await;
    }
}

#[cfg(test)]
mod tests {
    use super::{Latest, Status};
    use std::{
        pin::pin,
        rc::Rc,
        task::{Context, Poll, Waker},
    };

    fn snapshot(revision: &str) -> Status {
        Status {
            state: "running",
            revision: Some(revision.into()),
            recovery: None,
            #[cfg(target_os = "macos")]
            waiting_for_access: false,
        }
    }

    fn receive(latest: &Latest, last: &mut Option<Rc<Status>>) -> Poll<Rc<Status>> {
        pin!(latest.next(last)).poll(&mut Context::from_waker(Waker::noop()))
    }

    #[test]
    fn panes_consume_the_latest_revision_independently() {
        let latest = Latest::default();
        let (mut fast, mut slow) = (None, None);
        assert!(receive(&latest, &mut fast).is_pending());
        latest.publish(snapshot("one"), false);
        assert!(receive(&latest, &mut fast).is_ready());
        assert!(receive(&latest, &mut slow).is_ready());
        latest.publish(snapshot("two"), false);
        assert!(receive(&latest, &mut fast).is_ready());
        latest.publish(snapshot("three"), false);
        let expected = Poll::Ready(Rc::new(snapshot("three")));
        assert_eq!(receive(&latest, &mut slow), expected);
        assert_eq!(receive(&latest, &mut fast), expected);
        assert!(receive(&latest, &mut slow).is_pending());
    }

    #[test]
    fn unchanged_writes_are_quiet_but_deferred_refreshes_get_a_retry() {
        let latest = Latest::default();
        let mut last = None;
        latest.publish(snapshot("one"), true);
        assert!(receive(&latest, &mut last).is_ready());
        latest.publish(snapshot("one"), false);
        assert!(receive(&latest, &mut last).is_pending());
        latest.publish(snapshot("one"), true);
        assert!(receive(&latest, &mut last).is_ready());
        latest.publish(
            Status {
                recovery: Some(crate::worker::Recovery {
                    checked: 50,
                    access: true,
                }),
                ..snapshot("one")
            },
            false,
        );
        assert!(receive(&latest, &mut last).is_ready());
        assert_eq!(last.unwrap().recovery.unwrap().checked, 50);
    }
}
