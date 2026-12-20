mod destinations;
use super::*;
use crate::view::tool;
pub(crate) use destinations::Destinations;
use gpui_component::{Selectable, input::Input};
use gpui_kit_assets::IconName as Icon;

pub const GUTTER: f32 = 8.;
pub(super) const SEARCH_HEIGHT: f32 = 34.;

fn bounded_ratio(ratio: f32, available: f32) -> f32 {
    let min = (312. / available).min(0.5);
    ratio.clamp(min, 1. - min)
}

struct Divider;

impl Explorer {
    fn available_width(&self, window: &Window) -> f32 {
        (self
            .settings
            .zoom
            .units(window.viewport_size().width.into())
            - self.console_insets.width()
            - view::SIDEBAR
            - GUTTER)
            .max(1.)
    }

    pub fn visible_ratio(&self, window: &Window) -> f32 {
        bounded_ratio(self.split_ratio, self.available_width(window))
    }

    pub fn resize_split(&mut self, ratio: f32, window: &Window, cx: &mut Context<Self>) {
        let next = bounded_ratio(ratio, self.available_width(window));
        if self.split_ratio != next {
            self.split_ratio = next;
            cx.notify();
        }
    }

    pub fn split_divider(&self, cx: &Context<Self>) -> Stateful<Div> {
        let p = self.palette();
        div()
            .id("pane-divider")
            .group("divider")
            .h_full()
            .w(ui(GUTTER))
            .flex_shrink_0()
            .flex()
            .justify_center()
            .cursor_col_resize()
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .tooltip(|w, cx| {
                gpui_component::tooltip::Tooltip::new(
                    "Resize panes (Ctrl+Alt+Left/Right) · Double-click to reset",
                )
                .build(w, cx)
            })
            .child(
                div()
                    .h_full()
                    .w(px(1.))
                    .bg(rgba((p.line << 8) | 0x55))
                    .group_hover("divider", move |s| s.bg(rgb(p.muted))),
            )
            .on_drag(Divider, |_, _, _, cx| cx.new(|_| EmptyView))
            .on_drag_move(cx.listener(|this, e: &DragMoveEvent<Divider>, w, cx| {
                let x = this.settings.zoom.units(e.event.position.x.into())
                    - this.console_insets.left
                    - view::SIDEBAR
                    - GUTTER / 2.;
                this.resize_split(x / this.available_width(w), w, cx);
            }))
            .on_click(cx.listener(|this, e: &ClickEvent, w, cx| {
                if e.click_count() == 2 {
                    this.resize_split(0.5, w, cx);
                }
            }))
    }

    pub fn in_split(&self) -> bool {
        self.secondary || self.split.is_some()
    }

    pub(super) fn pane_overlay(&self) -> bool {
        self.preview_open() || self.renaming_many()
    }

    fn shell_state(&self) -> (u64, bool, Option<view::Status>) {
        (self.generation, self.pane_overlay(), self.pane_status())
    }

    pub(super) fn overlay_peer(&self, cx: &App) -> Option<&Entity<Self>> {
        self.split
            .as_ref()
            .filter(|pane| pane.read(cx).pane_overlay())
    }

    pub fn toggle_split(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.secondary || self.edit.is_some() || self.preview_open() {
            return;
        }
        self.leave_settings(cx);
        if let Some(other) = &self.split {
            let pane = other.read(cx);
            if pane.transferring()
                || pane.renaming_many()
                || pane.operation.is_some()
                || pane.edit.is_some()
            {
                return self.inform("Finish editing or transferring before closing the pane", cx);
            }
            self.pane_listeners.clear();
            self.right_active = false;
            self.split = None;
            self.focus.focus(w, cx);
        } else if self.opening_split.take().is_some() {
            self.inform("Cancelled opening split view", cx);
        } else if self.layout.split_folders.is_empty() {
            self.create_split(None, true, w, cx);
        } else {
            self.open_destinations(w, cx);
        }
        cx.notify();
    }

