//! Opt-in native scrolling, search and live folder benchmarks. Timing ends before presentation.
pub(crate) mod folder;
pub(crate) mod input;
pub(crate) mod live;
#[cfg(all(test, windows))]
mod readers;

use super::*;
use std::{cell::Cell, rc::Rc, time::Instant};

pub fn enabled() -> bool {
    if live::enabled() {
        return true;
    }
    indexed()
        || input::enabled()
        || std::env::args_os().any(|a| a == "--benchmark-scroll" || a == "--benchmark-wheel")
}

pub fn indexed() -> bool {
    searching() || std::env::args_os().any(|a| a == "--benchmark-indexed")
}

fn searching() -> bool {
    std::env::args_os().any(|a| a == "--benchmark-search")
}

const INDEXED_FILES: usize = 3000;

// Run before creating the window so fixture I/O is outside the measurement.
pub fn prepare_index(engine: &Engine) -> engine::Result<()> {
    let path = engine.db.with_file_name("Workspace");
    std::fs::create_dir(&path).map_err(|e| e.to_string())?;
    let groups = if searching() { 30 } else { 1 };
    for group in 0..groups {
        let folder = if groups == 1 {
            path.clone()
        } else {
            let folder = path.join(format!(
                "Client {:02}/Research/Week {:02}",
                group / 5 + 1,
                group % 5 + 1
            ));
            std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
            folder
        };
        for n in (group..INDEXED_FILES).step_by(groups) {
            std::fs::write(
                folder.join(format!("Project notes {n:05}.txt")),
                b"Benchmark",
            )
            .map_err(|e| e.to_string())?;
        }
    }
    let _: serde_json::Value = engine.run("scan", [&path])?;
    Ok(())
}

/// Share the same interval definition with the interactive performance panel.
/// Rates describe callbacks and do not imply that the display presented a frame.
pub(crate) fn within_budget(intervals: &[f64], hz: u32) -> f64 {
    let count = intervals
        .iter()
        .filter(|&&ms| ms <= 1000. / hz as f64)
        .count();
    100. * count as f64 / intervals.len().max(1) as f64
}

/// Times GPUI's CPU-side scene build only. A missing or late paint marker
/// must not lower percentiles by contributing a synthetic zero.
#[derive(Clone, Default)]
pub(crate) struct SceneTimer(Rc<Cell<Option<Instant>>>);

/// One marker for the first paint of the requested listing. The normal load
/// and redraw paths drive the benchmark, including async search completion.
pub(crate) struct ListingProbe {
    scene: SceneTimer,
    matches: Box<dyn Fn(&Explorer) -> bool>,
}

impl ListingProbe {
    fn arm(view: &mut Explorer, matches: impl Fn(&Explorer) -> bool + 'static) -> SceneTimer {
        let scene = SceneTimer::default();
        view.listing_probe = Some(Self {
            scene: scene.clone(),
            matches: Box::new(matches),
        });
        scene
    }

    pub(crate) fn timer(&self, view: &Explorer) -> Option<SceneTimer> {
        (self.scene.0.get().is_none()
            && !view.loading
            && !view.listing_failed
            && (self.matches)(view))
        .then(|| self.scene.clone())
    }
}

// AppKit can complete the first paint before it delivers window activation.
// Exclude activation from timings, then enforce focus for every actual sample.
async fn await_foreground(cx: &mut AsyncWindowContext) -> Result<(), &'static str> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let (visible, active) = cx
            .update(|w, _| (w.is_visible(), w.is_window_active()))
            .map_err(|_| "Benchmark window closed during startup.")?;
        if visible && active {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(if visible {
                "The benchmark window did not receive keyboard focus."
            } else {
                "The benchmark window was hidden during startup."
            });
        }
        cx.background_executor()
            .timer(Duration::from_millis(40))
            .await;
    }
}

fn check_window(view: &Explorer, window: &Window) -> Result<(), &'static str> {
    if !window.is_visible() {
        Err("The benchmark window was hidden during the run.")
    } else if !window.is_window_active() {
        Err("The benchmark window lost keyboard focus during the run.")
    } else if view.gallery || view.in_split() || view.section_open() {
        Err("The benchmark requires a single, unchanged details view.")
    } else {
        Ok(())
    }
}

