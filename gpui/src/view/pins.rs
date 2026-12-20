use super::*;
use crate::navigation::pins::{Favorite, Target};
use crate::navigation::saved::Open;
use gpui_component::{menu::ContextMenuExt, tooltip::Tooltip};
use std::rc::Rc;

struct Reorder {
    target: Rc<Target>,
    from: usize,
}

pub(crate) struct PinEditor {
    target: Target,
    input: Entity<InputState>,
}

#[derive(Clone, Copy)]
enum Action {
    Tab,
    Window,
    Other,
    Rename,
    Icon(Option<FolderIcon>),
    Reset,
    Up,
    Down,
    Unpin,
    CopyPath,
    Reveal,
    Paste,
    Analyze,
}

impl Explorer {
    pub(crate) fn validate_pin_editor(&mut self) {
        if self
            .pin_editor
            .as_ref()
            .is_some_and(|editor| self.layout.favorite_index(&editor.target).is_none())
        {
            self.pin_editor = None;
        }
    }

    pub(crate) fn pin_path(&self, target: &Target) -> Option<String> {
        let path = match target {
            Target::Search(_) => return None,
            Target::Local(path) => return Some(path.display().to_string()),
            Target::Indexed(pin) => {
                let root = self.roots.iter().find(|r| r.root_id == pin.root)?;
                address::full_path(&root.path, &pin.trail)
            }
        };
        Some(dunce::simplified(&path).display().to_string())
    }

    fn edit_pin(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(pin) = self.layout.favorites.get(i) else {
            return;
        };
        let input = cx.new(|cx| InputState::new(w, cx).placeholder(pin.name().to_owned()));
        cx.subscribe_in(&input, w, |this, input, event, w, cx| {
            if !this
                .pin_editor
                .as_ref()
                .is_some_and(|editor| editor.input == *input)
            {
                return;
            }
            match event {
                InputEvent::PressEnter { .. } => {
                    let Some(editor) = this.pin_editor.take() else {
                        return;
                    };
                    if let Some(i) = this.layout.favorite_index(&editor.target) {
                        this.layout.favorites[i].rename(&input.read(cx).value());
                        this.save_pins(cx);
                    }
                    this.focus.focus(w, cx);
                    cx.notify();
                }
                InputEvent::Blur => {
                    this.pin_editor = None;
                    cx.notify();
                }
                _ => {}
            }
        })
        .detach();
        self.pin_editor = Some(PinEditor {
            target: pin.target.clone(),
            input: input.clone(),
        });
        let name = pin.label().to_owned();
        // Let the popup dismiss before moving focus to the new field.
        w.defer(cx, move |w, cx| {
            input.update(cx, |input, cx| {
                input.set_value(name, w, cx);
                input.focus(w, cx);
                input.select_all(w, cx);
            });
        });
        cx.notify();
    }

    pub(crate) fn navigate_pin(&mut self, target: &Target, w: &mut Window, cx: &mut Context<Self>) {
        match target {
            Target::Search(saved) => self.open_search_pin(saved, Open::Here, w, cx),
            Target::Local(path) => self.visit(path.clone(), w, cx),
            Target::Indexed(pin) => self.navigate(pin.root, pin.trail.clone(), w, cx),
        }
    }

    fn pin_destination(
        &mut self,
        query: Query,
        window: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window {
            self.open_query_window(query, cx);
        } else {
            self.open_query_tab(query, w, cx);
        }
    }

