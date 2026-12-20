mod appearance;
mod console;
mod panel;
mod power;
mod system;
mod zoom;

use crate::{Engine, Explorer, worker};
use gpui::{prelude::*, *};
use gpui_component::{
    Disableable, Selectable, Theme, ThemeMode,
    button::Button,
    input::{Input, InputEvent, InputState},
};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path, time::Duration};

use appearance::Look;
pub(crate) use appearance::MAX_TRANSPARENCY;
pub(crate) use console::{ConsoleInsets, Dock};
pub use console::{capture, trace_level};
pub use system::handle_login;
pub(crate) use zoom::{Zoom, ui};

const LIMITS: [u32; 7] = [0, 30, 60, 120, 144, 240, 360];

#[derive(Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
enum Appearance {
    System,
    Light,
    #[default]
    #[serde(other)]
    Dark,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Page {
    #[default]
    Appearance,
    Split,
    Performance,
    System,
    Indexing,
    Developer,
}

#[derive(Default)]
struct Session {
    page: Page,
    login: Option<bool>,
    login_busy: bool,
    login_error: Option<String>,
    checking: bool,
    result: Option<String>,
    save_error: Option<String>,
    console: console::Console,
    transparency: Option<Entity<gpui_component::slider::SliderState>>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Settings {
    #[serde(skip)]
    pub open: bool,
    preferences: Preferences,
    #[serde(skip)]
    session: Session,
}

// Panes read their snapshot directly. Edits always start from the app's latest copy.
impl std::ops::Deref for Settings {
    type Target = Preferences;

    fn deref(&self) -> &Preferences {
        &self.preferences
    }
}

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SetupState {
    #[default]
    New,
    Drives,
    Indexing,
    Complete,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    #[serde(skip)]
    pub light: bool,
    #[serde(skip)]
    on_battery: Option<bool>,
    #[serde(skip)]
    unsaved: bool,
    pub(crate) setup: SetupState,
    pub(crate) folder_icon: crate::view::FolderIcon,
    pub(crate) zoom: Zoom,
    pub start_dashboard: bool,
    pub remember_files: bool,
    pub thumbnails: bool,
    pub compact: bool,
    pub reduce_motion: bool,
    developer_mode: bool,
    console_dock: console::Dock,
    pub(crate) expand_console: bool,
    #[serde(flatten)]
    look: Look,
    // A zoom change or power notification must never persist an unfinished preview.
    #[serde(skip)]
    preview: Option<Look>,
    plugged_in: u32,
    battery: u32,
}

impl Global for Preferences {}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            light: false,
            on_battery: None,
            unsaved: false,
            setup: SetupState::New,
            folder_icon: Default::default(),
            zoom: Zoom::default(),
            start_dashboard: false,
            remember_files: true,
            thumbnails: true,
            compact: false,
            reduce_motion: false,
            developer_mode: cfg!(debug_assertions),
            console_dock: console::Dock::default(),
            expand_console: true,
            look: Look::default(),
            preview: None,
            plugged_in: 0,
            battery: 60,
        }
    }
}

impl Preferences {
    fn load(db: &Path) -> Self {
        let path = db.with_file_name("config.json");
        // Also recognize profiles copied from earlier GPUI builds.
        let mut settings: Self = fs::read(&path)
            .or_else(|e| match e.kind() {
                std::io::ErrorKind::NotFound => fs::read(worker::side_file(db, ".settings.json")),
                _ => Err(e),
            })
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        if !path.exists() && worker::side_file(db, ".drive-setup-completed").exists() {
            settings.setup = SetupState::Complete;
        }
        if !LIMITS.contains(&settings.plugged_in) {
            settings.plugged_in = 0;
        }
        if !LIMITS.contains(&settings.battery) {
            settings.battery = 60;
        }
        settings.light = settings.look.appearance == Appearance::Light;
        settings.look.normalize();
        settings
    }

    fn save(&self, db: &Path) -> std::io::Result<()> {
        let path = db.with_file_name("config.json");
        let temp = tempfile::Builder::new()
            .prefix(".jffi-config-")
            .tempfile_in(path.parent().unwrap_or(Path::new(".")))?;
        serde_json::to_writer_pretty(temp.as_file(), self)?;
        temp.persist(path)?;
        Ok(())
    }

