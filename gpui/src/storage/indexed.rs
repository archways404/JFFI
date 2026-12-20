//! One indexed location at a time. Two roots can include the same files.
use super::*;
use crate::navigation::path_label;
use gpui_component::{
    Selectable,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
    tooltip::Tooltip,
};
use serde::Deserialize;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Scope {
    root: i64,
    parent: Option<i64>,
}

impl Scope {
    async fn read(self, engine: &Engine, mode: &str) -> engine::Result<Report> {
        let args = [Some(self.root), self.parent]
            .into_iter()
            .flatten()
            .map(|id| id.to_string());
        let output = async_process::Command::from(engine.command())
            .arg("usage")
            .arg(&engine.db)
            .args(args)
            .arg(mode)
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|e| format!("Cannot read sizes. {e}"))?;
        Engine::decode("usage", &output)
    }
}

#[derive(Deserialize)]
struct Report {
    #[serde(default)]
    allocated: bool,
    #[serde(default, rename = "duplicateLinks")]
    duplicate_links: usize,
    trail: Vec<Folder>,
    size: u64,
    count: Option<usize>,
    missing: usize,
    partial: bool,
    files: Vec<Item>,
    folders: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    // Reuse Folder's byte-array decoder for both folder and file names.
    entry: Folder,
    size: u64,
    count: Option<usize>,
    missing: usize,
    partial: bool,
    category: String,
    trail: Vec<Folder>,
}

enum Target {
    Current,
    Folder(i64),
    File(i64),
}

#[derive(Default)]
pub(super) struct Indexed {
    scope: Option<Scope>,
    report: Option<engine::Result<Report>>,
    pub(super) reader: Option<Task<()>>,
    disk_reader: Option<Task<()>>,
    allocation: Option<engine::Result<Report>>,
    show_disk: bool,
    show_files: bool,
}

impl Indexed {
    pub(super) fn clear_measurement(&mut self) {
        self.disk_reader = None;
        self.allocation = None;
        self.show_disk = false;
    }

    fn selected_report(&self) -> Option<&Report> {
        if self.show_disk
            && let Some(Ok(disk)) = &self.allocation
        {
            return Some(disk);
        }
        self.report.as_ref()?.as_ref().ok()
    }

    fn preferred(&self, roots: &[Location], current: Option<i64>) -> Option<Scope> {
        let mut available = roots.iter().filter(|r| !r.indexing);
        if let Some(scope) = self.scope
            && available.clone().any(|r| r.root_id == scope.root)
        {
            return Some(scope);
        }
        let location = available
            .clone()
            .find(|r| Some(r.root_id) == current)
            .or_else(|| available.clone().find(|r| !r.offline))
            .or_else(|| available.next())?;
        Some(Scope {
            root: location.root_id,
            parent: None,
        })
    }
}

fn amount(size: u64, incomplete: bool) -> String {
    if incomplete && size == 0 {
        return "—".into();
    }
    let label = bytes(Some(size));
    if incomplete {
        format!("≥ {label}")
    } else {
        label
    }
}

fn files(count: usize) -> String {
    format!(
        "{} {}",
        table::item_number(count),
        if count == 1 { "file" } else { "files" }
    )
}

impl Report {
    // Re-check the entry ID at click time. The index may have refreshed while
    // a row was under the pointer. Clone only the path that is actually opened.
    fn destination(&self, target: Target) -> Option<(Vec<Folder>, Option<i64>)> {
        match target {
            Target::Current => Some((self.trail.clone(), None)),
            Target::Folder(id) => {
                let folder = self.folders.iter().find(|f| f.entry.id == id)?;
                let mut trail = self.trail.clone();
                trail.push(folder.entry.clone());
                Some((trail, None))
            }
            Target::File(id) => {
                let file = self.files.iter().find(|f| f.entry.id == id)?;
                Some((file.trail.clone(), Some(file.entry.id)))
            }
        }
    }

