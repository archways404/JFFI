use std::time::{Duration, Instant};

use crate::Explorer;
use gpui::{Context, Window};

#[derive(Default)]
struct Transition {
    last: Option<Instant>,
    target: Option<bool>,
    value: f32,
    velocity: f32,
}

impl Transition {
    fn progress(&mut self, open: bool, now: Instant, animate: bool) -> f32 {
        let end = u8::from(open) as f32;
        if !animate || self.target.is_none() {
            self.last = None;
            self.target = Some(open);
            self.value = end;
            self.velocity = 0.;
            return end;
        }

        // Exact solution for a critically damped spring. Evaluate up to this
        // frame before retargeting so rapid toggles retain position and speed.
        if let Some(last) = self.last {
            const RATE: f32 = 42.;
            let dt = now.duration_since(last).as_secs_f32();
            let previous = u8::from(self.target.unwrap()) as f32;
            let distance = self.value - previous;
            let impulse = (self.velocity + RATE * distance) * dt;
            let decay = (-RATE * dt).exp();
            self.value = previous + (distance + impulse) * decay;
            self.velocity = (self.velocity - RATE * impulse) * decay;
        }
        self.target = Some(open);
        if (self.value - end).abs() < 0.001 && self.velocity.abs() < 0.05 {
            self.value = end;
            self.velocity = 0.;
            self.last = None;
        } else {
            self.last = Some(now);
        }
        self.value
    }
}

// Intentionally omit selection, query text and sync revisions. Only a
// deliberate change of view should animate the contents of the pane.
#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Setup,
    Dashboard,
    Storage,
    Settings,
    Indexing,
    Preview,
    Rename,
    Files { tab: usize, gallery: bool },
}

#[derive(Default)]
struct Reveal {
    view: Option<View>,
    start: Option<Instant>,
}

impl Reveal {
    fn opacity(&mut self, view: View, now: Instant, animate: bool) -> f32 {
        const DURATION: Duration = Duration::from_millis(130);
        let previous = self.view.replace(view);
        if !animate || previous.is_none() {
            self.start = None;
        } else if previous != Some(view) {
            self.start = Some(now);
        }
        if let Some(start) = self.start {
            let t = now.duration_since(start).as_secs_f32() / DURATION.as_secs_f32();
            if t < 1. {
                return 1. - 0.35 * (1. - t).powi(2);
            }
            self.start = None;
        }
        1.
    }
}

#[derive(Default)]
pub struct Motion {
    drives: Transition,
    inspector: Transition,
    console: Transition,
    content: Reveal,
}

pub struct Panels {
    pub drives: f32,
    pub inspector: f32,
    pub console: f32,
    pub opacity: f32,
}

impl Explorer {
    pub(crate) fn update_motion(&mut self, window: &mut Window, cx: &Context<Self>) -> Panels {
        let now = Instant::now();
        let enabled = !self.settings.reduce_motion && !cx.reduce_motion() && self.bench.is_none();
        let view = if self.setting_up() {
            View::Setup
        } else if self.preview_open() {
            View::Preview
        } else if self.renaming_many() {
            View::Rename
        } else if self.dashboard.open {
            View::Dashboard
        } else if self.storage.open {
            View::Storage
        } else if self.drives.open {
            View::Indexing
        } else if self.settings.open {
            View::Settings
        } else {
            View::Files {
                tab: self.tabs.active_index(),
                gallery: self.gallery,
            }
        };
        let inspector = self.inspector && !self.at_home() && !self.in_split();
        let console = self.console_open();
        let motion = &mut self.motion;
        let panels = Panels {
            drives: motion.drives.progress(!self.drives_collapsed, now, enabled),
            inspector: motion.inspector.progress(inspector, now, enabled),
            console: motion.console.progress(
                console,
                now,
                enabled && !self.settings.expand_console,
            ),
            opacity: motion.content.opacity(view, now, enabled),
        };
        if motion.drives.last.is_some()
            || motion.inspector.last.is_some()
            || motion.console.last.is_some()
            || motion.content.start.is_some()
        {
            window.request_animation_frame();
        }
        panels
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reversal_retains_velocity_and_reduced_motion_settles_immediately() {
        let mut t = Transition::default();
        let now = Instant::now();
        assert_eq!(t.progress(false, now, true), 0.);
        assert_eq!(t.progress(true, now, true), 0.);
        let mid = now + Duration::from_millis(40);
        let value = t.progress(true, mid, true);
        let velocity = t.velocity;
        assert!(value > 0. && value < 1. && velocity > 0.);
        assert_eq!(t.progress(false, mid, true), value);
        assert_eq!(t.velocity, velocity);
        assert_eq!(
            t.progress(false, mid + Duration::from_millis(250), true),
            0.
        );
        assert!(t.last.is_none());
        t.progress(true, mid + Duration::from_millis(300), true);
        assert_eq!(
            t.progress(true, mid + Duration::from_millis(310), false),
            1.
        );
        assert!(t.last.is_none());
        assert_eq!(t.velocity, 0.);
    }

    #[test]
    fn high_refresh_and_sparse_frames_take_the_same_path_without_overshoot() {
        let now = Instant::now();
        let sample = |step| {
            let mut t = Transition::default();
            t.progress(false, now, true);
            t.progress(true, now, true);
            let mut value = 0.;
            for ms in (step..=96).step_by(step as usize) {
                let next = t.progress(true, now + Duration::from_millis(ms), true);
                assert!((value..=1.).contains(&next));
                value = next;
            }
            assert_eq!(t.progress(true, now + Duration::from_millis(250), true), 1.);
            assert!(t.last.is_none());
            value
        };
        assert!((sample(8) - sample(16)).abs() < 0.00001);
        assert!((sample(16) - sample(96)).abs() < 0.00001);
    }

    #[test]
    fn first_frame_and_ordinary_redraws_never_restart_a_reveal() {
        let now = Instant::now();
        let mut reveal = Reveal::default();
        let files = View::Files {
            tab: 0,
            gallery: false,
        };
        let second = View::Files {
            tab: 1,
            gallery: false,
        };
        assert_eq!(reveal.opacity(files, now, true), 1.);
        assert!(reveal.start.is_none());
        let initial = reveal.opacity(second, now, true);
        assert!(initial < 1.);
        assert!(reveal.opacity(second, now + Duration::from_millis(60), true) > initial);
        assert_eq!(
            reveal.opacity(second, now + Duration::from_millis(140), true),
            1.
        );
        assert!(reveal.start.is_none());
        assert_eq!(reveal.opacity(View::Preview, now, false), 1.);
        assert!(reveal.start.is_none());
    }
}
