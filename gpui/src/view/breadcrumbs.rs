use super::*;
use crate::drives::Drives;
use gpui_component::{Sizable, tooltip::Tooltip};
use std::path::Path;

fn menu_labels(paths: &[&Path], drives: &Drives) -> Vec<String> {
    let mut counts = std::collections::HashMap::new();
    for path in paths {
        *counts
            .entry(drives.path_name(path).to_lowercase())
            .or_insert(0) += 1;
    }
    paths
        .iter()
        .map(|path| {
            let leaf = drives.path_name(path);
            if counts[&leaf.to_lowercase()] > 1
                && let Some(parent) = path.parent()
            {
                format!("{leaf}  ·  {}", drives.path_name(parent))
            } else {
                leaf.into_owned()
            }
        })
        .collect()
}

fn width(name: &str) -> f32 {
    let count = name
        .chars()
        .take(20)
        .map(|c| if c.is_ascii() { 7. } else { 12. })
        .sum::<f32>();
    (count + 18.).clamp(38., 154.)
}

// Count back from the active folder. Leave space for its name even when an
// ancestor has an unusually long label. Hidden ancestors stay in the menu.
fn visible(paths: &[&Path], available: f32, drives: &Drives) -> usize {
    let Some(current) = paths.first() else {
        return 0;
    };
    let mut used = width(&drives.path_name(current));
    let mut shown = 1;
    for (i, path) in paths.iter().enumerate().skip(1).take(4) {
        used += width(&drives.path_name(path)) + 20.;
        if used + if i + 1 == paths.len() { 0. } else { 32. } > available {
            break;
        }
        shown += 1;
    }
    shown
}

fn parents<'a>(address: &'a Path, query: &Query) -> impl Iterator<Item = &'a Path> + use<'a> {
    let limit = if query.live.is_some() {
        usize::MAX
    } else {
        query.trail.len() + 1
    };
    address.ancestors().take(limit)
}

impl Explorer {
    fn open_parent(&mut self, steps: usize, new_tab: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.edit.is_some() || self.renaming_many() || self.preview_open() {
            return;
        }
        if steps == 0 && !new_tab {
            self.begin_address(w, cx);
        } else if let Some(live) = &self.query.live {
            let Some(path) = live.ancestors().nth(steps).map(Path::to_owned) else {
                return;
            };
            if new_tab {
                self.open_local_tab(path, w, cx);
            } else {
                self.visit(path, w, cx);
            }
        } else if let Some(root) = self.query.root
            && let Some(level) = self.query.trail.len().checked_sub(steps)
        {
            let trail = self.query.trail[..level].to_vec();
            if new_tab {
                self.open_folder_tab(root, trail, w, cx);
            } else {
                self.navigate(root, trail, w, cx);
            }
        }
    }

