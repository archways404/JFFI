//! Window-level quick access. The active folder, tabs, selection and split
//! stay mounted behind the dashboard so Back can restore them without a load.
use super::*;
use crate::{
    navigation::pins::{Favorite, Target},
    view::{Palette, file_art, icon, tool},
};
use chrono::{DateTime, Local};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    menu::{ContextMenuExt, PopupMenuItem},
    tooltip::Tooltip,
};
use gpui_kit_assets::IconName as Icon;
use std::rc::Rc;

mod files;
use files::Recent;
pub(crate) use files::{FileLink, Files};

#[derive(Default)]
pub(crate) struct Dashboard {
    pub open: bool,
    expanded: bool,
}

fn columns(width: f32) -> usize {
    // At least 196 design units per shortcut, plus a 12-unit gutter.
    (((width + 12.) / 208.).floor() as usize).clamp(1, 4)
}

fn row() -> Div {
    div().flex().items_center().gap_3()
}

fn label(name: String, detail: Option<String>, p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(ui(2.))
        .child(
            div()
                .truncate()
                .text_ellipsis_middle()
                .font_weight(FontWeight::MEDIUM)
                .child(name),
        )
        .when_some(detail, |s, detail| {
            s.child(
                div()
                    .truncate()
                    .text_ellipsis_middle()
                    .text_xs()
                    .text_color(rgb(p.muted))
                    .child(detail),
            )
        })
}

fn shortcut(p: Palette, id: impl Into<ElementId>, name: &str, tip: String) -> Stateful<Div> {
    row()
        .id(id)
        .role(Role::Button)
        .aria_label(format!("Open {name}"))
        .flex_1()
        .min_w_0()
        .h(ui(64.))
        .px_3()
        .rounded_lg()
        .border_1()
        .border_color(rgba((p.line << 8) | 0x2d))
        .bg(rgba((p.text << 8) | 0x09))
        .cursor_pointer()
        .hover(move |s| {
            s.bg(rgba((p.text << 8) | 0x15))
                .border_color(rgba((p.accent << 8) | 0x62))
        })
        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
}

fn when_opened(ms: i64) -> String {
    let Some(time) = DateTime::from_timestamp_millis(ms).map(|d| d.with_timezone(&Local)) else {
        return String::new();
    };
    let today = Local::now().date_naive();
    let day = time.date_naive();
    if day == today {
        time.format("Today, %H:%M").to_string()
    } else if today.pred_opt() == Some(day) {
        time.format("Yesterday, %H:%M").to_string()
    } else {
        time.format("%Y-%m-%d").to_string()
    }
}

impl Explorer {
    pub(crate) fn toggle_dashboard(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.dashboard.open {
            return self.close_dashboard(w, cx);
        }
        self.leave_settings(cx);
        self.dashboard = Dashboard {
            open: true,
            expanded: false,
        };
        self.smooth.reset("dashboard-scroll");
        self.focus.focus(w, cx);
        cx.notify();
    }

    pub(crate) fn close_dashboard(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.leave_settings(cx);
        self.in_active_pane(cx, |pane, cx| pane.focus.focus(w, cx));
    }

