use super::*;
use std::time::Instant;

pub(super) struct TabPreview {
    target: TabTarget,
    name: SharedString,
    glyph: Icon,
    palette: view::Palette,
    width: Pixels,
}

impl Render for TabPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let label = div()
            .flex()
            .items_center()
            .gap_2()
            .h(crate::ui(30.))
            .w(self.width)
            .px_2()
            .rounded_md()
            .border_1()
            .border_color(rgba((p.line << 8) | 0x80))
            .bg(Theme::global(cx).popover)
            .shadow_sm()
            .text_size(crate::ui(13.))
            .text_color(rgb(p.text))
            .child(icon(self.glyph, p.muted))
            .child(div().flex_1().truncate().child(self.name.clone()));
        // Leave the insertion line visible above the floating tab.
        div().pt(crate::ui(26.)).child(label)
    }
}

// Item bounds are before horizontal scrolling. Resolve a gap between tabs, then
// compensate for the source slot disappearing on the way to that gap.
fn insertion(
    source: usize,
    count: usize,
    pointer_x: Pixels,
    offset: Pixels,
    item: impl Fn(usize) -> Option<Bounds<Pixels>>,
) -> Option<(usize, Pixels)> {
    if source >= count {
        return None;
    }
    let x = pointer_x - offset;
    let mut lo = 0;
    let mut hi = count;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let center = item(mid)?.center().x;
        if x < center || (x == center && mid < source) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let to = lo - usize::from(lo > source);
    if to == source {
        return None;
    }
    let marker = if lo == 0 {
        item(0)?.left()
    } else if lo == count {
        item(count - 1)?.right()
    } else {
        (item(lo - 1)?.right() + item(lo)?.left()) / 2.
    };
    Some((to, marker + offset))
}

fn destination(
    strip: &ScrollHandle,
    source: usize,
    pointer: Point<Pixels>,
) -> Option<(usize, Pixels)> {
    if !strip.bounds().contains(&pointer) {
        return None;
    }
    insertion(
        source,
        strip.children_count(),
        pointer.x,
        strip.offset().x,
        |i| strip.bounds_for_item(i),
    )
}

fn edge_speed(bounds: Bounds<Pixels>, pointer: Point<Pixels>) -> Pixels {
    if !bounds.contains(&pointer) {
        return px(0.);
    }
    let edge = px(28.).min(bounds.size.width / 2.);
    let left = (edge - (pointer.x - bounds.left())).max(px(0.));
    let right = (edge - (bounds.right() - pointer.x)).max(px(0.));
    (left - right) * 22.
}

impl Explorer {
    pub(super) fn dragging_tab(&self, cx: &App) -> Option<usize> {
        if !cx.has_active_drag() || self.tabs_locked() {
            return None;
        }
        let preview = self.tabs.drag.borrow().as_ref()?.upgrade()?;
        let target = preview.read(cx).target;
        (target.revision == self.tabs.revision).then_some(target.index)
    }

    pub(super) fn tab_drag_source(
        &self,
        tab: Stateful<Div>,
        target: TabTarget,
        name: SharedString,
        glyph: Icon,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let pane = cx.weak_entity();
        let palette = self.palette();
        let strip = self.tabs.strip.clone();
        tab.on_drag(target, move |_, _, w, cx| {
            let preview = cx.new(|_| TabPreview {
                target,
                name: name.clone(),
                glyph,
                palette,
                width: strip
                    .bounds_for_item(target.index)
                    .map_or(crate::ui(TAB_MAX) * w.rem_size(), |b| b.size.width),
            });
            if let Some(pane) = pane.upgrade() {
                let explorer = pane.read(cx);
                if !explorer.tabs_locked() && explorer.tabs.accepts(target, pane.entity_id()) {
                    explorer.smooth.reset("tabs");
                    explorer.tabs.drag.replace(Some(preview.downgrade()));
                    explorer.focus.clone().focus(w, cx);
                }
            }
            preview
        })
    }

    pub(super) fn tab_drop_target(
        &self,
        strip: Stateful<Div>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        strip
            .on_drag_move(cx.listener(|this, e: &DragMoveEvent<TabTarget>, w, cx| {
                let source = *e.drag(cx);
                if source.pane != cx.entity_id() {
                    return;
                }
                let cursor = if !this.tabs_locked()
                    && this.tabs.accepts(source, cx.entity_id())
                    && e.bounds.contains(&e.event.position)
                {
                    CursorStyle::ClosedHand
                } else {
                    CursorStyle::OperationNotAllowed
                };
                if cx.active_drag_cursor_style() != Some(cursor) {
                    cx.set_active_drag_cursor_style(cursor, w);
                }
            }))
            .on_drop(cx.listener(|this, source: &TabTarget, w, cx| {
                if !this.tabs_locked()
                    && this.tabs.accepts(*source, cx.entity_id())
                    && let Some((to, _)) =
                        destination(&this.tabs.strip, source.index, w.mouse_position())
                    && this.tabs.reorder(source.index, to)
                {
                    cx.notify();
                }
            }))
    }

