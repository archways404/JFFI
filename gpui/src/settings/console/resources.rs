//! Live, in-memory counters for the GPUI process. Never enumerate processes.
use crate::view::Palette;
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;
use std::{cell::Cell, time::Instant};
use windows::Win32::{
    Foundation::{FILETIME, HANDLE},
    System::{
        ProcessStatus::{
            K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
        },
        Threading::{
            ALL_PROCESSOR_GROUPS, GetActiveProcessorCount, GetCurrentProcess, GetProcessTimes,
        },
    },
};

const SAMPLES: usize = 30;

// All Explorer windows share the GPUI thread. A capture in any one of them
// must also silence the other windows' resource timers and redraws.
thread_local! {
    static CAPTURES: Cell<usize> = const { Cell::new(0) };
}

pub(super) struct Pause(());

impl Pause {
    pub(super) fn new() -> Self {
        CAPTURES.update(|n| n + 1);
        Self(())
    }
}

impl Drop for Pause {
    fn drop(&mut self) {
        CAPTURES.update(|n| n - 1);
    }
}

#[derive(Clone, Copy)]
struct CpuTime {
    at: Instant,
    ticks: u64,
    processors: u32,
}

impl CpuTime {
    fn read(process: HANDLE) -> Option<Self> {
        let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: The current-process pseudo-handle is valid for this call and
        // the four distinct FILETIME outputs live until the call returns.
        unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) }
            .ok()?;
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        let processors = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
        (processors > 0).then_some(Self {
            at: Instant::now(),
            ticks: ticks(kernel) + ticks(user),
            processors,
        })
    }

    fn percent_since(self, prior: Self) -> Option<f32> {
        let elapsed = self.at.checked_duration_since(prior.at)?;
        if elapsed.is_zero() || self.processors != prior.processors || self.processors == 0 {
            return None;
        }
        // FILETIME counts 100 ns units across all threads. Use the actual
        // monotonic interval, since the UI timer can be delayed.
        let seconds = self.ticks.checked_sub(prior.ticks)? as f64 / 10_000_000.;
        let capacity = elapsed.as_secs_f64() * f64::from(self.processors);
        Some((100. * seconds / capacity).min(100.) as f32)
    }
}

#[derive(Clone, Copy)]
struct Memory {
    working_set: usize,
    private_commit: Option<usize>,
}

impl Memory {
    fn read(process: HANDLE) -> Option<Self> {
        let mut counters = PROCESS_MEMORY_COUNTERS_EX {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        // SAFETY: EX is the documented extension of PROCESS_MEMORY_COUNTERS.
        // Its prefix has the same layout, and cb is the writable byte count.
        let ptr = (&raw mut counters).cast();
        let private_commit =
            if unsafe { K32GetProcessMemoryInfo(process, ptr, counters.cb) }.as_bool() {
                Some(counters.PrivateUsage)
            } else {
                counters.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
                if !unsafe { K32GetProcessMemoryInfo(process, ptr, counters.cb) }.as_bool() {
                    return None;
                }
                None
            };
        Some(Self {
            working_set: counters.WorkingSetSize,
            private_commit,
        })
    }
}

fn mib(bytes: Option<usize>) -> SharedString {
    match bytes {
        Some(n) => format!("{:.1} MiB", n as f64 / 1_048_576.).into(),
        None => "—".into(),
    }
}

#[derive(Default, PartialEq)]
struct Readout {
    cpu: SharedString,
    working_set: SharedString,
    private_commit: SharedString,
    history: [Option<f32>; SAMPLES],
}

#[derive(Default)]
pub(super) struct Resources {
    previous: Option<CpuTime>,
    display: Readout,
}

impl Resources {
    pub(super) fn refresh(slot: &mut Option<Box<Self>>, visible: bool) -> bool {
        if !visible || CAPTURES.get() != 0 {
            // Never average across time spent hidden or measuring a capture.
            *slot = None;
            return false;
        }
        // SAFETY: GetCurrentProcess takes no arguments and returns a borrowed
        // pseudo-handle. It requires neither OpenProcess nor CloseHandle.
        let process = unsafe { GetCurrentProcess() };
        slot.get_or_insert_default()
            .update(CpuTime::read(process), Memory::read(process))
    }

    fn update(&mut self, cpu: Option<CpuTime>, memory: Option<Memory>) -> bool {
        let percent = cpu.and_then(|now| now.percent_since(self.previous?));
        self.previous = cpu;
        let mut history = self.display.history;
        history.rotate_left(1);
        history[SAMPLES - 1] = percent;
        let display = Readout {
            cpu: match percent {
                Some(percent) => format!("{percent:.1}%").into(),
                None if cpu.is_some() => "Sampling…".into(),
                None => "—".into(),
            },
            working_set: mib(memory.map(|m| m.working_set)),
            private_commit: mib(memory.and_then(|m| m.private_commit)),
            history,
        };
        if display == self.display {
            return false;
        }
        self.display = display;
        true
    }

