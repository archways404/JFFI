use super::{Explorer, controls::row};
use crate::{
    ui,
    view::{FolderIcon, icon},
};
use gpui::{prelude::*, *};
use gpui_component::{
    Disableable,
    button::{Button, ButtonVariants},
};
use gpui_kit_assets::IconName as Icon;

impl Explorer {
    // A fixed sample keeps the transparency visible even on a plain desktop.
    // These are the same folder art, file colors, selection and tint as Details.
    fn file_preview(&self, compact: bool) -> Div {
        let p = self.palette();
        let size = |text: &'static str| {
            div()
                .text_size(ui(13.))
                .text_color(rgb(p.muted))
                .child(text)
        };
        let mut files = div().flex().flex_col().gap_1().px_3();
        if !compact {
            files = files.child(
                row()
                    .px_3()
                    .py_1()
                    .child(size("Name"))
                    .child(icon(Icon::ArrowUp, p.muted).size(ui(13.)))
                    .child(div().flex_1())
                    .child(size("Size")),
            );
        }
        for (name, bytes, glyph, kind) in [
            ("Footage", "2.4 GB", Icon::Folder, ""),
            ("Sound", "318 MB", Icon::Folder, ""),
            ("Coast.jpg", "4.6 MB", Icon::Image, "images"),
            ("Opening shot.mov", "82 MB", Icon::Film, "video"),
            ("Shot list.pdf", "946 KB", Icon::FileText, "documents"),
        ] {
            let selected = kind == "video";
            let art = if kind.is_empty() {
                FolderIcon::Folder.art(p, 20.)
            } else {
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(ui(20.))
                    .child(icon(glyph, p.category_color(kind)))
            };
            files = files.child(
                row()
                    .gap_3()
                    .px_3()
                    .h(ui(if compact { 29. } else { 34. }))
                    .rounded_md()
                    .when(selected, |s| s.bg(p.file_selection()))
                    .child(art)
                    .child(div().min_w_0().flex_1().truncate().child(name))
                    .child(size(bytes).when(selected, |s| s.text_color(rgb(p.text)))),
            );
        }
        let padding = ui(if compact { 8. } else { 12. });
        let title = row()
            .px_6()
            .py(padding)
            .child(FolderIcon::Projects.art(p, 22.))
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Tides"))
            .child(div().flex_1())
            .child(size("Live preview"));
        let footer = row()
            .px_6()
            .py(padding)
            .child(icon(Icon::Check, p.accent))
            .child(size("1 selected  ·  82 MB"));
        let backdrop = linear_gradient(
            125.,
            linear_color_stop(rgb(p.category_color("code")), 0.),
            linear_color_stop(rgb(p.category_color("video")), 1.),
        );
        div()
            .flex_1()
            .min_w_0()
            .rounded_xl()
            .overflow_hidden()
            .bg(backdrop)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .border_1()
                    .rounded_xl()
                    .border_color(rgb(p.line).alpha(0.35))
                    .bg(rgba((p.base << 8) | self.settings.window_alpha()))
                    .text_size(ui(14.))
                    .child(title)
                    .child(files)
                    .child(footer),
            )
    }

    pub(crate) fn appearance_setup(
        &self,
        window: &Window,
        error: Option<&str>,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.palette();
        let zoom = self.settings.zoom;
        let width = zoom.units(window.viewport_size().width.into());
        let height = zoom.units(window.viewport_size().height.into());
        let compact = height < 620.;
        // At high zoom a shallow window has room for two groups of controls
        // side by side. Keep every keyboard focus target above the footer.
        let short = height < 480.;
        let show_sample = !short && width >= 740.;
        let spacing = ui(if short {
            10.
        } else if compact {
            14.
        } else {
            28.
        });
        let heading = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .id("appearance-title")
                    .role(Role::Status)
                    .aria_label("Personalize JFFI")
                    .text_size(ui(if compact { 24. } else { 30. }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Personalize JFFI"),
            )
            .when(height >= 380. && error.is_none(), |s| {
                s.child(
                    div()
                        .text_size(ui(15.))
                        .text_color(rgb(p.muted))
                        .child("You can change these anytime in Settings → Appearance."),
                )
            });
        let choices = row()
            .gap(ui(if width >= 920. { 58. } else { 30. }))
            .child(
                self.setup_controls(compact, short, cx)
                    .when(show_sample, |s| s.w(ui(346.)))
                    .when(!show_sample, |s| s.w_full()),
            )
            .when(show_sample, |s| s.child(self.file_preview(compact)));
        let footer = row()
            .justify_between()
            .flex_shrink_0()
            .child(self.reset_appearance(cx))
            .child(
                Button::new("save-appearance")
                    .primary()
                    .label(if error.is_some() {
                        "Try again"
                    } else {
                        "Continue"
                    })
                    .px_6()
                    .h(ui(38.))
                    .disabled(self.operation.is_some())
                    .on_click(cx.listener(|this, _, w, cx| this.finish_appearance(w, cx))),
            );
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .px_6()
            .pb(ui(if compact { 14. } else { 48. }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spacing)
                    .min_h_0()
                    .max_h_full()
                    .w(ui(if show_sample || short { 880. } else { 432. }))
                    .max_w_full()
                    .child(
                        div()
                            .id("setup-appearance")
                            .min_h_0()
                            .map(|s| self.smooth.vertical("setup-appearance", s, cx))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(spacing)
                                    .py_1()
                                    .child(heading)
                                    .child(choices),
                            ),
                    )
                    .when_some(error, |s, error| {
                        s.child(
                            div()
                                .id("appearance-error")
                                .role(Role::Alert)
                                .aria_label(error.to_owned())
                                .text_sm()
                                .text_color(rgb(p.error()))
                                .child(error.to_owned()),
                        )
                    })
                    .child(footer),
            )
    }
}
