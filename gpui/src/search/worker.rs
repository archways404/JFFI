use super::{Engine, Process, Result, Server};
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicU64, Ordering},
    mpsc::{self, SyncSender},
};

const CLOSED: u64 = u64::MAX;
const SUPERSEDED: &str = "Read superseded.";

#[derive(Default)]
struct Pane {
    latest: AtomicU64,
    // Only background readers take this lock. The protocol is strictly sequential.
    idle: Mutex<Option<(Process, Server)>>,
    // A blocked pipe read must never hold the child handle needed to interrupt it.
    active: Mutex<Option<(u64, Process)>>,
}

impl Pane {
    fn supervise(self: &Arc<Self>) -> Result<SyncSender<()>> {
        // A single pending wakeup covers every change since the last check.
        let (wake, events) = mpsc::sync_channel(1);
        let pane = self.clone();
        std::thread::Builder::new()
            .name("search-interrupt".into())
            .spawn(move || {
                while events.recv().is_ok() {
                    let mut active = pane.active.lock().unwrap();
                    let latest = pane.latest.load(Ordering::Acquire);
                    if active.as_ref().is_some_and(|(id, _)| *id != latest) {
                        active.take();
                    }
                    if latest == CLOSED {
                        break;
                    }
                }
                // Reap the idle process here, never in the UI's drop path.
                pane.idle.lock().unwrap().take();
            })
            .map_err(|e| e.to_string())?;
        Ok(wake)
    }
}

#[derive(Default)]
pub struct Search {
    pane: Arc<Pane>,
    // Standalone engines have no UI owner. Drop their process synchronously
    // with the last handle so the caller can immediately remove its profile.
    wake: Option<Arc<OnceLock<SyncSender<()>>>>,
    id: u64,
    owner: bool,
}

impl Clone for Search {
    fn clone(&self) -> Self {
        Self {
            pane: self.pane.clone(),
            wake: self.wake.clone(),
            id: self.id,
            owner: false,
        }
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        if self.owner {
            self.signal(CLOSED);
        }
    }
}

impl Search {
    pub(crate) fn for_pane() -> Self {
        Self {
            pane: Default::default(),
            wake: Some(Default::default()),
            id: 0,
            owner: true,
        }
    }

    fn signal(&self, id: u64) {
        self.pane.latest.store(id, Ordering::Release);
        self.notify();
    }

    fn notify(&self) {
        if let Some(wake) = self.wake.as_ref().and_then(|wake| wake.get()) {
            let _ = wake.try_send(());
        }
    }

    pub(crate) fn advance(&mut self) {
        // A delayed job (including a watcher or restore batch) is only a snapshot.
        // It cannot promote itself to the foreground by starting work late.
        if self.owner {
            self.id += 1;
            self.signal(self.id);
        }
    }

    pub(crate) fn is_current(&self) -> bool {
        self.id == self.pane.latest.load(Ordering::Acquire)
    }

    /// Temporary profiles must release SQLite's mapping before their directory
    /// is removed. Run on a background executor after the last measurement.
    pub(crate) fn close_and_wait(self) {
        self.signal(CLOSED);
        // Interrupt an in-flight pipe read before waiting for its idle slot.
        self.pane.active.lock().unwrap().take();
        self.pane.idle.lock().unwrap().take();
    }

    fn check(&self) -> Result<()> {
        if self.is_current() {
            Ok(())
        } else {
            Err(SUPERSEDED.into())
        }
    }

    /// Only pane-owned readers persist across live navigation. Standalone
    /// commands must remain independent of the search worker and its lifetime.
    pub(crate) fn try_browse(
        &self,
        engine: &Engine,
        path: &std::path::Path,
    ) -> Option<Result<Vec<super::Entry>>> {
        self.wake.as_ref()?;
        let path = path.to_str()?;
        let result = self.read(engine, false, |server| {
            #[cfg(windows)]
            {
                server.browse_packed(path)
            }
            #[cfg(not(windows))]
            server.reply(&serde_json::json!({"read":{"browse":path}}))
        });
        match result {
            // Use the streaming CLI for a large listing or an older engine.
            Ok(Err(why)) if matches!(why.as_str(), "ListingTooLarge" | "UnknownField") => None,
            // A valid filesystem error needs no second open, especially on a share.
            Ok(reply) => Some(reply),
            // A busy or broken pipe can fall back unless navigation cancelled it.
            Err(_) if self.is_current() => None,
            Err(why) => Some(Err(why)),
        }
    }

    pub(super) fn read<T>(
        &self,
        engine: &Engine,
        wait: bool,
        request: impl FnOnce(&mut Server) -> Result<T>,
    ) -> Result<T> {
        self.check()?;
        let mut slot = if wait {
            self.pane.idle.lock().map_err(|e| e.to_string())?
        } else {
            // Directory navigation can use the existing CLI fallback when busy.
            self.pane.idle.try_lock().map_err(|e| e.to_string())?
        };
        if let Some(wake) = &self.wake
            && wake.get().is_none()
        {
            // The slot serializes startup. Recheck even if the pane was closed
            // before the supervisor could receive its first notification.
            wake.set(self.pane.supervise()?).unwrap();
            self.notify();
        }
        self.check()?;
        if slot.is_none() {
            *slot = Some(Server::start(engine)?);
        }
        let mut server = {
            let mut active = self.pane.active.lock().unwrap();
            // Check under the same lock as the supervisor so a cancellation
            // during startup leaves the unused process warm for the next read.
            self.check()?;
            let (process, server) = slot.take().unwrap();
            *active = Some((self.id, process));
            server
        };
        let result = request(&mut server);
        let process = self.pane.active.lock().unwrap().take();
        if result.is_ok()
            && let Some((_, process)) = process
        {
            *slot = Some((process, server));
        }
        self.check()?;
        result
    }
}

#[cfg(test)]
mod tests;
