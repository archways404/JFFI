mod parser;
#[cfg(test)]
mod tests;

use super::*;
use gpui_component::{scroll::Scrollbar, tooltip::Tooltip};
pub(super) use parser::{Table, delimiter};
use std::{ops::Range, sync::Arc};

const ROW_HEIGHT: f32 = 28.;
const GUTTER: f32 = 48.;

pub(super) struct Grid {
    table: Arc<Table>,
    pub(super) raw: bool,
    rows: UniformListScrollHandle,
    columns: ScrollHandle,
}

pub(super) struct Scroll {
    handle: ScrollHandle,
    axis: Axis,
    delta: Pixels,
    jump: bool,
}

impl Grid {
    pub(super) fn new(table: Arc<Table>) -> Self {
        Self {
            table,
            raw: false,
            rows: Default::default(),
            columns: Default::default(),
        }
    }

    pub(super) fn key(&self, key: &Keystroke, rem: Pixels) -> Option<Scroll> {
        let m = key.modifiers;
        if m.control || m.platform || m.alt {
            return None;
        }
        let vertical = self.rows.0.borrow().base_handle.clone();
        let height = ui(ROW_HEIGHT) * rem;
        let page = (vertical.bounds().size.height - height).max(height);
        let end = vertical.max_offset().y;
        let (delta, jump) = match (key.key.as_str(), m.shift) {
            ("up", false) => (height, false),
            ("down", false) => (-height, false),
            ("pageup", false) => (page, false),
            ("pagedown", false) => (-page, false),
            ("home", false) => (end, true),
            ("end", false) => (-end, true),
            ("left" | "right", true) => {
                return Some(Scroll {
                    handle: self.columns.clone(),
                    axis: Axis::Horizontal,
                    delta: if key.key == "left" {
                        ui(160.) * rem
                    } else {
                        -(ui(160.) * rem)
                    },
                    jump: false,
                });
            }
            _ => return None,
        };
        Some(Scroll {
            handle: vertical,
            axis: Axis::Vertical,
            delta,
            jump,
        })
    }
}

// Keep the first record and virtual rows in the same horizontal scroller.
// Only build cells that can intersect the panel, even on very wide records.
struct Columns {
    range: Range<usize>,
    before: f32,
    after: f32,
    width: f32,
}

impl Columns {
    fn new(widths: &[f32], offset: f32) -> Self {
        let width = GUTTER + widths.iter().sum::<f32>();
        let left = offset.clamp(0., (width - PANEL_MAX_WIDTH).max(0.));
        let mut columns = Self {
            range: 0..widths.len(),
            before: 0.,
            after: 0.,
            width,
        };
        let mut x = GUTTER;
        for w in widths {
            if x + w <= left {
                columns.before += w;
                columns.range.start += 1;
            } else if x >= left + PANEL_MAX_WIDTH {
                columns.after += w;
                columns.range.end -= 1;
            }
            x += w;
        }
        columns
    }
}

impl Table {
    fn row(&self, index: usize, columns: &Columns, cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        let hover = theme.accent;
        let row = &self.rows[index];
        let number = (index + 1).to_string();
        div()
            .id(("delimited-row", index))
            .role(Role::Row)
            .aria_row_index(index)
            .flex()
            .flex_shrink_0()
            .w_full()
            .h(ui(ROW_HEIGHT))
            .line_height(ui(ROW_HEIGHT - 1.))
            .border_b_1()
            .border_color(theme.border)
            .when(index == 0, |s| {
                s.bg(theme.muted).font_weight(FontWeight::SEMIBOLD)
            })
            .when(index != 0, |s| s.hover(move |s| s.bg(hover)))
            .child(
                div()
                    .id("row-number")
                    .role(Role::RowHeader)
                    .aria_column_index(0)
                    .aria_label(format!("Row {number}"))
                    .w(ui(GUTTER))
                    .flex_shrink_0()
                    .pr_2()
                    .text_right()
                    .text_color(theme.muted_foreground)
                    .border_r_1()
                    .border_color(theme.border)
                    .child(number),
            )
            .when(columns.before > 0., |s| {
                s.child(div().flex_none().w(ui(columns.before)))
            })
            .children(columns.range.clone().map(|j| {
                let value = row.get(j);
                let label = value.cloned().unwrap_or_else(|| "Missing field".into());
                div()
                    .id(("delimited-cell", j))
                    .role(Role::Cell)
                    .aria_column_index(j + 1)
                    .aria_label(label.clone())
                    .w(ui(self.widths[j]))
                    .flex_grow(1.)
                    .flex_shrink_0()
                    .truncate()
                    .px_2()
                    .when(j + 1 < self.widths.len(), |s| {
                        s.border_r_1().border_color(theme.border)
                    })
                    .when(value.is_none(), |s| s.text_color(theme.muted_foreground))
                    .child(value.cloned().unwrap_or_else(|| "—".into()))
                    .when(!label.is_empty(), |s| {
                        s.tooltip(move |w, cx| Tooltip::new(label.clone()).build(w, cx))
                    })
            }))
            .when(columns.after > 0., |s| {
                s.child(div().flex_none().w(ui(columns.after)))
            })
    }
}

