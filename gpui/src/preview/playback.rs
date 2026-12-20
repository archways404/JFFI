//! The native player presents frames without decoding them into GPUI images.
//! Only the transport needs to repaint as time passes.
use super::{Icon, tool, ui};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Sizable,
    slider::{Slider, SliderEvent, SliderState},
};
use std::{
    path::Path,
    time::{Duration, Instant},
};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos::Player;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::Player;

const UNPLAYABLE: &str = "This media couldn’t be played. Try Open file to use another player.";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Audio,
    Video,
}

impl Kind {
    pub fn from_extension(extension: &str) -> Option<Self> {
        match extension {
            "mp4" | "m4v" | "mov" | "qt" | "mpeg" | "mpg" | "mpe" | "m2ts" | "mkv" | "webm"
            | "avi" | "wmv" | "3gp" | "flv" | "vob" => Some(Self::Video),
            "mp3" | "m4a" | "m4b" | "aac" | "alac" | "wav" | "aif" | "aiff" | "aifc" | "ogg"
            | "oga" | "opus" | "flac" | "caf" | "wma" => Some(Self::Audio),
            _ => None,
        }
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
struct Snapshot {
    duration: f64,
    elapsed: f64,
    playing: bool,
    muted: bool,
}

impl Snapshot {
    fn normalized(mut self) -> Option<Self> {
        if !self.duration.is_finite() || self.duration <= 0. || !self.elapsed.is_finite() {
            return None;
        }
        self.elapsed = self.elapsed.clamp(0., self.duration);
        Some(self)
    }

    fn ended(self) -> bool {
        !self.playing && self.elapsed > 0. && self.elapsed >= self.duration - 0.05
    }

    fn seek_target(self, command: Command) -> Option<f64> {
        let target = match command {
            Command::Seek(value) => value,
            Command::Skip(delta) => self.elapsed + delta,
            _ => return None,
        };
        target.is_finite().then(|| target.clamp(0., self.duration))
    }
}

fn time_label(seconds: f64) -> String {
    let n = seconds as u64;
    if n < 3600 {
        format!("{}:{:02}", n / 60, n % 60)
    } else {
        format!("{}:{:02}:{:02}", n / 3600, n / 60 % 60, n % 60)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Command {
    Toggle,
    Mute,
    Seek(f64),
    Skip(f64),
}

impl Command {
    pub fn key(key: &Keystroke) -> Option<Self> {
        if key.modifiers.modified() {
            return None;
        }
        match key.key.as_str() {
            "k" => Some(Self::Toggle),
            "m" => Some(Self::Mute),
            "j" => Some(Self::Skip(-10.)),
            "l" => Some(Self::Skip(10.)),
            _ => None,
        }
    }
}

pub(super) struct Playback {
    kind: Kind,
    native: Option<Player>,
    state: Snapshot,
    waiting_since: Option<Instant>,
    slider: Entity<SliderState>,
    scrubbing: Option<f64>,
    refresh: Option<Task<()>>,
    _seek: Subscription,
}

impl Playback {
    pub fn open(
        path: &Path,
        kind: Kind,
        dialog_focus: FocusHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Entity<Self>, String> {
        let player = Player::new(path, kind, window)?;
        Ok(cx.new(|cx| {
            let slider = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.1));
            let seek = cx.subscribe_in(
                &slider,
                window,
                move |this: &mut Self, _, event, window, cx| match event {
                    SliderEvent::Change(value) => {
                        this.scrubbing = Some(value.start().into());
                        cx.notify();
                    }
                    SliderEvent::Release(value) => {
                        this.scrubbing = None;
                        this.command(Command::Seek(value.start().into()), window, cx);
                        // Pointer scrubbing shouldn't capture Space or the
                        // file navigation keys. Keep Tab navigation intact.
                        if !window.last_input_was_keyboard() {
                            dialog_focus.focus(window, cx);
                        }
                    }
                },
            );
            let mut playback = Self {
                kind,
                native: Some(player),
                state: Snapshot::default(),
                waiting_since: Some(Instant::now()),
                slider,
                scrubbing: None,
                refresh: None,
                _seek: seek,
            };
            playback.schedule(window, cx);
            playback
        }))
    }

    pub fn stop(&mut self) {
        self.refresh = None;
        self.native = None;
    }

    fn schedule(&mut self, window: &Window, cx: &mut Context<Self>) {
        let delay = if self.waiting_since.is_some() {
            35
        } else {
            120
        };
        self.refresh = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(delay))
                .await;
            let _ = this.update_in(cx, |this, window, cx| this.tick(window, cx));
        }));
    }

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(player) = &self.native else { return };
        match player
            .snapshot()
            .map(|state| state.and_then(Snapshot::normalized))
        {
            Ok(Some(state)) => {
                self.waiting_since = None;
                let old = std::mem::replace(&mut self.state, state);
                if state.playing {
                    self.schedule(window, cx);
                }
                if old == state {
                    return;
                }
                if old.duration != state.duration || old.elapsed != state.elapsed {
                    self.slider.update(cx, |slider, cx| {
                        if old.duration != state.duration {
                            slider.set_max(state.duration as f32, window, cx);
                        }
                        if self.scrubbing.is_none() {
                            slider.set_value(state.elapsed as f32, window, cx);
                        }
                    });
                }
            }
            Ok(None) => {
                // A slow seek can temporarily drop the engine's ready state
                // long after the file opened. Give each wait its own timeout.
                let start = self.waiting_since.get_or_insert_with(Instant::now);
                if start.elapsed() < Duration::from_secs(10) {
                    self.schedule(window, cx);
                    return;
                }
                self.stop();
            }
            Err(_) => self.stop(),
        }
        cx.notify();
    }

    pub fn command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        let Some(player) = &self.native else { return };
        let state = &mut self.state;
        if state.duration == 0. {
            return;
        }
        match command {
            Command::Toggle => {
                if state.ended() {
                    player.seek(0.);
                    state.elapsed = 0.;
                    self.slider.update(cx, |s, cx| s.set_value(0., window, cx));
                }
                state.playing = !state.playing;
                player.play(state.playing);
            }
            Command::Mute => {
                state.muted = !state.muted;
                player.mute(state.muted);
            }
            Command::Seek(_) | Command::Skip(_) => {
                let Some(position) = state.seek_target(command) else {
                    return;
                };
                state.elapsed = position;
                player.seek(state.elapsed);
                self.slider
                    .update(cx, |s, cx| s.set_value(state.elapsed as f32, window, cx));
            }
        }
        self.schedule(window, cx);
        cx.notify();
    }

    fn place(&mut self, children: Vec<Bounds<Pixels>>, window: &mut Window, _: &mut Context<Self>) {
        if let (Some(player), Some(bounds)) = (&self.native, children.first()) {
            player.place(*bounds, window);
        }
    }
}

