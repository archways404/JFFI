use super::*;
use crate::view::{icon, tool};
use gpui_component::{
    Disableable,
    menu::{DropdownMenu, PopupMenuItem},
};
use gpui_kit_assets::IconName as Icon;
use std::{collections::HashSet, ops::Range};

mod drag;
#[cfg(windows)]
mod live;
mod menu;
pub(crate) mod session;
mod windows;

type EntryKey = (i64, i64);
const CLOSED_LIMIT: usize = 10;

// Store only stable identities. Inactive tabs do not retain result pages, run
// queries or keep thumbnail workers alive.
#[derive(Default, Clone)]
pub(crate) struct Position {
    reveal: Option<actions::Reveal>,
    first_result: bool,
    first: usize,
    fraction: f32,
    cursor_visible: bool,
    top: Option<EntryKey>,
    cursor: Option<EntryKey>,
    selection: HashSet<EntryKey>,
    pub(crate) bookmarks: table::Bookmarks,
    anchor: Option<EntryKey>,
    through: usize,
    cursor_through: usize,
    #[cfg(windows)]
    live: Vec<live::Hint>,
}

impl Position {
    fn viewport(
        offset: f64,
        viewport: f64,
        height: f64,
        lines: table::Lines,
        cursor: Option<usize>,
    ) -> Self {
        let offset = offset.max(0.);
        let first = lines.first((offset / height).floor() as usize);
        let cursor_visible = cursor.is_some_and(|index| {
            let y = lines.line(index) as f64 * height - offset;
            y >= 0. && y + height <= viewport
        });
        Self {
            first,
            fraction: (offset % height / height) as f32,
            cursor_visible,
            ..Default::default()
        }
    }

    fn offset(first: usize, fraction: f32, lines: table::Lines, height: Pixels) -> Pixels {
        height * lines.line(first) + height * fraction
    }

    pub(crate) fn first_result() -> Self {
        Self {
            first_result: true,
            ..Default::default()
        }
    }

    pub(crate) fn saved(name: String) -> Self {
        Self {
            reveal: Some(actions::Reveal::Saved(name)),
            ..Default::default()
        }
    }

    pub(crate) fn indexed(root: i64, id: i64) -> Self {
        Self {
            reveal: Some(actions::Reveal::Indexed((root, id))),
            ..Default::default()
        }
    }

    pub(crate) fn for_history(mut self) -> Self {
        // An old Select All in a large folder should not retain millions of IDs.
        if self.selection.len() > 256 {
            let selected_cursor = self.cursor.filter(|id| self.selection.contains(id));
            self.selection = selected_cursor.into_iter().collect();
            self.anchor = selected_cursor;
            // Reopening need only load far enough to restore the retained
            // cursor and viewport, even if the old selection reached the end.
            self.through = self.cursor_through;
            self.bookmarks.retain_cursor(self.cursor);
            #[cfg(windows)]
            self.trim_live();
        } else if self.selection.capacity() > 512 {
            self.selection.shrink_to_fit();
        }
        self
    }

    // A duplicate opens at the same file, with an independent, empty selection.
    fn duplicate(&self) -> Self {
        Self {
            reveal: self.reveal.clone(),
            first: self.first,
            fraction: self.fraction,
            top: self.top,
            ..Default::default()
        }
    }

    pub fn count(&self, visible: usize) -> usize {
        // GPUI clamps a saved offset to the height of the first batch.
        // Include the viewport below it, even when the top item is the
        // last row of a batch or the window has grown since the last visit.
        (self.first + visible.max(1))
            .max(self.through)
            .div_ceil(PAGE)
            * PAGE
    }
}

#[derive(Default, Clone)]
pub(crate) struct Tab {
    query: Query,
    back: Vec<navigation::Visit>,
    forward: Vec<navigation::Visit>,
    position: Position,
    gallery: bool,
}

#[derive(Clone, Copy)]
enum Close {
    One,
    Others,
    Right,
}

struct ClosedTab {
    index: usize,
    tab: Tab,
}

// Drag gestures and open menus can outlive the order they were built for.
#[derive(Clone, Copy)]
struct TabTarget {
    pane: EntityId,
    revision: u64,
    index: usize,
}

pub(crate) struct Tabs {
    // The active slot lives in Explorer so existing commands share one target.
    slots: Vec<Option<Tab>>,
    active: usize,
    closed: Vec<ClosedTab>,
    revision: u64,
    strip: ScrollHandle,
    strip_size: std::cell::Cell<Option<(f32, f32)>>,
    reveal: std::cell::Cell<bool>,
    drag: std::cell::RefCell<Option<WeakEntity<drag::TabPreview>>>,
}

impl Default for Tabs {
    fn default() -> Self {
        Self {
            slots: vec![None],
            active: 0,
            closed: Vec::new(),
            revision: 0,
            strip: ScrollHandle::new(),
            strip_size: Default::default(),
            reveal: Default::default(),
            drag: Default::default(),
        }
    }
}

impl Tabs {
    pub(crate) fn active_index(&self) -> usize {
        self.active
    }

    pub fn count(&self) -> usize {
        self.slots.len()
    }
    pub fn multiple(&self) -> bool {
        self.slots.len() > 1
    }

    fn target(&self, pane: EntityId, index: usize) -> TabTarget {
        TabTarget {
            pane,
            revision: self.revision,
            index,
        }
    }

    fn accepts(&self, target: TabTarget, pane: EntityId) -> bool {
        target.pane == pane && target.revision == self.revision && target.index < self.count()
    }

    fn reveal(&self, index: usize) {
        self.reveal.set(true);
        self.strip.scroll_to_item(index);
    }