impl Explorer {
    pub(super) fn scroll_grid(
        &mut self,
        scroll: Scroll,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.smooth.scroll(
            ("preview-body", scroll.axis),
            &scroll.handle,
            scroll.delta,
            scroll.jump || self.settings.reduce_motion || cx.reduce_motion(),
            window,
            cx,
        );
    }

    fn switch_grid(&mut self, raw: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.preview.dialog else {
            return;
        };
        let Some(grid) = &mut dialog.grid else { return };
        self.smooth.reset("preview-body");
        if raw {
            dialog.show_text(window, cx);
            if let Some(text) = &dialog.text {
                text.update(cx, |text, cx| text.focus(window, cx));
            }
        } else {
            grid.raw = false;
            if dialog.find.take().is_some()
                && let Some(text) = &dialog.text
            {
                text.update(cx, |text, cx| text.set_selection_focus(None, cx));
            }
            dialog.focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn grid_controls(&self, grid: &Grid, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap_1()
            .mb_2()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                Button::new("preview-table")
                                    .ghost()
                                    .small()
                                    .label("Table")
                                    .selected(!grid.raw)
                                    .toggled(!grid.raw)
                                    .tooltip("Table · Row 1 stays visible · Shift+Left/Right to scroll sideways")
                                    .on_click(cx.listener(|this, _, w, cx| this.switch_grid(false, w, cx))),
                            )
                            .child(
                                Button::new("preview-text")
                                    .ghost()
                                    .small()
                                    .label("Text")
                                    .selected(grid.raw)
                                    .toggled(grid.raw)
                                    .tooltip("Select and search the original text")
                                    .on_click(cx.listener(|this, _, w, cx| this.switch_grid(true, w, cx))),
                            ),
                    )
                    .when(!grid.raw, |s| {
                        s.child(
                            div()
                                .id("table-summary")
                                .role(Role::Status)
                                .text_xs()
                                .text_color(muted)
                                .child(grid.table.summary.clone()),
                        )
                    }),
            )
            .when_some(grid.table.notice.clone().filter(|_| !grid.raw), |s, note| {
                s.child(div().id("table-limits").role(Role::Status).text_xs().text_color(muted).child(note))
            })
    }

    pub(super) fn grid_view(&self, grid: &Grid, cx: &Context<Self>) -> Stateful<Div> {
        let table = grid.table.clone();
        let columns = Columns::new(
            &table.widths,
            self.settings
                .zoom
                .units(-f32::from(grid.columns.offset().x)),
        );
        // Pin row 1 without assuming the file has a header. It is numbered
        // and counted like every other record, including for a one-row file.
        let content = div()
            .flex()
            .flex_col()
            .h_full()
            .w(ui(columns.width))
            .min_w_full()
            .child(table.row(0, &columns, cx));
        let list = uniform_list(
            "delimited-rows",
            table.rows.len() - 1,
            move |range, _, cx| range.map(|i| table.row(i + 1, &columns, cx)).collect(),
        )
        .track_scroll(&grid.rows);
        let list = self.smooth.bind(
            "preview-body",
            Axis::Vertical,
            list,
            grid.rows.0.borrow().base_handle.clone(),
            cx,
        );
        div()
            .id("delimited-grid")
            .role(Role::Table)
            .aria_label(grid.table.summary.clone())
            .aria_description("Row 1 stays visible. Shift+Left and Shift+Right scroll across columns. Use Text for selection and Find.")
            .aria_row_count(grid.table.rows.len())
            .aria_column_count(grid.table.widths.len() + 1)
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .text_xs()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .overflow_hidden()
            .child(
                div()
                    .id("delimited-columns")
                    .size_full()
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&grid.columns)
                    .child(content.child(list.flex_1().min_h_0().w_full())),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .top(ui(ROW_HEIGHT))
                    .child(Scrollbar::vertical(&grid.rows).viewport_from_layout()),
            )
            .child(Scrollbar::horizontal(&grid.columns).viewport_from_layout())
    }
}
