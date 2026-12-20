//! Use the same column geometry for headers and virtual rows. Name absorbs the
//! remaining space, so hover actions and thumbnails never move another column.
use super::*;
use std::collections::HashMap;

pub(super) const GAP: f32 = 8.;
pub(super) const INSET: f32 = 16.;
const NAME_MIN: f32 = 178.;
const LOCATION_DEFAULT: f32 = 145.;

// Most metadata is a single short line in a fixed-width column. Shape that
// line once and paint it directly. Keep GPUI's full text layout for overflow
// and unusual extensions so truncation follows the rest of the interface.
pub(super) fn metadata_cell(
    text: SharedString,
    width: f32,
    right: bool,
    color: u32,
    window: &Window,
) -> AnyElement {
    let padding = window.rem_size() * 0.5;
    let available = ui(width) * window.rem_size() - padding * 2.;
    if !text.contains(['\n', '\r']) {
        let style = window.text_style();
        let size = style.font_size.to_pixels(window.rem_size());
        let mut run = style.to_run(text.len());
        run.color = rgb(color).into();
        let line = window
            .text_system()
            .shape_line(text.clone(), size, &[run], None);
        if line.width <= available.floor() {
            // Snap the unrounded line height to device pixels, as GPUI does
            // for ordinary text. Rounding to points first shifts Retina text.
            let height =
                window.pixel_snap(style.line_height.to_pixels(size.into(), window.rem_size()));
            return canvas(
                |_, _, _| (),
                move |bounds, (), window, cx| {
                    let origin = bounds.origin + point(padding, px(0.));
                    let align = if right {
                        TextAlign::Right
                    } else {
                        TextAlign::Left
                    };
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        let _ = line.paint(
                            origin,
                            height,
                            align,
                            Some(bounds.size.width - padding * 2.),
                            window,
                            cx,
                        );
                    });
                },
            )
            .w(ui(width))
            .h(height)
            .flex_shrink_0()
            .into_any_element();
        }
    }
    div()
        .w(ui(width))
        .flex_shrink_0()
        .when(right, |s| s.text_right())
        .px_2()
        .truncate()
        .text_color(rgb(color))
        .child(text)
        .into_any_element()
}

fn minimum(column: Column) -> f32 {
    match column {
        Column::Name => NAME_MIN,
        Column::Location => 124.,
        Column::Modified => 104.,
        Column::Extension | Column::Category => 92.,
        Column::Type => 72.,
        Column::Size => 70.,
    }
}

#[derive(Default, Copy, Clone, PartialEq, Debug)]
pub(crate) struct Grid([f32; Column::ALL.len()]);

impl Grid {
    pub(super) fn fit(width: f32, order: &[Column], saved: &HashMap<Column, u16>) -> Self {
        let mut grid = Self::default();
        let mut room = (width - 2. * INSET).max(0.);
        // Visibility depends on the default widths. A custom wide column must
        // never hide a neighbour or render its own resize handle unreachable.
        let mut capacity = room - NAME_MIN;
        let mut fixed = 0.;
        let mut minimum_total = 0.;
        for &col in order {
            if col == Column::Name {
                continue;
            }
            let default = if col == Column::Location {
                LOCATION_DEFAULT
            } else {
                col.width()
            };
            if capacity < default + GAP {
                continue;
            }
            capacity -= default + GAP;
            room -= GAP;
            // Share spare room with metadata on wide folder lists. Derive
            // each width solely from the viewport so dragging one divider
            // never shifts an unrelated edge. Search has a flexible path.
            let extra = if order.contains(&Column::Location) {
                0.
            } else {
                let spare = (width - 640.).max(0.);
                match col {
                    Column::Type => (spare * 0.24).min(118.),
                    Column::Modified => (spare * 0.16).min(92.),
                    Column::Size => (spare * 0.06).min(32.),
                    _ => 0.,
                }
                .floor()
            };
            let preferred = saved.get(&col).map_or(default + extra, |&v| f32::from(v));
            let size = preferred.clamp(minimum(col), 4096.);
            grid.0[col as usize] = size;
            fixed += size;
            minimum_total += minimum(col);
        }
        // Keep Location flexible until the user chooses a width.
        if grid.width(Column::Location) > 0. && !saved.contains_key(&Column::Location) {
            let pair = room - fixed + LOCATION_DEFAULT;
            let desired = (pair * 0.5)
                .floor()
                .min(pair - NAME_MIN)
                .max(minimum(Column::Location));
            grid.0[Column::Location as usize] = desired;
            fixed += desired - LOCATION_DEFAULT;
        }
        // On a narrower window, shrink the custom widths toward their minima.
        let budget = (room - NAME_MIN).max(0.);
        if fixed > budget && fixed > minimum_total {
            let scale = ((budget - minimum_total) / (fixed - minimum_total)).clamp(0., 1.);
            fixed = 0.;
            for &col in order {
                if grid.width(col) > 0. {
                    let min = minimum(col);
                    let size = min + ((grid.width(col) - min) * scale).floor();
                    grid.0[col as usize] = size;
                    fixed += size;
                }
            }
        }
        grid.0[Column::Name as usize] = (room - fixed).max(1.);
        grid
    }

