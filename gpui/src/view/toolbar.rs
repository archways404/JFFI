//! Search and view controls share the native title bar. Each pane owns
//! its controls, tabs and file commands so they follow keyboard focus.
use super::*;

const SEARCH_MAX: f32 = 580.;
const SEARCH_GAP: f32 = 16.;
const DRAG_GAP: f32 = 24.;
const BUTTON: f32 = 32.;
const GAP: f32 = 4.;
const INSET: f32 = 14.;
const REFRESH_MIN: f32 = 364.;

/// Commands the title and path rows could not accommodate in this pane.
#[derive(Clone, Copy)]
pub(crate) struct ToolbarFallbacks {
    pub view: bool,
    pub new_window: bool,
    pub refresh: bool,
}

// Expand the margins gradually so widening the window never decreases
// the usable width of the path and action rows.
pub(crate) fn pane_inset(width: f32) -> f32 {
    INSET - (380. - width).clamp(0., 32.) * 0.25
}

const TOOL_GAP: f32 = 8.;
const SINGLE_MIN: f32 = 336.;
const SPLIT_MIN: f32 = 216.;

#[derive(Debug)]
struct TitleLayout {
    search_left: f32,
    search_width: f32,
    tools_left: f32,
    tools: TitleTools,
}

impl TitleLayout {
    fn new(
        window: f32,
        native: (f32, f32),
        divider: Option<f32>,
        secondary: bool,
        home: bool,
    ) -> Self {
        let split = divider.is_some();
        let (start, end) = if let Some(divider) = divider {
            // Reserve a way out of split view on the left. Both panes must
            // calculate the same boundary even if one of them is empty.
            let toggle = BUTTON + TOOL_GAP;
            let tight = window - native.0 - native.1
                < DRAG_GAP + INSET + SEARCH_GAP + 2. * SPLIT_MIN + toggle;
            let start = native.0 + if tight { TOOL_GAP } else { DRAG_GAP };
            let end = window - native.1 - if tight { TOOL_GAP } else { INSET };
            let min = ((end - start - SEARCH_GAP - toggle) / 2.)
                .clamp(0., SPLIT_MIN + 3. * BUTTON + GAP + TOOL_GAP);
            let half_gap = SEARCH_GAP / 2.;
            let middle = divider
                .max(start + min + toggle + half_gap)
                .min(end - min - half_gap);
            if secondary {
                (middle + half_gap, end)
            } else {
                (start, middle - half_gap)
            }
        } else {
            (native.0 + DRAG_GAP, window - native.1 - INSET)
        };
        let minimum = if split { SPLIT_MIN } else { SINGLE_MIN };
        let tools = TitleTools::fit(end - start - minimum - TOOL_GAP, split, secondary, home);
        let tools_left = end - tools.width();
        let search_end = tools_left - if tools_left < end { TOOL_GAP } else { 0. };
        let available = (search_end - start).clamp(0., SEARCH_MAX);
        let (search_left, search_width) = if split {
            ((start + search_end - available) / 2., available)
        } else {
            // Center on the window until that would shrink the input below
            // its usable width. Only then slide it away from the tools.
            let centered = window - 2. * start.max(window - search_end);
            let width = centered.max(SINGLE_MIN).min(available);
            let left = ((window - width) / 2.).min(search_end - width).max(start);
            (left, width)
        };
        Self {
            search_left,
            search_width,
            tools_left,
            tools,
        }
    }
}

#[derive(Debug)]
struct TitleTools {
    pair: bool,
    mode: bool,
    split: bool,
    inspector: bool,
    new_window: bool,
}

impl TitleTools {
    fn fit(budget: f32, split: bool, secondary: bool, home: bool) -> Self {
        let mut tools = Self {
            pair: !home,
            mode: !home,
            split: !secondary,
            inspector: !split && !home,
            new_window: true,
        };
        // Keep the search inputs usable. The file toolbar picks up New
        // window and both view modes when a pane is too narrow for them.
        if tools.width() > budget {
            tools.new_window = false;
        }
        if tools.width() > budget {
            tools.pair = false;
        }
        if tools.width() > budget {
            tools.mode = false;
        }
        tools
    }

    fn width(&self) -> f32 {
        let groups = [self.mode, self.split, self.inspector, self.new_window]
            .into_iter()
            .filter(|visible| *visible)
            .count() as f32;
        // List and Gallery share a segmented control without an inner gap.
        let extra = if self.pair { BUTTON } else { 0. };
        groups * BUTTON + extra + (groups - 1.).max(0.) * GAP
    }
}

fn separator(p: Palette) -> Div {
    div()
        .w(ui(1.))
        .h(ui(17.))
        .mx_1()
        .bg(rgba((p.line << 8) | 0x4a))
}

