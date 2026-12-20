//! Keep recovery actions next to an empty listing. The original query stays
//! in the search bar when widening the scope.
use super::*;
use crate::engine::SearchScope;
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
};

fn wider_scope(query: &Query, indexed: bool) -> Option<SearchScope> {
    if !indexed || query.global_scope() || !query.filtered() {
        None
    } else if query.live.is_none() && !query.searching() {
        Some(SearchScope::Folder)
    } else {
        Some(SearchScope::All)
    }
}

fn action(id: &'static str, glyph: Icon, label: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .icon(gpui_component::Icon::default().path(glyph.path()))
        .label(label)
}

impl Explorer {
    /// These are layout hints, never file rows. In particular there are no
    /// IDs, actions, thumbnails or stale names from the previous directory.
    pub(crate) fn vacant_row(&self, index: usize) -> Div {
        let color = rgba((self.palette().text << 8) | 0x10);
        let mut line = row()
            .w_full()
            .h(px(self.file_row_height()))
            .flex_shrink_0()
            .gap(ui(columns::GAP))
            .px(ui(columns::INSET));
        for col in self.visible_columns() {
            let name = col == Column::Name;
            let span = if name {
                [0.46, 0.62, 0.35, 0.53][index % 4]
            } else {
                0.48
            };
            let cell = row()
                .px_2()
                .overflow_hidden()
                .when(name, |s| {
                    s.flex_1()
                        .min_w_0()
                        .gap_2()
                        .child(div().size(ui(16.)).rounded_sm().bg(color))
                })
                .when(!name, |s| s.w(ui(self.grid.width(col))).flex_shrink_0())
                .when(col == Column::Size, |s| s.justify_end())
                .child(div().h(ui(6.)).w(relative(span)).rounded_sm().bg(color));
            line = line.child(cell);
        }
        line
    }

    pub(crate) fn vacant_tile(&self) -> Div {
        div()
            .size_full()
            .rounded_lg()
            .bg(rgba((self.palette().text << 8) | 0x09))
    }

    fn waiting_surface(&self) -> Div {
        let surface = div().flex_1().min_h_0().flex().flex_col().overflow_hidden();
        if self.listing_delay.is_some() {
            return surface;
        }
        let title = if self.query.searching() {
            "Searching files"
        } else {
            "Opening folder"
        };
        let surface = surface.child(
            div()
                .id("reading-items")
                .role(Role::Status)
                .aria_label(title),
        );
        if !self.gallery {
            return surface.children((0..8).map(|i| self.vacant_row(i)));
        }
        let columns = self.listing_columns().max(1);
        surface.children((0..2).map(|_| {
            row()
                .w_full()
                .h(px(self.listing_height()))
                .flex_shrink_0()
                .px(px(8.))
                .children((0..columns).map(|_| {
                    div()
                        .w(relative(1. / columns as f32))
                        .h_full()
                        .p(px(4.))
                        .child(self.vacant_tile())
                }))
        }))
    }

    pub(super) fn empty_listing(&self, cx: &Context<Self>) -> Div {
        if self.loading {
            return self.waiting_surface();
        }
        let p = self.palette();
        let body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .text_sm()
            .text_color(rgb(p.muted));
        let (glyph, title) = if self.listing_failed {
            (Icon::CircleAlert, "Couldn’t load items")
        } else if self.query.filtered() {
            (Icon::SearchX, "No matches")
        } else {
            (Icon::FolderOpen, "This folder is empty")
        };
        let body = body
            .child(
                svg()
                    .path(glyph.path())
                    .size(ui(30.))
                    .text_color(rgb(p.muted))
                    .opacity(0.7),
            )
            .child(div().id("empty-title").role(Role::Status).child(title));
        if self.listing_failed {
            return body.child(
                action("retry-listing", Icon::RefreshCw, "Retry")
                    .disabled(self.operation.is_some())
                    .on_click(cx.listener(|this, _, w, cx| {
                        cx.stop_propagation();
                        this.focus.focus(w, cx);
                        this.refresh(None, cx);
                    })),
            );
        }
        if !self.query.filtered() {
            return body;
        }
        let filters = self.query.term.has_filters() || !self.query.category.is_empty();
        let clear = if filters {
            "Clear filters"
        } else {
            "Clear search"
        };
        let scope = wider_scope(&self.query, !self.roots.is_empty());
        body.child(
            row()
                .justify_center()
                .flex_wrap()
                .gap_1()
                .child(
                    action("empty-clear", Icon::Eraser, clear).on_click(cx.listener(
                        move |this, _, w, cx| {
                            cx.stop_propagation();
                            if filters && !this.query.term.name().is_empty() {
                                this.query.clear_filters();
                                this.apply_filters(w, cx);
                            } else {
                                this.go_history(false, w, cx);
                            }
                        },
                    )),
                )
                .when_some(scope, |s, next| {
                    let (glyph, label) = if next == SearchScope::Folder {
                        (Icon::FolderSearch, "Include subfolders")
                    } else {
                        (Icon::Globe, "All indexed locations")
                    };
                    s.child(action("expand-search", glyph, label).on_click(cx.listener(
                        move |this, _, w, cx| {
                            cx.stop_propagation();
                            this.change_scope(next, w, cx);
                        },
                    )))
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Query, SearchScope, wider_scope};

    #[test]
    fn broaden_in_steps_and_never_offer_an_unavailable_scope() {
        let mut q = Query {
            root: Some(1),
            ..Default::default()
        };
        assert_eq!(wider_scope(&q, true), None);
        q.set_category("images", false);
        assert_eq!(wider_scope(&q, true), Some(SearchScope::Folder));
        q.set_scope(SearchScope::Folder);
        assert_eq!(wider_scope(&q, true), Some(SearchScope::All));
        q.set_scope(SearchScope::All);
        assert_eq!(wider_scope(&q, true), None);
        q.live = Some("Local".into());
        q.root = None;
        q.limit_to_folder();
        assert_eq!(wider_scope(&q, false), None);
        assert_eq!(wider_scope(&q, true), Some(SearchScope::All));
    }
}
