use super::{
    metrics::{BUCKETS, Capture, Latencies, Latency, Measurement, STALL_MS, Timeline},
    *,
};
use crate::view::tool;
use gpui_component::{Sizable, tooltip::Tooltip};
use gpui_kit_assets::IconName as Icon;
use std::{rc::Rc, time::Instant};

const SCOPE: &str = "GPUI render callbacks  ·  Presented FPS unavailable";
const SCENE_INFO: &str = "Scene build measures the time from the GPUI render callback to the final paint marker. It excludes GPU submission and display presentation.";
const BUDGET_INFO: &str = "60 Hz ≈ 16.67 ms  ·  120 Hz ≈ 8.33 ms  ·  144 Hz ≈ 6.94 ms  ·  240 Hz ≈ 4.17 ms  ·  360 Hz ≈ 2.78 ms";

#[derive(Default)]
pub(super) struct Performance {
    capture: Option<Box<Capture>>,
    #[cfg(windows)]
    resources: Option<Box<resources::Resources>>,
    // At most three summaries survive. A pin can outlive the previous run.
    latest: Option<Rc<Run>>,
    previous: Option<Rc<Run>>,
    pinned: Option<Rc<Run>>,
    comparison: Option<SharedString>,
    loads: Latencies,
    pages: Latencies,
}

struct Run {
    number: u64,
    measurement: Measurement,
    activity: Activity,
    // The open console is redrawn on every scroll callback. Format once.
    summary: SharedString,
    sample: SharedString,
    scene: SharedString,
    budgets: SharedString,
    stalls: SharedString,
}

// Counts describe the file list only. A selection can keep entries
// outside the window alive, and the total can arrive after the first paint.
struct Listing {
    visible: usize,
    buffered: usize,
    retained: usize,
    total: Option<usize>,
}

impl Listing {
    fn label(&self) -> String {
        use crate::table::item_number;
        let mut line = format!(
            "{} visible  ·  {} rows buffered",
            item_number(self.visible),
            item_number(self.buffered)
        );
        if self.retained > 0 {
            line.push_str(&format!("  ·  {} retained", item_number(self.retained)));
        }
        if let Some(total) = self.total {
            line.push_str(&format!("  ·  {} total", item_number(total)));
        }
        line
    }
}

// Keep capture-time context separate from the live counters. Never include a
// query, file name, engine output, error message or clipboard contents.
struct Activity {
    listing: Listing,
    thumbnails: (usize, usize),
    loads: Option<Latency>,
    pages: Option<Latency>,
    power: String,
}

impl Activity {
    fn new(settings: &Settings, listing: Listing, thumbnails: (usize, usize)) -> Self {
        let perf = &settings.session.console.performance;
        Self {
            listing,
            thumbnails,
            loads: perf.loads.summary(),
            pages: perf.pages.summary(),
            power: settings.power_label(),
        }
    }

    fn info(&self) -> String {
        let (cached, pending) = self.thumbnails;
        format!(
            "Thumbnails  {cached} cached, {pending} pending  ·  Background updates  {}",
            self.power
        )
    }

    fn latency(&self) -> String {
        let label = |stats: Option<Latency>| stats.map_or_else(|| "—".into(), Latency::label);
        format!(
            "Loads {}     Pages {}",
            label(self.loads),
            label(self.pages)
        )
    }
}

impl Run {
    fn report(&self, label: &str) -> String {
        format!(
            "{label} {}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
            self.summary,
            self.sample,
            self.scene,
            self.budgets,
            self.stalls,
            self.activity.listing.label(),
            self.activity.info(),
            self.activity.latency(),
        )
    }
}

impl Performance {
    fn record_load(&mut self, elapsed: Duration) {
        self.loads.push(elapsed);
        self.pages = Latencies::default();
    }

    pub(super) fn cancel(&mut self) {
        self.capture = None;
        #[cfg(windows)]
        {
            self.resources = None;
        }
    }