    fn earlier_folders(&self, shown: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.weak_entity();
        let generation = self.generation;
        tool("hidden-folders", Icon::Ellipsis, "Parent folders")
            .small()
            .w(ui(26.))
            .dropdown_menu(move |mut menu, window, cx| {
                let Some(view) = entity.upgrade() else {
                    return menu;
                };
                let pane = view.read(cx);
                let Some(address) = pane
                    .current_address()
                    .filter(|_| generation == pane.generation)
                else {
                    return menu;
                };
                menu = menu.scrollable(true).max_h(ui(320.) * window.rem_size());
                let paths: Vec<_> = parents(Path::new(&address), &pane.query).collect();
                for (steps, label) in menu_labels(&paths, &pane.drives)
                    .into_iter()
                    .enumerate()
                    .skip(shown)
                {
                    let owner = entity.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .icon(gpui_component::Icon::default().path(Icon::Folder.path()))
                            .on_click(move |event, w, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    if generation == this.generation {
                                        this.open_parent(steps, event.modifiers().control, w, cx);
                                    }
                                });
                            }),
                    );
                }
                menu
            })
    }

    fn segment(&self, path: &Path, steps: usize, cx: &Context<Self>) -> Stateful<Div> {
        let p = self.palette();
        let full = path.display().to_string();
        let title = self.drives.path_name(path).into_owned();
        let generation = self.generation;
        let segment = row()
            .id(("folder-segment", steps))
            .role(Role::Button)
            .aria_label(if steps == 0 {
                format!("Edit path · {full}")
            } else {
                full.clone()
            })
            .min_w_0()
            .h(ui(28.))
            .px_1()
            .rounded_md()
            .text_color(rgb(if steps == 0 { p.text } else { p.muted }))
            .when(steps > 0, |s| {
                s.max_w(ui(width(&title))).flex_shrink_0().cursor_pointer()
            })
            .when(steps == 0, |s| s.cursor_text())
            .hover(move |s| s.bg(rgb(p.hover)).text_color(rgb(p.text)))
            .child(
                div()
                    .truncate()
                    .min_w_0()
                    .text_ellipsis_middle()
                    .child(title),
            )
            .tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, w, cx| {
                    cx.stop_propagation();
                    if generation == this.generation {
                        this.open_parent(steps, true, w, cx);
                    }
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                cx.stop_propagation();
                if generation == this.generation {
                    this.open_parent(steps, event.modifiers().control, w, cx);
                }
            }));
        if self.query.live.is_none()
            && let Some(root) = self.query.root
        {
            let depth = self.query.trail.len().saturating_sub(steps);
            let folder = self.query.trail[..depth].last().map_or(0, |f| f.id);
            return self.drop_target(segment, root, folder, cx);
        }
        #[cfg(windows)]
        if self.query.live.is_some() && self.operation.is_none() {
            return self.accept_folder_drop(segment, (0, 0), steps, cx);
        }
        segment
    }

    pub(crate) fn breadcrumbs(&self, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let address = self.current_address().unwrap_or_default();
        // Rendering only needs five buttons and a lookahead. Collect the
        // complete ancestor list lazily when the menu actually opens.
        let paths: Vec<_> = parents(Path::new(&address), &self.query).take(6).collect();
        let width = self
            .settings
            .zoom
            .units(self.address.crumb_width.get().into());
        let show_icon = width >= 216.;
        let shown = visible(
            &paths,
            width - if show_icon { 50. } else { 12. },
            &self.drives,
        );
        let mut line = row()
            .w_full()
            .h_full()
            .gap(ui(2.))
            .min_w_0()
            .overflow_hidden();
        if show_icon {
            line = line.child(
                tool(
                    "edit-location",
                    Icon::Folder,
                    "Edit path (Ctrl+L) · Copy path (Ctrl+Shift+L)",
                )
                .small()
                .on_click(cx.listener(|this, _, w, cx| this.begin_address(w, cx))),
            );
        }
        if shown < paths.len() {
            line = line.child(self.earlier_folders(shown, cx));
        }
        for steps in (0..shown).rev() {
            line = line.child(self.segment(paths[steps], steps, cx));
            if steps > 0 {
                line = line.child(icon(Icon::ChevronRight, p.muted));
            }
        }
        let entity = cx.weak_entity();
        div()
            .flex_1()
            .min_w_0()
            .h(ui(32.))
            .on_children_prepainted(move |children, _, cx| {
                if let Some(bounds) = children.first()
                    && let Some(view) = entity.upgrade()
                    && view.read(cx).address.crumb_width.replace(bounds.size.width)
                        != bounds.size.width
                {
                    cx.notify(view.entity_id());
                }
            })
            .child(
                line.child(
                    div()
                        .flex_1()
                        .h_full()
                        .id("edit-empty-path")
                        .cursor_text()
                        .on_click(cx.listener(|this, _, w, cx| this.begin_address(w, cx))),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Drives, Path, Query, menu_labels, parents, visible};
    use crate::Folder;

    #[test]
    fn indexed_trail_never_offers_locations_above_the_index() {
        let path = Path::new("disk/projects/assets/renders");
        let mut query = Query {
            root: Some(5),
            ..Default::default()
        };
        assert_eq!(parents(path, &query).count(), 1);
        query.trail.push(Folder {
            id: 6,
            name: "renders".into(),
        });
        let drives = Drives::default();
        let options: Vec<_> = parents(path, &query).map(|p| drives.path_name(p)).collect();
        assert_eq!(options, ["renders", "assets"]);
    }

    #[test]
    fn repeated_local_folders_are_disambiguated() {
        let path = Path::new("Team/Photos/Archive/Photos/Trips");
        let query = Query {
            live: Some(path.to_owned()),
            ..Default::default()
        };
        let paths: Vec<_> = parents(path, &query).take(5).collect();
        assert_eq!(
            menu_labels(&paths, &Drives::default()),
            [
                "Trips",
                "Photos  ·  Archive",
                "Archive",
                "Photos  ·  Team",
                "Team"
            ]
        );
    }

    #[test]
    fn narrow_panes_reserve_the_current_folder_and_limit_segment_count() {
        let path = Path::new("root/One/Two/Three/Four/Five/六/Long current folder title");
        let paths: Vec<_> = path.ancestors().take(6).collect();
        let drives = Drives::default();
        assert_eq!(visible(&paths, 40., &drives), 1);
        assert!(visible(&paths, 300., &drives) > 1);
        assert_eq!(visible(&paths, 1400., &drives), 5);
        assert_eq!(visible(&[], 0., &drives), 0);
    }
}
