mod reader;

use super::*;
use crate::view::{bytes, icon};
use gpui_component::{scroll::Scrollbar, tooltip::Tooltip};
pub(super) use reader::load;
use std::sync::Arc;

const ROW_HEIGHT: f32 = 32.;

struct Member {
    name: SharedString,
    size: u64,
    children: Option<Arc<[Member]>>,
}

struct Directory {
    name: SharedString,
    items: Arc<[Member]>,
    selected: usize,
    offset: Point<Pixels>,
}

impl Directory {
    fn new(name: SharedString, items: Arc<[Member]>) -> Self {
        Self {
            name,
            items,
            selected: 0,
            offset: Point::default(),
        }
    }
}

pub(super) struct Archive {
    here: Directory,
    parents: Vec<Directory>,
    summary: SharedString,
    notice: Option<SharedString>,
}

pub(super) enum Command {
    Up,
    Enter(usize),
    Select(usize),
}

impl Archive {
    fn path(&self) -> String {
        self.parents
            .iter()
            .chain([&self.here])
            .map(|dir| dir.name.as_ref())
            .collect::<Vec<&str>>()
            .join(" / ")
    }

    fn apply(&mut self, command: Command) {
        match command {
            Command::Up => {
                if let Some(parent) = self.parents.pop() {
                    self.here = parent;
                }
            }
            Command::Select(i) | Command::Enter(i) => {
                let Some(item) = self.here.items.get(i) else {
                    return;
                };
                self.here.selected = i;
                if matches!(command, Command::Enter(_))
                    && let Some(children) = &item.children
                {
                    let next = Directory::new(item.name.clone(), children.clone());
                    self.parents.push(std::mem::replace(&mut self.here, next));
                }
            }
        }
    }

    fn key(&self, key: &str, page: usize) -> Option<Command> {
        let last = self.here.items.len().saturating_sub(1);
        let i = self.here.selected;
        Some(Command::Select(match key {
            "up" => i.saturating_sub(1),
            "down" => (i + 1).min(last),
            "pageup" => i.saturating_sub(page),
            "pagedown" => i.saturating_add(page).min(last),
            "home" => 0,
            "end" => last,
            "enter" => return Some(Command::Enter(i)),
            _ => return None,
        }))
    }
}

impl Dialog {
    pub(super) fn archive_key(&self, key: &Keystroke, window: &Window) -> Option<Command> {
        let Some(Ok(Content::Archive(archive))) = &self.result else {
            return None;
        };
        let m = key.modifiers;
        if m.control || m.platform || m.shift {
            return None;
        }
        if (m.alt && key.key == "up") || (!m.alt && key.key == "backspace") {
            return Some(Command::Up);
        }
        if m.alt || !self.focus.is_focused(window) {
            return None;
        }
        let height = self
            .archive_scroll
            .0
            .borrow()
            .base_handle
            .bounds()
            .size
            .height;
        let row_height = crate::ui(ROW_HEIGHT) * window.rem_size();
        archive.key(&key.key, ((height / row_height) as usize).max(1))
    }
}

