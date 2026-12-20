mod expansion;
mod metrics;
mod output;
mod panel;
mod performance;
#[cfg(windows)]
mod resources;
mod syntax;
pub(crate) use panel::ConsoleInsets;

use super::*;
use std::{
    collections::VecDeque,
    ffi::OsString,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    process::Output,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

const DEFAULT_HEIGHT: f32 = 248.;
struct ConsoleDivider;

fn panel_height(requested: f32, viewport: f32) -> f32 {
    let room = (viewport - 84.).max(0.);
    let max = (room * 0.6).min((room - 205.).max(124.));
    requested.clamp(160_f32.min(max), max)
}

const HISTORY: usize = 384;
const EVENT: usize = 16 * 1024;
const TAIL: usize = 128 * 1024;

static LOG: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
static CAPTURE: AtomicBool = AtomicBool::new(false);
static VERSION: AtomicU64 = AtomicU64::new(0);

pub(super) fn set_capture(enabled: bool) {
    CAPTURE.store(enabled, Ordering::Release);
    if !enabled && let Ok(mut log) = LOG.lock() {
        log.clear();
        VERSION.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn trace_level() -> Option<OsString> {
    cfg!(debug_assertions)
        .then(|| std::env::var_os("JFFI_TRACE").unwrap_or_else(|| "events".into()))
}

pub fn capture(action: &str, output: &Output) {
    if !CAPTURE.load(Ordering::Acquire) {
        return;
    }
    let Ok(mut log) = LOG.lock() else { return };
    // A worker might have been waiting for the lock when capture was disabled.
    if !CAPTURE.load(Ordering::Acquire) {
        return;
    }
    let time = chrono::Local::now().format("%H:%M:%S%.3f").to_string();
    for (stream, bytes) in [("stdout", &output.stdout), ("stderr", &output.stderr)] {
        if bytes.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes[..bytes.len().min(EVENT)]);
        let suffix = if bytes.len() > EVENT {
            " … [truncated]"
        } else {
            ""
        };
        log.push_back(format!(
            "{time}  {action}  {stream}  {}{suffix}",
            text.trim_end()
        ));
    }
    log.push_back(format!("{time}  {action}  {}", output.status));
    while log.len() > HISTORY {
        log.pop_front();
    }
    VERSION.fetch_add(1, Ordering::Relaxed);
}

fn tail(db: &Path) -> io::Result<String> {
    let mut file = match File::open(worker::side_file(db, ".sync-log")) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
        result => result?,
    };
    let start = file.metadata()?.len().saturating_sub(TAIL as u64);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(TAIL as u64).read_to_end(&mut bytes)?;
    let offset = if start > 0 {
        bytes.iter().position(|b| *b == b'\n').map_or(0, |i| i + 1)
    } else {
        0
    };
    Ok(String::from_utf8_lossy(&bytes[offset..]).into_owned())
}

#[derive(Default, Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Dock {
    Left,
    Right,
    #[default]
    #[serde(other)]
    Bottom,
}

impl Dock {
    pub(super) const ALL: [Self; 3] = [Self::Left, Self::Bottom, Self::Right];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Bottom => "Bottom",
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Source {
    #[default]
    Performance,
    Terminal,
    Engine,
    Sync,
    State,
    Errors,
}

impl Source {
    fn detailed(self) -> bool {
        matches!(self, Self::Terminal | Self::Engine | Self::Sync)
    }
}

#[derive(Default)]
pub(super) struct Console {
    pub(super) filter: Option<Entity<InputState>>,
    open: bool,
    height: Option<f32>,
    width: Option<f32>,
    wrap: Option<bool>,
    expansion: expansion::Expansion,
    poll: Option<Task<()>>,
    source: Source,
    sync: String,
    errors: VecDeque<String>,
    events: VecDeque<String>,
    previous_state: String,
    previous_error: Option<String>,
    performance: performance::Performance,
    output: output::OutputView,
}

impl Explorer {
    // Observe actual updates, including failures cleared before the console opens.
    // Never log search terms, paths or typed filenames in the UI trace.
    pub(super) fn record_console_state(&mut self) {
        let detailed = self.settings.developer_mode;
        let console = &mut self.settings.session.console;
        if console.previous_error != self.error {
            console.previous_error = self.error.clone();
            if let Some(error) = &self.error {
                console.errors.push_front(format!(
                    "{}  {error}",
                    chrono::Local::now().format("%H:%M:%S")
                ));
                console.errors.truncate(50);
                console.output.invalidate();
            }
        }
        if !detailed {
            return;
        }
        let state = format!(
            "root {:?} · depth {} · search {} · offset {} · rows {} · loading {} · operation {} · sync {}",
            self.query.root,
            self.query.trail.len(),
            self.query.searching(),
            self.query.offset,
            self.rows.len(),
            self.loading,
            self.operation.unwrap_or("idle"),
            self.sync
        );
        if state != console.previous_state {
            console.events.push_front(format!(
                "{}  GPUI  {state}",
                chrono::Local::now().format("%H:%M:%S%.3f")
            ));
            console.events.truncate(HISTORY);
            console.previous_state = state;
            console.output.invalidate();
        }
    }