    fn insert(&mut self, index: usize, tab: Tab) -> usize {
        let index = index.min(self.count());
        self.slots.insert(index, Some(tab));
        if index <= self.active {
            self.active += 1;
        }
        self.revision += 1;
        index
    }

    fn activate(&mut self, index: usize, current: Tab) -> Tab {
        self.slots[self.active] = Some(current);
        self.active = index;
        self.reveal(index);
        self.slots[index].take().expect("inactive tab")
    }

    fn reorder(&mut self, from: usize, to: usize) -> bool {
        if from == to || from >= self.count() || to >= self.count() {
            return false;
        }
        // Move the empty slot with its tab. The running view, its selection and
        // any pending load stay in Explorer even when another tab crosses it.
        let start = from.min(to);
        let moved = &mut self.slots[start..=from.max(to)];
        if from < to {
            moved.rotate_left(1);
        } else {
            moved.rotate_right(1);
        }
        if let Some(active) = moved.iter().position(Option::is_none) {
            self.active = start + active;
        }
        self.revision += 1;
        self.reveal(to);
        true
    }

    fn keyboard_destination(&self, key: &Keystroke) -> Option<usize> {
        let m = key.modifiers;
        if !m.shift || !(m.control || m.platform) || m.alt {
            return None;
        }
        // Consume the shortcut at either end without wrapping into the file list.
        match key.key.as_str() {
            "pageup" => Some(self.active.saturating_sub(1)),
            "pagedown" => Some((self.active + 1).min(self.count() - 1)),
            _ => None,
        }
    }

    fn survivor(&self, index: usize, how: Close) -> Option<usize> {
        if index >= self.count() || !self.multiple() {
            return None;
        }
        match how {
            Close::One if index != self.active => Some(self.active),
            Close::One if index + 1 < self.count() => Some(index + 1),
            Close::One => Some(index - 1),
            Close::Others => Some(index),
            Close::Right if index + 1 < self.count() => Some(self.active.min(index)),
            Close::Right => None,
        }
    }

    fn forget(&mut self, range: Range<usize>) {
        debug_assert!(!range.contains(&self.active));
        if range.end <= self.active {
            self.active -= range.len();
        }
        // Close right to left so repeated reopen restores the original order.
        let keep = range.len().min(CLOSED_LIMIT);
        let discard = (self.closed.len() + keep).saturating_sub(CLOSED_LIMIT);
        self.closed.drain(..discard);
        let removed = range.clone().zip(self.slots.drain(range));
        for (index, slot) in removed.take(keep).rev() {
            let mut tab = slot.expect("only suspended tabs can be removed");
            tab.position = tab.position.for_history();
            self.closed.push(ClosedTab { index, tab });
        }
    }

    fn remove_closed(&mut self, index: usize, how: Close) {
        match how {
            Close::One => self.forget(index..index + 1),
            Close::Others => {
                self.forget(index + 1..self.count());
                self.forget(0..index);
            }
            Close::Right => self.forget(index + 1..self.count()),
        }
        self.revision += 1;
        self.reveal(self.active);
    }

    pub fn parked(&self) -> impl Iterator<Item = &Query> {
        self.slots
            .iter()
            .flatten()
            .chain(self.closed.iter().map(|saved| &saved.tab))
            .flat_map(|t| {
                std::iter::once(&t.query).chain(t.back.iter().chain(&t.forward).map(|v| &v.query))
            })
    }

    pub fn parked_mut(&mut self) -> impl Iterator<Item = &mut Query> {
        self.slots
            .iter_mut()
            .flatten()
            .chain(self.closed.iter_mut().map(|saved| &mut saved.tab))
            .flat_map(|t| {
                std::iter::once(&mut t.query).chain(
                    t.back
                        .iter_mut()
                        .chain(&mut t.forward)
                        .map(|v| &mut v.query),
                )
            })
    }
}

// Going up immediately after entering a folder should reveal that folder in
// the previous view, but a filtered parent is a different destination.
fn is_parent(previous: &Query, current: &Query) -> bool {
    if !previous.term.is_empty() || !previous.category.is_empty() {
        return false;
    }
    match (&previous.live, &current.live) {
        (Some(parent), Some(child)) => child.parent() == Some(parent.as_path()),
        (None, None) => {
            previous.root.is_some()
                && previous.root == current.root
                && current
                    .trail
                    .split_last()
                    .is_some_and(|(_, trail)| trail == previous.trail)
        }
        _ => false,
    }
}

// Keep the same file at the top when earlier rows are inserted or deleted.
// At the start of the folder, show new entries instead of scrolling past them.
fn restored_index(first: usize, top: Option<EntryKey>, rows: &[Entry]) -> usize {
    if first == 0 {
        return 0;
    }
    top.and_then(|id| rows.iter().position(|row| (row.root_id, row.id) == id))
        .unwrap_or_else(|| first.min(rows.len().saturating_sub(1)))
}

// Only the tabs scroll. The add button follows the last visible tab,
// with the optional picker beside it.
struct StripLayout {
    tab: f32,
    strip: f32,
    inset: f32,
    picker: bool,
}

const TAB_MIN: f32 = 108.;
const TAB_MAX: f32 = 130.;
const TAB_GAP: f32 = 4.;
const STRIP_INSET: f32 = 14.;
const STRIP_BUTTON: f32 = 32.;
const CLOSE_SIZE: f32 = 22.;

fn tab_label(name: SharedString, expand: bool) -> Div {
    let label = || div().truncate().text_ellipsis_middle().child(name.clone());
    let slot = div().relative().flex_1().min_w_0();
    if !expand {
        return slot.child(label());
    }

    // Hover changes painting before layout. Keep the close button's hit
    // area fixed and let the resting label extend over the hidden button.
    slot.child(label().invisible().group_hover("tab", |s| s.visible()))
        .child(
            label()
                .absolute()
                .top_0()
                .left_0()
                .right(ui(-CLOSE_SIZE))
                .group_hover("tab", |s| s.invisible()),
        )
}