impl Render for Playback {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state;
        let ready = state.duration > 0.;
        let root = div().size_full().flex().flex_col().gap_2();
        let muted = cx.theme().muted_foreground;
        if self.native.is_none() {
            return root
                .id("media-unavailable")
                .role(Role::Status)
                .aria_label(UNPLAYABLE)
                .items_center()
                .justify_center()
                .text_center()
                .text_color(muted)
                .child(svg().path(Icon::VideoOff.path()).size(ui(32.)))
                .child(UNPLAYABLE)
                .into_any_element();
        }
        let audio = self.kind == Kind::Audio;
        let screen = div()
            .on_children_prepainted(cx.processor(Self::place))
            .id("playback-surface")
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .when(!audio, |s| s.bg(rgb(0x000000)))
            .when(ready, |s| s.cursor_pointer())
            .on_click(cx.listener(|this, _, w, cx| this.command(Command::Toggle, w, cx)))
            .child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .text_color(muted)
                    .gap_3()
                    .when(audio, |s| {
                        s.child(
                            svg()
                                .path(Icon::AudioLines.path())
                                .size(ui(64.))
                                .text_color(cx.theme().primary),
                        )
                    })
                    .when(!ready, |s| s.child("Loading media…")),
            );
        let action = |id, icon, label, cmd| {
            tool(id, icon, label)
                .small()
                .disabled(!ready)
                .on_click(cx.listener(move |this, _, window, cx| this.command(cmd, window, cx)))
        };
        let (glyph, name) = if state.playing {
            (Icon::Pause, "Pause (K)")
        } else if state.ended() {
            (Icon::RotateCcw, "Replay (K)")
        } else {
            (Icon::Play, "Play (K)")
        };
        let time = |value| {
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(muted)
                .child(time_label(value))
        };
        let controls = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap_2()
            .child(action("media-play", glyph, name, Command::Toggle))
            .child(time(self.scrubbing.unwrap_or(state.elapsed)))
            .child(
                div().flex_1().min_w_0().mx_2().child(
                    Slider::new(&self.slider)
                        .disabled(!ready)
                        .accessibility_label("Playback position in seconds"),
                ),
            )
            .child(time(state.duration))
            .child(action(
                "media-mute",
                if state.muted {
                    Icon::VolumeX
                } else {
                    Icon::Volume2
                },
                if state.muted {
                    "Unmute (M)"
                } else {
                    "Mute (M)"
                },
                Command::Mute,
            ));
        root.child(screen).child(controls).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Keystroke, Snapshot, time_label};

    #[test]
    fn media_shortcuts_leave_close_navigation_and_app_shortcuts_alone() {
        for (key, command) in [
            ("k", Some(Command::Toggle)),
            ("j", Some(Command::Skip(-10.))),
            ("l", Some(Command::Skip(10.))),
            ("m", Some(Command::Mute)),
            ("space", None),
            ("escape", None),
            ("left", None),
            ("right", None),
            ("ctrl-k", None),
            ("cmd-m", None),
            ("shift-j", None),
            ("alt-l", None),
        ] {
            assert_eq!(Command::key(&Keystroke::parse(key).unwrap()), command);
        }
    }

    #[test]
    fn unavailable_times_do_not_reach_the_slider() {
        let state = Snapshot {
            duration: 60.,
            ..Default::default()
        };
        for duration in [0., -1., f64::INFINITY, f64::NAN] {
            assert!(Snapshot { duration, ..state }.normalized().is_none());
        }
        for elapsed in [f64::NEG_INFINITY, f64::NAN] {
            assert!(Snapshot { elapsed, ..state }.normalized().is_none());
            assert_eq!(state.seek_target(Command::Seek(elapsed)), None);
        }
        let start = Snapshot {
            elapsed: -0.5,
            ..state
        }
        .normalized()
        .unwrap();
        assert_eq!(start.elapsed, 0.);
        assert!(!start.ended());
        let end = Snapshot {
            elapsed: 61.,
            ..state
        }
        .normalized()
        .unwrap();
        assert_eq!(end.elapsed, state.duration);
        assert!(end.ended());
        assert!(
            !Snapshot {
                playing: true,
                ..end
            }
            .ended()
        );
    }

    #[test]
    fn seek_preserves_fractional_position_and_stops_at_each_end() {
        let state = Snapshot {
            duration: 15.,
            elapsed: 4.5,
            ..Default::default()
        };
        assert_eq!(state.seek_target(Command::Skip(-10.)), Some(0.));
        assert_eq!(state.seek_target(Command::Skip(10.)), Some(14.5));
        assert_eq!(state.seek_target(Command::Seek(19.2)), Some(15.));
        assert_eq!(state.seek_target(Command::Seek(3.2)), Some(3.2));
        assert_eq!(time_label(0.), "0:00");
        assert_eq!(time_label(59.99), "0:59");
        assert_eq!(time_label(60.), "1:00");
        assert_eq!(time_label(3723.), "1:02:03");
    }
}
