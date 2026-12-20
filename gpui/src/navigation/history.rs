use super::{Labels, Visit, push_visit};
use crate::{
    Explorer, Query,
    engine::SearchScope,
    view::{category_info, tool},
};
use gpui::{AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Window, div};
use gpui_component::{
    Disableable,
    menu::{ContextMenuExt, PopupMenuItem},
};
use gpui_kit_assets::IconName as Icon;

// Only the destination is loaded. Skipped visits retain their exact viewports
// and selections on the opposite stack, just as if we had visited each one.
fn jump(from: &mut Vec<Visit>, to: &mut Vec<Visit>, current: Visit, index: usize) -> Visit {
    push_visit(to, current);
    let mut skipped = from.drain(index..);
    let target = skipped.next().expect("a validated history index");
    for visit in skipped.rev() {
        push_visit(to, visit);
    }
    target
}

// Back from a filter first returns to the underlying folder. Forward
// already saved that folder, so reuse its visit rather than adding a second
// stop at the same path for every Back/Forward round trip.
fn needs_folder(q: &Query, history: &[Visit]) -> bool {
    q.filtered()
        && !history.last().is_some_and(|visit| {
            let prior = &visit.query;
            !prior.filtered()
                && prior.root == q.root
                && prior.live == q.live
                && prior.trail == q.trail
        })
}

fn folder_query(q: &Query) -> Query {
    let mut folder = q.clone();
    folder.term.clear();
    folder.category = "";
    folder.set_scope(SearchScope::Automatic);
    folder
}

fn trailing(label: &str, max: usize) -> String {
    if let Some((i, ch)) = label.char_indices().rev().nth(max) {
        format!("…{}", &label[i + ch.len_utf8()..])
    } else {
        label.to_owned()
    }
}

fn caption(query: &Query, labels: &Labels, visits: &[Visit]) -> String {
    let folder = if query.searching() && query.global_scope() {
        "All indexed locations".into()
    } else if let Some(path) = &query.live {
        let name = path.file_name().unwrap_or(path.as_os_str());
        let duplicate = visits
            .iter()
            .filter_map(|v| v.query.live.as_ref())
            .any(|other| other != path && other.file_name() == Some(name));
        if duplicate && let Some(parent) = path.parent() {
            let parent = parent.file_name().unwrap_or(parent.as_os_str());
            format!(
                "{}  ›  {}",
                parent.to_string_lossy(),
                name.to_string_lossy()
            )
        } else {
            name.to_string_lossy().into_owned()
        }
    } else if let Some(root) = query.root {
        labels.trail(root, &query.trail).to_string()
    } else {
        "Files".into()
    };
    if !query.filtered() {
        return trailing(&folder, 46);
    }
    let category = (!query.category.is_empty()).then(|| category_info(query.category).0);
    let term = (!query.term.is_empty()).then_some(query.term.as_str());
    let filter = [term, category]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    format!("{}  ·  {}", trailing(&filter, 22), trailing(&folder, 24))
}

impl Explorer {
    fn history(&self, forward: bool) -> &[Visit] {
        if forward { &self.forward } else { &self.back }
    }

    pub(crate) fn go_history(&mut self, forward: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !forward && needs_folder(&self.query, &self.back) {
            self.visit_history(false, None, w, cx);
        } else if let Some(index) = self.history(forward).len().checked_sub(1) {
            self.visit_history(forward, Some(index), w, cx);
        }
    }

    fn visit_history(
        &mut self,
        forward: bool,
        index: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.edit.is_some() || self.renaming_many() || self.preview_open() {
            return;
        }
        match index {
            Some(i) if i >= self.history(forward).len() => return,
            None if forward || !self.query.filtered() => return,
            _ => {}
        }
        if self.address_open() {
            self.cancel_address(w, cx);
        }
        let current = Visit {
            position: self.take_position().for_history(),
            query: std::mem::take(&mut self.query),
        };
        let next = match index {
            Some(i) if forward => jump(&mut self.forward, &mut self.back, current, i),
            Some(i) => jump(&mut self.back, &mut self.forward, current, i),
            None => {
                let query = folder_query(&current.query);
                push_visit(&mut self.forward, current);
                Visit {
                    query,
                    position: Default::default(),
                }
            }
        };
        self.query = next.query;
        self.search.update(cx, |field, cx| {
            field.set_value(self.query.term.as_str().to_owned(), w, cx)
        });
        self.focus.focus(w, cx);
        self.load_at(false, next.position, cx);
    }

