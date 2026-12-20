use super::{display_size, field};
use crate::{
    Entry,
    view::{self, Palette},
};
use gpui::{prelude::*, *};
use gpui_kit_assets::IconName as Icon;
use std::collections::{HashMap, HashSet};

const TOP_TYPES: usize = 5;

struct FileType {
    label: String,
    category: String,
    count: usize,
}

/// Shared by the footer and inspector. The selection, listing and folder-size
/// updates all invalidate the same cell, including changes with an equal count.
#[derive(Default)]
pub(crate) struct SelectionSummary {
    count: usize,
    pub(super) single: Option<usize>,
    files: usize,
    folders: usize,
    links: usize,
    nested: usize,
    known: usize,
    total: u64,
    types: Vec<FileType>,
}

impl SelectionSummary {
    pub(crate) fn new(
        rows: &[Entry],
        selected: &HashSet<(i64, i64)>,
        sizes: &HashMap<i64, u64>,
        searching: bool,
    ) -> Self {
        let count = selected.len();
        let mut summary = Self {
            count,
            ..Self::default()
        };
        // The engine supplies canonical types (e.g. JPG and JFIF are JPEG).
        // Only group those and a fallback, never arbitrary user extensions.
        let mut types = HashMap::new();
        for (i, row) in rows
            .iter()
            .enumerate()
            .filter(|(_, row)| selected.contains(&(row.root_id, row.id)))
            .take(count)
        {
            if count == 1 {
                summary.single = Some(i);
            }
            match row.kind.as_str() {
                "file" => {
                    summary.files += 1;
                    if count > 1 {
                        let kind = row.file_type.as_deref().unwrap_or_default();
                        let (_, n) = types.entry(kind).or_insert((row.category.as_str(), 0));
                        *n += 1;
                    }
                }
                "directory" => summary.folders += 1,
                "sym_link" => summary.links += 1,
                _ => {}
            }
            // Counts describe the visible selection. Only the byte total rolls
            // descendants into a selected ancestor, within the same root.
            if searching
                && row
                    .trail
                    .iter()
                    .any(|parent| selected.contains(&(row.root_id, parent.id)))
            {
                summary.nested += 1;
                continue;
            }
            let size = row.display_size(sizes, searching);
            if let Some(size) = size {
                summary.known += 1;
                summary.total = summary.total.saturating_add(size);
            }
        }
        summary.types = types
            .into_iter()
            .map(|(kind, (category, count))| FileType {
                label: if kind.is_empty() {
                    "Unclassified".into()
                } else {
                    view::type_label(kind)
                },
                category: category.to_owned(),
                count,
            })
            .collect();
        summary
            .types
            .sort_unstable_by(|a, b| b.count.cmp(&a.count).then_with(|| a.label.cmp(&b.label)));
        summary.types.truncate(TOP_TYPES);
        summary
    }

    fn unknown(&self) -> usize {
        self.count - self.nested - self.known
    }

    pub(crate) fn status(&self) -> String {
        let count = self.count;
        let size = view::bytes(Some(self.total));
        if self.unknown() == 0 {
            format!("{count} selected - {size}")
        } else if self.total > 0 {
            format!("{count} selected - at least {size}")
        } else {
            format!("{count} selected")
        }
    }

