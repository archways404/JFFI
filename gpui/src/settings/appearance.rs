//! Appearance previews use the real theme and window backdrop. The saved look
//! stays separate so unrelated changes (such as zoom) cannot commit a draft.
mod controls;
#[cfg(test)]
mod tests;
mod welcome;

use super::{Appearance, Explorer, Preferences, SetupState};
use crate::view::Palette;
use gpui::{App, AppContext, Context, Window, rgb};
use gpui_component::slider::{SliderEvent, SliderState};
use serde::{Deserialize, Serialize};

pub(crate) const MAX_TRANSPARENCY: u8 = 40;

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Accent {
    Mint,
    Lagoon,
    Violet,
    Rose,
    Amber,
    #[default]
    #[serde(other)]
    Graphite,
}

impl Accent {
    const CHOICES: [Self; 6] = [
        Self::Graphite,
        Self::Mint,
        Self::Lagoon,
        Self::Violet,
        Self::Rose,
        Self::Amber,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Graphite => "Graphite",
            Self::Mint => "Mint",
            Self::Lagoon => "Lagoon",
            Self::Violet => "Violet",
            Self::Rose => "Rose",
            Self::Amber => "Amber",
        }
    }

    fn color(self, light: bool) -> u32 {
        let p = Palette::new(light);
        let color = match self {
            Self::Graphite => return p.accent,
            Self::Mint => p.mint(),
            Self::Lagoon => p.category_color("code"),
            Self::Violet => p.category_color("video"),
            Self::Rose => p.category_color("audio"),
            Self::Amber => p.category_color("archives"),
        };
        // Accent text also appears on the darker selected surface in light mode.
        if light {
            u32::from(rgb(color).blend(rgb(p.text).alpha(0.20))) >> 8
        } else {
            color
        }
    }
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Look {
    pub(super) appearance: Appearance,
    pub(super) accent: Accent,
    pub(super) frosted: bool,
    pub(super) opacity: u8,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            appearance: Appearance::Dark,
            accent: Accent::Graphite,
            frosted: true,
            opacity: 76,
        }
    }
}

impl Look {
    pub(super) fn normalize(&mut self) {
        if !(100 - MAX_TRANSPARENCY..100).contains(&self.opacity) {
            self.opacity = Self::default().opacity;
        }
    }

    fn transparency(self) -> u8 {
        100 - self.opacity
    }
}

impl Preferences {
    pub(super) fn look(&self) -> Look {
        self.preview.unwrap_or(self.look)
    }

    pub(crate) fn palette_for(&self, light: bool) -> Palette {
        let mut p = Palette::new(light);
        let look = self.look();
        p.accent = look.accent.color(light);
        // Keep secondary labels legible against a black or white desktop as
        // more of it shows through. Dark mode already has a contrast scrim.
        if look.frosted {
            p.transparency = look.transparency();
            let (threshold, span) = if light { (18, 30.) } else { (28, 26.) };
            let strength = f32::from(look.transparency().saturating_sub(threshold)) / span;
            if strength > 0. {
                p.muted = u32::from(rgb(p.muted).blend(rgb(p.text).alpha(strength))) >> 8;
            }
        }
        p
    }

    // Only the copy that was successfully written replaces the running draft.
    pub(super) fn for_setup(mut self, state: SetupState) -> Self {
        if state == SetupState::Drives {
            self.look = self.look();
            self.preview = None;
        }
        self.setup = state;
        self
    }
}

impl Explorer {
    pub(super) fn init_transparency(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let slider = cx.new(|_| {
            SliderState::new()
                .min(1.)
                .max(f32::from(MAX_TRANSPARENCY))
                .step(1.)
                .default_value(f32::from(self.settings.look().transparency()))
        });
        cx.subscribe_in(&slider, window, |this, _, event, window, cx| {
            let (value, dragging) = match event {
                SliderEvent::Change(value) => (value.start(), true),
                SliderEvent::Release(value) => (value.start(), false),
            };
            let amount = (value.round() as u8).clamp(1, MAX_TRANSPARENCY);
            this.update_look(dragging, window, cx, |look| look.opacity = 100 - amount);
        })
        .detach();
        self.settings.session.transparency = Some(slider);
    }

    pub(super) fn sync_transparency(&self, look: Look, window: &mut Window, cx: &mut App) {
        let value = f32::from(look.transparency());
        if let Some(slider) = &self.settings.session.transparency
            && slider.read(cx).value().start() != value
        {
            slider.update(cx, |slider, cx| slider.set_value(value, window, cx));
        }
    }

    fn update_look(
        &mut self,
        dragging: bool,
        window: &Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Look),
    ) {
        let mut next = *cx.global::<Preferences>();
        let mut look = next.look();
        change(&mut look);
        if self.customizing_appearance() || dragging {
            next.preview = (look != next.look).then_some(look);
            next.publish(window, cx);
        } else {
            self.change_preferences(window, cx, |p| {
                p.look = look;
                p.preview = None;
            });
        }
    }
}
