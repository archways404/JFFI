//! The measured process owns a private sync worker. Closing the window or
//! timing out the benchmark must never leave it watching a temporary profile.
use crate::{Engine, worker};
#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::{
    fs, io,
    process::{Child, Stdio},
    time::{Duration, Instant},
};
#[cfg(windows)]
use windows::Win32::{
    Foundation::HANDLE,
    System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    },
};

pub(crate) struct Worker {
    child: Child,
    #[cfg(windows)]
    job: OwnedHandle,
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Worker {
    pub(crate) fn start(engine: &Engine) -> io::Result<Self> {
        let folder = engine.db.with_file_name("Changes");
        fs::create_dir(&folder)?;
        fs::File::create_new(worker::side_file(&engine.db, worker::MANUAL_INDEX_DRIVES))?;
        let _: serde_json::Value = engine.run("scan", [&folder]).map_err(io::Error::other)?;
        let revision = worker::side_file(&engine.db, ".sync-revision");
        fs::remove_file(&revision)?;

        // A forced process exit bypasses Drop. Keep the sole job handle in
        // this process so Windows also ends the worker in that case.
        #[cfg(windows)]
        let job = {
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: CreateJobObjectW returns a new handle owned by this scope.
            // The size and class describe the same live limits structure.
            unsafe {
                let raw = CreateJobObjectW(None, None)?;
                let owned = OwnedHandle::from_raw_handle(raw.0);
                SetInformationJobObject(
                    raw,
                    JobObjectExtendedLimitInformation,
                    std::ptr::from_ref(&limits).cast(),
                    size_of_val(&limits) as u32,
                )?;
                owned
            }
        };
        let mut command = engine.command();
        command.arg("sync").arg(&engine.db);
        // FSEvents can replay a journal without publishing a recovery
        // revision. Make a real change, then wait for it to be committed.
        #[cfg(target_os = "macos")]
        {
            command
                .arg("--benchmark-parent")
                .arg(std::process::id().to_string());
            fs::File::create_new(folder.join("warmup"))?;
        }
        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let mut owner = Self {
            #[cfg(windows)]
            job,
            child,
        };
        // SAFETY: Both borrowed handles stay open for the entire call.
        #[cfg(windows)]
        unsafe {
            AssignProcessToJobObject(
                HANDLE(owner.job.as_raw_handle()),
                HANDLE(owner.child.as_raw_handle()),
            )?;
        }
        // Recovery publishes its own revision only after the watch is armed.
        let deadline = Instant::now() + Duration::from_secs(10);
        while !fs::metadata(&revision).is_ok_and(|m| m.len() > 0) {
            if owner.child.try_wait()?.is_some() || Instant::now() >= deadline {
                return Err(io::Error::other("Sync worker did not finish setup."));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        #[cfg(target_os = "macos")]
        fs::remove_file(folder.join("warmup"))?;
        Ok(owner)
    }
}
