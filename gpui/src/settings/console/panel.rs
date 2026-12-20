use super::*;
use crate::view::{icon, tool};
use gpui_component::{
    Sizable,
    button::ButtonVariants,
    menu::{DropdownMenu, PopupMenuItem},
    tooltip::Tooltip,
};
use gpui_kit_assets::IconName as Icon;

pub(super) const MIN_WIDTH: f32 = 308.;
pub(super) const MIN_FILES: f32 = 612.;
pub(super) const DEFAULT_WIDTH: f32 = 384.;

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct ConsoleInsets {
    pub left: f32,
    pub right: f32,
    pub bottom: f32,
}

impl ConsoleInsets {
    pub(crate) fn width(self) -> f32 {
        self.left + self.right
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Drawer {
    pub(crate) dock: Dock,
    width: f32,
    height: f32,
    reveal: f32,
}

impl Drawer {
    pub(crate) fn insets(self) -> ConsoleInsets {
        let mut insets = ConsoleInsets::default();
        match self.dock {
            Dock::Bottom => insets.bottom = self.height * self.reveal,
            Dock::Left => insets.left = self.width * self.reveal,
            Dock::Right => insets.right = self.width * self.reveal,
        }
        insets
    }

    fn new(console: &Console, dock: Dock, width: f32, height: f32, reveal: f32) -> Self {
        let dock = if width < MIN_FILES + MIN_WIDTH {
            Dock::Bottom
        } else {
            dock
        };
        let fitted = console
            .expansion
            .fitted
            .filter(|(edge, _)| *edge == dock)
            .map(|(_, size)| size);
        let width = if dock == Dock::Bottom {
            width
        } else {
            fitted
                .or(console.width)
                .unwrap_or(DEFAULT_WIDTH)
                .clamp(MIN_WIDTH, width - MIN_FILES)
        };
        Self {
            dock,
            width,
            height: panel_height(fitted.or(console.height).unwrap_or(DEFAULT_HEIGHT), height),
            reveal,
        }
    }
}

impl Source {
    const ALL: [Self; 6] = [
        Self::Performance,
        Self::Terminal,
        Self::Engine,
        Self::Sync,
        Self::State,
        Self::Errors,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Performance => "Performance",
            Self::Terminal => "Activity",
            Self::Engine => "Engine",
            Self::Sync => "Sync",
            Self::State => "State",
            Self::Errors => "Errors",
        }
    }
}

impl Explorer {
    pub(crate) fn console_drawer(&self, w: &Window, reveal: f32) -> Drawer {
        let size = w.viewport_size();
        let zoom = self.settings.zoom;
        Drawer::new(
            &self.settings.session.console,
            self.settings.console_dock,
            zoom.units(size.width.into()),
            zoom.units(size.height.into()),
            reveal,
        )
    }

    fn select_console_source(&mut self, source: Source, w: &mut Window, cx: &mut Context<Self>) {
        if source.detailed() && !self.settings.developer_mode {
            return;
        }
        if source == Source::Performance {
            self.leave_console_input(w, cx);
        }
        let c = &mut self.settings.session.console;
        if c.source == source {
            return;
        }
        c.source = source;
        c.performance.cancel();
        c.output = Default::default();
        c.sync.clear();
        if let Some(input) = &c.filter {
            input.update(cx, |input, cx| input.set_value("", w, cx));
        }
        self.smooth.reset("dev-tools-scroll");
        self.poll_console(w, cx);
        cx.notify();
    }