    fn complete(&mut self, measurement: Measurement, activity: Activity) {
        let number = self.latest.as_ref().map_or(1, |run| run.number + 1);
        self.previous = self.latest.replace(Rc::new(Run {
            number,
            summary: format!("#{number}  ·  {}", measurement.summary()).into(),
            sample: measurement.sample().into(),
            scene: measurement.scene().into(),
            budgets: format!("Within budget   {}", measurement.budgets()).into(),
            stalls: measurement.stalls().into(),
            measurement,
            activity,
        }));
        self.comparison = self.compare();
    }

    fn toggle_pin(&mut self) {
        if self.pinned.take().is_none() {
            self.pinned = self.latest.clone();
        }
        self.comparison = self.compare();
    }

    fn baseline(&self) -> Option<&Run> {
        self.pinned.as_deref().or(self.previous.as_deref())
    }

    fn compare(&self) -> Option<SharedString> {
        let latest = self.latest.as_deref()?;
        let base = self.baseline()?;
        if latest.number == base.number {
            return Some(
                format!(
                    "Baseline #{} pinned  ·  Measure again to compare",
                    base.number
                )
                .into(),
            );
        }
        let kind = if self.pinned.is_some() {
            "pinned"
        } else {
            "previous"
        };
        Some(
            format!(
                "vs {kind} #{}  ·  {}",
                base.number,
                latest.measurement.change_from(&base.measurement)
            )
            .into(),
        )
    }

    fn report(&self, live: &Activity) -> String {
        let profile = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        let mut lines = vec![
            format!(
                "JFFI {} · {} · {profile}",
                crate::view::build_description(),
                std::env::consts::OS
            ),
            SCOPE.to_owned(),
        ];
        if let Some(latest) = self.latest.as_ref() {
            lines.push(BUDGET_INFO.to_owned());
            lines.push(SCENE_INFO.to_owned());
            lines.push(latest.report("Capture"));
            if let Some(change) = &self.comparison {
                lines.push(change.to_string());
            }
            if let Some(base) = self.baseline().filter(|base| base.number != latest.number) {
                lines.push(base.report("Baseline"));
                lines.push("Changes are capture minus baseline. pp = percentage points.".into());
            }
        } else {
            lines.push("No completed capture".into());
        }
        lines.push(format!(
            "Live  ·  {}\n{}\n{}",
            live.listing.label(),
            live.info(),
            live.latency()
        ));
        lines.push("Up to 64 loads and 64 pages. Pages reset on each load.".into());
        lines.join("\n")
    }
}