    pub(crate) fn dashboard_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.close_dashboard(w, cx);
        self.in_active_pane(cx, |pane, cx| {
            if pane.at_home() {
                return pane.begin_address(w, cx);
            }
            pane.search.update(cx, |field, cx| {
                field.focus(w, cx);
                field.select_all(w, cx);
            });
        });
    }

    fn folder_shortcut(&self, i: usize, favorite: &Favorite, cx: &Context<Self>) -> AnyElement {
        let p = self.palette();
        let target = Rc::new(favorite.target.clone());
        let search = matches!(target.as_ref(), Target::Search(_));
        let (detail, tip, art) = if let Target::Search(saved) = target.as_ref() {
            (
                "Saved search".into(),
                saved.description(),
                icon(Icon::Search, p.accent)
                    .size(ui(26.))
                    .into_any_element(),
            )
        } else {
            let path = self
                .pin_path(&target)
                .unwrap_or_else(|| favorite.name().to_owned());
            let parent = std::path::Path::new(&path)
                .parent()
                .map(|dir| self.drives.path_name(dir).into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Folder".into());
            (
                parent,
                path,
                favorite
                    .icon
                    .unwrap_or(self.settings.folder_icon)
                    .resolve(favorite.name())
                    .art(p, 30.)
                    .flex_shrink_0()
                    .into_any_element(),
            )
        };
        let open = target.clone();
        let item = shortcut(p, ("dashboard-folder", i), favorite.label(), tip)
            .child(art)
            .child(label(favorite.label().into(), Some(detail), p))
            .on_click(cx.listener(move |this, _, w, cx| {
                if this.layout.favorite_index(&open).is_none() {
                    return;
                }
                this.close_dashboard(w, cx);
                this.in_active_pane(cx, |pane, cx| pane.navigate_pin(&open, w, cx));
            }));
        self.with_pin_menu(item, target, search, cx)
    }

    fn show_file_in_folder(&mut self, file: &FileLink, w: &mut Window, cx: &mut Context<Self>) {
        self.close_dashboard(w, cx);
        self.in_active_pane(cx, |pane, cx| {
            pane.visit_path(file.path.clone(), true, w, cx)
        });
    }

    fn dashboard_file(
        &self,
        i: usize,
        file: &FileLink,
        opened: Option<i64>,
        compact: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = self.palette();
        let recent = opened.is_some();
        let pinned = self.layout.files.contains(file);
        let unpin = if pinned {
            "Unpin from Dashboard"
        } else {
            "Pin to Dashboard"
        };
        let pin_icon = if pinned { Icon::PinOff } else { Icon::Pin };
        let parent = file
            .path
            .parent()
            .map(|dir| self.drives.path_name(dir).into_owned());
        let tip = dunce::simplified(&file.path).display().to_string();
        let mut line = if recent {
            row()
                .id(("recent-file", i))
                .role(Role::Button)
                .aria_label(format!("Open {}", file.name()))
                .h(ui(52.))
                .px_2()
                .rounded_md()
                .cursor_pointer()
                .hover(move |s| s.bg(rgba((p.text << 8) | 0x10)))
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
        } else {
            shortcut(p, ("dashboard-file", i), file.name(), tip)
        };
        let open = file.clone();
        line = line
            .child(file_art(
                file.name(),
                &file.category,
                p,
                if recent { 21. } else { 26. },
            ))
            .child(label(file.name().to_owned(), parent, p))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.launch_file(0, 0, Some(open.path.clone()), open.category.clone(), cx);
            }));
        if let Some(time) = opened {
            let show = file.clone();
            let pin = file.clone();
            line = line
                .when(!compact, |s| {
                    s.child(
                        div()
                            .text_xs()
                            .text_color(rgb(p.muted))
                            .child(when_opened(time)),
                    )
                })
                .child(
                    tool("recent-show", Icon::FolderOpen, "Show in folder")
                        .small()
                        .on_click(cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            this.show_file_in_folder(&show, w, cx);
                        })),
                )
                .child(
                    tool("recent-pin", pin_icon, unpin)
                        .small()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.set_file_pin(pin.clone(), !pinned, cx);
                        })),
                );
        }
        let owner = cx.weak_entity();
        let file = file.clone();
        line.context_menu(move |mut menu, _, _| {
            let view = owner.clone();
            let show = file.clone();
            menu = menu.item(
                PopupMenuItem::new("Show in folder").on_click(move |_, w, cx| {
                    let _ = view.update(cx, |this, cx| this.show_file_in_folder(&show, w, cx));
                }),
            );
            let view = owner.clone();
            let pin = file.clone();
            menu = menu.item(PopupMenuItem::new(unpin).on_click(move |_, _, cx| {
                let _ = view.update(cx, |this, cx| this.set_file_pin(pin.clone(), !pinned, cx));
            }));
            if recent {
                let view = owner.clone();
                let remove = file.clone();
                menu = menu
                    .separator()
                    .item(
                        PopupMenuItem::new("Remove from Recents").on_click(move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| this.forget_file(&remove, cx));
                        }),
                    );
            }
            menu
        })
        .into_any_element()
    }

    pub(crate) fn dashboard_panel(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let compact = width < 565.;
        let padding = if compact { 16. } else { 28. };
        let cols = columns(width.min(1040.) - 2. * padding);
        let files = &self.layout.files;
        let count = files.pinned.len() + self.layout.favorites.len();
        let limit = cols * 2;
        let expanded = self.dashboard.expanded;
        let visible = if expanded { count } else { count.min(limit) };
        let title = |text: &'static str| {
            div()
                .flex_1()
                .text_size(ui(16.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(text)
        };
        let empty = |text: &'static str| {
            div()
                .py_2()
                .text_size(ui(13.))
                .text_color(rgb(p.muted))
                .child(text)
        };
        let header = row()
            .px(ui(padding))
            .h(ui(60.))
            .flex_shrink_0()
            .gap_2()
            .child(
                tool(
                    "back-from-dashboard",
                    Icon::ArrowLeft,
                    "Back to files (Esc)",
                )
                .on_click(cx.listener(|this, _, w, cx| this.close_dashboard(w, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(ui(21.))
                    .child("Dashboard"),
            )
            .child(
                tool("dashboard-search", Icon::Search, "Search files (Ctrl+F)")
                    .label("Search files")
                    .on_click(cx.listener(|this, _, w, cx| this.dashboard_search(w, cx))),
            );
        let mut content = div()
            .flex()
            .flex_col()
            .gap_3()
            .text_size(ui(14.))
            .px(ui(padding))
            .pb_5()
            .child(
                row()
                    .h(ui(32.))
                    .child(title("Pinned"))
                    .when(count > limit, |el| {
                        el.child(
                            Button::new("show-pins")
                                .small()
                                .ghost()
                                .label(if expanded {
                                    "Show fewer".to_owned()
                                } else {
                                    format!("Show all {count}")
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dashboard.expanded = !this.dashboard.expanded;
                                    cx.notify();
                                })),
                        )
                    }),
            );
        if count == 0 {
            content = content.child(empty(
                "Right-click a file or folder to pin it here. Saved searches appear here too.",
            ));
        }
        for start in (0..visible).step_by(cols) {
            let mut line = row();
            for i in start..start + cols {
                line = if i >= visible {
                    line.child(div().flex_1())
                } else if let Some(file) = files.pinned.get(i) {
                    line.child(self.dashboard_file(i, file, None, compact, cx))
                } else {
                    let j = i - files.pinned.len();
                    line.child(self.folder_shortcut(j, &self.layout.favorites[j], cx))
                };
            }
            content = content.child(line);
        }
        if self.settings.remember_files {
            let heading = row().h(ui(34.)).mt_3().child(title("Recent files")).when(
                !files.recent.is_empty() || Self::has_folder_visits(cx),
                |el| {
                    el.child(
                        Button::new("clear-recents")
                            .ghost()
                            .small()
                            .label(if files.recent.is_empty() { "Clear folder history" } else { "Clear list" })
                            .tooltip("Clear recent files and folder visits used to rank searches. Your files stay in place.")
                            .on_click(cx.listener(|this, _, _, cx| this.clear_recent_files(cx))),
                    )
                },
            );
            content = content.child(heading);
            if files.recent.is_empty() {
                content =
                    content.child(empty("Files you open or preview in JFFI will appear here."));
            } else {
                let mut history = div().flex().flex_col().min_w_0();
                for (i, Recent { file, opened }) in files.recent.iter().enumerate() {
                    history =
                        history.child(self.dashboard_file(i, file, Some(*opened), compact, cx));
                }
                content = content.child(history);
            }
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .max_w(ui(1040.))
            .mx_auto()
            .child(header)
            .child(
                div()
                    .id("dashboard-scroll")
                    .flex_1()
                    .min_h_0()
                    .map(|el| self.smooth.vertical("dashboard-scroll", el, cx))
                    .child(content),
            )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn cards_size_to_available_content_and_leave_space_for_names() {
        for width in 300..=1600 {
            let width = width as f32;
            let n = super::columns(width);
            let card = (width - 12. * (n - 1) as f32) / n as f32;
            assert!(card >= 196. && (1..=4).contains(&n));
        }
    }
}