    fn summary(&self) -> String {
        let Some(count) = self.count else {
            return format!("{} indexed", bytes(Some(self.size)));
        };
        let mut detail = if count > 0 {
            format!("{} in {}", bytes(Some(self.size)), files(count))
        } else if self.missing > 0 || self.partial {
            "No known file sizes".into()
        } else {
            "No indexed files in this folder".into()
        };
        if self.missing > 0 {
            detail.push_str(&format!(" · {} without size data", files(self.missing)));
        }
        if self.duplicate_links > 0 {
            let n = self.duplicate_links;
            let unit = if n == 1 {
                "extra hard link"
            } else {
                "extra hard links"
            };
            detail.push_str(&format!(" · {} {unit} excluded", table::item_number(n)));
        }
        if self.partial {
            detail.push_str(" · Read limit reached. Only the files checked are shown.");
        }
        detail
    }
}

impl Item {
    fn has_content(&self) -> bool {
        self.size > 0 || self.count.is_some_and(|n| n > 0) || self.missing > 0 || self.partial
    }
}

// Subfolders contribute a share of the indexed bytes, not of disk capacity.
fn folder_meter(size: u64, total: u64, p: Palette) -> Div {
    div()
        .w(relative(0.24))
        .h(ui(5.))
        .rounded_full()
        .bg(rgba((p.line << 8) | 0x38))
        .child(
            div()
                .h_full()
                .rounded_full()
                .bg(rgb(p.accent))
                .w(relative(size as f32 / total.max(1) as f32)),
        )
}

impl Explorer {
    fn storage_query<'a>(&'a self, cx: &'a App) -> &'a Query {
        if self.storage.from_right
            && let Some(other) = &self.split
        {
            &other.read(cx).query
        } else {
            &self.query
        }
    }

    pub(super) fn refresh_indexed_storage(&mut self, cx: &mut Context<Self>) {
        if let Some(scope) = self
            .storage
            .indexed
            .preferred(&self.roots, self.storage_query(cx).root)
        {
            self.inspect_storage(scope.root, scope.parent, cx);
        } else {
            self.storage.indexed.clear_measurement();
            self.storage.indexed.reader = None;
            self.storage.indexed.scope = None;
            self.storage.indexed.report = None;
            cx.notify();
        }
    }

