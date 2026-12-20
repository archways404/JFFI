//! Hold only the unfulfilled copies while the user chooses which ones to keep.
use super::*;
use gpui_component::Disableable;
use std::collections::HashSet;

pub(super) struct Conflicts {
    request: Request,
    skipped: HashSet<usize>,
    expanded: bool,
    scroll: UniformListScrollHandle,
}

pub(in crate::actions) fn retain_selected<T>(
    items: &mut Vec<T>,
    mut index: usize,
    skipped: &HashSet<usize>,
) {
    items.retain(|_| {
        let include = !skipped.contains(&index);
        index += 1;
        include
    });
}

impl Conflicts {
    pub(super) fn new(request: Request) -> Self {
        Self {
            request,
            expanded: false,
            skipped: Default::default(),
            scroll: Default::default(),
        }
    }

    fn name(&self, index: usize) -> &str {
        match &self.request {
            Request::Indexed(_, items) => items.get(index).and_then(|i| i.conflict_name.as_deref()),
            #[cfg(windows)]
            Request::Live(t) => t.paths.get(index).and_then(|p| p.file_name()?.to_str()),
            #[cfg(windows)]
            Request::Import(_, items) => items.conflict_name(index),
        }
        .unwrap_or("Existing item")
    }

    fn toggle(&mut self, i: usize) {
        if i < self.request.summary().1 && !self.skipped.remove(&i) {
            self.skipped.insert(i);
        }
    }

    pub(super) fn any_skipped(&self) -> bool {
        !self.skipped.is_empty()
    }

    pub(super) fn into_retry(mut self) -> Option<Request> {
        if self.any_skipped() {
            match &mut self.request {
                Request::Indexed(_, items) => retain_selected(items, 0, &self.skipped),
                #[cfg(windows)]
                Request::Live(t) => t.retain_conflicts(&self.skipped),
                #[cfg(windows)]
                Request::Import(_, items) => items.retain_conflicts(&self.skipped),
            }
        }
        (self.request.summary().1 > 0).then_some(self.request)
    }
}

impl Explorer {
    fn change_conflict(&mut self, id: usize, index: Option<usize>, cx: &mut Context<Self>) {
        if let Some(active) = &mut self.actions.queue.active
            && id == active.id
            && let Some(choice) = &mut active.conflicts
        {
            if let Some(i) = index {
                choice.toggle(i);
            } else {
                choice.expanded = !choice.expanded;
            }
            cx.notify();
        }
    }

    pub(super) fn conflict_panel(
        &self,
        active: &Active,
        choice: &Conflicts,
        cx: &Context<Self>,
    ) -> Div {
        let id = active.id;
        let count = choice.request.summary().1;
        let keep = count - choice.skipped.len();
        let label = if count == 1 {
            format!("{} already exists", choice.name(0))
        } else {
            format!("{count} names in use")
        };
        let full = format!(
            "{label} in {}. Existing files will be preserved.",
            active.destination
        );
        let dest = short_destination(&active.destination);
        let header = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap_1()
            .h(crate::ui(28.))
            .when(count > 1, |s| {
                s.child(
                    tool(
                        "show-conflicts",
                        if choice.expanded {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        },
                        "Choose which copies to keep",
                    )
                    .small()
                    .aria_expanded(choice.expanded)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.change_conflict(id, None, cx)),
                    ),
                )
            })
            .child(
                div()
                    .id("conflict-status")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_ellipsis_middle()
                    .child(format!("{label} · {dest}"))
                    .tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx))
                    .when(count > 1, |s| {
                        s.cursor_pointer().on_click(
                            cx.listener(move |this, _, _, cx| this.change_conflict(id, None, cx)),
                        )
                    }),
            )
            .child(
                Button::new(("skip-copies", id))
                    .ghost()
                    .small()
                    .label(if count == 1 { "Skip" } else { "Skip all" })
                    .tooltip("Leave existing items unchanged and continue the queue")
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.choose_conflicts(id, false, cx)),
                    ),
            )
            .child(
                Button::new(("keep-copies", id))
                    .small()
                    .label(if keep == count {
                        "Keep both".to_owned()
                    } else {
                        format!("Keep {keep}")
                    })
                    .disabled(keep == 0)
                    .tooltip("Give the selected copies unused names and preserve the originals")
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.choose_conflicts(id, true, cx)),
                    ),
            );
        if !choice.expanded {
            return header;
        }
        let p = self.palette();
        let view = cx.entity();
        let rows =
            uniform_list(("copy-conflicts", id), count, move |range, _, cx| {
                let Some(active) = view
                    .read(cx)
                    .actions
                    .queue
                    .active
                    .as_ref()
                    .filter(|a| a.id == id)
                else {
                    return vec![];
                };
                let Some(choice) = &active.conflicts else {
                    return vec![];
                };
                range
                    .map(|i| {
                        let name = choice.name(i).to_owned();
                        let selected = !choice.skipped.contains(&i);
                        let label = format!("Keep a copy of {name}");
                        let view = view.clone();
                        let name_view = view.clone();
                        div()
                            .flex()
                            .items_center()
                            .w_full()
                            .h(crate::ui(28.))
                            .gap_1()
                            .pr_2()
                            .min_w_0()
                            .child(
                                Button::new(("copy-choice", i))
                                    .ghost()
                                    .small()
                                    .icon(gpui_component::Icon::default().path(
                                        if selected { Icon::Check } else { Icon::Minus }.path(),
                                    ))
                                    .accessibility_label(label)
                                    .toggled(selected)
                                    .on_click(move |_, _, cx| {
                                        view.update(cx, |this, cx| {
                                            this.change_conflict(id, Some(i), cx)
                                        })
                                    }),
                            )
                            .child(
                                div()
                                    .id(("copy-name", i))
                                    .cursor_pointer()
                                    .on_click(move |_, _, cx| {
                                        name_view.update(cx, |this, cx| {
                                            this.change_conflict(id, Some(i), cx)
                                        })
                                    })
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_ellipsis_middle()
                                    .text_color(rgb(if selected { p.text } else { p.muted }))
                                    .child(name.clone())
                                    .tooltip(move |w, cx| Tooltip::new(name.clone()).build(w, cx)),
                            )
                            .child(div().text_xs().text_color(rgb(p.muted)).child(if selected {
                                "Keep both"
                            } else {
                                "Skip"
                            }))
                    })
                    .collect::<Vec<_>>()
            })
            .track_scroll(&choice.scroll);
        let rows = self.smooth.bind(
            "copy-conflicts",
            Axis::Vertical,
            rows,
            choice.scroll.0.borrow().base_handle.clone(),
            cx,
        );
        div().flex().flex_col().min_w_0().child(header).child(
            div()
                .h(crate::ui(28. * count.min(4) as f32))
                .child(rows.h_full()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Conflicts, Job, Request, Source};

    #[test]
    fn individual_choices_retain_only_selected_items_in_source_order() {
        let mut choices = Conflicts::new(Request::Indexed(
            Job::KeepBoth((1, 0)),
            (1..=4).map(|id| Source::new((1, id), &[])).collect(),
        ));
        for index in [0, 2, 1, 1, 4] {
            choices.toggle(index);
        }
        let Some(Request::Indexed(_, retry)) = choices.into_retry() else {
            panic!("no retry")
        };
        assert_eq!(
            retry.iter().map(Source::key).collect::<Vec<_>>(),
            [(1, 2), (1, 4)]
        );
    }
}
