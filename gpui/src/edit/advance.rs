//! Tab continues from the order the user saw before a rename changed the
//! sort order. Never open an editor by index after a refresh.
use super::*;
use std::collections::HashMap;

#[cfg(test)]
mod tests;

actions!(rename, [NextName, PreviousName]);

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", NextName, Some("RenameItem")),
        KeyBinding::new("shift-tab", PreviousName, Some("RenameItem")),
    ]);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Next,
    Previous,
}

type Key = (i64, i64);

#[derive(Default)]
pub(crate) struct Walk {
    order: Vec<Key>,
    reached_start: bool,
    reached_end: bool,
    // Only keep names of visited indexed items. A rename can move them
    // outside the loaded pages before the user steps back.
    visited: HashMap<Key, String>,
    pending: Option<Subscription>,
}

fn eligible(row: &Entry, roots: &[Location]) -> bool {
    matches!(row.kind.as_str(), "directory" | "file")
        && (row.root_id == 0 && cfg!(windows)
            || roots
                .iter()
                .any(|r| r.root_id == row.root_id && !r.indexing && !r.offline))
}

impl Walk {
    fn at_boundary(&self, step: Step) -> bool {
        match step {
            Step::Next => self.reached_end,
            Step::Previous => self.reached_start,
        }
    }

    fn neighbor(&mut self, step: Step, current: usize, view: &Explorer) -> Option<Key> {
        let old_len = self.order.len();
        let next = self.adjacent(
            step,
            view.local_row(current)?,
            &view.rows[view.window_range()],
            &view.roots,
        );
        if self.order.len() > old_len {
            if old_len == 0 || step == Step::Previous {
                self.reached_start = view.query.offset == 0;
            }
            if old_len == 0 || step == Step::Next {
                self.reached_end = !view.more;
            }
        }
        next
    }

    fn adjacent(
        &mut self,
        step: Step,
        current: usize,
        rows: &[Entry],
        roots: &[Location],
    ) -> Option<Key> {
        let id = actions::key(rows.get(current)?);
        if self.order.is_empty() {
            self.order = rows
                .iter()
                .filter(|r| eligible(r, roots))
                .map(actions::key)
                .collect();
        }
        let here = self.order.iter().position(|k| *k == id)?;
        let prior = step == Step::Previous;
        let next = if prior {
            here.checked_sub(1)
        } else {
            here.checked_add(1)
        };
        if let Some(key) = next.and_then(|i| self.order.get(i)) {
            return Some(*key);
        }
        // A trip to the new location of the original first or last item
        // does not add neighbors past the original boundary.
        if self.at_boundary(step) {
            return None;
        }
        // Paging may have added rows since the first Tab. Do not visit an
        // earlier rename a second time just because it sorted to the end.
        let known: HashSet<_> = self.order.iter().copied().collect();
        let new = |r: &&Entry| eligible(r, roots) && !known.contains(&actions::key(r));
        let target = if prior {
            let mut prefix: Vec<_> = rows[..current]
                .iter()
                .filter(new)
                .map(actions::key)
                .collect();
            let id = *prefix.last()?;
            prefix.append(&mut self.order);
            self.order = prefix;
            id
        } else {
            self.order
                .extend(rows[current + 1..].iter().filter(new).map(actions::key));
            *self.order.get(here + 1)?
        };
        Some(target)
    }

    fn rekey_live(&mut self, previous: Key, name: &str, rows: &[Entry]) {
        if previous.0 != 0 {
            return;
        }
        if let Some(slot) = self.order.iter_mut().find(|k| **k == previous)
            && let Some(row) = rows.iter().find(|r| r.root_id == 0 && r.name == name)
        {
            *slot = actions::key(row);
        }
    }
}