    pub(super) fn inspect_storage(
        &mut self,
        root: i64,
        parent: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        let scope = Scope { root, parent };
        let index = &mut self.storage.indexed;
        if index.scope == Some(scope) && index.reader.is_some() {
            return;
        }
        // A scope change drops the pending task and kills just that read-only
        // engine process. Never wait for a whole drive before showing a folder.
        index.reader = None;
        index.clear_measurement();
        if index.scope != Some(scope) {
            index.report = None;
            index.scope = Some(scope);
        }
        // Keep the previous ranking during refresh. On a new scope the saved
        // folder totals can paint before the full file ranking is available.
        let overview = if !index.show_files && !matches!(index.report, Some(Ok(_))) {
            let engine = self.engine.clone();
            Some(cx.background_spawn(async move { scope.read(&engine, "--folders").await }))
        } else {
            None
        };
        let engine = self.engine.clone();
        let task = cx.background_spawn(async move { scope.read(&engine, "--complete").await });
        index.reader = Some(cx.spawn(async move |this, cx| {
            if let Some(overview) = overview
                && let Ok(report) = overview.await
                && report.folders.iter().any(Item::has_content)
            {
                let _ = this.update(cx, |this, cx| {
                    let index = &mut this.storage.indexed;
                    if index.scope == Some(scope) {
                        index.report = Some(Ok(report));
                        cx.notify();
                    }
                });
            }
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let index = &mut this.storage.indexed;
                if index.scope == Some(scope) {
                    index.reader = None;
                    index.report = Some(result);
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    // Only an explicit click starts filesystem work. Dropping this task
    // kills its dedicated read-only engine process, including on navigation.
    fn measure_allocation(&mut self, cx: &mut Context<Self>) {
        let index = &mut self.storage.indexed;
        if index.disk_reader.take().is_some() {
            cx.notify();
            return;
        }
        let Some(scope) = index.scope else { return };
        let Some(location) = self.roots.iter().find(|r| r.root_id == scope.root) else {
            return self.inform("Choose an indexed location to measure", cx);
        };
        if location.indexing {
            return self.inform(
                "Wait for indexing to finish before measuring space on disk",
                cx,
            );
        }
        if location.offline {
            return self.inform("Reconnect the drive to measure space on disk", cx);
        }
        index.allocation = None;
        let engine = self.engine.clone();
        let read = cx.background_spawn(async move { scope.read(&engine, "--allocated").await });
        index.disk_reader = Some(cx.spawn(async move |this, cx| {
            let result = read.await.and_then(|report| {
                if report.allocated {
                    Ok(report)
                } else {
                    Err("The indexing engine needs updating.".into())
                }
            });
            let _ = this.update(cx, |this, cx| {
                let index = &mut this.storage.indexed;
                if index.scope != Some(scope) || !this.storage.open {
                    return;
                }
                index.disk_reader = None;
                index.show_disk = result.is_ok();
                index.allocation = Some(result);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn size_choices(&self, logical: &Report, offline: bool, p: Palette, cx: &Context<Self>) -> Div {
        let index = &self.storage.indexed;
        let disk = index.allocation.as_ref().and_then(|r| r.as_ref().ok());
        let selected = disk.is_some() && index.show_disk;
        let busy = index.disk_reader.is_some();
        let logical_size = amount(logical.size, logical.missing > 0 || logical.partial);
        let mut choices = div().flex().items_center().flex_wrap().gap_1().child(
            Button::new("storage-logical")
                .small()
                .ghost()
                .selected(!selected)
                .label(format!("File size  {logical_size}"))
                .tooltip("Total file lengths saved in the index, including each hard link")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.storage.indexed.show_disk = false;
                    cx.notify();
                })),
        );
        if let Some(report) = disk {
            let size = amount(report.size, report.missing > 0);
            choices = choices.child(
                Button::new("storage-allocated")
                    .small()
                    .ghost()
                    .selected(selected)
                    .label(format!("On disk  {size}"))
                    .tooltip("Rank by allocated bytes from the last measurement")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.storage.indexed.show_disk = true;
                        cx.notify();
                    })),
            );
        } else if busy {
            choices = choices.child(
                div()
                    .pl_2()
                    .text_xs()
                    .text_color(rgb(p.muted))
                    .child("Measuring on disk…"),
            );
        }
        if !offline {
            let label = if busy {
                "Cancel"
            } else if disk.is_some() {
                "Measure again"
            } else {
                "Measure on disk"
            };
            choices = choices.child(
                Button::new("storage-measure").small().ghost()
                    .label(label)
                    .tooltip(if busy {
                        "Stop checking disk allocation"
                    } else {
                        "Check current allocation for indexed files. A whole drive can take a while."
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.measure_allocation(cx))),
            );
        }
        let mut block = div().flex().flex_col().gap_1().child(choices);
        let note = if matches!(index.allocation, Some(Err(_))) {
            Some("Couldn’t measure this location. Check drive access and try again.")
        } else if selected {
            Some("Counts hard links once. Clones may share space, so deleting files may free less.")
        } else if offline {
            Some("Reconnect the drive to measure space on disk.")
        } else {
            None
        };
        if let Some(text) = note {
            block = block.child(div().text_xs().text_color(rgb(p.muted)).child(text));
        }
        block
    }

    pub(crate) fn storage_up(&mut self, cx: &mut Context<Self>) {
        let index = &self.storage.indexed;
        let Some(scope) = index.scope.filter(|s| s.parent.is_some()) else {
            return;
        };
        let parent = index
            .selected_report()
            .and_then(|report| report.trail.iter().rev().nth(1))
            .map(|f| f.id);
        self.focus_storage(scope.root, parent, cx);
    }

    fn open_indexed_folder(
        &mut self,
        root: i64,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = &self.storage.indexed;
        if index.scope.map(|s| s.root) != Some(root) {
            return;
        }
        let Some((trail, select)) = index
            .selected_report()
            .and_then(|data| data.destination(target))
        else {
            return;
        };
        self.close_storage(window, cx);
        self.in_active_pane(cx, |pane, cx| {
            if !pane.roots.iter().any(|r| r.root_id == root && !r.indexing) {
                return pane.inform("Indexed location unavailable", cx);
            }
            // Offline roots can still be browsed through the saved index.
            pane.navigate_to(root, trail, select, window, cx);
        });
    }

    fn location_menu(&self, root: i64, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        Button::new("storage-roots")
            .ghost()
            .compact()
            .label("Location")
            .dropdown_caret(true)
            .accessibility_label("Choose indexed location")
            .small()
            .dropdown_menu(move |mut menu, _, cx| {
                if let Some(view) = view.upgrade() {
                    let explorer = view.read(cx);
                    let query = explorer.storage_query(cx);
                    let choose = |label: String, id: i64, folder: Option<i64>| {
                        let owner = view.downgrade();
                        PopupMenuItem::new(label)
                            .checked(
                                root == id
                                    && explorer.storage.indexed.scope.and_then(|s| s.parent)
                                        == folder,
                            )
                            .on_click(move |_, _, cx| {
                                let _ =
                                    owner.update(cx, |this, cx| this.focus_storage(id, folder, cx));
                            })
                    };
                    if let Some(id) = query.root
                        && let Some(folder) = query.trail.last()
                        && !query.searching()
                        && explorer
                            .roots
                            .iter()
                            .any(|r| r.root_id == id && !r.indexing)
                    {
                        menu = menu
                            .item(choose(
                                format!("Current folder · {}", folder.name),
                                id,
                                Some(folder.id),
                            ))
                            .separator();
                    }
                    for location in explorer.roots.iter().filter(|r| !r.indexing) {
                        let id = location.root_id;
                        let path = path_label(&location.path, &[]);
                        let label = if location.offline {
                            format!("{path} · Offline")
                        } else {
                            path
                        };
                        menu = menu.item(choose(label, id, None));
                    }
                }
                menu
            })
    }

    pub(super) fn indexed_storage(&self, p: Palette, compact: bool, cx: &mut Context<Self>) -> Div {
        let index = &self.storage.indexed;
        let mut panel = div().flex().flex_col().gap_2().text_size(ui(13.));
        let mut header = row().gap_2().child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(ui(16.))
                .child("Indexed files"),
        );
        let Some(scope) = index.preferred(&self.roots, self.storage_query(cx).root) else {
            let message = if self.roots.is_empty() {
                "Index a drive or folder to compare file and folder sizes."
            } else {
                "Sizes will be available when indexing finishes."
            };
            return panel.child(header).child(
                row()
                    .child(div().flex_1().text_color(rgb(p.muted)).child(message))
                    .child(
                        Button::new("storage-index")
                            .small()
                            .ghost()
                            .label("Manage indexing")
                            .on_click(cx.listener(|this, _, _, cx| this.open_drives(cx))),
                    ),
            );
        };
        if index.scope != Some(scope) {
            // Roots can finish loading (or disappear) while this page is visible.
            let owner = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = owner.update(cx, |this, cx| {
                    if this.storage.open && this.storage.indexed.scope != Some(scope) {
                        this.refresh_indexed_storage(cx);
                    }
                });
            });
            return panel.child(header);
        }
        let root = scope.root;
        let location = self.roots.iter().find(|r| r.root_id == root).unwrap();
        let report = index.selected_report();
        let trail = report.map_or(&[][..], |v| v.trail.as_slice());
        let path = self.location_labels.trail(location.root_id, trail);
        let tooltip = path_label(&location.path, trail);
        if compact {
            panel = panel.child(
                header
                    .child(div().flex_1())
                    .child(self.location_menu(root, cx)),
            );
            header = row().gap_2();
        }
        let path_row = header
            .when(!compact, |line| {
                line.child(
                    div()
                        .ml_1()
                        .h(ui(15.))
                        .w(px(1.))
                        .bg(rgba((p.line << 8) | 0x48)),
                )
            })
            .when(scope.parent.is_some(), |line| {
                line.child(
                    tool(
                        "storage-up",
                        Icon::ArrowUp,
                        "Inspect parent folder (Alt+Up)",
                    )
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.storage_up(cx))),
                )
            })
            .child(
                div()
                    .id("storage-path")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_ellipsis_middle()
                    .text_color(rgb(p.muted))
                    .child(path)
                    .tooltip(move |w, cx| Tooltip::new(tooltip.clone()).build(w, cx)),
            )
            .when(location.offline, |line| {
                line.child(
                    div()
                        .text_xs()
                        .text_color(rgb(p.muted))
                        .child("Offline · Saved index"),
                )
            })
            .when(!compact, |line| line.child(self.location_menu(root, cx)))
            .when(report.is_some(), |line| {
                line.child(
                    tool("storage-open", Icon::FolderOpen, "Open folder in JFFI")
                        .small()
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.open_indexed_folder(root, Target::Current, w, cx);
                        })),
                )
            });
        panel = panel.child(path_row);
        let Some(data) = report else {
            let message = if index.reader.is_some() {
                "Calculating sizes from the index…"
            } else {
                "Couldn’t read these sizes. Refresh or choose another indexed location."
            };
            return panel.child(div().text_xs().text_color(rgb(p.muted)).child(message));
        };
        if let Some(Ok(logical)) = index.report.as_ref() {
            panel = panel.child(self.size_choices(logical, location.offline, p, cx));
        }
        let summary = if data.count.is_none() {
            format!("{} · Counting files…", data.summary())
        } else if index.reader.is_some() && !data.allocated {
            format!("{} · Updating…", data.summary())
        } else {
            data.summary()
        };
        let explanation = if data.allocated {
            "Current blocks allocated to indexed files. Hard links count once per measurement. Folder metadata, unindexed data and snapshots are excluded."
        } else {
            "Total length of indexed files, including subfolders. Sparse files and shared data can use less disk space. Unindexed files are excluded."
        };
        let detail = div()
            .id("storage-file-lengths")
            .min_w_0()
            .text_xs()
            .text_color(rgb(p.muted))
            .child(summary)
            .tooltip(move |w, cx| Tooltip::new(explanation).build(w, cx));
        let has_folders = data.folders.iter().any(Item::has_content);
        let has_files = !data.files.is_empty();
        if !has_folders && !has_files {
            return panel.child(detail);
        }
        let folders = has_folders && (!index.show_files || !has_files);
        let mut switch = row()
            .gap_0()
            .rounded_md()
            .p(ui(2.))
            .bg(rgba((p.text << 8) | 0x0e));
        for (is_files, label, id, available) in [
            (false, "Folders", "size-folders", has_folders),
            (true, "Largest files", "size-files", has_files),
        ] {
            switch = switch.child(
                Button::new(id)
                    .ghost()
                    .small()
                    .label(label)
                    .selected(folders != is_files)
                    .disabled(!available)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.storage.indexed.show_files = is_files;
                        cx.notify();
                    })),
            );
        }
        panel
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .items_center()
                    .justify_between()
                    .child(switch)
                    .child(detail),
            )
            .child(self.ranking(location, data, folders, compact, p, cx))
    }

    fn ranking(
        &self,
        location: &Location,
        report: &Report,
        folders: bool,
        compact: bool,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let items = if folders {
            &report.folders
        } else {
            &report.files
        };
        let mut list = div().flex().flex_col().min_w_0();

        let root = location.root_id;
        let parent = path_label(&location.path, &report.trail);
        for item in items.iter().filter(|item| !folders || item.has_content()) {
            let id = item.entry.id;
            let path = (!folders).then(|| path_label(&location.path, &item.trail));
            let target =
                std::path::Path::new(path.as_deref().unwrap_or(&parent)).join(&item.entry.name);
            let action = if folders {
                "Explore sizes"
            } else {
                "Show in folder"
            };
            let tip = format!("{action} · {}", target.display());
            let context = if folders {
                Some(if item.partial {
                    "Partial results".into()
                } else if report.size > 0 && !report.partial && report.missing == 0 {
                    let share = 100. * item.size as f64 / report.size as f64;
                    let percent = if share > 0. && share < 0.1 {
                        "<0.1%".into()
                    } else {
                        format!("{share:.1}%")
                    };
                    match item.count {
                        Some(count) => format!("{} · {percent}", files(count)),
                        None => percent,
                    }
                } else {
                    item.count.map_or_else(
                        || "Counting files…".into(),
                        |count| files(count + item.missing),
                    )
                })
            } else if report.folders.is_empty() && item.trail == report.trail {
                None
            } else if item.trail == report.trail {
                Some("This folder".into())
            } else {
                let relative = item
                    .trail
                    .strip_prefix(report.trail.as_slice())
                    .unwrap_or(&item.trail);
                Some(
                    relative
                        .iter()
                        .map(|part| part.name.as_str())
                        .collect::<Vec<_>>()
                        .join("  ›  "),
                )
            };
            let art = if folders {
                self.settings
                    .folder_icon
                    .resolve(&item.entry.name)
                    .art(p, 24.)
                    .into_any_element()
            } else {
                view::file_art(&item.entry.name, &item.category, p, 21.)
            };
            let name = div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(ui(2.))
                .child(
                    div()
                        .truncate()
                        .text_ellipsis_middle()
                        .font_weight(FontWeight::MEDIUM)
                        .child(item.entry.name.clone()),
                )
                .when_some(context, |s, detail| {
                    s.child(
                        div()
                            .text_xs()
                            .text_color(rgb(p.muted))
                            .truncate()
                            .text_ellipsis_middle()
                            .child(detail),
                    )
                });
            let line = row()
                .id(("usage-entry", id as usize))
                .gap_3()
                .px_2()
                .h(ui(52.))
                .rounded_md()
                .cursor_pointer()
                .role(Role::Button)
                .aria_label(tip.clone())
                .hover(move |s| s.bg(rgba((p.text << 8) | 0x10)))
                .child(art)
                .child(name)
                .when(
                    folders
                        && !compact
                        && report.size > 0
                        && !report.partial
                        && report.missing == 0,
                    |s| s.child(folder_meter(item.size, report.size, p)),
                )
                .child(
                    div()
                        .w(ui(80.))
                        .flex_shrink_0()
                        .text_right()
                        .child(amount(item.size, item.partial || item.missing > 0)),
                )
                .when(folders, |el| {
                    el.child(
                        tool(
                            "open-indexed-folder",
                            Icon::FolderOpen,
                            "Open folder in JFFI",
                        )
                        .small()
                        .on_click(cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            this.open_indexed_folder(root, Target::Folder(id), w, cx);
                        })),
                    )
                })
                .when(!folders, |el| el.child(icon(Icon::FolderOpen, p.muted)))
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                .on_click(cx.listener(move |this, _, w, cx| {
                    if folders {
                        this.focus_storage(root, Some(id), cx);
                    } else {
                        this.open_indexed_folder(root, Target::File(id), w, cx);
                    }
                }));
            list = list.child(line);
        }
        list
    }
}

