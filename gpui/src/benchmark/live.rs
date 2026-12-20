//! Time native directory changes through the first matching GPUI paint.
//! The normal watcher drives redraws. Nothing here requests an animation frame.
use super::{ListingProbe, SceneTimer};
use crate::Explorer;
use gpui::{AppContext, AsyncApp, AsyncWindowContext, Context, WeakEntity, Window};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

const FILES: usize = 8;
const BATCHES: usize = 12;

pub(crate) mod sync;

pub(crate) fn indexed() -> bool {
    std::env::args_os().skip(1).any(|a| a == "--benchmark-sync")
}

pub(crate) fn enabled() -> bool {
    indexed() || std::env::args_os().skip(1).any(|a| a == "--benchmark-live")
}

pub(crate) fn begin(view: &mut Explorer, window: &mut Window, cx: &mut Context<Explorer>) {
    // The automatic benchmark profile is always a new temporary directory.
    let folder = view.engine.db.with_file_name("Changes");
    let mode = if indexed() {
        view.roots = view.engine.roots().expect("Cannot read fixture roots");
        view.location_labels = crate::navigation::Labels::new(&view.roots, &view.drives);
        view.query.root = Some(view.roots.first().expect("Missing fixture root").root_id);
        view.watch_sync(cx);
        "sync"
    } else {
        std::fs::create_dir(&folder).expect("Cannot create live benchmark directory");
        view.query.live = Some(folder.clone());
        "live"
    };
    let root = view.query.root;
    let first = arm(view, &folder, root, None);
    view.load(false, cx);
    cx.spawn_in(window, async move |this, cx| {
        let report = match measure(&folder, root, first, this.clone(), cx).await {
            Ok(samples) => serde_json::json!({
                "mode": mode,
                "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
                "files_per_batch": FILES,
                "columns": ["added_ms", "removed_ms"],
                "samples_ms": samples,
            }),
            Err(why) => serde_json::json!({"mode": mode, "error": why}),
        };
        if let Ok(search) = this.update_in(cx, |view, _, _| {
            view.sync_watch = None;
            view.request = None;
            std::mem::take(&mut view.engine.search)
        }) {
            cx.background_spawn(async move { search.close_and_wait() })
                .await;
        }
        super::save_report(&report);
        AsyncApp::update(cx, |cx| cx.quit());
    })
    .detach();
}

fn name(batch: usize, index: usize) -> String {
    format!("Change {batch:02}-{index:02}.txt")
}

fn arm(view: &mut Explorer, folder: &Path, root: Option<i64>, batch: Option<usize>) -> SceneTimer {
    let folder = folder.to_owned();
    ListingProbe::arm(view, move |view| {
        let expected = match root {
            Some(id) => {
                view.query.live.is_none()
                    && view.query.root == Some(id)
                    && view.query.trail.is_empty()
                    && view.sync == "running"
            }
            None => view.query.live.as_ref() == Some(&folder),
        };
        expected
            && !view.query.searching()
            && !view.more
            && match batch {
                Some(batch) => {
                    view.rows.len() == FILES
                        && view
                            .rows
                            .iter()
                            .enumerate()
                            .all(|(i, entry)| entry.name == name(batch, i) && entry.kind == "file")
                }
                None => view.rows.is_empty(),
            }
    })
}

fn change(folder: &Path, batch: usize, add: bool) -> std::io::Result<Instant> {
    for index in 0..FILES {
        let path = folder.join(name(batch, index));
        if add {
            std::fs::File::create_new(path)?.write_all(b"Change test\n")?;
        } else {
            std::fs::remove_file(path)?;
        }
    }
    Ok(Instant::now())
}

// Spread changes over the original polling period for the selected mode.
// Five and twelve are coprime, so every time slot occurs once per operation.
fn quiet_period(batch: usize, operation: usize, period_ms: usize) -> Duration {
    let slot = (batch * 5 + operation * 7) % BATCHES;
    Duration::from_millis(200 + (period_ms * slot / BATCHES) as u64)
}

async fn measure(
    folder: &Path,
    root: Option<i64>,
    first: SceneTimer,
    this: WeakEntity<Explorer>,
    cx: &mut AsyncWindowContext,
) -> Result<Vec<[f64; 2]>, &'static str> {
    first.wait(cx).await?;
    super::await_foreground(cx).await?;
    let period = if root.is_some() { 2000 } else { 400 };
    let mut samples = Vec::with_capacity(BATCHES);
    for batch in 0..=BATCHES {
        let mut elapsed = [0.; 2];
        for (i, add) in [true, false].into_iter().enumerate() {
            cx.background_executor()
                .timer(quiet_period(batch, i, period))
                .await;
            let scene = this
                .update_in(cx, |view, window, _| -> Result<_, &'static str> {
                    super::check_window(view, window)?;
                    Ok(arm(view, folder, root, add.then_some(batch)))
                })
                .map_err(|_| "Window closed during folder benchmark.")??;
            let dir = folder.to_owned();
            let start = cx
                .background_spawn(async move { change(&dir, batch, add) })
                .await
                .map_err(|_| "Cannot change the benchmark folder.")?;
            let end = scene.wait(cx).await?;
            elapsed[i] = end
                .checked_duration_since(start)
                .ok_or("Paint preceded the final change.")?
                .as_secs_f64()
                * 1000.;
        }
        if batch != 0 {
            samples.push(elapsed);
        }
    }
    Ok(samples)
}

#[cfg(test)]
mod tests {
    use super::{BATCHES, FILES, change, name, quiet_period};
    use std::fs;

    #[test]
    fn both_operations_cover_the_full_polling_cycle() {
        for (period, operation) in [(400, 0), (400, 1), (2000, 0), (2000, 1)] {
            let mut offsets: Vec<_> = (1..=BATCHES)
                .map(|batch| quiet_period(batch, operation, period).as_millis() - 200)
                .collect();
            offsets.sort_unstable();
            for (slot, offset) in offsets.iter().enumerate() {
                assert_eq!(*offset, (slot * period / BATCHES) as u128);
            }
        }
    }

    #[test]
    fn change_batches_use_distinct_names_and_refuse_overwrites() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        change(dir, 1, true).unwrap();
        assert_eq!(fs::read_dir(dir).unwrap().count(), FILES);
        assert!(change(dir, 1, true).is_err());
        change(dir, 2, true).unwrap();
        change(dir, 1, false).unwrap();
        for i in 0..FILES {
            assert_eq!(fs::read(dir.join(name(2, i))).unwrap(), b"Change test\n");
        }
        change(dir, 2, false).unwrap();
        assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
    }
}