impl Explorer {
    pub(super) fn step_name(&mut self, step: Step, w: &mut Window, cx: &mut Context<Self>) {
        if self.operation.is_some()
            || !self.edit.is_some_and(|e| e.action == EditAction::Rename)
            || !self.name.focus_handle(cx).is_focused(w)
            || self.name.read(cx).is_composing()
            || self
                .name_walk
                .as_ref()
                .is_some_and(|walk| walk.pending.is_some())
        {
            return;
        }
        // Usually prefetch already has the neighbor. At a page boundary
        // let the read finish before committing a name which may re-sort.
        if (match step {
            Step::Next => self.more,
            Step::Previous => self.query.offset > 0,
        }) && let Some(current) = self.selected
        {
            let mut walk = self.name_walk.take().unwrap_or_default();
            if walk.neighbor(step, current, self).is_none() && !walk.at_boundary(step) {
                let name = self.name.read(cx).value();
                match step {
                    Step::Next => self.append_page(cx),
                    Step::Previous => self.prepend_page(cx),
                }
                if self.appending {
                    walk.pending = Some(cx.observe_in(&cx.entity(), w, move |this, _, w, cx| {
                        if this.appending {
                            return;
                        }
                        let Some(walk) = &mut this.name_walk else {
                            return;
                        };
                        walk.pending = None;
                        if this.error.is_none()
                            && this.name.focus_handle(cx).is_focused(w)
                            && this.name.read(cx).value() == name
                            && !this.name.read(cx).is_composing()
                        {
                            this.save_and_step(Some(step), w, cx);
                        }
                    }));
                    self.name_walk = Some(walk);
                    return;
                }
            }
            self.name_walk = Some(walk);
        }
        self.save_and_step(Some(step), w, cx);
    }

    fn edit_next(&mut self, mut walk: Walk, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        walk.pending = None;
        self.edit = None;
        self.select_row(index, false, false);
        self.start_edit(EditAction::Rename, w, cx);
        if self.edit.is_some() {
            self.name_walk = Some(walk);
        }
    }

    pub(crate) fn advance_name(
        &mut self,
        step: Step,
        saved: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(edit) = self.edit else { return false };
        let Some(current) = self
            .selected
            .filter(|i| self.rows.get(*i).is_some_and(|r| edit.renaming(r)))
        else {
            return false;
        };
        let mut walk = self.name_walk.take().unwrap_or_default();
        let Some(target) = walk.neighbor(step, current, self) else {
            return false;
        };
        let previous = (edit.root, edit.target);
        if edit.root != 0 {
            walk.visited.insert(
                previous,
                saved
                    .clone()
                    .unwrap_or_else(|| self.rows[current].name.clone()),
            );
        }
        let changed = saved.is_some();
        let index = self
            .window_range()
            .find(|&i| actions::key(&self.rows[i]) == target);
        let mut name = walk.visited.get(&target).cloned();
        let position = if let Some(next) = index {
            let row = &self.rows[next];
            if !eligible(row, &self.roots)
                || name.as_ref().is_some_and(|expected| *expected != row.name)
            {
                return false;
            }
            if !changed {
                self.edit_next(walk, next, w, cx);
                return true;
            }
            name = Some(row.name.clone());
            self.rename_position(next)
        } else if Some(target.0) == self.query.root
            && !self.query.searching()
            && !self.query.browsing()
            && (self.query.offset > 0 || self.more)
        {
            // A previous rename might now sort at the opposite end of the
            // folder. Seek by stable identity, never by its previous rank.
            tabs::Position::indexed(target.0, target.1)
        } else {
            return false;
        };
        self.focus.focus(w, cx);
        self.load_at(false, position, cx);
        walk.pending = Some(cx.observe_in(&cx.entity(), w, move |this, _, w, cx| {
            if this.loading || this.pending_selection.is_some() {
                return;
            }
            let Some(mut walk) = this.name_walk.take() else {
                return;
            };
            if this.error.is_some()
                || !this.focus.is_focused(w)
                || !match (index, this.selected) {
                    (None, Some(i)) => {
                        this.rows.get(i).is_some_and(|r| actions::key(r) == target)
                            && this.actions.selected.len() == 1
                            && this.row_selected(i)
                    }
                    (Some(_), None) => true,
                    _ => false,
                }
                || this.edit.is_some()
                || this.operation.is_some()
                || this.preview_open()
                || this.settings.open
                || this.dashboard.open
                || this.storage.open
                || this.drives.open
            {
                return;
            }
            if let Some(saved) = &saved {
                walk.rekey_live(previous, saved, &this.rows);
            }
            if let Some(index) = this.rows.iter().position(|r| {
                actions::key(r) == target
                    && name.as_ref().is_none_or(|s| r.name == *s)
                    && eligible(r, &this.roots)
            }) {
                this.edit_next(walk, index, w, cx);
            } else {
                this.inform("The next item is no longer in this view", cx);
            }
        }));
        self.name_walk = Some(walk);
        true
    }

    pub(crate) fn stop_advancing(&mut self) -> bool {
        if self.edit.is_none()
            && self
                .name_walk
                .as_ref()
                .is_some_and(|walk| walk.pending.is_some())
        {
            self.name_walk = None;
            self.pending_selection = None;
            return true;
        }
        false
    }
}
