use super::*;

mod archives;
mod breadcrumbs;
mod columns;
mod empty;
mod filters;
mod folders;
mod gallery;
mod pins;
mod status;
mod toolbar;
pub(crate) use archives::{ArchiveIcon, file_art};
use chrono::{DateTime, Local};
pub(crate) use columns::{Grid, Resizing};
pub(crate) use folders::FolderIcon;
pub(crate) use gallery::{Anchor, GallerySize, ZoomWheel};
use gpui_component::{Disableable, Selectable, input::Input};
use gpui_kit_assets::IconName as Icon;
pub(crate) use pins::PinEditor;
pub(crate) use status::Status;
pub(crate) use toolbar::{ToolbarFallbacks, pane_inset};

use crate::navigation::Column;
use gpui_component::menu::{DropdownMenu, PopupMenuItem};

#[derive(Clone, Copy)]
pub(crate) struct Palette {
    light: bool,
    pub base: u32,
    pub panel: u32,
    pub line: u32,
    pub hover: u32,
    pub select: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub transparency: u8,
}
// Visible timestamps recur on every scroll frame. Bound retained strings independently
// of the number of indexed files and discard them on a new listing.
#[derive(Default)]
pub(crate) struct DateCache(std::cell::RefCell<std::collections::HashMap<i64, SharedString>>);

impl DateCache {
    fn label(&self, ms: i64) -> SharedString {
        let mut cache = self.0.borrow_mut();
        if let Some(value) = cache.get(&ms) {
            return value.clone();
        }
        if cache.len() >= 512 {
            cache.clear();
        }
        let label = DateTime::from_timestamp_millis(ms)
            .map(|d| d.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_else(|| "—".into());
        cache.entry(ms).or_insert_with(|| label.into()).clone()
    }
}

pub(crate) const SIDEBAR: f32 = 206.;
const INSPECTOR: f32 = 265.;

const TOOLBAR_HEIGHT: f32 = 44.;
const HEADER_HEIGHT: f32 = 34.;
const TITLE_HEIGHT: f32 = 48.;

fn build_label(
    version: &str,
    number: &str,
    channel: Option<&str>,
    revision: Option<&str>,
) -> String {
    let number = number.trim();
    let suffix = match channel {
        Some("stable") => "",
        Some("beta") => "beta",
        _ => return format!("v{version} B{number} dev"),
    };
    let mut label = format!("v{version}{suffix}:b{number}");
    if let Some(sha) = revision.filter(|s| !s.is_empty()) {
        label.push_str(".g");
        label.push_str(sha);
    }
    label
}

static BUILD_LABEL: std::sync::LazyLock<SharedString> = std::sync::LazyLock::new(|| {
    build_label(
        env!("CARGO_PKG_VERSION"),
        include_str!("../BUILD_NUMBER"),
        option_env!("JFFI_CHANNEL"),
        option_env!("JFFI_COMMIT"),
    )
    .into()
});

pub(crate) fn build_description() -> String {
    match option_env!("JFFI_COMMIT") {
        Some(sha) if !sha.is_empty() && BUILD_LABEL.ends_with(" dev") => {
            format!("{} · g{sha}", *BUILD_LABEL)
        }
        _ => BUILD_LABEL.to_string(),
    }
}

fn section(name: &'static str, p: Palette) -> Div {
    row()
        .h(ui(HEADER_HEIGHT))
        .px_2()
        .text_size(ui(12.))
        .text_color(rgb(p.muted))
        .child(name)
}

const CATEGORIES: [(&str, &str, Icon); 8] = [
    ("All types", "", Icon::Layers),
    ("Images", "images", Icon::Image),
    ("Video", "video", Icon::Film),
    ("Audio", "audio", Icon::Music),
    ("Documents", "documents", Icon::FileText),
    ("Code", "code", Icon::Code),
    ("Archives", "archives", Icon::Archive),
    ("Other", "other", Icon::File),
];

pub(crate) fn category_key(key: &str) -> Option<&'static str> {
    CATEGORIES
        .into_iter()
        .find(|(_, id, _)| *id == key)
        .map(|(_, id, _)| id)
}

pub(crate) fn category_info(key: &str) -> (&'static str, Icon) {
    CATEGORIES
        .into_iter()
        .find(|(_, id, _)| *id == key)
        .map_or(("Other", Icon::File), |(label, _, icon)| (label, icon))
}

pub(crate) fn type_label(kind: &str) -> String {
    match kind {
        "zip" => "ZIP archive",
        "rar" => "RAR archive",
        "7z" => "7Z archive",
        "raw-image" => "RAW image",
        "webp" => "WebP",
        "webm" => "WebM",
        "quicktime" => "QuickTime",
        "word" => "Word",
        "excel" => "Excel",
        "powerpoint" => "PowerPoint",
        "markdown" => "Markdown",
        "javascript" => "JavaScript",
        "typescript" => "TypeScript",
        "cpp" => "C++",
        "python" => "Python",
        "rs" => "Rust",
        "cs" => "C#",
        "java" => "Java",
        "go" => "Go",
        "zig" => "Zig",
        "swift" => "Swift",
        "pages" => "Pages",
        "numbers" => "Numbers",
        "key" => "Keynote",
        "vue" => "Vue",
        "svelte" => "Svelte",
        _ => return kind.to_ascii_uppercase(),
    }
    .into()
}

struct DragLabel(String);
impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .rounded_md()
            .bg(rgb(0x333335))
            .text_color(rgb(0xf1f1f1))
            .child(self.0.clone())
    }
}
impl Palette {
    pub(crate) fn error(self) -> u32 {
        if self.light { 0x9d2438 } else { 0xffaca9 }
    }

    pub(crate) fn mint(self) -> u32 {
        if self.light { 0x08745f } else { 0x7ddbc2 }
    }

    pub(crate) fn success(self) -> u32 {
        if self.light { 0x11763b } else { 0x50e887 }
    }

    // Keep the full accent on buttons. Text over glass needs more contrast
    // as the backdrop starts showing through, especially on a tinted row.
    pub(crate) fn accent_text(self) -> u32 {
        let start = if self.light { 7 } else { 20 };
        let strength = f32::from(self.transparency.saturating_sub(start))
            / f32::from(settings::MAX_TRANSPARENCY - start);
        u32::from(rgb(self.accent).blend(rgb(self.text).alpha(0.85 * strength))) >> 8
    }