impl Palette {
    // Keep file actions recognizable when they move into a menu. Leave
    // navigation and other controls in the theme's normal foreground.
    pub(crate) fn action_color(self, glyph: Icon) -> Option<Rgba> {
        let (light, dark) = match glyph {
            Icon::FolderPlus | Icon::FolderOpen | Icon::Copy | Icon::CopyPlus | Icon::Link => {
                (0x1266ba, 0x6bbaff)
            }
            Icon::FilePlus | Icon::Clipboard | Icon::HardDrive | Icon::ChartPie => {
                (0x00775c, 0x54dfb4)
            }
            Icon::Scissors
            | Icon::ListFilter
            | Icon::Scaling
            | Icon::ArrowUpDown
            | Icon::Columns3 => (0x743ac2, 0xbe99ff),
            Icon::FolderInput
            | Icon::ArrowLeftToLine
            | Icon::ArrowRightToLine
            | Icon::ListChecks => (0x006f89, 0x60d6ef),
            Icon::Pencil | Icon::Pin | Icon::PinOff => (0x9a5600, 0xffc15c),
            Icon::Trash => (0xc51f35, 0xff646c),
            _ => return None,
        };
        let color = rgb(if self.light { light } else { dark });
        // A very transparent window can sit over a contrasting desktop.
        let threshold = if self.light { 18 } else { 28 };
        let strength = f32::from(self.transparency.saturating_sub(threshold)) * 0.02;
        Some(color.blend(rgb(self.text).alpha(strength)))
    }

    pub(crate) fn action_icon(self, glyph: Icon, disabled: bool) -> gpui_component::Icon {
        gpui_component::Icon::new(glyph).when_some(self.action_color(glyph), |icon, color| {
            icon.text_color(if disabled { color.alpha(0.42) } else { color })
        })
    }

    pub(crate) fn action_highlights(self, glyph: Icon) -> Option<(Rgba, Rgba)> {
        if !matches!(glyph, Icon::FolderPlus | Icon::FilePlus | Icon::Trash) {
            return None;
        }
        let color = self.action_color(glyph)?;
        // Mix in the window base on frosted surfaces so the fill doesn't
        // wash out its icon against a bright or dark desktop.
        let fill = |tint: f32| {
            let opacity = tint + f32::from(self.transparency) / 100.;
            rgb(self.base)
                .blend(color.alpha(tint / opacity))
                .alpha(opacity)
        };
        Some((fill(0.10), fill(0.16)))
    }

    pub(crate) fn action_tool(
        self,
        id: &'static str,
        glyph: Icon,
        label: &'static str,
        disabled: bool,
        cx: &App,
    ) -> gpui_component::button::Button {
        use gpui_component::button::{ButtonCustomVariant, ButtonVariants};

        let icon = self.action_icon(glyph, disabled);
        let button = tool_button(id, label).disabled(disabled);
        if let Some((hover, pressed)) = self.action_highlights(glyph) {
            // Button::icon sets its own size. Keep the wide hit target and
            // enlarge just the artwork, without resizing icons in menus.
            button
                .custom(
                    ButtonCustomVariant::new(cx)
                        .hover(hover.into())
                        .active(pressed.into()),
                )
                .child(icon.size(ui(19.)))
        } else {
            button.icon(icon)
        }
    }
}

impl Explorer {
    fn mode_toggle(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        tool(
            "mode",
            if self.gallery {
                Icon::List
            } else {
                Icon::LayoutGrid
            },
            if self.gallery {
                "Details view (Ctrl+G)"
            } else {
                "Gallery view (Ctrl+G)"
            },
        )
        .on_click(cx.listener(|this, _, w, cx| this.set_gallery(!this.gallery, w, cx)))
    }

    fn view_pair(&self, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let mut group = row().gap_0().rounded_md().bg(rgba((p.text << 8) | 0x0d));
        for (id, icon, label, gallery) in [
            ("list", Icon::List, "Details view", false),
            ("grid", Icon::LayoutGrid, "Gallery view", true),
        ] {
            group = group.child(
                tool(id, icon, label)
                    .selected(self.gallery == gallery)
                    .on_click(cx.listener(move |this, _, w, cx| this.set_gallery(gallery, w, cx))),
            );
        }
        group
    }

