use super::*;
mod advance;
pub(crate) use advance::{Step, Walk, init};
use gpui_component::{Sizable, input::Input};
use gpui_kit_assets::IconName as Icon;
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EditAction {
    Rename,
    NewFile,
    NewFolder,
}

#[derive(Clone, Copy)]
pub(super) struct Edit {
    pub(super) action: EditAction,
    pub(super) root: i64,
    pub(super) target: i64,
}

impl Edit {
    pub fn renaming(self, row: &Entry) -> bool {
        self.action == EditAction::Rename && (self.root, self.target) == actions::key(row)
    }
}

fn rename_index(
    rows: &[Entry],
    selected: &HashSet<(i64, i64)>,
    cursor: Option<usize>,
) -> Option<usize> {
    if selected.len() != 1 {
        return None;
    }
    let chosen = |row: &Entry| selected.contains(&actions::key(row));
    cursor
        .filter(|&i| rows.get(i).is_some_and(chosen))
        .or_else(|| rows.iter().position(chosen))
}

fn name_end(name: &str, file: bool) -> usize {
    if file {
        std::path::Path::new(name)
            .file_stem()
            .map_or(name.len(), |stem| stem.len())
    } else {
        name.len()
    }
}

impl EditAction {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Rename => "Rename",
            Self::NewFolder => "New folder",
            Self::NewFile => "New file",
        }
    }
}

// These are just suggestions from the visible listing. The final filesystem
// operation still checks for a collision, including unloaded or filtered files.
fn suggested_name(action: EditAction, names: impl Iterator<Item = impl AsRef<str>>) -> String {
    let (stem, suffix) = match action {
        EditAction::NewFile => ("New text document", ".txt"),
        EditAction::NewFolder => ("New folder", ""),
        EditAction::Rename => unreachable!(),
    };
    let occupied: HashSet<_> = names
        .filter_map(|s| {
            let name = s.as_ref();
            name.get(..stem.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(stem))
                .then(|| name.to_ascii_lowercase())
        })
        .collect();
    let mut name = format!("{stem}{suffix}");
    let mut n = 2;
    while occupied.contains(&name.to_ascii_lowercase()) {
        name = format!("{stem} ({n}){suffix}");
        n += 1;
    }
    name
}

fn edit_error(error: String) -> String {
    if error.contains("PathAlreadyExists") || error.contains("NameInUse") {
        "An item with that name already exists. Choose another name.".into()
    } else if error.contains("InvalidName") {
        "Enter a valid file or folder name.".into()
    } else if error.contains("IndexBusy") {
        "Indexing is busy. Try again when it finishes.".into()
    } else if error.contains("AccessDenied") || error.contains("PermissionDenied") {
        "Access denied. Check the folder permissions or close the file and try again.".into()
    } else {
        error
    }
}

impl Explorer {
    pub(super) fn start_edit(
        &mut self,
        action: EditAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.operation.is_some()
            || self.edit.is_some()
            || self.loading
            || self.pending_selection.is_some()
        {
            return;
        }
        if self.transferring() {
            return self.inform("Wait for transfers to finish", cx);
        }
        if !cfg!(windows) && self.query.browsing() {
            return self.inform("Index this folder to edit its contents", cx);
        }
        let (root, target, value, is_file) = match action {
            EditAction::Rename => {
                if self.actions.selected.len() > 1 {
                    return self.begin_bulk(window, cx);
                }
                let Some(index) = rename_index(&self.rows, &self.actions.selected, self.selected)
                else {
                    return self.inform("Select a file or folder to rename", cx);
                };
                if self.local_row(index).is_none() {
                    return self.reveal_for(index, actions::Follow::Rename, cx);
                }
                let row = &self.rows[index];
                if !matches!(row.kind.as_str(), "file" | "directory") {
                    return self.inform("Select a file or folder to rename", cx);
                }
                let value = (row.root_id, row.id, row.name.clone(), row.kind == "file");
                self.cancel_typeahead();
                self.select_row(index, false, false);
                self.scroll_to_row(index, ScrollStrategy::Nearest);
                value
            }
            EditAction::NewFolder | EditAction::NewFile => {
                let Some(root) = self
                    .query
                    .root
                    .or_else(|| self.query.browsing().then_some(0))
                    .filter(|_| !self.query.searching())
                else {
                    return self.inform("Open a folder to create an item", cx);
                };
                let value = suggested_name(action, self.rows.iter().map(|r| &r.name));
                (
                    root,
                    self.query.trail.last().map_or(0, |f| f.id),
                    value,
                    action == EditAction::NewFile,
                )
            }
        };
        if root != 0
            && !self
                .roots
                .iter()
                .any(|r| r.root_id == root && !r.offline && !r.indexing)
        {
            return self.inform("This location is offline or still indexing", cx);
        }
        let end = name_end(&value, is_file);
        self.smooth.cancel_files();
        self.error = None;
        self.name_walk = None;
        self.edit = Some(Edit {
            action,
            root,
            target,
        });
        self.name.update(cx, |field, cx| {
            field.set_value(value, window, cx);
            field.focus(window, cx);
            field.set_selected_range(0..end, cx);
        });
        cx.notify();
    }

