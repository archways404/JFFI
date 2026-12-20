use super::*;
use crate::navigation::Column;
use commands::{Action, FileTool, Options};
use gpui_kit_assets::IconName as Icon;

mod commands;
mod toolbar;

enum Popup<'a> {
    Background,
    Overflow(&'a [Action]),
    Options(Options),
}

// A menu can remain visible during a watcher refresh. Never paste or create
// something in a folder other than the one the user clicked.
#[derive(Clone)]
struct Target {
    pane: WeakEntity<Explorer>,
    generation: u64,
}

impl Target {
    fn columns(&self, mut menu: PopupMenu, columns: &[Column], search: bool) -> PopupMenu {
        for col in Column::ALL {
            if col == Column::Location && !search {
                continue;
            }
            menu = menu.item(
                self.item(col.label(), move |pane, _, cx| pane.toggle_column(col, cx))
                    .checked(columns.contains(&col))
                    .disabled(col == Column::Name),
            );
        }
        menu.separator().item(
            self.item("Reset columns", |pane, _, cx| pane.reset_columns(cx))
                .icon(glyph(Icon::RotateCcw)),
        )
    }

    fn item(
        &self,
        label: &'static str,
        action: impl Fn(&mut Explorer, &mut Window, &mut Context<Explorer>) + 'static,
    ) -> PopupMenuItem {
        let target = self.clone();
        PopupMenuItem::new(label).on_click(move |_, w, cx| {
            let _ = target.pane.update(cx, |this, cx| {
                if this.generation == target.generation
                    && this.edit.is_none()
                    && !this.preview_open()
                    && !this.renaming_many()
                {
                    this.focus.focus(w, cx);
                    action(this, w, cx);
                }
            });
        })
    }
}

fn glyph(icon: Icon) -> gpui_component::Icon {
    gpui_component::Icon::default().path(icon.path())
}

fn active_sort(query: &Query) -> Option<&'static str> {
    query
        .sort
        .or_else(|| (!query.searching()).then_some("name"))
}

impl Explorer {
    pub(crate) fn sort_listing(
        &mut self,
        field: Option<&'static str>,
        descending: bool,
        cx: &mut Context<Self>,
    ) {
        if active_sort(&self.query) == field && self.query.descending == descending {
            return;
        }
        self.query.sort = field;
        self.query.descending = descending;
        self.query.offset = 0;
        self.refilter(false, cx);
    }

    pub(crate) fn reset_columns(&mut self, cx: &mut Context<Self>) {
        let search = self.query.searching();
        self.layout.widths[search as usize].clear();
        self.layout.columns[search as usize] = Column::defaults(search);
        self.save_layout(cx);
    }

    pub(crate) fn header_menu(
        &mut self,
        position: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.edit.is_some() {
            return;
        }
        let target = Target {
            pane: cx.weak_entity(),
            generation: self.generation,
        };
        let menu = PopupMenu::build(w, cx, |menu, _, _| {
            target.columns(
                menu.action_context(self.focus.clone()),
                self.columns(),
                self.query.searching(),
            )
        });
        self.show_popup(menu, MenuScope::Folder, position, w, cx);
    }

