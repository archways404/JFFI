use super::*;
use crate::engine::{Filter, SearchScope};
use gpui_component::Sizable;
use std::collections::BTreeMap;

// Only inspect loaded entries, and only while opening the menu. The engine
// applies the chosen extension to the complete result set before pagination.
fn common_extensions<'a>(values: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut counts = BTreeMap::<String, usize>::new();
    for ext in values.take(2000) {
        if !ext.is_empty()
            && ext.len() <= 24
            && !ext.starts_with('.')
            && !ext.contains(['/', '\\', ':'])
            && !ext.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            *counts.entry(ext.to_ascii_lowercase()).or_default() += 1;
        }
    }
    let mut options = counts.into_iter().collect::<Vec<_>>();
    options.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    options.into_iter().take(8).map(|(ext, _)| ext).collect()
}

fn presets(field: Filter, rows: &[Entry]) -> Vec<(String, String)> {
    let choices: &[(&str, &str)] = match field {
        Filter::Extension => {
            let extensions =
                common_extensions(rows.iter().filter_map(|row| row.extension.as_deref()));
            return std::iter::once(("All extensions".into(), String::new()))
                .chain(extensions.into_iter().map(|ext| (format!(".{ext}"), ext)))
                .collect();
        }
        Filter::Size => &[
            ("Any size", ""),
            ("Empty files", "0"),
            ("Under 1 MB", "<1MB"),
            ("1 MB or larger", ">=1MB"),
            ("10 MB or larger", ">=10MB"),
            ("100 MB or larger", ">=100MB"),
            ("1 GB or larger", ">=1GB"),
        ],
        Filter::Modified => &[
            ("Any date", ""),
            ("Today", "today"),
            ("Yesterday", "yesterday"),
            ("Last 7 days", "7d"),
            ("Last 30 days", "30d"),
            ("This month", "thismonth"),
            ("This year", "thisyear"),
        ],
    };
    choices
        .iter()
        .map(|&(label, value)| (label.into(), value.into()))
        .collect()
}

impl Explorer {
    pub(crate) fn search_label(&self) -> String {
        let mut label = self.scope_label();
        if self.query.matching.fuzzy && !self.query.term.name().is_empty() {
            label.push_str(" · Fuzzy");
        }
        if self.query.matching.hide_noise {
            label.push_str(" · Caches and dependencies hidden");
        }
        label
    }

    fn scope_label(&self) -> String {
        if self.query.scoped() {
            if let Some(folder) = self.query.trail.last() {
                return format!("In {}", folder.name);
            }
            if let Some(location) = self
                .roots
                .iter()
                .find(|r| Some(r.root_id) == self.query.root)
            {
                let name = std::path::Path::new(&location.path)
                    .file_name()
                    .and_then(|f| f.to_str())
                    .unwrap_or(&location.path);
                return format!("In {name}");
            }
            return "This folder".into();
        }
        "All indexed locations".into()
    }

