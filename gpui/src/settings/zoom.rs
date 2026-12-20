use super::Explorer;
use gpui::{Context, KeyDownEvent, Keystroke, Pixels, Rems, Window, px, rems};
use serde::{Deserialize, Serialize};

// Keep layout and saved column widths in the original 16-point design units.
// GPUI resolves rems using the theme's font size. Native pointer coordinates
// and virtual list offsets need the same conversion in the other direction.
const BASE: f32 = 16.;

pub(crate) const fn ui(units: f32) -> Rems {
    rems(units / BASE)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Zoom(u8);

impl Default for Zoom {
    fn default() -> Self {
        Self(90)
    }
}

impl<'de> Deserialize<'de> for Zoom {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // A bad zoom setting must not discard the rest of the profile.
        let value = serde_json::Value::deserialize(d)?;
        Ok(value
            .as_u64()
            .and_then(|n| u8::try_from(n).ok())
            .filter(|n| (Self::MIN..=Self::MAX).contains(n) && n % Self::STEP == 0)
            .map(Self)
            .unwrap_or_default())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ZoomAction {
    Out,
    Reset,
    In,
}

impl Zoom {
    const MIN: u8 = 70;
    const MAX: u8 = 140;
    const STEP: u8 = 10;

    pub(super) fn percent(self) -> u8 {
        self.0
    }

    pub(super) fn changed(self, action: ZoomAction) -> Self {
        match action {
            ZoomAction::Out => Self((self.0 - Self::STEP).max(Self::MIN)),
            ZoomAction::Reset => Self::default(),
            ZoomAction::In => Self((self.0 + Self::STEP).min(Self::MAX)),
        }
    }

    pub(crate) fn rem_size(self) -> Pixels {
        px(self.scale(BASE))
    }

    pub(crate) fn scale(self, units: f32) -> f32 {
        units * (f32::from(self.0) / 100.)
    }

    pub(crate) fn units(self, pixels: f32) -> f32 {
        pixels / self.scale(1.)
    }
}

fn shortcut(key: &Keystroke, mac: bool) -> Option<ZoomAction> {
    let m = key.modifiers;
    if (m.platform, m.control) != (mac, !mac) || m.alt || m.function {
        return None;
    }
    match key.key.as_str() {
        // US layouts share the plus key with equals. Other layouts have a
        // dedicated plus key, and GPUI may already have consumed Shift.
        "+" | "=" => Some(ZoomAction::In),
        "-" if !m.shift => Some(ZoomAction::Out),
        "0" if !m.shift => Some(ZoomAction::Reset),
        _ => None,
    }
}

impl Explorer {
    pub(super) fn change_zoom_level(
        &mut self,
        action: ZoomAction,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.change_preferences(window, cx, |p| p.zoom = p.zoom.changed(action));
    }

    // Capture once on the window's outer explorer, before text fields and
    // either pane can consume the shortcut or change focus.
    pub(crate) fn zoom_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(action) = shortcut(&event.keystroke, cfg!(target_os = "macos")) else {
            return;
        };
        cx.stop_propagation();
        window.prevent_default();
        if !event.is_held {
            self.change_zoom_level(action, window, cx);
            if !self.settings.open && !self.setting_up() && !self.pane_overlay() {
                let zoom = cx.global::<super::Preferences>().zoom;
                self.inform(format!("Interface zoom {}%", zoom.percent()), cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{Preferences, SetupState};
    use gpui::Modifiers;

    #[test]
    fn primary_modifier_zooms_without_stealing_other_commands() {
        for mac in [true, false] {
            let key = |name: &str, shift: bool| Keystroke {
                key: name.to_owned(),
                key_char: None,
                modifiers: Modifiers {
                    platform: mac,
                    control: !mac,
                    shift,
                    ..Default::default()
                },
            };
            for name in ["+", "="] {
                for shift in [false, true] {
                    assert_eq!(shortcut(&key(name, shift), mac), Some(ZoomAction::In));
                }
            }
            assert_eq!(shortcut(&key("-", false), mac), Some(ZoomAction::Out));
            assert_eq!(shortcut(&key("0", false), mac), Some(ZoomAction::Reset));
            for name in ["+", "-", "0"] {
                let mut k = key(name, false);
                assert_eq!(shortcut(&k, !mac), None);
                k.modifiers.alt = true;
                assert_eq!(shortcut(&k, mac), None);
                k.modifiers = Modifiers::default();
                assert_eq!(shortcut(&k, mac), None);
            }
            assert_eq!(shortcut(&key("0", true), mac), None);
            assert_eq!(shortcut(&key("g", false), mac), None);
        }
    }

    #[test]
    fn zoom_is_bounded_and_layout_conversions_agree() {
        let mut zoom = Zoom::default();
        assert_eq!(zoom.percent(), 90);
        for _ in 0..20 {
            zoom = zoom.changed(ZoomAction::Out);
        }
        assert_eq!(zoom.percent(), Zoom::MIN);
        for _ in 0..20 {
            let width = ui(206.) * zoom.rem_size();
            assert!((zoom.units(width.into()) - 206.).abs() < 0.001);
            assert!((width - px(zoom.scale(206.))).abs() < px(0.001));
            zoom = zoom.changed(ZoomAction::In);
        }
        assert_eq!(zoom.percent(), Zoom::MAX);
        assert_eq!(zoom.changed(ZoomAction::Reset), Zoom::default());
    }

    #[test]
    fn zoom_round_trips_and_invalid_values_leave_the_profile_intact() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("index.sqlite");
        for value in ["null", "-1", "0", "999", "99", "1.5", "\"huge\""] {
            let json = format!(r#"{{"setup":"complete","compact":true,"zoom":{value}}}"#);
            std::fs::write(dir.path().join("config.json"), json).unwrap();
            let prefs = Preferences::load(&db);
            assert!(prefs.compact && prefs.setup == SetupState::Complete);
            assert_eq!(prefs.zoom, Zoom::default());
        }
        let mut prefs = Preferences::load(&db);
        prefs.zoom = prefs.zoom.changed(ZoomAction::Out);
        prefs.save(&db).unwrap();
        assert_eq!(Preferences::load(&db).zoom.percent(), 80);
    }
}
