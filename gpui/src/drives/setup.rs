//! The selection is a snapshot of mounted volumes. A queued scan must never
//! silently adopt a different disk that appears at the same mount point.
use super::{Drive, Explorer, Location, Scan, scan::Counts};
use crate::{engine::Result, settings::SetupState, worker};
use gpui::{AppContext, Context, Window};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Setup {
    pub selected: Vec<Drive>,
    pub customizing: bool,
    initialized: bool,
    pub access_reviewed: bool,
    pub jobs: Vec<Job>,
    pub error: Option<String>,
}

pub(super) struct Job {
    pub drive: Drive,
    pub status: Status,
}

pub(super) enum Status {
    Waiting,
    Indexing(Instant),
    Done(Counts, Duration),
    Failed(String),
    Stopped,
}

impl Setup {
    pub fn reviewing_access(&self) -> bool {
        cfg!(target_os = "macos") && !self.customizing && !self.access_reviewed
    }

    fn choosing_drives(&self) -> bool {
        !self.customizing && !self.reviewing_access() && self.jobs.is_empty()
    }

    pub(super) fn on_launch(state: SetupState) -> Option<Self> {
        (state != SetupState::Complete).then(|| Self {
            customizing: state == SetupState::New,
            // An interrupted session might have deliberately excluded the
            // startup disk. Only suggest it on a fresh setup.
            initialized: state == SetupState::Indexing,
            ..Self::default()
        })
    }

    pub fn reconcile(&mut self, connected: &[Drive], roots: &[Location]) {
        if !self.choosing_drives() {
            return;
        }
        self.selected
            .retain(|d| d.available(roots) && connected.contains(d));
        // Offer the startup disk once. A refresh must respect deselection.
        if !self.initialized && !connected.is_empty() {
            self.initialized = true;
            if let Some(system) = connected.iter().find(|d| d.startup && d.available(roots)) {
                self.selected.push(system.clone());
            }
        }
    }

    pub fn select(&mut self, drive: &Drive, checked: bool) {
        self.selected.retain(|d| d != drive);
        if checked {
            self.selected.push(drive.clone());
        }
    }

    fn enqueue(&mut self, connected: &[Drive], roots: &[Location]) {
        if self.customizing || self.reviewing_access() {
            return;
        }
        self.jobs.clear();
        self.reconcile(connected, roots);
        self.jobs = connected
            .iter()
            .filter(|drive| self.selected.contains(drive))
            .map(|drive| Job {
                drive: drive.clone(),
                status: Status::Waiting,
            })
            .collect();
    }

    fn next(&mut self) -> Option<Drive> {
        let job = self
            .jobs
            .iter_mut()
            .find(|j| matches!(j.status, Status::Waiting))?;
        job.status = Status::Indexing(Instant::now());
        Some(job.drive.clone())
    }

    fn record(&mut self, result: Result<Option<i64>>, progress: (Counts, bool)) {
        let (counts, stopping) = progress;
        if let Some(job) = self
            .jobs
            .iter_mut()
            .find(|j| matches!(j.status, Status::Indexing(_)))
            && let Status::Indexing(started) = job.status
        {
            job.status = match result {
                Ok(Some(_)) => Status::Done(counts, started.elapsed()),
                Ok(None) => Status::Stopped,
                Err(e) => Status::Failed(e),
            };
        }
        if stopping {
            for job in &mut self.jobs {
                if matches!(job.status, Status::Waiting) {
                    job.status = Status::Stopped;
                }
            }
        }
    }

    pub fn complete(&self) -> bool {
        !self.jobs.is_empty()
            && self
                .jobs
                .iter()
                .all(|job| matches!(job.status, Status::Done(..)))
    }

    pub fn totals(&self, current: Counts) -> Counts {
        self.jobs.iter().fold(current, |mut total, job| {
            if let Status::Done(done, _) = job.status {
                total.entries += done.entries;
                total.skipped += done.skipped;
            }
            total
        })
    }
}

impl Explorer {
    pub(super) fn reviewing_access(&self) -> bool {
        self.drives
            .setup
            .as_ref()
            .is_some_and(Setup::reviewing_access)
    }

    pub(crate) fn setting_up(&self) -> bool {
        self.drives.setup.is_some()
    }

    pub(crate) fn customizing_appearance(&self) -> bool {
        self.drives.setup.as_ref().is_some_and(|s| s.customizing)
    }

    pub(crate) fn finish_appearance(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.customizing_appearance() || self.operation.is_some() {
            return;
        }
        if let Err(error) = self.save_setup(SetupState::Drives, cx) {
            self.drives.setup.as_mut().unwrap().error = Some(error);
            cx.notify();
            return;
        }
        let setup = self.drives.setup.as_mut().unwrap();
        setup.customizing = false;
        setup.error = None;
        self.focus.focus(w, cx);
        self.smooth.reset("setup-appearance");
        self.show_setup_drives(cx);
    }