    // Keep the marker out of the tracked children so it cannot change tab
    // widths, scroll bounds or the indices used by scroll_to_item.
    pub(super) fn tab_marker(&self, source: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let pane = cx.weak_entity();
        let strip = self.tabs.strip.clone();
        let color = self.palette().accent;
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let pointer = window.mouse_position();
                let bounds = strip.bounds();
                if let Some((_, x)) = destination(&strip, source, pointer) {
                    let x = (x - px(1.)).max(bounds.left()).min(bounds.right() - px(2.));
                    let bar = Bounds::new(
                        point(x, bounds.top() + px(3.)),
                        size(px(2.), bounds.size.height - px(6.)),
                    );
                    window.paint_quad(fill(bar, rgb(color)));
                }
                // Continue scrolling under a stationary pointer. Stop on exit,
                // cancellation, or reaching the end of the strip.
                let speed = edge_speed(bounds, pointer);
                let offset = strip.offset().x;
                if (speed > px(0.) && offset < px(0.))
                    || (speed < px(0.) && offset > -strip.max_offset().x)
                {
                    let now = Instant::now();
                    window.on_next_frame(move |w, cx| {
                        let _ = pane.update(cx, |this, cx| {
                            if this.dragging_tab(cx) == Some(source) {
                                let speed = edge_speed(strip.bounds(), w.mouse_position());
                                let dt = now.elapsed().as_secs_f32().min(0.04);
                                this.smooth.scroll(
                                    ("tabs", Axis::Horizontal),
                                    &strip,
                                    speed * dt,
                                    true,
                                    w,
                                    cx,
                                );
                            }
                        });
                    });
                }
            },
        )
        .absolute()
        .size_full()
    }
}

#[cfg(test)]
mod tests {
    use super::{edge_speed, insertion};
    use gpui::{Bounds, Pixels, point, px, size};

    fn tab(i: usize) -> Option<Bounds<Pixels>> {
        Some(Bounds::new(
            point(px(100. + i as f32 * 120.), px(40.)),
            size(px(116.), px(30.)),
        ))
    }

    #[test]
    fn pointer_halves_and_gaps_agree_with_the_insertion_marker() {
        let at = |from, x| insertion(from, 4, px(x), px(0.), tab);
        assert_eq!(at(3, 100.), Some((0, px(100.))));
        assert_eq!(at(3, 158.), Some((0, px(100.))));
        assert_eq!(at(3, 159.), Some((1, px(218.))));
        assert_eq!(at(3, 218.), Some((1, px(218.))));
        assert_eq!(at(3, 277.), Some((1, px(218.))));
        assert_eq!(at(0, 278.), Some((1, px(338.))));
        assert_eq!(at(0, 518.), Some((3, px(576.))));
        assert_eq!(at(0, 610.), Some((3, px(576.))));
        // Either gap adjacent to the source already represents its position.
        assert_eq!(at(1, 218.), None);
        assert_eq!(at(1, 338.), None);
        assert_eq!(at(1, 278.), None);
        assert_eq!(at(4, 278.), None);
        assert_eq!(insertion(0, 4, px(100.), px(0.), |_| None), None);
    }

    #[test]
    fn scrolled_strip_resolves_both_the_destination_and_visible_marker() {
        let at = |from, x| insertion(from, 5, px(x), px(-240.), tab);
        assert_eq!(at(4, 101.), Some((2, px(98.))));
        assert_eq!(at(0, 159.), Some((2, px(218.))));
        assert_eq!(at(1, 295.), Some((3, px(338.))));
        assert_eq!(at(2, 158.), None);
    }

    #[test]
    fn edge_scroll_is_directional_and_stops_outside_the_strip() {
        let bounds = Bounds::new(point(px(100.), px(50.)), size(px(360.), px(30.)));
        let speed = |x, y| edge_speed(bounds, point(px(x), px(y)));
        assert!(speed(101., 60.) > speed(110., 60.));
        assert!(speed(110., 60.) > px(0.));
        assert!(speed(450., 60.) < px(0.));
        assert_eq!(speed(101., 60.), -speed(459., 60.));
        assert_eq!(speed(99., 60.), px(0.));
        assert_eq!(speed(461., 60.), px(0.));
        assert_eq!(speed(200., 60.), px(0.));
        assert_eq!(speed(455., 81.), px(0.));
    }
}
