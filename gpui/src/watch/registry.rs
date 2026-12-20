//! Windows can refuse a directory rename while a change notification is
//! open in a descendant. Coordinate only watches owned by this process.
use super::Notification;
use crate::indexed_path::folded;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};

static WATCHES: Mutex<Registry> = Mutex::new(Registry {
    active: Vec::new(),
    paused: Vec::new(),
});

struct Registry {
    active: Vec<Weak<Watch>>,
    paused: Vec<Weak<Pause>>,
}

impl Registry {
    fn blocked(&mut self, path: &Path) -> bool {
        self.paused.retain(|p| p.strong_count() > 0);
        self.paused
            .iter()
            .filter_map(Weak::upgrade)
            .any(|p| p.includes(path))
    }
}

pub(crate) struct Pause(HashSet<PathBuf>);

impl Pause {
    fn includes(&self, path: &Path) -> bool {
        path.ancestors().any(|ancestor| self.0.contains(ancestor))
    }
}

/// Keep this guard until the checked handles have been closed. Dropping
/// the last guard lets each interrupted listing re-arm on its next tick,
/// even on early return, collision or rollback.
pub(crate) fn pause(paths: impl Iterator<Item = PathBuf>) -> Option<Arc<Pause>> {
    let paths = paths.map(|p| folded(&p)).collect::<HashSet<_>>();
    if paths.is_empty() {
        return None;
    }
    let guard = Arc::new(Pause(paths));
    let affected: Vec<_> = {
        let mut registry = WATCHES.lock().unwrap();
        registry.paused.retain(|p| p.strong_count() > 0);
        registry.paused.push(Arc::downgrade(&guard));
        registry
            .active
            .iter()
            .filter_map(Weak::upgrade)
            .filter(|watch| guard.includes(&watch.path))
            .collect()
    };
    for watch in affected {
        watch.handle.lock().unwrap().take();
    }
    Some(guard)
}

pub(super) struct Watch {
    path: PathBuf,
    handle: Mutex<Option<Notification>>,
}

impl Watch {
    pub(super) fn open(path: &Path) -> Option<Arc<Self>> {
        let watch = Arc::new(Self {
            path: folded(path),
            handle: Mutex::new(None),
        });
        {
            // Publish the slot before opening. A concurrent pause can
            // wait for this one handle without blocking unrelated folders.
            let mut slot = watch.handle.lock().unwrap();
            let mut registry = WATCHES.lock().unwrap();
            registry.active.retain(|w| w.strong_count() > 0);
            registry.active.push(Arc::downgrade(&watch));
            let blocked = registry.blocked(&watch.path);
            drop(registry);
            if !blocked {
                *slot = Some(Notification::open(path)?);
            }
        }
        Some(watch)
    }

    pub(super) fn listen(&self) -> Option<event_listener::EventListener> {
        let slot = self.handle.lock().unwrap();
        let notice = slot.as_ref()?;
        notice.listen()
    }

    pub(super) fn changed(&self) -> Option<bool> {
        self.handle.lock().unwrap().as_mut()?.changed()
    }

    pub(super) fn clean_generation(&self) -> Option<u64> {
        let slot = self.handle.lock().unwrap();
        let notice = slot.as_ref()?;
        (!notice.pending()?).then_some(notice.generation)
    }

    pub(super) fn interrupted(&self) -> bool {
        self.handle.lock().unwrap().is_none()
    }

    pub(super) fn blocked(&self) -> bool {
        WATCHES.lock().unwrap().blocked(&self.path)
    }
}
