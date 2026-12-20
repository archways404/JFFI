mod matches;

use super::*;
use gpui_component::input::{Input, InputEvent, InputHitArea, InputState};
use matches::{Matches, QUERY_LIMIT, initial_query};

pub(super) const SHORTCUT: &str = if cfg!(target_os = "macos") {
    "Find in preview (Cmd+F)"
} else {
    "Find in preview (Ctrl+F)"
};

pub(super) struct Find {
    pub(super) field: Entity<InputState>,
    matches: Matches,
    anchor: usize,
    _changes: Subscription,
}

enum Command {
    Query,
    ToggleCase,
    Step { previous: bool },
}

// Keep the viewport still for nearby hits. When jumping to another screen,
// leave enough context to read the match, including across a soft wrap.
fn match_scroll(row: usize, line: f64, height: f64, top: f64) -> Option<f64> {
    let y = row as f64 * line;
    if line <= 0. || height <= line || (y >= top && y + line <= top + height) {
        return None;
    }
    Some((y - (height - line) / 2.).max(0.))
}

impl Explorer {
    pub(super) fn begin_preview_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.preview.dialog else {
            return;
        };
        let (Some(text), Some(Ok(Content::Text(value, _)))) = (&dialog.text, &dialog.result) else {
            return;
        };
        let selected = text.read(cx).selected_range();
        let seed = initial_query(value, selected.clone());
        let find = dialog.find.get_or_insert_with(|| {
            let area = text.read(cx);
            let anchor = match area
                .hit_test(area.input_bounds().origin)
                .map(|hit| hit.area)
            {
                Some(InputHitArea::Text { offset, .. }) => offset,
                _ => 0,
            };
            let field = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Find in preview")
                    .validate(|value, _| value.len() <= QUERY_LIMIT)
            });
            let changes = cx.subscribe_in(&field, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.update_preview_find(Command::Query, window, cx);
                }
            });
            Find {
                field,
                matches: Matches::new(value.clone()),
                anchor,
                _changes: changes,
            }
        });
        // A new manual selection seeds Find. Reinvoking it on a search result
        // keeps the user's spelling and the current occurrence.
        let use_seed = !seed.is_empty() && find.matches.current().as_ref() != Some(&selected);
        // Keep the content selection visible while typing or tabbing through
        // the tools, without moving the caret out of the query.
        text.update(cx, |text, cx| {
            text.set_selection_focus(Some(dialog.focus.clone()), cx)
        });
        find.field.update(cx, |input, cx| {
            if use_seed {
                input.set_value(seed.to_owned(), window, cx);
            }
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        if use_seed {
            find.anchor = selected.start;
            self.update_preview_find(Command::Query, window, cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn step_preview_find(
        &mut self,
        previous: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update_preview_find(Command::Step { previous }, window, cx);
    }

    fn update_preview_find(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = &mut self.preview.dialog else {
            return;
        };
        let (Some(find), Some(text)) = (&mut dialog.find, &dialog.text) else {
            return;
        };
        let prior = find.matches.current();
        match command {
            Command::Query | Command::ToggleCase => {
                let mut match_case = find.matches.match_case();
                if matches!(command, Command::ToggleCase) {
                    match_case = !match_case;
                    if let Some(hit) = &prior {
                        find.anchor = hit.start;
                    }
                }
                let query = find.field.read(cx).value();
                find.matches.search(&query, match_case, find.anchor);
            }
            Command::Step { previous } => find.matches.step(previous),
        }
        if let Some(range) = find.matches.current() {
            text.update(cx, |area, cx| {
                let scroll = area.line_height().and_then(|line| {
                    match_scroll(
                        area.display_map().offset_to_display_row(range.start, false),
                        f64::from(f32::from(line)),
                        f64::from(f32::from(area.input_bounds().size.height)),
                        -area.scroll_y_f64(),
                    )
                });
                area.set_selected_range(range, cx);
                if let Some(top) = scroll {
                    // The textarea clamps this to its current content height at layout.
                    area.set_scroll_y_f64(-top, cx);
                }
            });
        } else if prior == Some(text.read(cx).selected_range()) {
            text.update(cx, |area, cx| area.unselect(window, cx));
        }
        if !matches!(command, Command::Query) {
            find.field.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn preview_find_bar(
        &self,
        find: &Find,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (current, total) = find.matches.position();
        let searching = find.field.read(cx).text().len() > 0;
        div()
            .id("preview-find-bar")
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap_1()
            .px_2()
            .pt_2()
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&find.field)
                        .small()
                        .cleanable(true)
                        .role(Role::SearchInput)
                        .aria_label("Find in preview"),
                ),
            )
            .when(searching, |s| {
                let (status, description) = if total == 0 {
                    ("No matches".to_owned(), "No matches".to_owned())
                } else {
                    (
                        format!("{current}/{total}"),
                        format!("Match {current} of {total}"),
                    )
                };
                s.child(
                    div()
                        .id("preview-find-count")
                        .role(Role::Status)
                        .aria_label(description)
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .flex_shrink_0()
                        .mx_1()
                        .child(status),
                )
            })
            .child(
                tool("preview-find-case", Icon::CaseSensitive, "Match case")
                    .small()
                    .selected(find.matches.match_case())
                    .toggled(find.matches.match_case())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.update_preview_find(Command::ToggleCase, window, cx)
                    })),
            )
            .child(
                tool(
                    "preview-find-previous",
                    Icon::ChevronUp,
                    "Previous match (Shift+Enter)",
                )
                .small()
                .disabled(total == 0)
                .on_click(
                    cx.listener(|this, _, window, cx| this.step_preview_find(true, window, cx)),
                ),
            )
            .child(
                tool("preview-find-next", Icon::ChevronDown, "Next match (Enter)")
                    .small()
                    .disabled(total == 0)
                    .on_click(
                        cx.listener(|this, _, window, cx| {
                            this.step_preview_find(false, window, cx)
                        }),
                    ),
            )
            .child(
                tool("preview-find-close", Icon::X, "Close Find (Esc)")
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| this.dismiss_preview(window, cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::match_scroll;

    #[test]
    fn visible_hits_leave_the_viewport_still_and_distant_hits_get_context() {
        assert_eq!(match_scroll(20, 20., 200., 400.), None);
        assert_eq!(match_scroll(29, 20., 200., 400.), None);
        assert_eq!(match_scroll(30, 20., 200., 400.), Some(510.));
        assert_eq!(match_scroll(19, 20., 200., 400.), Some(290.));
        assert_eq!(match_scroll(0, 20., 200., 400.), Some(0.));
        assert_eq!(match_scroll(1, 20., 0., 0.), None);
    }
}
