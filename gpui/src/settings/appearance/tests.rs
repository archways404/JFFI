use super::{Accent, Appearance, Look, MAX_TRANSPARENCY, Preferences, SetupState};
use crate::view::Palette;
use gpui::{Rgba, WindowAppearance, rgb};

#[test]
fn preview_is_live_but_only_continue_commits_it() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.sqlite");
    let draft = Look {
        appearance: Appearance::System,
        accent: Accent::Violet,
        opacity: 73,
        frosted: true,
    };
    let mut prefs = Preferences {
        preview: Some(draft),
        compact: true,
        ..Default::default()
    };
    prefs.resolve_appearance(WindowAppearance::VibrantLight);
    assert!(prefs.light);
    assert_eq!(prefs.window_alpha(), 73 * 255 / 100);
    assert_eq!(prefs.palette_for(true).accent, Accent::Violet.color(true));
    prefs.resolve_appearance(WindowAppearance::VibrantDark);
    assert!(!prefs.light);
    assert_eq!(prefs.window_alpha(), 203); // 73% opacity with the dark scrim.
    // Saving another preference in the middle of setup must omit the draft.
    prefs.save(&db).unwrap();
    let first = Preferences::load(&db);
    assert!(first.look == Look::default() && first.setup == SetupState::New && first.compact);
    let next = prefs.for_setup(SetupState::Drives);
    assert!(next.preview.is_none() && next.look == draft);
    assert!(next.save(&dir.path().join("missing/index.sqlite")).is_err());
    assert!(prefs.preview == Some(draft) && prefs.setup == SetupState::New);
    next.save(&db).unwrap();
    let second = Preferences::load(&db);
    assert!(second.setup == SetupState::Drives && second.look == draft && second.compact);
    let later = second.for_setup(SetupState::Complete);
    later.save(&db).unwrap();
    assert!(Preferences::load(&db).look == draft);
}

#[test]
fn each_step_of_the_transparency_slider_changes_the_window_tint() {
    for light in [false, true] {
        let mut prefs = Preferences {
            light,
            ..Default::default()
        };
        let mut previous = 255;
        for amount in 1..=MAX_TRANSPARENCY {
            prefs.look.opacity = 100 - amount;
            let alpha = prefs.window_alpha();
            assert!(alpha < previous, "light={light}, transparency={amount}");
            let visible = f32::from(amount) / 100. * if light { 1. } else { 0.75 };
            assert_eq!(alpha, ((1. - visible) * 255.).round() as u32);
            previous = alpha;
        }
    }
}

#[test]
fn disabling_glass_keeps_the_custom_amount_across_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.sqlite");
    let mut prefs = Preferences::default();
    for amount in 1..=MAX_TRANSPARENCY {
        prefs.look.opacity = 100 - amount;
        prefs.look.frosted = false;
        prefs.save(&db).unwrap();
        let mut saved = Preferences::load(&db);
        assert_eq!(saved.window_alpha(), 255);
        saved.look.frosted = true;
        assert_eq!(saved.look.transparency(), amount);
        assert!(saved.window_alpha() < 255);
    }
}

#[test]
fn old_profiles_and_unknown_accents_retain_their_other_choices() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.sqlite");
    for extra in ["", r#","accent":"future-color""#] {
        for opacity in [62, 76, 90] {
            std::fs::write(dir.path().join("config.json"), format!(
                r#"{{"setup":"complete","appearance":"Light","opacity":{opacity},"frosted":false,"compact":true{extra}}}"#,
            )).unwrap();
            let saved = Preferences::load(&db);
            assert!(saved.setup == SetupState::Complete && saved.compact && saved.light);
            assert!(!saved.look.frosted && saved.look.accent == Accent::Graphite);
            assert_eq!(saved.look.opacity, opacity);
        }
    }
}