    pub(super) fn review_appearance(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.settings.setup == SetupState::Drives
            && self.operation.is_none()
            && let Some(setup) = &mut self.drives.setup
            && setup.jobs.is_empty()
        {
            setup.customizing = true;
            setup.error = None;
            self.focus.focus(w, cx);
            cx.notify();
        }
    }

    pub(crate) fn choose_drives(&mut self, cx: &mut Context<Self>) {
        if self.operation.is_some() || self.secondary || self.transferring() {
            return;
        }
        let mut setup = Setup::default();
        setup.reconcile(
            self.drives.connected.as_deref().unwrap_or_default(),
            &self.roots,
        );
        self.drives.setup = Some(setup);
        self.drives.notice = None;
        self.show_setup_drives(cx);
    }

    fn show_setup_drives(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        if self.reviewing_access() {
            self.check_disk_access(cx);
            cx.notify();
            return;
        }
        self.read_drives(cx);
        self.refresh_storage(cx);
        cx.notify();
    }

    pub(super) fn begin_setup_scan(&mut self, cx: &mut Context<Self>) {
        if self.operation.is_some() || self.drives.saving || self.transferring() {
            return;
        }
        let Some(setup) = &mut self.drives.setup else {
            return;
        };
        if !setup.choosing_drives() || setup.selected.is_empty() {
            return;
        }
        let Some(connected) = self.drives.connected.as_deref() else {
            return;
        };
        setup.enqueue(connected, &self.roots);
        if setup.jobs.is_empty() {
            return;
        }
        if let Err(e) = self.save_setup(SetupState::Indexing, cx) {
            let setup = self.drives.setup.as_mut().unwrap();
            setup.jobs.clear();
            setup.error = Some(e);
            cx.notify();
            return;
        }
        self.drives.setup.as_mut().unwrap().error = None;
        self.smooth.reset("setup-drives");
        self.advance_setup(cx);
    }

    fn advance_setup(&mut self, cx: &mut Context<Self>) {
        let setup = self.drives.setup.as_mut().unwrap();
        if let Some(drive) = setup.next() {
            self.scan_drive(drive, cx);
            return;
        }
        if setup.complete() {
            if let Err(e) = self.save_setup(SetupState::Complete, cx) {
                self.drives.setup.as_mut().unwrap().error = Some(e);
            }
            self.read_login(None, cx);
        }
        // Reload once after the queue finishes. Partial scans never become
        // navigation targets and a failed drive cannot hide successful ones.
        self.drives_collapsed = false;
        self.refresh(None, cx);
        self.read_drives(cx);
        self.refresh_storage(cx);
    }

    pub(super) fn setup_scan_finished(
        &mut self,
        result: Result<Option<i64>>,
        scan: Scan,
        cx: &mut Context<Self>,
    ) {
        let setup = self.drives.setup.as_mut().unwrap();
        setup.record(result, scan.progress());
        self.advance_setup(cx);
    }

    pub(super) fn review_drives(&mut self, cx: &mut Context<Self>) {
        if self.operation.is_some() {
            return;
        }
        if let Some(setup) = &mut self.drives.setup {
            setup.jobs.clear();
            setup.error = None;
            setup.reconcile(
                self.drives.connected.as_deref().unwrap_or_default(),
                &self.roots,
            );
        }
        self.smooth.reset("setup-drives");
        self.read_drives(cx);
        cx.notify();
    }

