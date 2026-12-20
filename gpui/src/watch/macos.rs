//! FSEvents can publish while the pane is sorting a snapshot, between GPUI
//! tasks, or before the first listener exists. Keep that information until
//! the observer actually starts another read.
use event_listener::{Event, EventListener};
use notify::{Config, FsEventWatcher, RecursiveMode, Watcher};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

#[derive(Default)]
struct Signal {
    generation: AtomicU64,
    consumed: AtomicU64,
    event: Event,
}

pub(super) struct Watch {
    signal: Arc<Signal>,
    _stream: FsEventWatcher,
}

impl Watch {
    pub(super) fn open(path: &Path) -> Option<Arc<Self>> {
        let signal = Arc::new(Signal::default());
        let writer = Arc::clone(&signal);
        let mut stream = FsEventWatcher::new(
            move |_| {
                // Drops, rename notices and rescan requests also invalidate
                // the snapshot. Only the reader accesses GPUI or the disk.
                writer.generation.fetch_add(1, Ordering::Release);
                writer.event.notify(usize::MAX);
            },
            Config::default().with_fsevent_latency(Duration::from_millis(12)),
        )
        .ok()?;
        stream.watch(path, RecursiveMode::NonRecursive).ok()?;
        Some(Arc::new(Self {
            signal,
            _stream: stream,
        }))
    }

    pub(super) fn listen(&self) -> Option<EventListener> {
        // Subscribe first so a change between the check and await wakes us.
        let listener = self.signal.event.listen();
        if self.clean_generation().is_none() {
            self.signal.event.notify(usize::MAX);
        }
        Some(listener)
    }

    pub(super) fn changed(&self) -> Option<bool> {
        let generation = self.signal.generation.load(Ordering::Acquire);
        Some(self.signal.consumed.swap(generation, Ordering::AcqRel) != generation)
    }

    pub(super) fn clean_generation(&self) -> Option<u64> {
        let consumed = self.signal.consumed.load(Ordering::Acquire);
        (self.signal.generation.load(Ordering::Acquire) == consumed).then_some(consumed)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.signal.event.notify(usize::MAX);
    }
}