    pub(crate) fn create_split(
        &mut self,
        saved: Option<tabs::session::RestoredPane>,
        focus_right: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.opening_split = None;
        let parent = cx.weak_entity();
        let seed = saved.is_none().then(|| self.duplicate_current_tab());
        let engine = self.engine.clone();
        let pane = cx.new(|cx| {
            let mut other = Explorer::new(engine, seed, true, w, cx);
            other.drives.copy_mounts(&self.drives);
            if let Some(saved) = saved {
                saved.install(&mut other);
            }
            other.parent_pane = Some(parent);
            other.inspector = false;
            other
        });
        let focus = pane.read(cx).focus.clone();

        self.pane_listeners
            .push(cx.on_focus_in(&focus, w, |this, _, cx| {
                this.right_active = true;
                cx.notify();
            }));
        self.pane_listeners
            .push(cx.on_focus_out(&focus, w, |this, _, w, cx| {
                // Window-wide pages and the console borrow keyboard focus.
                // Keep the selected pane as the target when they close.
                if this.section_open() || this.console_filter_focused(w, cx) {
                    return;
                }
                this.right_active = false;
                cx.notify();
            }));
        let mut last_state = pane.read(cx).shell_state();
        self.pane_listeners
            .push(cx.observe(&pane, move |_, other, cx| {
                let peer = other.read(cx);
                let state = peer.shell_state();
                if state != last_state {
                    last_state = state;
                    cx.notify();
                }
            }));
        self.split = Some(pane);
        self.right_active = focus_right;
        if focus_right && !self.section_open() {
            focus.focus(w, cx);
        } else {
            self.focus.focus(w, cx);
        }
    }

    pub fn in_active_pane(
        &mut self,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        if self.right_active
            && let Some(other) = self.split.clone()
        {
            other.update(cx, action);
        } else {
            action(self, cx);
        }
    }

    pub(super) fn pane_focused(&self, window: &Window, cx: &App) -> bool {
        // A newly focused editor only joins the rendered tree on the next frame.
        self.focus.contains_focused(window, cx)
            || self.edit.is_some() && self.name.focus_handle(cx).is_focused(window)
    }

    pub fn switch_focus(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = &self.split {
            let other = pane.read(cx);
            if other.edit.is_some() {
                return;
            }
            if other.pane_focused(w, cx) {
                self.focus.focus(w, cx);
            } else {
                other.focus.clone().focus(w, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn can_go_up(&self) -> bool {
        !self.query.trail.is_empty()
            || self
                .query
                .live
                .as_ref()
                .is_some_and(|p| p.parent().is_some())
            || self.query.filtered()
    }

    pub fn pane_search(&self, window: &Window, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let focused = self.search.focus_handle(cx).is_focused(window);
        div()
            .h(ui(SEARCH_HEIGHT))
            .flex_1()
            .min_w_0()
            .rounded_md()
            .border_1()
            .border_color(if focused {
                rgba((p.accent << 8) | 0xb5)
            } else if self.in_split()
                && (if self.secondary {
                    self.pane_focused(window, cx)
                } else {
                    !self.right_active
                })
            {
                rgba((p.accent << 8) | 0x85)
            } else {
                rgba((p.line << 8) | 0x38)
            })
            .bg(rgba((p.panel << 8) | 0x72))
            .flex()
            .items_center()
            .pl(ui(6.))
            .pr_1()
            .child(self.search_scope(cx))
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(1.))
                    .h(ui(15.))
                    .mx(ui(2.))
                    .bg(rgba((p.line << 8) | 0x40)),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .capture_key_down(cx.listener(|this, event: &KeyDownEvent, w, cx| {
                        let key = &event.keystroke;
                        if !matches!(key.key.as_str(), "down" | "enter")
                            || key.modifiers.modified()
                            || key.is_ime_in_progress()
                            || this.search.read(cx).is_composing()
                            || !this.search.focus_handle(cx).is_focused(w)
                        {
                            return;
                        }
                        // Hand focus to the list without opening a file. If
                        // the debounce is still running, select on arrival.
                        cx.stop_propagation();
                        if event.is_held {
                            return;
                        }
                        if this.loading {
                            this.restoring = Some(tabs::Position::first_result());
                        } else if !this.rows.is_empty() {
                            this.select_row(0, false, false);
                            this.smooth.cancel_files();
                            this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                        } else {
                            return;
                        }
                        this.focus.focus(w, cx);
                        cx.notify();
                    }))
                    .child(Input::new(&self.search).appearance(false).cleanable(true)),
            )
            .when(self.query.filtered(), |s| {
                let pinned = self
                    .layout
                    .pinned_search(&self.query, &self.roots)
                    .is_some();
                let (glyph, tip) = if pinned {
                    (Icon::BookmarkCheck, "Unpin search (Ctrl+Shift+S)")
                } else {
                    (Icon::BookmarkPlus, "Pin search (Ctrl+Shift+S)")
                };
                s.child(
                    tool("pin-search", glyph, tip)
                        .selected(pinned)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_search_pin(cx))),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::bounded_ratio;
    #[test]
    fn divider_keeps_both_panes_usable() {
        assert_eq!(bounded_ratio(0.2, 600.), 0.5);
        assert_eq!(bounded_ratio(0.65, 1200.), 0.65);
        assert_eq!(bounded_ratio(-1., 1000.), 0.312);
        assert_eq!(bounded_ratio(2., 1000.), 1. - 0.312);
    }
}