impl Explorer {
    pub(super) fn archive_command(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = &mut self.preview.dialog else {
            return;
        };
        let Some(Ok(Content::Archive(archive))) = &mut dialog.result else {
            return;
        };
        let depth = archive.parents.len();
        archive.here.offset = dialog.archive_scroll.0.borrow().base_handle.offset();
        archive.apply(command);
        self.smooth.reset("preview-body");
        if depth != archive.parents.len() {
            dialog.archive_scroll = Default::default();
            dialog
                .archive_scroll
                .0
                .borrow()
                .base_handle
                .set_offset(archive.here.offset);
        }
        if !archive.here.items.is_empty() {
            dialog
                .archive_scroll
                .scroll_to_item(archive.here.selected, ScrollStrategy::Nearest);
        }
        dialog.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn archive_view(
        &self,
        archive: &Archive,
        scroll: &UniformListScrollHandle,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.palette();
        let path = archive.path();
        let root = archive.parents.is_empty();
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .flex_shrink_0()
            .child(
                tool(
                    "zip-up",
                    Icon::ArrowUp,
                    "Up one folder (Backspace or Alt+Up)",
                )
                .small()
                .disabled(root)
                .on_click(cx.listener(|this, _, w, cx| this.archive_command(Command::Up, w, cx))),
            )
            .child(
                div()
                    .id("zip-path")
                    .role(Role::Status)
                    .aria_label(path.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_ellipsis_middle()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(path.clone())
                    .tooltip(move |w, cx| Tooltip::new(path.clone()).build(w, cx)),
            )
            .when(!archive.here.items.is_empty(), |s| {
                let count = archive.here.items.len();
                s.child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(rgb(p.muted))
                        .pr_4()
                        .child(format!(
                            "{count} {}",
                            if count == 1 { "item" } else { "items" }
                        )),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(p.muted))
                        .pr_4()
                        .child("Size"),
                )
            });
        let mut body = div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .child(header)
            .when_some(archive.notice.clone(), |s, notice| {
                s.child(
                    div()
                        .id("zip-notice")
                        .role(Role::Status)
                        .text_xs()
                        .flex_shrink_0()
                        .child(notice),
                )
            });
        if archive.here.items.is_empty() {
            let message = if !root {
                "This folder is empty."
            } else if archive.notice.is_some() {
                "No entries can be shown."
            } else {
                "This ZIP is empty."
            };
            body = body.child(
                div()
                    .flex_1()
                    .px_2()
                    .text_color(rgb(p.muted))
                    .child(message),
            );
        } else {
            body = body.child(self.archive_list(&archive.here, scroll, cx));
        }
        body.child(
            div()
                .id("zip-summary")
                .role(Role::Status)
                .flex_shrink_0()
                .border_t_1()
                .border_color(cx.theme().border)
                .pt_2()
                .text_color(rgb(p.muted))
                .text_xs()
                .child(archive.summary.clone()),
        )
    }

    fn archive_list(
        &self,
        dir: &Directory,
        scroll: &UniformListScrollHandle,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette();
        let view = cx.entity();
        let items = dir.items.clone();
        let selected = dir.selected;
        let list = uniform_list("zip-list", items.len(), move |range, _, _| {
            range
                .map(|i| {
                    let view = view.clone();
                    let item = &items[i];
                    let folder = item.children.is_some();
                    let kind = if folder { "Folder" } else { "File" };
                    let size = bytes(Some(item.size));
                    let label =
                        format!("{kind} · {} · {} bytes uncompressed", item.name, item.size);
                    div()
                        .id(("zip-member", i))
                        .role(Role::ListBoxOption)
                        .aria_label(label.clone())
                        .aria_selected(selected == i)
                        .flex()
                        .items_center()
                        .w_full()
                        .min_w_0()
                        .h(crate::ui(ROW_HEIGHT))
                        .gap_2()
                        .pl_2()
                        .pr_4()
                        .rounded_md()
                        .hover(move |s| s.bg(rgb(p.hover)))
                        .when(selected == i, |s| {
                            s.bg(rgb(p.select)).aria_active_descendant()
                        })
                        .when(folder, |s| {
                            s.cursor_pointer().aria_description("Enter to view folder")
                        })
                        .child(if folder {
                            icon(Icon::Folder, p.accent).into_any_element()
                        } else {
                            crate::view::file_art(&item.name, "", p, 16.)
                        })
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_ellipsis_middle()
                                .child(item.name.clone()),
                        )
                        .when(folder, |s| s.child(icon(Icon::ChevronRight, p.muted)))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(p.muted))
                                .flex_shrink_0()
                                .child(size),
                        )
                        .tooltip(move |w, cx| Tooltip::new(label.clone()).build(w, cx))
                        .on_click(move |event, w, cx| {
                            cx.stop_propagation();
                            // A double-click must not also enter a folder on the next screen.
                            if event.click_count() == 1 {
                                view.update(cx, |this, cx| {
                                    this.archive_command(Command::Enter(i), w, cx)
                                });
                            }
                        })
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(scroll);
        let list = self.smooth.bind(
            "preview-body",
            Axis::Vertical,
            list,
            scroll.0.borrow().base_handle.clone(),
            cx,
        );
        div()
            .id("zip-contents")
            .role(Role::ListBox)
            .aria_label(dir.name.clone())
            .aria_description(
                "Use Up or Down to select, Enter to view a folder and Backspace to go up.",
            )
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            .flex_1()
            .child(list.flex_1().min_h_0().w_full())
            .child(Scrollbar::vertical(scroll).viewport_from_layout())
    }
}