    pub fn frame_limit(&self) -> u32 {
        if self.on_battery == Some(true) {
            self.battery
        } else {
            self.plugged_in
        }
    }

    fn power_label(&self) -> String {
        let source = match self.on_battery {
            Some(true) => "On battery",
            Some(false) => "Plugged in",
            None => "Power source unavailable (plugged-in profile)",
        };
        format!("{source}  ·  {}", limit_label(self.frame_limit()))
    }

    fn resolve_appearance(&mut self, system: WindowAppearance) {
        self.light = match self.look().appearance {
            Appearance::System => matches!(
                system,
                WindowAppearance::Light | WindowAppearance::VibrantLight
            ),
            Appearance::Light => true,
            Appearance::Dark => false,
        };
    }

    pub(crate) fn window_alpha(&self) -> u32 {
        if !self.look().frosted {
            return 255;
        }
        let opacity = u32::from(self.look().opacity.min(100));
        // Dark mode adds a 25% scrim. Keep quarter-percent precision until
        // rounding to the nearest eight-bit alpha so no slider steps repeat.
        let density = if self.light {
            4 * opacity
        } else {
            100 + 3 * opacity
        };
        (density * 255 + 200) / 400
    }

    pub(crate) fn popup_alpha(&self) -> u32 {
        // The system blurs the desktop, but a popup also covers sharp text
        // inside our own window. Let less of that lettering show through.
        255 - (255 - self.window_alpha()) * 2 / 5
    }

    fn publish(&mut self, window: &Window, cx: &mut App) {
        self.resolve_appearance(window.appearance());
        let previous = cx.try_global::<Self>().copied();
        if previous == Some(*self) {
            return;
        }
        if previous.is_none_or(|old| old.developer_mode != self.developer_mode) {
            console::set_capture(self.developer_mode);
        }
        if previous.is_none_or(|old| {
            old.light != self.light
                || old.look().accent != self.look().accent
                || old.zoom != self.zoom
                || old.window_alpha() != self.window_alpha()
        }) {
            let mode = if self.light {
                ThemeMode::Light
            } else {
                ThemeMode::Dark
            };
            if Theme::global(cx).mode != mode {
                Theme::change(mode, None, cx);
            }
            crate::view::apply_theme(self, cx);
        }
        cx.set_global(*self);
    }

    fn watch_power(cx: &App) {
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let battery = cx
                    .background_spawn(async { power::platform_power_source() })
                    .await;
                let Some(previous) = cx.try_read_global::<Self, _>(|prefs, _| prefs.on_battery)
                else {
                    break;
                };
                if previous != battery {
                    cx.update(|cx| cx.global_mut::<Self>().on_battery = battery);
                }
            }
        })
        .detach();
    }
}

impl Settings {
    pub(crate) fn shared(db: &Path, cx: &App) -> Self {
        let preferences = cx.try_global::<Preferences>().copied().unwrap_or_else(|| {
            let mut preferences = Preferences::load(db);
            preferences.on_battery = power::platform_power_source();
            preferences
        });
        let mut settings = Self {
            preferences,
            ..Self::default()
        };
        if !cx.has_global::<Preferences>() && !db.with_file_name("config.json").exists() {
            settings.session.save_error = preferences
                .save(db)
                .err()
                .map(|e| format!("Couldn’t create config.json. {e}"));
        }
        settings
    }

    pub(crate) fn apply(&mut self, window: &mut Window, cx: &mut App) {
        self.preferences.publish(window, cx);
        crate::icon::apply(window, self.light);
        self.apply_background(window);
    }

    fn edit(
        &mut self,
        db: &Path,
        current: Preferences,
        change: impl FnOnce(&mut Preferences),
    ) -> Option<Preferences> {
        let mut next = current;
        change(&mut next);
        if next == current && !current.unsaved {
            return None;
        }
        self.session.save_error = next
            .save(db)
            .err()
            .map(|e| format!("Could not save preferences. {e}"));
        next.unsaved = self.session.save_error.is_some();
        Some(next)
    }

