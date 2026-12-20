use crate::{Engine, Explorer, Location, Query, settings::SetupState};
use crate::{
    engine::Result,
    worker::{self, DrivePolicy},
};
use gpui::{Context, Div, ElementId, SharedString, div, prelude::*};
use serde::Deserialize;
use std::{ffi::OsString, time::Duration};
use std::{fs::File, path::Path};

#[cfg(target_os = "macos")]
mod access;
mod activity;
mod panel;
mod scan;
mod setup;
mod walkthrough;
use activity::{ActiveScan, CompletedScan};
use scan::Scan;

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Drive {
    path: String,
    name: String,
    #[serde(default)]
    startup: bool,
    identity: Option<String>,
}

impl Drive {
    fn title(&self) -> String {
        if cfg!(windows) && !self.name.eq_ignore_ascii_case(&self.path) {
            format!("{} ({})", self.name, self.path.trim_end_matches('\\'))
        } else {
            self.name.clone()
        }
    }

    fn matches(&self, path: &str) -> bool {
        if cfg!(windows) {
            self.path
                .trim_end_matches('\\')
                .eq_ignore_ascii_case(path.trim_end_matches('\\'))
        } else {
            self.path == path
        }
    }

    fn available(&self, roots: &[Location]) -> bool {
        // A disk can move, and its old mount point can be reused by another disk.
        !roots.iter().any(|r| match (&self.identity, &r.identity) {
            (Some(current), Some(saved)) => current == saved,
            _ => self.matches(&r.path),
        })
    }
}

#[derive(Default)]
pub(crate) struct Drives {
    pub open: bool,
    setup: Option<setup::Setup>,
    #[cfg(target_os = "macos")]
    access: access::DiskAccess,
    initialized: bool,
    choice: Option<String>,
    connected: Option<Vec<Drive>>,
    prompts: Vec<Drive>,
    policy: Option<DrivePolicy>,
    confirm: Option<Removal>,
    database_bytes: Option<u64>,
    reading: bool,
    saving: bool,
    error: Option<String>,
    notice: Option<String>,
    scan: Option<ActiveScan>,
    completed: Option<CompletedScan>,
    progress_timer: Option<gpui::Task<()>>,
}

impl Drop for Drives {
    fn drop(&mut self) {
        if let Some(active) = &self.scan {
            let _ = active.scan.cancel();
        }
    }
}

enum Change {
    Policy(DrivePolicy),
    Dismiss(String),
}