    pub(super) fn panel(&self, p: Palette) -> Div {
        let other = self.count - self.files - self.folders - self.links;
        let mut card = div()
            .rounded_lg()
            .border_1()
            .border_color(rgba((p.line << 8) | 0x32))
            .bg(rgba((p.panel << 8) | 0x65))
            .p_3()
            .child(
                div()
                    .id("inspector-selection")
                    .role(Role::Status)
                    .aria_label(self.status())
                    .flex()
                    .items_center()
                    .gap_2()
                    .mb_2()
                    .text_size(crate::ui(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(view::icon(Icon::Layers, p.accent))
                    .child(format!("{} selected", self.count)),
            );
        for (label, glyph, count) in [
            ("Files", Icon::File, self.files),
            ("Folders", Icon::Folder, self.folders),
            ("Links", Icon::Link, self.links),
            ("Other", Icon::Ellipsis, other),
        ] {
            if count > 0 {
                card = card.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .py_0p5()
                        .child(view::icon(glyph, p.muted))
                        .child(div().flex_1().text_color(rgb(p.muted)).child(label))
                        .child(count.to_string()),
                );
            }
        }

        let mut body = div().child(card);
        let note = |text| div().mt_1().text_xs().text_color(rgb(p.muted)).child(text);
        if self.known > 0 {
            let scope = format!("selection-{}-{}", self.count, self.total);
            let label = if self.unknown() == 0 {
                "Combined size"
            } else {
                "Known size"
            };
            body = body.child(field(p, &scope, label, display_size(self.total)));
            if self.total >= 1024 {
                body = body.child(field(p, &scope, "Bytes", self.total.to_string()));
            }
        }
        match self.unknown() {
            0 => {}
            1 => body = body.child(note("Size unavailable for 1 item.".to_owned())),
            n => body = body.child(note(format!("Sizes unavailable for {n} items."))),
        }
        if self.nested > 0 {
            body = body.child(note(
                "Items inside selected folders count only once toward size.".to_owned(),
            ));
        }
        if self.files == 0 {
            return body;
        }
        body = body.child(
            div()
                .mt_4()
                .font_weight(FontWeight::SEMIBOLD)
                .child("File types"),
        );
        let mut rest = self.files;
        for kind in &self.types {
            rest -= kind.count;
            body = body.child(type_row(
                p,
                &kind.label,
                &kind.category,
                kind.count,
                self.files,
            ));
        }
        if rest > 0 {
            body = body.child(type_row(p, "Other types", "other", rest, self.files));
        }
        body
    }
}

fn type_row(p: Palette, label: &str, category: &str, count: usize, files: usize) -> Div {
    let share = count as f32 / files as f32;
    let noun = if files == 1 { "file" } else { "files" };
    let description = format!("{label} · {count} of {files} selected {noun}");
    div()
        .mt_2()
        .child(
            div()
                .id(SharedString::from(format!("inspector-type-{label}")))
                .role(Role::Label)
                .aria_label(description.clone())
                .flex()
                .items_center()
                .justify_between()
                .text_xs()
                .child(label.to_owned())
                .child(count.to_string())
                .tooltip(move |w, cx| {
                    gpui_component::tooltip::Tooltip::new(description.clone()).build(w, cx)
                }),
        )
        .child(
            div()
                .mt_1()
                .h(crate::ui(4.))
                .rounded_full()
                .bg(rgba((p.line << 8) | 0x35))
                .child(
                    div()
                        .h_full()
                        .w(relative(share))
                        .min_w(crate::ui(2.))
                        .rounded_full()
                        .bg(rgb(p.category_color(category))),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::{Entry, HashMap, SelectionSummary};

    fn row(root: i64, id: i64, kind: &str, size: Option<u64>, trail: &[i64]) -> Entry {
        Entry {
            id,
            root_id: root,
            name: format!("item-{id}"),
            kind: kind.into(),
            file_type: None,
            extension: None,
            category: "other".into(),
            size,
            modified_ms: None,
            trail: trail
                .iter()
                .map(|&id| crate::Folder {
                    id,
                    name: id.to_string(),
                })
                .collect(),
        }
    }

    #[test]
    fn a_selected_ancestor_covers_bytes_only_within_its_own_root() {
        let rows = [
            row(1, 1, "directory", Some(200), &[]),
            row(1, 2, "directory", Some(80), &[1]),
            row(1, 3, "file", Some(35), &[1, 2]),
            row(2, 1, "directory", Some(300), &[]),
            row(2, 3, "file", Some(40), &[1]),
            row(2, 4, "sym_link", None, &[]),
        ];
        let selected = [(1, 1), (1, 2), (1, 3), (2, 3), (2, 4)].into();
        let summary = SelectionSummary::new(&rows, &selected, &HashMap::new(), true);
        assert_eq!((summary.files, summary.folders, summary.links), (2, 2, 1));
        assert_eq!(
            (summary.nested, summary.known, summary.unknown()),
            (2, 2, 1)
        );
        assert_eq!(summary.status(), "5 selected - at least 240 B");
        assert_eq!(summary.single, None);
        let single = SelectionSummary::new(&rows, &[(2, 3)].into(), &HashMap::new(), true);
        assert_eq!(single.single, Some(4));
        assert_eq!(single.total, 40);
    }

    #[test]
    fn zero_bytes_is_known_and_single_root_sizes_never_leak_into_search() {
        let rows = [
            row(3, 1, "directory", None, &[]),
            row(3, 2, "file", Some(0), &[]),
        ];
        let selected = [(3, 1), (3, 2)].into();
        let sizes = [(1, 1024)].into();
        let direct = SelectionSummary::new(&rows, &selected, &sizes, false);
        assert_eq!(direct.status(), "2 selected - 1.0 KB");
        let search = SelectionSummary::new(&rows, &selected, &sizes, true);
        assert_eq!((search.total, search.known, search.unknown()), (0, 1, 1));
        assert_eq!(search.status(), "2 selected");
        let empty = SelectionSummary::new(&rows, &selected, &[(1, 0)].into(), false);
        assert_eq!(empty.status(), "2 selected - 0 B");
    }

    #[test]
    fn top_types_group_aliases_and_break_ties_by_display_name() {
        let rows: Vec<_> = [
            ("jpeg", "JPG"),
            ("png", "png"),
            ("jpeg", "jfif"),
            ("png", "PNG"),
            ("webp", "webp"),
            ("rs", "rs"),
            ("cpp", "hpp"),
            ("zip", "zip"),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (kind, ext))| {
            let mut item = row(0, i as i64, "file", Some(1), &[]);
            item.file_type = Some(kind.to_owned());
            item.extension = Some(ext.to_owned());
            item
        })
        .collect();
        let selected = rows.iter().map(|entry| (entry.root_id, entry.id)).collect();
        let summary = SelectionSummary::new(&rows, &selected, &HashMap::new(), false);
        assert_eq!(summary.files, 8);
        let groups: Vec<_> = summary
            .types
            .iter()
            .map(|kind| (kind.label.as_str(), kind.count))
            .collect();
        assert_eq!(
            groups,
            [
                ("JPEG", 2),
                ("PNG", 2),
                ("C++", 1),
                ("Rust", 1),
                ("WebP", 1)
            ]
        );
    }
}
