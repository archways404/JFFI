use super::*;
use crate::view::{icon, tool};
use gpui_component::{
    Disableable, Selectable,
    button::{Button, ButtonVariants},
    input::Input,
};
use gpui_kit_assets::IconName as Icon;

fn line() -> Div {
    div().flex().items_center().min_w_0().gap_2()
}

impl Explorer {
    pub(crate) fn bulk_panel(&self, width: f32, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let editor = self.actions.bulk.as_ref().unwrap();
        let busy = self.operation.is_some();
        let ready =
            !busy && editor.check.is_none() && editor.notice.is_none() && editor.plan.is_some();
        let count = editor.plan.as_ref().map_or(0, |p| p.changes.len());
        let shown = if editor.plan.is_some() {
            count
        } else {
            editor.rows.len()
        };
        let narrow = width < 510.;
        let title = format!("Rename {} items", editor.rows.len());
        let mut modes = line()
            .gap_0()
            .rounded_md()
            .bg(rgba((p.panel << 8) | 0x60))
            .p(crate::ui(2.));
        for (mode, label) in [
            (Mode::Number, "Number"),
            (Mode::Prefix, "Prefix"),
            (Mode::Suffix, "Suffix"),
            (Mode::Replace, "Replace"),
        ] {
            modes = modes.child(
                Button::new(label)
                    .ghost()
                    .label(label)
                    .selected(mode == editor.mode)
                    .disabled(busy)
                    .when(narrow, |button| button.px_1())
                    .on_click(cx.listener(move |this, _, w, cx| this.set_rename_mode(mode, w, cx))),
            );
        }
        let field = |label: &'static str, input: &Entity<InputState>| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(crate::ui(12.))
                        .text_color(rgb(p.muted))
                        .child(label),
                )
                .child(
                    div()
                        .px_2()
                        .rounded_md()
                        .border_1()
                        .border_color(rgba((p.muted << 8) | 0x55))
                        .bg(rgba((p.panel << 8) | 0x72))
                        .child(
                            Input::new(input)
                                .aria_label(label)
                                .appearance(false)
                                .disabled(busy),
                        ),
                )
        };
        let (first, second) = editor.mode.fields();
        let fields = line()
            .child(field(first, &editor.first).flex_1())
            .when_some(second, |s, label| {
                let item = field(label, &editor.second);
                s.child(if editor.mode == Mode::Number {
                    item.w(crate::ui(90.))
                } else {
                    item.flex_1()
                })
            });
        let view = cx.entity();
        let list = uniform_list("rename-list", shown, move |range, _, cx| {
            let Some(editor) = &view.read(cx).actions.bulk else {
                return vec![];
            };
            range
                .filter_map(|i| {
                    let (old, new) = if let Some(plan) = &editor.plan {
                        let change = plan.changes.get(i)?;
                        (change.old_name.clone(), change.new_name.clone())
                    } else {
                        (editor.rows.get(i)?.name.clone(), "—".into())
                    };
                    let cell = |id: &'static str, name: String| {
                        div()
                            .id((id, i))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_ellipsis_middle()
                            .child(name.clone())
                            .tooltip(move |w, cx| {
                                gpui_component::tooltip::Tooltip::new(name.clone()).build(w, cx)
                            })
                    };
                    Some(
                        line()
                            .w_full()
                            .h(crate::ui(30.))
                            .pr_3()
                            .text_size(crate::ui(13.))
                            .child(cell("rename-before", old).text_color(rgb(p.muted)))
                            .child(icon(Icon::ArrowRight, p.muted))
                            .child(cell("rename-after", new)),
                    )
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&editor.scroll);
        let list = self.smooth.bind(
            "rename-preview",
            Axis::Vertical,
            list,
            editor.scroll.0.borrow().base_handle.clone(),
            cx,
        );
        let message = if let Some(message) = self.operation {
            message.into()
        } else if let Some(notice) = &editor.notice {
            notice.clone()
        } else if editor.check.is_some() {
            "Checking names…".into()
        } else if ready {
            format!("{count} of {} will change", editor.rows.len())
        } else if editor.mode == Mode::Number {
            "Use 01 or 001 to pad numbers. Extensions stay the same.".into()
        } else {
            "File extensions stay the same.".into()
        };
        let actions = line()
            .child(
                Button::new("rename-cancel")
                    .ghost()
                    .label("Cancel")
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, w, cx| this.cancel_bulk(w, cx))),
            )
            .child(
                Button::new("rename-confirm")
                    .label("Rename")
                    .disabled(!ready)
                    .on_click(cx.listener(|this, _, w, cx| this.apply_bulk(w, cx))),
            );
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .gap_3()
            .px(crate::ui(if narrow { 10. } else { 26. }))
            .py_4()
            .child(
                line()
                    .child(
                        tool("rename-back", Icon::ArrowLeft, "Cancel rename (Esc)")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, w, cx| this.cancel_bulk(w, cx))),
                    )
                    .child(
                        div()
                            .text_size(crate::ui(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    ),
            )
            .child(line().child(modes))
            .child(fields)
            .child(
                line()
                    .mt_1()
                    .pr_3()
                    .text_size(crate::ui(12.))
                    .text_color(rgb(p.muted))
                    .child(div().flex_1().child("Current name"))
                    .child(div().w(crate::ui(16.)))
                    .child(div().flex_1().child("New name")),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(list.flex_1().min_h_0().w_full())
                    .child(
                        gpui_component::scroll::Scrollbar::vertical(&editor.scroll)
                            .viewport_from_layout(),
                    ),
            )
            .child(
                line()
                    .when(narrow, |s| s.flex_col().items_start())
                    .child(
                        div()
                            .id("rename-notice")
                            .min_w_0()
                            .when(!narrow, |s| s.flex_1())
                            .truncate()
                            .text_size(crate::ui(13.))
                            .text_color(rgb(if editor.notice.is_some() {
                                p.text
                            } else {
                                p.muted
                            }))
                            .child(message.clone())
                            .tooltip(move |w, cx| {
                                gpui_component::tooltip::Tooltip::new(message.clone()).build(w, cx)
                            }),
                    )
                    .child(actions),
            )
    }
}
