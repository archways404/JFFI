use super::{Accent, Appearance, Explorer, Look};
use crate::{
    ui,
    view::{Palette, icon},
};
use gpui::{prelude::*, *};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    slider::Slider,
    switch::Switch,
};
use gpui_kit_assets::IconName as Icon;

pub(super) fn row() -> Div {
    div().flex().min_w_0().items_center().gap_2()
}

fn label(name: &'static str) -> Div {
    div().font_weight(FontWeight::MEDIUM).child(name)
}

fn segment(active: bool, p: Palette, button: Button) -> Button {
    button
        .ghost()
        .compact()
        .flex_1()
        .h(ui(36.))
        .rounded_md()
        .aria_selected(active)
        .when(active, |b| {
            b.bg(rgb(p.select))
                .border_1()
                .border_color(rgb(p.accent).alpha(0.7))
                .text_color(rgb(p.accent))
                .font_weight(FontWeight::SEMIBOLD)
        })
        .when(!active, |b| b.text_color(rgb(p.text)))
}

fn track(p: Palette) -> Div {
    row()
        .gap_1()
        .p_1()
        .rounded_lg()
        .border_1()
        .border_color(rgb(p.line).alpha(0.25))
        .bg(rgb(p.panel).alpha(0.68))
}

// Draw the actual sidebar, toolbar and selection colors in miniature.
fn sample(p: Palette) -> Div {
    let mut list = div().flex().flex_col().flex_1().gap(ui(6.)).p_2();
    for (n, width) in [0.72, 0.93, 0.56].into_iter().enumerate() {
        list = list.child(
            row()
                .gap_1()
                .child(div().size(ui(5.)).rounded_sm().bg(rgb(if n == 0 {
                    p.accent
                } else {
                    p.muted
                })))
                .child(
                    div()
                        .h(ui(3.))
                        .w(relative(width))
                        .rounded_full()
                        .bg(rgba((p.muted << 8) | 0x8c)),
                ),
        );
    }
    div()
        .flex()
        .flex_1()
        .h_full()
        .bg(rgb(p.base))
        .child(
            div()
                .w(relative(0.27))
                .h_full()
                .bg(rgb(p.panel))
                .p_1()
                .pt_2()
                .child(div().h(ui(9.)).rounded_sm().bg(rgb(p.select))),
        )
        .child(list)
}

impl Explorer {
    pub(super) fn reset_appearance(&self, cx: &Context<Self>) -> Button {
        Button::new("reset-appearance")
            .ghost()
            .icon(gpui_component::Icon::default().path(Icon::RotateCcw.path()))
            .label("Reset defaults")
            .accessibility_label("Reset theme, accent color and frosted glass")
            .tooltip("Reset theme, accent color and frosted glass")
            .on_click(cx.listener(|this, _, w, cx| {
                this.update_look(false, w, cx, |look| *look = Look::default());
            }))
    }

