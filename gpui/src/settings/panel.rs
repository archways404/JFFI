mod split;
use super::zoom::ZoomAction;
use super::*;
use crate::view::{FolderIcon, Palette, icon};
use gpui_component::menu::DropdownMenu;
use gpui_component::{button::ButtonVariants, switch::Switch};
use gpui_kit_assets::IconName as Icon;

fn strip() -> Div {
    div().flex().items_center().gap_2()
}

fn option(
    p: Palette,
    symbol: Icon,
    title: &'static str,
    detail: impl Into<SharedString>,
    control: impl IntoElement,
) -> Div {
    strip()
        .py(ui(10.))
        .gap_3()
        .border_t_1()
        .border_color(rgba((p.line << 8) | 0x36))
        .child(icon(symbol, p.muted))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .child(
                    div()
                        .text_size(ui(12.))
                        .text_color(rgb(p.muted))
                        .child(detail.into()),
                ),
        )
        .child(control)
}

fn segments(p: Palette) -> Div {
    strip()
        .gap(ui(2.))
        .p(ui(3.))
        .rounded_md()
        .border_1()
        .border_color(rgba((p.line << 8) | 0x35))
        .bg(rgba((p.panel << 8) | 0xa9))
}

impl Explorer {
    pub(crate) fn login_option(&self, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let s = &self.settings.session;
        let login = if let Some(on) = s.login {
            Switch::new("login")
                .checked(on)
                .disabled(s.login_busy)
                .accessibility_label("Launch at login")
                .on_click(
                    cx.listener(|this, value: &bool, _, cx| this.read_login(Some(*value), cx)),
                )
                .into_any_element()
        } else {
            Button::new("retry-login")
                .ghost()
                .label(if s.login_busy { "Checking…" } else { "Retry" })
                .disabled(s.login_busy)
                .on_click(cx.listener(|this, _, _, cx| this.read_login(None, cx)))
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .child(option(
                p,
                Icon::Power,
                "Start sync at login",
                "Keep your index up to date when you sign in.",
                login,
            ))
            .children(s.login_error.clone())
    }

    fn choice(
        &self,
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        active: bool,
        change: impl Fn(&mut Preferences) + 'static,
        cx: &mut Context<Self>,
    ) -> Button {
        let p = self.palette();
        Button::new(id)
            .ghost()
            .compact()
            .h(ui(28.))
            .px_2()
            .label(name)
            .when(active, |b| b.bg(rgb(p.select)).text_color(rgb(p.accent)))
            .when(!active, |b| b.text_color(rgb(p.muted)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.change_preferences(window, cx, &change);
            }))
    }

