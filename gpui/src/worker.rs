use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

mod monitor;
pub(crate) use monitor::Updates;

pub const AUTO_INDEX_DRIVES: &str = ".auto-index-drives";
pub const MANUAL_INDEX_DRIVES: &str = ".manual-index-drives";

#[derive(Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DrivePolicy {
    Ask,
    Automatic,
    Manual,
}

pub fn drive_policy(database: &Path) -> Result<DrivePolicy, String> {
    if exists(&side_file(database, MANUAL_INDEX_DRIVES))? {
        return Ok(DrivePolicy::Manual);
    }
    if exists(&side_file(database, AUTO_INDEX_DRIVES))? {
        return Ok(DrivePolicy::Automatic);
    }
    Ok(DrivePolicy::Ask)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Status {
    pub state: &'static str,
    pub revision: Option<String>,
    pub recovery: Option<Recovery>,
    #[cfg(target_os = "macos")]
    pub waiting_for_access: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Recovery {
    pub checked: u64,
    pub access: bool,
}

impl Recovery {
    fn parse(marker: &str) -> Self {
        let count = marker.strip_prefix("access:");
        Self {
            checked: count.unwrap_or(marker).parse().unwrap_or_default(),
            access: count.is_some(),
        }
    }

    pub fn title(self) -> &'static str {
        if self.access {
            "Checking previously skipped folders"
        } else {
            "Checking for changes"
        }
    }
}

pub(crate) fn status(database: &Path) -> Result<Status, String> {
    let paused = exists(&side_file(database, ".sync-paused"))?;
    let running = is_running(database).map_err(|error| error.to_string())?;
    let state = match (paused, running) {
        (true, true) => "pausing",
        (true, false) => "paused",
        (false, true) => "running",
        (false, false) if drive_policy(database)? != DrivePolicy::Manual || exists(database)? => {
            "stopped"
        }
        (false, false) => "waiting",
    };
    let revision = fs::read_to_string(side_file(database, ".sync-revision"))
        .ok()
        .filter(|value| !value.is_empty());
    let recovery = if running && !paused {
        fs::read_to_string(side_file(database, ".sync-checking"))
            .ok()
            .map(|marker| Recovery::parse(&marker))
    } else {
        None
    };
    Ok(Status {
        state,
        revision,
        recovery,
        #[cfg(target_os = "macos")]
        waiting_for_access: running && !paused && exists(&side_file(database, ".sync-limited"))?,
    })
}

pub fn set_enabled(
    database: &Path,
    enabled: bool,
    trace: Option<std::ffi::OsString>,
) -> Result<(), String> {
    let pause = side_file(database, ".sync-paused");
    if enabled {
        remove_if_present(&pause)?;
        start_worker(database, trace)
    } else {
        File::create(pause).map_err(|error| error.to_string())?;
        Ok(())
    }
}

pub fn start_worker(database: &Path, trace: Option<std::ffi::OsString>) -> Result<(), String> {
    launch_worker(database, trace, false)
}

#[cfg(target_os = "macos")]
pub fn refresh_access(database: &Path, trace: Option<std::ffi::OsString>) -> Result<(), String> {
    if !exists(&side_file(database, ".sync-limited"))?
        || !is_running(database).map_err(|error| error.to_string())?
    {
        return Ok(());
    }
    launch_worker(database, trace, true)
}

fn launch_worker(
    database: &Path,
    trace: Option<std::ffi::OsString>,
    refresh_access: bool,
) -> Result<(), String> {
    if (!exists(database)? && drive_policy(database)? == DrivePolicy::Manual)
        || exists(&side_file(database, ".sync-paused"))?
        || (!refresh_access && is_running(database).map_err(|error| error.to_string())?)
    {
        return Ok(());
    }
    create_data_directory(database)?;

    let executable = std::env::current_exe()
        .map_err(|error| error.to_string())?
        .with_file_name(format!("jffi-engine{}", std::env::consts::EXE_SUFFIX));
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(side_file(database, ".sync-log"))
        .map_err(|error| error.to_string())?;
    let mut command = Command::new(executable);
    command
        .arg("sync")
        .arg(database)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log));
    if refresh_access {
        command.arg("--refresh-access");
    }
    if let Some(level) = trace {
        command.env("JFFI_TRACE", level);
    }
    detach(&mut command);
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn is_running(database: &Path) -> io::Result<bool> {
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .open(side_file(database, ".sync-lock"))
    {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    match file.try_lock() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

pub fn exists(path: &Path) -> Result<bool, String> {
    path.try_exists().map_err(|error| error.to_string())
}

pub fn create_data_directory(database: &Path) -> Result<(), String> {
    if let Some(directory) = database.parent() {
        fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub fn remove_if_present(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

pub(crate) fn side_file(database: &Path, suffix: &str) -> PathBuf {
    let mut path = database.as_os_str().to_os_string();
    path.push(suffix);
    path.into()
}

#[cfg(unix)]
fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

#[cfg(windows)]
fn detach(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_toggle_tracks_the_worker_and_keeps_pause_across_launches() {
        let profile = tempfile::tempdir().unwrap();
        let db = profile.path().join("index.sqlite");
        let lock = File::create(side_file(&db, ".sync-lock")).unwrap();
        lock.lock().unwrap();
        assert_eq!(status(&db).unwrap().state, "running");
        set_enabled(&db, false, None).unwrap();
        assert_eq!(status(&db).unwrap().state, "pausing");
        lock.unlock().unwrap();
        start_worker(&db, None).unwrap();
        assert_eq!(status(&db).unwrap().state, "paused");
        // Simulate the worker already starting in another window. Resuming
        // clears the marker without launching a second copy.
        lock.lock().unwrap();
        set_enabled(&db, true, None).unwrap();
        assert_eq!(status(&db).unwrap().state, "running");
        assert!(!side_file(&db, ".sync-paused").exists());
        assert!(!side_file(&db, ".sync-log").exists());
    }

    #[test]
    fn recovery_progress_is_visible_only_for_a_running_worker() {
        let profile = tempfile::tempdir().unwrap();
        let db = profile.path().join("index.sqlite");
        let marker = side_file(&db, ".sync-checking");
        fs::write(&marker, "1405").unwrap();
        assert!(status(&db).unwrap().recovery.is_none());
        let lock = File::create(side_file(&db, ".sync-lock")).unwrap();
        lock.lock().unwrap();
        let active = status(&db).unwrap();
        assert_eq!(active.state, "running");
        assert_eq!(
            active.recovery,
            Some(Recovery {
                checked: 1405,
                access: false
            })
        );
        fs::write(&marker, "access:00000000000000000150").unwrap();
        let access = status(&db).unwrap().recovery.unwrap();
        assert_eq!(access.checked, 150);
        assert_eq!(access.title(), "Checking previously skipped folders");
        assert_eq!(Recovery::parse("access:150"), access);
        fs::remove_file(marker).unwrap();
        assert!(status(&db).unwrap().recovery.is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn stale_access_markers_do_not_start_or_resume_sync() {
        let profile = tempfile::tempdir().unwrap();
        let db = profile.path().join("index.sqlite");
        fs::write(side_file(&db, ".sync-limited"), "").unwrap();
        assert!(!status(&db).unwrap().waiting_for_access);
        refresh_access(&db, None).unwrap();
        assert!(!side_file(&db, ".sync-log").exists());
        let lock = File::create(side_file(&db, ".sync-lock")).unwrap();
        lock.lock().unwrap();
        assert!(status(&db).unwrap().waiting_for_access);
        set_enabled(&db, false, None).unwrap();
        assert!(!status(&db).unwrap().waiting_for_access);
        refresh_access(&db, None).unwrap();
        assert!(side_file(&db, ".sync-paused").exists());
        assert!(!side_file(&db, ".sync-log").exists());
    }
}