    pub(crate) fn search_scope(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        let global = self.query.global_scope();
        let live = self.query.live.is_some();
        let offline = self.query.include_offline;
        let matching = self.query.matching;
        let has_index = !self.roots.is_empty();
        let (glyph, tip) = if global {
            (Icon::Search, "Search all indexed locations · Change scope")
        } else if live {
            (Icon::Folder, "Filter this folder · Change scope")
        } else {
            (
                Icon::FolderOpen,
                "Search this folder and subfolders · Change scope",
            )
        };
        // A stock dropdown distributes its icon and caret to the two
        // edges. Keep this pair optically centered inside the search border.
        use gpui_component::button::{Button, ButtonVariants};
        let p = self.palette();
        Button::new("search-scope")
            .ghost()
            .small()
            .tooltip(tip)
            .accessibility_label(tip)
            .w(ui(46.))
            .h(ui(26.))
            .flex_shrink_0()
            .p_0()
            .child(
                row()
                    .gap(ui(4.))
                    .child(icon(glyph, p.muted))
                    .child(icon(Icon::ChevronDown, p.muted).size(ui(12.))),
            )
            .dropdown_menu(move |mut menu, _, _| {
                for (title, scope) in [
                    (
                        if live {
                            "This folder"
                        } else {
                            "This folder and subfolders"
                        },
                        if live {
                            SearchScope::Direct
                        } else {
                            SearchScope::Folder
                        },
                    ),
                    ("All indexed locations", SearchScope::All),
                ] {
                    let owner = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(title)
                            .checked(global == (scope == SearchScope::All))
                            .disabled(scope == SearchScope::All && !has_index)
                            .on_click(move |_, w, cx| {
                                let _ =
                                    owner.update(cx, |this, cx| this.change_scope(scope, w, cx));
                            }),
                    );
                }
                let owner = view.clone();
                menu = menu.separator().item(
                    PopupMenuItem::new("Fuzzy matching")
                        .checked(matching.fuzzy)
                        .on_click(move |_, w, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                this.query.matching.fuzzy = !this.query.matching.fuzzy;
                                this.refresh_matching(w, cx);
                            });
                        }),
                );
                if has_index && (!live || global) {
                    let owner = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new("Hide caches and dependencies")
                            .checked(matching.hide_noise)
                            .on_click(move |_, w, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    this.query.matching.hide_noise =
                                        !this.query.matching.hide_noise;
                                    this.refresh_matching(w, cx);
                                });
                            }),
                    );
                    let owner = view.clone();
                    menu = menu.separator().item(
                        PopupMenuItem::new("Include offline drives")
                            .checked(offline)
                            .on_click(move |_, w, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    this.query.include_offline = !this.query.include_offline;
                                    this.refresh_matching(w, cx);
                                });
                            }),
                    );
                }
                menu = menu.separator();
                for (title, field) in [
                    ("Search by extension…", Filter::Extension),
                    ("Search by size…", Filter::Size),
                    ("Search by date modified…", Filter::Modified),
                ] {
                    let owner = view.clone();
                    menu = menu.item(PopupMenuItem::new(title).on_click(move |_, w, cx| {
                        let _ = owner.update(cx, |this, cx| this.edit_filter(field, false, w, cx));
                    }));
                }
                menu
            })
    }

    fn refresh_matching(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.query.offset = 0;
        self.search.update(cx, |field, cx| field.focus(w, cx));
        if self.query.filtered() {
            self.refilter(false, cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn change_scope(
        &mut self,
        scope: SearchScope,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if scope == SearchScope::All && self.roots.is_empty() {
            return self.inform("Index a drive to search all locations", cx);
        }
        self.query.set_scope(scope);
        self.search.update(cx, |field, cx| field.focus(w, cx));
        if self.query.filtered() {
            self.refilter(false, cx);
        } else {
            cx.notify();
        }
    }

    fn edit_filter(
        &mut self,
        field: Filter,
        toolbar: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = self
            .query
            .term
            .value(field)
            .map(str::to_owned)
            .unwrap_or_else(|| match field {
                Filter::Extension => String::new(),
                Filter::Size => ">=1MB".to_owned(),
                Filter::Modified => Local::now().date_naive().to_string(),
            });
        self.query.set_filter(field, Some(&value), toolbar);
        let text = self.query.term.as_str().to_owned();
        let end = text.len();
        self.search.update(cx, |input, cx| {
            input.set_value(text, w, cx);
            input.focus(w, cx);
            input.set_selected_range(end - value.len()..end, cx);
        });
        self.refilter(false, cx);
    }

    pub(super) fn apply_filters(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let text = self.query.term.as_str().to_owned();
        self.search
            .update(cx, |input, cx| input.set_value(text, w, cx));
        self.focus.focus(w, cx);
        self.refilter(false, cx);
    }

    pub(crate) fn type_filter(&self, p: Palette, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        let selected = self.query.category;
        let searching = self.query.searching();
        let filtered = !selected.is_empty() || self.query.term.has_filters();
        let tip = if searching {
            "Filter results by type, extension, size or date"
        } else {
            "Filter this folder by type, extension, size or date"
        };
        p.action_tool("folder-filter", Icon::ListFilter, tip, false, cx)
            .selected(filtered)
            .dropdown_menu(move |mut menu, w, cx| {
                menu = menu.check_side(gpui_component::Side::Right);
                for (label, key, glyph) in CATEGORIES {
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .icon(
                                gpui_component::Icon::new(glyph)
                                    .text_color(rgb(p.category_color(key))),
                            )
                            .checked(selected == key)
                            .on_click(move |_, w, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    if this.query.searching() && !key.is_empty() {
                                        this.query.category = key;
                                        this.query.offset = 0;
                                    } else {
                                        this.query.set_category(key, false);
                                    }
                                    this.focus.focus(w, cx);
                                    this.refilter(false, cx);
                                });
                            }),
                    );
                }
                let Some(pane) = view.upgrade() else {
                    return menu;
                };
                menu = menu.separator();
                for (field, label, glyph, custom) in [
                    (
                        Filter::Extension,
                        "Extension",
                        Icon::File,
                        "Other extension…",
                    ),
                    (Filter::Size, "Size", Icon::HardDrive, "Custom size…"),
                    (
                        Filter::Modified,
                        "Date modified",
                        Icon::Calendar,
                        "Custom date…",
                    ),
                ] {
                    let explorer = pane.read(cx);
                    let current = explorer.query.term.value(field).unwrap_or("").to_owned();
                    let options = presets(field, &explorer.rows);
                    let owner = view.clone();
                    let title = if current.is_empty() {
                        label.to_owned()
                    } else {
                        let limit = current.char_indices().nth(17).map(|(i, _)| i);
                        let shown = limit
                            .map_or_else(|| current.clone(), |i| format!("{}…", &current[..i]));
                        format!("{label}  ·  {shown}")
                    };
                    menu = menu.submenu_with_icon(
                        Some(gpui_component::Icon::default().path(glyph.path())),
                        title,
                        w,
                        cx,
                        move |mut sub, _, _| {
                            let mut matched = false;
                            for (label, value) in &options {
                                let target = owner.clone();
                                let active = current.eq_ignore_ascii_case(value);
                                matched |= active;
                                let value = value.clone();
                                sub = sub.item(
                                    PopupMenuItem::new(label.clone()).checked(active).on_click(
                                        move |_, w, cx| {
                                            let _ = target.update(cx, |pane, cx| {
                                                let value =
                                                    (!value.is_empty()).then_some(value.as_str());
                                                pane.query.set_filter(field, value, true);
                                                pane.apply_filters(w, cx);
                                            });
                                        },
                                    ),
                                );
                            }
                            let target = owner.clone();
                            sub.separator().item(
                                PopupMenuItem::new(custom).checked(!matched).on_click(
                                    move |_, w, cx| {
                                        let _ = target.update(cx, |pane, cx| {
                                            pane.edit_filter(field, true, w, cx)
                                        });
                                    },
                                ),
                            )
                        },
                    );
                }
                if filtered {
                    let view = view.clone();
                    menu = menu.separator().item(
                        PopupMenuItem::new("Clear filters")
                            .icon(gpui_component::Icon::default().path(Icon::Eraser.path()))
                            .on_click(move |_, w, cx| {
                                let _ = view.update(cx, |pane, cx| {
                                    pane.query.clear_filters();
                                    pane.apply_filters(w, cx);
                                });
                            }),
                    );
                }
                menu
            })
    }
}

#[cfg(test)]
mod tests {
    use super::common_extensions;

    #[test]
    fn extension_menu_groups_by_frequency_with_stable_ties_and_safe_tokens() {
        assert_eq!(
            common_extensions(
                [
                    "zip", "PNG", "rs", "png", "Zip", "tar.gz", "", ".bad", "one two", "bad\n",
                    "a/b"
                ]
                .into_iter()
            ),
            ["png", "zip", "rs", "tar.gz"]
        );
        let items: Vec<_> = (0..200).map(|n| format!("suffix{n}")).collect();
        assert_eq!(common_extensions(items.iter().map(String::as_str)).len(), 8);
    }
}