    pub(crate) fn active_background(self) -> Rgba {
        rgb(self.accent).alpha(0.13)
    }

    pub(crate) fn file_selection(self) -> Rgba {
        // Keep the same tint in the setup sample, Details and Gallery.
        let fade = f32::from(self.transparency.saturating_sub(30)) * 0.008;
        rgb(self.accent).alpha(0.20 - fade)
    }

    pub(crate) fn category_color(self, category: &str) -> u32 {
        let (light, dark) = match category {
            "images" => return self.mint(),
            "video" => (0x7244ac, 0xc3a5ff),
            "audio" => (0xa43269, 0xf6a3c8),
            "documents" => (0x2466ad, 0x8dbfff),
            "code" => (0x007184, 0x74d6e8),
            "archives" => (0x905711, 0xeec183),
            _ => return self.muted,
        };
        if self.light { light } else { dark }
    }

    pub(crate) fn accent_hover(self) -> Rgba {
        if self.accent == Self::new(self.light).accent {
            return rgb(if self.light { 0x414142 } else { 0xd6d6d7 });
        }
        // Keep the chosen hue while adding contrast to colored buttons.
        rgb(self.accent).blend(rgba((self.text << 8) | 0x30))
    }

    pub(crate) fn new(light: bool) -> Self {
        if light {
            Palette {
                light,
                base: 0xf6f6f5,
                panel: 0xececeb,
                line: 0x878789,
                hover: 0xe4e4e3,
                select: 0xd4d4d4,
                text: 0x19191a,
                muted: 0x515153,
                accent: 0x202022,
                transparency: 0,
            }
        } else {
            Palette {
                light,
                base: 0x0c0c0d,
                panel: 0x111112,
                line: 0x919193,
                hover: 0x2b2b2d,
                select: 0x3b3b3d,
                text: 0xececed,
                muted: 0xb4b4b7,
                accent: 0xf3f3f4,
                transparency: 0,
            }
        }
    }
}

pub(crate) fn apply_theme(preferences: &settings::Preferences, cx: &mut App) {
    let light = preferences.light;
    let p = preferences.palette_for(light);
    let alpha = preferences.popup_alpha();
    Theme::update(cx, |t| {
        t.font_size = preferences.zoom.rem_size();
        // Root paints this token underneath every window. The explorer owns the tint.
        t.background = gpui::transparent_black();
        t.foreground = rgb(p.text).into();
        t.popover = rgba((p.base << 8) | alpha).into();
        t.popover_foreground = t.foreground;
        t.accent = rgba((p.select << 8) | alpha).into();
        t.list_hover = rgba((p.hover << 8) | alpha).into();
        t.accent_foreground = t.foreground;
        t.muted = rgb(p.hover).into();
        t.muted_foreground = rgb(p.muted).into();
        t.border = rgba((p.line << 8) | 0x51).into();
        t.input = t.border;
        t.ring = rgb(p.accent).into();
        t.primary = t.ring;
        t.switch = rgb(if light { 0x77777a } else { 0x646466 }).into();
        t.switch_thumb = rgb(if light { 0xf6f6f5 } else { 0x141415 }).into();
        t.primary_foreground = rgb(p.base).into();
        t.primary_hover = p.accent_hover().into();
        t.primary_active = t.primary_hover;
        t.button_primary = t.primary;
        t.button_primary_foreground = t.primary_foreground;
        t.button_primary_hover = t.primary_hover;
        t.button_primary_active = t.primary_active;
        t.slider_bar = t.primary;
        t.slider_thumb = t.primary;
        t.secondary = rgb(p.hover).into();
        t.secondary_foreground = t.foreground;
        t.secondary_hover = t.accent;
        t.secondary_active = t.accent;
        t.title_bar = rgb(p.panel).into();
    });
}

impl Explorer {
    pub(crate) fn palette(&self) -> Palette {
        self.settings.palette_for(self.settings.light)
    }
}

fn row() -> Div {
    div().flex().items_center().gap_2()
}
pub(crate) fn shortcut_label(label: &'static str) -> SharedString {
    if cfg!(target_os = "macos") && label.contains("Ctrl+") {
        label
            .replace("Ctrl+Y", "⇧⌘Z")
            .replace("Ctrl+Shift+", "⇧⌘")
            .replace("Ctrl+Alt+", "⌥⌘")
            .replace("Ctrl+", "⌘")
            .into()
    } else {
        label.into()
    }
}

pub(crate) fn tool(
    id: &'static str,
    glyph: impl Into<gpui_component::Icon>,
    label: &'static str,
) -> gpui_component::button::Button {
    tool_button(id, label).icon(glyph.into())
}

fn tool_button(id: &'static str, label: &'static str) -> gpui_component::button::Button {
    use gpui_component::button::{Button, ButtonVariants};
    let label = shortcut_label(label);
    Button::new(id)
        .ghost()
        .tooltip(label.clone())
        .accessibility_label(label)
}

const ICON_SIDE: f32 = 16.;
pub(crate) const DETAIL_ART: f32 = 24.;

pub(crate) fn icon(name: Icon, color: u32) -> Svg {
    svg()
        .path(name.path())
        .size(ui(ICON_SIDE))
        .flex_shrink_0()
        .text_color(rgb(color))
}

// A thumbnail can arrive several frames after a row first appears.
// Keep its name, inline editor and action buttons in the same position.
fn detail_icon(name: Icon, color: u32) -> Svg {
    icon(name, color).mx(ui((DETAIL_ART - ICON_SIDE) * 0.5))
}

fn text_fits(text: &SharedString, room: f32, window: &Window) -> bool {
    if text.len() > 4096 || text.contains(['\n', '\r']) {
        return false;
    }
    let style = window.text_style();
    let size = style.font_size.to_pixels(window.rem_size());
    let run = style.to_run(text.len());
    window
        .text_system()
        .shape_line(text.clone(), size, &[run], None)
        .width
        <= (ui(room) * window.rem_size()).floor()
}

fn button(p: Palette, id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    row()
        .id(id)
        .h(ui(30.))
        .px_2()
        .rounded_md()
        .cursor_pointer()
        .text_color(rgb(p.muted))
        .hover(move |s| s.bg(rgb(p.hover)).text_color(rgb(p.text)))
        .child(label.into())
}
pub(crate) fn bytes(size: Option<u64>) -> String {
    let Some(size) = size else {
        return "—".into();
    };
    let mut value = size as f64;
    for unit in ["B", "KB", "MB", "GB", "TB"] {
        if value < 1024. || unit == "TB" {
            return if unit == "B" {
                format!("{size} B")
            } else {
                format!("{value:.1} {unit}")
            };
        }
        value /= 1024.;
    }
    unreachable!()
}