fn write_policy(db: &Path, policy: DrivePolicy) -> Result<()> {
    worker::create_data_directory(db)?;
    let automatic = worker::side_file(db, worker::AUTO_INDEX_DRIVES);
    let manual = worker::side_file(db, worker::MANUAL_INDEX_DRIVES);
    match policy {
        DrivePolicy::Ask => {
            worker::remove_if_present(&automatic)?;
            worker::remove_if_present(&manual)
        }
        DrivePolicy::Automatic => {
            File::create(automatic).map_err(|e| e.to_string())?;
            worker::remove_if_present(&manual)
        }
        DrivePolicy::Manual => {
            File::create(manual).map_err(|e| e.to_string())?;
            worker::remove_if_present(&automatic)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Removal {
    Location(i64),
    Database,
}

impl Removal {
    fn command(self) -> (&'static str, OsString) {
        match self {
            Self::Location(id) => ("remove-root", id.to_string().into()),
            Self::Database => ("reset-index", "--confirm".into()),
        }
    }
}

impl Explorer {
    fn removal_busy(&self) -> bool {
        self.operation.is_some()
            || self.drives.saving
            || self.sync_recovery.is_some()
            || self.transferring()
            || self.roots.iter().any(|root| root.indexing)
    }

    fn confirm_removal(&mut self, removal: Removal, cx: &mut Context<Self>) {
        if self.drives.confirm != Some(removal) || self.removal_busy() {
            return;
        }
        self.drives.confirm = None;
        self.drives.completed = None;
        self.drives.notice = None;
        self.refresh(Some(removal.command()), cx);
    }

    pub(crate) fn init_drives(&mut self, restore: bool, cx: &mut Context<Self>) {
        if !self.seeded {
            self.drives.setup = setup::Setup::on_launch(self.settings.setup);
        }
        self.open_index(restore, cx);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                if this
                    .update(cx, |this, cx| {
                        if this.operation.is_none() {
                            this.read_drives(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn open_index(&mut self, restore: bool, cx: &mut Context<Self>) {
        if self.operation.is_some() {
            return;
        }
        self.operation = Some("Opening index…");
        self.error = None;
        let engine = self.engine.clone();
        cx.spawn(async move |this, cx| {
            // Recover a partial first scan before deciding whether to show setup.
            // Never discard batches while a different window holds the scan lock.
            let mut delay = Duration::from_millis(250);
            let mut opened = false;
            loop {
                let reader = engine.clone();
                let result = cx
                    .background_spawn(async move {
                        if !worker::exists(&reader.db)? {
                            reader.run::<()>("init", [] as [&str; 0])?;
                            return Ok(true);
                        }
                        reader.run::<bool>("discard-interrupted", ["--startup"])
                    })
                    .await;
                if matches!(result, Ok(false)) {
                    // A scan in another window must not block opening that index.
                    if this
                        .update(cx, |this, cx| {
                            if !opened {
                                this.operation = None;
                                this.refresh_index(None, restore, cx);
                                opened = true;
                            }
                        })
                        .is_err()
                    {
                        return;
                    }
                    cx.background_executor().timer(delay).await;
                    delay = (delay * 2).min(Duration::from_secs(5));
                    continue;
                }
                let _ = this.update(cx, |this, cx| {
                    if let Err(e) = result {
                        this.drives.notice = Some(format!("Couldn’t open the index. {e}"));
                    } else {
                        this.drives.notice = None;
                    }
                    if !opened {
                        this.operation = None;
                        this.refresh_index(None, restore, cx);
                    } else if this.roots.iter().any(|r| r.indexing) {
                        this.refresh(None, cx);
                    }
                });
                break;
            }
        })
        .detach();
    }

    // A profile predating the setup field also starts in New. Don't offer a
    // live preview until the first index read has ruled out existing roots.
    pub(crate) fn checking_profile(&self) -> bool {
        self.operation.is_some()
            && self.settings.setup == SetupState::New
            && self.customizing_appearance()
    }

    pub(crate) fn apply_startup_drives(&mut self, roots: &[Location], cx: &mut Context<Self>) {
        if self.settings.setup == SetupState::New
            && self.customizing_appearance()
            && roots.iter().any(|r| !r.indexing)
        {
            self.drives.setup = None;
            self.dashboard.open = self.settings.start_dashboard;
            // Keep the old file untouched until the next explicit preference edit.
            cx.global_mut::<crate::settings::Preferences>().setup = SetupState::Complete;
        }
    }

    pub(crate) fn load_initial_drives(&mut self, cx: &mut Context<Self>) {
        if !self.secondary && !self.drives.initialized {
            #[cfg(target_os = "macos")]
            if self.reviewing_access() {
                self.check_disk_access(cx);
                return;
            }
            self.read_drives(cx);
        }
    }

    fn read_drives(&mut self, cx: &mut Context<Self>) {
        if self.customizing_appearance()
            || self.reviewing_access()
            || self.drives.reading
            || self.drives.saving
            || self.drives.scan.is_some()
        {
            return;
        }
        self.drives.reading = true;
        let engine = self.engine.clone();
        let initial = !self.drives.initialized;
        // The drive poll also recovers a worker that stopped unexpectedly.
        // start_worker rechecks both the pause marker and the process lock.
        let start = if initial {
            !self.setting_up() && self.roots.is_empty() && self.error.is_none()
        } else {
            self.sync == "stopped" && self.roots.iter().any(|r| !r.indexing)
        };
        let generation = self.generation;
        let work = cx.background_spawn(async move {
            let db = &engine.db;
            let startup = if start {
                worker::start_worker(db, crate::settings::trace_level()).err()
            } else {
                None
            };
            let connected = scan::connected(&engine);
            let policy = worker::drive_policy(db);
            let prompts = match policy {
                Ok(DrivePolicy::Ask) if worker::exists(db).unwrap_or(false) => {
                    engine.run("drive-prompts", [] as [&str; 0])
                }
                _ => Ok(Vec::new()),
            };
            let bytes = std::fs::metadata(db).ok().map(|m| m.len());
            (startup, connected, policy, prompts, bytes)
        });
        cx.spawn(async move |this, cx| {
            let (startup, connected, policy, prompts, bytes) = work.await;
            let _ = this.update(cx, |this, cx| {
                let d = &mut this.drives;
                d.reading = false;
                d.database_bytes = bytes;
                d.error = connected
                    .as_ref()
                    .err()
                    .or(policy.as_ref().err())
                    .or(prompts.as_ref().err())
                    .cloned();
                let changed = d.connected.as_ref() != connected.as_ref().ok();
                d.connected = connected.ok();
                d.prompts = prompts.unwrap_or_default();
                d.policy = policy.ok();
                if let (Some(setup), Some(connected)) = (&mut d.setup, &d.connected) {
                    setup.reconcile(connected, &this.roots);
                }
                if initial {
                    d.initialized = true;
                    if generation == this.generation
                        && this.operation.is_none()
                        && this.error.is_none()
                        && let Some(target) =
                            preferred_root(&this.roots, d.connected.as_deref().unwrap_or_default())
                        && this.query.live.is_none()
                        && !this.seeded
                        && this.query.root != Some(target)
                        && !this.query.searching()
                        && this.query.trail.is_empty()
                    {
                        this.query.root = Some(target);
                        this.load(false, cx);
                    }
                }
                if let Some(e) = startup {
                    this.drives.notice = Some(e);
                }
                if changed {
                    this.location_labels =
                        crate::navigation::Labels::new(&this.roots, &this.drives);
                    this.caption = None;
                    if let Some(other) = &this.split {
                        other.update(cx, |pane, cx| {
                            pane.drives.copy_mounts(&this.drives);
                            pane.location_labels =
                                crate::navigation::Labels::new(&pane.roots, &pane.drives);
                            cx.notify();
                        });
                    }
                    if !this.customizing_appearance()
                        && (!this.drives_collapsed || this.storage.open || this.setting_up())
                    {
                        this.refresh_storage(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn change_drive(&mut self, change: Change, cx: &mut Context<Self>) {
        if self.drives.saving || self.drives.reading || self.operation.is_some() {
            return;
        }
        self.drives.saving = true;
        self.drives.notice = None;
        let engine = self.engine.clone();
        let task = cx.background_spawn(async move {
            match change {
                Change::Dismiss(path) => engine.run::<()>("dismiss-drive", [path]),
                Change::Policy(policy) => {
                    write_policy(&engine.db, policy)?;
                    worker::start_worker(&engine.db, crate::settings::trace_level())
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.drives.saving = false;
                this.drives.notice = result.err();
                this.read_drives(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn open_drives(&mut self, cx: &mut Context<Self>) {
        self.settings.open = false;
        self.dashboard.open = false;
        self.storage.hide();
        self.drives.open = true;
        self.drives.confirm = None;
        #[cfg(target_os = "macos")]
        self.check_disk_access(cx);
        self.read_drives(cx);
        cx.notify();
    }

    pub(crate) fn close_drives(&mut self, cx: &mut Context<Self>) {
        // Closing the inline page leaves active scans in the explorer's drive bar.
        self.drives.open = false;
        self.drives.choice = None;
        self.drives.confirm = None;
        self.drives.completed = None;
        cx.notify();
    }

    pub(crate) fn scan(&mut self, action: &'static str, arg: OsString, cx: &mut Context<Self>) {
        if self.operation.is_some() || self.drives.saving || self.transferring() {
            return;
        }
        let label = if action == "reindex" {
            let id = arg.to_string_lossy().parse::<i64>().ok();
            let Some(root) = self
                .roots
                .iter()
                .find(|r| Some(r.root_id) == id && !r.offline && !r.indexing)
            else {
                return;
            };
            self.drives
                .drive_title(&root.path)
                .unwrap_or_else(|| root.path.clone())
        } else {
            arg.to_string_lossy().into_owned()
        };
        self.start_scan(
            label,
            action == "reindex",
            move |scan, engine| scan.run(engine, action, arg),
            cx,
        );
    }

    fn scan_drive(&mut self, drive: Drive, cx: &mut Context<Self>) {
        self.start_scan(
            drive.name.clone(),
            false,
            move |scan, engine| scan.run_drive(engine, drive),
            cx,
        );
    }

    fn start_scan(
        &mut self,
        label: String,
        reindex: bool,
        run: impl FnOnce(&Scan, &Engine) -> Result<Option<i64>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.operation.is_some() || self.drives.saving || self.transferring() {
            return;
        }
        self.operation = Some(if reindex {
            "Reindexing…"
        } else {
            "Indexing…"
        });
        self.error = None;
        self.drives.confirm = None;
        self.drives.notice = None;
        let scan = Scan::default();
        self.drives.completed = None;
        self.drives.scan = Some(ActiveScan {
            label,
            scan: scan.clone(),
            reindex,
            started: std::time::Instant::now(),
        });
        let engine = self.engine.clone();
        let work = cx.background_spawn(async move {
            let result = run(&scan, &engine);
            // Attach the watcher as soon as the first drive is committed, even
            // when other drives in the setup queue are still waiting.
            let sync_error = if matches!(result, Ok(Some(_))) {
                worker::start_worker(&engine.db, crate::settings::trace_level()).err()
            } else {
                None
            };
            (result, scan, sync_error)
        });
        self.drives.progress_timer = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        }));
        cx.spawn(async move |this, cx| {
            let (result, scan, sync_error) = work.await;
            let _ = this.update(cx, |this, cx| {
                let active = this.drives.scan.take();
                this.drives.progress_timer = None;
                this.operation = None;
                this.drives.notice = sync_error;
                if this.setting_up() {
                    this.setup_scan_finished(result, scan, cx);
                    return;
                }
                match result {
                    Ok(Some(_)) if this.drives.open => {
                        this.drives.completed = active.map(|active| CompletedScan {
                            label: active.label,
                            elapsed: active.started.elapsed(),
                            counts: scan.progress().0,
                        });
                        this.drives.choice = None;
                    }
                    // A background reindex should never take you away from the
                    // folder or search you opened while it was running.
                    Ok(Some(_)) if reindex => {}
                    Ok(Some(root)) => {
                        this.close_drives(cx);
                        if this.query.live.is_some()
                            || this.query.root != Some(root)
                            || !this.query.trail.is_empty()
                        {
                            this.remember_folder();
                        }
                        this.query = Query {
                            include_offline: this.query.include_offline,
                            matching: this.query.matching,
                            root: Some(root),
                            ..Default::default()
                        };
                        {
                            let window = this.window_handle;
                            let _ = window.update(cx, |_, window, cx| {
                                this.search
                                    .update(cx, |input, cx| input.set_value("", window, cx));
                            });
                        }
                    }
                    Ok(None) => this.drives.notice = Some("Scan stopped.".into()),
                    Err(e) => this.drives.notice = Some(e),
                }
                this.refresh(None, cx);
                this.read_drives(cx);
            });
        })
        .detach();
        cx.notify();
    }
}

fn preferred_root(roots: &[Location], drives: &[Drive]) -> Option<i64> {
    let startup = drives.iter().find(|d| d.startup);
    roots
        .iter()
        .filter(|r| !r.indexing)
        .min_by_key(|r| (r.offline, !startup.is_some_and(|d| d.matches(&r.path))))
        .or_else(|| roots.first())
        .map(|r| r.root_id)
}

// The explorer offers navigation only. Indexing decisions stay in Settings.
impl Drives {
    pub(crate) fn copy_mounts(&mut self, primary: &Self) {
        self.connected.clone_from(&primary.connected);
    }

    // Keep the address and all file operations on the original path. Only the
    // human-readable label of the macOS filesystem root uses its volume name.
    pub(crate) fn path_name<'a>(&'a self, path: &'a Path) -> std::borrow::Cow<'a, str> {
        if cfg!(target_os = "macos")
            && path == Path::new("/")
            && let Some(disk) = self.connected.iter().flatten().find(|d| d.startup)
        {
            return disk.name.as_str().into();
        }
        path.file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
    }

    pub(crate) fn sidebar_drives<'a>(
        &'a self,
        roots: &'a [Location],
    ) -> impl Iterator<Item = (&'a str, String)> {
        self.connected
            .iter()
            .flatten()
            .filter(move |drive| drive.available(roots))
            .map(|d| (d.path.as_str(), d.title()))
    }
    pub(crate) fn drive_title(&self, path: &str) -> Option<String> {
        self.connected
            .iter()
            .flatten()
            .find(|d| d.matches(path))
            .map(Drive::title)
            .or_else(|| {
                // Disconnected disks no longer appear in the mount list.
                let path = Path::new(path);
                if path.parent().is_none() {
                    Some(path.to_string_lossy().trim_end_matches('\\').to_owned())
                } else if cfg!(target_os = "macos") && path.parent() == Some(Path::new("/Volumes"))
                {
                    Some(path.file_name()?.to_string_lossy().into_owned())
                } else {
                    None
                }
            })
    }
    pub(crate) fn choose_drive(&mut self, path: String) {
        self.choice = Some(path);
    }

    pub(crate) fn explain_busy(&mut self) {
        if self.scan.is_some() {
            self.notice = Some("Wait for indexing to finish or stop it before closing.".into());
        }
    }

    pub(crate) fn clear_notice(&mut self) {
        if self.notice.take().is_none() {
            self.error = None;
        }
    }

    pub(crate) fn footer_notice(&self) -> Option<&str> {
        self.notice.as_deref().or(self.error.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_one_drive_never_sends_a_database_reset() {
        assert_eq!(
            Removal::Location(41).command(),
            ("remove-root", "41".into())
        );
        assert_eq!(
            Removal::Database.command(),
            ("reset-index", "--confirm".into())
        );
    }

    #[test]
    fn a_reused_mount_point_and_a_remounted_disk_have_distinct_choices() {
        let mut disk = Drive {
            path: "Work".into(),
            name: "Work".into(),
            startup: false,
            identity: Some("new-volume".into()),
        };
        let roots = [Location {
            root_id: 1,
            path: "Work".into(),
            identity: Some("original-volume".into()),
            offline: true,
            indexing: false,
        }];
        assert!(disk.available(&roots));
        disk.identity = None;
        assert!(!disk.available(&roots));
        disk.path = "Work 1".into();
        disk.identity = Some("original-volume".into());
        assert!(!disk.available(&roots));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn startup_volume_labels_never_change_the_underlying_address() {
        let mut drives = Drives::default();
        drives.connected = Some(vec![Drive {
            path: "/".into(),
            name: "Main disk".into(),
            startup: true,
            identity: None,
        }]);
        let roots = [Location {
            root_id: 1,
            path: "/".into(),
            identity: None,
            offline: false,
            indexing: false,
        }];
        let labels = crate::navigation::Labels::new(&roots, &drives);
        assert_eq!(drives.path_name(Path::new("/")), "Main disk");
        assert_eq!(drives.path_name(Path::new("/Users")), "Users");
        assert_eq!(labels.trail(1, &[]), "Main disk");
        assert_eq!(crate::navigation::path_label(&roots[0].path, &[]), "/");
    }

    #[test]
    fn startup_prefers_completed_system_drive() {
        let drives = [Drive {
            path: "system".into(),
            name: "System".into(),
            startup: true,
            identity: None,
        }];
        let mut roots = [
            Location {
                root_id: 1,
                path: "data".into(),
                identity: None,
                offline: false,
                indexing: false,
            },
            Location {
                root_id: 2,
                path: "system".into(),
                identity: None,
                offline: false,
                indexing: false,
            },
        ];
        assert_eq!(preferred_root(&roots, &drives), Some(2));
        assert!(!drives[0].available(&roots));
        roots[1].indexing = true;
        assert_eq!(preferred_root(&roots, &drives), Some(1));
        assert_eq!(preferred_root(&[], &drives), None);
    }

    #[test]
    fn policies_replace_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.sqlite");
        for policy in [
            DrivePolicy::Manual,
            DrivePolicy::Automatic,
            DrivePolicy::Ask,
        ] {
            write_policy(&db, policy).unwrap();
            assert!(worker::drive_policy(&db).unwrap() == policy);
        }
    }
}
