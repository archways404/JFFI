use super::{Direction, Step};
use crate::actions::{Explorer, Job, bulk::Rename};
use gpui::{AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Window, div};
use gpui_component::{
    Disableable, Sizable,
    menu::{ContextMenuExt, PopupMenuItem},
};
use gpui_kit_assets::IconName as Icon;

impl Explorer {
    fn replay_ready(&self) -> bool {
        self.operation.is_none()
            && self.pending_selection.is_none()
            && !self.transferring()
            && self.edit.is_none()
            && !self.renaming_many()
            && !self.preview_open()
    }

    pub(in crate::actions) fn replay(
        &mut self,
        direction: Direction,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.replay_ready() {
            return;
        }
        match self.actions.history.top(direction) {
            Some(Step::Moves(_) | Step::Items(_, _)) => {
                self.submit(Job::Replay(direction), vec![], cx)
            }
            Some(Step::Rename(plan)) => {
                self.run_rename(plan.clone(), Rename::Replay(direction), w, cx)
            }
            None => self.inform(
                if direction == Direction::Undo {
                    "Nothing to undo"
                } else {
                    "Nothing to redo"
                },
                cx,
            ),
        }
    }

    pub(crate) fn history_buttons(&self, cx: &Context<Self>) -> Option<gpui::Div> {
        if self.actions.history.is_empty() {
            return None;
        }
        use gpui::Styled;
        Some(div().flex().flex_shrink_0().children(
            [Direction::Undo, Direction::Redo].map(|direction| self.replay_button(direction, cx)),
        ))
    }

    fn replay_button(&self, direction: Direction, cx: &Context<Self>) -> AnyElement {
        let (id, icon, fallback) = match direction {
            Direction::Undo => ("file-undo", Icon::RotateCcw, "Undo (Ctrl+Z)"),
            Direction::Redo => ("file-redo", Icon::RotateCw, "Redo (Ctrl+Y)"),
        };
        let Some(step) = self
            .actions
            .history
            .top(direction)
            .filter(|_| self.replay_ready())
        else {
            return crate::view::tool(id, icon, fallback)
                .small()
                .disabled(true)
                .into_any_element();
        };
        let view = cx.weak_entity();
        let button = crate::view::tool(id, icon, step.label(direction))
            .small()
            .on_click(cx.listener(move |this, _, w, cx| this.replay(direction, w, cx)));
        div()
            .id(id)
            .child(button)
            .context_menu(move |menu, _, cx| {
                let Some(pane) = view.upgrade() else {
                    return menu;
                };
                let explorer = pane.read(cx);
                let Some(step) = explorer.actions.history.top(direction) else {
                    return menu;
                };
                let generation = explorer.generation;
                let run = view.clone();
                let forget = view.clone();
                menu.action_context(explorer.focus.clone())
                    .item(
                        PopupMenuItem::new(step.label(direction)).on_click(move |_, w, cx| {
                            let _ = run.update(cx, |this, cx| {
                                if generation == this.generation {
                                    this.replay(direction, w, cx);
                                }
                            });
                        }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new("Remove from history").on_click(move |_, _, cx| {
                            let _ = forget.update(cx, |this, cx| {
                                if generation == this.generation && this.replay_ready() {
                                    this.actions.history.forget(direction);
                                    this.error = None;
                                    this.inform("Removed from history · Files unchanged", cx);
                                }
                            });
                        }),
                    )
            })
            .into_any_element()
    }
}
