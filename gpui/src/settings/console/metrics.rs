//! Session-local measurements. Accept only durations and monotonic timestamps.
use crate::benchmark::{SceneStats, SceneTimer, within_budget};
use std::{
    cell::OnceCell,
    collections::VecDeque,
    time::{Duration, Instant},
};

const CAPTURE: Duration = Duration::from_secs(3);
const MAX_INTERVALS: usize = 8192;
const BUCKET_MS: u128 = 50;
pub(super) const BUCKETS: usize = (CAPTURE.as_millis() / BUCKET_MS) as usize;
const BUDGETS: [u32; 5] = [60, 120, 144, 240, 360];
pub(super) const STALL_MS: f64 = 1000. / 60.;
const RECENT_STALLS: usize = 3;
const LATENCY_WINDOW: usize = 64;

#[derive(Clone, Copy)]
pub(super) struct Timeline(pub(super) [f32; BUCKETS]);

pub(super) struct Capture {
    #[cfg(windows)]
    _pause_resources: super::resources::Pause,
    start: Option<Instant>,
    last: Option<Instant>,
    intervals: Vec<f64>,
    pub(super) scene: SceneTimer,
    scenes: Vec<f64>,
    pub(super) timeline: Timeline,
}

impl Capture {
    pub(super) fn new() -> Self {
        Self {
            #[cfg(windows)]
            _pause_resources: super::resources::Pause::new(),
            start: None,
            last: None,
            // Allocate once on the user's click, never during sampling.
            intervals: Vec::with_capacity(MAX_INTERVALS),
            scene: SceneTimer::default(),
            scenes: Vec::with_capacity(MAX_INTERVALS),
            timeline: Timeline([0.; BUCKETS]),
        }
    }

    pub(super) fn frame(&mut self, now: Instant) -> bool {
        let elapsed = now.duration_since(*self.start.get_or_insert(now));
        if let Some(last) = self.last.replace(now) {
            let ms = now.duration_since(last).as_secs_f64() * 1000.;
            self.intervals.push(ms);
            self.scenes.extend(self.scene.sample(last, now));
            let bucket = ((elapsed.as_millis() / BUCKET_MS) as usize).min(BUCKETS - 1);
            self.timeline.0[bucket] = self.timeline.0[bucket].max(ms as f32);
        }
        elapsed >= CAPTURE || self.intervals.len() >= MAX_INTERVALS
    }

    pub(super) fn finish(self) -> Option<Measurement> {
        let mut times = self.intervals;
        let mut scenes = self.scenes;
        let count = times.len();
        let elapsed = self.last?.duration_since(self.start?);
        if elapsed.is_zero() || count == 0 {
            return None;
        }

        // Recover end offsets before sorting. Keep only the most recent stalls.
        let mut end_ms = 0.;
        let mut stalls = 0;
        let mut recent = VecDeque::new();
        for &ms in &times {
            end_ms += ms;
            if ms > STALL_MS {
                stalls += 1;
                if recent.len() == RECENT_STALLS {
                    recent.pop_front();
                }
                recent.push_back((end_ms, ms));
            }
        }
        // Match the native scroll benchmark's percentiles and inclusive budgets.
        times.sort_unstable_by(f64::total_cmp);
        Some(Measurement {
            count,
            elapsed,
            rate: count as f64 / elapsed.as_secs_f64(),
            scene: SceneStats::summarize(&mut scenes),
            median: times[count / 2],
            p95: times[count * 95 / 100],
            p99: times[count * 99 / 100],
            worst: times[count - 1],
            within: BUDGETS.map(|hz| within_budget(&times, hz)),
            stalls,
            recent,
            timeline: self.timeline,
        })
    }
}

pub(super) struct Measurement {
    count: usize,
    elapsed: Duration,
    rate: f64,
    scene: Option<SceneStats>,
    median: f64,
    p95: f64,
    p99: f64,
    worst: f64,
    within: [f64; BUDGETS.len()],
    stalls: usize,
    recent: VecDeque<(f64, f64)>,
    pub(super) timeline: Timeline,
}

impl Measurement {
    pub(super) fn summary(&self) -> String {
        format!(
            "{:.1} callbacks/s  ·  Median {:.2} ms  ·  p95 {:.2} ms  ·  p99 {:.2} ms  ·  Worst {:.2} ms",
            self.rate, self.median, self.p95, self.p99, self.worst
        )
    }

