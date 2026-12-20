//! Single and batch renames, with guarded undo and redo.
mod follow;
mod panel;
mod plan;
#[cfg(test)]
mod tests;

use super::*;
#[cfg(windows)]
pub(in crate::actions) use plan::Change;
pub(super) use plan::Plan;
use plan::{LIMIT, Location, Mode};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Rename {
    Single(Option<edit::Step>),
    Batch,
    Replay(Direction),
}

pub(super) struct Editor {
    rows: Vec<Entry>,
    location: Location,
    mode: Mode,
    first: Entity<InputState>,
    second: Entity<InputState>,
    _listeners: Vec<Subscription>,
    plan: Option<Plan>,
    notice: Option<String>,
    check: Option<Task<()>>,
    scroll: UniformListScrollHandle,
}

impl Explorer {
    pub(crate) fn renaming_many(&self) -> bool {
        self.actions.bulk.is_some()
    }

    pub(crate) fn begin_bulk(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.transferring() || self.operation.is_some() || self.pending_selection.is_some() {
            return self.inform("Wait for the current operation to finish", cx);
        }
        if self.query.searching() {
            return self.inform("Open a folder to rename multiple items", cx);
        }
        if self.actions.selected.len() > LIMIT {
            return self.inform("Select up to 2,000 files or folders", cx);
        }
        let location = if let Some(root) = self.query.root.filter(|r| self.available(*r)) {
            Location::Indexed((root, self.query.trail.last().map_or(0, |f| f.id)))
        } else {
            #[cfg(windows)]
            if let Some(path) = self.query.live.clone() {
                Location::Live(path)
            } else {
                return self.inform("This folder is unavailable", cx);
            }
            #[cfg(not(windows))]
            return self.inform("Open an indexed folder to rename items", cx);
        };
        let rows = self
            .rows
            .iter()
            .filter(|row| self.actions.selected.contains(&key(row)))
            .cloned()
            .collect::<Vec<_>>();
        if rows.len() != self.actions.selected.len()
            || rows
                .iter()
                .any(|r| !matches!(r.kind.as_str(), "directory" | "file"))
        {
            return self.inform("Select available files and folders only", cx);
        }
        let first = cx.new(|cx| InputState::new(w, cx));
        let second = cx.new(|cx| InputState::new(w, cx));
        let mut listeners = vec![];
        for input in [&first, &second] {
            listeners.push(
                cx.subscribe_in(input, w, |this, _, event, w, cx| match event {
                    InputEvent::Change => this.check_bulk(cx),
                    InputEvent::PressEnter { .. } => this.apply_bulk(w, cx),
                    _ => {}
                }),
            );
        }
        self.smooth.cancel_files();
        self.error = None;
        self.actions.bulk = Some(Editor {
            rows,
            location,
            mode: Mode::Number,
            first,
            second,
            _listeners: listeners,
            plan: None,
            notice: None,
            check: None,
            scroll: Default::default(),
        });
        self.set_rename_mode(Mode::Number, w, cx);
    }

    fn set_rename_mode(&mut self, mode: Mode, w: &mut Window, cx: &mut Context<Self>) {
        if self.operation.is_some() {
            return;
        }
        let Some(editor) = &mut self.actions.bulk else {
            return;
        };
        editor.mode = mode;
        editor.first.update(cx, |field, cx| {
            field.set_value("", w, cx);
            field.focus(w, cx);
        });
        editor.second.update(cx, |field, cx| {
            field.set_value(if mode == Mode::Number { "01" } else { "" }, w, cx)
        });
        self.check_bulk(cx);
    }

