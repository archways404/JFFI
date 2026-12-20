use super::*;
use crate::view::Palette;
use chrono::{DateTime, Local};

mod exif;
mod photo;
mod selection;
pub(super) use photo::PhotoCache;
pub(crate) use selection::SelectionSummary;

impl Explorer {
    pub(crate) fn entry_art(&self, i: usize, height: f32, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let entry = &self.rows[i];
        let frame = div()
            .w_full()
            .h(crate::ui(height))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .overflow_hidden();
        if entry.kind == "file"
            && let Some(archive) = crate::view::ArchiveIcon::for_name(&entry.name)
        {
            return frame.child(archive.art(p, height * 0.54));
        }
        if self.settings.thumbnails
            && self.bench.is_none()
            && let Some(image) = self.cached_thumbnail(i, true, cx)
        {
            return frame.child(img(image).size_full().object_fit(ObjectFit::Contain));
        }
        let glyph = match entry.kind.as_str() {
            "directory" => return frame.child(self.folder_icon(entry).art(p, height * 0.4)),
            "sym_link" => Icon::Link,
            _ => match entry.category.as_str() {
                "images" => Icon::Image,
                "video" => Icon::Film,
                "audio" => Icon::Music,
                "documents" => Icon::FileText,
                "code" => Icon::Code,
                "archives" => Icon::Archive,
                _ => Icon::File,
            },
        };
        let color = p.category_color(&entry.category);
        frame.child(
            svg()
                .path(glyph.path())
                .size(crate::ui(height * 0.4))
                .text_color(rgb(color)),
        )
    }

    fn inspector_summary(&self) -> &SelectionSummary {
        self.actions.summary.get_or_init(|| {
            SelectionSummary::new(
                &self.rows,
                &self.actions.selected,
                &self.sizes.values,
                self.query.searching(),
            )
        })
    }

    fn inspected_row(&self) -> Option<usize> {
        if self.actions.selected.len() != 1 {
            return None;
        }
        // Ctrl-click and focus-only navigation can leave the cursor on an
        // unselected row. Follow the remaining selection, including in search.
        self.selected.filter(|&i| self.row_selected(i)).or_else(|| {
            self.inspector_summary()
                .single
                .filter(|&i| self.row_selected(i))
        })
    }

    pub(crate) fn inspector_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = self.palette();
        let selected = self.inspected_row();
        let key = selected.map(|i| (self.rows[i].root_id, self.rows[i].id));
        if self.preview.inspected.replace(key) != key {
            self.smooth.reset("inspector");
        }
        let photo = self.inspector_photo(cx);
        let panel = div()
            .id("inspector")
            .w(crate::ui(265.))
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .map(|el| self.smooth.vertical("inspector", el, cx))
            .p_3()
            .text_color(rgb(p.text))
            .text_sm()
            .child(
                div()
                    .mb_3()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Details"),
            );
        if self.actions.selected.len() > 1 {
            return panel.child(self.inspector_summary().panel(p));
        }
        let Some(i) = selected else {
            return panel.child(
                div()
                    .text_color(rgb(p.muted))
                    .child("Select an item to see its details."),
            );
        };
        let entry = &self.rows[i];
        let root = self.roots.iter().find(|r| r.root_id == entry.root_id);
        let online = entry.root_id == 0 || root.is_some_and(|r| !r.offline);
        let scope = format!("{}-{}", entry.root_id, entry.id);
        let field = |label, value| field(p, &scope, label, value);
        let kind = match entry.kind.as_str() {
            "directory" => "Folder".into(),
            "sym_link" => "Symbolic link".into(),
            _ => entry
                .file_type
                .as_deref()
                .map_or_else(|| "File".into(), crate::view::type_label),
        };
        let size = entry.display_size(&self.sizes.values, self.query.searching());
        let modified = entry
            .modified_ms
            .and_then(DateTime::from_timestamp_millis)
            .map(|date| {
                date.with_timezone(&Local)
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string()
            });
        let location = root
            .map(|root| {
                let mut path = std::path::PathBuf::from(&root.path);
                let trail = if self.query.searching() {
                    &entry.trail
                } else {
                    &self.query.trail
                };
                path.extend(trail.iter().map(|folder| &folder.name));
                path
            })
            .or_else(|| self.query.live.clone());
        panel
            .child(self.entry_art(i, 164., cx))
            .when(online && entry.kind == "file", |s| {
                s.child(
                    div()
                        .id("inspect-preview")
                        .role(Role::Button)
                        .aria_label("Preview file")
                        .aria_keyshortcuts("Space")
                        .tooltip(|w, cx| {
                            gpui_component::tooltip::Tooltip::new("Preview file (Space)")
                                .build(w, cx)
                        })
                        .mt_2()
                        .rounded_md()
                        .py_1()
                        .px_2()
                        .flex()
                        .items_center()
                        .justify_between()
                        .bg(rgb(p.select))
                        .hover(move |s| s.bg(rgb(p.hover)))
                        .cursor_pointer()
                        .child("Preview")
                        .child(div().text_xs().text_color(rgb(p.muted)).child("Space"))
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.focus.focus(w, cx);
                            if let Some(i) = this.inspected_row() {
                                this.show_preview(i, cx);
                            }
                        })),
                )
            })
            .child(field("Name", entry.name.clone()))
            .when_some(photo, |s, photo| s.child(photo))
            .child(field("Type", kind))
            .when_some(
                entry.extension.as_ref().filter(|ext| !ext.is_empty()),
                |s, ext| s.child(field("Extension", ext.clone())),
            )
            .when_some(size, |s, n| {
                s.child(field("Size", display_size(n)))
                    .when(n >= 1024, |s| s.child(field("Bytes", n.to_string())))
            })
            .when_some(modified, |s, value| s.child(field("Modified", value)))
            .when_some(location, |s, path| {
                s.child(field("Location", path.to_string_lossy().into_owned()))
                    .child(field(
                        "Full path",
                        path.join(&entry.name).to_string_lossy().into_owned(),
                    ))
            })
            .when(!online, |s| {
                s.child(
                    div()
                        .mt_3()
                        .text_color(rgb(p.muted))
                        .child("Location offline"),
                )
            })
    }
}

fn field(p: Palette, scope: &str, label: &'static str, value: String) -> Div {
    let value = SharedString::from(value);
    let copy = value.clone();
    div()
        .mt_2()
        .child(div().text_xs().text_color(rgb(p.muted)).child(label))
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "inspector-field-{scope}-{label}"
                        )))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_ellipsis_middle()
                        .child(value.clone())
                        .tooltip(move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(value.clone()).build(w, cx)
                        }),
                )
                .child(
                    gpui_component::clipboard::Clipboard::new(SharedString::from(format!(
                        "copy-{scope}-{label}",
                    )))
                    .value(copy)
                    .tooltip(format!("Copy {label}"))
                    .accessibility_label(format!("Copy {label}")),
                ),
        )
}

fn display_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    for unit in ["KB", "MB", "GB", "TB", "PB", "EB"] {
        value /= 1024.;
        if value < 1024. {
            return format!("{value:.1} {unit}");
        }
    }
    unreachable!()
}