#[cfg(test)]
mod tests {
    use super::{Engine, Indexed, Item, Location, Query, Report, Scope, Target, amount};

    fn location(root_id: i64, offline: bool, indexing: bool) -> Location {
        Location {
            root_id,
            path: format!("root-{root_id}"),
            identity: None,
            offline,
            indexing,
        }
    }

    #[test]
    fn prefer_the_active_root_and_keep_a_selected_offline_scope() {
        let roots = [
            location(1, false, true),
            location(2, true, false),
            location(3, false, false),
            location(4, false, false),
        ];
        let mut index = Indexed::default();
        assert_eq!(index.preferred(&[], None), None);
        assert_eq!(index.preferred(&roots[..1], Some(1)), None);
        assert_eq!(index.preferred(&roots[..2], Some(1)).unwrap().root, 2);
        assert_eq!(index.preferred(&roots, Some(1)).unwrap().root, 3);
        assert_eq!(index.preferred(&roots, Some(4)).unwrap().root, 4);
        index.scope = Some(Scope {
            root: 2,
            parent: Some(9),
        });
        assert_eq!(index.preferred(&roots, Some(3)), index.scope);
        assert_eq!(
            index.preferred(&roots[2..], Some(3)),
            Some(Scope {
                root: 3,
                parent: None
            })
        );
    }

