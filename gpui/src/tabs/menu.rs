use super::*;
use gpui_component::menu::{ContextMenuExt, PopupMenuItem};

#[derive(Clone, Copy)]
enum Command {
    Duplicate,
    MoveWindow,
    Close(Close),
    Reopen,
}

impl Explorer {
    pub(super) fn tab_context(
        &self,
        tab: Stateful<Div>,
        target: TabTarget,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        tab.context_menu(move |menu, _, cx| {
            let Some(pane) = view.upgrade() else {
                return menu;
            };
            let explorer = pane.read(cx);
            if explorer.tabs_locked() || !explorer.tabs.accepts(target, pane.entity_id()) {
                return menu;
            }
            let i = target.index;
            let item = |label: &'static str, glyph: Icon, command: Command| {
                let view = view.clone();
                let enabled = match command {
                    Command::Duplicate => {
                        let query = explorer.tabs.slots[i]
                            .as_ref()
                            .map_or(&explorer.query, |tab| &tab.query);
                        explorer.can_insert_tab(query)
                    }
                    Command::MoveWindow => explorer.tabs.multiple(),
                    Command::Close(how) => explorer.tabs.survivor(i, how).is_some(),
                    Command::Reopen => explorer.can_reopen_tab(),
                };
                PopupMenuItem::new(label)
                    .icon(gpui_component::Icon::default().path(glyph.path()))
                    .disabled(!enabled)
                    .on_click(move |_, w, cx| {
                        let _ = view.update(cx, |this, cx| {
                            if this.tabs_locked() || !this.tabs.accepts(target, cx.entity_id()) {
                                return;
                            }
                            match command {
                                Command::Duplicate => this.duplicate_tab_at(i, w, cx),
                                Command::MoveWindow => this.move_tab_to_window(target, w, cx),
                                Command::Close(how) => this.close_tabs(i, how, w, cx),
                                Command::Reopen => this.reopen_tab(w, cx),
                            }
                        });
                    })
            };
            menu.action_context(explorer.focus.clone())
                .item(item("Duplicate tab", Icon::Copy, Command::Duplicate))
                .item(item(
                    "Move tab to new window",
                    Icon::ExternalLink,
                    Command::MoveWindow,
                ))
                .separator()
                .item(item("Close tab", Icon::X, Command::Close(Close::One)))
                .item(item(
                    "Close other tabs",
                    Icon::ListX,
                    Command::Close(Close::Others),
                ))
                .item(item(
                    "Close tabs to the right",
                    Icon::PanelRightClose,
                    Command::Close(Close::Right),
                ))
                .separator()
                .item(item("Reopen closed tab", Icon::RotateCcw, Command::Reopen))
        })
    }
}
