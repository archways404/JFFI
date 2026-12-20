mod background;
mod bulk;
mod cursor;
mod history;
#[cfg(windows)]
mod live;
mod marquee;
#[cfg(windows)]
pub(crate) use live::{create_live, valid_name};
#[cfg(windows)]
mod paths;
mod peer;
mod queue;
#[cfg(windows)]
mod shell;
mod transfer;
mod typeahead;

use super::*;
use crate::indexed_path::{IndexedPath, checked_path};
pub(crate) use cursor::Follow;
use cursor::{Cursor, Rank};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use history::Direction;
pub(crate) use history::Item as ItemReceipt;
use std::collections::HashSet;
use transfer::{Job, Source};

type Key = (i64, i64);

pub(crate) fn key(row: &Entry) -> Key {
    (row.root_id, row.id)
}

const TRASH: &str = if cfg!(windows) {
    "Recycle Bin"
} else {
    "Trash"
};

#[derive(Default)]
pub(crate) struct FileActions {
    queue: queue::Queue,
    bulk: Option<bulk::Editor>,
    history: history::History,
    pub(crate) selected: HashSet<Key>,
    pub(crate) summary: std::cell::OnceCell<crate::preview::SelectionSummary>,
    typeahead: typeahead::TypeAhead,
    press: Option<marquee::Press>,
    marquee: Option<marquee::Marquee>,
    pub(crate) anchor: Option<Key>,
    clipboard: Option<Clipboard>,
    #[cfg(windows)]
    cut: Option<(u32, HashSet<Key>)>,
    #[cfg(windows)]
    path_request: u64,
    menu: Option<OpenMenu>,
}

impl FileActions {
    pub(crate) fn record_creation(&mut self, item: Option<ItemReceipt>) {
        self.history
            .finish_items(history::Kind::Create, None, std::iter::once((true, item)));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuScope {
    Folder,
    Selection,
}

struct OpenMenu {
    position: Point<Pixels>,
    popup: Entity<PopupMenu>,
    scope: MenuScope,
    _dismiss: Subscription,
}

struct Clipboard {
    copy: bool,
    items: Vec<Source>,
    keys: std::cell::OnceCell<HashSet<Key>>,
    #[cfg(windows)]
    export: shell::Export,
}

impl Clipboard {
    fn keys(&self) -> &HashSet<Key> {
        self.keys
            .get_or_init(|| self.items.iter().map(Source::key).collect())
    }

    fn remove_completed(&mut self, changed: &HashSet<Key>) {
        let before = self.items.len();
        self.items
            .retain(|s| !changed.contains(&s.key()) && !s.covered_by(changed));
        if self.items.len() != before {
            self.keys.take();
        }
    }
}

/// One clipboard ownership check per visible range. The ordered transfer
/// payload stays separate from the set used to dim rows during scrolling.
#[derive(Clone, Copy)]
pub(crate) struct CutRows<'a>(Option<&'a HashSet<Key>>);

impl FileActions {
    pub(crate) fn cut_rows(&self) -> CutRows<'_> {
        #[cfg(windows)]
        if let Some((serial, keys)) = &self.cut {
            return CutRows(shell::matches_sequence(*serial, shell::sequence()).then_some(keys));
        }
        let clip = self.clipboard.as_ref().filter(|clip| !clip.copy);
        #[cfg(windows)]
        let clip = clip.filter(|clip| clip.export.current());
        CutRows(clip.map(Clipboard::keys))
    }
}

fn resolve(engine: &Engine, (root, id): Key) -> engine::Result<std::path::PathBuf> {
    let entry: Option<IndexedPath> =
        engine.run("resolve-entry", [root.to_string(), id.to_string()])?;
    checked_path(entry.ok_or("Item unavailable.")?)
}

mod drag;
struct DragLabel(String);

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .rounded_md()
            .px_3()
            .py_1()
            .bg(rgb(0x333335))
            .text_color(rgb(0xf1f1f1))
            .child(self.0.clone())
    }
}

impl FileActions {
    fn selection_changed(&mut self) {
        self.summary.take();
        #[cfg(windows)]
        self.invalidate_paths();
    }

    // A drive revision often belongs to an entirely different directory.
    // Keep an open popup across reorderings and metadata changes, but never
    // let a destructive command follow a replaced or partially lost selection.
    fn same_menu_targets(&self, scope: MenuScope, before: &[Entry], after: &[Entry]) -> bool {
        if scope == MenuScope::Folder {
            return true;
        }
        if self.selected.is_empty() {
            return false;
        }
        let targets = before
            .iter()
            .filter(|row| self.selected.contains(&key(row)))
            .map(|row| (key(row), (row.name.as_str(), row.kind.as_str(), &row.trail)))
            .collect::<std::collections::HashMap<_, _>>();
        targets.len() == self.selected.len()
            && after
                .iter()
                .filter(|row| {
                    targets.get(&key(row))
                        == Some(&(row.name.as_str(), row.kind.as_str(), &row.trail))
                })
                .count()
                == targets.len()
    }

    fn can_paste(&self) -> bool {
        #[cfg(windows)]
        {
            shell::has_files()
        }
        #[cfg(not(windows))]
        {
            self.current_clipboard().is_some()
        }
    }

    fn current_clipboard(&self) -> Option<&Clipboard> {
        let clip = self.clipboard.as_ref()?;
        #[cfg(windows)]
        if !clip.export.current() {
            return None;
        }
        Some(clip)
    }

    fn selection_summary(
        &self,
        rows: &[Entry],
        sizes: &std::collections::HashMap<i64, u64>,
        searching: bool,
    ) -> crate::preview::SelectionSummary {
        crate::preview::SelectionSummary::new(rows, &self.selected, sizes, searching)
    }