    pub(crate) fn folder_surface(&self, cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id("folder-surface")
            .map(|s| self.box_surface(s, cx))
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .on_click(cx.listener(|this, e: &ClickEvent, w, cx| {
                if this.edit.is_none() && !this.selecting_box() && !e.modifiers().modified() {
                    this.clear_selection();
                    this.focus.focus(w, cx);
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    this.folder_menu(e.position, w, cx);
                }),
            )
    }

    pub(crate) fn writable_folder(&self) -> bool {
        !self.listing_failed
            && !self.query.searching()
            && if self.query.browsing() {
                cfg!(windows)
            } else {
                self.query.root.is_some_and(|id| self.available(id))
            }
    }

    fn editable_selection(&self) -> bool {
        if self.actions.selected.is_empty() || !(self.query.searching() || self.writable_folder()) {
            return false;
        }
        if self.actions.selected.len() == 1
            && let Some(i) = self.selected.filter(|i| self.row_selected(*i))
        {
            let row = &self.rows[i];
            if !self.movable(row)
                && !(cfg!(windows)
                    && row.root_id == 0
                    && matches!(row.kind.as_str(), "file" | "directory"))
            {
                return false;
            }
        }
        true
    }

    fn file_command_enabled(&self, command: FileTool) -> bool {
        if self.pending_selection.is_some() || self.selecting_box() {
            return false;
        }
        match command {
            FileTool::Paste => self.writable_folder() && self.actions.can_paste(),
            _ if !self.editable_selection() => false,
            FileTool::Rename => {
                !self.transferring()
                    && (!self.query.searching() || self.actions.selected.len() == 1)
            }
            FileTool::Trash => !self.transferring(),
            FileTool::Cut | FileTool::Copy => true,
            FileTool::CopyAcross | FileTool::MoveAcross => self.in_split(),
        }
    }

    pub(super) fn folder_menu(
        &mut self,
        position: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_folder_menu(Popup::Background, position, w, cx);
    }

    fn more_actions(
        &mut self,
        actions: &[Action],
        position: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_folder_menu(Popup::Overflow(actions), position, w, cx);
    }

    fn background_actions(&self) -> Vec<Action> {
        use Action::*;
        let mut actions = Vec::new();
        if self.writable_folder() {
            actions.extend([NewFolder, NewFile, File(FileTool::Paste)]);
        }
        if let Some(pinned) = self.folder_pinned() {
            actions.push(Pin(pinned));
        }
        if self.query.browsing() {
            actions.push(Index);
        }
        actions.push(Refresh);
        if self.analysis_target().is_some() {
            actions.push(Analyze);
        }
        actions.extend([Menu(Options::Sort), Menu(Options::View)]);
        if !self.gallery {
            actions.push(Menu(Options::Columns));
        }
        if !self.rows.is_empty() {
            actions.push(SelectAll);
        }
        if !self.query.searching() {
            actions.push(CopyPath);
        }
        actions.push(NewWindow);
        actions
    }

    fn open_folder_menu(
        &mut self,
        popup: Popup<'_>,
        position: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.toolbar_busy() {
            return;
        }
        let position = if matches!(popup, Popup::Background) {
            self.clear_selection();
            position
        } else {
            position + point(px(0.), px(self.settings.zoom.scale(20.)))
        };
        self.focus.focus(w, cx);
        let target = Target {
            pane: cx.weak_entity(),
            generation: self.generation,
        };
        let p = self.palette();
        let mut scope = MenuScope::Folder;
        let menu = PopupMenu::build(w, cx, |menu, w, cx| {
            let mut menu = menu
                .action_context(self.focus.clone())
                .scrollable(true)
                .max_h(w.viewport_size().height - px(40.));
            let background;
            let actions = match popup {
                Popup::Options(action) => return self.menu_options(action, &target)(menu, w, cx),
                Popup::Overflow(actions) => actions,
                Popup::Background => {
                    background = self.background_actions();
                    &background
                }
            };
            let mut previous = None;
            for &action in actions {
                let info = action.info(self.secondary);
                let disabled = !self.action_enabled(action);
                let icon = p.action_icon(info.icon, disabled);
                let separate = if matches!(popup, Popup::Background) {
                    previous == Some(Action::File(FileTool::Paste)) || action == Action::CopyPath
                } else {
                    action.section_break(previous)
                };
                if separate {
                    menu = menu.separator();
                }
                previous = Some(action);
                if let Action::Menu(options) = action {
                    menu = menu.submenu_with_icon(
                        Some(icon),
                        info.label,
                        w,
                        cx,
                        self.menu_options(options, &target),
                    );
                } else {
                    if matches!(action, Action::File(tool) if tool != FileTool::Paste) && !disabled
                    {
                        scope = MenuScope::Selection;
                    }
                    menu = menu.item(
                        target
                            .item(info.label, move |pane, w, cx| {
                                pane.run_action(action, position, w, cx);
                            })
                            .icon(icon)
                            .disabled(disabled)
                            .when(action == Action::File(FileTool::Trash), |item| {
                                item.danger()
                            }),
                    );
                }
            }
            menu
        });
        self.show_popup(menu, scope, position, w, cx);
    }

    /// The same choices form a top-level popup on the bar and a submenu
    /// on the folder background or in More.
    fn menu_options(
        &self,
        action: Options,
        target: &Target,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + use<> {
        let target = target.clone();
        let search = self.query.searching();
        let active = active_sort(&self.query);
        let descending = self.query.descending;
        let gallery = self.gallery;
        let size = self.layout.gallery_size;
        let inspector = self.inspector;
        let split = self.in_split();
        let columns = (action == Options::Columns).then(|| self.columns().to_vec());
        move |mut sub, _, _| match action {
            Options::Sort => {
                if search {
                    sub = sub.item(
                        target
                            .item("Relevance", |pane, _, cx| {
                                pane.sort_listing(None, false, cx)
                            })
                            .checked(active.is_none()),
                    );
                }
                for col in Column::ALL {
                    if col == Column::Location {
                        continue;
                    }
                    let key = col.sort();
                    sub = sub.item(
                        target
                            .item(col.label(), move |pane, _, cx| {
                                pane.sort_listing(Some(key), descending, cx)
                            })
                            .checked(active == Some(key)),
                    );
                }
                if let Some(key) = active {
                    sub = sub.separator();
                    for (label, desc) in [("Ascending", false), ("Descending", true)] {
                        sub = sub.item(
                            target
                                .item(label, move |pane, _, cx| {
                                    pane.sort_listing(Some(key), desc, cx)
                                })
                                .checked(desc == descending),
                        );
                    }
                }
                sub
            }
            Options::Columns => target.columns(sub, columns.as_deref().unwrap_or_default(), search),
            Options::View | Options::Thumbnails => {
                if action == Options::View {
                    sub = sub
                        .item(
                            target
                                .item("Details", |pane, w, cx| pane.set_gallery(false, w, cx))
                                .checked(!gallery),
                        )
                        .item(
                            target
                                .item("Gallery", |pane, w, cx| pane.set_gallery(true, w, cx))
                                .checked(gallery),
                        );
                    if gallery {
                        sub = sub.separator();
                    }
                }
                if gallery {
                    for option in crate::view::GallerySize::ALL {
                        sub = sub.item(
                            target
                                .item(option.label(), move |pane, w, cx| {
                                    pane.set_thumbnail_size(Some(option), None, w, cx)
                                })
                                .checked(size == option),
                        );
                    }
                }
                if action == Options::View && !split {
                    sub = sub.separator().item(
                        target
                            .item("Inspector", |pane, w, cx| pane.toggle_inspector(w, cx))
                            .checked(inspector),
                    );
                }
                sub
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Query, active_sort};

    #[test]
    fn search_defaults_to_relevance_and_folders_default_to_names() {
        let mut query = Query::default();
        assert_eq!(active_sort(&query), Some("name"));
        query.set_search_term("sample".into());
        assert_eq!(active_sort(&query), None);
        query.sort = Some("modified");
        assert_eq!(active_sort(&query), Some("modified"));
        query.sort = None;
        query.live = Some("Workspace".into());
        assert_eq!(active_sort(&query), Some("name"));
    }
}