impl StripLayout {
    fn fit(width: f32, count: usize, split: bool) -> Self {
        let n = count.max(1) as f32;
        // The narrowest split panes still need an add button, a tab picker
        // and a readable label beside the window controls.
        let inset = if width < 210. { 6. } else { STRIP_INSET };
        let button = STRIP_BUTTON + TAB_GAP;
        // Prefer visible destinations in split panes. Short text-only tabs
        // can fit without a picker when all the folders are already in view.
        let min = if split { 86. } else { TAB_MIN };
        let required = 2. * inset + button + n * min + (n - 1.) * TAB_GAP;
        let picker = (!split && count >= 3) || (count > 1 && width < required);
        let buttons = if picker { 2. } else { 1. };
        let available = (width - 2. * inset - buttons * button).max(1.);
        // Fit a whole number of tabs. A clipped folder icon next to the
        // add button is hard to distinguish from another button.
        let visible = ((available + TAB_GAP) / (min + TAB_GAP))
            .floor()
            .clamp(1., n);
        let gaps = (visible - 1.) * TAB_GAP;
        let tab = ((available - gaps) / visible).floor().min(TAB_MAX);
        Self {
            tab,
            strip: visible * tab + gaps,
            inset,
            picker,
        }
    }
}

impl Explorer {
    // The title bar and sidebar can target the other pane even while its own
    // tab strip is hidden by a modal editor.
    fn tabs_locked(&self) -> bool {
        self.edit.is_some() || self.renaming_many() || self.preview_open()
    }

    fn can_insert_tab(&self, query: &Query) -> bool {
        !self.tabs_locked() && (!self.roots.is_empty() || query.live.is_some())
    }

    pub(crate) fn take_position(&mut self) -> Position {
        if let Some(position) = self.restoring.take() {
            return position;
        }
        let selection = std::mem::take(&mut self.actions.selected);
        let position = self.current_position(selection);
        #[cfg(windows)]
        let position = if self.query.browsing() {
            let mut position = position;
            position.capture_live(&self.rows, self.selected);
            position
        } else {
            position
        };
        self.actions.anchor = None;
        position
    }

    fn viewport_position(&self) -> Position {
        let scroll = self.scroll.0.borrow();
        let scroll = &scroll.base_handle;
        let mut position = Position::viewport(
            -scroll.offset().y.to_f64(),
            scroll.bounds().size.height.to_f64(),
            f64::from(self.listing_height()),
            self.listing_lines(),
            self.selected.and_then(|i| self.local_row(i)),
        );
        position.top = self
            .rows
            .get(self.window_range().start + position.first)
            .map(|row| (row.root_id, row.id));
        position
    }

    pub(crate) fn rename_position(&mut self, next: usize) -> Position {
        let mut position = self.viewport_position();
        let next = next.saturating_sub(self.window_range().start);
        if self.query.searching() || self.query.browsing() {
            position.through = next + 2;
            return position;
        }
        // Reload only a few pages around the next item, even if the user
        // reached it by scrolling through thousands of earlier rows.
        let columns = self.gallery_cols.max(1);
        let target = self.query.offset + next;
        let offset = target.saturating_sub(2 * PAGE) / columns * columns;
        position.first = (self.query.offset + position.first).saturating_sub(offset);
        position.through = target - offset + PAGE;
        if position.first >= position.through {
            position.first = target - offset;
            position.fraction = 0.;
            position.top = None;
        }
        self.query.offset = offset;
        position
    }

    fn current_position(&self, selection: HashSet<EntryKey>) -> Position {
        let cursor = self
            .selected
            .and_then(|i| self.rows.get(i))
            .map(|r| (r.root_id, r.id));
        let cursor_through = self
            .selected
            .and_then(|i| self.local_row(i))
            .map_or(0, |i| i + 1);
        let through = if selection.is_empty() {
            0
        } else {
            self.rows[self.window_range()]
                .iter()
                .rposition(|r| selection.contains(&(r.root_id, r.id)))
                .map_or(0, |i| i + 1)
        }
        .max(cursor_through);
        Position {
            cursor,
            through,
            cursor_through,
            bookmarks: self.bookmarks(&selection),
            selection,
            anchor: self.actions.anchor,
            ..self.viewport_position()
        }
    }

    pub(crate) fn reload_in_place(&mut self, cx: &mut Context<Self>) {
        let position = self.take_position();
        self.load_at(false, position, cx);
    }

    fn take_tab(&mut self) -> Tab {
        Tab {
            query: std::mem::take(&mut self.query),
            back: std::mem::take(&mut self.back),
            forward: std::mem::take(&mut self.forward),
            gallery: self.gallery,
            position: self.take_position(),
        }
    }

