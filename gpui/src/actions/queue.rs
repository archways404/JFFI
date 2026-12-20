mod conflicts;
use super::*;
use crate::view::tool;
use conflicts::Conflicts;
#[cfg(windows)]
pub(super) use conflicts::retain_selected;
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    tooltip::Tooltip,
};
use gpui_kit_assets::IconName as Icon;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
};

pub(super) enum Request {
    Indexed(Job, Vec<Source>),
    #[cfg(windows)]
    Live(live::Transfer),
    #[cfg(windows)]
    Import(Key, transfer::imports::Selection),
}

impl Request {
    fn summary(&self) -> (bool, usize) {
        match self {
            Self::Indexed(job, items) => {
                (matches!(job, Job::Copy(_) | Job::KeepBoth(_)), items.len())
            }
            #[cfg(windows)]
            Self::Live(t) => (t.copy, t.paths.len()),
            #[cfg(windows)]
            Self::Import(_, items) => (true, items.len()),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
enum State {
    #[default]
    Running,
    Pausing,
    Paused,
    Cancelling,
}

#[derive(Default)]
pub(super) struct Progress {
    state: Mutex<State>,
    wake: Condvar,
    processed: AtomicUsize,
}

impl Progress {
    fn state(&self) -> State {
        *self.state.lock().unwrap()
    }

    fn set_paused(&self, pause: bool) {
        let mut state = self.state.lock().unwrap();
        match (*state, pause) {
            (State::Running, true) => *state = State::Pausing,
            (State::Paused | State::Pausing, false) => {
                *state = State::Running;
                self.wake.notify_all();
            }
            _ => {}
        }
    }

    pub(super) fn cancel(&self) {
        *self.state.lock().unwrap() = State::Cancelling;
        self.wake.notify_all();
    }

    pub(super) fn cancelled(&self) -> bool {
        self.state() == State::Cancelling
    }

    // Only the worker acknowledges a pause, between complete writes.
    pub(super) fn before_next(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        while matches!(*state, State::Pausing | State::Paused) {
            *state = State::Paused;
            state = self.wake.wait(state).unwrap();
        }
        *state == State::Running
    }

    pub(super) fn record(&self, count: usize) {
        self.processed.store(count, Relaxed);
    }

    pub(super) fn count(&self) -> usize {
        self.processed.load(Relaxed)
    }
}

fn short_destination(path: &str) -> &str {
    std::path::Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path)
}

struct Pending {
    id: usize,
    request: Request,
    destination: String,
}

struct Active {
    id: usize,
    conflicts: Option<Conflicts>,
    destination: String,
    copy: bool,
    total: usize,
    progress: Arc<Progress>,
}

#[derive(Default)]
pub(super) struct Queue {
    active: Option<Active>,
    pending: VecDeque<Pending>,
    next_id: usize,
    errors: Vec<String>,
    skipped: bool,
    ticker: Option<Task<()>>,
}

impl Drop for Active {
    fn drop(&mut self) {
        // Closing a pane must never strand a sleeping worker.
        if matches!(self.progress.state(), State::Pausing | State::Paused) {
            self.progress.cancel();
        }
    }
}

impl Queue {
    fn push(&mut self, request: Request, destination: String) {
        let id = self.next_id;
        self.next_id += 1;
        self.pending.push_back(Pending {
            id,
            request,
            destination,
        });
    }

    fn remove(&mut self, id: usize) {
        if let Some(index) = self.pending.iter().position(|job| job.id == id) {
            self.pending.remove(index);
        }
    }

    fn resolve_conflicts(&mut self, id: usize, keep: bool) -> bool {
        let Some(active) = self.active.as_mut().filter(|job| job.id == id) else {
            return false;
        };
        let Some(choice) = active.conflicts.take() else {
            return false;
        };
        self.skipped |= !keep || choice.any_skipped();
        if keep && let Some(request) = choice.into_retry() {
            self.pending.push_front(Pending {
                id: self.next_id,
                destination: active.destination.clone(),
                request,
            });
            self.next_id += 1;
        }
        true
    }

    fn start_next(&mut self) -> Option<(Request, Arc<Progress>)> {
        if self.active.is_some() {
            return None;
        }
        let Pending {
            id,
            request,
            destination,
        } = self.pending.pop_front()?;
        let (copy, total) = request.summary();
        let progress = Arc::new(Progress::default());
        self.active = Some(Active {
            id,
            conflicts: None,
            destination,
            copy,
            total,
            progress: progress.clone(),
        });
        Some((request, progress))
    }
}

impl Explorer {
    pub(crate) fn transferring(&self) -> bool {
        self.actions.queue.active.is_some()
    }

    pub(super) fn enqueue(&mut self, request: Request, cx: &mut Context<Self>) {
        if !self.transferring() {
            self.smooth.reset("pending-transfers");
            self.error = None;
        }
        // Snapshot the display path before navigation can change the listing.
        let destination = match &request {
            #[cfg(windows)]
            Request::Live(t) => t.dest.display().to_string(),
            #[cfg(windows)]
            Request::Import(dest, _) => self.queue_destination(*dest, cx),
            Request::Indexed(Job::Copy(dest) | Job::KeepBoth(dest) | Job::Move(dest), _) => {
                self.queue_destination(*dest, cx)
            }
            Request::Indexed(_, _) => unreachable!("only transfers are queued"),
        };
        self.actions.queue.push(request, destination);
        self.start_next(cx);
        cx.notify();
    }

    fn queue_destination(&self, dest: Key, cx: &App) -> String {
        if let Some(peer) = self.other_pane()
            && peer.read(cx).indexed_destination() == Some(dest)
            && let Some(path) = peer.read(cx).current_address()
        {
            return path;
        }
        let Some(root) = self.roots.iter().find(|r| r.root_id == dest.0) else {
            return format!("Root {} / folder {}", dest.0, dest.1);
        };
        if dest.1 == 0 {
            return root.path.clone();
        }
        let mut path = std::path::PathBuf::from(&root.path);
        if self.query.root == Some(dest.0)
            && let Some(i) = self.query.trail.iter().position(|f| f.id == dest.1)
        {
            path.extend(self.query.trail[..=i].iter().map(|f| &f.name));
        } else if let Some(row) = self.rows.iter().find(|r| key(r) == dest) {
            let trail = if self.query.searching() {
                &row.trail
            } else {
                &self.query.trail
            };
            path.extend(trail.iter().map(|f| &f.name));
            path.push(&row.name);
        } else {
            if let Some(pin) = self
                .layout
                .indexed_pins()
                .find(|pin| (pin.root, pin.id) == dest)
            {
                path.extend(pin.trail.iter().map(|f| &f.name));
            } else {
                path.push(format!("Folder #{}", dest.1));
            }
        }
        path.display().to_string()
    }

    fn start_next(&mut self, cx: &mut Context<Self>) {
        let Some((request, progress)) = self.actions.queue.start_next() else {
            return;
        };
        let observed = progress.clone();
        self.actions.queue.ticker = Some(cx.spawn(async move |this, cx| {
            let mut last = (0, State::Running);
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let count = (observed.count(), observed.state());
                if count != last {
                    last = count;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }
        }));
        match request {
            Request::Indexed(job, items) => self.run_indexed(job, items, Some(progress), cx),
            #[cfg(windows)]
            Request::Live(t) => self.run_live_transfer(t, progress, cx),
            #[cfg(windows)]
            Request::Import(dest, items) => self.run_import(dest, items, progress, cx),
        }
    }

    pub(super) fn finish_copy(
        &mut self,
        conflicts: Option<Request>,
        message: Option<String>,
        cancelled: bool,
        cx: &mut Context<Self>,
    ) {
        let queue = &mut self.actions.queue;
        if cancelled
            || conflicts.is_some()
                && queue
                    .active
                    .as_ref()
                    .is_some_and(|job| job.progress.cancelled())
        {
            return self.finish_transfer(
                Some(format!("Cancelled. {}", message.unwrap_or_default())),
                cx,
            );
        }
        if let Some(request) = conflicts
            && let Some(active) = &mut queue.active
        {
            // No worker or timer stays alive while the user decides. Keep the
            // queue in order and show successful copies in both panes now.
            active.conflicts = Some(Conflicts::new(request));
            queue.ticker = None;
            queue.errors.extend(message);
            self.refresh_peer(cx);
            if self.operation.is_none() {
                self.reload_in_place(cx);
            }
            cx.notify();
            return;
        }
        self.finish_transfer(message, cx);
    }

    fn choose_conflicts(&mut self, id: usize, keep: bool, cx: &mut Context<Self>) {
        if self.actions.queue.resolve_conflicts(id, keep) {
            self.smooth.reset("copy-conflicts");
            self.finish_transfer(None, cx);
        }
    }

    pub(super) fn finish_transfer(&mut self, message: Option<String>, cx: &mut Context<Self>) {
        let queue = &mut self.actions.queue;
        queue.active = None;
        queue.ticker = None;
        queue.errors.extend(message);
        if queue.pending.is_empty() {
            let errors = std::mem::take(&mut queue.errors);
            let skipped = std::mem::take(&mut queue.skipped);
            self.refresh_peer(cx);
            // A paste prompt or clipboard import may still depend on this generation.
            if self.operation.is_none() {
                self.reload_in_place(cx);
            } else {
                let generation = self.generation;
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await;
                        let waiting = this.update(cx, |this, cx| {
                            if this.generation != generation || this.transferring() {
                                return false;
                            }
                            if this.operation.is_some() {
                                return true;
                            }
                            let error = this.error.take();
                            this.reload_in_place(cx);
                            this.error = error;
                            false
                        });
                        if !matches!(waiting, Ok(true)) {
                            break;
                        }
                    }
                })
                .detach();
            }
            if errors.is_empty() {
                self.inform(
                    if skipped {
                        "Transfer complete · Existing items skipped"
                    } else {
                        "Transfer complete"
                    },
                    cx,
                );
            } else {
                self.error = Some(errors.join(" "));
            }
        } else {
            self.start_next(cx);
        }
        cx.notify();
    }

    pub(crate) fn queue_bar(&self, cx: &mut Context<Self>) -> Div {
        let queue = &self.actions.queue;
        let Some(active) = &queue.active else {
            return div();
        };
        let p = self.palette();
        let processed = active.progress.count();
        let waiting = queue.pending.len();
        let state = active.progress.state();
        let action = match state {
            State::Cancelling => "Cancelling",
            State::Pausing => "Pausing",
            State::Paused => "Paused",
            State::Running if active.copy => "Copying",
            State::Running => "Moving",
        };
        let pause = state == State::Running;
        let progress = active.progress.clone();
        let cancel = progress.clone();
        let status = format!("{action} {processed}/{}", active.total);
        let full = format!("{status} → {}", active.destination);
        let row = || {
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap_1()
                .h(crate::ui(28.))
        };
        let header = if let Some(conflicts) = &active.conflicts {
            self.conflict_panel(active, conflicts, cx)
        } else {
            row()
                .child(
                    div()
                        .id("transfer-status")
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(format!(
                            "{status} → {}",
                            short_destination(&active.destination)
                        ))
                        .tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx)),
                )
                .when(state != State::Cancelling, |s| {
                    let (glyph, label) = if pause {
                        (Icon::Pause, "Pause transfer after current batch or item")
                    } else {
                        (Icon::Play, "Resume transfer")
                    };
                    s.child(
                        tool("pause-transfer", glyph, label)
                            .small()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                progress.set_paused(pause);
                                cx.notify();
                            })),
                    )
                    .child(
                        tool("cancel-transfer", Icon::X, "Cancel current transfer")
                            .small()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cancel.cancel();
                                cx.notify();
                            })),
                    )
                })
        };
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .min_w_0()
            .px_2()
            .py_1()
            .bg(rgba((p.panel << 8) | 0x70))
            .text_sm()
            .text_color(rgb(p.text))
            .child(header)
            .when(active.conflicts.is_none(), |s| {
                s.child(
                    div().h(crate::ui(3.)).rounded_full().bg(rgb(p.line)).child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(rgb(p.accent))
                            .w(relative(processed as f32 / active.total.max(1) as f32)),
                    ),
                )
            })
            .when(waiting > 0, |s| {
                let mut list = div()
                    .id("pending-transfers")
                    .max_h(crate::ui(84.))
                    .map(|el| self.smooth.vertical("pending-transfers", el, cx));
                for pending in &queue.pending {
                    let id = pending.id;
                    let (copy, count) = pending.request.summary();
                    let verb = if copy { "Copy" } else { "Move" };
                    let full = format!("{verb} {count} → {}", pending.destination);
                    let label = format!("Cancel queued transfer: {full}");
                    list = list.child(
                        row()
                            .child(
                                div()
                                    .id(("destination", id))
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(format!(
                                        "{verb} {count} → {}",
                                        short_destination(&pending.destination)
                                    ))
                                    .tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx)),
                            )
                            .child(
                                Button::new(("cancel-pending", id))
                                    .ghost()
                                    .small()
                                    .icon(gpui_component::Icon::default().path(Icon::X.path()))
                                    .tooltip(label.clone())
                                    .accessibility_label(label)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.actions.queue.remove(id);
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                let through = queue.next_id;
                s.child(
                    row()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(p.muted))
                                .child(format!("{waiting} queued")),
                        )
                        .child(
                            tool(
                                "clear-transfers",
                                Icon::Trash,
                                "Remove all queued transfers",
                            )
                            .small()
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.actions.queue.pending.retain(|job| job.id >= through);
                                    cx.notify();
                                },
                            )),
                        ),
                )
                .child(list)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Job, Queue, Request, Source, State};

    #[test]
    fn narrow_labels_keep_the_destination_folder_or_root() {
        assert_eq!(super::short_destination("long/path/to/target"), "target");
        assert_eq!(super::short_destination("/"), "/");
        #[cfg(windows)]
        assert_eq!(super::short_destination("D:/"), "D:/");
    }

    fn queued(count: i64) -> Queue {
        let mut queue = Queue::default();
        for n in 1..=count {
            queue.push(
                Request::Indexed(Job::Copy((1, n)), vec![Source::new((1, 4), &[])]),
                format!("folder {n}"),
            );
        }
        queue
    }

    #[test]
    fn pending_cancellation_survives_queue_advancement() {
        let mut queue = queued(4);
        let first = queue.pending[0].id;
        let third = queue.pending[2].id;
        let (_, active) = queue.start_next().unwrap();
        queue.remove(first);
        queue.remove(third);
        queue.remove(third);
        assert!(!active.cancelled());
        assert_eq!(
            queue
                .pending
                .iter()
                .map(|j| j.destination.as_str())
                .collect::<Vec<_>>(),
            ["folder 2", "folder 4"]
        );
        queue.active = None;
        queue.start_next().unwrap();
        assert_eq!(queue.active.unwrap().destination, "folder 2");
    }

    #[test]
    fn paused_worker_wakes_on_resume_cancel_or_close() {
        use std::{
            sync::mpsc,
            thread,
            time::{Duration, Instant},
        };
        for action in ["resume", "cancel", "close"] {
            let mut queue = queued(1);
            let (_, progress) = queue.start_next().unwrap();
            progress.set_paused(true);
            assert_eq!(progress.state(), State::Pausing);
            let worker = progress.clone();
            let (send, receive) = mpsc::channel();
            let task = thread::spawn(move || send.send(worker.before_next()).unwrap());
            let deadline = Instant::now() + Duration::from_secs(3);
            while progress.state() != State::Paused {
                assert!(Instant::now() < deadline);
                thread::yield_now();
            }
            assert!(receive.try_recv().is_err());
            match action {
                "resume" => progress.set_paused(false),
                "cancel" => {
                    progress.cancel();
                    progress.set_paused(false);
                }
                _ => drop(queue),
            }
            assert_eq!(
                receive.recv_timeout(Duration::from_secs(3)).unwrap(),
                action == "resume"
            );
            task.join().unwrap();
        }
    }

    #[test]
    fn conflict_choices_are_scoped_and_retry_only_the_conflicts_before_the_next_job() {
        for keep in [true, false] {
            let mut queue = queued(2);
            queue.start_next().unwrap();
            let active = queue.active.as_mut().unwrap();
            let id = active.id;
            active.conflicts = Some(super::Conflicts::new(Request::Indexed(
                Job::KeepBoth((1, 1)),
                vec![Source::new((1, 9), &[])],
            )));
            assert!(queue.start_next().is_none());
            assert!(!queue.resolve_conflicts(id + 1, keep));
            assert!(queue.resolve_conflicts(id, keep));
            assert!(!queue.resolve_conflicts(id, keep));
            assert_eq!(queue.skipped, !keep);
            queue.active = None;
            if keep {
                let (retry, progress) = queue.start_next().unwrap();
                assert!(
                    matches!(retry, Request::Indexed(Job::KeepBoth((1, 1)), items) if items.len() == 1 && items[0].key() == (1, 9))
                );
                assert_eq!(progress.count(), 0);
                assert_ne!(queue.active.as_ref().unwrap().id, id);
                queue.active = None;
            }
            assert!(matches!(
                queue.start_next().unwrap().0,
                Request::Indexed(Job::Copy((1, 2)), _)
            ));
        }
    }

    #[test]
    fn fifo_cancellation_is_scoped_to_the_current_job() {
        let mut queue = queued(3);
        let (first, progress) = queue.start_next().unwrap();
        assert!(matches!(first, Request::Indexed(Job::Copy((1, 1)), _)));
        assert!(queue.start_next().is_none());
        progress.cancel();
        assert!(queue.active.as_ref().unwrap().progress.cancelled());
        queue.active = None;
        let (next, progress) = queue.start_next().unwrap();
        assert!(matches!(next, Request::Indexed(Job::Copy((1, 2)), _)));
        assert!(!progress.cancelled());
        queue.pending.clear();
        assert!(queue.active.is_some());
        queue.active = None;
        assert!(queue.start_next().is_none());
    }
}