    fn check_bulk(&mut self, cx: &mut Context<Self>) {
        if self.operation.is_some() {
            return;
        }
        let Some(editor) = &mut self.actions.bulk else {
            return;
        };
        editor.check = None;
        editor.plan = None;
        editor.notice = None;
        self.smooth.reset("rename-preview");
        editor.scroll.scroll_to_item(0, ScrollStrategy::Top);
        let first = editor.first.read(cx).value();
        let second = editor.second.read(cx).value();
        cx.notify();
        if first.is_empty() {
            return;
        }
        let result = Plan::build(
            editor.location.clone(),
            &editor.rows,
            editor.mode,
            &first,
            &second,
        );
        let plan = match result {
            Ok(plan) => plan,
            Err(error) => {
                editor.notice = Some(error);
                return;
            }
        };
        editor.plan = Some(plan.clone());
        let engine = self.engine.clone();
        // Editing or leaving the panel drops this task. A late check cannot
        // approve a newer preview, and the check itself is read-only.
        editor.check = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let result = cx
                .background_spawn(async move { plan.run(&engine, true) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(editor) = &mut this.actions.bulk else {
                    return;
                };
                editor.check = None;
                match result {
                    Ok(plan) => editor.plan = Some(plan),
                    Err(error) => editor.notice = Some(error),
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn cancel_bulk(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.operation.is_none() {
            self.actions.bulk = None;
            self.smooth.reset("rename-preview");
            self.focus.focus(w, cx);
            cx.notify();
        }
    }

    fn apply_bulk(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.actions.bulk.as_ref() else {
            return;
        };
        if editor.check.is_some() || editor.notice.is_some() {
            return;
        }
        if let Some(plan) = editor.plan.clone() {
            self.run_rename(plan, Rename::Batch, w, cx);
        }
    }

    pub(crate) fn rename_one(
        &mut self,
        edit: Edit,
        name: String,
        step: Option<edit::Step>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self
            .rows
            .iter()
            .find(|r| key(r) == (edit.root, edit.target))
        else {
            self.error = Some("The original item is missing. Refresh the folder.".into());
            cx.notify();
            return;
        };
        if row.name == name {
            if step.is_none_or(|step| !self.advance_name(step, None, w, cx)) {
                self.cancel_edit(w, cx);
            }
            return;
        }
        match Plan::single(&self.query, row, name) {
            Ok(plan) => self.run_rename(plan, Rename::Single(step), w, cx),
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }

    pub(super) fn run_rename(
        &mut self,
        plan: Plan,
        intent: Rename,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.operation.is_some() || self.transferring() {
            return;
        }
        self.operation = Some(if intent == Rename::Replay(Direction::Undo) {
            "Restoring names…"
        } else {
            "Renaming…"
        });
        self.error = None;
        if !matches!(intent, Rename::Single(_)) {
            self.focus.focus(w, cx);
        }
        cx.notify();
        let engine = self.engine.clone();
        let generation = self.generation;
        let work = cx.background_spawn(async move {
            let checked = if matches!(intent, Rename::Single(_)) {
                plan.run(&engine, true)?
            } else {
                plan
            };
            checked.run(&engine, false)
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, w, cx| {
                this.operation = None;
                match result {
                    Ok(reverse) => this.finish_rename(intent, reverse, generation, w, cx),
                    Err(error) => {
                        if let Some(editor) = &mut this.actions.bulk {
                            editor.notice = Some(error);
                        } else {
                            this.error = Some(error);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_rename(
        &mut self,
        intent: Rename,
        reverse: Plan,
        generation: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let affected = self.publish_rename(&reverse, cx);
        let (replay, message) = match intent {
            Rename::Single(_) => (None, "Renamed · Ctrl+Z to undo"),
            Rename::Batch => (None, "Items renamed · Ctrl+Z to undo"),
            Rename::Replay(Direction::Undo) => {
                (Some(Direction::Undo), "Rename undone · Ctrl+Y to redo")
            }
            Rename::Replay(Direction::Redo) => {
                (Some(Direction::Redo), "Rename redone · Ctrl+Z to undo")
            }
        };
        let message = crate::view::shortcut_label(message);
        // Live IDs are derived from the path. Follow the new name when
        // replaying a selected rename, without pulling a different tab away
        // from its current selection.
        let reveal = if let [change] = reverse.changes.as_slice()
            && reverse.in_folder(&self.query)
            && (matches!(intent, Rename::Single(_))
                || replay.is_some()
                    && self.actions.selected.len() == 1
                    && self
                        .selected
                        .and_then(|i| self.rows.get(i))
                        .is_some_and(|row| row.name == change.new_name))
        {
            Some(change.old_name.clone())
        } else {
            None
        };
        let next = match intent {
            Rename::Single(Some(step)) if generation == self.generation => reverse
                .changes
                .first()
                .map(|change| (step, change.old_name.clone())),
            _ => None,
        };
        self.actions.history.finish_rename(replay, reverse);
        if let Some((step, name)) = next
            && self.advance_name(step, Some(name), w, cx)
        {
            self.inform(message, cx);
            return;
        }
        if intent == Rename::Batch {
            self.cancel_bulk(w, cx);
        }
        if generation == self.generation
            && let Some(name) = reveal
        {
            self.after_save(name, w, cx);
        } else if generation == self.generation {
            if matches!(intent, Rename::Single(_)) {
                self.focus.focus(w, cx);
            }
            self.reload_in_place(cx);
        } else if affected {
            self.refresh_after_rename(cx);
        }
        self.inform(message, cx);
    }
}