    pub(super) fn width(self, col: Column) -> f32 {
        self.0[col as usize]
    }

    fn adjust(self, left: Column, right: Column, delta: f32) -> Self {
        let mut grid = self;
        let (a, b) = (self.width(left), self.width(right));
        if a < minimum(left) || b < minimum(right) || !delta.is_finite() {
            return self;
        }
        let delta = delta.round().clamp(minimum(left) - a, b - minimum(right));
        grid.0[left as usize] = a + delta;
        grid.0[right as usize] = b - delta;
        grid
    }
}

#[derive(Copy, Clone)]
pub(super) struct Grip {
    pane: EntityId,
    search: bool,
    left: Column,
    right: Column,
    x: f32,
    start: Grid,
}

#[derive(Copy, Clone)]
pub(crate) struct Resizing {
    grip: Grip,
    grid: Grid,
}

impl Explorer {
    pub(super) fn measure_columns(&mut self, width: f32) {
        let search = self.query.searching();
        self.grid = match self.resizing {
            Some(drag) if drag.grip.search == search => drag.grid,
            _ => Grid::fit(width, self.columns(), &self.layout.widths[search as usize]),
        };
    }

    pub(super) fn visible_columns(&self) -> impl Iterator<Item = Column> + '_ {
        self.columns()
            .iter()
            .copied()
            .filter(|&col| self.grid.width(col) > 0.)
    }

    pub(super) fn drag_columns(
        &mut self,
        event: &DragMoveEvent<Grip>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let grip = *event.drag(cx);
        if grip.pane != cx.entity_id() {
            return;
        }
        let delta = self
            .settings
            .zoom
            .units((event.event.position.x - event.bounds.left()).into())
            - grip.x;
        let grid = grip.start.adjust(grip.left, grip.right, delta);
        if self.resizing.is_none_or(|d| d.grid != grid) {
            self.resizing = Some(Resizing { grip, grid });
            cx.notify();
        }
    }

    fn finish_resize(&mut self, cx: &mut Context<Self>) {
        let Some(Resizing { grip, grid }) = self.resizing.take() else {
            return;
        };
        if grid == grip.start || grip.search != self.query.searching() {
            cx.notify();
            return;
        }
        let widths = &mut self.layout.widths[grip.search as usize];
        for col in [grip.left, grip.right] {
            if col != Column::Name {
                widths.insert(col, grid.width(col).round() as u16);
            }
        }
        if grid.width(Column::Location) > 0.
            && grid.width(Column::Name) != grip.start.width(Column::Name)
        {
            widths.insert(
                Column::Location,
                grid.width(Column::Location).round() as u16,
            );
        }
        self.save_layout(cx);
    }

    pub(super) fn column_grip(
        &self,
        left: Column,
        right: Column,
        x: f32,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette();
        let owner = cx.weak_entity();
        let grip = Grip {
            pane: cx.entity_id(),
            search: self.query.searching(),
            left,
            right,
            x,
            start: self.grid,
        };
        let active = self.resizing.is_some_and(|d| d.grip.left == left);
        div()
            .id(("column-grip", left as usize))
            .w(ui(GAP))
            .h_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .cursor_col_resize()
            .group("column-grip")
            .role(Role::Splitter)
            .aria_label(format!("Resize {} and {}", left.label(), right.label()))
            .tooltip(move |w, cx| {
                gpui_component::tooltip::Tooltip::new("Drag to resize · Double-click to reset")
                    .build(w, cx)
            })
            .child(
                div()
                    .h(ui(14.))
                    .w(px(1.))
                    .bg(rgba((p.muted << 8) | if active { 0xe0 } else { 0x3a }))
                    .group_hover("column-grip", move |s| s.bg(rgb(p.accent))),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    this.focus.focus(w, cx);
                    w.prevent_default();
                }),
            )
            .on_drag(grip, move |_, _, _, cx| {
                let owner = owner.clone();
                cx.new(move |cx| {
                    // The drag preview is released even when the pointer leaves
                    // the header. Persist the final pair once, never per frame.
                    cx.on_release(move |_: &mut EmptyView, cx| {
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |this, cx| this.finish_resize(cx));
                        });
                    })
                    .detach();
                    EmptyView
                })
            })
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                if e.click_count() == 2 {
                    let saved = &mut this.layout.widths[grip.search as usize];
                    saved.remove(&left);
                    saved.remove(&right);
                    this.save_layout(cx);
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::{Column::*, GAP, Grid, INSET};
    use std::collections::HashMap;

    #[test]
    fn search_defaults_prioritize_location_and_fit_both_filter_fields_when_wide() {
        let saved = HashMap::new();
        let order = super::Column::defaults(true);
        assert_eq!(order, [Name, Location, Modified, Size]);
        let compact = Grid::fit(440., &order, &saved);
        assert!(compact.width(Location) > 0.);
        assert_eq!(compact.width(Modified) + compact.width(Size), 0.);
        let wide = Grid::fit(888., &order, &saved);
        assert!(wide.width(Name) > 280. && wide.width(Location) > 280.);
        assert_eq!(wide.width(Modified), Modified.width());
        assert_eq!(wide.width(Size), Size.width());
        assert_eq!(super::Column::defaults(false), [Name, Size, Type, Modified]);
    }

    #[test]
    fn search_headers_and_rows_have_a_fixed_location_edge() {
        let order = [Name, Location];
        let grid = Grid::fit(900., &order, &HashMap::new());
        assert_eq!(grid.width(Location), 430.);
        assert_eq!(grid.width(Name), 430.);
        let moved = grid.adjust(Name, Location, -95.);
        assert_eq!(moved.width(Name), 335.);
        assert_eq!(moved.width(Location), 525.);
        let saved = HashMap::from([(Location, 525)]);
        assert_eq!(Grid::fit(900., &order, &saved), moved);
        assert!(Grid::fit(601., &order, &saved).width(Name) >= super::NAME_MIN);
        assert_eq!(Grid::fit(300., &order, &saved).width(Location), 0.);
    }

    #[test]
    fn wide_preferences_and_reordering_fit_narrow_panes() {
        let order = [Size, Type, Location, Modified, Name, Extension, Category];
        let saved = HashMap::from([
            (Location, 65000),
            (Modified, 4096),
            (Type, 1),
            (Extension, 65000),
        ]);
        for w in 250..1920 {
            let grid = Grid::fit(w as f32, &order, &saved);
            let visible: Vec<_> = order
                .iter()
                .copied()
                .filter(|&col| grid.width(col) > 0.)
                .collect();
            for col in &visible {
                assert!(grid.width(*col) >= super::minimum(*col));
            }
            let sum = visible.iter().map(|&c| grid.width(c)).sum::<f32>()
                + (visible.len() - 1) as f32 * GAP
                + 2. * INSET;
            assert_eq!(sum, w as f32);
        }
    }

    #[test]
    fn size_stays_near_the_name_and_a_drag_only_moves_its_own_edge() {
        let order = super::Column::defaults(false);
        for w in [620., 850., 1000., 1280., 1500.] {
            let grid = Grid::fit(w, &order, &HashMap::new());
            assert!(INSET + grid.width(Name) + GAP + grid.width(Size) < w * 0.72);
            let moved = grid.adjust(Name, Size, -26.);
            let saved = HashMap::from([(Size, moved.width(Size) as u16)]);
            assert_eq!(Grid::fit(w, &order, &saved), moved);
        }
        let small = Grid::fit(350., &order, &HashMap::new());
        assert!(small.width(Size) > 0.);
        assert_eq!(small.width(Modified) + small.width(Type), 0.);
    }

    #[test]
    fn resizing_respects_both_minima_and_keeps_other_edges_still() {
        let grid = Grid::fit(1100., &[Name, Type, Modified, Size], &HashMap::new());
        let next = grid.adjust(Type, Modified, 10000.);
        assert_eq!(next.width(Modified), super::minimum(Modified));
        assert_eq!(
            next.width(Type) + next.width(Modified),
            grid.width(Type) + grid.width(Modified)
        );
        assert_eq!(next.width(Name), grid.width(Name));
        assert_eq!(next.width(Size), grid.width(Size));
        assert_eq!(
            grid.adjust(Name, Type, -10000.).width(Name),
            super::NAME_MIN
        );
    }
}
