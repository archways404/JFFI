//! Shared progress for the setup, Indexing settings and the compact file browser bar.
use super::{
    Explorer, Scan,
    scan::{Activity, Counts},
};
use crate::{
    table::item_number,
    view::{Palette, icon},
};
use gpui::{prelude::*, *};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    progress::Progress,
};
use gpui_kit_assets::IconName as Icon;
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub(super) struct ActiveScan {
    pub label: String,
    pub scan: Scan,
    pub reindex: bool,
    pub started: Instant,
}

pub(super) struct CompletedScan {
    pub label: String,
    pub elapsed: Duration,
    pub counts: Counts,
}

pub(super) fn clock(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

pub(super) fn summary(counts: Counts) -> String {
    let noun = if counts.entries == 1 { "item" } else { "items" };
    let mut text = format!("{} {noun} indexed", item_number(counts.entries as usize));
    if counts.skipped > 0 {
        text.push_str(&format!(
            "  ·  {} skipped",
            item_number(counts.skipped as usize)
        ));
    }
    text
}

pub(super) fn timing(counts: Counts, elapsed: Duration) -> String {
    let seconds = elapsed.as_secs_f64();
    let time = if seconds < 1.0 {
        format!("{} ms", elapsed.as_millis())
    } else {
        clock(elapsed)
    };
    if elapsed.is_zero() || counts.entries == 0 {
        return time;
    }
    let rate = item_number((counts.entries as f64 / seconds).round() as usize);
    format!("{time}  ·  {rate} items/s")
}

fn remaining_time(time: Duration) -> String {
    // The total is from a previous scan. Use coarse steps and leave room
    // for the final commit instead of showing an exact countdown to zero.
    let seconds = time.as_secs();
    if seconds <= 55 {
        format!("~{} s left", seconds.max(1).div_ceil(5) * 5)
    } else if seconds < 600 {
        let quarter_minutes = seconds.div_ceil(15);
        match quarter_minutes % 4 {
            0 => format!("~{} min left", quarter_minutes / 4),
            n => format!("~{} min {} s left", quarter_minutes / 4, n * 15),
        }
    } else {
        format!("~{} min left", item_number(seconds.div_ceil(60) as usize))
    }
}

impl Activity {
    fn speed(&self) -> Option<String> {
        self.items_per_second.map(|n| {
            let unit = if n == 1 { "item/s" } else { "items/s" };
            format!("{} {unit}", item_number(n as usize))
        })
    }

    pub(super) fn status(&self) -> String {
        if self.stopping {
            return "Stopping…".into();
        }
        if self.counts.finishing {
            return "Saving index…".into();
        }
        if let Some(left) = self.remaining {
            return remaining_time(left);
        }
        self.speed().unwrap_or_else(|| "Scanning…".into())
    }

    fn estimate_label(&self) -> String {
        let status = self.status();
        if !self.stopping
            && !self.counts.finishing
            && let Some(n) = self.counts.estimate()
        {
            if self.remaining.is_some() {
                return format!("Est. {n}%  ·  {status}");
            }
            if self
                .counts
                .previous_entries
                .is_some_and(|total| self.counts.entries >= total)
            {
                return "Checking for more items…".into();
            }
            return format!("Est. {n}%");
        }
        status
    }
}

pub(super) fn approved_icon(p: Palette) -> Div {
    div()
        .size(crate::ui(28.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(rgb(p.success()))
        .child(icon(Icon::Check, p.base).size(crate::ui(19.)))
}

fn row() -> Div {
    div().flex().min_w_0().items_center().gap_2()
}

// Keep the target visible when the beginning of a long path would
// otherwise consume the entire title. The tooltip retains the full path.
fn target_name(label: &str) -> &str {
    let path = Path::new(label);
    if path.is_absolute()
        && let Some(name) = path.file_name().and_then(|n| n.to_str())
    {
        return name;
    }
    label
}

fn heading(p: Palette, symbol: Icon, text: String) -> Div {
    row()
        .flex_1()
        .child(icon(symbol, p.accent).size(crate::ui(22.)))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(text),
        )
}

fn panel(p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .px_4()
        .py_3()
        .rounded_lg()
        .border_1()
        .border_color(rgba((p.accent << 8) | 0x4a))
        .bg(rgba((p.accent << 8) | 0x10))
}

impl Explorer {
    pub(super) fn progress_track(
        &self,
        estimate: Option<u8>,
        description: String,
        cx: &Context<Self>,
    ) -> AnyElement {
        let color = self.palette().accent;
        // Honor the app preference even when macOS allows animations.
        if self.settings.reduce_motion || cx.reduce_motion() {
            return div()
                .id("static-scan-progress")
                .role(Role::ProgressIndicator)
                .aria_label(description)
                .w_full()
                .h(crate::ui(6.))
                .flex()
                .rounded_full()
                .bg(rgba((color << 8) | 0x34))
                .when(estimate.is_none(), |s| s.justify_center())
                .child(
                    div()
                        .h_full()
                        .w(relative(estimate.map_or(0.35, |n| n as f32 / 100.)))
                        .rounded_full()
                        .bg(rgb(color)),
                )
                .into_any_element();
        }
        Progress::new("scan-progress")
            .color(rgb(color))
            .accessibility_label(description)
            .small()
            .value(estimate.unwrap_or_default() as f32)
            .loading(estimate.is_none())
            .into_any_element()
    }

    pub(super) fn cancel_scan(&mut self, cx: &mut Context<Self>) {
        if let Some(active) = &self.drives.scan {
            self.drives.notice = active.scan.cancel().err();
            cx.notify();
        }
    }

    pub(super) fn scan_activity(
        &self,
        active: &ActiveScan,
        compact: bool,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.palette();
        let activity = active.scan.activity(active.started);
        let counts = activity.counts;
        let stopping = activity.stopping;
        let name = target_name(&active.label);
        let title = if stopping {
            format!("Stopping scan of {name}")
        } else if counts.finishing {
            format!("Saving index for {name}")
        } else if active.reindex {
            format!("Reindexing {name}")
        } else {
            format!("Indexing {name}")
        };
        let details = format!(
            "{}  ·  {} elapsed",
            summary(counts),
            clock(active.started.elapsed())
        );
        let estimate = counts.estimate();
        let status = activity.estimate_label();
        let track = self.progress_track(estimate, format!("{title}. {status} {details}"), cx);
        let stop = Button::new("stop-scan")
            .label(if stopping {
                "Stopping…"
            } else {
                "Cancel scan"
            })
            .small()
            .disabled(stopping || counts.finishing)
            .on_click(cx.listener(|this, _, _, cx| this.cancel_scan(cx)));
        let target = active.label.clone();
        let title = heading(p, Icon::HardDrive, title)
            .id("scan-location")
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(target.clone()).build(window, cx)
            });
        let info = div()
            .text_size(crate::ui(13.))
            .text_color(rgb(p.muted))
            .child(details);
        let status = div()
            .id("scan-estimate")
            .text_size(crate::ui(13.))
            .text_color(rgb(p.accent_text()))
            .font_weight(FontWeight::MEDIUM)
            .child(status)
            .when(!stopping && !counts.finishing, |s| {
                s.tooltip(move |window, cx| {
                    let mut text = match counts.previous_entries.filter(|n| *n > 0) {
                        Some(n) if counts.entries >= n => {
                            "The scan reached the previous item count. Checking for more items."
                                .to_string()
                        }
                        Some(n) => format!(
                            "Estimate based on {} previously indexed items.",
                            item_number(n as usize)
                        ),
                        None => "The first scan has no previous count to estimate the total."
                            .to_string(),
                    };
                    if let Some(speed) = activity.speed() {
                        text.push_str(&format!(" Averaging {speed} since the scan started."));
                    }
                    gpui_component::tooltip::Tooltip::new(text).build(window, cx)
                })
            });
        if compact && self.file_width >= 740. {
            return div()
                .py_2()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    row()
                        .flex_wrap()
                        .child(title)
                        .child(info)
                        .child(status)
                        .child(stop),
                )
                .child(track);
        }
        let container = if compact {
            div().py_2().flex().flex_col().gap_1()
        } else {
            panel(p)
        };
        container
            .child(row().child(title).child(stop))
            .child(track)
            .child(
                row()
                    .flex_wrap()
                    .justify_between()
                    .child(info)
                    .child(status),
            )
    }

    pub(super) fn recovery_activity(
        &self,
        recovery: crate::worker::Recovery,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.palette();
        let details = format!(
            "{} items checked  ·  Your previous index is still searchable.",
            item_number(recovery.checked as usize)
        );
        panel(p)
            .child(heading(p, Icon::RefreshCw, recovery.title().into()))
            .child(self.progress_track(None, details.clone(), cx))
            .child(
                div()
                    .text_size(crate::ui(13.))
                    .text_color(rgb(p.muted))
                    .child(details),
            )
    }

    pub(super) fn completed_activity(&self, done: &CompletedScan, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let title = format!("{} indexed", target_name(&done.label));
        let target = done.label.clone();
        let details = format!(
            "{}  ·  {}",
            summary(done.counts),
            timing(done.counts, done.elapsed)
        );
        row()
            .gap_3()
            .py_2()
            .child(approved_icon(p))
            .child(
                div()
                    .id("scan-finished")
                    .role(Role::Status)
                    .aria_label(format!("{title}. {details}"))
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(target.clone()).build(window, cx)
                    })
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .truncate()
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(crate::ui(13.))
                            .text_color(rgb(p.muted))
                            .child(details),
                    ),
            )
            .child(
                Button::new("dismiss-scan")
                    .small()
                    .ghost()
                    .label("Done")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.drives.completed = None;
                        cx.notify();
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Activity, Counts, Duration, clock, remaining_time, summary, target_name, timing};

    #[test]
    fn narrow_titles_keep_the_leaf_and_drive_labels() {
        assert_eq!(target_name("Archive (D:)"), "Archive (D:)");
        #[cfg(windows)]
        {
            assert_eq!(target_name(r"C:\Projects\Library"), "Library");
            assert_eq!(target_name(r"C:\"), r"C:\");
        }
        #[cfg(unix)]
        {
            assert_eq!(target_name("/Projects/Library"), "Library");
            assert_eq!(target_name("/"), "/");
        }
    }

    #[test]
    fn scan_labels_distinguish_initial_rates_from_reindex_estimates() {
        let mut activity = Activity {
            counts: Counts {
                entries: 200_000,
                ..Default::default()
            },
            items_per_second: Some(40_000),
            ..Default::default()
        };
        assert_eq!(activity.status(), "40,000 items/s");
        assert_eq!(activity.estimate_label(), "40,000 items/s");
        activity.counts.previous_entries = Some(1_000_000);
        activity.remaining = Some(Duration::from_secs(20));
        assert_eq!(activity.estimate_label(), "Est. 20%  ·  ~20 s left");
        activity.remaining = None;
        activity.counts.entries = 1_000_001;
        assert_eq!(activity.estimate_label(), "Checking for more items…");
        activity.counts.finishing = true;
        assert_eq!(activity.estimate_label(), "Saving index…");
        activity.stopping = true;
        assert_eq!(activity.estimate_label(), "Stopping…");
    }

    #[test]
    fn estimates_round_to_coarser_intervals_for_long_jobs() {
        for (seconds, expected) in [
            (0, "~5 s left"),
            (11, "~15 s left"),
            (55, "~55 s left"),
            (56, "~1 min left"),
            (60, "~1 min left"),
            (93, "~1 min 45 s left"),
            (880, "~15 min left"),
        ] {
            assert_eq!(remaining_time(Duration::from_secs(seconds)), expected);
        }
    }

    #[test]
    fn finished_scan_uses_the_actual_elapsed_time_and_successful_items() {
        let counts = Counts {
            entries: 12_345,
            skipped: 55,
            ..Default::default()
        };
        assert_eq!(
            timing(counts, Duration::from_secs(3)),
            "0:03  ·  4,115 items/s"
        );
        assert_eq!(
            timing(counts, Duration::from_millis(500)),
            "500 ms  ·  24,690 items/s"
        );
        assert_eq!(timing(counts, Duration::ZERO), "0 ms");
    }
    #[test]
    fn elapsed_and_counts_are_readable_during_long_scans() {
        assert_eq!(clock(Duration::from_secs(8)), "0:08");
        assert_eq!(clock(Duration::from_secs(3751)), "1:02:31");
        assert_eq!(
            summary(Counts {
                entries: 1,
                ..Default::default()
            }),
            "1 item indexed"
        );
        assert_eq!(
            summary(Counts {
                entries: 3_014_298,
                skipped: 312,
                ..Default::default()
            }),
            "3,014,298 items indexed  ·  312 skipped"
        );
    }
}