impl Explorer {
    #[cfg(windows)]
    pub(super) fn poll_resources(window: &Window, cx: &Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                if this
                    .update_in(cx, |this, window, cx| {
                        let console = &mut this.settings.session.console;
                        if !console.open
                            || console.source != Source::Performance
                            || this.bench.is_some()
                        {
                            return;
                        }
                        if resources::Resources::refresh(
                            &mut console.performance.resources,
                            window.is_visible(),
                        ) {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        })
    }

    pub(crate) fn record_page(&mut self, elapsed: Duration) {
        if let Some(bench) = &mut self.bench {
            bench.page_loaded(elapsed, self.rows.len());
        }
        self.settings
            .session
            .console
            .performance
            .pages
            .push(elapsed);
    }

    pub(crate) fn record_load(&mut self, elapsed: Duration) {
        self.settings
            .session
            .console
            .performance
            .record_load(elapsed);
    }

    #[inline]
    pub(crate) fn record_render(
        &mut self,
        window: &mut Window,
    ) -> Option<crate::benchmark::SceneTimer> {
        let active = &mut self.settings.session.console.performance.capture;
        let capture = active.as_mut()?;
        if !capture.frame(Instant::now()) {
            window.request_animation_frame();
            return Some(capture.scene.clone());
        }
        if let Some(result) = active.take().and_then(|capture| capture.finish()) {
            let activity = self.performance_activity();
            self.settings
                .session
                .console
                .performance
                .complete(result, activity);
        }
        None
    }

    fn performance_activity(&self) -> Activity {
        let buffered = self.window_len();
        let listing = Listing {
            visible: if self.section_open() || self.at_home() || self.preview_open() {
                0
            } else {
                self.visible_items().len()
            },
            buffered,
            retained: self.rows.len() - buffered,
            total: if self.loading || self.listing_failed {
                None
            } else {
                self.listing_total()
            },
        };
        Activity::new(&self.settings, listing, self.preview.thumbnail_counts())
    }

    pub(super) fn performance_controls(&self, cx: &mut Context<Self>) -> Div {
        let perf = &self.settings.session.console.performance;
        let running = perf.capture.is_some();
        let pinned = perf.pinned.is_some();
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_1()
            .child(
                div()
                    .id("performance-scope")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(self.palette().muted))
                    .child(SCOPE)
                    .tooltip(|w, cx| Tooltip::new(SCOPE).build(w, cx)),
            )
            .child(
                tool(
                    "measure",
                    if running {
                        Icon::Square
                    } else {
                        Icon::Activity
                    },
                    if running {
                        "Cancel capture"
                    } else {
                        "Measure render callbacks for 3 seconds"
                    },
                )
                .small()
                .on_click(cx.listener(|this, _, _, cx| {
                    let perf = &mut this.settings.session.console.performance;
                    if perf.capture.is_some() {
                        perf.cancel();
                    } else {
                        #[cfg(windows)]
                        {
                            perf.resources = None;
                        }
                        perf.capture = Some(Box::new(Capture::new()));
                    }
                    cx.notify();
                })),
            )
            .child(
                tool(
                    "pin-performance",
                    if pinned { Icon::PinOff } else { Icon::Pin },
                    if pinned {
                        "Unpin and compare with the previous run"
                    } else {
                        "Pin this run as the baseline"
                    },
                )
                .small()
                .selected(pinned)
                .disabled(running || perf.latest.is_none())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.settings.session.console.performance.toggle_pin();
                    cx.notify();
                })),
            )
            .child(
                tool(
                    "copy-performance",
                    Icon::Copy,
                    "Copy performance report without paths or logs",
                )
                .small()
                .disabled(running)
                .on_click(cx.listener(|this, _, _, cx| {
                    let report = this
                        .settings
                        .session
                        .console
                        .performance
                        .report(&this.performance_activity());
                    cx.write_to_clipboard(ClipboardItem::new_string(report));
                    this.inform("Performance report copied", cx);
                })),
            )
    }

    pub(super) fn performance_panel(&self, cx: &mut Context<Self>) -> Div {
        let perf = &self.settings.session.console.performance;
        let p = self.palette();
        let mut panel = div()
            .flex()
            .flex_col()
            .min_w_0()
            .line_height(relative(1.33))
            .gap(crate::ui(2.));
        if let Some(capture) = &perf.capture {
            panel = panel
                .child("Measuring render callbacks for 3 seconds… Keep scrolling.")
                .child(capture.timeline.graph(p.accent));
        } else if let Some(run) = &perf.latest {
            let sample = run.sample.clone();
            panel = panel
                .child(
                    div().id("capture-summary").font_weight(FontWeight::MEDIUM)
                        .child(run.summary.clone())
                        .tooltip(move |w, cx| Tooltip::new(sample.clone()).build(w, cx)),
                )
                .child(run.measurement.timeline.graph(p.accent))
                .child(
                    div().id("capture-scene").child(run.scene.clone())
                        .tooltip(|w, cx| Tooltip::new(SCENE_INFO).build(w, cx)),
                )
                .child(
                    div().id("capture-budgets")
                        .child(run.budgets.clone())
                        .tooltip(|w, cx| Tooltip::new(BUDGET_INFO).build(w, cx)),
                )
                .when_some(perf.comparison.clone(), |panel, comparison| {
                    panel.child(
                        div().id("capture-comparison").child(comparison)
                            .tooltip(|w, cx| Tooltip::new(
                                "Latest minus baseline. Lower p95 and p99 are better. Budget changes use percentage points (pp)."
                            ).build(w, cx)),
                    )
                })
                .child(
                    div().id("capture-stalls").child(run.stalls.clone())
                        .tooltip(|w, cx| Tooltip::new(
                            "Intervals over the 60 Hz budget. The last three show when they ended, relative to the first callback."
                        ).build(w, cx)),
                );
        } else {
            panel = panel
                .child("Start a 3-second capture with the activity button, then scroll.")
                .child("Repeat to compare with the previous run, or pin a baseline.");
        }
        #[cfg(windows)]
        if self.bench.is_none() && perf.capture.is_none() {
            panel = panel.when_some(perf.resources.as_deref(), |panel, resources| {
                panel.child(resources.row(p))
            });
        }
        let live = self.performance_activity();
        panel
            .child(
                div().id("performance-listing").child(live.listing.label())
                    .tooltip(|w, cx| Tooltip::new(
                        "Buffered rows include the visible files and nearby rows. Retained rows keep a selection or keyboard focus outside this range."
                    ).build(w, cx)),
            )
            .child(
                div().id("performance-latency").child(live.latency())
                    .tooltip(|w, cx| Tooltip::new(
                        "Latest 64 loads in this session and latest 64 pages since the last load. Counts in parentheses."
                    ).build(w, cx)),
            )
            .child(div().flex().min_w_0().items_center().gap_1()
                .child(div().flex_1().min_w_0().child(live.info()))
                .child(self.check_button("performance-check", cx).small())
                .text_color(rgb(p.muted)))
            .children(self.settings.session.result.clone())
    }
}