    fn theme_choices(&self, samples: bool, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let mut options = if samples { row().gap_3() } else { track(p) };
        for (name, mode, symbol) in [
            ("Dark", Appearance::Dark, Icon::Moon),
            ("Light", Appearance::Light, Icon::Sun),
            ("System", Appearance::System, Icon::Monitor),
        ] {
            let active = self.settings.look().appearance == mode;
            let button = Button::new(("appearance", mode as usize))
                .accessibility_label(format!("{name} theme"))
                .aria_selected(active)
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.update_look(false, w, cx, |look| look.appearance = mode);
                }));
            let glyph = icon(symbol, if active { p.accent } else { p.text });
            let button = if samples {
                let miniature = div()
                    .flex()
                    .h(ui(56.))
                    .w_full()
                    .rounded_md()
                    .overflow_hidden()
                    .when(mode != Appearance::Light, |s| {
                        s.child(sample(self.settings.palette_for(false)))
                    })
                    .when(mode != Appearance::Dark, |s| {
                        s.child(sample(self.settings.palette_for(true)))
                    });
                let caption = row()
                    .w_full()
                    .px_1()
                    .h(ui(28.))
                    .text_size(ui(13.))
                    .child(glyph)
                    .child(div().flex_1().child(name))
                    .when(active, |s| s.child(icon(Icon::Check, p.accent)));
                button
                    .ghost()
                    .flex_1()
                    .h(ui(106.))
                    .p(ui(6.))
                    .rounded_lg()
                    .border_1()
                    .border_color(if active {
                        rgb(p.accent)
                    } else {
                        rgb(p.line).alpha(0.32)
                    })
                    .bg(if active {
                        rgb(p.accent).alpha(0.11)
                    } else {
                        rgb(p.panel).alpha(0.42)
                    })
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(miniature)
                            .child(caption),
                    )
            } else {
                segment(active, p, button).child(row().child(glyph).child(name))
            };
            options = options.child(button);
        }
        options
    }

    fn accent_choices(&self, compact: bool, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let accent = self.settings.look().accent;
        let mut colors = row().gap_1().flex_wrap();
        for choice in Accent::CHOICES {
            let active = choice == accent;
            let color = choice.color(self.settings.light);
            let swatch = div()
                .flex()
                .items_center()
                .justify_center()
                .size(ui(26.))
                .rounded_full()
                .bg(rgb(color))
                .when(active, |s| s.child(icon(Icon::Check, p.base)));
            colors = colors.child(
                Button::new(("accent", choice as usize))
                    .ghost()
                    .compact()
                    .size(ui(38.))
                    .p_0()
                    .rounded_full()
                    .aria_selected(active)
                    .accessibility_label(format!("{} accent", choice.label()))
                    .tooltip(choice.label())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(ui(34.))
                            .rounded_full()
                            .border_2()
                            .border_color(rgb(color).alpha(if active { 1. } else { 0. }))
                            .child(swatch),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.update_look(false, w, cx, |look| look.accent = choice);
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(ui(if compact { 4. } else { 8. }))
            .child(
                row().justify_between().child(label("Accent color")).child(
                    div()
                        .text_size(ui(13.))
                        .text_color(rgb(p.muted))
                        .child(accent.label()),
                ),
            )
            .child(colors)
    }

    fn glass_controls(&self, compact: bool, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let look = self.settings.look();
        let switch = Switch::new("frost")
            .tooltip("Blur the desktop behind the window")
            .large()
            .checked(look.frosted)
            .accessibility_label("Frosted glass")
            .on_click(cx.listener(|this, on: &bool, w, cx| {
                this.update_look(false, w, cx, |look| look.frosted = *on);
            }));
        let title = row()
            .justify_between()
            .child(label("Frosted glass"))
            .child(switch);
        let mut presets = track(p);
        for (name, opacity) in [("Dense", 90), ("Balanced", 76), ("Clear", 62)] {
            let active = look.frosted && look.opacity == opacity;
            let description = format!("{name} · {}% transparency", 100 - opacity);
            presets = presets.child(
                segment(active, p, Button::new(name))
                    .h(ui(32.))
                    .label(name)
                    .accessibility_label(description.clone())
                    .tooltip(description)
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.update_look(false, w, cx, |look| {
                            look.frosted = true;
                            look.opacity = opacity;
                        });
                    })),
            );
        }
        let amount = if look.frosted {
            format!("{}%", look.transparency())
        } else {
            "Off".to_string()
        };
        let slider = row()
            .child(div().text_size(ui(13.)).child("Transparency"))
            .when_some(self.settings.session.transparency.as_ref(), |s, slider| {
                s.child(
                    row()
                        .flex_1()
                        .px_3()
                        .when(!look.frosted, |s| s.opacity(0.35))
                        .child(
                            Slider::new(slider)
                                .accessibility_label("Window transparency, percent")
                                .disabled(!look.frosted),
                        ),
                )
            })
            .child(
                div()
                    .text_right()
                    .w(ui(38.))
                    .text_size(ui(13.))
                    .child(amount),
            );
        div()
            .flex()
            .flex_col()
            .gap(ui(if compact { 6. } else { 12. }))
            .child(title)
            .child(slider)
            .child(presets)
    }

    pub(super) fn setup_controls(&self, compact: bool, short: bool, cx: &Context<Self>) -> Div {
        let spacing = ui(if compact { 12. } else { 22. });
        let colors = div()
            .flex()
            .flex_col()
            .gap(spacing)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(ui(if compact { 4. } else { 8. }))
                    .child(label("Theme"))
                    .child(self.theme_choices(false, cx)),
            )
            .child(self.accent_choices(compact, cx));
        let glass = self.glass_controls(compact, cx);
        div()
            .flex()
            .text_size(ui(15.))
            .flex_shrink_0()
            .when(short, |s| s.gap_6().items_center())
            .when(!short, |s| s.flex_col().gap(spacing))
            .child(colors.when(short, |s| s.flex_1()))
            .child(glass.when(short, |s| s.flex_1()))
    }

    pub(in crate::settings) fn appearance_controls(&self, cx: &Context<Self>) -> Div {
        let title = row()
            .justify_between()
            .child(label("Theme"))
            .child(self.reset_appearance(cx).small());
        div()
            .flex()
            .flex_col()
            .gap_4()
            .text_size(ui(15.))
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(title)
                    .child(self.theme_choices(true, cx)),
            )
            .child(self.accent_choices(false, cx))
            .child(self.glass_controls(false, cx))
    }
}
