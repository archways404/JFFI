use super::*;

impl Tabs {
    // A moved tab lives in its new window. It does not go into closed history.
    fn release(&mut self, index: usize) {
        debug_assert_ne!(index, self.active);
        self.slots.remove(index);
        if index < self.active {
            self.active -= 1;
        }
        self.revision += 1;
        self.reveal(self.active);
    }
}

impl Explorer {
    pub(crate) fn update_window_caption(&mut self, w: &mut Window, cx: &Context<Self>) {
        if self.secondary || self.checking_profile() {
            return;
        }
        let peer = self.split.as_ref().filter(|_| self.right_active);
        let pane = peer.map_or(&*self, |other| other.read(cx));
        let page = if self.setting_up() {
            Some("Setup")
        } else if self.dashboard.open {
            Some("Dashboard")
        } else if self.storage.open {
            Some("Storage")
        } else if self.settings.open || self.drives.open {
            Some("Settings")
        } else if pane.at_home() {
            Some("Home")
        } else {
            None
        };
        // Changing the native caption also updates accessibility. Keep that
        // work out of ordinary scroll and animation frames.
        let key = (peer.map(Entity::entity_id), pane.generation, page);
        if self.caption == Some(key) {
            return;
        }
        let name = page.map_or_else(|| pane.tab_name(&pane.query), str::to_owned);
        if crate::test_profile() {
            w.set_window_title(&format!("{name} — JFFI (Test profile)"));
        } else {
            w.set_window_title(&format!("{name} — JFFI"));
        }
        self.caption = Some(key);
    }

    pub(crate) fn seed_tab(&mut self, tab: Tab) {
        self.query = tab.query;
        self.gallery = tab.gallery;
        self.back = tab.back;
        self.forward = tab.forward;
        // The first asynchronous roots refresh restores the view once the
        // new window knows which locations are still available.
        self.restoring = Some(tab.position);
    }

    fn current_tab(&self, position: Position) -> Tab {
        Tab {
            query: self.query.clone(),
            back: self.back.clone(),
            forward: self.forward.clone(),
            gallery: self.gallery,
            position,
        }
    }

    pub(crate) fn duplicate_current_tab(&self) -> Tab {
        let position = self
            .restoring
            .as_ref()
            .map_or_else(|| self.viewport_position(), Position::duplicate);
        self.current_tab(position)
    }

    fn show_window(&self, tab: Tab, cx: &mut Context<Self>) {
        let pending = open_explorer(self.engine.clone(), Some(tab), cx);
        cx.spawn(async move |this, cx| {
            if let Err(error) = pending.await {
                let _ = this.update(cx, |this, cx| {
                    this.error = Some(format!("Couldn’t open a window. {error}"));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn open_query_window(&self, query: Query, cx: &mut Context<Self>) {
        self.show_window(
            Tab {
                query,
                gallery: self.gallery,
                ..Default::default()
            },
            cx,
        );
    }

    pub(crate) fn new_window(&self, cx: &mut Context<Self>) {
        self.show_window(self.duplicate_current_tab(), cx);
    }

    pub(crate) fn open_entry_window(&self, index: usize, cx: &mut Context<Self>) {
        if let Some(tab) = self.folder_tab(index) {
            self.show_window(tab, cx);
        }
    }

    pub(super) fn move_tab_to_window(
        &mut self,
        target: TabTarget,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs_locked() || !self.tabs.multiple() || !self.tabs.accepts(target, cx.entity_id())
        {
            return;
        }
        let tab = self.tabs.slots[target.index].clone().unwrap_or_else(|| {
            let position = self
                .restoring
                .clone()
                .unwrap_or_else(|| self.current_position(self.actions.selected.clone()));
            self.current_tab(position)
        });
        let generation = self.generation;
        let pending = open_explorer(self.engine.clone(), Some(tab), cx);
        cx.spawn_in(w, async move |this, cx| {
            let opened = pending.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Err(error) = opened {
                    this.error = Some(format!("Couldn’t move the tab. {error}"));
                    cx.notify();
                    return;
                }
                // A window opens asynchronously. Never remove a different tab
                // or an edited view if the source changed in the meantime.
                if this.tabs_locked()
                    || generation != this.generation
                    || !this.tabs.accepts(target, cx.entity_id())
                {
                    return this.inform("Opened a copy because the original view changed", cx);
                }
                let Some(next) = this.tabs.survivor(target.index, Close::One) else {
                    return;
                };
                if this.tabs.active != next {
                    this.switch_tab(next, window, cx);
                }
                this.tabs.release(target.index);
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Close, Tab, Tabs};

    #[test]
    fn moving_tabs_keeps_the_correct_survivor_without_reopen_duplicates() {
        for active in 0..4 {
            for source in 0..4 {
                let mut tabs = Tabs::default();
                for index in 1..4 {
                    tabs.insert(index, Tab::default());
                }
                if active != 0 {
                    tabs.activate(active, Tab::default());
                }
                let next = tabs.survivor(source, Close::One).unwrap();
                if next != active {
                    tabs.activate(next, Tab::default());
                }
                let revision = tabs.revision;
                tabs.release(source);
                assert!(tabs.revision > revision);
                assert_eq!(tabs.count(), 3);
                assert!(tabs.closed.is_empty());
                assert_eq!(tabs.active, next - usize::from(source < next));
                assert!(tabs.slots[tabs.active].is_none());
                assert_eq!(tabs.slots.iter().flatten().count(), 2);
            }
        }
    }
}