    fn receive(&mut self, next: Preferences) -> bool {
        let background_changed = self.look().frosted != next.look().frosted;
        if !next.unsaved {
            self.session.save_error = None;
        }
        self.preferences = next;
        background_changed
    }

    fn apply_background(&self, window: &Window) {
        window.set_background_appearance(if self.look().frosted {
            WindowBackgroundAppearance::Blurred
        } else {
            WindowBackgroundAppearance::Opaque
        });
    }
}

fn limit_label(value: u32) -> String {
    if value == 0 {
        "Match display".into()
    } else {
        format!("{value} FPS")
    }
}

impl Explorer {
    pub(crate) fn save_setup(
        &mut self,
        state: SetupState,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let mut prefs = cx.global::<Preferences>().for_setup(state);
        prefs
            .save(&self.engine.db)
            .map_err(|e| format!("Couldn’t save setup. {e}"))?;
        prefs.unsaved = false;
        self.settings.receive(prefs);
        cx.set_global(prefs);
        Ok(())
    }

    pub(crate) fn init_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.secondary {
            if !cx.has_global::<Preferences>() {
                Preferences::watch_power(cx);
            }
            self.settings.apply(window, cx);
        }
        self.init_transparency(window, cx);
        cx.observe_global_in::<Preferences>(window, |this, window, cx| {
            let next = *cx.global::<Preferences>();
            if this.settings.zoom != next.zoom || this.settings.compact != next.compact {
                this.remember_listing_position(None);
            }
            if !this.secondary && this.settings.light != next.light {
                crate::icon::apply(window, next.light);
            }
            this.sync_transparency(next.look(), window, cx);
            let previous = this.settings.preferences;
            let background_changed = this.settings.receive(next);
            if !this.secondary {
                this.console_preferences_changed(previous, window, cx);
            }
            if !this.secondary && background_changed {
                this.settings.apply_background(window);
            }
            cx.notify();
        })
        .detach();
        if self.secondary {
            return;
        }
        cx.observe_window_appearance(window, |_, window, cx| {
            let mut preferences = *cx.global::<Preferences>();
            if preferences.look().appearance == Appearance::System {
                preferences.publish(window, cx);
            }
        })
        .detach();
        cx.observe_self(|this, _| this.record_console_state())
            .detach();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter output"));
        cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.reset_console_scroll();
                cx.notify();
            }
        })
        .detach();
        self.settings.session.console.filter = Some(input);
    }

    fn change_preferences(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Preferences),
    ) {
        if let Some(mut next) =
            self.settings
                .edit(&self.engine.db, *cx.global::<Preferences>(), change)
        {
            next.publish(window, cx);
            cx.notify();
        }
    }

    pub(crate) fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.dashboard.open = false;
        self.storage.hide();
        self.select_settings_page(Page::Appearance, cx);
    }

    fn select_settings_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if page == Page::Indexing {
            self.open_drives(cx);
            return;
        }
        self.drives.open = false;
        self.settings.open = true;
        self.settings.session.page = page;
        if page == Page::System {
            self.read_login(None, cx);
        }
        cx.notify();
    }

    pub(crate) fn close_settings(&mut self, cx: &mut Context<Self>) {
        self.settings.open = false;
        self.close_drives(cx);
    }

    pub(crate) fn read_login(&mut self, enabled: Option<bool>, cx: &mut Context<Self>) {
        if self.settings.session.login_busy {
            return;
        }
        self.settings.session.login_busy = true;
        self.settings.session.login_error = None;
        let task = cx.background_spawn(async move { system::login(enabled) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let s = &mut this.settings.session;
                s.login_busy = false;
                match result {
                    Ok(value) => s.login = Some(value),
                    Err(e) => s.login_error = Some(format!("Could not access login settings. {e}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn check_button(&self, id: &'static str, cx: &mut Context<Self>) -> Button {
        let busy = self.settings.session.checking;
        crate::view::tool(id, gpui_kit_assets::IconName::Play, "Run engine check")
            .disabled(busy)
            .on_click(cx.listener(|this, _, _, cx| {
                this.settings.session.checking = true;
                this.settings.session.result = None;
                let task = cx.background_spawn(async { system::check() });
                cx.spawn(async move |this, cx| {
                    let result = task
                        .await
                        .unwrap_or_else(|e| format!("Engine check failed. {e}"));
                    let _ = this.update(cx, |this, cx| {
                        this.settings.session.result = Some(result);
                        this.settings.session.checking = false;
                        cx.notify();
                    });
                })
                .detach();
                cx.notify();
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Appearance, Engine, Page, Preferences, Settings, SetupState, WindowAppearance, fs, worker,
    };

    #[test]
    fn setup_and_preferences_share_one_profile_config_across_launches() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("JFFI");
        let engine = Engine::with_profile(Some(&profile)).unwrap();
        let db = engine.db;
        assert_eq!(db, profile.join("index.sqlite"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&profile).unwrap().permissions().mode() & 0o077,
                0
            );
        }
        let mut prefs = Preferences::load(&db);
        assert!(prefs.setup == SetupState::New);
        prefs.compact = true;
        for state in [
            SetupState::Drives,
            SetupState::Indexing,
            SetupState::Complete,
        ] {
            prefs.setup = state;
            prefs.save(&db).unwrap();
            let reloaded = Preferences::load(&db);
            assert!(reloaded.setup == state && reloaded.compact);
        }
        assert!(profile.join("config.json").is_file());
        assert_eq!(fs::read_dir(profile).unwrap().count(), 1);
    }

    #[test]
    fn older_setup_marker_only_applies_before_config_is_created() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("index.sqlite");
        fs::write(worker::side_file(&db, ".drive-setup-completed"), []).unwrap();
        assert!(Preferences::load(&db).setup == SetupState::Complete);
        Preferences::default().save(&db).unwrap();
        assert!(Preferences::load(&db).setup == SetupState::New);
    }

    #[test]
    fn popups_follow_the_window_tint_and_become_solid_when_frost_is_off() {
        for light in [false, true] {
            let mut last = 0;
            for opacity in [62, 76, 90] {
                let mut prefs = Preferences {
                    light,
                    look: super::Look {
                        opacity,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let popup = prefs.popup_alpha();
                assert!(popup > last && popup > prefs.window_alpha() && popup < 255);
                last = popup;
                prefs.look.frosted = false;
                assert_eq!(prefs.window_alpha(), 255);
                assert_eq!(prefs.popup_alpha(), 255);
            }
        }
    }

    #[test]
    fn glass_defaults_and_persisted_choices() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("index.sqlite");
        let mut settings = Preferences::load(&db);
        assert!(settings.look.frosted && settings.look.appearance == Appearance::Dark);
        assert_eq!(settings.look.opacity, 76);
        assert_eq!(settings.folder_icon, crate::view::FolderIcon::Automatic);
        settings.folder_icon = crate::view::FolderIcon::Images;
        settings.look.opacity = 62;
        settings.look.frosted = false;
        settings.look.appearance = Appearance::System;
        settings.save(&db).unwrap();
        let saved = Preferences::load(&db);
        assert!(!saved.look.frosted && saved.look.appearance == Appearance::System);
        assert_eq!(saved.look.opacity, 62);
        assert_eq!(saved.folder_icon, crate::view::FolderIcon::Images);
    }

    #[test]
    fn only_preferences_survive_restart() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("index.sqlite");
        let mut settings = Settings {
            open: true,
            ..Settings::default()
        };
        settings.session.result = Some("sensitive diagnostic".into());
        let next = settings
            .edit(&db, Preferences::default(), |p| {
                p.look.appearance = Appearance::Light;
                p.light = true;
                p.thumbnails = false;
                p.compact = true;
                p.developer_mode = true;
                p.console_dock = super::Dock::Right;
                p.expand_console = false;
                p.battery = 30;
                p.plugged_in = 144;
                p.on_battery = Some(true);
            })
            .unwrap();
        settings.receive(next);
        assert!(settings.session.save_error.is_none());
        let json = fs::read(db.with_file_name("config.json")).unwrap();
        let value = serde_json::from_slice::<serde_json::Value>(&json).unwrap();
        assert_eq!(serde_json::to_value(&settings).unwrap(), value);
        assert_eq!(
            value,
            serde_json::json!({
                "setup": "new", "folder_icon": "automatic", "thumbnails": false,
                "zoom": 90, "start_dashboard": false, "remember_files": true, "compact": true, "reduce_motion": false,
                "developer_mode": true, "console_dock": "right", "expand_console": false,
                "frosted": true, "opacity": 76, "appearance": "Light", "accent": "graphite",
                "plugged_in": 144, "battery": 30
            })
        );
        let mut saved = Preferences::load(&db);
        assert!(saved.compact && saved.light && !saved.thumbnails);
        assert!(saved.developer_mode && !saved.expand_console);
        assert_eq!(saved.console_dock, super::Dock::Right);
        assert_eq!(saved.on_battery, None);
        assert_eq!(saved.frame_limit(), 144);
        saved.on_battery = Some(true);
        assert_eq!(saved.frame_limit(), 30);
    }

    #[test]
    fn panes_share_preferences_and_power_but_keep_their_session() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("index.sqlite");
        let mut first = Settings {
            open: true,
            ..Settings::default()
        };
        first.session.page = Page::Performance;
        first.session.result = Some("local check".into());
        let mut peer = Settings::default();
        let mut current = first
            .edit(&db, Preferences::default(), |p| {
                p.look.appearance = Appearance::System;
                p.look.frosted = false;
                p.look.opacity = 90;
                p.reduce_motion = true;
                p.thumbnails = false;
                p.battery = 30;
                p.plugged_in = 120;
            })
            .unwrap();
        current.resolve_appearance(WindowAppearance::VibrantLight);
        // A second edit can arrive before the first notification reaches the peer.
        current = peer.edit(&db, current, |p| p.compact = true).unwrap();
        for pane in [&mut first, &mut peer] {
            assert!(pane.receive(current));
            assert!(pane.compact && pane.light && pane.reduce_motion);
            assert!(!pane.look.frosted && !pane.thumbnails);
            assert_eq!(pane.look.opacity, 90);
            assert_eq!(pane.frame_limit(), 120);
        }
        current.on_battery = Some(true);
        current.resolve_appearance(WindowAppearance::Dark);
        for pane in [&mut first, &mut peer] {
            assert!(!pane.receive(current));
            assert!(!pane.light);
            assert_eq!(pane.frame_limit(), 30);
        }
        assert!(first.open && first.session.page == Page::Performance);
        assert_eq!(first.session.result.as_deref(), Some("local check"));
        assert!(!peer.open && peer.session.page == Page::Appearance);
        assert!(peer.session.result.is_none());
    }

    #[test]
    fn unchanged_edits_skip_writes_unless_a_save_needs_retrying() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("missing/index.sqlite");
        let mut settings = Settings::default();
        let current = Preferences::default();
        assert!(settings.edit(&db, current, |p| p.compact = false).is_none());
        assert!(settings.session.save_error.is_none());
        let next = settings.edit(&db, current, |p| p.compact = true).unwrap();
        let mut peer = Settings::default();
        settings.receive(next);
        peer.receive(next);
        assert!(settings.compact && settings.session.save_error.is_some());
        assert!(peer.compact && peer.session.save_error.is_none());
        fs::create_dir(db.parent().unwrap()).unwrap();
        let saved = peer.edit(&db, next, |p| p.compact = true).unwrap();
        settings.receive(saved);
        assert!(settings.session.save_error.is_none());
        assert!(Preferences::load(&db).compact);
        assert!(settings.edit(&db, saved, |p| p.compact = true).is_none());
    }

    #[test]
    fn older_files_keep_supported_choices_and_default_invalid_values() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("index.sqlite");
        fs::write(
            worker::side_file(&db, ".settings.json"),
            r#"{"battery":999,"plugged_in":120,"opacity":255,"appearance":"Light","light":false}"#,
        )
        .unwrap();
        let saved = Preferences::load(&db);
        assert!(saved.light && !saved.compact && saved.thumbnails);
        assert_eq!(saved.look.opacity, 76);
        assert_eq!(saved.battery, 60);
        assert_eq!(saved.plugged_in, 120);
    }
}