impl Explorer {
    pub(crate) fn at_home(&self) -> bool {
        self.roots.is_empty() && self.query.live.is_none()
    }

    fn sidebar(
        &self,
        reveal: f32,
        short: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = self.palette();
        let active_query = if self.right_active {
            self.split
                .as_ref()
                .map(|p| &p.read(cx).query)
                .unwrap_or(&self.query)
        } else {
            &self.query
        };
        let pinned = self.layout.pinned_search(active_query, &self.roots);
        let mut roots = div()
            .id("roots")
            .flex_1()
            .min_h_0()
            .map(|el| self.smooth.vertical("roots", el, cx));
        if !self.layout.favorites.is_empty() {
            roots = roots.child(section("Pinned", p));
            for (i, pin) in self.layout.favorites.iter().enumerate() {
                roots = roots.child(self.pinned_item(i, pin, active_query, pinned, cx));
            }
        }
        let settings = self.section_open();
        if self.roots.is_empty() {
            roots = roots.child(section("Quick access", p));
            for (i, (name, glyph)) in [
                ("Desktop", Icon::PanelsTopLeft),
                ("Downloads", Icon::ArrowDown),
                ("Documents", Icon::FileText),
                ("Pictures", Icon::Image),
            ]
            .into_iter()
            .enumerate()
            {
                let Some(path) = self.places[i].clone() else {
                    continue;
                };
                if self.layout.local_pinned(&path) {
                    continue;
                }
                let active = !settings && active_query.live.as_ref() == Some(&path);
                roots = roots.child(
                    row()
                        .id(("place", i))
                        .px_2()
                        .h(px(self.file_row_height()))
                        .rounded_md()
                        .cursor_pointer()
                        .hover(move |s| s.bg(rgba((p.text << 8) | 0x12)))
                        .when(active, |s| s.bg(rgb(p.select)))
                        .child(icon(glyph, p.muted))
                        .child(name)
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.leave_settings(cx);
                            this.in_active_pane(cx, |pane, cx| pane.visit(path.clone(), w, cx))
                        })),
                );
            }
        }
        let heading = row()
            .id("drives-heading")
            .h(ui(35.))
            .px_2()
            .rounded_md()
            .cursor_pointer()
            .hover(move |s| s.bg(rgba((p.text << 8) | 0x12)))
            .child(icon(Icon::HardDrive, p.muted))
            .child(div().flex_1().child("Drives"))
            .child(icon(Icon::ChevronRight, p.muted).with_transformation(
                gpui::Transformation::rotate(gpui::radians(std::f32::consts::FRAC_PI_2 * reveal)),
            ))
            .on_click(cx.listener(|this, _, _, cx| {
                this.drives_collapsed = !this.drives_collapsed;
                if !this.drives_collapsed {
                    this.refresh_storage(cx);
                }
                cx.notify();
            }));
        const DRIVE_HEIGHT: f32 = 42.;
        let mut drive_count = 0;
        let mut drives = div()
            .id("drive-list")
            .max_h(relative(0.35 * reveal))
            .opacity(reveal)
            .map(|el| self.smooth.vertical("drive-list", el, cx));
        if reveal > 0. {
            for (i, (path, label)) in self.drives.sidebar_drives(&self.roots).enumerate() {
                drive_count += 1;
                let choice = path.to_owned();
                let target = std::path::PathBuf::from(path);
                drives = drives.child(
                    row()
                        .id(("unindexed", i))
                        .group("available-drive")
                        .px_2()
                        .h(ui(DRIVE_HEIGHT))
                        .rounded_md()
                        .cursor_pointer()
                        .text_color(rgb(p.muted))
                        .hover(move |s| s.bg(rgba((p.text << 8) | 0x12)))
                        .child(
                            div()
                                .relative()
                                .size(ui(16.))
                                .child(
                                    div()
                                        .group_hover("available-drive", |s| s.invisible())
                                        .child(icon(Icon::HardDrive, p.muted)),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .id(("index-drive", i))
                                        .invisible()
                                        .group_hover("available-drive", |s| s.visible())
                                        .child(icon(Icon::Plus, p.text))
                                        .tooltip(|w, cx| {
                                            gpui_component::tooltip::Tooltip::new("Index drive")
                                                .build(w, cx)
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.drives.choose_drive(choice.clone());
                                            this.open_drives(cx);
                                        })),
                                ),
                        )
                        .child(self.storage.drive_meter(path, label.clone(), p))
                        .tooltip(move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(format!(
                                "{label} · Browse without indexing"
                            ))
                            .build(w, cx)
                        })
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.leave_settings(cx);
                            this.in_active_pane(cx, |pane, cx| pane.visit(target.clone(), w, cx))
                        })),
                );
            }
        }
        let mut folders = false;
        for drive in [true, false] {
            if drive && reveal == 0. {
                continue;
            }
            for r in &self.roots {
                let name = self.drives.drive_title(&r.path);
                let path = std::path::Path::new(&r.path);
                if name.is_some() != drive {
                    continue;
                }
                if !drive && !folders {
                    roots = roots.child(section("Indexed folders", p));
                    folders = true;
                }
                let id = r.root_id;
                let active = !settings
                    && pinned.is_none()
                    && active_query.root == Some(id)
                    && !active_query.searching()
                    && !active_query
                        .trail
                        .last()
                        .is_some_and(|folder| self.is_pinned(id, folder.id));
                let title = name.unwrap_or_else(|| {
                    path.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&r.path)
                        .to_owned()
                });
                let full = if drive {
                    let state = if r.offline {
                        "Offline"
                    } else if r.indexing {
                        "Indexing"
                    } else {
                        "Indexed"
                    };
                    format!("{title} · {state} · {}", r.path)
                } else {
                    r.path.clone()
                };
                let item = self.drop_target(
                    row()
                        .id(("root", id as usize))
                        .on_mouse_down(
                            MouseButton::Middle,
                            cx.listener(move |this, _, w, cx| {
                                this.in_active_pane(cx, |pane, cx| {
                                    pane.open_folder_tab(id, vec![], w, cx)
                                })
                            }),
                        )
                        .h(px(if drive {
                            self.settings.zoom.scale(DRIVE_HEIGHT)
                        } else {
                            self.file_row_height()
                        }))
                        .px_2()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(move |s| s.bg(rgba((p.text << 8) | 0x10)))
                        .when(active, |s| {
                            s.bg(p.active_background()).text_color(rgb(p.accent_text()))
                        })
                        .child(icon(
                            if drive { Icon::HardDrive } else { Icon::Folder },
                            if active || (drive && !r.offline) {
                                p.accent
                            } else {
                                p.muted
                            },
                        ))
                        .child(if drive && !r.offline {
                            self.storage.drive_meter(&r.path, title, p)
                        } else {
                            div().flex_1().min_w_0().truncate().child(title)
                        })
                        .when(r.offline, |s| s.child(div().text_xs().child("Offline")))
                        .when(r.indexing, |s| s.child(icon(Icon::RefreshCw, p.accent)))
                        .tooltip(move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(full.clone()).build(w, cx)
                        })
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.leave_settings(cx);
                            this.in_active_pane(cx, |pane, cx| pane.navigate(id, vec![], w, cx))
                        })),
                    id,
                    0,
                    cx,
                );
                if drive {
                    drive_count += 1;
                    drives = drives.child(item);
                } else {
                    roots = roots.child(item);
                }
            }
        }
        if !self.roots.is_empty() {
            roots = roots.child(section("File types", p));
            let mut filters = div().flex().flex_col();
            for (i, (label, category, symbol)) in CATEGORIES.into_iter().enumerate().skip(1) {
                let active = !settings
                    && pinned.is_none()
                    && active_query.searching()
                    && active_query.global_scope()
                    && active_query.category == category;
                filters = filters.child(
                    row()
                        .id(("filter", i))
                        .px_2()
                        .h(ui(28.))
                        .rounded_md()
                        .cursor_pointer()
                        .hover(move |s| s.bg(rgba((p.text << 8) | 0x12)))
                        .when(active, |s| s.bg(rgb(p.select)).text_color(rgb(p.accent)))
                        .child(icon(symbol, p.category_color(category)))
                        .child(div().flex_1().child(label))
                        .when(active, |s| s.child(icon(Icon::Check, p.accent)))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.leave_settings(cx);
                            this.in_active_pane(cx, |pane, cx| {
                                pane.focus.focus(w, cx);
                                pane.query.set_category(category, true);
                                pane.load(false, cx);
                            });
                        })),
                );
            }
            roots = roots.child(filters);
        }
        let sidebar = div()
            .flex()
            .flex_col()
            .w(ui(SIDEBAR))
            .min_h_0()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .flex_shrink_0()
            .px_3()
            .child(
                row()
                    .id("dashboard")
                    .role(Role::Button)
                    .aria_label("Dashboard")
                    .aria_selected(self.dashboard.open)
                    .tooltip(|w, cx| {
                        gpui_component::tooltip::Tooltip::new(shortcut_label(
                            "Dashboard (Ctrl+Shift+H)",
                        ))
                        .build(w, cx)
                    })
                    .mt(ui(4.))
                    .h(ui(TOOLBAR_HEIGHT - 8.))
                    .px_2()
                    .rounded_md()
                    .flex_shrink_0()
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgba((p.text << 8) | 0x12)))
                    .when(self.dashboard.open, |s| s.bg(p.active_background()))
                    .child(icon(
                        Icon::House,
                        if self.dashboard.open {
                            p.accent
                        } else {
                            p.muted
                        },
                    ))
                    .child("Dashboard")
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_dashboard(w, cx))),
            )
            .child(
                row()
                    .id("storage")
                    .role(Role::Button)
                    .aria_label("Storage")
                    .aria_selected(self.storage.open)
                    .flex_shrink_0()
                    .my(ui(4.))
                    .h(ui(TOOLBAR_HEIGHT - 8.))
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgba((p.text << 8) | 0x12)))
                    .when(self.storage.open, |s| s.bg(p.active_background()))
                    .child(icon(
                        Icon::ChartPie,
                        if self.storage.open { p.accent } else { p.muted },
                    ))
                    .child("Storage")
                    .on_click(cx.listener(|this, _, w, cx| {
                        if this.storage.open {
                            this.close_storage(w, cx);
                        } else {
                            this.open_storage(cx);
                            this.focus.focus(w, cx);
                        }
                    })),
            );
        // When docked below a short window, put drives in the scroll area
        // so the Settings button remains reachable and clear of the console.
        let drives =
            (reveal > 0.).then(|| drives.h(ui(DRIVE_HEIGHT * drive_count as f32 * reveal)));
        let sidebar = if short {
            sidebar.child(roots.child(heading).children(drives))
        } else {
            sidebar.child(roots.pb_2()).child(heading).children(drives)
        };
        sidebar.child(
            row()
                .id("settings")
                .role(Role::Button)
                .aria_label("Settings")
                .h(ui(35.))
                .px_2()
                .rounded_md()
                .cursor_pointer()
                .hover(move |s| s.bg(rgba((p.text << 8) | 0x12)))
                .when(self.drives.open || self.settings.open, |s| {
                    s.bg(p.active_background()).text_color(rgb(p.accent_text()))
                })
                .child(icon(
                    Icon::Settings,
                    if self.drives.open || self.settings.open {
                        p.accent
                    } else {
                        p.muted
                    },
                ))
                .child("Settings")
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.focus.focus(w, cx);
                    this.open_settings(cx);
                })),
        )
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = self.palette();
        let mut header = row()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    this.header_menu(event.position, w, cx);
                }),
            )
            .h(ui(HEADER_HEIGHT))
            .gap_0()
            .px(ui(columns::INSET))
            .text_size(ui(12.))
            .on_drag_move(cx.listener(Self::drag_columns))
            .flex_shrink_0();
        let mut edge = columns::INSET;
        let mut prev = None;
        for col in self.visible_columns() {
            if let Some(left) = prev {
                header = header.child(self.column_grip(left, col, edge + columns::GAP * 0.5, cx));
                edge += columns::GAP;
            }
            prev = Some(col);
            edge += self.grid.width(col);
            let key = col.sort();
            let active = self
                .query
                .sort
                .or_else(|| (!self.query.searching()).then_some("name"))
                == Some(key);
            let width = self.grid.width(col);
            header =
                header.child(
                    button(p, key, col.label())
                        .min_w_0()
                        .when(col == Column::Name, |s| s.flex_1())
                        .when(col != Column::Name, |s| s.w(ui(width)).flex_shrink_0())
                        .when(col == Column::Size, |s| {
                            s.justify_end().tooltip(|w, cx| {
                                gpui_component::tooltip::Tooltip::new(
                                    "Folders show the total length of indexed files. Sparse files and shared data can use less disk space.",
                                ).build(w, cx)
                            })
                        })
                        .when(active, |s| {
                            s.child(icon(
                                if self.query.descending {
                                    Icon::ArrowDown
                                } else {
                                    Icon::ArrowUp
                                },
                                p.accent,
                            ))
                        })
                        .on_drag(col, move |_, _, _, cx| {
                            cx.new(|_| DragLabel(col.label().into()))
                        })
                        .drag_over::<Column>(move |s, _, _, _| s.bg(rgb(p.select)))
                        .on_drop(cx.listener(move |this, src: &Column, _, cx| {
                            this.move_column(*src, col, cx)
                        }))
                        .when(col != Column::Location, |s| {
                            s.on_click(cx.listener(move |this, _, _, cx| {
                                this.sort_listing(Some(key), active && !this.query.descending, cx);
                            }))
                        }),
                );
        }
        header
    }

    pub(crate) fn file_row(
        &self,
        i: usize,
        window: &Window,
        actions: bool,
        opacity: f32,
        cuts: actions::CutRows<'_>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette();
        let entry = &self.rows[i];
        let selected = self.row_highlighted(i);
        let metadata = if selected { p.text } else { p.muted };
        let editing = self.edit.is_some_and(|edit| edit.renaming(entry));
        let mut line = row()
            .id(("entry", entry.id as usize))
            .when(actions, |s| s.group("file"))
            .on_hover(cx.listener(|_, _, _, cx| cx.notify()))
            .gap(ui(columns::GAP))
            .px(ui(columns::INSET))
            .h(px(self.file_row_height()))
            .w_full()
            .cursor_pointer()
            .when(!selected, |s| {
                s.hover(move |s| s.bg(rgba((p.text << 8) | 0x12)))
            })
            .when(selected, |s| s.bg(p.file_selection()))
            .when(
                self.selected == Some(i) && !selected && !self.selecting_box(),
                |s| {
                    s.border_1()
                        .border_color(rgb(p.accent))
                        .px(ui(columns::INSET - 1.))
                },
            );
        for col in self.visible_columns() {
            if col == Column::Name {
                let folder = entry.kind == "directory";
                let quick = entry.kind != "sym_link" && self.grid.width(col) >= 244.;
                let thumbnail = if entry.kind == "file"
                    && let Some(archive) = ArchiveIcon::for_name(&entry.name)
                {
                    Some(
                        archive
                            .art(p, 20.)
                            .mx(ui((DETAIL_ART - 20.) * 0.5))
                            .into_any_element(),
                    )
                } else if self.settings.thumbnails && self.bench.is_none() {
                    self.thumbnail(i, cx)
                } else {
                    None
                };
                // Keep one narrow-pane menu and preserve space for long names.
                let right = if quick { 8. } else { 2. };
                let reserve = right + if quick { 64. } else { 32. };
                let cell = row()
                    .min_w_0()
                    .flex_1()
                    .h_full()
                    .pl_2()
                    .pr(ui(right))
                    .child(thumbnail.unwrap_or_else(|| {
                        let (glyph, color) = match (entry.kind.as_str(), entry.file_type.as_deref())
                        {
                            ("directory", _) => {
                                return self
                                    .folder_icon(entry)
                                    .art(p, 18.)
                                    .mx(ui((DETAIL_ART - 18.) * 0.5))
                                    .into_any_element();
                            }
                            ("sym_link", _) => (Icon::Link, p.muted),
                            (_, Some("excel" | "csv" | "tsv" | "ods" | "numbers")) => {
                                (Icon::FileSpreadsheet, p.mint())
                            }
                            _ => (
                                category_info(&entry.category).1,
                                p.category_color(&entry.category),
                            ),
                        };
                        detail_icon(glyph, color).into_any_element()
                    }));
                if editing {
                    line = line.child(cell.child(self.name_field(
                        "Rename",
                        self.grid.width(col) >= 218.,
                        cx,
                    )));
                    continue;
                }
                let room = self.grid.width(col) - 8. - DETAIL_ART - 8. - reserve;
                let name: SharedString = entry.name.clone().into();
                line = line.aria_label(name.clone()).aria_selected(selected);
                let label = div()
                    .min_w_0()
                    .truncate()
                    .text_ellipsis_middle()
                    .child(name.clone());
                let label = if actions && !text_fits(&name, room, window) {
                    label
                        .id(("full-file-name", i))
                        .tooltip(move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(name.clone()).build(w, cx)
                        })
                        .into_any_element()
                } else {
                    label.into_any_element()
                };
                line = line.child(
                    cell.child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .h_full()
                            .flex()
                            .items_center()
                            .child(label)
                            .child(
                                self.box_source(
                                    div()
                                        .id(("name-space", i))
                                        .flex_1()
                                        .min_w_0()
                                        .h_full()
                                        .cursor(CursorStyle::Arrow),
                                    cx,
                                ),
                            ),
                    )
                    // Keep truncation stable while omitting inactive buttons and tooltips.
                    .when(!actions, |s| s.pr(ui(reserve)))
                    .when(actions && quick, |s| {
                        s.child(
                            row()
                                .id(("quick", i))
                                .role(Role::Button)
                                .aria_label(if folder { "Toggle pin" } else { "Preview file" })
                                .tooltip(move |w, cx| {
                                    gpui_component::tooltip::Tooltip::new(if folder {
                                        "Toggle pin"
                                    } else {
                                        "Preview file (Space)"
                                    })
                                    .build(w, cx)
                                })
                                .px_1()
                                .h(ui(26.))
                                .rounded_md()
                                .invisible()
                                .group_hover("file", |s| s.visible())
                                .hover(move |s| s.bg(rgb(p.select)))
                                .child(icon(
                                    if folder {
                                        if self.entry_pinned(entry) {
                                            Icon::PinOff
                                        } else {
                                            Icon::Pin
                                        }
                                    } else {
                                        Icon::Eye
                                    },
                                    p.muted,
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if folder {
                                        this.toggle_pin(i, cx);
                                    } else {
                                        this.show_preview(i, cx);
                                    }
                                })),
                        )
                    })
                    .when(actions, |s| {
                        s.child(
                            div()
                                .id(("more", i))
                                .size(ui(24.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .role(Role::Button)
                                .aria_label("More actions")
                                .rounded_md()
                                .invisible()
                                .group_hover("file", |s| s.visible())
                                .hover(move |s| s.bg(rgb(p.select)))
                                .child(icon(Icon::Ellipsis, p.muted))
                                .tooltip(|w, cx| {
                                    gpui_component::tooltip::Tooltip::new("More actions")
                                        .build(w, cx)
                                })
                                .on_click(cx.listener({
                                    let key = (entry.root_id, entry.id);
                                    move |this, e: &ClickEvent, w, cx| {
                                        cx.stop_propagation();
                                        this.entry_menu(key, e.position(), w, cx);
                                    }
                                })),
                        )
                    }),
                );
                continue;
            }
            if col == Column::Location {
                let room = self.grid.width(col) - 16.;
                let path = self.location_labels.result_in(
                    &self.query,
                    entry,
                    self.generation,
                    room,
                    |s| text_fits(s, room, window),
                );
                let key = actions::key(entry);
                let view = cx.weak_entity();
                line = line.child(
                    div()
                        .id(("location", i))
                        .w(ui(self.grid.width(col)))
                        .flex_shrink_0()
                        .min_w_0()
                        .px_2()
                        .truncate()
                        .text_color(rgb(metadata))
                        .hover(|s| s.underline())
                        .text_ellipsis_middle()
                        .child(path)
                        .tooltip(move |w, cx| {
                            // Build long OS paths only on hover, never while scrolling.
                            let path = view.upgrade().and_then(|v| {
                                let pane = v.read(cx);
                                let row = pane.rows.get(i).filter(|r| actions::key(r) == key)?;
                                let root = pane.roots.iter().find(|r| r.root_id == key.0)?;
                                Some(navigation::path_label(&root.path, &row.trail))
                            });
                            gpui_component::tooltip::Tooltip::new(
                                path.unwrap_or_else(|| "Location unavailable".into()),
                            )
                            .build(w, cx)
                        })
                        .on_click(cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            if this.query.searching()
                                && this.rows.get(i).is_some_and(|r| actions::key(r) == key)
                            {
                                this.activate(i, true, w, cx);
                            }
                        })),
                );
                continue;
            }
            let value: SharedString = if col == Column::Modified {
                entry
                    .modified_ms
                    .map(|ms| self.dates.label(ms))
                    .unwrap_or_else(|| "—".into())
            } else {
                match col {
                    Column::Type => match entry.kind.as_str() {
                        "directory" => "Folder".into(),
                        "sym_link" => "Link".into(),
                        _ if self.grid.width(col) < 104. && entry.category == "archives" => entry
                            .file_type
                            .as_deref()
                            .map_or_else(|| "Archive".into(), str::to_ascii_uppercase),
                        _ => entry
                            .file_type
                            .as_deref()
                            .map_or_else(|| "File".into(), type_label),
                    },
                    Column::Size => {
                        bytes(entry.display_size(&self.sizes.values, self.query.searching()))
                    }
                    Column::Category if entry.kind == "file" => {
                        category_info(&entry.category).0.into()
                    }
                    Column::Extension => entry.extension.clone().unwrap_or_else(|| "—".into()),
                    _ => "—".into(),
                }
                .into()
            };
            line = line.child(columns::metadata_cell(
                value,
                self.grid.width(col),
                col == Column::Size,
                metadata,
                window,
            ));
        }
        if editing {
            line.cursor(CursorStyle::Arrow)
        } else {
            self.row_actions(line, i, opacity, cuts, cx)
        }
    }
}