impl SceneTimer {
    async fn wait(self, cx: &AsyncApp) -> Result<Instant, &'static str> {
        // Reading the stored timestamp later does not add to the measured latency.
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline {
            if let Some(time) = self.0.get() {
                return Ok(time);
            }
            cx.background_executor()
                .timer(Duration::from_millis(20))
                .await;
        }
        Err("Timed out waiting for the expected listing.")
    }

    pub fn marker(self) -> impl IntoElement + use<> {
        canvas(
            |_, _, _| (),
            move |_, _, _, _| self.0.set(Some(Instant::now())),
        )
        .absolute()
        .top_0()
        .left_0()
        .size(px(1.))
    }

    pub fn sample(&self, last: Instant, now: Instant) -> Option<f64> {
        let paint = self
            .0
            .take()
            .filter(|paint| *paint >= last && *paint <= now)?;
        Some((paint - last).as_secs_f64() * 1000.)
    }
}

pub(crate) struct SceneStats {
    pub count: usize,
    pub median: f64,
    pub p95: f64,
    pub max: f64,
}

impl SceneStats {
    pub fn summarize(times: &mut [f64]) -> Option<Self> {
        let count = times.len();
        if count == 0 {
            return None;
        }
        times.sort_unstable_by(f64::total_cmp);
        Some(Self {
            count,
            median: times[count / 2],
            p95: times[count * 95 / 100],
            max: times[count - 1],
        })
    }
}

pub struct Benchmark {
    wheel_steps: Option<u64>,
    indexed: bool,
    pages_ms: Vec<f64>,
    peak_rows: usize,
    max_visible: usize,
    stalled_steps: u64,
    long_frames: Vec<(u64, f64, usize, Option<f64>)>,
    pub scene: SceneTimer,
    paint_samples: Vec<f64>,
    start: Instant,
    last: Option<Instant>,
    intervals: Vec<f64>,
}

impl Benchmark {
    pub fn begin(view: &mut Explorer) -> Self {
        let indexed = indexed();
        if indexed {
            view.roots = view.engine.roots().expect("Cannot read fixture roots");
            view.location_labels = navigation::Labels::new(&view.roots, &view.drives);
            view.query.root = Some(view.roots.first().expect("Missing fixture root").root_id);
            if searching() {
                view.query.set_search_term("notes".into());
            }
            let mut rows = view
                .engine
                .entries(&view.query)
                .expect("Cannot read first page");
            view.more = rows.len() > PAGE;
            rows.truncate(PAGE);
            view.rows = rows.into();
        } else {
            view.roots.push(Location {
                root_id: 1,
                path: "Workspace".into(),
                identity: None,
                offline: false,
                indexing: false,
            });
            view.query.root = Some(1);
            view.rows = (1..=10000)
                .map(|id| Entry {
                    root_id: 1,
                    id,
                    name: format!("Project notes {id:05}.txt"),
                    kind: "file".into(),
                    file_type: Some("txt".into()),
                    size: Some(id as u64 * 473),
                    modified_ms: Some(1700000000000 + id * 60000),
                    category: "documents".into(),
                    extension: Some("txt".into()),
                    trail: vec![],
                })
                .collect::<Vec<_>>()
                .into();
        }
        Self {
            indexed,
            pages_ms: vec![],
            peak_rows: view.window_len(),
            max_visible: 0,
            stalled_steps: 0,
            long_frames: Vec::new(),
            scene: Default::default(),
            paint_samples: Vec::with_capacity(4000),
            wheel_steps: (indexed || std::env::args_os().any(|a| a == "--benchmark-wheel"))
                .then_some(0),
            start: Instant::now(),
            last: None,
            intervals: Vec::with_capacity(4000),
        }
    }

    pub fn page_loaded(&mut self, elapsed: Duration, rows: usize) {
        self.pages_ms.push(elapsed.as_secs_f64() * 1000.);
        self.resident_rows(rows);
    }

    pub fn resident_rows(&mut self, rows: usize) {
        self.peak_rows = self.peak_rows.max(rows);
    }

    pub fn visible_rows(&mut self, count: usize) {
        self.max_visible = self.max_visible.max(count);
    }