    pub(crate) fn console_open(&self) -> bool {
        self.settings.session.console.open
    }

    pub(super) fn console_preferences_changed(
        &mut self,
        previous: Preferences,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = self.settings.preferences;
        if self.console_open()
            && (previous.console_dock != next.console_dock
                || previous.expand_console != next.expand_console
                || previous.zoom != next.zoom)
        {
            self.settings.session.console.fit_window(
                next.console_dock,
                next.expand_console,
                next.zoom,
                w,
                cx,
            );
        }
        if previous.developer_mode && !self.settings.developer_mode {
            let console = &mut self.settings.session.console;
            console.sync.clear();
            console.events.clear();
            console.previous_state.clear();
            console.output = Default::default();
            if console.source.detailed() {
                console.source = Source::State;
                console.poll = None;
            }
            if let Some(input) = &console.filter {
                input.update(cx, |input, cx| input.set_value("", w, cx));
            }
        }
    }

    fn leave_console_input(&self, window: &mut Window, cx: &mut App) {
        if self.console_filter_focused(window, cx) {
            if self.right_active
                && !self.section_open()
                && let Some(other) = &self.split
            {
                other.read(cx).focus.clone().focus(window, cx);
            } else {
                self.focus.focus(window, cx);
            }
        }
    }

    pub(crate) fn toggle_console(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_console_input(window, cx);
        let prefs = self.settings.preferences;
        let console = &mut self.settings.session.console;
        console.open = !console.open;
        console.fit_window(
            prefs.console_dock,
            prefs.expand_console,
            prefs.zoom,
            window,
            cx,
        );
        if !console.open {
            console.poll = None;
            console.performance.cancel();
            console.output = Default::default();
            console.sync.clear();
        } else {
            self.poll_console(window, cx);
        }
        cx.notify();
    }

    fn poll_console(&mut self, _window: &Window, cx: &mut Context<Self>) {
        let console = &mut self.settings.session.console;
        console.poll = None;
        #[cfg(windows)]
        if console.source == Source::Performance && self.bench.is_none() {
            console.poll = Some(Self::poll_resources(_window, cx));
            return;
        }
        if !console.source.detailed() || console.output.paused() {
            return;
        }
        let read_sync = console.source != Source::Engine;
        let read_engine = console.source != Source::Sync;
        let db = self.engine.db.clone();
        self.settings.session.console.poll = Some(cx.spawn(async move |this, cx| {
            let mut last_version = 0;
            loop {
                let sync = if read_sync {
                    let path = db.clone();
                    Some(
                        cx.background_spawn(async move {
                            tail(&path).unwrap_or_else(|e| format!("Cannot read sync log. {e}"))
                        })
                        .await,
                    )
                } else {
                    None
                };
                let version = VERSION.load(Ordering::Relaxed);
                if this
                    .update(cx, |this, cx| {
                        let console = &mut this.settings.session.console;
                        if read_engine && last_version != version
                            || sync.as_ref().is_some_and(|s| *s != console.sync)
                        {
                            if let Some(sync) = sync {
                                console.sync = sync;
                            }
                            last_version = version;
                            console.output.invalidate();
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(750))
                    .await;
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::{TAIL, fs, tail, worker};
    #[test]
    fn console_resize_keeps_an_explorer_area_and_a_visible_header() {
        assert_eq!(super::panel_height(140., 720.), 160.);
        assert_eq!(super::panel_height(248., 720.), 248.);
        assert!(super::panel_height(1000., 720.) < 400.);
        assert_eq!(super::panel_height(248., 80.), 0.);
        assert!(super::panel_height(248., 480. / 1.4) <= 124.);
    }

    #[test]
    fn bounded_sync_tail_skips_incomplete_records() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("index.sqlite");
        assert_eq!(tail(&db).unwrap(), "");
        fs::write(
            worker::side_file(&db, ".sync-log"),
            format!("{}\nlast\n", "x".repeat(TAIL)),
        )
        .unwrap();
        assert_eq!(tail(&db).unwrap(), "last\n");
    }
}
