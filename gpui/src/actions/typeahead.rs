//! Type to select in the current folder. Search results retain their
//! displayed order and are never interpreted as an indexed directory.
use super::{Entry, Explorer, FolderSelection};
use gpui::{Context, KeyDownEvent, ScrollStrategy, Task, Window};
use std::time::Duration;

#[derive(Default)]
pub(super) struct TypeAhead {
    prefix: String,
    label: String,
    missed: bool,
    expiry: Option<Task<()>>,
    lookup: Option<Task<()>>,
}

impl TypeAhead {
    // Typing the same initial repeatedly cycles matches. After a second,
    // different character, repeated letters are part of the name.
    fn push(&mut self, text: &str) -> bool {
        let typed = text.to_lowercase();
        let extend = !self.prefix.is_empty() && self.prefix != typed;
        if !extend {
            self.prefix.clear();
        }
        if self.prefix.len() + typed.len() <= 1024 {
            self.prefix.push_str(&typed);
        }
        extend
    }
}

fn matches(name: &str, prefix: &str) -> bool {
    if prefix.is_ascii()
        && let Some(part) = name.get(..prefix.len())
        && part.is_ascii()
    {
        return part.eq_ignore_ascii_case(prefix);
    }
    let mut name = name.chars().flat_map(char::to_lowercase);
    prefix.chars().all(|c| name.next() == Some(c))
}

fn loaded(rows: &[Entry], prefix: &str, first: usize, wrap: bool) -> Option<usize> {
    let first = first.min(rows.len());
    (first..rows.len())
        .chain(0..if wrap { first } else { 0 })
        .find(|&i| matches(&rows[i].name, prefix))
}

impl Explorer {
    pub(crate) fn typing_status(&self) -> Option<&str> {
        let label = &self.actions.typeahead.label;
        (!label.is_empty()).then_some(label)
    }

    pub(crate) fn cancel_typeahead(&mut self) {
        self.actions.typeahead = Default::default();
        if matches!(self.pending_selection, Some(FolderSelection::Prefix { .. })) {
            self.pending_selection = None;
        }
    }

    pub(crate) fn clear_before_jump(&mut self, prefix: bool) {
        let typing = prefix.then(|| std::mem::take(&mut self.actions.typeahead));
        self.clear_selection();
        if let Some(typing) = typing {
            self.actions.typeahead = typing;
        }
    }

    pub(crate) fn no_prefix_match(&mut self, cx: &mut Context<Self>) {
        let typing = &mut self.actions.typeahead;
        if typing.prefix.is_empty() {
            return;
        }
        typing.missed = true;
        typing.label = if self.query.searching() && self.more {
            format!("No loaded match for “{}”", typing.prefix)
        } else {
            format!("No match for “{}”", typing.prefix)
        };
        self.expire_typeahead(cx);
    }

    fn expire_typeahead(&mut self, cx: &mut Context<Self>) {
        self.actions.typeahead.expiry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1000))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.actions.typeahead = Default::default();
                cx.notify();
            });
        }));
    }

    pub(crate) fn typeahead_key(
        &mut self,
        event: &KeyDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let pending = matches!(self.pending_selection, Some(FolderSelection::Prefix { .. }));
        if (!pending && self.typing_status().is_none()) || !self.focus.is_focused(window) {
            return false;
        }
        let key = &event.keystroke;
        let modified = key.modifiers.control || key.modifiers.platform || key.modifiers.alt;
        if !modified && key.key == "backspace" {
            self.pending_selection = None;
            self.type_to_select(None, cx);
            cx.notify();
            return true;
        }
        // Never open, edit or trash the preceding selection while a
        // different name is being resolved or the last lookup missed.
        if (pending || self.actions.typeahead.missed)
            && matches!(key.key.as_str(), "enter" | "space" | "delete" | "f2")
        {
            return true;
        }
        if !modified && key.key.chars().count() == 1 {
            return event.is_held;
        }
        self.cancel_typeahead();
        cx.notify();
        key.key == "escape"
    }

    pub(super) fn type_to_select(&mut self, text: Option<&str>, cx: &mut Context<Self>) {
        let current = self.selected.filter(|i| *i < self.rows.len());
        let span = self.window_range();
        let local_cursor = current.and_then(|i| self.local_row(i));
        let typing = &mut self.actions.typeahead;
        typing.lookup = None;
        let extend = if let Some(text) = text {
            typing.push(text)
        } else {
            typing.prefix.pop();
            if typing.prefix.is_empty() {
                self.cancel_typeahead();
                return;
            }
            true
        };
        typing.missed = false;
        typing.label = format!("Select “{}”", typing.prefix);
        let first = local_cursor.map_or(0, |i| if extend { i } else { i + 1 });
        let paged = !self.query.searching()
            && !self.query.browsing()
            && (self.more || self.query.offset > 0);
        // Only wrap locally when the whole listing is available. If a
        // previous page is missing, the first match might be there.
        let local =
            if paged && local_cursor.is_none() && (self.query.offset > 0 || current.is_some()) {
                None
            } else {
                loaded(&self.rows[span.clone()], &typing.prefix, first, !paged)
                    .map(|i| span.start + i)
            };
        if let Some(i) = local {
            self.select_row(i, false, false);
            self.smooth.cancel_files();
            self.scroll_to_row(i, ScrollStrategy::Nearest);
        } else if paged {
            let request = FolderSelection::Prefix {
                text: typing.prefix.clone(),
                after: current.map(|i| self.rows[i].id),
            };
            self.pending_selection = Some(request.clone());
            // Coalesce a burst of keystrokes without delaying nearby hits.
            typing.lookup = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(55))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.pending_selection.as_ref() == Some(&request) {
                        this.locate_selection(request, cx);
                    }
                });
            }));
        } else {
            return self.no_prefix_match(cx);
        }
        self.expire_typeahead(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{TypeAhead, loaded, matches};

    #[test]
    fn repeat_cycles_a_single_initial_but_doubled_letters_still_work() {
        let mut typing = TypeAhead::default();
        assert!(!typing.push("b"));
        assert!(!typing.push("B"));
        assert!(typing.push("o"));
        assert!(typing.push("o"));
        assert!(typing.push("k"));
        assert_eq!(typing.prefix, "book");
    }

    #[test]
    fn prefix_checks_are_literal_and_keep_non_ascii_characters() {
        assert!(matches("Åre 2026", "år"));
        assert!(matches("Frame 12", "frame"));
        assert!(matches("100% of", "100%"));
        assert!(!matches("f-1", "f_"));
        assert!(!matches("a", "ax"));
        assert!(!matches("crane", "ran"));
    }

    #[test]
    fn wrapping_waits_for_the_missing_pages() {
        let rows: Vec<_> = ["Book", "Boat", "Train"]
            .into_iter()
            .enumerate()
            .map(|(i, name)| {
                serde_json::from_value(serde_json::json!({
                    "rootId": 1, "id": i+1, "name": name, "category":"other", "kind":"file"
                }))
                .unwrap()
            })
            .collect();
        assert_eq!(loaded(&rows, "b", 1, false), Some(1));
        assert_eq!(loaded(&rows, "b", 2, false), None);
        assert_eq!(loaded(&rows, "b", 3, true), Some(0));
        assert_eq!(loaded(&rows, "boa", 2, true), Some(1));
    }
}