    fn pin_new_view(
        &mut self,
        target: &Target,
        window: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            Target::Search(saved) => {
                self.open_search_pin(saved, if window { Open::Window } else { Open::Tab }, w, cx)
            }
            Target::Indexed(pin) => {
                let query = Query {
                    root: Some(pin.root),
                    trail: pin.trail.clone(),
                    ..Default::default()
                };
                self.pin_destination(query, window, w, cx);
            }
            Target::Local(path) => {
                // A folder may have entered the index since it was pinned.
                let path = path.clone();
                let engine = (!self.roots.is_empty()).then(|| self.engine.clone());
                let generation = self.generation;
                let task = cx
                    .background_spawn(async move { address::reopen_folder(path, engine.as_ref()) });
                cx.spawn_in(w, async move |this, cx| {
                    let result = task.await;
                    let _ = this.update_in(cx, |this, w, cx| {
                        if this.generation != generation {
                            return;
                        }
                        if let Some(query) = result {
                            this.pin_destination(query, window, w, cx);
                        } else {
                            this.inform("Pinned folder unavailable", cx);
                        }
                    });
                })
                .detach();
            }
        }
    }

    fn pin_action(
        &mut self,
        target: &Target,
        action: Action,
        right: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.layout.favorite_index(target) else {
            return;
        };
        let target = self.layout.favorites[i].target.clone();
        match action {
            Action::Rename => return self.edit_pin(i, w, cx),
            Action::Reset => self.layout.favorites[i].alias = None,
            Action::Icon(icon) => self.layout.favorites[i].icon = icon,
            Action::Unpin => {
                self.layout.favorites.remove(i);
                self.inform(
                    if matches!(target, Target::Search(_)) {
                        "Search unpinned"
                    } else {
                        "Folder unpinned"
                    },
                    cx,
                );
            }
            Action::Up | Action::Down => {
                let to = if matches!(action, Action::Up) {
                    i.saturating_sub(1)
                } else {
                    i + 1
                };
                if !self.layout.reorder_pin(&target, to) {
                    return;
                }
            }
            Action::CopyPath => {
                if let Some(path) = self.pin_path(&target) {
                    cx.write_to_clipboard(ClipboardItem::new_string(path));
                    self.inform("Folder path copied", cx);
                }
                return;
            }
            Action::Analyze => {
                if let Target::Indexed(pin) = target {
                    self.analyze_folder(pin.root, Some(pin.id), w, cx);
                }
                return;
            }
            Action::Reveal => {
                if let Target::Indexed(pin) = target {
                    if self.pin_available(pin.root) {
                        self.reveal_pin((pin.root, pin.id), cx);
                    }
                } else if let Target::Local(path) = target {
                    cx.reveal_path(&path);
                }
                return;
            }
            Action::Paste => {
                if let Target::Indexed(pin) = target {
                    self.paste_to_pin((pin.root, pin.id), w, cx);
                }
                return;
            }
            Action::Other | Action::Tab | Action::Window => {
                let other = matches!(action, Action::Other);
                if self.dashboard.open && !matches!(action, Action::Window) {
                    self.close_dashboard(w, cx);
                }
                if other {
                    self.leave_settings(cx);
                    if self.split.is_none() {
                        // The new pane has no roots until its first refresh.
                        // Validate scoped searches in this pane before opening it.
                        if let Target::Search(search) = &target {
                            return self.open_search_pin(search, Open::NewPane, w, cx);
                        }
                        self.create_split(None, true, w, cx);
                    }
                }
                let mut navigate = |pane: &mut Self, cx: &mut Context<Self>| {
                    if pane.edit.is_some() || pane.renaming_many() || pane.preview_open() {
                        return;
                    }
                    if other {
                        pane.navigate_pin(&target, w, cx);
                    } else {
                        pane.pin_new_view(&target, matches!(action, Action::Window), w, cx);
                    }
                };
                if right != other
                    && let Some(peer) = self.split.clone()
                {
                    peer.update(cx, navigate);
                } else {
                    navigate(self, cx);
                }
                return;
            }
        }
        self.save_pins(cx);
    }

    pub(super) fn pinned_item(
        &self,
        i: usize,
        favorite: &Favorite,
        current: &Query,
        pinned: Option<usize>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = self.palette();
        let target = Rc::new(favorite.target.clone());
        let search = matches!(&*target, Target::Search(_));
        let glyph = if search {
            icon(Icon::Search, p.accent)
                .size(ui(19.))
                .into_any_element()
        } else {
            favorite
                .icon
                .unwrap_or(self.settings.folder_icon)
                .resolve(favorite.name())
                .art(p, 19.)
                .into_any_element()
        };
        let unpin = if search {
            "Unpin search"
        } else {
            "Unpin folder"
        };
        let full: SharedString = match target.as_ref() {
            Target::Search(_) => "saved-search".into(),
            _ => self
                .pin_path(&target)
                .unwrap_or_else(|| favorite.name().to_owned())
                .into(),
        };
        // GPUI retains tooltip and menu state by element ID. It must follow
        // the item across reorders and expire when its path changes.
        let entry = match target.as_ref() {
            Target::Indexed(pin) => pin.id as u64,
            Target::Local(_) => 0,
            Target::Search(saved) => saved.key(),
        };
        let item = row()
            .id(ElementId::NamedInteger(full.clone(), entry))
            .px_2()
            .h(px(self.file_row_height()))
            .rounded_md();
        if let Some(editor) = self.pin_editor.as_ref().filter(|e| e.target.same(&target)) {
            return item
                .bg(rgb(p.select))
                .child(glyph)
                .child(
                    div().min_w_0().flex_1().child(
                        Input::new(&editor.input)
                            .aria_label("Pin label")
                            .appearance(false),
                    ),
                )
                .into_any_element();
        }
        let active = !self.section_open()
            && match target.as_ref() {
                Target::Search(_) => pinned == Some(i),
                Target::Local(path) => {
                    pinned.is_none() && !current.searching() && current.live.as_ref() == Some(path)
                }
                Target::Indexed(pin) => {
                    pinned.is_none()
                        && !current.searching()
                        && current.root == Some(pin.root)
                        && current.trail == pin.trail
                }
            };
        let label: SharedString = favorite.label().to_owned().into();
        let tooltip = target.clone();
        let remove = target.clone();
        let middle = target.clone();
        let open = target.clone();
        let item = item
            .group("favorite")
            .cursor_pointer()
            .hover(move |s| s.bg(rgba((p.text << 8) | 0x12)))
            .when(active, |s| s.bg(p.active_background()))
            .child(glyph)
            .child(div().truncate().min_w_0().flex_1().child(label.clone()))
            .child(
                div()
                    .id("remove-favorite")
                    .role(Role::Button)
                    .aria_label(unpin)
                    .invisible()
                    .group_hover("favorite", |s| s.visible())
                    .rounded_sm()
                    .hover(move |s| s.bg(rgba((p.text << 8) | 0x20)))
                    .child(icon(Icon::PinOff, p.muted))
                    .tooltip(move |w, cx| Tooltip::new(unpin).build(w, cx))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.pin_action(&remove, Action::Unpin, false, w, cx);
                    })),
            )
            .tooltip(move |w, cx| {
                // A hover timer started before right-click can fire over
                // the open menu. Check focus when the timer actually fires.
                if w.context_stack()
                    .iter()
                    .any(|key| key.contains("PopupMenu"))
                {
                    return cx.new(|_| Empty).into();
                }
                let text = match tooltip.as_ref() {
                    Target::Search(saved) => saved.description().into(),
                    _ => full.clone(),
                };
                Tooltip::new(text).build(w, cx)
            })
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, w, cx| {
                    cx.stop_propagation();
                    this.pin_action(&middle, Action::Tab, this.right_active, w, cx);
                }),
            )
            .on_click(cx.listener(move |this, e: &ClickEvent, w, cx| {
                this.leave_settings(cx);
                let m = e.modifiers();
                if m.control || m.platform {
                    this.pin_action(&open, Action::Tab, this.right_active, w, cx);
                } else {
                    this.in_active_pane(cx, |pane, cx| pane.navigate_pin(&open, w, cx));
                }
            }))
            .on_drag(
                Reorder {
                    target: target.clone(),
                    from: i,
                },
                move |_, _, _, cx| cx.new(|_| DragLabel(label.to_string())),
            )
            .drag_over::<Reorder>(move |s, drag, _, _| {
                if drag.from < i {
                    s.border_b_2()
                } else if drag.from > i {
                    s.border_t_2()
                } else {
                    s
                }
                .border_color(rgb(p.accent))
            })
            .on_drop(cx.listener({
                let target = target.clone();
                move |this, drag: &Reorder, _, cx| {
                    cx.stop_propagation();
                    if let Some(to) = this.layout.favorite_index(&target)
                        && this.layout.reorder_pin(&drag.target, to)
                    {
                        this.save_pins(cx);
                    }
                }
            }));
        let item = if let Target::Indexed(pin) = &*target
            && self.pin_available(pin.root)
        {
            self.accept_folder_drop(item, (pin.root, pin.id), 0, cx)
        } else {
            item
        };
        self.with_pin_menu(item, target, search, cx)
    }

    pub(crate) fn with_pin_menu(
        &self,
        item: Stateful<Div>,
        target: Rc<Target>,
        search: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = self.palette();
        let unpin = if search {
            "Unpin search"
        } else {
            "Unpin folder"
        };
        let view = cx.weak_entity();
        item.context_menu(move |mut menu, w, cx| {
            let Some(pane) = view.upgrade() else {
                return menu;
            };
            let explorer = pane.read(cx);
            let Some(i) = explorer.layout.favorite_index(&target) else {
                return menu;
            };
            let right = explorer.right_active;
            let favorite = &explorer.layout.favorites[i];
            let has_alias = favorite.alias.is_some();
            let last = explorer.layout.favorites.len() - 1;
            let selected = favorite.icon;
            let default = explorer.settings.folder_icon.resolve(favorite.name());
            let reveal = match target.as_ref() {
                Target::Indexed(pin) => explorer.pin_available(pin.root),
                Target::Local(_) => true,
                Target::Search(_) => false,
            };
            let item = |name: &'static str, glyph: Icon, action: Action| {
                let view = view.clone();
                let target = target.clone();
                PopupMenuItem::new(name)
                    .icon(gpui_component::Icon::default().path(glyph.path()))
                    .on_click(move |_, w, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.pin_action(&target, action, right, w, cx)
                        });
                    })
            };
            menu = menu
                .action_context(explorer.focus.clone())
                .item(item("Open in new tab", Icon::Plus, Action::Tab))
                .item(item(
                    "Open in new window",
                    Icon::ExternalLink,
                    Action::Window,
                ))
                .item(item("Open in other pane", Icon::Columns3, Action::Other))
                .separator();
            if let Target::Indexed(pin) = &*target {
                if explorer.pin_available(pin.root) && explorer.pin_can_paste() {
                    menu = menu.item(item("Paste", Icon::Clipboard, Action::Paste));
                }
                menu = menu.item(item("Analyze storage", Icon::HardDrive, Action::Analyze));
            }
            if !search {
                menu = menu
                    .item(item("Copy path", Icon::Copy, Action::CopyPath))
                    .item(
                        item(
                            if cfg!(windows) {
                                "Show in File Explorer"
                            } else {
                                "Show in Finder"
                            },
                            Icon::Folder,
                            Action::Reveal,
                        )
                        .disabled(!reveal),
                    )
                    .separator();
            }
            if !search {
                let owner = view.clone();
                let folder = target.clone();
                menu = menu.submenu_with_icon(
                    Some(gpui_component::Icon::default().path(Icon::Palette.path())),
                    "Folder icon",
                    w,
                    cx,
                    move |sub, window, _| {
                        let choice = |icon: Option<FolderIcon>| {
                            let owner = owner.clone();
                            let folder = folder.clone();
                            let label = icon.map_or("Use default", |i| i.label(p));
                            icon.unwrap_or(default)
                                .item(p, label, icon == selected)
                                .on_click(move |_, w, cx| {
                                    let _ = owner.update(cx, |this, cx| {
                                        this.pin_action(&folder, Action::Icon(icon), right, w, cx)
                                    });
                                })
                        };
                        let mut sub = FolderIcon::menu(sub, window).item(choice(None)).separator();
                        for icon in FolderIcon::CHOICES {
                            sub = sub.item(choice(Some(icon)));
                        }
                        sub
                    },
                );
            }
            menu = menu.item(item("Rename pin…", Icon::Pencil, Action::Rename));
            if has_alias {
                menu = menu.item(item(
                    if search {
                        "Use search text"
                    } else {
                        "Use folder name"
                    },
                    Icon::RotateCcw,
                    Action::Reset,
                ));
            }
            if last > 0 {
                menu = menu
                    .item(item("Move up", Icon::ArrowUp, Action::Up).disabled(i == 0))
                    .item(item("Move down", Icon::ArrowDown, Action::Down).disabled(i == last));
            }
            menu.item(item(unpin, Icon::PinOff, Action::Unpin))
        })
        .into_any_element()
    }
}