    pub(super) fn scene(&self) -> String {
        match &self.scene {
            Some(s) => format!(
                "Scene build  ·  Median {:.2} ms  ·  p95 {:.2} ms  ·  Max {:.2} ms  ·  {} samples",
                s.median, s.p95, s.max, s.count
            ),
            None => "Scene build  ·  No paint samples".into(),
        }
    }

    pub(super) fn sample(&self) -> String {
        format!(
            "{} intervals in {:.3} s{}",
            self.count,
            self.elapsed.as_secs_f64(),
            if self.count == MAX_INTERVALS && self.elapsed < CAPTURE {
                " (sample limit)"
            } else {
                ""
            },
        )
    }

    pub(super) fn budgets(&self) -> String {
        BUDGETS
            .into_iter()
            .zip(self.within)
            .map(|(hz, percent)| format!("{hz} Hz  {percent:.1}%"))
            .collect::<Vec<_>>()
            .join("   ·   ")
    }

    pub(super) fn stalls(&self) -> String {
        let mut line = format!("Stalls over 16.67 ms  {}", self.stalls);
        if self.stalls > RECENT_STALLS {
            line.push_str("  ·  Last 3");
        }
        for (end, ms) in &self.recent {
            line.push_str(&format!("  ·  {ms:.2} ms at +{end:.0} ms"));
        }
        line
    }

    pub(super) fn change_from(&self, base: &Self) -> String {
        let mut line = format!(
            "{:+.1} callbacks/s  ·  p95 {:+.2} ms  ·  p99 {:+.2} ms",
            self.rate - base.rate,
            self.p95 - base.p95,
            self.p99 - base.p99
        );
        if let (Some(scene), Some(prior)) = (&self.scene, &base.scene) {
            line.push_str(&format!("  ·  Scene p95 {:+.2} ms", scene.p95 - prior.p95));
        }
        for (i, hz) in BUDGETS.into_iter().enumerate().filter(|(_, hz)| *hz >= 240) {
            line.push_str(&format!(
                "  ·  {hz} Hz {:+.1} pp",
                self.within[i] - base.within[i]
            ));
        }
        line
    }
}

#[derive(Default)]
pub(super) struct Latencies {
    samples: VecDeque<Duration>,
    summary: OnceCell<Latency>,
}

#[derive(Clone, Copy)]
pub(super) struct Latency {
    count: usize,
    last: Duration,
    p95: Duration,
    max: Duration,
}

impl Latencies {
    pub(super) fn push(&mut self, elapsed: Duration) {
        if self.samples.len() == LATENCY_WINDOW {
            self.samples.pop_front();
        }
        self.samples.push_back(elapsed);
        self.summary.take();
    }

    // Loading a page just appends a time. Sort once, lazily, when inspected.
    pub(super) fn summary(&self) -> Option<Latency> {
        let last = *self.samples.back()?;
        Some(*self.summary.get_or_init(|| {
            let mut sorted = self.samples.clone();
            sorted.make_contiguous().sort_unstable();
            let count = sorted.len();
            Latency {
                count,
                last,
                p95: sorted[count * 95 / 100],
                max: sorted[count - 1],
            }
        }))
    }
}

