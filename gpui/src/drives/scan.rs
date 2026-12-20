use super::*;
use std::{
    io::{BufRead, BufReader},
    process::{Child, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub(super) fn system_query<T: serde::de::DeserializeOwned>(
    engine: &Engine,
    action: &str,
) -> Result<T> {
    let output = engine
        .command()
        .arg(action)
        .output()
        .map_err(|e| e.to_string())?;
    crate::settings::capture(action, &output);
    if !output.status.success() {
        return Err(format!(
            "Couldn’t check disk information. {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())
}

pub(super) fn connected(engine: &Engine) -> Result<Vec<Drive>> {
    system_query(engine, "drives")
}

#[derive(Default, Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct Counts {
    pub entries: u64,
    pub skipped: u64,
    pub previous_entries: Option<u64>,
    #[serde(default)]
    pub finishing: bool,
}

impl Counts {
    /// Only a committed index is complete. A drive can grow or shrink during a scan.
    pub fn estimate(self) -> Option<u8> {
        let previous = self.previous_entries.filter(|&n| n > 0)?;
        Some((u128::from(self.entries) * 100 / u128::from(previous)).min(99) as u8)
    }
}

#[derive(Default)]
struct State {
    child: Option<Child>,
    counts: Counts,
    canceled: bool,
    last_advance: Option<Instant>,
}

/// One consistent progress snapshot for the setup and the browser. Elapsed
/// time advances between reports, but speed uses the time of the last count.
#[derive(Default)]
pub(super) struct Activity {
    pub counts: Counts,
    pub stopping: bool,
    pub items_per_second: Option<u64>,
    pub remaining: Option<Duration>,
}

impl State {
    fn update(&mut self, counts: Counts, now: Instant) {
        if counts.entries > self.counts.entries {
            self.last_advance = Some(now);
        }
        self.counts = counts;
    }

    fn activity(&self, started: Instant, now: Instant) -> Activity {
        let mut activity = Activity {
            counts: self.counts,
            stopping: self.canceled,
            ..Default::default()
        };
        let Some(sample) = self.last_advance else {
            return activity;
        };
        let elapsed = sample.saturating_duration_since(started);
        if self.canceled
            || self.counts.finishing
            || elapsed < Duration::from_secs(2)
            || now.saturating_duration_since(sample) > Duration::from_secs(4)
        {
            return activity;
        }
        let done = self.counts.entries;
        let rate = done as f64 / elapsed.as_secs_f64();
        if rate >= 1. {
            activity.items_per_second = Some(rate.round() as u64);
        }
        // A previous count is a reference, never a ceiling. Avoid predicting
        // from the first few entries or counting down past that reference.
        if let Some(total) = self.counts.previous_entries
            && done >= total.div_ceil(100)
            && done < total
        {
            activity.remaining = Duration::try_from_secs_f64((total - done) as f64 / rate).ok();
        }
        activity
    }
}

#[derive(Default, Clone)]
pub(super) struct Scan(Arc<Mutex<State>>);

impl Scan {
    pub fn activity(&self, started: Instant) -> Activity {
        self.0.lock().unwrap().activity(started, Instant::now())
    }

    pub fn progress(&self) -> (Counts, bool) {
        let state = self.0.lock().unwrap();
        (state.counts, state.canceled)
    }

    pub fn cancel(&self) -> Result<()> {
        let mut state = self.0.lock().unwrap();
        if let Some(child) = &mut state.child {
            child.kill().map_err(|e| e.to_string())?;
        }
        state.canceled = true;
        Ok(())
    }

    pub fn run(&self, engine: &Engine, action: &str, arg: OsString) -> Result<Option<i64>> {
        self.execute(engine, action, [arg])
    }

    pub fn run_drive(&self, engine: &Engine, drive: Drive) -> Result<Option<i64>> {
        self.execute(
            engine,
            "scan-drive",
            [drive.path.into(), drive.identity.unwrap_or_default().into()],
        )
    }

    fn execute(
        &self,
        engine: &Engine,
        action: &str,
        args: impl IntoIterator<Item = OsString>,
    ) -> Result<Option<i64>> {
        let mut state = self.0.lock().unwrap();
        if state.canceled {
            return Ok(None);
        }
        let mut child = engine
            .command()
            .arg(action)
            .arg(&engine.db)
            .args(args)
            .arg("--progress")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null())
            .spawn()
            .map_err(|e| format!("Cannot start jffi-engine. {e}"))?;
        let stderr = child.stderr.take().unwrap();
        state.child = Some(child);
        drop(state);

        // Only a single small summary goes to stdout. Drain progress continuously
        // without holding the child lock while waiting for the next update.
        let mut errors = String::new();
        for line in BufReader::new(stderr).split(b'\n') {
            let line = match line {
                Ok(line) => line,
                Err(e) => {
                    errors.push_str(&e.to_string());
                    break;
                }
            };
            if let Ok(counts) = serde_json::from_slice::<Counts>(&line) {
                self.0.lock().unwrap().update(counts, Instant::now());
            } else if !line.starts_with(b"@") {
                errors.push_str(&String::from_utf8_lossy(&line));
                errors.push('\n');
            }
        }
        let child = self.0.lock().unwrap().child.take().unwrap();
        let output = child.wait_with_output().map_err(|e| e.to_string())?;
        crate::settings::capture(action, &output);
        if output.status.success() {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Summary {
                root_id: i64,
                #[serde(flatten)]
                counts: Counts,
            }
            let summary: Summary =
                serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
            let mut state = self.0.lock().unwrap();
            state.counts = summary.counts;
            state.last_advance = None;
            return Ok(Some(summary.root_id));
        }
        if self.progress().1 {
            if worker::exists(&engine.db)? {
                engine.run::<()>("discard-interrupted", [] as [&str; 0])?;
            }
            return Ok(None);
        }
        let message =
            if errors.contains("DriveUnavailable") || errors.contains("LocationUnavailable") {
                "Drive disconnected or changed. Reconnect it and try again.".to_owned()
            } else if errors.contains("IndexBusy") {
                "Another scan is running. Try again when it finishes.".to_owned()
            } else if errors.contains("AlreadyIndexed") {
                "This drive is already indexed.".to_owned()
            } else if errors.contains("AccessDenied") || errors.contains("PermissionDenied") {
                "Access denied. Check drive permissions and try again.".to_owned()
            } else {
                format!("Indexing failed. {}", errors.trim())
            };
        Err(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_uses_the_most_recent_advance_and_hides_during_a_stall() {
        let begin = Instant::now();
        let at = |s| begin + Duration::from_secs(s);
        let mut state = State::default();
        assert!(state.activity(begin, at(1)).items_per_second.is_none());
        state.update(
            Counts {
                entries: 25_000,
                ..Default::default()
            },
            at(1),
        );
        assert!(state.activity(begin, at(2)).items_per_second.is_none());
        state.update(
            Counts {
                entries: 100_000,
                ..Default::default()
            },
            at(4),
        );
        let initial = state.activity(begin, at(5));
        assert_eq!(initial.items_per_second, Some(25_000));
        assert_eq!(initial.remaining, None);
        state.update(
            Counts {
                previous_entries: Some(500_000),
                ..state.counts
            },
            at(6),
        );
        let reindex = state.activity(begin, at(6));
        assert_eq!(reindex.items_per_second, Some(25_000));
        assert_eq!(reindex.remaining, Some(Duration::from_secs(16)));
        assert_eq!(state.activity(begin, at(9)).remaining, None);
        assert_eq!(state.activity(begin, at(9)).items_per_second, None);
        state.update(
            Counts {
                entries: 200_000,
                ..state.counts
            },
            at(10),
        );
        assert_eq!(
            state.activity(begin, at(10)).remaining,
            Some(Duration::from_secs(15))
        );
    }

    #[test]
    fn estimates_require_a_useful_and_unfinished_previous_total() {
        let start = Instant::now();
        let now = start + Duration::from_secs(10);
        let mut state = State::default();
        state.update(
            Counts {
                entries: 1000,
                ..Default::default()
            },
            now,
        );
        for total in [
            None,
            Some(0),
            Some(999),
            Some(1000),
            Some(100_001),
            Some(u64::MAX),
        ] {
            state.counts.previous_entries = total;
            assert!(state.activity(start, now).remaining.is_none());
        }
        state.counts.previous_entries = Some(100_000);
        assert_eq!(
            state.activity(start, now).remaining,
            Some(Duration::from_secs(990))
        );
        state.counts.finishing = true;
        assert!(state.activity(start, now).remaining.is_none());
        state.counts.finishing = false;
        state.canceled = true;
        assert!(state.activity(start, now).remaining.is_none());
    }

    #[test]
    fn scan_progress_handles_unknown_totals_and_an_outgrown_estimate() {
        let mut counts: Counts = serde_json::from_str(r#"{"entries":420,"skipped":2}"#).unwrap();
        assert_eq!(counts.estimate(), None);
        counts.previous_entries = Some(0);
        assert_eq!(counts.estimate(), None);
        let mut counts: Counts = serde_json::from_str(
            r#"{"entries":420,"skipped":2,"previousEntries":1000,"finishing":false}"#,
        )
        .unwrap();
        assert_eq!(counts.estimate(), Some(42));
        counts.entries = 1000;
        assert_eq!(counts.estimate(), Some(99));
        counts.entries = u64::MAX;
        assert_eq!(counts.estimate(), Some(99));
        assert!(!counts.finishing);
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn scan_progress_and_reindex() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("test.txt"), "test").unwrap();
        let mut engine = Engine::with_profile(Some(dir.path())).unwrap();
        engine.exe = std::env::var_os("JFFI_TEST_ENGINE").unwrap().into();
        engine.db = dir.path().join("test.sqlite");
        let scan = Scan::default();
        let id = scan.run(&engine, "scan", folder.into()).unwrap().unwrap();
        assert_eq!(scan.progress().0.entries, 1);
        assert_eq!(
            Scan::default()
                .run(&engine, "reindex", id.to_string().into())
                .unwrap(),
            Some(id)
        );
        let stopped = Scan::default();
        stopped.cancel().unwrap();
        assert_eq!(
            stopped
                .run(&engine, "reindex", id.to_string().into())
                .unwrap(),
            None
        );
        assert_eq!(engine.roots().unwrap().len(), 1);
    }
}