impl Render for Explorer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let timer = self
            .record_render(window)
            .or_else(|| self.bench.as_ref().map(|b| b.scene.clone()))
            .or_else(|| self.listing_probe.as_ref()?.timer(self));
        self.workspace(window, cx)
            .when_some(timer, |shell, timer| shell.child(timer.marker()))
    }
}

impl Explorer {
    fn workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        if let Some(other) = &self.split
            && !self.section_open()
            && !self.console_filter_focused(window, cx)
        {
            self.right_active = other.read(cx).pane_focused(window, cx);
        }
        self.update_window_caption(window, cx);
        if let Some(mut bench) = self.bench.take() {
            bench.frame(self, window, cx);
            self.bench = Some(bench);
        }
        let tint = rgba((p.base << 8) | self.settings.window_alpha());
        let settings = self.section_open();
        let home = self.at_home();
        let panels = self.update_motion(window, cx);
        // Fit columns, toolbars and panes in the same design units as their
        // saved widths. Only measured scroll positions use window pixels.
        let zoom = self.settings.zoom;
        let drawer = self.console_drawer(window, panels.console);
        if !self.secondary {
            self.console_insets = drawer.insets();
        }
        let viewport_width = zoom.units(window.viewport_size().width.into());
        let width = viewport_width - self.console_insets.width();
        let available_height = zoom.units(window.viewport_size().height.into())
            - TITLE_HEIGHT
            - 36.
            - self.console_insets.bottom;
        self.file_width = if self.in_split() {
            let ratio = self.visible_ratio(window);
            (width - SIDEBAR - panes::GUTTER) * if self.secondary { 1. - ratio } else { ratio }
        } else {
            width
                - SIDEBAR
                - if self.inspector && !home {
                    INSPECTOR
                } else {
                    0.
                }
        };
        if !self.gallery && !home && !settings {
            let width = if self.in_split() {
                self.file_width
            } else {
                width - SIDEBAR - INSPECTOR * panels.inspector
            };
            self.measure_columns(width);
        }
        self.reflow_gallery();
        if !home && !settings {
            self.follow_scrollbar(cx);
            self.release_distant_rows(cx);
        }
        self.update_box(window, true);
        let title = gpui_component::TitleBar::new()
            .h(ui(TITLE_HEIGHT))
            .border_b_0()
            .bg(gpui::transparent_black());
        if self.setting_up() {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .bg(tint)
                .text_color(rgb(p.text))
                .track_focus(&self.focus)
                .capture_key_down(cx.listener(Self::zoom_key))
                .on_key_down(cx.listener(Self::key))
                .child(
                    div().flex_shrink_0().child(
                        title.child(img(crate::icon::mark(self.settings.light)).size(ui(30.))),
                    ),
                )
                .when(!self.checking_profile(), |s| {
                    s.child(self.drive_setup(window, cx))
                });
        }
        let shell = div()
            .size_full()
            .flex()
            .flex_col()
            .when(!self.secondary, |s| s.bg(tint))
            .text_color(rgb(p.text))
            .text_size(ui(14.))
            .track_focus(&self.focus)
            .when(!self.secondary, |shell| {
                shell.capture_key_down(cx.listener(Self::zoom_key))
            })
            .when_some(self.split.as_ref(), |shell, other| {
                let peer = other.clone();
                shell.capture_key_down(cx.listener(move |this, _, w, cx| {
                    // Remember where the event started before the right pane
                    // can open an editor and move focus during bubbling.
                    this.key_from_secondary = peer.read(cx).pane_focused(w, cx);
                }))
            })
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, w, cx| {
                    cx.stop_propagation();
                    if this.renaming_many() {
                        this.cancel_bulk(w, cx);
                    } else if this.preview_open() {
                        this.close_preview(cx);
                    } else if this.dashboard.open {
                        this.close_dashboard(w, cx);
                    } else if this.storage.open {
                        this.close_storage(w, cx);
                    } else if this.drives.open || this.settings.open {
                        this.leave_settings(cx);
                    } else if this.edit.is_none() {
                        this.go_history(false, w, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, w, cx| {
                    cx.stop_propagation();
                    if !this.renaming_many()
                        && !this.preview_open()
                        && !this.section_open()
                        && this.edit.is_none()
                    {
                        this.go_history(true, w, cx);
                    }
                }),
            );
        let shell = self.outbound(shell, cx);
        // Mount the right pane in the whole window while it owns a dialog.
        // Its callbacks, focus, selection and navigation stay on that pane.
        let peer_overlay = self.overlay_peer(cx);
        let shell = shell.when(!self.secondary, |s| {
            s.child(div().flex_shrink_0().child(title))
        });
        let body = div().relative().flex().flex_1().min_h_0().w_full();
        if self.renaming_many() {
            return shell.child(
                body.opacity(panels.opacity)
                    .child(self.bulk_panel(viewport_width, cx)),
            );
        }
        if self.preview_open() {
            return shell.child(
                body.opacity(panels.opacity)
                    .child(self.preview_panel(viewport_width, cx)),
            );
        }
        if let Some(other) = peer_overlay {
            return shell.child(body.child(other.clone()));
        }
        let mut main = div().flex().flex_col().flex_1().min_w_0().min_h_0();
        if settings {
            main = main.opacity(panels.opacity);
        }
        if self.dashboard.open {
            main = main.child(self.dashboard_panel(width - SIDEBAR, cx));
        } else if self.storage.open {
            main = main.child(self.storage_panel(width - SIDEBAR, cx));
        } else if settings {
            main = main.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(self.settings_panel(width - SIDEBAR, cx)),
            );
        } else {
            let pane_width = if self.in_split() {
                self.file_width
            } else {
                width - SIDEBAR
            };
            if self.in_split() && !self.secondary {
                main = main.flex_none().w(ui(self.file_width));
            }
            let (title, fallbacks) = self.title_row(width, pane_width, window, cx);
            main = main
                .relative()
                .child(title)
                .child(self.tab_strip(pane_width, cx))
                .child(self.navigation_bar(pane_width, cx))
                .when(
                    (!home || self.in_split()) && available_height >= 204.,
                    |s| s.child(self.file_toolbar(pane_width, fallbacks, cx)),
                )
                .child(self.drive_bar(cx))
                .child(self.action_menu());
            let mut content = div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .opacity(panels.opacity);
            if home {
                content = content.child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .child(
                            svg()
                                .path(
                                    if self.secondary {
                                        Icon::FolderOpen
                                    } else {
                                        Icon::HardDrive
                                    }
                                    .path(),
                                )
                                .size(ui(44.))
                                .text_color(rgb(p.accent)),
                        )
                        .child(
                            div()
                                .text_size(ui(22.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(if self.secondary {
                                    "Open a folder"
                                } else {
                                    "Search across your drives"
                                }),
                        )
                        .child(div().text_color(rgb(p.muted)).child(if self.secondary {
                            "Choose a folder to browse in this pane."
                        } else {
                            "Index a drive for fast search, or browse without an index."
                        }))
                        .when(self.operation.is_none(), |s| {
                            s.child(
                                row()
                                    .gap_3()
                                    .when(!self.secondary, |s| {
                                        use gpui_component::button::{Button, ButtonVariants};
                                        s.child(
                                            Button::new("index-first")
                                                .primary()
                                                .label("Choose drives")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.choose_drives(cx)
                                                })),
                                        )
                                    })
                                    .child(button(p, "first", "Browse folders").on_click(
                                        cx.listener(|this, _, w, cx| this.pick_folder(w, cx)),
                                    )),
                            )
                        }),
                );
            } else {
                if !self.gallery && available_height >= 166. {
                    content = content.child(self.header(cx));
                }
                let creating = self.edit.filter(|e| e.action != EditAction::Rename);
                if let Some(edit) = creating {
                    let glyph = if edit.action == EditAction::NewFolder {
                        Icon::FolderPlus
                    } else {
                        Icon::FilePlus
                    };
                    content = content.child(
                        row()
                            .px(ui(columns::INSET + 8.))
                            .h(px(self.file_row_height().max(zoom.scale(32.))))
                            .flex_shrink_0()
                            .bg(rgba((p.text << 8) | 0x0d))
                            .child(detail_icon(glyph, p.accent))
                            .child(
                                self.name_field(edit.action.label(), true, cx)
                                    .max_w(ui(490.)),
                            ),
                    );
                }
                let mut surface = self.folder_surface(cx);
                if self.rows.is_empty() && creating.is_none() {
                    surface = surface.child(self.empty_listing(cx));
                } else if !self.rows.is_empty() {
                    surface = surface.child(
                        div()
                            .id("file-list")
                            .role(Role::ListBox)
                            .aria_label(if self.query.searching() {
                                "Search results"
                            } else {
                                "Folder contents"
                            })
                            .relative()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .when(self.gallery, |s| s.child(self.gallery_list(cx)))
                            .when(!self.gallery, |s| {
                                s.child(self.file_list(cx)).child(
                                    self.box_source(
                                        div()
                                            .id("list-gutter")
                                            .absolute()
                                            .left_0()
                                            .top_0()
                                            .h_full()
                                            .w(ui(columns::INSET + 8.))
                                            .cursor(CursorStyle::Arrow),
                                        cx,
                                    ),
                                )
                            })
                            .children(self.box_overlay())
                            .child(self.file_scrollbar().viewport_from_layout()),
                    );
                }
                content = content.child(surface);
            }
            let content = self.listing_drop(content, cx);
            main = main.child(div().flex().flex_1().min_h_0().child(content).when(
                panels.inspector > 0.,
                |s| {
                    s.child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .overflow_hidden()
                            .w(ui(INSPECTOR * panels.inspector))
                            .opacity(panels.inspector)
                            .child(self.inspector_panel(cx)),
                    )
                },
            ));
        }
        main = main.child(self.queue_bar(cx));
        let count = || {
            row()
                .when(
                    !settings && !home && !self.loading && !self.listing_failed,
                    |s| {
                        let view = cx.weak_entity();
                        s.child(
                            div()
                                .id("listing-count")
                                .child(self.listing_count())
                                .tooltip(move |window, cx| {
                                    let label = view
                                        .upgrade()
                                        .map(|view| view.read(cx).visible_items_label())
                                        .unwrap_or_default();
                                    gpui_component::tooltip::Tooltip::new(label).build(window, cx)
                                }),
                        )
                    },
                )
                .when(!settings && !home, |s| s.children(self.history_buttons(cx)))
        };
        let split = self.in_split() && !settings;
        let show_selection = !settings
            && !home
            && self.edit.is_none()
            && (split || (self.error.is_none() && self.page_keys.failure.is_none()))
            && self.operation.is_none()
            && self.typing_status().is_none()
            && (split || self.info.is_none())
            && self.pending_selection.is_none()
            && (split || self.drives.footer_notice().is_none())
            && !self.loading
            && !self.selecting_box()
            && !self.actions.selected.is_empty();
        if split && available_height >= 240. {
            main = main.child(
                row()
                    .h(ui(32.))
                    .flex_shrink_0()
                    .px_3()
                    .text_size(ui(12.))
                    .text_color(rgb(p.muted))
                    .child(
                        row()
                            .flex_1()
                            .min_w_0()
                            .when(show_selection, |s| s.child(self.selection_status())),
                    )
                    .child(count()),
            );
        }
        if self.secondary {
            return shell.child(main);
        }
        let footer = row()
            .px_3()
            .h(ui(36.))
            .flex_shrink_0()
            .text_size(ui(12.))
            .text_color(rgb(p.muted))
            .child(
                row()
                    .w(ui(if BUILD_LABEL.len() > 18 { 292. } else { 210. }))
                    .gap(ui(9.))
                    .when(!self.roots.is_empty(), |s| {
                        s.child(self.sync_control(cx))
                            .child(div().w(px(1.)).h(ui(12.)).bg(rgba((p.line << 8) | 0x60)))
                    })
                    .child(
                        div()
                            .id("build-number")
                            .min_w_0()
                            .truncate()
                            .text_size(ui(11.))
                            .child(BUILD_LABEL.clone())
                            .tooltip(|w, cx| {
                                let profile = if crate::test_profile() {
                                    " · Test profile"
                                } else {
                                    ""
                                };
                                gpui_component::tooltip::Tooltip::new(format!(
                                    "JFFI {}{profile}",
                                    build_description()
                                ))
                                .build(w, cx)
                            }),
                    ),
            )
            .child(row().flex_1().min_w_0().justify_center().map(|s| {
                if show_selection && !split {
                    s.child(self.selection_status())
                } else {
                    s.children(self.window_status(split, cx))
                }
            }))
            .child(
                row()
                    .w(ui(210.))
                    .justify_end()
                    .when(!split, |s| s.child(count()))
                    .child(
                        tool("dev-tools", Icon::Terminal, "Developer tools (F12)")
                            .selected(self.console_open())
                            .on_click(cx.listener(|this, _, w, cx| this.toggle_console(w, cx))),
                    ),
            );
        let panes = div()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(main)
            .when_some(self.split.as_ref().filter(|_| !settings), |s, other| {
                let pane = other.read(cx);
                if pane.split_ratio != self.split_ratio
                    || pane.console_insets != self.console_insets
                {
                    other.update(cx, |pane, cx| {
                        pane.split_ratio = self.split_ratio;
                        pane.console_insets = self.console_insets;
                        cx.notify();
                    });
                }
                s.child(self.split_divider(cx)).child(
                    div()
                        .relative()
                        .id("second-pane")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(other.clone()),
                )
            });
        let show = panels.console > 0.;
        let body = body
            .when(show && drawer.dock == settings::Dock::Left, |s| {
                s.child(self.console_panel(drawer, cx))
            })
            .child(self.sidebar(panels.drives, available_height < 240., cx))
            .child(panes)
            .when(show && drawer.dock == settings::Dock::Right, |s| {
                s.child(self.console_panel(drawer, cx))
            });
        shell
            .child(body)
            .when(show && drawer.dock == settings::Dock::Bottom, |s| {
                s.child(self.console_panel(drawer, cx))
            })
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use super::{build_label, category_info, type_label};

    #[test]
    fn footer_identifies_local_stable_and_beta_builds() {
        let revision = Some("96715da19e0c");
        assert_eq!(
            build_label("1.0.0", "1\r\n", None, revision),
            "v1.0.0 B1 dev"
        );
        assert_eq!(
            build_label("1.0.0", "1", Some("stable"), revision),
            "v1.0.0:b1.g96715da19e0c"
        );
        assert_eq!(
            build_label("1.0.0", "1", Some("beta"), revision),
            "v1.0.0beta:b1.g96715da19e0c"
        );
        assert_eq!(
            build_label("1.2.3", "7", Some("nightly"), None),
            "v1.2.3 B7 dev"
        );
        assert_eq!(
            build_label("1.2.3", "7", Some("beta"), Some("")),
            "v1.2.3beta:b7"
        );
    }

    #[test]
    fn display_labels_preserve_format_names() {
        assert_eq!(type_label("raw-image"), "RAW image");
        assert_eq!(type_label("pdf"), "PDF");
        assert_eq!(type_label("typescript"), "TypeScript");
        assert_eq!(category_info("documents").0, "Documents");
        assert_eq!(category_info("unknown").0, "Other");
    }
}