    pub(crate) fn restore_position(&mut self, mut position: Position, cx: &mut Context<Self>) {
        self.smooth.cancel_files();
        if position.first_result && !self.rows.is_empty() {
            self.select_row(0, false, false);
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            return;
        }
        if let Some(target) = position.reveal {
            self.apply_folder_selection(actions::FolderSelection::Reveal(target), cx);
            return;
        }
        if position.through > 0 || !self.page_keys.pins.empty() {
            let keys = self
                .rows
                .iter()
                .map(|r| (r.root_id, r.id))
                .collect::<HashSet<_>>();
            #[cfg(windows)]
            if self.query.browsing() {
                position.restore_live(&self.rows, &keys);
            }
            position.selection.retain(|key| keys.contains(key));
            self.actions.selected = position.selection;
            self.actions.anchor = position.anchor.filter(|key| keys.contains(key));
            self.selected = self
                .rows
                .iter()
                .position(|r| Some((r.root_id, r.id)) == position.cursor);
        }
        let first = restored_index(
            position.first,
            position.top,
            &self.rows[self.window_range()],
        );
        // Preserve the partially visible top row. Rounding it up to a full
        // row would clip the last item when returning to the bottom.
        self.gallery_cols = self.listing_columns();
        let height = px(self.listing_height());
        let offset = Position::offset(first, position.fraction, self.listing_lines(), height);
        let mut state = self.scroll.0.borrow_mut();
        state.deferred_scroll_to_item = None;
        state.base_handle.set_offset(point(px(0.), -offset));
        drop(state);
        // A tab strip, pane width, or row density can change while away.
        // Only bring the cursor into view if the user left it visible.
        if position.cursor_visible
            && let Some(index) = self.selected
        {
            self.scroll_to_row(index, ScrollStrategy::Nearest);
        }
    }

    fn switch_tab(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.tabs_locked() || index >= self.tabs.slots.len() || index == self.tabs.active {
            return;
        }
        let current = self.take_tab();
        let mut next = self.tabs.activate(index, current);
        let valid =
            |q: &Query| q.live.is_some() || self.roots.iter().any(|r| Some(r.root_id) == q.root);
        next.back.retain(|v| valid(&v.query));
        next.forward.retain(|v| valid(&v.query));
        if !valid(&next.query) {
            next.query = Query {
                root: self.roots.first().map(|r| r.root_id),
                ..Default::default()
            };
            next.position = Position::default();
        }
        self.query = next.query;
        self.back = next.back;
        self.forward = next.forward;
        self.gallery = next.gallery;
        self.search.update(cx, |input, cx| {
            input.set_value(self.query.term.as_str().to_owned(), w, cx)
        });
        self.focus.focus(w, cx);
        self.load_at(false, next.position, cx);
    }

    fn insert_tab(&mut self, tab: Tab, w: &mut Window, cx: &mut Context<Self>) {
        self.insert_tab_at(self.tabs.active + 1, tab, w, cx);
    }

    fn insert_tab_at(&mut self, index: usize, tab: Tab, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_insert_tab(&tab.query) {
            return;
        }
        let index = self.tabs.insert(index, tab);
        self.switch_tab(index, w, cx);
    }

    pub(crate) fn duplicate_tab(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.duplicate_tab_at(self.tabs.active, w, cx);
    }

    fn duplicate_tab_at(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.tabs_locked() {
            return;
        }
        let Some(slot) = self.tabs.slots.get(index) else {
            return;
        };
        let tab = if let Some(tab) = slot {
            Tab {
                query: tab.query.clone(),
                back: tab.back.clone(),
                forward: tab.forward.clone(),
                gallery: tab.gallery,
                position: tab.position.duplicate(),
            }
        } else {
            self.duplicate_current_tab()
        };
        self.insert_tab_at(index + 1, tab, w, cx);
    }

    fn can_reopen_tab(&self) -> bool {
        self.tabs
            .closed
            .last()
            .is_some_and(|closed| self.can_insert_tab(&closed.tab.query))
    }

    fn reopen_tab(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.can_reopen_tab()
            && let Some(closed) = self.tabs.closed.pop()
        {
            self.insert_tab_at(closed.index, closed.tab, w, cx);
        }
    }

    pub(crate) fn open_entry_tab(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.folder_tab(i) {
            self.leave_settings(cx);
            self.insert_tab(tab, w, cx);
        }
    }

    fn folder_tab(&self, i: usize) -> Option<Tab> {
        let row = self.rows.get(i)?;
        if row.kind != "directory" {
            return self.query.searching().then(|| Tab {
                query: Query {
                    root: Some(row.root_id),
                    trail: row.trail.clone(),
                    include_offline: self.query.include_offline,
                    matching: self.query.matching,
                    ..Default::default()
                },
                position: Position::indexed(row.root_id, row.id),
                gallery: self.gallery,
                ..Default::default()
            });
        }
        let query = if let Some(path) = self.live_path(row) {
            Query {
                live: Some(path),
                ..Default::default()
            }
        } else {
            let mut trail = if self.query.searching() {
                row.trail.clone()
            } else {
                self.query.trail.clone()
            };
            trail.push(Folder {
                id: row.id,
                name: row.name.clone(),
            });
            Query {
                root: Some(row.root_id),
                trail,
                ..Default::default()
            }
        };
        Some(Tab {
            query,
            gallery: self.gallery,
            ..Default::default()
        })
    }

    pub(crate) fn open_local_tab(
        &mut self,
        folder: std::path::PathBuf,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_query_tab(
            Query {
                live: Some(folder),
                ..Default::default()
            },
            w,
            cx,
        );
    }

    pub(crate) fn open_folder_tab(
        &mut self,
        root: i64,
        trail: Vec<Folder>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_query_tab(
            Query {
                root: Some(root),
                trail,
                ..Default::default()
            },
            w,
            cx,
        );
    }

    pub(crate) fn open_query_tab(&mut self, query: Query, w: &mut Window, cx: &mut Context<Self>) {
        self.leave_settings(cx);
        self.insert_tab(
            Tab {
                query,
                gallery: self.gallery,
                ..Default::default()
            },
            w,
            cx,
        );
    }

    fn close_tabs(&mut self, i: usize, how: Close, w: &mut Window, cx: &mut Context<Self>) {
        if self.tabs_locked() {
            return;
        }
        let Some(survivor) = self.tabs.survivor(i, how) else {
            return;
        };
        if survivor != self.tabs.active {
            self.switch_tab(survivor, w, cx);
        }
        self.tabs.remove_closed(i, how);
        cx.notify();
    }

