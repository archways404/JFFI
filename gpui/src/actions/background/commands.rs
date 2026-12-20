use super::*;

// Declaration order is the visual order. The layout can prioritize, for
// example, transfers in a split pane without rearranging the remaining tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Action {
    NewFolder,
    NewFile,
    File(FileTool),
    SelectAll,
    Open,
    CopyPath,
    Pin(bool),
    Index,
    Analyze,
    Refresh,
    NewWindow,
    Menu(Options),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum FileTool {
    Trash,
    Cut,
    Copy,
    Paste,
    Rename,
    CopyAcross,
    MoveAcross,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Options {
    Sort,
    View,
    Columns,
    Thumbnails,
}

pub(super) struct Info {
    pub id: &'static str,
    pub icon: Icon,
    pub label: &'static str,
    pub tip: &'static str,
}

impl Info {
    fn new(id: &'static str, icon: Icon, label: &'static str) -> Self {
        Self {
            id,
            icon,
            label,
            tip: label,
        }
    }

    fn tip(mut self, text: &'static str) -> Self {
        self.tip = text;
        self
    }
}

impl FileTool {
    fn command(self) -> Command {
        match self {
            Self::Cut => Command::Stage(false),
            Self::Copy => Command::Stage(true),
            Self::Paste => Command::PasteHere,
            Self::Rename => Command::RenameSelection,
            Self::Trash => Command::Trash,
            Self::CopyAcross => Command::SendToPane(true),
            Self::MoveAcross => Command::SendToPane(false),
        }
    }

    fn info(self, secondary: bool) -> Info {
        let (id, tip) = match self {
            Self::Cut => ("cut-items", "Cut (Ctrl+X)"),
            Self::Copy => ("copy-items", "Copy (Ctrl+C)"),
            Self::Paste => ("paste-items", "Paste (Ctrl+V)"),
            Self::CopyAcross => ("peer-copy", "Copy to other pane (Shift+F5)"),
            Self::MoveAcross => ("peer-move", "Move to other pane (Shift+F6)"),
            Self::Rename => ("rename-items", "Rename (F2)"),
            Self::Trash if cfg!(target_os = "macos") => ("trash-items", "Move to Trash (⌘⌫)"),
            Self::Trash => ("trash-items", "Move to Recycle Bin (Delete)"),
        };
        let command = self.command();
        let icon = match self {
            Self::MoveAcross if secondary => Icon::ArrowLeftToLine,
            Self::MoveAcross => Icon::ArrowRightToLine,
            _ => command.glyph(),
        };
        Info::new(id, icon, command.label()).tip(tip)
    }
}

impl Action {
    pub(super) fn info(self, secondary: bool) -> Info {
        use Action::*;
        use Options::*;
        match self {
            NewFolder => {
                Info::new("create", Icon::FolderPlus, "New folder").tip("New folder (Ctrl+Shift+N)")
            }
            NewFile => Info::new("create-file", Icon::FilePlus, "New text document")
                .tip("New text document (Ctrl+Alt+N)"),
            File(tool) => tool.info(secondary),
            Open => {
                Info::new("browse", Icon::FolderOpen, "Open folder…").tip("Open folder (Ctrl+O)")
            }
            CopyPath => Info::new("copy-folder-path", Icon::Link, "Copy folder path")
                .tip("Copy folder path (Ctrl+Shift+L)"),
            Pin(false) => Info::new("pin-here", Icon::Pin, "Pin folder"),
            Pin(true) => Info::new("pin-here", Icon::PinOff, "Unpin folder"),
            Index => Info::new("index-folder", Icon::HardDrive, "Index this folder…"),
            Refresh => {
                Info::new("refresh-folder", Icon::RotateCw, "Refresh").tip("Refresh listing (F5)")
            }
            Analyze => Info::new("analyze-folder", Icon::ChartPie, "Analyze storage"),
            SelectAll => {
                Info::new("select-all", Icon::ListChecks, "Select all").tip("Select all (Ctrl+A)")
            }
            Menu(Sort) => Info::new("sort-by", Icon::ArrowUpDown, "Sort by"),
            Menu(View) => Info::new("folder-view", Icon::LayoutGrid, "View"),
            Menu(Columns) => Info::new("folder-columns", Icon::Columns3, "Columns"),
            Menu(Thumbnails) => Info::new("thumbnail-size", Icon::Scaling, "Thumbnail size")
                .tip("Thumbnail size (Ctrl+wheel)"),
            NewWindow => Info::new("new-window", Icon::ExternalLink, "Open in new window")
                .tip("Open in new window (Ctrl+N)"),
        }
    }
}

impl Explorer {
    pub(super) fn analysis_target(&self) -> Option<Key> {
        self.indexed_destination()
            .filter(|(root, _)| self.roots.iter().any(|r| r.root_id == *root && !r.indexing))
    }

    pub(super) fn toolbar_busy(&self) -> bool {
        self.loading || self.edit.is_some() || self.operation.is_some()
    }

    pub(super) fn action_enabled(&self, action: Action) -> bool {
        use Action::*;
        if self.toolbar_busy() {
            return false;
        }
        match action {
            NewFolder | NewFile => {
                self.writable_folder() && !self.transferring() && self.pending_selection.is_none()
            }
            Index => self.query.browsing() && !self.transferring() && !self.listing_failed,
            Pin(pinned) => self.folder_pinned() == Some(pinned),
            Analyze => self.analysis_target().is_some(),
            SelectAll => !self.rows.is_empty() && self.pending_selection.is_none(),
            CopyPath => !self.query.searching(),
            File(tool) => self.file_command_enabled(tool),
            Open | Refresh | NewWindow | Menu(_) => true,
        }
    }

    // Always check again at activation. A watcher, transfer or clipboard
    // change can invalidate a command while its menu is open.
    pub(super) fn run_action(
        &mut self,
        action: Action,
        position: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use Action::*;
        if !self.action_enabled(action) {
            return;
        }
        self.focus.focus(w, cx);
        match action {
            NewFolder => self.start_edit(EditAction::NewFolder, w, cx),
            NewFile => self.start_edit(EditAction::NewFile, w, cx),
            Open => self.pick_folder(w, cx),
            CopyPath => self.copy_address(cx),
            Pin(_) => self.toggle_current_pin(cx),
            Index => self.confirm_index(w, cx),
            Refresh => self.refresh(None, cx),
            Analyze => {
                if let Some((root, folder)) = self.analysis_target() {
                    self.analyze_folder(root, (folder != 0).then_some(folder), w, cx);
                }
            }
            SelectAll => self.apply_folder_selection(FolderSelection::All, cx),
            NewWindow => self.new_window(cx),
            Menu(options) => self.open_folder_menu(Popup::Options(options), position, w, cx),
            File(tool) => tool.command().execute(self, w, cx),
        }
    }
}