    pub(super) fn leave_setup(&mut self, cx: &mut Context<Self>) {
        if self.operation.is_some() || self.drives.setup.is_none() || self.customizing_appearance()
        {
            return;
        }
        if self.settings.setup != SetupState::Complete
            && let Err(e) = self.save_setup(SetupState::Complete, cx)
        {
            self.drives.setup.as_mut().unwrap().error = Some(e);
            cx.notify();
            return;
        }
        self.drives.setup = None;
        if self.roots.is_empty() {
            // The default Ask policy observes future connections without
            // indexing any of the drives the user just declined.
            let db = self.engine.db.clone();
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_spawn(async move {
                        worker::start_worker(&db, crate::settings::trace_level())
                    })
                    .await;
                if let Err(error) = result {
                    let _ = this.update(cx, |this, cx| {
                        this.drives.notice = Some(error);
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drives() -> [Drive; 2] {
        [
            Drive {
                name: "System".into(),
                path: "/".into(),
                startup: true,
                identity: None,
            },
            Drive {
                name: "Work".into(),
                path: "/Volumes/Work".into(),
                startup: false,
                identity: Some("abc".into()),
            },
        ]
    }

    #[test]
    fn only_a_fresh_launch_starts_with_appearance_and_cannot_queue_drives() {
        let mut setup = Setup::on_launch(SetupState::New).unwrap();
        assert!(setup.customizing && !setup.reviewing_access());
        setup.reconcile(&drives(), &[]);
        assert!(setup.selected.is_empty());
        setup.enqueue(&drives(), &[]);
        assert!(setup.jobs.is_empty());
        for state in [SetupState::Drives, SetupState::Indexing] {
            assert!(!Setup::on_launch(state).unwrap().customizing);
        }
        assert!(!Setup::default().customizing);
    }

    #[test]
    fn going_back_to_appearance_keeps_drive_choices_until_mounts_are_rechecked() {
        let mut setup = Setup::on_launch(SetupState::Drives).unwrap();
        setup.access_reviewed = true;
        setup.reconcile(&drives(), &[]);
        setup.select(&drives()[0], false);
        setup.select(&drives()[1], true);
        setup.customizing = true;
        setup.reconcile(&[], &[]);
        setup.enqueue(&drives(), &[]);
        assert!(setup.jobs.is_empty());
        setup.customizing = false;
        setup.reconcile(&drives(), &[]);
        assert_eq!(setup.selected, drives()[1..]);
        setup.reconcile(&drives()[..1], &[]);
        assert!(setup.selected.is_empty());
    }

    #[test]
    fn access_review_precedes_drive_selection_only_on_macos() {
        let mut setup = Setup::on_launch(SetupState::Drives).unwrap();
        setup.reconcile(&drives(), &[]);
        assert_eq!(setup.reviewing_access(), cfg!(target_os = "macos"));
        if cfg!(target_os = "macos") {
            assert!(setup.selected.is_empty());
            setup.select(&drives()[1], true);
            setup.enqueue(&drives(), &[]);
            assert!(setup.jobs.is_empty());
            setup.select(&drives()[1], false);
        }
        setup.access_reviewed = true;
        setup.reconcile(&drives(), &[]);
        assert_eq!(setup.selected, drives()[..1]);
        setup.select(&drives()[0], false);
        setup.select(&drives()[1], true);
        setup.access_reviewed = false;
        setup.reconcile(&drives(), &[]);
        setup.access_reviewed = true;
        setup.reconcile(&drives(), &[]);
        assert_eq!(setup.selected, drives()[1..]);
    }

    #[test]
    fn interrupted_setup_requires_a_fresh_choice_and_completed_setup_stays_closed() {
        let mut setup = Setup::on_launch(SetupState::Indexing).unwrap();
        setup.access_reviewed = true;
        setup.reconcile(&drives(), &[]);
        assert!(setup.selected.is_empty());
        assert!(Setup::on_launch(SetupState::Complete).is_none());
    }

    #[test]
    fn refresh_preserves_choices_and_does_not_select_a_replacement_disk() {
        let mut setup = Setup::on_launch(SetupState::Drives).unwrap();
        setup.access_reviewed = true;
        let mut drives = drives();
        setup.reconcile(&[], &[]);
        setup.reconcile(&drives, &[]);
        assert_eq!(setup.selected, drives[..1]);
        setup.select(&drives[0], false);
        setup.select(&drives[1], true);
        setup.reconcile(&drives, &[]);
        assert_eq!(setup.selected, drives[1..]);
        drives[1].identity = Some("different".into());
        setup.reconcile(&drives, &[]);
        setup.enqueue(&drives, &[]);
        assert!(setup.jobs.is_empty());
        assert!(!setup.complete());
    }

    #[test]
    fn queued_drives_accumulate_real_counts_and_stop_at_cancellation() {
        let drives = drives();
        let mut setup = Setup {
            access_reviewed: true,
            ..Default::default()
        };
        setup.reconcile(&drives, &[]);
        setup.select(&drives[1], true);
        setup.enqueue(&drives, &[]);
        assert_eq!(setup.next(), Some(drives[0].clone()));
        let done = Counts {
            entries: 345,
            skipped: 7,
            ..Default::default()
        };
        setup.record(Ok(Some(1)), (done, false));
        assert_eq!(setup.next(), Some(drives[1].clone()));
        let current = Counts {
            entries: 11,
            skipped: 2,
            ..Default::default()
        };
        assert_eq!(setup.totals(current).entries, 356);
        assert_eq!(setup.totals(current).skipped, 9);
        setup.record(Ok(None), (current, true));
        assert!(!setup.complete());
        assert_eq!(setup.totals(Counts::default()).entries, 345);
        assert!(setup.next().is_none());
        setup.enqueue(
            &drives,
            &[Location {
                root_id: 1,
                path: "/".into(),
                identity: None,
                offline: false,
                indexing: false,
            }],
        );
        assert_eq!(setup.next(), Some(drives[1].clone()));
        setup.record(Ok(Some(2)), (current, false));
        assert!(setup.complete());
    }

    #[test]
    fn a_failure_continues_the_queue_but_stop_cancels_waiting_drives() {
        for stop in [false, true] {
            let drives = drives();
            let mut setup = Setup {
                access_reviewed: true,
                ..Default::default()
            };
            setup.reconcile(&drives, &[]);
            setup.select(&drives[1], true);
            setup.enqueue(&drives, &[]);
            setup.next().unwrap();
            setup.record(Err("Detached".into()), (Counts::default(), stop));
            assert_eq!(setup.next().is_none(), stop);
            assert!(!setup.complete());
        }
    }
}