    fn invert(&mut self, rows: &[Entry]) -> Option<usize> {
        self.selection_changed();
        self.selected = rows
            .iter()
            .map(key)
            .filter(|id| !self.selected.contains(id))
            .collect();
        let first = rows
            .iter()
            .position(|row| self.selected.contains(&key(row)));
        self.anchor = first.map(|i| key(&rows[i]));
        first
    }

    fn select(
        &mut self,
        rows: &[Entry],
        cursor: Option<usize>,
        i: usize,
        extend: bool,
        toggle: bool,
    ) {
        self.selection_changed();
        let id = key(&rows[i]);
        if extend {
            let from = self
                .anchor
                .and_then(|a| rows.iter().position(|r| key(r) == a))
                .or(cursor)
                .filter(|n| *n < rows.len())
                .unwrap_or(i);
            self.anchor = Some(key(&rows[from]));
            if !toggle {
                self.selected.clear();
            }
            self.selected
                .extend(rows[from.min(i)..=from.max(i)].iter().map(key));
        } else {
            self.anchor = Some(id);
            if !toggle {
                self.selected.clear();
            }
            if !self.selected.insert(id) {
                self.selected.remove(&id);
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Reveal {
    Saved(String),
    Indexed(Key),
}

impl Reveal {
    pub(crate) fn matches(&self, row: &Entry) -> bool {
        match self {
            Self::Saved(name) => row.name == *name,
            Self::Indexed(id) => key(row) == *id,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum FolderSelection {
    At(Cursor),
    Reveal(Reveal),
    Prefix { text: String, after: Option<i64> },
    Home { extend: bool, focus_only: bool },
    All,
    Invert,
    End { extend: bool, focus_only: bool },
}

// Until the new selection is known, commands that act on selected paths
// would still target the previous files. Navigation and Escape stay live.
pub(crate) fn requires_selection(key: &gpui::Keystroke) -> bool {
    let m = key.modifiers;
    let primary = m.control || m.platform;
    match key.key.as_str() {
        "enter" | "space" | "delete" | "f2" | "contextmenu" | "menu" => true,
        "backspace" => cfg!(target_os = "macos") && m.platform,
        "f5" | "f6" | "f10" => m.shift,
        "c" | "x" => primary && !m.alt,
        "d" => primary && m.shift && !m.alt,
        _ => false,
    }
}

impl Explorer {
    pub(crate) fn apply_folder_selection(
        &mut self,
        request: FolderSelection,
        cx: &mut Context<Self>,
    ) {
        match request {
            FolderSelection::Prefix { .. } => self.locate_selection(request, cx),
            FolderSelection::Reveal(ref target) => {
                if let Some(i) = self.rows.iter().position(|row| target.matches(row)) {
                    self.select_row(i, false, false);
                    self.smooth.cancel_files();
                    self.scroll_to_row(i, ScrollStrategy::Center);
                } else if (self.more || self.query.offset > 0) && !self.query.searching() {
                    self.locate_selection(request, cx);
                } else if self.query.filtered() {
                    self.inform("The current filter hides this item", cx);
                } else {
                    self.inform(
                        "Item not found · Refresh to see the latest folder contents",
                        cx,
                    );
                }
            }
            _ if self.rows.is_empty() => (),
            FolderSelection::At(goal) => self.go_to_cursor(goal, cx),
            FolderSelection::All | FolderSelection::Invert
                if (self.more || self.query.offset > 0)
                    && self
                        .listing_total()
                        .is_some_and(|n| n > table::SELECTION_LIMIT) =>
            {
                self.inform(table::LIMIT_MESSAGE, cx);
            }
            FolderSelection::End {
                extend: false,
                focus_only,
            } if self.more && (!focus_only || self.actions.selected.is_empty()) => {
                self.locate_selection(request, cx);
            }
            FolderSelection::Home { extend, focus_only } => {
                self.go_to_cursor(Cursor::motion(Rank::Row(0), extend, focus_only), cx);
            }
            FolderSelection::End { extend, focus_only } => {
                self.go_to_cursor(Cursor::motion(Rank::FromEnd(0), extend, focus_only), cx);
            }
            _ if self.query.offset > 0 => {
                if self.query.offset + self.window_len() > table::SELECTION_LIMIT {
                    return self.inform(table::LIMIT_MESSAGE, cx);
                }
                self.pending_selection = Some(request);
                self.prepend_page(cx);
            }
            _ if self.more => {
                self.pending_selection = Some(request);
                self.append_page(cx);
            }
            FolderSelection::All => {
                let i = self.selected.unwrap_or(0).min(self.rows.len() - 1);
                self.selected = Some(i);
                self.actions.anchor = Some(key(&self.rows[i]));
                self.actions.selection_changed();
                self.actions.selected = self.rows.iter().map(key).collect();
            }
            FolderSelection::Invert => {
                self.selected = self.actions.invert(&self.rows);
            }
        }
    }

    pub(crate) fn retain_selection(&mut self, rows: &[Entry]) {
        if self
            .actions
            .menu
            .as_ref()
            .is_some_and(|menu| self.actions.same_menu_targets(menu.scope, &self.rows, rows))
        {
            // Sizes may have changed, even though the same commands remain valid.
            self.actions.summary.take();
        } else {
            self.actions.menu = None;
            self.actions.selection_changed();
        }
        if !self.actions.selected.is_empty() || self.actions.anchor.is_some() {
            let keys: HashSet<_> = rows.iter().map(key).collect();
            self.actions.selected.retain(|id| keys.contains(id));
            self.actions.anchor = self.actions.anchor.filter(|id| keys.contains(id));
        }
        self.selected = self
            .selected
            .and_then(|i| self.rows.get(i))
            .and_then(|old| rows.iter().position(|row| key(row) == key(old)));
    }

    pub(crate) fn clear_selection(&mut self) {
        self.actions.press = None;
        self.actions.marquee = None;
        self.pending_selection = None;
        self.selected = None;
        self.actions.selection_changed();
        self.actions.selected.clear();
        self.cancel_typeahead();
        self.actions.anchor = None;
        self.actions.menu = None;
    }

    pub(crate) fn row_selected(&self, i: usize) -> bool {
        self.rows
            .get(i)
            .is_some_and(|r| self.actions.selected.contains(&key(r)))
    }

    pub(crate) fn row_highlighted(&self, i: usize) -> bool {
        let selected = self.row_selected(i);
        self.actions
            .marquee
            .as_ref()
            .zip(self.local_row(i))
            .map_or(selected, |(band, local)| band.selected(local, selected))
    }

    pub(crate) fn select_row(&mut self, i: usize, extend: bool, toggle: bool) {
        self.info = None;
        self.info_timer = None;
        self.pending_selection = None;
        self.actions
            .select(&self.rows, self.selected, i, extend, toggle);
        self.selected = Some(i);
    }

    fn available(&self, root: i64) -> bool {
        self.roots
            .iter()
            .any(|r| r.root_id == root && !r.offline && !r.indexing)
    }

    fn movable(&self, row: &Entry) -> bool {
        matches!(row.kind.as_str(), "file" | "directory") && self.available(row.root_id)
    }

    fn sources(&self, single: Option<usize>) -> Vec<Source> {
        let candidates: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(i, r)| {
                single.map_or_else(|| self.row_selected(*i), |n| n == *i) && self.movable(r)
            })
            .map(|(_, r)| r)
            .collect();
        let folders = candidates
            .iter()
            .filter(|r| r.kind == "directory")
            .map(|r| key(r))
            .collect();
        candidates
            .into_iter()
            .map(|r| {
                let trail = if self.query.searching() {
                    &r.trail
                } else {
                    &self.query.trail
                };
                Source::new(key(r), trail)
            })
            .filter(|s| !s.covered_by(&folders))
            .collect()
    }

    fn stage(&mut self, copy: bool, cx: &mut Context<Self>) {
        if self.operation.is_some() {
            return;
        }
        #[cfg(windows)]
        self.actions.invalidate_paths();
        if self.query.browsing() {
            #[cfg(windows)]
            {
                return self.copy_live(copy, cx);
            }
            #[cfg(not(windows))]
            return self.inform("Index this folder to transfer files", cx);
        }
        let items = self.sources(None);
        if items.is_empty() {
            self.error = Some("Select an available file or folder.".into());
        } else {
            self.error = None;
            #[cfg(windows)]
            self.export(items, copy, cx);
            #[cfg(not(windows))]
            {
                self.actions.clipboard = Some(Clipboard {
                    copy,
                    items,
                    keys: Default::default(),
                });
            }
        }
        cx.notify();
    }

    fn paste(&mut self, target: Option<Key>, _window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(windows)]
        if self.query.browsing() && target.is_none_or(|key| key.0 == 0) {
            return self.live_paste(target, _window, cx);
        }
        let current = self
            .query
            .root
            .filter(|_| !self.query.searching())
            .map(|root| (root, self.query.trail.last().map_or(0, |f| f.id)));
        if let Some(dest) = target.or(current) {
            if let Some(clip) = self.actions.current_clipboard() {
                self.transfer(clip.items.clone(), dest, clip.copy, cx);
            } else {
                self.actions.clipboard = None;
                #[cfg(windows)]
                self.import_files(dest, _window, cx);
            }
        } else {
            self.error = Some("Open an indexed folder to paste items.".into());
            cx.notify();
        }
    }

    fn transfer(&mut self, mut items: Vec<Source>, dest: Key, copy: bool, cx: &mut Context<Self>) {
        if !copy {
            items.retain(|s| !s.in_folder(dest));
        }
        if !self.available(dest.0) {
            self.error = Some("The destination is unavailable or still indexing.".into());
        } else if items.is_empty() {
            return self.inform("Items already in this folder", cx);
        } else if items.iter().any(|s| s.key() == dest) {
            self.error = Some("Choose a destination outside the selected folders.".into());
        } else {
            self.submit(
                if copy {
                    Job::Copy(dest)
                } else {
                    Job::Move(dest)
                },
                items,
                cx,
            );
            return;
        }
        cx.notify();
    }

    fn duplicate_selection(&mut self, cx: &mut Context<Self>) {
        if self.operation.is_some() {
            return;
        }
        if self.query.searching() {
            return self.inform("Open the containing folder to duplicate these items", cx);
        }
        #[cfg(windows)]
        if self.query.browsing() {
            return self.duplicate_live(cx);
        }
        let Some(dest) = self
            .indexed_destination()
            .filter(|(root, _)| self.available(*root))
        else {
            return self.inform("Open an available folder first", cx);
        };
        let items = self.sources(None);
        if items.is_empty()
            || items.len() != self.actions.selected.len()
            || items.iter().any(|s| !s.in_folder(dest))
        {
            return self.inform("Select available files or folders first", cx);
        }
        self.submit(Job::KeepBoth(dest), items, cx);
    }

    fn confirm_trash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.operation.is_some() || self.transferring() {
            return;
        }
        if self.query.browsing() {
            #[cfg(windows)]
            return self.live_trash(window, cx);
            #[cfg(not(windows))]
            return self.inform("Index this folder to move files to Trash", cx);
        }
        let sources = self.sources(None);
        let Some(first) = sources.first() else {
            self.error = Some("Select an available file or folder.".into());
            cx.notify();
            return;
        };
        let label = if sources.len() == 1 {
            let row = self.rows.iter().find(|r| key(r) == first.key()).unwrap();
            format!("“{}”", row.name)
        } else {
            format!("{} items", sources.len())
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Move {label} to the {TRASH}?"),
            Some("Selected folders include all their contents."),
            &[
                PromptButton::cancel("Cancel"),
                PromptButton::new(format!("Move to {TRASH}")),
            ],
            cx,
        );
        self.operation = Some("Waiting for confirmation…");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let confirmed = matches!(answer.await, Ok(1));
            let _ = this.update(cx, |this, cx| {
                this.operation = None;
                if confirmed {
                    this.submit(Job::Trash, sources, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn path_action(&mut self, id: Key, action: Command, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let live = if id.0 == 0 {
            self.rows
                .iter()
                .find(|r| key(r) == id)
                .and_then(|row| self.live_path(row))
        } else {
            None
        };
        let work = cx.background_spawn(async move {
            match live {
                Some(path) => Ok(path),
                None => resolve(&engine, id),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.error = None;
                match result {
                    #[cfg(windows)]
                    Ok(path) if matches!(action, Command::Properties(_)) => {
                        this.error = shell::properties(&path).err();
                    }
                    #[cfg(not(windows))]
                    Ok(path) if matches!(action, Command::CopyPath(_)) => {
                        match dunce::simplified(&path).to_str() {
                            Some(text) => {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
                                this.inform("Path copied", cx);
                            }
                            None => {
                                this.error = Some("The path cannot be represented as text.".into())
                            }
                        }
                    }
                    Ok(path) => cx.reveal_path(dunce::simplified(&path)),
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn row_actions(
        &self,
        row: Stateful<Div>,
        i: usize,
        opacity: f32,
        cuts: CutRows<'_>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let entry = &self.rows[i];
        let id = key(entry);
        // Details and Gallery expose the same virtual list. Position follows
        // the folder offset even when earlier pages have never been loaded.
        let row = row
            .role(Role::ListBoxOption)
            .aria_description(match entry.kind.as_str() {
                "directory" => "Folder",
                "sym_link" => "Symbolic link",
                _ => "File",
            })
            .aria_position_in_set(self.row_position(i) + 1)
            .when_some(self.listing_total(), |row, total| {
                row.aria_size_of_set(total)
            })
            .when(self.selected == Some(i), |row| row.aria_active_descendant())
            .opacity(opacity)
            .when(entry.kind == "directory" || self.query.searching(), |s| {
                s.on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _, w, cx| {
                        if this.rows.get(i).is_some_and(|r| key(r) == id) {
                            cx.stop_propagation();
                            this.open_entry_tab(i, w, cx);
                        }
                    }),
                )
            })
            .on_click(cx.listener(move |this, e: &ClickEvent, w, cx| {
                cx.stop_propagation();
                if this.selecting_box() {
                    return;
                }
                // The row may have moved after a page prepended or a refresh.
                let Some(i) = Some(i)
                    .filter(|&i| this.rows.get(i).is_some_and(|r| key(r) == id))
                    .or_else(|| this.rows.iter().position(|r| key(r) == id))
                else {
                    return;
                };
                let m = e.modifiers();
                let toggle = m.control || m.platform;
                this.focus.focus(w, cx);
                this.cancel_typeahead();
                if m.shift {
                    this.go_to_cursor(
                        Cursor {
                            rank: Rank::Row(this.row_position(i)),
                            expected: Some(id),
                            extend: true,
                            focus_only: toggle,
                            follow: None,
                        },
                        cx,
                    );
                } else {
                    this.select_row(i, false, toggle);
                }
                if e.click_count() == 2 && !toggle && !m.shift {
                    this.activate(i, false, w, cx);
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    this.entry_menu(id, e.position, w, cx);
                }),
            );
        let cut = cuts.0.is_some_and(|keys| keys.contains(&id));
        #[cfg(windows)]
        if entry.root_id == 0 && cut {
            return row.opacity(0.55 * opacity);
        }
        if !(self.movable(entry)
            || cfg!(windows)
                && entry.root_id == 0
                && matches!(entry.kind.as_str(), "directory" | "file"))
            || self.operation.is_some()
        {
            return row;
        }
        let row = self.drag_source(row.when(cut, |s| s.opacity(0.55 * opacity)), id, cx);
        if entry.kind == "directory" {
            self.accept_drop(row, id, cx)
        } else {
            row
        }
    }

    pub(crate) fn pin_available(&self, root: i64) -> bool {
        self.available(root) && self.operation.is_none()
    }

    pub(crate) fn pin_can_paste(&self) -> bool {
        self.actions.can_paste()
    }

    pub(crate) fn paste_to_pin(&mut self, dest: Key, w: &mut Window, cx: &mut Context<Self>) {
        if self.pin_available(dest.0) && self.pin_can_paste() {
            self.paste(Some(dest), w, cx);
        }
    }

    pub(crate) fn reveal_pin(&mut self, dest: Key, cx: &mut Context<Self>) {
        self.path_action(dest, Command::Reveal(dest), cx);
    }

    pub(crate) fn drop_target(
        &self,
        row: Stateful<Div>,
        root: i64,
        folder: i64,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        if !self.available(root) || self.operation.is_some() {
            return row;
        }
        let dest = (root, folder);
        self.accept_drop(row, dest, cx).on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                let mut items = vec![];
                if folder != 0 {
                    items.extend([Command::Reveal(dest), Command::CopyPath(dest)]);
                }
                if this.actions.can_paste() {
                    items.push(Command::Paste(dest));
                }
                this.open_actions(items, MenuScope::Folder, event.position, window, cx);
            }),
        )
    }
}

#[derive(Clone, Copy)]
enum Command {
    Open(Key),
    #[cfg(windows)]
    OpenWith(Key),
    OpenTab(Key),
    OpenWindow(Key),
    Analyze(Key),
    #[cfg(windows)]
    Properties(Key),
    Preview(Key),
    Parent(Key),
    Reveal(Key),
    CopyPath(Key),
    #[cfg(windows)]
    CopyAsPath,
    Stage(bool),
    Duplicate,
    SendToPane(bool),
    Paste(Key),
    PasteHere,
    RenameSelection,
    Pin(Key, bool),
    PinFile(Key, bool),
    Rename(Key),
    Trash,
}

impl Command {
    fn glyph(self) -> gpui_kit_assets::IconName {
        use gpui_kit_assets::IconName as Icon;
        match self {
            Self::Open(_) => Icon::ExternalLink,
            #[cfg(windows)]
            Self::OpenWith(_) => Icon::AppWindow,
            Self::OpenTab(_) => Icon::Plus,
            Self::OpenWindow(_) => Icon::PanelsTopLeft,
            Self::Analyze(_) => Icon::ChartPie,
            #[cfg(windows)]
            Self::Properties(_) => Icon::FileText,
            Self::Preview(_) => Icon::Eye,
            Self::Parent(_) => Icon::FolderOpen,
            Self::Reveal(_) => Icon::Folder,
            Self::CopyPath(_) => Icon::Link,
            #[cfg(windows)]
            Self::CopyAsPath => Icon::Link,
            Self::SendToPane(true) => Icon::CopyPlus,
            Self::SendToPane(false) => Icon::FolderInput,
            Self::Stage(false) => Icon::Scissors,
            Self::Stage(true) => Icon::Copy,
            Self::Duplicate => Icon::CopyPlus,
            Self::Paste(_) | Self::PasteHere => Icon::Clipboard,
            Self::Pin(_, true) | Self::PinFile(_, true) => Icon::PinOff,
            Self::Pin(_, false) | Self::PinFile(_, false) => Icon::Pin,
            Self::Rename(_) | Self::RenameSelection => Icon::Pencil,
            Self::Trash => Icon::Trash,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Open(_) => "Open",
            #[cfg(windows)]
            Self::OpenWith(_) => "Open with…",
            Self::OpenTab(_) => "Open in new tab",
            Self::OpenWindow(_) => "Open in new window",
            Self::Analyze(_) => "Analyze storage",
            #[cfg(windows)]
            Self::Properties(_) => "Properties",
            Self::Preview(_) => "Preview",
            Self::Parent(_) => "Open containing folder",
            Self::Reveal(_) if cfg!(target_os = "macos") => "Reveal in Finder",
            Self::Reveal(_) if cfg!(windows) => "Reveal in File Explorer",
            Self::Reveal(_) => "Reveal in file manager",
            Self::CopyPath(_) => "Copy Path",
            #[cfg(windows)]
            Self::CopyAsPath => "Copy as path",
            Self::SendToPane(true) => "Copy to other pane",
            Self::SendToPane(false) => "Move to other pane",
            Self::Stage(false) => "Cut",
            Self::Stage(true) => "Copy",
            Self::Duplicate => "Duplicate",
            Self::Paste(_) => "Paste into folder",
            Self::PasteHere => "Paste",
            Self::Pin(_, true) => "Unpin from sidebar",
            Self::Pin(_, false) => "Pin to sidebar",
            Self::PinFile(_, true) => "Unpin from Dashboard",
            Self::PinFile(_, false) => "Pin to Dashboard",
            Self::Rename(_) | Self::RenameSelection => "Rename",
            Self::Trash if cfg!(windows) => "Move to Recycle Bin",
            Self::Trash => "Move to Trash",
        }
    }

    fn execute(self, view: &mut Explorer, window: &mut Window, cx: &mut Context<Explorer>) {
        if view.operation.is_some() {
            return;
        }
        match self {
            Self::Stage(copy) => view.stage(copy, cx),
            Self::Duplicate => view.duplicate_selection(cx),
            Self::SendToPane(copy) => view.send_to_pane(copy, window, cx),
            Self::Paste(dest) => view.paste(Some(dest), window, cx),
            Self::PasteHere => view.paste(None, window, cx),
            Self::RenameSelection => view.start_edit(EditAction::Rename, window, cx),
            Self::Trash => view.confirm_trash(window, cx),
            Self::Reveal(id) => view.path_action(id, self, cx),
            #[cfg(not(windows))]
            Self::CopyPath(id) => view.path_action(id, self, cx),
            #[cfg(windows)]
            Self::CopyPath(_) | Self::CopyAsPath | Self::OpenWith(_) => {
                view.windows_path_action(self, window, cx)
            }
            #[cfg(windows)]
            Self::Properties(id) => view.path_action(id, self, cx),
            Self::Open(id)
            | Self::OpenTab(id)
            | Self::OpenWindow(id)
            | Self::Analyze(id)
            | Self::Parent(id)
            | Self::Preview(id)
            | Self::Rename(id)
            | Self::PinFile(id, _)
            | Self::Pin(id, _) => {
                let Some(i) = view.rows.iter().position(|r| key(r) == id) else {
                    return;
                };
                match self {
                    Self::OpenTab(_) => view.open_entry_tab(i, window, cx),
                    Self::OpenWindow(_) => view.open_entry_window(i, cx),
                    Self::Analyze(_) => view.analyze_folder(id.0, Some(id.1), window, cx),
                    Self::Preview(_) => view.show_preview(i, cx),
                    Self::Rename(_) => {
                        view.selected = Some(i);
                        view.start_edit(EditAction::Rename, window, cx)
                    }
                    Self::Pin(_, _) => view.toggle_pin(i, cx),
                    Self::PinFile(_, pinned) => {
                        if let Some(file) = view.file_link(&view.rows[i]) {
                            view.set_file_pin(file, !pinned, cx);
                        }
                    }
                    _ => view.activate(i, matches!(self, Self::Parent(_)), window, cx),
                }
            }
        }
    }
}

impl Explorer {
    pub(crate) fn entry_menu(
        &mut self,
        id: Key,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.rows.iter().position(|r| key(r) == id) else {
            return;
        };
        self.cancel_typeahead();
        if !self.row_selected(i) {
            self.select_row(i, false, false);
        }
        self.selected = Some(i);
        let row = &self.rows[i];
        let folder = row.kind == "directory";
        let mut items = vec![];
        if folder || row.kind == "file" {
            items.push(Command::Open(id));
            if folder {
                items.extend([Command::OpenTab(id), Command::OpenWindow(id)]);
                if id.0 != 0 && self.roots.iter().any(|r| r.root_id == id.0 && !r.indexing) {
                    items.push(Command::Analyze(id));
                }
            } else {
                #[cfg(windows)]
                if self.can_open_with(row) {
                    items.push(Command::OpenWith(id));
                }
                items.push(Command::Preview(id));
            }
            items.push(Command::Reveal(id));
            #[cfg(windows)]
            if self.actions.selected.len() > 1 {
                if self.selected_path_rows().is_some() {
                    items.push(Command::CopyAsPath);
                }
            } else {
                items.push(Command::CopyPath(id));
            }
            #[cfg(not(windows))]
            items.push(Command::CopyPath(id));
        }
        if self.query.searching() {
            items.push(Command::Parent(id));
        }
        if folder {
            items.push(Command::Pin(id, self.entry_pinned(row)));
        } else if let Some(file) = self.file_link(row) {
            items.push(Command::PinFile(id, self.layout.files.contains(&file)));
        }
        #[cfg(windows)]
        if id.0 == 0 {
            if matches!(row.kind.as_str(), "directory" | "file") {
                items.extend([Command::Stage(false), Command::Stage(true)]);
                if folder && self.actions.can_paste() {
                    items.push(Command::Paste(id));
                }
                items.extend([Command::Rename(id), Command::Trash]);
            }
            items.push(Command::Properties(id));
        }
        if self.movable(row) {
            items.extend([Command::Stage(false), Command::Stage(true)]);
            if folder && self.actions.can_paste() {
                items.push(Command::Paste(id));
            }
            items.extend([Command::Rename(id), Command::Trash]);
            #[cfg(windows)]
            items.push(Command::Properties(id));
        }
        if !self.query.searching()
            && let Some(index) = items.iter().position(|c| matches!(c, Command::Stage(true)))
        {
            items.insert(index + 1, Command::Duplicate);
        }
        if self.in_split()
            && let Some(index) = items.iter().position(|c| matches!(c, Command::Rename(_)))
        {
            items.splice(
                index..index,
                [Command::SendToPane(true), Command::SendToPane(false)],
            );
        }
        self.open_actions(items, MenuScope::Selection, position, window, cx);
    }

    fn open_actions(
        &mut self,
        items: Vec<Command>,
        scope: MenuScope,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() || self.operation.is_some() {
            return;
        }
        let view = cx.weak_entity();
        #[cfg(windows)]
        let stamp = self.actions.path_stamp(self.generation);
        let palette = self.palette();
        let menu = PopupMenu::build(window, cx, |mut menu, _, _| {
            menu = menu.action_context(self.focus.clone());
            for command in items {
                if matches!(command, Command::Stage(false) | Command::Trash) {
                    menu = menu.separator();
                }
                let view = view.clone();
                let item = PopupMenuItem::new(command.label())
                    .icon(palette.action_icon(command.glyph(), false))
                    .when(matches!(command, Command::Trash), |item| item.danger())
                    .on_click(move |_, w, cx| {
                        let _ = view.update(cx, |this, cx| {
                            #[cfg(windows)]
                            if stamp != this.actions.path_stamp(this.generation) {
                                return;
                            }
                            command.execute(this, w, cx);
                        });
                    });
                menu = menu.item(item);
            }
            menu
        });
        self.show_popup(menu, scope, position, window, cx);
    }

    fn show_popup(
        &mut self,
        menu: Entity<PopupMenu>,
        scope: MenuScope,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let subscription = cx.subscribe(&menu, |this, dismissed, _: &DismissEvent, cx| {
            if this
                .actions
                .menu
                .as_ref()
                .is_some_and(|open| open.popup == dismissed)
            {
                this.actions.menu = None;
                cx.notify();
            }
        });
        menu.focus_handle(cx).focus(window, cx);
        self.actions.menu = Some(OpenMenu {
            position,
            popup: menu,
            scope,
            _dismiss: subscription,
        });
        cx.notify();
    }

    pub(crate) fn selection_status(&self) -> impl IntoElement + use<> {
        let summary = self
            .actions
            .summary
            .get_or_init(|| {
                self.actions.selection_summary(
                    &self.rows,
                    &self.sizes.values,
                    self.query.searching(),
                )
            })
            .status();
        div()
            .id("selection-summary")
            .min_w_0()
            .truncate()
            .mr_1()
            .child(summary.clone())
            .tooltip(move |w, cx| {
                gpui_component::tooltip::Tooltip::new(summary.clone()).build(w, cx)
            })
    }

    pub(crate) fn action_menu(&self) -> impl IntoElement + use<> {
        div().when_some(self.actions.menu.as_ref(), |s, open| {
            s.child(
                deferred(
                    anchored()
                        .position(open.position)
                        .snap_to_window_with_margin(px(6.))
                        .child(open.popup.clone()),
                )
                .with_priority(2),
            )
        })
    }

    pub(crate) fn action_key(
        &mut self,
        event: &KeyDownEvent,
        previous: Option<&FolderSelection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.focus.is_focused(window) || self.edit.is_some() {
            return false;
        }
        let k = &event.keystroke;
        let m = k.modifiers;
        let primary = m.control || m.platform;
        let shortcut = primary && !m.shift && !m.alt;
        let trash = !m.shift
            && !m.alt
            && !m.control
            && if cfg!(target_os = "macos") {
                m.platform && k.key == "backspace"
            } else {
                !m.platform && k.key == "delete"
            };
        let current = self.selected.filter(|i| *i < self.rows.len());
        match k.key.as_str() {
            #[cfg(windows)]
            "enter" if m.alt && !primary && !m.shift => {
                if let Some(i) = current.filter(|i| {
                    !event.is_held && (self.query.browsing() || self.movable(&self.rows[*i]))
                }) {
                    Command::Properties(key(&self.rows[i])).execute(self, window, cx);
                }
            }
            #[cfg(windows)]
            "escape"
                if self
                    .actions
                    .cut
                    .as_ref()
                    .is_some_and(|(serial, _)| *serial == shell::sequence()) =>
            {
                if let Some((serial, _)) = self.actions.cut.take() {
                    self.error = shell::clear_cut(serial).err();
                }
            }
            "escape" if self.actions.current_clipboard().is_some() => {
                #[cfg(windows)]
                if let Some(clip) = self.actions.clipboard.take()
                    && !clip.copy
                {
                    self.error = clip.export.clear().err();
                }
                #[cfg(not(windows))]
                {
                    self.actions.clipboard = None;
                }
            }
            "escape" if !self.actions.selected.is_empty() => self.clear_selection(),
            "a" if primary && m.shift && !m.alt => self.clear_selection(),
            "i" if shortcut && !event.is_held => {
                self.apply_folder_selection(FolderSelection::Invert, cx)
            }
            "a" if shortcut && !self.rows.is_empty() => {
                self.apply_folder_selection(FolderSelection::All, cx);
            }
            "home" if !m.alt && !self.rows.is_empty() => {
                self.apply_folder_selection(
                    FolderSelection::Home {
                        extend: m.shift,
                        focus_only: primary,
                    },
                    cx,
                );
            }
            "end" if !m.alt && !self.rows.is_empty() => {
                self.apply_folder_selection(
                    FolderSelection::End {
                        extend: m.shift,
                        focus_only: primary,
                    },
                    cx,
                );
            }
            "up" | "down" | "left" | "right" | "pageup" | "pagedown"
                if !m.alt
                    && !self.rows.is_empty()
                    && (self.gallery || !matches!(k.key.as_str(), "left" | "right")) =>
            {
                let columns = self.gallery_cols.max(1);
                let jump = match k.key.as_str() {
                    "pageup" | "pagedown" => {
                        let height = self.listing_height();
                        let viewport =
                            f32::from(self.scroll.0.borrow().base_handle.bounds().size.height);
                        ((viewport / height).floor() as usize)
                            .saturating_sub(1)
                            .max(1)
                            * columns
                    }
                    "up" | "down" => columns,
                    _ => 1,
                };
                let rank = Rank::step(
                    previous,
                    current.map(|i| self.row_position(i)),
                    k.key.as_str(),
                    jump,
                    self.listing_total(),
                );
                self.go_to_cursor(Cursor::motion(rank, m.shift, primary), cx);
            }
            "space" if !primary && !m.shift && !m.alt => {
                if let Some(i) = current.filter(|_| !event.is_held) {
                    if self.rows[i].kind == "file" {
                        self.show_preview(i, cx);
                    } else {
                        self.select_row(i, false, true);
                    }
                }
            }
            "space" if primary || m.shift => {
                if let Some(i) = current.filter(|_| !event.is_held) {
                    self.select_row(i, false, true);
                }
            }
            "contextmenu" | "menu" | "f10" if k.key != "f10" || m.shift => {
                let bounds = self.scroll.0.borrow().base_handle.bounds();
                let size = window.viewport_size();
                let position = if bounds.size.width > px(0.) && !self.rows.is_empty() {
                    bounds.center()
                } else {
                    let x = if self.secondary {
                        size.width
                            - crate::ui(self.file_width / 2. + self.console_insets.right)
                                * window.rem_size()
                    } else {
                        crate::ui(
                            self.console_insets.left + crate::view::SIDEBAR + self.file_width / 2.,
                        ) * window.rem_size()
                    };
                    point(x, size.height / 2.)
                };
                if let Some(i) = current.filter(|i| self.row_selected(*i)) {
                    self.entry_menu(key(&self.rows[i]), position, window, cx);
                } else if !self.at_home() {
                    self.folder_menu(position, window, cx);
                }
            }
            "c" if primary && m.shift && !m.alt && !event.is_held => {
                #[cfg(windows)]
                Command::CopyAsPath.execute(self, window, cx);
                #[cfg(not(windows))]
                if let Some(i) = current {
                    self.path_action(
                        key(&self.rows[i]),
                        Command::CopyPath(key(&self.rows[i])),
                        cx,
                    );
                }
            }
            "f5" | "f6" if m.shift && !primary && !m.alt && self.in_split() => {
                if !event.is_held {
                    self.send_to_pane(k.key == "f5", window, cx);
                }
            }
            "d" if primary && m.shift && !m.alt && !event.is_held => self.duplicate_selection(cx),
            "c" | "x" if shortcut && !event.is_held => self.stage(k.key == "c", cx),
            "v" if shortcut && !event.is_held => self.paste(None, window, cx),
            "z" if shortcut && !event.is_held => self.replay(Direction::Undo, window, cx),
            "y" if shortcut && !event.is_held => self.replay(Direction::Redo, window, cx),
            "z" if primary && m.shift && !m.alt && !event.is_held => {
                self.replay(Direction::Redo, window, cx)
            }
            _ if trash && !event.is_held => self.confirm_trash(window, cx),
            text if !primary
                && !m.alt
                && !self.rows.is_empty()
                && text.chars().count() == 1
                && !event.is_held =>
            {
                self.type_to_select(Some(k.key_char.as_deref().unwrap_or(text)), cx);
            }
            _ => return false,
        }
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, FileActions, HashSet, MenuScope, Reveal};

    #[test]
    fn pending_navigation_never_applies_file_commands_to_the_old_selection() {
        for key in [
            "enter",
            "space",
            "delete",
            "f2",
            "ctrl-x",
            "ctrl-c",
            "ctrl-shift-d",
            "shift-f6",
        ] {
            assert!(
                super::requires_selection(&gpui::Keystroke::parse(key).unwrap()),
                "{key}"
            );
        }
        for key in [
            "down", "shift-up", "end", "pageup", "escape", "x", "ctrl-l", "ctrl-a", "f6",
        ] {
            assert!(
                !super::requires_selection(&gpui::Keystroke::parse(key).unwrap()),
                "{key}"
            );
        }
    }

    #[test]
    fn passive_updates_keep_menus_only_while_their_targets_survive() {
        let before: Vec<Entry> = (1..=3).map(|id| serde_json::from_value(serde_json::json!({
            "rootId": 2, "id": id, "kind": "file", "name": format!("{id}.txt"), "category": "documents"
        })).unwrap()).collect();
        let mut state = FileActions::default();
        // The toolbar and background menu don't need any selected rows.
        assert!(state.same_menu_targets(MenuScope::Folder, &before, &[]));
        assert!(!state.same_menu_targets(MenuScope::Selection, &before, &[]));
        state.selected.extend([(2, 1), (2, 2)]);
        assert!(state.same_menu_targets(MenuScope::Folder, &before, &[]));
        let mut next = vec![before[1].clone(), before[0].clone()];
        next[0].size = Some(357);
        assert!(state.same_menu_targets(MenuScope::Selection, &before, &next));
        assert!(!state.same_menu_targets(MenuScope::Selection, &before, &next[1..]));
        next[0].name = "renamed.txt".into();
        assert!(!state.same_menu_targets(MenuScope::Selection, &before, &next));
        next[0] = before[1].clone();
        next[0].root_id = 4;
        assert!(!state.same_menu_targets(MenuScope::Selection, &before, &next));
    }

    #[test]
    fn revealing_a_search_result_requires_the_same_entry_even_if_the_name_changes() {
        let mut row: Entry = serde_json::from_value(serde_json::json!({
            "rootId": 2, "id": 13, "kind": "file", "name": "a.txt", "category": "documents"
        }))
        .unwrap();
        let target = Reveal::Indexed((2, 13));
        let saved = Reveal::Saved("a.txt".into());
        assert!(target.matches(&row) && saved.matches(&row));
        row.name = "b.txt".into();
        assert!(target.matches(&row) && !saved.matches(&row));
        row.root_id = 1;
        assert!(!target.matches(&row));
        row.root_id = 2;
        row.id = 14;
        row.name = "a.txt".into();
        assert!(!target.matches(&row) && saved.matches(&row));
    }

    #[test]
    fn summary_counts_nested_results_once_and_marks_missing_sizes() {
        let mut rows: Vec<Entry> = (1..=3)
            .map(|id| {
                serde_json::from_value(serde_json::json!({
                    "rootId": 1, "id": id, "kind": "file", "name": id.to_string(),
                    "category": "other", "size": 20
                }))
                .unwrap()
            })
            .collect();
        rows[0].kind = "directory".into();
        rows[0].size = None;
        let mut state = FileActions::default();
        state.select(&rows, None, 0, false, false);
        state.select(&rows, Some(0), 2, true, false);
        let sizes = std::collections::HashMap::from([(1, 100)]);
        assert_eq!(
            state.selection_summary(&rows, &sizes, false).status(),
            "3 selected - 140 B"
        );
        rows[1].trail.push(crate::Folder {
            id: 1,
            name: "parent".into(),
        });
        assert_eq!(
            state.selection_summary(&rows, &sizes, true).status(),
            "3 selected - at least 20 B"
        );
        rows[0].size = Some(100);
        assert_eq!(
            state.selection_summary(&rows, &sizes, true).status(),
            "3 selected - 120 B"
        );
    }

    #[test]
    fn disjoint_ranges_and_inverse_use_root_qualified_ids() {
        let rows: Vec<Entry> = (0..6).map(|i| serde_json::from_value(serde_json::json!({
            "rootId": 1 + i/3, "id": 1 + i%3, "kind": "file", "name": i.to_string(), "category": "other"
        })).unwrap()).collect();
        let mut state = FileActions::default();
        state.select(&rows, None, 0, false, false);
        state.select(&rows, Some(0), 3, false, true);
        state.select(&rows, Some(3), 5, true, true);
        let original = HashSet::from([(1, 1), (2, 1), (2, 2), (2, 3)]);
        assert_eq!(state.selected, original);
        assert_eq!(state.invert(&rows), Some(1));
        assert_eq!(state.selected, HashSet::from([(1, 2), (1, 3)]));
        assert_eq!(state.anchor, Some((1, 2)));
        assert_eq!(state.invert(&rows), Some(0));
        assert_eq!(state.selected, original);
    }

    #[test]
    fn selection_toggles_and_extends_from_a_stable_anchor() {
        let mut rows: Vec<Entry> = (1..=4)
            .map(|id| {
                serde_json::from_value(serde_json::json!({
            "rootId": 1, "id": id, "kind": "file", "name": id.to_string(), "category": "other"
        })).unwrap()
            })
            .collect();
        let mut state = FileActions::default();
        state.select(&rows, None, 2, false, false);
        state.select(&rows, Some(2), 0, true, false);
        assert_eq!(state.selected, HashSet::from([(1, 1), (1, 2), (1, 3)]));
        rows.reverse();
        state.select(&rows, Some(3), 0, true, false);
        assert_eq!(state.selected, HashSet::from([(1, 3), (1, 4)]));
        state.select(&rows, Some(0), 0, false, true);
        assert_eq!(state.selected, HashSet::from([(1, 3)]));
    }
}
