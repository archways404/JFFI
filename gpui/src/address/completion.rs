use super::*;
use gpui_component::{
    input::{Escape, Input, MoveDown, MoveUp},
    tooltip::Tooltip,
};
use gpui_kit_assets::IconName as Icon;
use std::{ops::Range, path::MAIN_SEPARATOR, sync::Arc};

const MAX_ENTRIES: usize = 4096;
const MAX_MATCHES: usize = 256;
const VISIBLE_ROWS: usize = 5;
const ROW_HEIGHT: f32 = 28.;

struct Matches {
    parent: PathBuf,
    names: Arc<[SharedString]>,
    limited: bool,
}

impl Matches {
    fn path(&self, index: usize) -> Option<String> {
        let name = self.names.get(index)?;
        let mut path = self
            .parent
            .join(name.as_str())
            .into_os_string()
            .into_string()
            .ok()?;
        path.push(MAIN_SEPARATOR);
        Some(path)
    }
}

// Only Tab starts a scan. Bound the work even when no entry matches, and
// retain the common parent just once for long paths.
fn folder_matches(path: &Path, children: bool) -> std::io::Result<Matches> {
    let (parent, prefix) = if children {
        (path, String::new())
    } else {
        (
            path.parent().unwrap_or(path),
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase(),
        )
    };
    if !valid_location(parent) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let mut names = Vec::new();
    let mut limited = false;
    for (i, entry) in std::fs::read_dir(parent)?.enumerate() {
        if i == MAX_ENTRIES || names.len() == MAX_MATCHES {
            limited = true;
            break;
        }
        let Ok(entry) = entry else { continue };
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let lower = name.to_lowercase();
        if lower.starts_with(&prefix) && entry.file_type().is_ok_and(|t| t.is_dir()) {
            names.push((lower, SharedString::from(name)));
        }
    }
    names.sort_unstable();
    Ok(Matches {
        parent: parent.to_owned(),
        names: names.into_iter().map(|(_, name)| name).collect(),
        limited,
    })
}

pub(super) struct Completion {
    original: SharedString,
    selection: Range<usize>,
    matches: Matches,
    index: usize,
    scroll: UniformListScrollHandle,
}

impl Completion {
    fn step(&mut self, reverse: bool) {
        let count = self.matches.names.len();
        self.index = (self.index + if reverse { count - 1 } else { 1 }) % count;
        self.scroll
            .scroll_to_item(self.index, ScrollStrategy::Nearest);
    }
}

impl Explorer {
    fn fill_address(&self, value: String, w: &mut Window, cx: &mut Context<Self>) {
        let end = value.len();
        self.address
            .input
            .as_ref()
            .unwrap()
            .update(cx, |input, cx| {
                // set_value is silent, but resets horizontal scrolling. Reveal
                // the completed leaf at the caret even in a narrow split pane.
                input.set_value(value, w, cx);
                input.set_selected_range(end..end, cx);
            });
        cx.notify();
    }

    fn cycle_address(&mut self, reverse: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !self.address.editing(w, cx) {
            return;
        }
        if let Some(menu) = &mut self.address.completion {
            cx.stop_propagation();
            menu.step(reverse);
            if let Some(value) = menu.matches.path(menu.index) {
                self.fill_address(value, w, cx);
            }
        }
    }