    pub(super) fn title_row(
        &self,
        width: f32,
        pane_width: f32,
        window: &Window,
        cx: &Context<Self>,
    ) -> (Div, ToolbarFallbacks) {
        let zoom = self.settings.zoom;
        let native = if cfg!(target_os = "macos") {
            ((zoom.units(80.) - self.console_insets.left).max(0.), 0.)
        } else {
            (0., (zoom.units(150.) - self.console_insets.right).max(0.))
        };
        let origin = if self.secondary {
            width - pane_width
        } else {
            SIDEBAR
        };
        let divider = self.in_split().then(|| {
            if self.secondary {
                origin - panes::GUTTER / 2.
            } else {
                origin + pane_width + panes::GUTTER / 2.
            }
        });
        let home = self.at_home();
        let layout = TitleLayout::new(width, native, divider, self.secondary, home);
        // Keep each pane's controls in its own focus tree and leave the
        // space around them available for dragging the native window.
        let title = div()
            .absolute()
            .top(ui(-(TITLE_HEIGHT + panes::SEARCH_HEIGHT) / 2.))
            .left(ui(-origin))
            .when(!home || self.in_split(), |s| {
                s.child(
                    div()
                        .absolute()
                        .flex()
                        .left(ui(layout.search_left))
                        .w(ui(layout.search_width))
                        .occlude()
                        .child(self.pane_search(window, cx)),
                )
            })
            .when(layout.tools.width() > 0., |s| {
                s.child(
                    self.title_tools(&layout.tools, cx)
                        .absolute()
                        .left(ui(layout.tools_left))
                        .h(ui(panes::SEARCH_HEIGHT))
                        .w(ui(layout.tools.width()))
                        .occlude(),
                )
            });
        let fallbacks = ToolbarFallbacks {
            view: !layout.tools.mode,
            new_window: !layout.tools.new_window,
            refresh: pane_width < REFRESH_MIN || self.address_open(),
        };
        (title, fallbacks)
    }