    pub fn frame(&mut self, view: &mut Explorer, window: &mut Window, cx: &mut Context<Explorer>) {
        let now = Instant::now();
        let elapsed = (now - self.start).as_secs_f64();
        if elapsed >= 1.0
            && let Some(last) = self.last.replace(now)
        {
            let ms = (now - last).as_secs_f64() * 1000.;
            let draw = self.scene.sample(last, now);
            self.paint_samples.extend(draw);
            if ms > 1000. / 60. {
                self.long_frames
                    .push(((elapsed * 1000.) as u64, ms, view.rows.len(), draw));
            }
            self.intervals.push(ms);
        }
        if elapsed >= 9.0 && !self.intervals.is_empty() {
            self.intervals.sort_unstable_by(f64::total_cmp);
            let scene = SceneStats::summarize(&mut self.paint_samples);
            let n = self.intervals.len();
            let origin = (view.query.offset / view.gallery_cols.max(1)) as f64
                * f64::from(view.listing_height());
            let report = serde_json::json!({
                "mode": if searching() {"search"} else if self.indexed {"indexed"} else if self.wheel_steps.is_some() {"wheel"} else {"linear"},
                "distance_px": origin - view.scroll.0.borrow().base_handle.offset().y.to_f64(),
                "profile":if cfg!(debug_assertions){"debug"}else{"release"},
                "rows":view.rows.len(),
                "peak_resident_rows":self.peak_rows,
                "max_visible_rows":self.max_visible,
                "fixture_rows":if self.indexed {INDEXED_FILES} else {10000},
                "page_ms":self.pages_ms,
                "stalled_wheel_steps":self.stalled_steps,
                "frames":n,"duration_ms":self.intervals.iter().sum::<f64>(),
                "render_fps":1000.*n as f64/self.intervals.iter().sum::<f64>(),
                "median_ms":self.intervals[n/2],"p95_ms":self.intervals[n*95/100],"p99_ms":self.intervals[n*99/100],
                "within_240hz_percent":within_budget(&self.intervals,240),
                "within_360hz_percent":within_budget(&self.intervals,360),
                "worst_ms": self.intervals[n-1],
                "scene_samples":self.paint_samples.len(),
                "scene_median_ms":scene.as_ref().map(|s| s.median),
                "scene_p95_ms":scene.as_ref().map(|s| s.p95),
                "scene_max_ms":scene.as_ref().map(|s| s.max),
                "long_frames":self.long_frames.iter().map(|(at,ms,rows,draw)|serde_json::json!({
                    "at_ms":at, "interval_ms":ms, "loaded_rows":rows, "scene_ms":draw
                })).collect::<Vec<_>>(),
                "viewport":format!("{:?}",window.viewport_size())
            });
            save_report(&report);
            cx.quit();
            return;
        }
        if let Some(sent) = &mut self.wheel_steps {
            // Feed the normal wheel animation at 20 steps/s, catching up after stalls.
            let due = (elapsed * 20.) as u64;
            if due > *sent {
                if !view.scroll_files(px(-210. * (due - *sent) as f32), false, window, cx) {
                    self.stalled_steps += due - *sent;
                }
                *sent = due;
            }
        } else {
            view.scroll
                .0
                .borrow()
                .base_handle
                .set_offset(point(px(0.), px(-(elapsed * 4200.) as f32)));
        }
        window.request_animation_frame();
    }
}

fn save_report(report: &serde_json::Value) {
    println!("{report}");
    if let Some(path) = std::env::var_os("JFFI_BENCHMARK_REPORT") {
        std::fs::write(path, report.to_string()).expect("Cannot save benchmark report");
    }
}

#[cfg(test)]
mod tests {
    use super::{SceneStats, SceneTimer};
    use std::time::{Duration, Instant};

    #[test]
    fn paint_markers_are_consumed_once_and_only_by_their_interval() {
        let start = Instant::now();
        let now = start + Duration::from_millis(4);
        let timer = SceneTimer::default();
        for time in [
            start - Duration::from_millis(1),
            now + Duration::from_millis(1),
        ] {
            timer.0.set(Some(time));
            assert_eq!(timer.sample(start, now), None);
        }
        let marker = timer.clone();
        marker.0.set(Some(start + Duration::from_micros(1500)));
        assert_eq!(timer.sample(start, now), Some(1.5));
        assert_eq!(timer.sample(start, now), None);
    }

    #[test]
    fn percentiles_use_only_the_frames_with_a_paint_marker() {
        assert!(SceneStats::summarize(&mut []).is_none());
        let mut times: Vec<_> = (1..=100).rev().map(f64::from).collect();
        let stats = SceneStats::summarize(&mut times).unwrap();
        assert_eq!(stats.count, 100);
        assert_eq!([stats.median, stats.p95, stats.max], [51., 96., 100.]);
    }
}