    pub(crate) fn tab_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        let m = key.modifiers;
        if key.key == "escape" && self.dragging_tab(cx).is_some() {
            return cx.stop_active_drag(w);
        }
        if self.tabs_locked() {
            return false;
        }
        let count = self.tabs.slots.len();
        let active = self.tabs.active;
        if let Some(to) = self.tabs.keyboard_destination(key) {
            if self.tabs.reorder(active, to) {
                cx.notify();
            }
            return true;
        }
        if !(m.control || m.platform) || m.alt {
            return false;
        }
        match key.key.as_str() {
            "t" if !event.is_held && m.shift => self.reopen_tab(w, cx),
            "t" if !event.is_held => self.duplicate_tab(w, cx),
            "w" if !event.is_held && !m.shift => self.close_tabs(active, Close::One, w, cx),
            "tab" => self.switch_tab(
                (active + if m.shift { count - 1 } else { 1 }) % count,
                w,
                cx,
            ),
            "enter" if self.focus.is_focused(w) => {
                if !event.is_held
                    && let Some(i) = self.selected
                {
                    if m.shift {
                        self.open_entry_window(i, cx);
                    } else {
                        self.open_entry_tab(i, w, cx);
                    }
                }
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn go_up(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.query.term.is_empty()
            || !self.query.category.is_empty()
            || self
                .back
                .last()
                .is_some_and(|visit| is_parent(&visit.query, &self.query))
        {
            self.go_history(false, w, cx);
        } else if let Some(path) = self.query.live.as_deref().and_then(std::path::Path::parent) {
            self.visit(path.to_owned(), w, cx);
        } else if let Some(root) = self.query.root {
            let mut trail = self.query.trail.clone();
            if trail.pop().is_some() {
                self.navigate(root, trail, w, cx);
            }
        }
    }

    fn tab_name(&self, query: &Query) -> String {
        if query.searching() {
            if query.term.is_empty() {
                crate::view::category_info(query.category).0.to_owned()
            } else {
                query.term.as_str().to_owned()
            }
        } else if let Some(path) = &query.live {
            self.drives.path_name(path).into_owned()
        } else if let Some(folder) = query.trail.last() {
            folder.name.clone()
        } else {
            self.roots
                .iter()
                .find(|r| Some(r.root_id) == query.root)
                .map_or_else(
                    || "Files".to_owned(),
                    |r| {
                        self.drives
                            .path_name(std::path::Path::new(&r.path))
                            .into_owned()
                    },
                )
        }
    }

    fn tab_picker(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let owner = cx.weak_entity();
        tool("tab-picker", Icon::ChevronDown, "All tabs")
            .disabled(self.tabs_locked())
            .dropdown_menu(move |mut menu, window, cx| {
                let Some(entity) = owner.upgrade() else {
                    return menu;
                };
                let pane = entity.read(cx);
                menu = menu.scrollable(true).max_h(ui(350.) * window.rem_size());
                for (i, slot) in pane.tabs.slots.iter().enumerate() {
                    let query = slot.as_ref().map_or(&pane.query, |t| &t.query);
                    let title = pane.tab_name(query);
                    let parent = if query.searching() {
                        None
                    } else if let Some(path) = &query.live {
                        path.parent()
                            .map(|dir| pane.drives.path_name(dir).into_owned())
                    } else {
                        query.trail.iter().rev().nth(1).map(|d| d.name.clone())
                    };
                    let label =
                        parent.map_or_else(|| title.clone(), |p| format!("{title}  ·  {p}"));
                    let target = pane.tabs.target(entity.entity_id(), i);
                    let view = owner.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(i == pane.tabs.active)
                            .on_click(move |_, w, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    if this.tabs.accepts(target, cx.entity_id()) {
                                        this.switch_tab(target.index, w, cx);
                                        this.tabs.reveal(target.index);
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
                menu
            })
    }

    pub(crate) fn tab_strip(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let layout = StripLayout::fit(width, self.tabs.count(), self.in_split());
        let p = self.palette();
        let locked = self.tabs_locked();
        let draggable = self.tabs.multiple() && !locked;
        let dragging = self.dragging_tab(cx);
        // GPUI needs scroll overflow for scroll_to_item during layout. Give it
        // the reveal frame, then resume custom wheel handling on the same handle.
        let zoom = self.settings.zoom;
        let size = (zoom.scale(layout.strip), zoom.scale(layout.tab));
        if self.tabs.strip_size.replace(Some(size)) != Some(size) && dragging.is_none() {
            self.tabs.reveal(self.tabs.active);
        }
        let reveal = self.tabs.reveal.take();
        let mut strip = div()
            .when(reveal, |el| {
                el.on_children_prepainted(|_, window, _| window.request_animation_frame())
            })
            .id("tabs")
            .role(Role::TabList)
            .aria_label("Folder tabs")
            .flex()
            .w(ui(layout.strip))
            .min_w_0()
            .gap_1()
            .track_scroll(&self.tabs.strip)
            .when(draggable, |el| self.tab_drop_target(el, cx))
            .map(|el| {
                if reveal {
                    self.smooth.reset("tabs");
                    el.overflow_x_scroll()
                } else {
                    self.smooth
                        .bind("tabs", Axis::Horizontal, el, self.tabs.strip.clone(), cx)
                }
            });
        for (i, slot) in self.tabs.slots.iter().enumerate() {
            let query = slot.as_ref().map_or(&self.query, |t| &t.query);
            let target = self.tabs.target(cx.entity_id(), i);
            let active = self.tabs.active == i;
            let name = self.tab_name(query);
            let tip = if query.searching() {
                format!("Search · {name}")
            } else if let Some(path) = &query.live {
                path.display().to_string()
            } else {
                let mut path = self
                    .roots
                    .iter()
                    .find(|r| Some(r.root_id) == query.root)
                    .map(|r| std::path::PathBuf::from(&r.path))
                    .unwrap_or_default();
                path.extend(query.trail.iter().map(|f| &f.name));
                path.to_string_lossy().into_owned()
            };
            let name = SharedString::from(name);
            let glyph = if query.searching() {
                Icon::Search
            } else if query.live.is_none()
                && query.trail.is_empty()
                && self.roots.iter().any(|root| {
                    Some(root.root_id) == query.root
                        && self.drives.drive_title(&root.path).is_some()
                })
            {
                Icon::HardDrive
            } else {
                Icon::Folder
            };
            let tab = div()
                .id(("tab", i))
                .role(Role::Tab)
                .aria_label(name.clone())
                .aria_selected(active)
                .aria_position_in_set(i + 1)
                .aria_size_of_set(self.tabs.count())
                .when(active && draggable, |s| {
                    s.aria_keyshortcuts("Control+Shift+PageUp Control+Shift+PageDown")
                })
                .group("tab")
                .flex()
                .items_center()
                .gap(ui(5.))
                .h(ui(32.))
                .w(ui(layout.tab))
                .flex_shrink_0()
                .overflow_hidden()
                .pl(ui(7.))
                .pr(ui(3.))
                .rounded_md()
                .text_color(rgb(if active { p.text } else { p.muted }))
                .border_1()
                .border_color(gpui::transparent_black())
                .when(active, |s| {
                    s.bg(rgba((p.accent << 8) | 0x1c))
                        .border_color(rgba((p.accent << 8) | 0x50))
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!locked, |s| s.cursor_pointer())
                .when(!locked && !active, |s| {
                    s.hover(move |s| s.bg(rgba((p.text << 8) | 0x10)))
                })
                .when(dragging == Some(i), |s| s.opacity(0.42))
                .when(draggable, |s| {
                    self.tab_drag_source(s, target, name.clone(), glyph, cx)
                })
                .when(layout.tab >= TAB_MIN, |s| {
                    s.child(if glyph == Icon::Folder {
                        self.settings
                            .folder_icon
                            .resolve(&name)
                            .art(p, 16.)
                            .flex_shrink_0()
                            .into_any_element()
                    } else {
                        icon(glyph, if active { p.accent } else { p.muted }).into_any_element()
                    })
                })
                .child(tab_label(name, draggable && !active))
                .when(draggable, |s| {
                    s.child(
                        div()
                            .id(("close-tab", i))
                            .size(ui(CLOSE_SIZE))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .role(Role::Button)
                            .aria_label("Close tab")
                            .rounded_md()
                            .hover(move |s| s.bg(rgba((p.text << 8) | 0x20)))
                            // Keep the button interactive for accessibility actions
                            // and clicks arriving before the first hover frame.
                            .child(
                                div()
                                    .when(!active, |s| {
                                        s.invisible().group_hover("tab", |s| s.visible())
                                    })
                                    .child(icon(Icon::X, p.muted)),
                            )
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.close_tabs(i, Close::One, w, cx);
                            })),
                    )
                })
                .tooltip(move |w, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                })
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _, w, cx| this.close_tabs(i, Close::One, w, cx)),
                )
                .on_click(cx.listener(move |this, _, w, cx| this.switch_tab(i, w, cx)));
            strip = strip.child(self.tab_context(tab, target, cx));
        }
        div()
            .relative()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(ui(TAB_GAP))
            .px(ui(layout.inset))
            .h(ui(40.))
            .text_size(ui(13.))
            .when(locked, |row| {
                row.on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .on_mouse_down(MouseButton::Middle, |_, w, _| w.prevent_default())
            })
            .child(strip)
            .child(self.new_tab_button(cx))
            .when(layout.picker, |row| row.child(self.tab_picker(cx)))
            .when_some(dragging, |row, i| row.child(self.tab_marker(i, cx)))
    }