    fn complete_address(&mut self, reverse: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.address.pending.is_some() || !self.address.editing(w, cx) {
            return;
        }
        if self.address.completion.is_some() {
            return self.cycle_address(reverse, w, cx);
        }
        let input = self.address.input.as_ref().unwrap().read(cx);
        let text = input.value();
        let selection = input.selected_range();
        let current = self.current_address();
        let Some(path) = resolve_address(
            &text,
            current.as_deref().map(Path::new),
            dirs::home_dir().as_deref(),
        ) else {
            return self.inform("Enter a folder name or path before pressing Tab", cx);
        };
        let children = directory_request(&text);
        let generation = self.generation;
        let task = cx.background_spawn(async move { folder_matches(&path, children) });
        self.address.pending = Some(cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, w, cx| {
                this.address.pending = None;
                cx.notify();
                if this.generation != generation
                    || !this.address.editing(w, cx)
                    || this.address.input.as_ref().unwrap().read(cx).value() != text
                {
                    return;
                }
                let Ok(matches) = result else {
                    return this.inform("Cannot read this location", cx);
                };
                let index = if reverse {
                    matches.names.len().saturating_sub(1)
                } else {
                    0
                };
                let Some(value) = matches.path(index) else {
                    return this.inform(
                        if matches.limited {
                            "No match in the first 4,096 entries"
                        } else {
                            "No matching folders"
                        },
                        cx,
                    );
                };
                let scroll = UniformListScrollHandle::new();
                scroll.scroll_to_item(index, ScrollStrategy::Nearest);
                this.address.completion = Some(Completion {
                    original: text,
                    selection,
                    matches,
                    index,
                    scroll,
                });
                this.fill_address(value, w, cx);
            });
        }));
        cx.notify();
    }

    fn dismiss_completion(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.address.editing(w, cx) {
            return;
        }
        if let Some(menu) = self.address.completion.take() {
            cx.stop_propagation();
            self.address
                .input
                .as_ref()
                .unwrap()
                .update(cx, |input, cx| {
                    input.set_value(menu.original, w, cx);
                    input.set_selected_range(menu.selection, cx);
                });
            cx.notify();
        }
    }

    pub(crate) fn address_field(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let p = self.palette();
        let glyph = if self.address.pending.is_some() {
            Icon::RefreshCw
        } else {
            Icon::Folder
        };
        div()
            .id("address-field")
            .role(Role::ComboBox)
            .aria_label("Address")
            .aria_description("Press Tab or Shift+Tab for matching folders")
            .aria_keyshortcuts("Tab Shift+Tab")
            .aria_expanded(self.address.completion.is_some())
            .key_context("FolderAddress")
            .on_action(
                cx.listener(|this, _: &NextFolder, w, cx| this.complete_address(false, w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &PreviousFolder, w, cx| this.complete_address(true, w, cx)),
            )
            .capture_action(
                cx.listener(|this, _: &MoveDown, w, cx| this.cycle_address(false, w, cx)),
            )
            .capture_action(cx.listener(|this, _: &MoveUp, w, cx| this.cycle_address(true, w, cx)))
            .capture_action(cx.listener(|this, _: &Escape, w, cx| this.dismiss_completion(w, cx)))
            .relative()
            .flex_1()
            .min_w_0()
            .rounded_md()
            .border_1()
            .border_color(rgba((p.accent << 8) | 0x98))
            .bg(rgba((p.panel << 8) | 0x72))
            .child(
                Input::new(self.address.input.as_ref().unwrap())
                    .aria_label("File or folder path")
                    .appearance(false)
                    .prefix(view::icon(glyph, p.accent)),
            )
            .when_some(self.address.completion.as_ref(), |field, menu| {
                field.child(deferred(self.completion_list(menu, cx)).with_priority(1))
            })
    }

    fn completion_list(&self, menu: &Completion, cx: &Context<Self>) -> Stateful<Div> {
        let p = self.palette();
        let hover = Theme::global(cx).list_hover;
        let active = Theme::global(cx).accent;
        let selected = menu.index;
        let names = menu.matches.names.clone();
        let count = names.len();
        let limit = if menu.matches.limited { "+" } else { "" };
        let position = format!("{} / {count}{limit}", selected + 1);
        let status = format!("{} · {} of {count}{limit}", names[selected], selected + 1);
        let view = cx.entity();
        let rows = uniform_list("folder-choices", count, move |range, _, _| {
            range
                .map(|i| {
                    let view = view.clone();
                    let name = names[i].clone();
                    div()
                        .id(("folder-choice", i))
                        .role(Role::ListBoxOption)
                        .aria_label(name.clone())
                        .aria_selected(selected == i)
                        .aria_position_in_set(i + 1)
                        .aria_size_of_set(count)
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .h(crate::ui(ROW_HEIGHT))
                        .min_w_0()
                        .w_full()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .when(selected == i, |s| s.bg(active).aria_active_descendant())
                        .child(view::icon(Icon::Folder, p.muted))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_ellipsis_middle()
                                .child(name.clone()),
                        )
                        .when(selected == i, |s| {
                            s.child(view::icon(Icon::Check, p.accent))
                        })
                        .tooltip(move |w, cx| Tooltip::new(name.clone()).build(w, cx))
                        .on_click(move |_, w, cx| {
                            cx.stop_propagation();
                            view.update(cx, |this, cx| {
                                if this.address.editing(w, cx)
                                    && let Some(menu) = this.address.completion.take()
                                    && let Some(path) = menu.matches.path(i)
                                {
                                    this.fill_address(path, w, cx);
                                }
                            });
                        })
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&menu.scroll)
        .w_full()
        .h(crate::ui(ROW_HEIGHT * count.min(VISIBLE_ROWS) as f32));

        let list = div()
            .id("address-completions")
            .role(Role::ListBox)
            .aria_label("Matching folders")
            .aria_description(
                "Up and Down select a folder. Enter opens it. Escape restores the typed path.",
            )
            .min_w_0()
            .child(rows);
        div()
            .id("address-popup")
            .absolute()
            .flex()
            .flex_col()
            .top_full()
            .left_0()
            .mt_1()
            .w_full()
            .max_w(crate::ui(520.))
            .min_w_0()
            .p_1()
            .rounded_md()
            .shadow_md()
            .border_1()
            .border_color(rgba((p.line << 8) | 0x66))
            .bg(Theme::global(cx).popover)
            .text_color(rgb(p.text))
            .text_size(crate::ui(13.))
            .occlude()
            .capture_any_mouse_down(|_, w, _| w.prevent_default())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.address.completion = None;
                cx.notify();
            }))
            .child(list)
            .child(
                div()
                    .id("address-match-status")
                    .role(Role::Status)
                    .aria_label(status)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .min_w_0()
                    .px_2()
                    .h(crate::ui(24.))
                    .text_xs()
                    .text_color(rgb(p.muted))
                    .child(div().flex_shrink_0().child(position))
                    .child(div().min_w_0().truncate().child(if self.in_split() {
                        "↑ ↓ · Enter"
                    } else {
                        "↑ ↓ to select   ·   Enter to open   ·   Esc to dismiss"
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Completion, MAIN_SEPARATOR, MAX_ENTRIES, MAX_MATCHES, Path, UniformListScrollHandle,
        folder_matches,
    };
    use std::fs;

    #[test]
    fn completion_uses_only_matching_child_folders() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["Projects", "proposals", "Images"] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
        std::fs::write(dir.path().join("project.txt"), b"").unwrap();
        let choices = folder_matches(&dir.path().join("Pro"), false).unwrap();
        assert_eq!(choices.names.len(), 2);
        assert_eq!(
            Path::new(&choices.path(0).unwrap()),
            dir.path().join("Projects")
        );
        assert!(choices.path(1).unwrap().ends_with(MAIN_SEPARATOR));
        assert_eq!(folder_matches(dir.path(), true).unwrap().names.len(), 3);
    }

    #[cfg(windows)]
    #[test]
    fn windows_reserved_names_are_allowed_only_as_prefixes() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("Contacts")).unwrap();
        let prefix = super::resolve_address("con", Some(dir.path()), None).unwrap();
        let choices = folder_matches(&prefix, false).unwrap();
        assert_eq!(choices.names[0], "Contacts");
        assert!(folder_matches(&prefix, true).is_err());
    }

    #[test]
    fn cycles_both_directions_without_another_read_or_losing_the_prefix() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["Pro One", "Pro Two"] {
            fs::create_dir(dir.path().join(name)).unwrap();
        }
        let mut menu = Completion {
            original: "Pr".into(),
            selection: 2..2,
            matches: folder_matches(&dir.path().join("Pr"), false).unwrap(),
            index: 0,
            scroll: UniformListScrollHandle::new(),
        };
        dir.close().unwrap();
        for (reverse, expected) in [
            (true, "Pro Two"),
            (false, "Pro One"),
            (false, "Pro Two"),
            (false, "Pro One"),
        ] {
            menu.step(reverse);
            assert_eq!(menu.matches.names[menu.index], expected);
        }
        assert_eq!(menu.original, "Pr");
        assert_eq!(menu.selection, 2..2);
    }

    #[test]
    fn large_directories_bound_both_retained_choices_and_work_for_no_matches() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..=MAX_MATCHES {
            fs::create_dir(dir.path().join(format!("Choice-{i:03}"))).unwrap();
        }
        let choices = folder_matches(dir.path(), true).unwrap();
        assert_eq!(choices.names.len(), MAX_MATCHES);
        assert!(choices.limited);
        for i in MAX_MATCHES..MAX_ENTRIES {
            fs::write(dir.path().join(format!("Other-{i}")), []).unwrap();
        }
        let empty = folder_matches(&dir.path().join("Absent"), false).unwrap();
        assert!(empty.names.is_empty());
        assert!(empty.limited);
    }
}