    fn split_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        tool(
            "split",
            Icon::Columns2,
            if self.opening_split.is_some() {
                "Opening folders… Click to cancel (F3)"
            } else {
                "Toggle split view (F3) · Switch pane (F6)"
            },
        )
        .selected(self.in_split() || self.opening_split.is_some())
        .on_click(cx.listener(|this, _, w, cx| this.toggle_split(w, cx)))
    }

    fn title_tools(&self, layout: &TitleTools, cx: &Context<Self>) -> Div {
        row()
            .gap(ui(GAP))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .when(layout.mode, |s| {
                if layout.pair {
                    s.child(self.view_pair(cx))
                } else {
                    s.child(self.mode_toggle(cx))
                }
            })
            .when(layout.split, |s| s.child(self.split_button(cx)))
            .when(layout.inspector, |s| {
                s.child(
                    tool(
                        "inspector-toggle",
                        Icon::PanelRight,
                        "Toggle inspector (Alt+P)",
                    )
                    .selected(self.inspector)
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_inspector(w, cx))),
                )
            })
            .when(layout.new_window, |s| {
                s.child(
                    tool("window", Icon::ExternalLink, "Open in new window (Ctrl+N)")
                        .on_click(cx.listener(|this, _, _, cx| this.new_window(cx))),
                )
            })
    }

    pub(super) fn navigation_bar(&self, width: f32, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let busy = self.loading || self.edit.is_some() || self.operation.is_some();
        let mut line = row()
            .px(ui(pane_inset(width)))
            .h(ui(38.))
            .gap_1()
            .flex_shrink_0()
            .child(self.history_control(false, cx))
            .when(width >= 500. || !self.forward.is_empty(), |s| {
                s.child(self.history_control(true, cx))
            })
            .when(width >= 300. || self.forward.is_empty(), |s| {
                s.child(
                    tool("up", Icon::ArrowUp, "Up one level (Alt+Up)")
                        .disabled(!self.can_go_up())
                        .on_click(cx.listener(|this, _, w, cx| this.go_up(w, cx))),
                )
            });
        if self.address_open() {
            return line.child(self.address_field(cx)).child(
                tool("cancel-address", Icon::X, "Cancel (Esc)")
                    .on_click(cx.listener(|this, _, w, cx| this.cancel_address(w, cx))),
            );
        }
        if self.at_home() {
            return line
                .child(
                    button(
                        p,
                        "home-path",
                        shortcut_label("Enter a folder path   ·   Ctrl+L"),
                    )
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .on_click(cx.listener(|this, _, w, cx| this.begin_address(w, cx))),
                )
                .when(!self.in_split(), |s| {
                    s.child(
                        tool("browse", Icon::FolderOpen, "Open folder (Ctrl+O)")
                            .on_click(cx.listener(|this, _, w, cx| this.pick_folder(w, cx))),
                    )
                });
        }
        if width >= REFRESH_MIN {
            line = line
                .child(
                    tool("refresh", Icon::RotateCw, "Refresh listing (F5)")
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.refresh(None, cx))),
                )
                .child(separator(p));
        }
        let mut path = row().gap_1().min_w_0().flex_1();
        if self.query.searching() {
            path = path.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(self.search_label()),
            );
        } else {
            path = path.child(self.breadcrumbs(cx));
        }
        if !self.query.category.is_empty() && width >= 480. {
            let (label, glyph) = category_info(self.query.category);
            path = path.child(
                row()
                    .gap_1()
                    .pl_2()
                    .rounded_md()
                    .flex_shrink_0()
                    .bg(rgba((p.text << 8) | 0x12))
                    .child(icon(glyph, p.category_color(self.query.category)))
                    .child(label)
                    .child(
                        tool("clear-category", Icon::X, "Clear type filter").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.query.set_category("", false);
                                this.refilter(false, cx);
                            },
                        )),
                    ),
            );
        }
        line = line.child(path);
        if self.query.searching() && self.query.include_offline && width >= 645. {
            line = line.child(
                button(p, "offline", "Offline included")
                    .bg(rgb(p.select))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.query.include_offline = false;
                        this.load(false, cx);
                    })),
            );
        }
        line
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BUTTON, INSET, SEARCH_GAP, SEARCH_MAX, SIDEBAR, SINGLE_MIN, SPLIT_MIN, TOOL_GAP,
        TitleLayout, pane_inset,
    };

    #[test]
    fn growing_a_pane_never_costs_toolbar_space() {
        let mut previous = 0.;
        for half in 320..=2400 {
            let width = half as f32 * 0.5;
            let inset = pane_inset(width);
            assert!((6.0..=INSET).contains(&inset));
            let available = width - 2. * inset;
            assert!(available >= previous);
            previous = available;
        }
    }

    fn assert_fits(row: &TitleLayout, start: f32, end: f32, minimum: f32) {
        assert!(row.search_left >= start - 0.01, "{row:?}");
        assert!(
            (minimum - 0.01..=SEARCH_MAX).contains(&row.search_width),
            "{row:?}"
        );
        let gap = if row.tools.width() > 0. { TOOL_GAP } else { 0. };
        assert!(
            row.search_left + row.search_width + gap <= row.tools_left + 0.01,
            "{row:?}"
        );
        assert!(row.tools_left + row.tools.width() <= end + 0.01, "{row:?}");
    }

    #[test]
    fn search_and_tools_clear_native_controls_and_each_other_at_every_zoom() {
        for percent in (70..=140).step_by(10) {
            let scale = percent as f32 / 100.;
            for pixels in [860., 940., 1000., 1120., 1680., 2600.] {
                for native in [(80. / scale, 0.), (0., 150. / scale)] {
                    let width = pixels / scale;
                    let single = TitleLayout::new(width, native, None, false, false);
                    assert_fits(&single, native.0, width - native.1, SINGLE_MIN);
                    assert!(single.tools.split && single.tools.inspector);
                    assert!(
                        (single.tools_left + single.tools.width() + INSET + native.1 - width).abs()
                            < 0.01
                    );
                    if single.search_width > SINGLE_MIN {
                        assert!(
                            (single.search_left * 2. + single.search_width - width).abs() < 0.01
                        );
                    }
                    for ratio in [0.2, 0.5, 0.8] {
                        let divider = Some(SIDEBAR + (width - SIDEBAR) * ratio);
                        for empty in [true, false] {
                            let left = TitleLayout::new(width, native, divider, false, empty);
                            let right = TitleLayout::new(width, native, divider, true, !empty);
                            assert_fits(&left, native.0, width - native.1, SPLIT_MIN);
                            assert_fits(&right, native.0, width - native.1, SPLIT_MIN);
                            assert!(left.tools.split && !right.tools.split);
                            assert!(!left.tools.inspector && !right.tools.inspector);
                            assert!(
                                left.tools_left + left.tools.width() + SEARCH_GAP
                                    <= right.search_left + 0.01
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn full_size_title_keeps_both_view_buttons_without_changing_the_search_center() {
        for native in [(80., 0.), (0., 150.)] {
            let row = TitleLayout::new(1360., native, None, false, false);
            assert!(row.tools.pair && row.tools.mode && row.tools.split);
            assert!(row.tools.inspector && row.tools.new_window);
            assert!(row.tools.width() >= 5. * BUTTON);
            assert_eq!(row.search_width, SEARCH_MAX);
            assert_eq!(row.search_left + row.search_width / 2., 680.);
        }
    }

    #[test]
    fn compact_split_keeps_a_toggle_and_usable_inputs_even_with_side_console() {
        for native in [(115., 0.), (0., 215.)] {
            let left = TitleLayout::new(612., native, Some(420.), false, false);
            let right = TitleLayout::new(612., native, Some(420.), true, false);
            assert_fits(&left, native.0, 612. - native.1, 160.);
            assert_fits(&right, native.0, 612. - native.1, 160.);
            assert!(left.tools.split);
            assert!(left.tools_left + left.tools.width() + SEARCH_GAP <= right.search_left + 0.01);
        }
    }
}