    fn default_folder_icon(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let p = self.palette();
        let selected = self.settings.folder_icon;
        let owner = cx.weak_entity();
        Button::new("default-folder-icon")
            .compact()
            .h(ui(32.))
            .accessibility_label(format!("Default folder icon, {}", selected.label(p)))
            .child(strip().child(selected.art(p, 20.)).child(selected.label(p)))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, window, _| {
                let mut menu = FolderIcon::menu(menu, window);
                for icon in FolderIcon::CHOICES {
                    let owner = owner.clone();
                    menu = menu.item(icon.item(p, icon.label(p), icon == selected).on_click(
                        move |_, window, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                this.change_preferences(window, cx, |p| p.folder_icon = icon);
                            });
                        },
                    ));
                }
                menu
            })
    }

    fn zoom_control(&self, cx: &Context<Self>) -> Div {
        let zoom = self.settings.zoom;
        let step = |id, glyph, label, action| {
            crate::view::tool(id, glyph, label)
                .disabled(zoom == zoom.changed(action))
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.change_zoom_level(action, w, cx);
                }))
        };
        let reset = format!("Reset zoom to {}%", Zoom::default().percent());
        segments(self.palette())
            .child(step(
                "ui-zoom-out",
                Icon::Minus,
                "Zoom out (Ctrl+−)",
                ZoomAction::Out,
            ))
            .child(
                Button::new("ui-zoom-reset")
                    .ghost()
                    .compact()
                    .w(ui(64.))
                    .label(format!("{}%", zoom.percent()))
                    .accessibility_label(format!("Interface zoom {}%. {reset}", zoom.percent()))
                    .tooltip(reset)
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.change_zoom_level(ZoomAction::Reset, w, cx);
                    })),
            )
            .child(step(
                "ui-zoom-in",
                Icon::Plus,
                "Zoom in (Ctrl++)",
                ZoomAction::In,
            ))
    }

    fn appearance_content(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let settings = &self.settings;
        div()
            .flex()
            .flex_col()
            .child(self.appearance_controls(cx).mb_4())
            .child(option(
                p,
                Icon::Scaling,
                "Interface zoom",
                if cfg!(target_os = "macos") {
                    "Use ⌘+ and ⌘− to zoom, or ⌘0 to reset."
                } else {
                    "Use Ctrl++ and Ctrl+− to zoom, or Ctrl+0 to reset."
                },
                self.zoom_control(cx),
            ))
            .child(option(
                p,
                Icon::Folder,
                "Default folder icon",
                "Automatic matches folder names. Right-click a pin to choose its own icon.",
                self.default_folder_icon(cx),
            ))
            .child(option(
                p,
                Icon::PanelRight,
                "Reduce motion",
                "Skip transitions when switching views, opening panels and scrolling.",
                Switch::new("reduce-motion")
                    .checked(settings.reduce_motion)
                    .accessibility_label("Reduce motion")
                    .on_click(cx.listener(|this, on: &bool, window, cx| {
                        this.change_preferences(window, cx, |p| p.reduce_motion = *on);
                    })),
            ))
            .child(option(
                p,
                Icon::Rows3,
                "Row spacing",
                "Compact fits more files in the window.",
                segments(p)
                    .child(self.choice(
                        "standard",
                        "Standard",
                        !settings.compact,
                        |s| s.compact = false,
                        cx,
                    ))
                    .child(self.choice(
                        "compact",
                        "Compact",
                        settings.compact,
                        |s| s.compact = true,
                        cx,
                    )),
            ))
            .child(option(
                p,
                Icon::Image,
                "File thumbnails",
                "Preview images and videos, plus PDFs up to 8 MiB in Gallery and the inspector.",
                Switch::new("thumbs")
                    .checked(settings.thumbnails)
                    .accessibility_label("File thumbnails")
                    .on_click(cx.listener(|this, on: &bool, window, cx| {
                        this.change_preferences(window, cx, |p| p.thumbnails = *on);
                    })),
            ))
    }

    fn settings_content(&self, page: Page, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let s = &self.settings.session;
        let content = div().flex().flex_col();
        match page {
            Page::Appearance => self.appearance_content(cx),
            Page::Split => self.split_settings(cx),
            Page::Developer => self.developer_settings(cx),
            Page::Performance => {
                let mut pane = content
                    .child(div().font_weight(FontWeight::MEDIUM).child("Background updates"))
                    .child(div().mt_1().mb_5().text_size(ui(13.)).text_color(rgb(p.muted))
                        .child("Limit how often thumbnails and folder sizes refresh. Scrolling follows your display."));
                for (id, label, symbol, battery, value) in [
                    (
                        "ac",
                        "Plugged in",
                        Icon::Plug,
                        false,
                        self.settings.plugged_in,
                    ),
                    (
                        "battery",
                        "On battery",
                        Icon::Battery,
                        true,
                        self.settings.battery,
                    ),
                ] {
                    let mut group = segments(p);
                    for fps in LIMITS {
                        group = group.child(
                            self.choice(
                                (id, fps as usize),
                                if fps == 0 {
                                    "Display".into()
                                } else {
                                    fps.to_string()
                                },
                                value == fps,
                                move |settings| {
                                    if battery {
                                        settings.battery = fps;
                                    } else {
                                        settings.plugged_in = fps;
                                    }
                                },
                                cx,
                            )
                            .when(fps == 0, |b| b.min_w(ui(74.)))
                            .flex_1(),
                        );
                    }
                    let active = self.settings.on_battery.unwrap_or(false) == battery;
                    pane = pane
                        .child(
                            strip()
                                .mb_3()
                                .child(icon(symbol, if active { p.accent } else { p.muted }))
                                .child(div().font_weight(FontWeight::MEDIUM).child(label))
                                .when(active, |s| {
                                    s.child(
                                        div()
                                            .text_size(ui(12.))
                                            .text_color(rgb(p.accent_text()))
                                            .child("Active"),
                                    )
                                })
                                .child(div().flex_1())
                                .child(limit_label(value)),
                        )
                        .child(div().mb_5().child(group));
                }
                pane.when(self.settings.on_battery.is_none(), |s| {
                    s.child(
                        div()
                            .text_color(rgb(p.muted))
                            .text_size(ui(13.))
                            .child("Power source unavailable. Using the plugged-in profile."),
                    )
                })
            }
            Page::System => {
                let running = self.sync == "running";
                let content = content.child(option(
                    p,
                    Icon::RefreshCw,
                    "Background sync",
                    if let Some(recovery) = self.sync_recovery {
                        format!(
                            "{}. {} items checked so far. The previous index stays searchable.",
                            recovery.title(),
                            crate::table::item_number(recovery.checked as usize)
                        )
                    } else if self.sync.is_empty() {
                        "Checking status…".into()
                    } else {
                        format!("Sync is {}.", self.sync)
                    },
                    Switch::new("sync-pref")
                        .checked(running)
                        .accessibility_label("Background sync")
                        .disabled(!matches!(
                            self.sync.as_str(),
                            "running" | "stopped" | "paused" | "waiting"
                        ))
                        .on_click(cx.listener(|this, on: &bool, _, cx| this.set_sync(*on, cx))),
                ));
                content.child(self.login_option(cx))
                    .child(option(
                        p, Icon::PanelsTopLeft, "Reopen folder tabs",
                        "Reopen local and indexed folders in the last window’s layout. Searches aren’t saved.",
                        Switch::new("remember-tabs")
                            .checked(Self::remember_tabs(cx))
                            .accessibility_label("Reopen folder tabs")
                            .on_click(cx.listener(|this, on: &bool, _, cx| this.set_remember_tabs(*on, cx))),
                    ))
                    .child(option(
                        p, Icon::House, "Open Dashboard on launch",
                        "Show pinned items and recent files first. Restored tabs stay open behind Dashboard.",
                        Switch::new("start-dashboard")
                            .checked(self.settings.start_dashboard)
                            .accessibility_label("Open Dashboard on launch")
                            .on_click(cx.listener(|this, on: &bool, w, cx| this.change_preferences(w, cx, |p| p.start_dashboard = *on))),
                    ))
                    .child(option(
                        p, Icon::FileText, "Remember recent files",
                        "Keep 20 recent files and use them with frequently visited folders to rank searches. Turning this off clears both.",
                        Switch::new("remember-files")
                            .checked(self.settings.remember_files)
                            .accessibility_label("Remember recent files")
                            .on_click(cx.listener(|this, on: &bool, w, cx| {
                                this.change_preferences(w, cx, |p| p.remember_files = *on);
                                if !on { this.clear_recent_files(cx); }
                            })),
                    ))
                    .child(option(
                        p,
                        Icon::Activity,
                        "Engine diagnostics",
                        "Check the local indexing engine.",
                        self.check_button("check-engine", cx),
                    ))
                    .children(s.result.clone())
            }
            Page::Indexing => self.drives_panel(cx),
        }
    }

    fn developer_settings(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let mut positions = segments(p);
        for (index, dock) in console::Dock::ALL.into_iter().enumerate() {
            positions = positions.child(self.choice(
                ("console-dock", index),
                dock.label(),
                self.settings.console_dock == dock,
                move |prefs| prefs.console_dock = dock,
                cx,
            ));
        }
        let toggle = if self.console_open() {
            "Close console"
        } else {
            "Open console"
        };
        let heading = strip()
            .pb_2()
            .child(
                div()
                    .flex_1()
                    .text_size(ui(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Developer tools"),
            )
            .child(
                Button::new("settings-open-console")
                    .compact()
                    .icon(gpui_component::Icon::default().path(Icon::Terminal.path()))
                    .label(toggle)
                    .tooltip("Toggle console (F12)")
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_console(w, cx))),
            );
        let developer_mode = Switch::new("developer-mode")
            .checked(self.settings.developer_mode)
            .accessibility_label("Developer mode")
            .on_click(cx.listener(|this, on: &bool, w, cx| {
                this.change_preferences(w, cx, |p| p.developer_mode = *on)
            }));
        let expand = Switch::new("expand-console")
            .checked(self.settings.expand_console)
            .accessibility_label("Expand window for console")
            .on_click(cx.listener(|this, on: &bool, w, cx| {
                this.change_preferences(w, cx, |p| p.expand_console = *on)
            }));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(heading)
            .child(option(
                p,
                Icon::Code,
                "Developer mode",
                "Show activity, engine output and sync logs. These can include private filenames and paths. Turning this off clears activity and engine output from memory.",
                developer_mode,
            ))
            .child(option(
                p,
                Icon::PanelRight,
                "Console position",
                "Dock the console below the files or on either side. Narrow windows use the bottom edge.",
                positions,
            ))
            .child(option(
                p,
                Icon::Maximize,
                "Expand window for console",
                "Keep the file view the same size when there’s room. Closing the console restores the window unless you moved or resized it.",
                expand,
            ))
            .child(
                div()
                    .py_2()
                    .text_size(ui(12.))
                    .text_color(rgb(p.muted))
                    .child("Press F12 to toggle the console. Drag its edge to resize it, or double-click the handle to reset it."),
            )
    }

    fn back_to_files(&self, compact: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        gpui_component::button::Button::new("back-to-files")
            .ghost()
            .compact()
            .icon(gpui_component::Icon::default().path(Icon::ArrowLeft.path()))
            .accessibility_label("Back to files")
            .when(!compact, |b| b.label("Back"))
            .tooltip("Back to files (Esc)")
            .on_click(cx.listener(|this, _, w, cx| {
                this.leave_settings(cx);
                this.focus.focus(w, cx);
            }))
    }

    pub(crate) fn settings_panel(
        &self,
        width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = self.palette();
        let compact = width < 790.;
        let page = if self.drives.open {
            Page::Indexing
        } else {
            self.settings.session.page
        };
        let page_key = match page {
            Page::Appearance => "appearance",
            Page::Split => "split-view",
            Page::Developer => "developer",
            Page::Indexing => "indexing",
            Page::Performance => "performance",
            Page::System => "system",
        };
        let mut tabs = strip()
            .id("settings-tabs")
            .flex_1()
            .min_w_0()
            .gap_1()
            .flex_wrap();
        for (label, tab, glyph) in [
            ("Appearance", Page::Appearance, Icon::Palette),
            ("Split view", Page::Split, Icon::Columns2),
            ("Indexing", Page::Indexing, Icon::HardDrive),
            ("Performance", Page::Performance, Icon::Gauge),
            ("System", Page::System, Icon::SlidersHorizontal),
            ("Developer", Page::Developer, Icon::Terminal),
        ] {
            let active = page == tab;
            tabs = tabs.child(
                Button::new(("settings-tab", tab as usize))
                    .ghost()
                    .compact()
                    .flex_shrink_0()
                    .when(!compact, |b| {
                        b.icon(gpui_component::Icon::default().path(glyph.path()))
                    })
                    .when(compact, |b| b.px_1().text_size(ui(13.)))
                    .label(label)
                    .selected(active)
                    .when(active, |b| b.bg(rgb(p.select)).text_color(rgb(p.accent)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !active {
                            this.select_settings_page(tab, cx);
                        }
                    })),
            );
        }
        let heading = strip()
            .px_3()
            .py(ui(7.))
            .flex_shrink_0()
            .child(self.back_to_files(compact, cx))
            .child(tabs);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(heading)
            .children(self.settings.session.save_error.clone())
            .child(
                div()
                    .id(("settings-page", page as usize))
                    .flex_1()
                    .min_h_0()
                    .px_4()
                    .py_3()
                    .child(self.settings_content(page, cx).max_w(ui(840.)))
                    .map(|el| self.smooth.vertical_with_scrollbar(page_key, el, cx))
                    .flex_1(),
            )
    }
}