impl Latency {
    pub(super) fn label(self) -> String {
        format!(
            "({})  last {:.1}  ·  p95 {:.1}  ·  max {:.1} ms",
            self.count,
            self.last.as_secs_f64() * 1000.,
            self.p95.as_secs_f64() * 1000.,
            self.max.as_secs_f64() * 1000.
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_seconds_of_callbacks_excludes_the_first_timestamp() {
        let start = Instant::now();
        let mut capture = Capture::new();
        for i in 0..=750 {
            assert_eq!(
                capture.frame(start + Duration::from_millis(i * 4)),
                i == 750
            );
        }
        let m = capture.finish().unwrap();
        assert_eq!(m.count, 750);
        assert_eq!(m.elapsed, CAPTURE);
        assert_eq!(m.rate, 250.);
        assert!(m.timeline.0.iter().all(|&ms| ms == 4.));
        assert_eq!([m.median, m.p95, m.p99, m.worst], [4.; 4]);
        assert_eq!(m.within, [100., 100., 100., 100., 0.]);
        assert_eq!(m.stalls, 0);
    }

    #[test]
    fn empty_and_zero_duration_samples_have_no_rate() {
        let now = Instant::now();
        assert!(Capture::new().finish().is_none());
        let mut capture = Capture::new();
        capture.frame(now);
        capture.frame(now);
        assert!(capture.finish().is_none());
    }

    #[test]
    fn excessive_callback_rates_stop_at_the_preallocated_limit() {
        let start = Instant::now();
        let mut capture = Capture::new();
        for i in 0..=MAX_INTERVALS {
            assert_eq!(
                capture.frame(start + Duration::from_micros(100 * i as u64)),
                i == MAX_INTERVALS
            );
        }
        let m = capture.finish().unwrap();
        assert_eq!(m.count, MAX_INTERVALS);
        assert!(m.sample().contains("sample limit"));
        assert!(m.elapsed < CAPTURE);
    }

    #[test]
    fn all_five_budgets_are_inclusive() {
        let intervals = BUDGETS.map(|hz| 1000. / hz as f64);
        assert_eq!(
            BUDGETS.map(|hz| within_budget(&intervals, hz)),
            [100., 80., 60., 40., 20.]
        );
        assert_eq!(within_budget(&[], 240), 0.);
    }

    #[test]
    fn uneven_callback_spacing_uses_elapsed_time_and_sorted_tails() {
        let start = Instant::now();
        let mut now = start;
        let mut capture = Capture::new();
        capture.frame(now);
        for ms in (1..=100).rev() {
            now += Duration::from_micros(ms * 100);
            capture.frame(now);
        }
        let m = capture.finish().unwrap();
        assert_eq!(m.elapsed, Duration::from_millis(505));
        assert_eq!(m.rate, 100. / 0.505);
        assert_eq!(m.within, [100., 83., 69., 41., 27.]);
        assert!(
            m.summary()
                .contains("Median 5.10 ms  ·  p95 9.60 ms  ·  p99 10.00 ms")
        );
    }

    #[test]
    fn stall_history_retains_relative_end_times_before_sorting() {
        let start = Instant::now();
        let mut capture = Capture::new();
        for ms in [2500, 2504, 2521, 2525, 2665, 2690, 2693, 2713] {
            capture.frame(start + Duration::from_millis(ms));
        }
        let m = capture.finish().unwrap();
        assert_eq!(m.stalls, 4);
        assert_eq!(m.worst, 140.);
        assert_eq!(m.recent, [(165., 140.), (190., 25.), (213., 20.)]);
        assert_eq!(&m.timeline.0[..5], &[17., 0., 0., 140., 20.]);
        assert!(m.stalls().contains("140.00 ms at +165 ms"));
    }

    #[test]
    fn scene_comparison_requires_paint_samples_on_both_sides() {
        let start = Instant::now();
        let measure = |samples: &[f64]| {
            let mut capture = Capture::new();
            capture.frame(start);
            capture.frame(start + Duration::from_millis(10));
            capture.scenes.extend_from_slice(samples);
            capture.finish().unwrap()
        };
        let empty = measure(&[]);
        let current = measure(&[1.2]);
        let prior = measure(&[2.5]);
        assert!(empty.scene().contains("No paint samples"));
        assert!(!current.change_from(&empty).contains("Scene p95"));
        assert!(current.change_from(&prior).contains("Scene p95 -1.30 ms"));
    }

    #[test]
    fn latency_window_evicts_old_samples_and_refreshes_cached_percentiles() {
        let mut samples = Latencies::default();
        assert!(samples.summary().is_none());
        samples.push(Duration::from_secs(1));
        assert_eq!(samples.summary().unwrap().p95, Duration::from_secs(1));
        for ms in (1..=64).rev() {
            samples.push(Duration::from_millis(ms));
        }
        let summary = samples.summary().unwrap();
        assert_eq!(summary.count, LATENCY_WINDOW);
        assert_eq!(summary.last, Duration::from_millis(1));
        assert_eq!(summary.p95, Duration::from_millis(61));
        assert_eq!(summary.max, Duration::from_millis(64));
    }
}