fn contrast(a: Rgba, b: Rgba) -> f32 {
    let luminance = |color: Rgba| {
        let linear = |c: f32| {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn all_accents_are_distinct_and_readable_on_controls_in_both_modes() {
    for light in [false, true] {
        let base = Palette::new(light);
        let mut colors = std::collections::HashSet::new();
        assert_eq!(base.accent, Accent::Graphite.color(light));
        for accent in Accent::CHOICES {
            let mut prefs = Preferences::default();
            prefs.look.accent = accent;
            let p = prefs.palette_for(light);
            assert!(colors.insert(p.accent));
            for (fg, bg) in [
                (rgb(p.accent), rgb(p.base)),
                (rgb(p.accent), rgb(p.select)),
                (rgb(p.base), p.accent_hover()),
                (rgb(p.text), rgb(p.base).blend(p.file_selection())),
            ] {
                let ratio = contrast(fg, bg);
                assert!(
                    ratio >= 4.5,
                    "{} light={light}, {fg:?} on {bg:?} = {ratio}",
                    accent.label()
                );
            }
        }
    }
}

#[test]
fn file_action_icons_stay_distinct_on_opaque_and_frosted_windows() {
    use gpui_kit_assets::IconName as Icon;
    for light in [false, true] {
        let desktop = if light { gpui::black() } else { gpui::white() };
        for amount in 0..=MAX_TRANSPARENCY {
            let mut prefs = Preferences {
                light,
                ..Default::default()
            };
            prefs.look.frosted = amount != 0;
            prefs.look.opacity = 100 - amount;
            let p = prefs.palette_for(light);
            let base =
                Rgba::from(desktop).blend(rgb(p.base).alpha(prefs.window_alpha() as f32 / 255.));
            let trash = p.action_color(Icon::Trash).unwrap();
            assert!(trash.r > trash.g && trash.r > trash.b);
            for icon in [
                Icon::FolderPlus,
                Icon::FilePlus,
                Icon::Scissors,
                Icon::Copy,
                Icon::Clipboard,
                Icon::ArrowRightToLine,
                Icon::Pencil,
                Icon::Pin,
                Icon::ListFilter,
                Icon::ListChecks,
                Icon::ChartPie,
                Icon::ArrowUpDown,
                Icon::Columns3,
                Icon::Trash,
            ] {
                let color = p.action_color(icon).unwrap();
                if !matches!(icon, Icon::Trash) {
                    assert_ne!(color, trash);
                }
                let highlights = p.action_highlights(icon);
                assert_eq!(
                    highlights.is_some(),
                    matches!(icon, Icon::FolderPlus | Icon::FilePlus | Icon::Trash)
                );
                let mut surfaces = vec![base, rgb(p.hover), rgb(p.select)];
                if let Some((hover, pressed)) = highlights {
                    assert!(hover.a > 0. && hover.a < pressed.a);
                    surfaces.extend([base.blend(hover), base.blend(pressed)]);
                }
                for surface in surfaces {
                    let ratio = contrast(color, surface);
                    assert!(
                        ratio >= 3.,
                        "light={light}, transparency={amount}, {color:?} on {surface:?} = {ratio}"
                    );
                }
            }
        }
    }
}

#[test]
fn secondary_labels_stay_readable_at_each_glass_level_over_extreme_backdrops() {
    for light in [false, true] {
        let desktop = if light { gpui::black() } else { gpui::white() };
        for amount in 1..=MAX_TRANSPARENCY {
            let mut prefs = Preferences {
                light,
                ..Default::default()
            };
            prefs.look.opacity = 100 - amount;
            let p = prefs.palette_for(light);
            let surface =
                Rgba::from(desktop).blend(rgb(p.base).alpha(prefs.window_alpha() as f32 / 255.));
            for color in [p.text, p.muted] {
                assert!(
                    contrast(rgb(color), surface) >= 4.5,
                    "light={light} transparency={amount}"
                );
            }
        }
    }
}

#[test]
fn selected_items_and_accent_text_survive_every_glass_level() {
    for light in [false, true] {
        let desktop = if light { gpui::black() } else { gpui::white() };
        for amount in 0..=MAX_TRANSPARENCY {
            for accent in Accent::CHOICES {
                let prefs = Preferences {
                    light,
                    look: Look {
                        accent,
                        frosted: amount != 0,
                        opacity: 100 - amount,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let p = prefs.palette_for(light);
                let surface = Rgba::from(desktop)
                    .blend(rgb(p.base).alpha(prefs.window_alpha() as f32 / 255.));
                let active = surface.blend(p.active_background());
                for (foreground, background) in [
                    (rgb(p.accent_text()), surface),
                    (rgb(p.accent_text()), active),
                    (rgb(p.text), active),
                    (rgb(p.text), surface.blend(p.file_selection())),
                ] {
                    let ratio = contrast(foreground, background);
                    assert!(
                        ratio >= 4.5,
                        "{} light={light}, transparency={amount}, {foreground:?} on {background:?} = {ratio}",
                        accent.label()
                    );
                }
            }
        }
    }
}