    fn new_tab_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        tool("new-tab", Icon::Plus, "New tab (Ctrl+T)")
            .disabled(!self.can_insert_tab(&self.query))
            .on_click(cx.listener(|this, _, w, cx| this.duplicate_tab(w, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::{CLOSED_LIMIT, Close, EntityId, Keystroke, Position, Tab, Tabs, restored_index};

    #[test]
    fn tab_strip_bounds_leave_space_for_add_and_picker_buttons() {
        for split in [true, false] {
            for width in [154., 198., 210., 264., 284., 312., 418., 610., 890., 1720.] {
                for n in 1..=48 {
                    let layout = super::StripLayout::fit(width, n, split);
                    let controls = 2. * layout.inset + if layout.picker { 72. } else { 36. };
                    assert!(layout.strip + controls <= width);
                    assert!(layout.tab >= 70.);
                    assert!(layout.tab <= super::TAB_MAX);
                    let visible = (layout.strip + 4.) / (layout.tab + 4.);
                    assert_eq!(visible, visible.floor());
                    if layout.tab * n as f32 > layout.strip {
                        assert!(layout.picker);
                    }
                }
            }
        }
        let destinations = super::StripLayout::fit(338., 3, true);
        assert!(!destinations.picker);
        assert_eq!(
            destinations.strip,
            3. * destinations.tab + 2. * super::TAB_GAP
        );
        assert!(super::StripLayout::fit(990., 2, false).strip <= 264.);
        let crowded = super::StripLayout::fit(455., 8, false);
        assert!(crowded.picker);
        assert_eq!(crowded.strip, 3. * crowded.tab + 2. * super::TAB_GAP);
    }

    #[test]
    fn history_and_duplicate_keep_the_fractional_top_row_above_the_last_file() {
        // The last file is fully visible at the bottom of a 554px viewport.
        let position =
            Position::viewport(1282., 554., 36., crate::table::Lines::new(0, 1), Some(50));
        assert_eq!(position.first, 35);
        assert!(position.cursor_visible);
        for copy in [position.duplicate(), position.for_history()] {
            let offset = Position::offset(
                copy.first,
                copy.fraction,
                crate::table::Lines::new(0, 1),
                gpui::px(36.),
            );
            assert_eq!(offset, gpui::px(1282.));
        }
    }

    #[test]
    fn gallery_restores_only_a_previously_visible_cursor_and_scales_the_inset() {
        let at = |cursor| {
            Position::viewport(
                385.,
                385.,
                154.,
                crate::table::Lines::new(0, 5),
                Some(cursor),
            )
        };
        assert!(!at(11).cursor_visible);
        assert!(at(17).cursor_visible);
        assert!(at(24).cursor_visible);
        assert!(!at(25).cursor_visible);
        let saved = at(17);
        assert_eq!(saved.first, 10);
        assert_eq!(
            Position::offset(
                saved.first,
                saved.fraction,
                crate::table::Lines::new(0, 3),
                gpui::px(114.)
            ),
            gpui::px(399.)
        );
    }

    fn numbered(count: usize, active: usize) -> Tabs {
        let mut tabs = Tabs::default();
        for i in 0..count {
            if i != active {
                let mut tab = Tab::default();
                tab.query.term = i.to_string().into();
                tab.position.first = i * 100;
                tab.gallery = i.is_multiple_of(2);
                tabs.insert(i, tab);
            }
        }
        tabs.reveal.set(false);
        tabs
    }

    fn order(tabs: &Tabs, active: usize) -> Vec<usize> {
        assert_eq!(tabs.slots.iter().filter(|s| s.is_none()).count(), 1);
        assert!(tabs.slots[tabs.active].is_none());
        tabs.slots
            .iter()
            .map(|slot| {
                slot.as_ref()
                    .map_or(active, |tab| tab.query.term.as_str().parse().unwrap())
            })
            .collect()
    }

    #[test]
    fn reordering_preserves_every_live_and_suspended_view() {
        for active in 0..5 {
            for from in 0..5 {
                for to in 0..5 {
                    let mut tabs = numbered(5, active);
                    let mut expected: Vec<_> = (0..5).collect();
                    let moved = expected.remove(from);
                    expected.insert(to, moved);
                    assert_eq!(tabs.reorder(from, to), from != to);
                    assert_eq!(order(&tabs, active), expected);
                    assert_eq!(tabs.reveal.get(), from != to);
                    assert!(tabs.closed.is_empty());
                    for tab in tabs.slots.iter().flatten() {
                        let id: usize = tab.query.term.as_str().parse().unwrap();
                        assert_eq!(tab.position.first, id * 100);
                        assert_eq!(tab.gallery, id.is_multiple_of(2));
                    }
                }
            }
        }
    }

    #[test]
    fn keyboard_moves_are_one_slot_and_do_not_steal_file_paging() {
        let to =
            |active, key| numbered(4, active).keyboard_destination(&Keystroke::parse(key).unwrap());
        assert_eq!(to(2, "ctrl-shift-pageup"), Some(1));
        assert_eq!(to(2, "ctrl-shift-pagedown"), Some(3));
        assert_eq!(to(0, "ctrl-shift-pageup"), Some(0));
        assert_eq!(to(3, "ctrl-shift-pagedown"), Some(3));
        assert_eq!(to(2, "cmd-shift-pageup"), Some(1));
        for key in [
            "pageup",
            "shift-pagedown",
            "ctrl-pageup",
            "ctrl-shift-alt-pageup",
            "ctrl-shift-tab",
        ] {
            assert_eq!(to(2, key), None);
        }
    }

    #[test]
    fn stale_targets_and_other_panes_cannot_reorder_or_close_a_different_tab() {
        let pane = EntityId::from(1u64);
        let mut tabs = numbered(3, 0);
        let target = tabs.target(pane, 1);
        assert!(tabs.accepts(target, pane));
        assert!(!tabs.accepts(target, EntityId::from(2u64)));
        assert!(!tabs.accepts(tabs.target(pane, 3), pane));
        assert!(!tabs.reorder(0, 3));
        assert!(!tabs.reorder(3, 0));
        assert!(tabs.accepts(target, pane));
        assert!(tabs.reorder(1, 0));
        assert!(!tabs.accepts(target, pane));
        let target = tabs.target(pane, 0);
        tabs.remove_closed(2, Close::One);
        assert!(!tabs.accepts(target, pane));
        let target = tabs.target(pane, 0);
        tabs.insert(1, Tab::default());
        assert!(!tabs.accepts(target, pane));
    }

    #[test]
    fn bulk_close_switches_only_when_necessary_and_reopens_in_order() {
        for how in [Close::Others, Close::Right] {
            for active in 0..5 {
                let mut tabs = numbered(5, active);
                let survivor = tabs.survivor(2, how).unwrap();
                let mut live = Tab::default();
                live.query.term = active.to_string().into();
                if survivor != active {
                    live = tabs.activate(survivor, live);
                }
                tabs.remove_closed(2, how);
                match how {
                    Close::Others => {
                        assert_eq!(survivor, 2);
                        assert_eq!(order(&tabs, survivor), [2]);
                    }
                    Close::Right => {
                        assert_eq!(survivor, active.min(2));
                        assert_eq!(order(&tabs, survivor), [0, 1, 2]);
                    }
                    Close::One => unreachable!(),
                }
                while let Some(closed) = tabs.closed.pop() {
                    let i = tabs.insert(closed.index, closed.tab);
                    live = tabs.activate(i, live);
                }
                assert_eq!(
                    order(&tabs, live.query.term.as_str().parse().unwrap()),
                    [0, 1, 2, 3, 4]
                );
            }
        }
    }

    #[test]
    fn close_guards_the_last_tab_and_chooses_a_neighbor() {
        let tabs = Tabs::default();
        for how in [Close::One, Close::Others, Close::Right] {
            assert_eq!(tabs.survivor(0, how), None);
            assert_eq!(numbered(3, 0).survivor(3, how), None);
        }
        assert_eq!(numbered(3, 0).survivor(2, Close::Right), None);
        assert_eq!(numbered(3, 0).survivor(1, Close::One), Some(0));
        assert_eq!(numbered(3, 1).survivor(1, Close::One), Some(2));
        assert_eq!(numbered(3, 2).survivor(2, Close::One), Some(1));
    }

    #[test]
    fn bulk_close_bounds_history_and_duplicate_does_not_clone_a_large_selection() {
        let mut tabs = numbered(CLOSED_LIMIT + 5, 0);
        let position = &mut tabs.slots[1].as_mut().unwrap().position;
        position.top = Some((9, 100));
        position.cursor = Some((9, 101));
        position.cursor_through = 102;
        position.through = 10_000;
        position.selection = (0..10_000).map(|i| (9, i)).collect();
        let copy = position.duplicate();
        assert_eq!(copy.first, 100);
        assert_eq!(copy.top, position.top);
        assert!(copy.selection.is_empty());
        assert_eq!(position.selection.len(), 10_000);
        tabs.remove_closed(0, Close::Right);
        assert_eq!(tabs.closed.len(), CLOSED_LIMIT);
        let next = tabs.closed.last().unwrap();
        assert_eq!(next.index, 1);
        assert_eq!(next.tab.position.selection, [(9, 101)].into());
        assert_eq!(next.tab.position.count(16), 200);
    }

    #[test]
    fn refresh_tracks_the_visible_file_and_clamps_after_deletion() {
        let rows = [1, 2, 3, 4].map(|id| {
            serde_json::from_value(serde_json::json!({
                "rootId": 9, "id": id, "name": id.to_string(), "category": "other", "kind": "file"
            }))
            .unwrap()
        });
        assert_eq!(restored_index(1, Some((9, 3)), &rows), 2);
        assert_eq!(restored_index(3, Some((9, 3)), &rows[1..]), 1);
        assert_eq!(restored_index(0, Some((9, 3)), &rows), 0);
        assert_eq!(restored_index(2, Some((8, 1)), &rows), 2);
        assert_eq!(restored_index(3, Some((9, 4)), &rows[..2]), 1);
        assert_eq!(restored_index(3, Some((9, 4)), &[]), 0);
    }

    #[test]
    fn up_restores_only_the_direct_unfiltered_parent() {
        let mut parent = super::Query {
            root: Some(1),
            ..Default::default()
        };
        let mut child = parent.clone();
        child.trail.push(super::Folder {
            id: 3,
            name: "child".into(),
        });
        assert!(super::is_parent(&parent, &child));
        parent.category = "images";
        assert!(!super::is_parent(&parent, &child));
        parent.category = "";
        parent.root = Some(2);
        assert!(!super::is_parent(&parent, &child));
        parent.live = Some("parent".into());
        child.live = Some("parent/child".into());
        assert!(super::is_parent(&parent, &child));
        child.live = Some("parent/child/deeper".into());
        assert!(!super::is_parent(&parent, &child));
    }

    #[test]
    fn history_bounds_large_selections_without_selecting_a_toggled_off_cursor() {
        let selection = (1..=300).map(|id| (3, id)).collect();
        let mut position = Position {
            cursor: Some((3, 10)),
            selection,
            ..Default::default()
        };
        assert_eq!(position.clone().for_history().selection.len(), 1);
        position.selection.remove(&(3, 10));
        assert!(position.for_history().selection.is_empty());
    }
    #[test]
    fn closing_neighbors_keeps_the_active_slot_and_reopen_order() {
        let mut tabs = Tabs::default();
        let make = |name: &str| {
            let mut tab = Tab::default();
            tab.query.term = name.into();
            tab
        };
        tabs.slots.push(Some(make("second")));
        tabs.slots.push(Some(make("third")));
        let selected = tabs.activate(1, make("first"));
        assert_eq!(selected.query.term.as_str(), "second");
        tabs.remove_closed(0, Close::One);
        assert!(tabs.slots[0].is_none());
        tabs.remove_closed(1, Close::One);
        assert_eq!(tabs.closed.pop().unwrap().tab.query.term.as_str(), "third");
        assert_eq!(tabs.closed.pop().unwrap().tab.query.term.as_str(), "first");
    }
    #[test]
    fn restore_loads_only_pages_needed_for_the_view_and_selection() {
        assert_eq!(Position::default().count(0), 100);
        assert_eq!(Position::default().count(134), 200);
        let edge = Position {
            first: 299,
            fraction: 0.25,
            ..Default::default()
        };
        assert_eq!(edge.count(16), 400);
        assert_eq!(edge.duplicate().count(116), 500);
        assert_eq!(
            Position {
                first: 100,
                ..Default::default()
            }
            .count(16),
            200
        );
        assert_eq!(
            Position {
                first: 5,
                through: 241,
                ..Default::default()
            }
            .count(16),
            300
        );
    }
}