    pub(super) fn cancel_edit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.operation.is_none() && self.edit.take().is_some() {
            self.name_walk = None;
            self.error = None;
            self.focus.focus(w, cx);
            cx.notify();
        }
    }

    pub(super) fn name_field(
        &self,
        label: &'static str,
        buttons: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette();
        let border = if self.error.is_some() {
            rgb(p.error())
        } else {
            rgba((p.accent << 8) | 0x88)
        };
        let busy = self.operation.is_some();
        div()
            .id("file-name-editor")
            .when(
                self.edit.is_some_and(|e| e.action == EditAction::Rename),
                |s| {
                    s.key_context("RenameItem")
                        .aria_description(
                            "Tab saves and edits the next name. Shift+Tab edits the previous name.",
                        )
                        .aria_keyshortcuts("Tab Shift+Tab")
                        .on_action(cx.listener(|this, _: &advance::NextName, w, cx| {
                            this.step_name(Step::Next, w, cx)
                        }))
                        .on_action(cx.listener(|this, _: &advance::PreviousName, w, cx| {
                            this.step_name(Step::Previous, w, cx)
                        }))
                },
            )
            .flex()
            .items_center()
            .gap_1()
            .flex_1()
            .min_w_0()
            .h(ui(24.))
            .on_mouse_down_out(cx.listener(|this, _, w, cx| this.cancel_edit(w, cx)))
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .rounded(px(5.))
                    .px_1()
                    .border_1()
                    .border_color(border)
                    .bg(rgba((p.panel << 8) | 0xbb))
                    .child(
                        Input::new(&self.name)
                            .aria_label(label)
                            .appearance(false)
                            .small()
                            .h(ui(22.))
                            .disabled(busy),
                    ),
            )
            .when(buttons && !busy, |s| {
                s.child(
                    view::tool("save", Icon::Check, "Save (Enter)")
                        .xsmall()
                        .on_click(cx.listener(|this, _, w, cx| this.save_name(w, cx))),
                )
                .child(
                    view::tool("discard", Icon::X, "Cancel (Esc)")
                        .xsmall()
                        .on_click(cx.listener(|this, _, w, cx| this.cancel_edit(w, cx))),
                )
            })
    }

    pub(super) fn save_name(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.save_and_step(None, w, cx);
    }

    fn save_and_step(&mut self, step: Option<Step>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.edit else { return };
        if self.operation.is_some() {
            return;
        }
        if self.transferring() {
            return self.inform("Wait for transfers to finish", cx);
        }
        let name = self.name.read(cx).value().to_string();
        if name.trim().is_empty() {
            self.error = Some("Enter a name.".into());
            cx.notify();
            return;
        }
        #[cfg(windows)]
        if !crate::actions::valid_name(&name) {
            self.error = Some("Enter a valid Windows file or folder name.".into());
            cx.notify();
            return;
        }
        self.error = None;
        let command = match edit.action {
            EditAction::Rename => return self.rename_one(edit, name, step, w, cx),
            EditAction::NewFile => "create-file",
            EditAction::NewFolder => "create-folder",
        };
        #[cfg(windows)]
        let live = self.query.live.clone();
        let generation = self.generation;
        let saved = name.clone();
        self.operation = Some("Saving…");
        let engine = self.engine.clone();
        let task = cx.background_spawn(async move {
            #[cfg(windows)]
            if edit.root == 0 {
                return actions::create_live(
                    &engine,
                    live.as_deref().ok_or("The folder is unavailable.")?,
                    edit.action,
                    &name,
                )
                .map(|_| None);
            }
            engine.run::<Option<actions::ItemReceipt>>(
                command,
                [
                    edit.root.to_string(),
                    edit.target.to_string(),
                    name,
                    "--record-undo".into(),
                ],
            )
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, w, cx| {
                this.operation = None;
                match result {
                    Ok(item) => {
                        let unavailable = edit.root != 0 && item.is_none();
                        this.actions.record_creation(item);
                        if generation == this.generation {
                            this.after_save(saved, w, cx);
                            this.refresh_peer(cx);
                        }
                        if edit.root != 0 {
                            this.reconcile(cx);
                        }
                        if unavailable {
                            this.inform("Created, but undo is unavailable for this item.", cx);
                        }
                    }
                    Err(e) => this.error = Some(edit_error(e)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn after_save(&mut self, name: String, w: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(w, cx);
        let position = if self.query.searching() {
            tabs::Position::default()
        } else {
            tabs::Position::saved(name)
        };
        self.load_at(false, position, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{Edit, EditAction, edit_error, name_end, rename_index, suggested_name};
    use crate::Entry;
    use std::collections::HashSet;

    #[test]
    fn rename_follows_the_single_selected_item_over_an_unselected_cursor() {
        let rows: Vec<Entry> = (1..=3)
            .map(|id| {
                serde_json::from_value(serde_json::json!({
                    "rootId": id, "id": 8, "kind": "file", "name": "photo.jpg", "category": "images"
                }))
                .unwrap()
            })
            .collect();
        let selection = HashSet::from([(2, 8)]);
        assert_eq!(rename_index(&rows, &selection, Some(0)), Some(1));
        assert_eq!(rename_index(&rows, &selection, None), Some(1));
        assert_eq!(rename_index(&rows, &HashSet::new(), Some(0)), None);
        assert_eq!(
            rename_index(&rows, &HashSet::from([(1, 8), (3, 8)]), Some(2)),
            None
        );
        assert_eq!(rename_index(&rows, &HashSet::from([(2, 9)]), Some(2)), None);
        let mut edit = Edit {
            action: EditAction::Rename,
            root: 2,
            target: 8,
        };
        assert!(edit.renaming(&rows[1]));
        assert!(!edit.renaming(&rows[0]));
        edit.action = EditAction::NewFile;
        assert!(!edit.renaming(&rows[1]));
    }

    #[test]
    fn rename_selects_a_unicode_stem_without_hiding_dotfiles_or_folder_suffixes() {
        for (name, file, selected) in [
            ("café.档案.gz", true, "café.档案"),
            ("design.pages", false, "design.pages"),
            (".profile", true, ".profile"),
            (".env.local", true, ".env"),
            ("記録 📷", true, "記録 📷"),
        ] {
            assert_eq!(&name[..name_end(name, file)], selected);
        }
    }

    #[test]
    fn new_document_names_keep_the_extension_and_use_the_first_free_number() {
        let names = [
            "new text document.TXT",
            "New text document (2).txt",
            "New text document (4).txt",
            "å文📄",
            "New folder",
        ];
        assert_eq!(
            suggested_name(EditAction::NewFile, names.iter()),
            "New text document (3).txt"
        );
        assert_eq!(
            suggested_name(EditAction::NewFolder, names.iter()),
            "New folder (2)"
        );
        assert_eq!(
            suggested_name(EditAction::NewFile, ["New text document (2).txt"].iter()),
            "New text document.txt"
        );
    }

    #[test]
    fn editor_identifies_both_on_disk_and_indexed_collisions() {
        for code in ["PathAlreadyExists", "NameInUse"] {
            assert!(edit_error(format!("Indexer command failed: {code}")).contains("another name"));
        }
        assert_eq!(
            edit_error("unrecognized failure".into()),
            "unrecognized failure"
        );
    }
}