    pub(crate) fn history_control(&self, forward: bool, cx: &Context<Self>) -> AnyElement {
        let (id, icon, tip) = if forward {
            (
                "forward",
                Icon::ArrowRight,
                "Forward (Alt+Right) · Right-click for history",
            )
        } else {
            (
                "back",
                Icon::ArrowLeft,
                "Back (Alt+Left) · Right-click for history",
            )
        };
        let enabled = !self.history(forward).is_empty() || (!forward && self.query.filtered());
        let button = tool(id, icon, tip)
            .disabled(!enabled)
            .on_click(cx.listener(move |this, _, w, cx| this.go_history(forward, w, cx)));
        if !enabled {
            return button.into_any_element();
        }
        // Build captions only when opening the menu, never while scrolling files.
        let view = cx.weak_entity();
        div()
            .id(("history", usize::from(forward)))
            .child(button)
            .context_menu(move |mut menu, _, cx| {
                let Some(pane) = view.upgrade() else {
                    return menu;
                };
                let explorer = pane.read(cx);
                let generation = explorer.generation;
                let visits = explorer.history(forward);
                let count = visits.len();
                let item = |query: &Query, index: Option<usize>| {
                    let view = view.clone();
                    let icon = if query.filtered() {
                        Icon::Search
                    } else {
                        Icon::Folder
                    };
                    PopupMenuItem::new(caption(query, &explorer.location_labels, visits))
                        .icon(gpui_component::Icon::default().path(icon.path()))
                        .on_click(move |_, w, cx| {
                            let _ = view.update(cx, |this, cx| {
                                // A location can disappear or the view can reload while open.
                                if this.generation == generation
                                    && this.history(forward).len() == count
                                {
                                    this.visit_history(forward, index, w, cx);
                                }
                            });
                        })
                };
                menu = menu
                    .action_context(explorer.focus.clone())
                    .max_w(gpui::px(explorer.settings.zoom.scale(410.)))
                    .scrollable(true);
                if !forward && needs_folder(&explorer.query, &explorer.back) {
                    menu = menu.item(item(&folder_query(&explorer.query), None));
                    if count != 0 {
                        menu = menu.separator();
                    }
                }
                for (i, visit) in visits.iter().enumerate().rev() {
                    menu = menu.item(item(&visit.query, Some(i)));
                }
                menu
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Labels, Query, SearchScope, Visit, caption, folder_query, jump, trailing};
    use crate::{Folder, Location};

    fn visit(root: i64) -> Visit {
        Visit {
            query: Query {
                root: Some(root),
                offset: root as usize * 500,
                ..Default::default()
            },
            position: Default::default(),
        }
    }

    fn roots(history: &[Visit]) -> Vec<i64> {
        history.iter().map(|v| v.query.root.unwrap()).collect()
    }

    #[test]
    fn back_does_not_duplicate_a_folder_after_returning_to_a_filter() {
        let mut current = visit(9);
        current.query.term = "tomorrow".into();
        assert!(super::needs_folder(&current.query, &[visit(8)]));
        assert!(!super::needs_folder(&current.query, &[visit(9)]));
        assert!(super::needs_folder(&current.query, &[current.clone()]));
        let mut other = visit(9);
        other.query.trail.push(Folder {
            id: 1,
            name: "Photos".into(),
        });
        assert!(super::needs_folder(&current.query, &[other]));
    }

    #[test]
    fn local_labels_hide_long_ancestors_but_distinguish_same_named_folders() {
        let mut a = visit(1);
        a.query.live = Some("/Users/home/Photos/Archive".into());
        let mut b = visit(2);
        b.query.live = Some("/Users/home/Projects/Archive".into());
        let labels = Labels::default();
        assert_eq!(caption(&a.query, &labels, &[]), "Archive");
        assert_eq!(caption(&a.query, &labels, &[b]), "Photos  ›  Archive");
    }

    #[test]
    fn skipping_multiple_locations_is_reversible_and_keeps_intervening_filters() {
        let mut back: Vec<_> = (1..=4).map(visit).collect();
        back[2].query.term = "arc ext:png".into();
        let mut forward = vec![visit(6)];
        let chosen = jump(&mut back, &mut forward, visit(5), 1);
        assert_eq!(chosen.query.root, Some(2));
        assert_eq!(chosen.query.offset, 1000);
        assert_eq!(roots(&back), [1]);
        assert_eq!(roots(&forward), [6, 5, 4, 3]);
        let original = jump(&mut forward, &mut back, chosen, 1);
        assert_eq!(original.query.root, Some(5));
        assert_eq!(roots(&back), [1, 2, 3, 4]);
        assert_eq!(back[2].query.term.as_str(), "arc ext:png");
        assert_eq!(roots(&forward), [6]);
    }

    #[test]
    fn history_jumps_obey_the_64_visit_bound_on_both_stacks() {
        let mut back: Vec<_> = (1..=64).map(visit).collect();
        let mut forward: Vec<_> = (66..=129).rev().map(visit).collect();
        let first = jump(&mut back, &mut forward, visit(65), 0);
        assert_eq!(first.query.root, Some(1));
        assert!(back.is_empty());
        assert_eq!(roots(&forward), (2..=65).rev().collect::<Vec<_>>());
        let next = jump(&mut forward, &mut back, first, 63);
        assert_eq!(next.query.root, Some(2));
        assert_eq!(roots(&back), [1]);
    }

    #[test]
    fn a_filtered_visit_and_its_folder_keep_independent_queries() {
        let roots = Labels::new(
            &[Location {
                root_id: 7,
                path: "/Archive".into(),
                identity: None,
                indexing: false,
                offline: false,
            }],
            &Default::default(),
        );
        let mut query = Query {
            root: Some(7),
            trail: vec![Folder {
                id: 8,
                name: "Åre".into(),
            }],
            sort: Some("modified"),
            descending: true,
            scope: SearchScope::Folder,
            term: "lake ext:png".into(),
            include_offline: true,
            offset: 500,
            ..Default::default()
        };
        let folder = folder_query(&query);
        assert_eq!(caption(&folder, &roots, &[]), "Archive  ›  Åre");
        assert!(!folder.filtered() && folder.include_offline && folder.descending);
        assert_eq!(folder.sort, Some("modified"));
        assert_eq!(folder.offset, 0);
        assert_eq!(query.offset, 500);
        assert!(caption(&query, &roots, &[]).contains("lake ext:png  ·  Archive  ›  Åre"));
        query.set_scope(SearchScope::All);
        assert_eq!(
            caption(&query, &roots, &[]),
            "lake ext:png  ·  All indexed locations"
        );
        query.live = Some("Projects".into());
        let folder = folder_query(&query);
        assert!(folder.browsing());
        assert_eq!(caption(&folder, &roots, &[]), "Projects");
        assert_eq!(trailing("Ἀλφα 🖼 Åre", 5), "…🖼 Åre");
        assert_eq!(trailing("A💧", 2), "A💧");
    }
}