    #[test]
    fn unknown_and_partial_sizes_are_not_displayed_as_complete_or_empty() {
        assert_eq!(amount(0, false), "0 B");
        assert_eq!(amount(0, true), "—");
        assert_eq!(amount(7, true), "≥ 7 B");
        let mut report: Report = serde_json::from_str(
            r#"{"trail":[],"size":0,"count":0,"missing":0,"partial":false,"files":[],"folders":[]}"#,
        ).unwrap();
        assert_eq!(report.summary(), "No indexed files in this folder");
        report.missing = 1;
        assert_eq!(
            report.summary(),
            "No known file sizes · 1 file without size data"
        );
        report.count = Some(2);
        report.size = 50;
        report.partial = true;
        assert!(
            report
                .summary()
                .starts_with("50 B in 2 files · 1 file without size data")
        );
        assert!(report.summary().contains("Read limit reached"));
    }

    #[test]
    fn indexed_file_names_can_contain_non_utf8_bytes() {
        let item: Item = serde_json::from_str(
            r#"{"entry":{"id":7,"name":[97,255]},"size":4,"count":1,"missing":0,"partial":false,
                "category":"other","trail":[{"id":2,"name":[98,255]}]}"#,
        )
        .unwrap();
        assert_eq!(item.entry.name, "a�");
        assert_eq!(item.trail[0].name, "b�");
    }

    #[test]
    #[cfg(target_os = "macos")]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn switching_between_allocated_and_indexed_usage_keeps_navigation_and_clears_on_refresh() {
        use std::{fs, os::unix::fs::MetadataExt};
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("Drive");
        let nested = folder.join("Projects");
        fs::create_dir_all(&nested).unwrap();
        let file = nested.join("recording.mov");
        fs::write(&file, [1; 16]).unwrap();
        let length = 128 * 1024 * 1024;
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(length)
            .unwrap();
        fs::hard_link(&file, nested.join("second.mov")).unwrap();
        let mut engine = Engine::with_profile(Some(temp.path())).unwrap();
        engine.exe = std::env::var_os("JFFI_TEST_ENGINE").unwrap().into();
        engine.run::<serde_json::Value>("scan", [&folder]).unwrap();
        let scope = Scope {
            root: engine.roots().unwrap()[0].root_id,
            parent: None,
        };
        let mut index = Indexed {
            scope: Some(scope),
            report: Some(gpui::block_on(scope.read(&engine, "--complete"))),
            allocation: Some(gpui::block_on(scope.read(&engine, "--allocated"))),
            ..Default::default()
        };
        let logical = index.selected_report().unwrap();
        assert_eq!(logical.size, length * 2);
        let id = logical.folders[0].entry.id;
        index.show_disk = true;
        let disk = index.selected_report().unwrap();
        assert!(disk.allocated);
        assert_eq!(disk.size, fs::metadata(&file).unwrap().blocks() * 512);
        assert_eq!(disk.duplicate_links, 1);
        assert!(disk.summary().contains("1 extra hard link"));
        assert!(disk.destination(Target::Folder(id)).is_some());
        index.clear_measurement();
        assert!(!index.show_disk && index.allocation.is_none());
        assert_eq!(index.selected_report().unwrap().size, length * 2);
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn usage_targets_match_the_explorer_listing_even_after_the_tree_is_removed() {
        use std::fs;

        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("Root");
        let nested = folder.join("Pictures").join("Summer");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("image.jpg"), [0; 320]).unwrap();
        fs::write(folder.join("image.jpg"), [0; 4]).unwrap();
        let engine = Engine {
            exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
            db: temp.path().join("index.sqlite"),
            search: Default::default(),
        };
        let _: serde_json::Value = engine.run("scan", [&folder]).unwrap();
        let root = engine.roots().unwrap()[0].root_id;
        fs::remove_dir_all(&folder).unwrap();
        let mut scope = Scope { root, parent: None };
        let overview = gpui::block_on(scope.read(&engine, "--folders")).unwrap();
        assert_eq!(overview.summary(), "324 B indexed");
        assert!(overview.folders[0].has_content());
        assert_eq!(overview.folders[0].count, None);
        assert_eq!(overview.folders[0].size, 320);
        let report = gpui::block_on(scope.read(&engine, "--complete")).unwrap();
        assert_eq!(report.size, 324);
        assert_eq!(report.folders[0].size, 320);
        let file = &report.files[0];
        assert_eq!(file.trail.len(), 2);
        assert_eq!(file.trail[0].id, report.folders[0].entry.id);
        let (trail, selected) = report.destination(Target::File(file.entry.id)).unwrap();
        assert_eq!(selected, Some(file.entry.id));
        let (subfolder, selection) = report
            .destination(Target::Folder(file.trail[0].id))
            .unwrap();
        assert!(selection.is_none());
        assert!(subfolder == trail[..1]);
        assert!(report.destination(Target::File(999999)).is_none());
        scope.parent = Some(file.trail[1].id);
        let child = gpui::block_on(scope.read(&engine, "--complete")).unwrap();
        assert!(child.trail == trail);
        assert!(child.destination(Target::Current).unwrap().0 == trail);
        let query = Query {
            root: Some(root),
            trail,
            ..Default::default()
        };
        let rows = engine.entries(&query).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, file.entry.id);
        assert_eq!(rows[0].name, file.entry.name);
    }
}