    fn console_header(&self, width: f32, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let current = self.settings.session.console.source;
        let detailed = self.settings.developer_mode;
        let choices = Source::ALL
            .into_iter()
            .filter(move |s| detailed || !s.detailed());
        let mut header = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .px_2()
            .h(ui(38.))
            .border_b_1()
            .border_color(rgba((p.line << 8) | 0x66))
            .child(icon(Icon::Terminal, p.accent_text()).mx_1());
        if width >= if detailed { 720. } else { 514. } {
            header = header.child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .mr_3()
                    .child("Console"),
            );
            for source in choices {
                let active = source == current;
                header = header.child(
                    Button::new(("console-source", source as usize))
                        .ghost()
                        .compact()
                        .label(source.label())
                        .selected(active)
                        .when(active, |b| {
                            b.bg(p.active_background()).text_color(rgb(p.accent_text()))
                        })
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.select_console_source(source, w, cx)
                        })),
                );
            }
        } else {
            let owner = cx.weak_entity();
            header = header.child(
                Button::new("console-source-menu")
                    .ghost()
                    .compact()
                    .accessibility_label("Choose console source")
                    .label(current.label())
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu, _, _| {
                        for source in choices.clone() {
                            let owner = owner.clone();
                            menu = menu.item(
                                PopupMenuItem::new(source.label())
                                    .checked(source == current)
                                    .on_click(move |_, w, cx| {
                                        let _ = owner.update(cx, |this, cx| {
                                            this.select_console_source(source, w, cx)
                                        });
                                    }),
                            );
                        }
                        menu
                    }),
            );
        }
        let owner = cx.weak_entity();
        let dock = self.settings.console_dock;
        let expand = self.settings.expand_console;
        header
            .child(div().flex_1())
            .child(
                tool(
                    "console-settings",
                    Icon::SlidersHorizontal,
                    "Console position and settings",
                )
                .small()
                .dropdown_menu(move |mut menu, _, _| {
                    for edge in Dock::ALL {
                        let owner = owner.clone();
                        menu = menu.item(
                            PopupMenuItem::new(format!("Dock {}", edge.label().to_lowercase()))
                                .checked(dock == edge)
                                .on_click(move |_, w, cx| {
                                    let _ = owner.update(cx, |this, cx| {
                                        this.change_preferences(w, cx, |p| p.console_dock = edge)
                                    });
                                }),
                        );
                    }
                    let toggle = owner.clone();
                    let settings = owner.clone();
                    menu.separator()
                        .item(
                            PopupMenuItem::new("Expand window")
                                .checked(expand)
                                .on_click(move |_, w, cx| {
                                    let _ = toggle.update(cx, |this, cx| {
                                        this.change_preferences(w, cx, |p| {
                                            p.expand_console = !p.expand_console
                                        })
                                    });
                                }),
                        )
                        .item(PopupMenuItem::new("Developer settings…").on_click(
                            move |_, _, cx| {
                                let _ = settings.update(cx, |this, cx| {
                                    this.leave_settings(cx);
                                    this.select_settings_page(Page::Developer, cx);
                                });
                            },
                        ))
                }),
            )
            .child(
                tool("close-console", Icon::X, "Close console (F12)")
                    .small()
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_console(w, cx))),
            )
    }

    fn console_grip(&self, dock: Dock, cx: &Context<Self>) -> Stateful<Div> {
        let p = self.palette();
        let bottom = dock == Dock::Bottom;
        div()
            .id("dev-tools-divider")
            .group("dev-tools-divider")
            .flex()
            .justify_center()
            .items_center()
            .flex_shrink_0()
            .when(bottom, |s| s.h(ui(7.)).w_full().cursor_row_resize())
            .when(!bottom, |s| s.w(ui(7.)).h_full().cursor_col_resize())
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .tooltip(|w, cx| {
                Tooltip::new("Drag to resize the console · Double-click to reset").build(w, cx)
            })
            .child(
                div()
                    .rounded_full()
                    .w(ui(if bottom { 42. } else { 3. }))
                    .h(ui(if bottom { 3. } else { 42. }))
                    .bg(rgb(p.muted).alpha(0.55))
                    .group_hover("dev-tools-divider", move |s| s.bg(rgb(p.accent))),
            )
            .on_drag(ConsoleDivider, |_, _, _, cx| cx.new(|_| EmptyView))
            .on_drag_move(
                cx.listener(move |this, e: &DragMoveEvent<ConsoleDivider>, w, cx| {
                    let zoom = this.settings.zoom;
                    let width = zoom.units(w.viewport_size().width.into());
                    let height = zoom.units(w.viewport_size().height.into());
                    let x = zoom.units(e.event.position.x.into());
                    let y = zoom.units(e.event.position.y.into());
                    let console = &mut this.settings.session.console;
                    console.expansion.fitted = None;
                    if bottom {
                        console.height = Some(panel_height(height - y - 33., height));
                    } else {
                        let desired = if dock == Dock::Left { x } else { width - x };
                        console.width =
                            Some(desired.clamp(MIN_WIDTH, (width - MIN_FILES).max(MIN_WIDTH)));
                    }
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |this, e: &ClickEvent, w, cx| {
                if e.click_count() == 2 {
                    let prefs = this.settings.preferences;
                    let console = &mut this.settings.session.console;
                    if bottom {
                        console.height = None;
                    } else {
                        console.width = None;
                    }
                    console.fit_window(prefs.console_dock, prefs.expand_console, prefs.zoom, w, cx);
                    cx.notify();
                }
            }))
    }

    pub(crate) fn console_panel(&self, drawer: Drawer, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let bottom = drawer.dock == Dock::Bottom;
        let left = drawer.dock == Dock::Left;
        let mut body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(self.console_header(drawer.width, cx));
        if self.settings.session.console.source == Source::Performance {
            body = body
                .child(
                    div()
                        .flex()
                        .items_center()
                        .h(ui(34.))
                        .flex_shrink_0()
                        .px_2()
                        .child(self.performance_controls(cx)),
                )
                .child(
                    div()
                        .id("dev-tools-scroll")
                        .flex_1()
                        .min_h_0()
                        .px_3()
                        .pb_3()
                        .child(self.performance_panel(cx))
                        .map(|s| {
                            self.smooth
                                .vertical_with_scrollbar("dev-tools-scroll", s, cx)
                        })
                        .flex_1(),
                );
        } else {
            body = body.child(self.console_output(drawer.width, cx));
        }
        div()
            .flex()
            .flex_shrink_0()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .occlude()
            .bg(rgb(p.panel).alpha(0.72))
            .border_t_1()
            .border_color(rgb(p.muted).alpha(0.55))
            .opacity(drawer.reveal)
            .text_size(ui(12.))
            .when(bottom, |s| {
                s.flex_col().w_full().h(ui(drawer.height * drawer.reveal))
            })
            .when(!bottom, |s| s.w(ui(drawer.width * drawer.reveal)).h_full())
            .when(left, |s| s.border_r_1())
            .when(drawer.dock == Dock::Right, |s| s.border_l_1())
            .when(!left, |s| s.child(self.console_grip(drawer.dock, cx)))
            .child(body)
            .when(left, |s| s.child(self.console_grip(drawer.dock, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::{Console, DEFAULT_HEIGHT, DEFAULT_WIDTH, Dock, Drawer, MIN_FILES, MIN_WIDTH};

    #[test]
    fn narrow_windows_fall_back_to_bottom_and_recover_the_preferred_edge() {
        let console = Console::default();
        let threshold = MIN_FILES + MIN_WIDTH;
        for side in [Dock::Left, Dock::Right] {
            let narrow = Drawer::new(&console, side, threshold - 1., 740., 1.);
            assert_eq!(narrow.dock, Dock::Bottom);
            assert_eq!(narrow.insets().width(), 0.);
            assert_eq!(narrow.insets().bottom, DEFAULT_HEIGHT);

            let wide = Drawer::new(&console, side, threshold, 740., 1.);
            assert_eq!(wide.dock, side);
            let insets = wide.insets();
            assert_eq!(insets.width(), MIN_WIDTH);
            assert_eq!(insets.left > 0., side == Dock::Left);
            assert_eq!(insets.right > 0., side == Dock::Right);
            assert_eq!(insets.bottom, 0.);
        }
    }

    #[test]
    fn partial_window_growth_takes_priority_over_saved_size_only_on_the_fitted_edge() {
        let mut console = Console::default();
        console.expansion.fitted = Some((Dock::Right, 328.));
        let width = 1120. + 328.;
        let drawer = |dock| Drawer::new(&console, dock, width, 700., 1.);
        assert_eq!(width - drawer(Dock::Right).insets().width(), 1120.);
        assert_eq!(drawer(Dock::Left).insets().width(), DEFAULT_WIDTH);
        assert_eq!(drawer(Dock::Bottom).insets().bottom, DEFAULT_HEIGHT);
        let hidden = Drawer::new(&console, Dock::Right, width, 700., 0.);
        assert_eq!(hidden.insets().width(), 0.);
    }
}