    pub(super) fn row(&self, p: Palette) -> Div {
        let display = &self.display;
        let metric = |name: &'static str, value: &SharedString| {
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap_1()
                .child(div().text_color(rgb(p.muted)).child(name))
                .child(value.clone())
        };
        let history = display.history;
        let ceiling = history.into_iter().flatten().fold(1., f32::max).ceil();
        let graph = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let step = bounds.size.width / SAMPLES as f32;
                for (i, sample) in history.into_iter().enumerate() {
                    let Some(load) = sample else { continue };
                    let h = (bounds.size.height * (load / ceiling)).max(px(1.));
                    let bar = Bounds::new(
                        point(bounds.left() + step * i as f32, bounds.bottom() - h),
                        size(step - px(1.), h),
                    );
                    window.paint_quad(fill(bar, rgb(p.accent)));
                }
            },
        )
        .w(crate::ui(90.))
        .h(crate::ui(16.))
        .flex_shrink_0();
        div()
            .flex()
            .flex_wrap()
            .min_w_0()
            .items_center()
            .gap_x_3()
            .gap_y_1()
            .child(div().font_weight(FontWeight::MEDIUM).child("This GPUI process"))
            .child(
                metric("CPU", &display.cpu)
                    .id("process-cpu")
                    .child(graph)
                    .tooltip(move |w, cx| Tooltip::new(format!(
                        "Process CPU time across all threads. Last {SAMPLES} samples, about one per second. Scale 0–{ceiling:.0}%. Gaps mean no sample."
                    )).build(w, cx)),
            )
            .child(div().text_color(rgb(p.muted)).child("100% = all logical CPUs"))
            .child(
                metric("Working set", &display.working_set)
                    .id("process-working-set")
                    .tooltip(|w, cx| Tooltip::new("Memory currently resident in RAM, including shared pages.").build(w, cx)),
            )
            .child(
                metric("Private commit", &display.private_commit)
                    .id("process-private-commit")
                    .tooltip(|w, cx| Tooltip::new("Committed memory private to this process, including pages outside RAM.").build(w, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{CpuTime, Memory, Resources, SAMPLES};
    use crate::settings::console::metrics::Capture;
    use std::time::{Duration, Instant};

    fn cpu(at: Instant, ticks: u64) -> CpuTime {
        CpuTime {
            at,
            ticks,
            processors: 4,
        }
    }

    #[test]
    fn cpu_uses_real_elapsed_time_and_total_logical_capacity() {
        let start = Instant::now();
        let prior = cpu(start, 5_000_000);
        let now = cpu(start + Duration::from_millis(2500), 30_000_000);
        assert_eq!(now.percent_since(prior), Some(25.));
        assert_eq!(cpu(now.at, prior.ticks).percent_since(prior), Some(0.));
        assert_eq!(cpu(now.at, 105_000_001).percent_since(prior), Some(100.));
        assert_eq!(prior.percent_since(prior), None);
        assert_eq!(prior.percent_since(now), None);
        assert_eq!(cpu(now.at, 0).percent_since(prior), None);
        for processors in [0, 8] {
            assert_eq!(CpuTime { processors, ..now }.percent_since(prior), None);
        }
    }

    #[test]
    fn memory_uses_binary_units_and_counters_can_fail_independently() {
        let mut resources = Resources::default();
        let start = Instant::now();
        let mut memory = Memory {
            working_set: 1_572_864,
            private_commit: Some(3_145_728),
        };
        assert!(resources.update(None, Some(memory)));
        assert_eq!(resources.display.cpu, "—");
        assert_eq!(resources.display.working_set, "1.5 MiB");
        assert_eq!(resources.display.private_commit, "3.0 MiB");
        memory.private_commit = None;
        resources.update(Some(cpu(start, 0)), Some(memory));
        assert_eq!(resources.display.cpu, "Sampling…");
        assert_eq!(resources.display.working_set, "1.5 MiB");
        assert_eq!(resources.display.private_commit, "—");
        resources.update(Some(cpu(start + Duration::from_secs(1), 10_000_000)), None);
        assert_eq!(resources.display.cpu, "25.0%");
        assert_eq!(resources.display.working_set, "—");
        resources.update(None, None);
        resources.update(Some(cpu(start + Duration::from_secs(3), 15_000_000)), None);
        assert_eq!(resources.display.cpu, "Sampling…");
        assert_eq!(resources.display.history[SAMPLES - 1], None);
    }

    #[test]
    fn history_evicts_old_samples_and_an_unchanged_display_needs_no_redraw() {
        let mut resources = Resources::default();
        let start = Instant::now();
        resources.update(Some(cpu(start, 0)), None);
        for i in 1..=SAMPLES as u64 + 1 {
            let now = cpu(start + Duration::from_secs(i), 10_000_000);
            assert!(resources.update(Some(now), None));
            if i == SAMPLES as u64 {
                assert_eq!(resources.display.history[0], Some(25.));
            }
        }
        assert_eq!(resources.display.history, [Some(0.); SAMPLES]);
        let next = cpu(start + Duration::from_secs(SAMPLES as u64 + 2), 10_000_000);
        assert!(!resources.update(Some(next), None));
    }

    #[test]
    fn hidden_windows_and_overlapping_captures_suspend_sampling_and_reset_cpu() {
        let mut slot = Some(Box::<Resources>::default());
        assert!(!Resources::refresh(&mut slot, false));
        assert!(slot.is_none());
        let first = Capture::new();
        let second = Capture::new();
        assert!(!Resources::refresh(&mut slot, true));
        drop(first);
        assert!(!Resources::refresh(&mut slot, true));
        assert!(slot.is_none());
        assert!(second.finish().is_none());
        assert!(Resources::refresh(&mut slot, true));
        let display = &slot.unwrap().display;
        assert_eq!(display.cpu, "Sampling…");
        assert_ne!(display.working_set, "—");
        assert_ne!(display.private_commit, "—");
    }
}