impl Timeline {
    fn ceiling_ms(&self) -> f32 {
        // Keep fast captures legible, with enough range to distinguish a
        // missed 120 Hz callback from a stall. Outliers remain in the summary.
        let peak = self.0.iter().copied().fold(0., f32::max);
        (peak * 1.05).ceil().clamp(1000. / 120., 1000. / 30.)
    }

    fn graph(self, color: u32) -> impl IntoElement {
        let ceiling = self.ceiling_ms();
        let graph = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let step = bounds.size.width / BUCKETS as f32;
                let height = bounds.size.height;
                for (i, ms) in self.0.into_iter().enumerate() {
                    let h = (height * (ms / ceiling).min(1.)).max(px(1.));
                    let bar = Bounds::new(
                        point(bounds.left() + step * i as f32, bounds.bottom() - h),
                        size((step - px(2.)).max(px(1.)), h),
                    );
                    let alpha = if ms > STALL_MS as f32 {
                        0xff
                    } else if ms > 0. {
                        0x98
                    } else {
                        0x32
                    };
                    window.paint_quad(fill(bar, rgba((color << 8) | alpha)));
                }
                for hz in [240., 360.] {
                    let y = bounds.bottom() - height * ((1000. / hz) / ceiling);
                    let line =
                        Bounds::new(point(bounds.left(), y), size(bounds.size.width, px(1.)));
                    window.paint_quad(fill(line, rgba((color << 8) | 0x74)));
                }
            },
        )
        .h(crate::ui(38.))
        .w_full();
        div().id("interval-chart").flex_shrink_0().child(graph)
            .tooltip(move |w, cx| Tooltip::new(format!(
                "Peak interval per 50 ms, scale 0–{ceiling:.2} ms. Guides mark 240 Hz (upper) and 360 Hz (lower). Solid bars exceed 16.67 ms."
            )).build(w, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{Activity, Capture, Listing, Measurement, Performance, Settings};
    use std::time::{Duration, Instant};

    fn measure(ms: u64) -> Measurement {
        let mut capture = Capture::new();
        let start = Instant::now();
        for i in 0..=3000 / ms {
            capture.frame(start + Duration::from_millis(i * ms));
        }
        capture.finish().unwrap()
    }

    fn listing(rows: usize) -> Listing {
        Listing {
            visible: 20,
            buffered: rows,
            retained: 0,
            total: None,
        }
    }

    fn activity(rows: usize) -> Activity {
        Activity::new(&Settings::default(), listing(rows), (2, 1))
    }

    #[test]
    fn listing_counts_distinguish_buffered_rows_and_distant_selections() {
        let mut live = activity(500);
        assert_eq!(live.listing.label(), "20 visible  ·  500 rows buffered");
        live.listing.retained = 2;
        live.listing.total = Some(120_000);
        let mut perf = Performance::default();
        perf.complete(measure(5), live);
        let report = perf.report(&activity(400));
        assert!(report.contains("500 rows buffered  ·  2 retained  ·  120,000 total"));
        assert!(report.contains("Live  ·  20 visible  ·  400 rows buffered"));
    }

    #[test]
    fn graph_scales_for_slow_frames_without_flattening_fast_runs() {
        let mut timeline = super::Timeline([4.; super::BUCKETS]);
        assert_eq!(timeline.ceiling_ms(), 1000. / 120.);
        timeline.0[1] = 15.;
        assert!(timeline.ceiling_ms() > 15.);
        timeline.0[3] = 160.;
        assert_eq!(timeline.ceiling_ms(), 1000. / 30.);
    }

    #[test]
    fn previous_and_pinned_baselines_survive_cancellation_and_unpinning() {
        let mut perf = Performance::default();
        perf.complete(measure(5), activity(100));
        assert!(perf.baseline().is_none());
        perf.toggle_pin();
        assert!(perf.report(&activity(100)).contains("Baseline #1 pinned"));
        assert!(!perf.report(&activity(100)).contains("vs pinned"));
        perf.complete(measure(4), activity(200));
        perf.complete(measure(2), activity(300));
        perf.capture = Some(Box::new(Capture::new()));
        perf.cancel();
        assert!(perf.capture.is_none());
        let pinned = perf.report(&activity(400));
        assert!(pinned.contains("Capture #3"));
        assert!(pinned.contains("vs pinned #1  ·  +300.0 callbacks/s"));
        assert!(pinned.contains("p95 -3.00 ms"));
        assert!(pinned.contains("240 Hz +100.0 pp"));
        assert!(pinned.contains("360 Hz +100.0 pp"));
        assert!(
            pinned.contains("100 rows")
                && pinned.contains("300 rows")
                && pinned.contains("400 rows")
        );
        assert!(!pinned.contains("200 rows"));
        perf.toggle_pin();
        let previous = perf.report(&activity(400));
        assert!(previous.contains("vs previous #2  ·  +250.0 callbacks/s"));
        assert!(previous.contains("240 Hz +0.0 pp"));
        assert!(previous.contains("360 Hz +100.0 pp"));
        assert!(previous.contains("200 rows"));
        assert!(!previous.contains("100 rows"));
    }

    #[test]
    fn page_window_resets_on_load_but_completed_samples_are_frozen() {
        let mut settings = Settings::default();
        let perf = &mut settings.session.console.performance;
        perf.record_load(Duration::from_millis(12));
        perf.pages.push(Duration::from_millis(2));
        let first = Activity::new(&settings, listing(200), (0, 0));
        let perf = &mut settings.session.console.performance;
        perf.complete(measure(4), first);
        perf.record_load(Duration::from_millis(10));
        let live = Activity::new(&settings, listing(100), (0, 0));
        assert!(live.pages.is_none());
        let report = settings.session.console.performance.report(&live);
        assert!(report.contains("Loads (1)  last 12.0"));
        assert!(report.contains("Pages (1)  last 2.0"));
        assert!(report.contains("Loads (2)  last 10.0"));
        assert!(report.contains("Pages —"));
    }

    #[test]
    fn reports_explain_callback_rates_and_exclude_other_console_data() {
        let mut settings = Settings::default();
        let saved = serde_json::to_value(&settings).unwrap();
        settings.session.result = Some("private engine output".into());
        let console = &mut settings.session.console;
        console.sync = "private sync log".into();
        console.errors.push_back("private file name".into());
        console.events.push_back("private query".into());
        let snapshot = Activity::new(&settings, listing(120), (9, 3));
        let perf = &mut settings.session.console.performance;
        assert!(perf.report(&snapshot).contains("No completed capture"));
        perf.complete(measure(4), snapshot);
        perf.toggle_pin();
        let report = perf.report(&activity(50));
        assert!(report.contains("GPUI render callbacks"));
        assert!(report.contains("Presented FPS unavailable"));
        assert!(report.contains("Scene build"));
        assert!(report.contains("excludes GPU submission"));
        assert!(report.contains("750 intervals in 3.000 s"));
        assert!(report.contains("250.0 callbacks/s"));
        for hz in [60, 120, 144, 240, 360] {
            assert!(report.contains(&format!("{hz} Hz")));
        }
        assert!(!report.contains("private"));
        assert_eq!(serde_json::to_value(&settings).unwrap(), saved);
    }
}
