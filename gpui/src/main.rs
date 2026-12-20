#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod actions;
mod address;
mod benchmark;
mod browse;
mod dashboard;
mod drives;
mod edit;
mod engine;
mod icon;
mod indexed_path;
mod motion;
mod navigation;
mod panes;
mod preview;
mod search;
mod settings;
mod smooth;
mod storage;
mod table;
mod tabs;
mod view;
mod watch;
#[cfg(windows)]
mod window_accessibility;
mod window_frame;
mod worker;

use edit::{Edit, EditAction};
use engine::{Engine, Entry, Folder, Location, PAGE, Query};
use gpui::{prelude::*, *};
use gpui_component::{
    Root, Theme, ThemeMode,
    input::{InputEvent, InputState},
};
use settings::ui;
use std::{ffi::OsString, sync::Arc, time::Duration};

struct Explorer {
    smooth: smooth::Smooth,
    split: Option<Entity<Explorer>>,
    opening_split: Option<Task<()>>,
    parent_pane: Option<WeakEntity<Explorer>>,
    pane_listeners: Vec<Subscription>,
    right_active: bool,
    key_from_secondary: bool,
    split_ratio: f32,
    console_insets: settings::ConsoleInsets,
    seeded: bool,
    secondary: bool,
    window_handle: AnyWindowHandle,
    caption: Option<(Option<EntityId>, u64, Option<&'static str>)>,
    engine: Engine,
    search: Entity<InputState>,
    address: address::Address,
    name: Entity<InputState>,
    edit: Option<Edit>,
    name_walk: Option<edit::Walk>,
    roots: Vec<Location>,
    location_labels: navigation::Labels,
    places: [Option<std::path::PathBuf>; 4],
    query: Query,
    rows: Arc<Vec<Entry>>,
    live_snapshot: Option<browse::Snapshot>,
    page_keys: table::PageKeys,
    more: bool,
    loading: bool,
    listing_delay: Option<Task<()>>,
    listing_failed: bool,
    operation: Option<&'static str>,
    error: Option<String>,
    info: Option<SharedString>,
    info_timer: Option<Task<()>>,
    request: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    layout: navigation::Layout,
    tabs: tabs::Tabs,
    restoring: Option<tabs::Position>,
    back: Vec<navigation::Visit>,
    forward: Vec<navigation::Visit>,
    drives_collapsed: bool,
    storage: storage::Storage,
    dashboard: dashboard::Dashboard,
    gallery: bool,
    inspector: bool,
    gallery_cols: usize,
    view_anchor: Option<view::Anchor>,
    zoom_wheel: view::ZoomWheel,
    motion: motion::Motion,
    dates: view::DateCache,
    file_width: f32,
    grid: view::Grid,
    resizing: Option<view::Resizing>,
    pin_editor: Option<view::PinEditor>,
    opening_search: Option<Task<()>>,
    settings: settings::Settings,
    drives: drives::Drives,
    preview: preview::Preview,
    actions: actions::FileActions,
    bench: Option<benchmark::Benchmark>,
    listing_probe: Option<benchmark::ListingProbe>,
    sizes: table::FolderSizes,
    appending: bool,
    pending_selection: Option<actions::FolderSelection>,
    last_visual: std::time::Instant,
    repaint_pending: bool,

    selected: Option<usize>,
    focus: FocusHandle,
    sync: String,
    sync_recovery: Option<worker::Recovery>,
    sync_watch: Option<Task<()>>,
    revision: Option<String>,
    generation: u64,
    location_revision: u64,
    rename_refresh: Option<Subscription>,
}

impl Explorer {
    fn new(
        engine: Engine,
        seed: Option<tabs::Tab>,
        secondary: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let engine = engine.for_pane();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search files"));
        cx.subscribe(&search, |this, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                let term = input.read(cx).value().trim().to_owned();
                if term != this.query.term.as_str() {
                    this.query.set_search_term(term);
                    this.refilter(true, cx);
                }
            }
        })
        .detach();
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name"));
        cx.subscribe_in(&name, window, |this, _, event, w, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.save_name(w, cx);
            } else if matches!(event, InputEvent::Change)
                && this.edit.is_some()
                && this.error.take().is_some()
            {
                cx.notify();
            }
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.on_blur(&focus, window, |this, _, cx| {
            this.cancel_typeahead();
            cx.notify();
        })
        .detach();
        let layout = navigation::Layout::shared(&engine, cx);
        Self::watch_search_activity(cx);
        let mut this = Self {
            smooth: Default::default(),
            split: None,
            opening_split: None,
            parent_pane: None,
            pane_listeners: vec![],
            right_active: false,
            key_from_secondary: false,
            split_ratio: 0.5,
            console_insets: Default::default(),
            seeded: seed.is_some(),
            secondary,
            window_handle: window.window_handle(),
            caption: None,
            places: [
                dirs::desktop_dir(),
                dirs::download_dir(),
                dirs::document_dir(),
                dirs::picture_dir(),
            ],
            gallery: layout.gallery,
            inspector: layout.inspector,
            gallery_cols: 1,
            view_anchor: None,
            zoom_wheel: Default::default(),
            motion: Default::default(),
            dates: Default::default(),
            file_width: 900.,
            grid: Default::default(),
            resizing: None,
            pin_editor: None,
            opening_search: None,
            layout,
            settings: settings::Settings::shared(&engine.db, cx),
            drives: Default::default(),
            actions: Default::default(),
            preview: Default::default(),
            tabs: Default::default(),
            restoring: None,
            back: vec![],
            forward: vec![],
            drives_collapsed: benchmark::folder::hide_drives(
                &std::env::args_os().skip(1).collect::<Vec<_>>(),
            ),
            storage: Default::default(),
            dashboard: Default::default(),
            bench: None,
            listing_probe: None,
            sizes: Default::default(),
            appending: false,
            pending_selection: None,
            last_visual: std::time::Instant::now(),
            repaint_pending: false,
            engine,
            search,
            address: Default::default(),
            name,
            edit: None,
            name_walk: None,
            roots: vec![],
            location_labels: Default::default(),
            query: Query::default(),
            rows: Default::default(),
            live_snapshot: None,
            page_keys: Default::default(),
            more: false,
            loading: false,
            listing_delay: None,
            listing_failed: false,
            operation: None,
            error: None,
            info: None,
            info_timer: None,
            request: None,
            scroll: UniformListScrollHandle::new(),
            selected: None,
            focus,
            sync: String::new(),
            sync_recovery: None,
            sync_watch: None,
            revision: None,
            generation: 0,
            location_revision: 0,
            rename_refresh: None,
        };
        if benchmark::enabled() {
            this.gallery = false;
            this.inspector = false;
            this.settings.apply(window, cx);
            if benchmark::input::enabled() {
                benchmark::input::begin(&mut this, window, cx);
                return this;
            }
            if benchmark::live::enabled() {
                benchmark::live::begin(&mut this, window, cx);
                return this;
            }
            this.bench = Some(benchmark::Benchmark::begin(&mut this));
            this.count_listing(cx);
            if this.query.searching() {
                this.search.update(cx, |field, cx| {
                    field.set_value(this.query.term.as_str().to_owned(), window, cx)
                });
            }
            return this;
        }
        this.watch_renames(cx);
        this.init_address(window, cx);
        if let Some(tab) = seed {
            this.seed_tab(tab);
            this.search.update(cx, |field, cx| {
                field.set_value(this.query.term.as_str().to_owned(), window, cx)
            });
        }
        this.init_settings(window, cx);
        let restore = !secondary && this.init_session(cx);
        if secondary {
            this.refresh_index(None, false, cx);
        } else {
            #[cfg(target_os = "macos")]
            this.watch_disk_access(window, cx);
            this.init_drives(restore, cx);
            if !this.seeded && this.settings.start_dashboard && !this.setting_up() {
                this.dashboard.open = true;
            }
            let weak = cx.weak_entity();
            window.on_window_should_close(cx, move |_, cx| {
                weak.update(cx, |this, cx| {
                    let busy = this.transferring()
                        || this.operation.is_some()
                        || this.split.as_ref().is_some_and(|s| {
                            s.read(cx).transferring() || s.read(cx).operation.is_some()
                        });
                    if busy && this.setting_up() {
                        this.drives.explain_busy();
                        cx.notify();
                    } else if busy {
                        this.inform(
                            "Wait for the current operation or cancel transfers before closing",
                            cx,
                        );
                    } else {
                        this.save_last_window(cx);
                    }
                    !busy
                })
                .unwrap_or(true)
            });
        }
        this.watch_sync(cx);
        this
    }

    // Batch thumbnail and metadata arrivals without throttling input or GPUI scrolling.
    fn repaint_background(&mut self, cx: &mut Context<Self>) {
        if self.repaint_pending {
            return;
        }
        let fps = self.settings.frame_limit();
        let wait = if fps == 0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(1.0 / fps as f64).saturating_sub(self.last_visual.elapsed())
        };
        if wait.is_zero() {
            self.last_visual = std::time::Instant::now();
            cx.notify();
            return;
        }
        self.repaint_pending = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                this.repaint_pending = false;
                this.last_visual = std::time::Instant::now();
                cx.notify();
            });
        })
        .detach();
    }

    fn watch_sync(&mut self, cx: &mut Context<Self>) {
        let mut updates = worker::Updates::subscribe(&self.engine.db, cx);
        self.sync_watch = Some(cx.spawn(async move |this, cx| {
            loop {
                let status = updates.next().await;
                let Ok(snapshot) = this.update(cx, |this, cx| {
                    let state = status.state;
                    if this.sync != state || this.sync_recovery != status.recovery {
                        this.sync = state.into();
                        this.sync_recovery = status.recovery;
                        cx.notify();
                    }
                    #[cfg(target_os = "macos")]
                    this.worker_access_changed(status.waiting_for_access, cx);
                    this.poll_folder_sizes(cx);
                    let revision = status.revision.as_ref()?;
                    if this.setting_up()
                        || this.query.browsing()
                        || this.revision.as_ref() == Some(revision)
                        || this.loading
                        || this.appending
                        || this.transferring()
                        || this.operation.is_some()
                        || this.renaming_many()
                        || this.selecting_box()
                        || this.edit.is_some()
                    {
                        return None;
                    }
                    Some((
                        revision.clone(),
                        this.generation,
                        this.query.clone(),
                        this.rows.clone(),
                        this.window_range(),
                        this.bookmarks(&this.actions.selected),
                        this.engine.clone(),
                    ))
                }) else {
                    break;
                };
                if let Some((
                    revision,
                    generation,
                    mut query,
                    previous,
                    span,
                    bookmarks,
                    snapshot_engine,
                )) = snapshot
                {
                    let count = span.len();
                    let offset = query.offset;
                    let reader = snapshot_engine.clone();
                    let started = std::time::Instant::now();
                    let data = cx
                        .background_spawn(async move {
                            let roots = reader.sync_roots()?;
                            let page = if query.available(&roots) {
                                reader.window_entries(&mut query, count)?
                            } else {
                                Default::default()
                            };
                            let (changes, more) =
                                table::refreshed_page(&previous[span.clone()], page.rows);
                            let mut pins = Default::default();
                            let changes = if count == previous.len() {
                                changes
                            } else {
                                let mut rows = changes.unwrap_or_else(|| previous[span].to_vec());
                                pins = bookmarks.restore(&reader, &query, &mut rows)?;
                                (rows != *previous).then_some(rows)
                            };
                            Ok::<_, String>((roots, changes, more, pins, query.offset, page.total))
                        })
                        .await;
                    let read_time = started.elapsed();
                    let _ = this.update(cx, |this, cx| {
                        if !snapshot_engine.search.is_current()
                            || this.generation != generation
                            || this.appending
                            || this.window_len() != count
                            || this.query.offset != offset
                            || this.transferring()
                            || this.renaming_many()
                            || this.selecting_box()
                            || this.edit.is_some()
                            || this.operation.is_some()
                        {
                            return;
                        }
                        if let Err(reason) = &data
                            && this.query.missing_folder(reason)
                        {
                            // A deleted folder can't return a page. Refresh
                            // its ancestors before trying another listing.
                            this.reconcile(cx);
                            return;
                        }
                        if let Ok((roots, changes, more, pins, start, total)) = data {
                            this.revision = Some(revision);
                            let roots_changed = this.roots != roots;
                            if roots_changed {
                                if this.roots.len() > roots.len()
                                    && this.layout.preserve_removed_pins(&this.roots, &roots)
                                {
                                    this.save_pins(cx);
                                }
                                this.location_labels =
                                    navigation::Labels::new(&roots, &this.drives);
                                this.roots = roots;
                            }
                            if !this.query.available(&this.roots) {
                                this.fallback_location(cx);
                                this.load(false, cx);
                                return;
                            }
                            let rows_changed = changes.is_some() || offset != start;
                            let redraw = rows_changed
                                || roots_changed
                                || this.more != more
                                || this.listing_failed;
                            if let Some(rows) = changes {
                                if start == offset {
                                    this.anchor_refresh(&rows[pins.range(rows.len())]);
                                }
                                this.retain_selection(&rows);
                                this.replace_rows(Arc::new(rows), cx);
                                this.dates = Default::default();
                            }
                            if rows_changed || this.more != more || this.page_keys.pins != pins {
                                this.page_keys.refreshed(pins);
                            }
                            this.more = more;
                            this.clamp_window_start(start);
                            this.listing_failed = false;
                            // Nested edits, moves and off-page changes are still
                            // relevant even when this page didn't change.
                            this.refresh_folder_sizes(rows_changed, cx);
                            this.count_page(total, cx);
                            this.reconcile(cx);
                            if redraw {
                                cx.notify();
                            }
                        }
                    });
                    // Bound the time spent replaying large searches during
                    // sustained writes. Each pane consumes only the latest update.
                    if read_time > Duration::from_millis(10) {
                        cx.background_executor()
                            .timer((read_time * 4).min(Duration::from_secs(2)))
                            .await;
                    }
                }
            }
        }));
    }

    fn set_sync(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if matches!(self.sync.as_str(), "starting" | "pausing") {
            return;
        }
        self.sync = if enabled { "starting" } else { "pausing" }.into();
        self.sync_recovery = None;
        cx.notify();
        let db = self.engine.db.clone();
        let task = cx.background_spawn(async move {
            worker::set_enabled(&db, enabled, settings::trace_level())
        });
        cx.spawn(async move |this, cx| {
            if let Err(e) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.error = Some(e);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn fallback_location(&mut self, cx: &mut Context<Self>) {
        let had_filter = self.query.filtered();
        self.query
            .fall_back_to_root(self.roots.first().map(|r| r.root_id));
        if had_filter && !self.query.filtered() {
            self.lost_search_scope(cx);
        }
    }

    fn lost_search_scope(&mut self, cx: &mut Context<Self>) {
        let _ = self.window_handle.update(cx, |_, w, cx| {
            self.search
                .update(cx, |field, cx| field.set_value("", w, cx));
        });
        self.inform("Search cleared because the folder is no longer indexed", cx);
    }

    fn refresh(&mut self, change: Option<(&'static str, OsString)>, cx: &mut Context<Self>) {
        self.refresh_index(change, false, cx);
    }

    fn refresh_index(
        &mut self,
        change: Option<(&'static str, OsString)>,
        restore: bool,
        cx: &mut Context<Self>,
    ) {
        if self.operation.is_some() {
            return;
        }
        if change.is_some() && self.transferring() {
            return self.inform("Wait for transfers to finish", cx);
        }
        if let Some((action @ ("scan" | "reindex"), arg)) = change {
            self.scan(action, arg, cx);
            return;
        }
        let reset = matches!(change.as_ref(), Some(("reset-index", _)));
        let removing = change.is_some();
        self.operation = Some(if reset {
            "Resetting index database…"
        } else if removing {
            "Removing from index…"
        } else {
            "Reading index…"
        });
        self.error = None;
        let engine = self.engine.clone();
        let paths = self.layout.local_paths();
        let work = cx.background_spawn(async move {
            if let Some((action, arg)) = change {
                engine.run::<bool>(action, [arg]).map_err(|error| {
                    if error.contains("IndexBusy") {
                        "Another scan is running. Wait for it to finish and try again.".to_string()
                    } else if error.contains("UnsupportedSchema") {
                        "The database doesn’t match this version of JFFI. It was left unchanged."
                            .to_string()
                    } else {
                        error
                    }
                })?;
            }
            let roots = engine.roots()?;
            let sync_error = if roots.is_empty() {
                None
            } else {
                worker::start_worker(&engine.db, settings::trace_level()).err()
            };
            let session = restore.then(|| tabs::session::load(&engine, &roots));
            let pins = navigation::Layout::lookup_pins(&engine, paths, &roots);
            Ok::<_, String>((roots, sync_error, session, pins))
        });
        let window = self.window_handle;
        cx.spawn(async move |this, cx| {
            let result = work.await.map(|(roots, sync_error, session, pins)| {
                if let Some(session) = session {
                    let _ = window.update(cx, |_, w, cx| {
                        let _ = this.update(cx, |this, cx| this.restore_session(session, w, cx));
                    });
                }
                (roots, sync_error, pins)
            });
            let _ = this.update(cx, |this, cx| {
                this.operation = None;
                match result {
                    Ok((roots, sync_error, pins)) => {
                        this.apply_startup_drives(&roots, cx);
                        this.error = sync_error;
                        let preserved =
                            removing && this.layout.preserve_removed_pins(&this.roots, &roots);
                        if this.layout.reconnect_pins(pins) || preserved {
                            this.save_pins(cx);
                        }
                        this.location_labels = navigation::Labels::new(&roots, &this.drives);
                        this.roots = roots;
                        if !this.query.available(&this.roots) {
                            this.fallback_location(cx);
                            this.load(false, cx);
                        } else {
                            this.reload_in_place(cx);
                        }
                        this.reconcile(cx);
                        this.load_initial_drives(cx);
                        if reset && this.drives.open && this.roots.is_empty() {
                            this.close_drives(cx);
                            this.choose_drives(cx);
                        }
                    }
                    Err(e) => {
                        this.error = Some(e);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    // Dropping the previous task prevents late search results replacing newer ones.
    fn load(&mut self, debounce: bool, cx: &mut Context<Self>) {
        self.load_at(debounce, Default::default(), cx);
    }

    fn load_at(&mut self, debounce: bool, position: tabs::Position, cx: &mut Context<Self>) {
        self.replace_snapshot(None, cx);
        self.read_listing(debounce, position, cx);
    }

    fn refilter(&mut self, debounce: bool, cx: &mut Context<Self>) {
        self.read_listing(debounce, Default::default(), cx);
    }

    fn read_listing(&mut self, debounce: bool, position: tabs::Position, cx: &mut Context<Self>) {
        self.snapshot_preferences_for_search(cx);
        let previous = if self.query.browsing() {
            self.live_snapshot.clone()
        } else {
            self.replace_snapshot(None, cx);
            None
        };
        // A warm indexed search is usually faster than one frame. On
        // Windows, queued edits already replace the pending task below.
        // Another timer here can cost a full scheduler tick. Live folders
        // can still require a filesystem walk.
        let delay = if !debounce {
            0
        } else if self.query.browsing() {
            let cached = previous.is_some();
            if cached { 8 } else { 35 }
        } else if self.loading && !cfg!(windows) {
            12
        } else {
            0
        };
        self.generation += 1;
        self.edit = None;
        self.name_walk = None;
        self.rename_refresh = None;
        self.opening_search = None;
        self.request = None;
        self.restoring = None;
        self.clear_selection();
        self.sizes.reset();
        self.appending = false;
        self.replace_rows(Default::default(), cx);
        self.page_keys = Default::default();
        self.view_anchor = None;
        self.dates = Default::default();
        self.selected = None;
        self.more = false;
        self.error = None;
        self.smooth.cancel_files();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.listing_failed = false;
        self.loading = self.query.browsing() || !self.roots.is_empty();
        self.listing_delay = None;
        cx.notify();
        let engine = self.engine.begin_read();
        let generation = self.generation;
        if !self.loading {
            return;
        }
        let query = self.query.clone();
        let viewport = self
            .scroll
            .0
            .borrow()
            .base_handle
            .bounds()
            .size
            .height
            .to_f64();
        let lines = (viewport / f64::from(self.listing_height())).ceil() as usize;
        // A partially visible top line can expose another one at the bottom.
        let count = position.count((lines + 1) * self.listing_columns());
        let bookmarks = position.bookmarks.clone();
        self.restoring = Some(position);
        // Keep the content surface quiet for normal folder changes. Cancel
        // the hint with the read, including when a newer edit supersedes it.
        self.listing_delay = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation == generation && this.loading {
                    this.listing_delay = None;
                    cx.notify();
                }
            });
        }));
        self.request = Some(cx.spawn(async move |this, cx| {
            if delay > 0 {
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
            }
            let live_query = query.clone();
            let started = std::time::Instant::now();
            let (listing, more, pins) = cx
                .background_spawn(async move {
                    let mut query = query;
                    let mut listing = browse::Listing::read(&engine, &query, count, previous);
                    query.offset = listing.offset;
                    let mut more = false;
                    let mut pins = Default::default();
                    if !query.browsing()
                        && let Ok(rows) = &mut listing.rows
                    {
                        more = rows.len() > count;
                        let rows = Arc::make_mut(rows);
                        rows.truncate(count);
                        if !bookmarks.is_empty() {
                            match bookmarks.restore(&engine, &query, rows) {
                                Ok(restored) => pins = restored,
                                Err(e) => listing.rows = Err(e),
                            }
                        }
                    }
                    (listing, more, pins)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                let position = this.restoring.take().unwrap_or_default();
                this.record_load(started.elapsed());
                this.loading = false;
                this.listing_delay = None;
                this.replace_snapshot(listing.snapshot, cx);
                match listing.rows {
                    Ok(rows) => {
                        this.more = more;
                        this.page_keys.pins = pins;
                        this.rows = rows;
                        let moved = this.query.offset != listing.offset;
                        this.query.offset = listing.offset;
                        this.restore_position(position, cx);
                        if moved {
                            this.scroll_to_last_line();
                        }
                        this.folder_sizes(cx);
                        this.count_page(listing.total, cx);
                    }
                    Err(e) => {
                        this.listing_failed = true;
                        if this.query.missing_folder(&e) {
                            this.reconcile(cx);
                        }
                        this.error = Some(e);
                    }
                }
                cx.notify();
            });
            if let Some(watch) = listing.watch {
                watch.observe(live_query, this, cx).await;
            }
        }));
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        if self.operation.is_some() {
            return;
        }
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Index folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = picker.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(Some(mut paths))) => {
                    if let Some(path) = paths.pop() {
                        this.refresh(Some(("scan", path.into_os_string())), cx);
                    }
                }
                Ok(Err(e)) => {
                    this.error = Some(e.to_string());
                    cx.notify();
                }
                _ => {}
            });
        })
        .detach();
    }

    fn inform(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.info = Some(text.into());
        self.info_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |this, cx| {
                this.info = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn section_open(&self) -> bool {
        self.dashboard.open || self.storage.open || self.settings.open || self.drives.open
    }

    fn leave_settings(&mut self, cx: &mut Context<Self>) {
        if self.dashboard.open {
            self.dashboard.open = false;
            cx.notify();
        }
        if self.storage.open {
            self.storage.hide();
            cx.notify();
        }
        if self.drives.open {
            self.close_drives(cx);
        }
        if self.settings.open {
            self.close_settings(cx);
        }
    }

    fn navigate(
        &mut self,
        root: i64,
        trail: Vec<Folder>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate_to(root, trail, None, window, cx);
    }

    fn navigate_to(
        &mut self,
        root: i64,
        trail: Vec<Folder>,
        reveal: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_settings(cx);
        // Revealing an immediate child still leaves a search. Back should
        // restore the query and its position even if the parent is unchanged.
        if self.query.live.is_some()
            || self.query.root.is_some()
                && (self.query.root != Some(root)
                    || self.query.trail != trail
                    || reveal.is_some() && self.query.filtered())
        {
            self.remember_folder();
        }
        if let Some(folder) = trail.last()
            && (self.query.live.is_some()
                || self.query.trail != trail
                || self.query.root != Some(root))
        {
            self.visit_indexed_folder(folder.id, cx);
        }
        self.query = Query {
            root: Some(root),
            include_offline: self.query.include_offline,
            matching: self.query.matching,
            trail,
            ..Default::default()
        };
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.focus.focus(window, cx);
        let position = reveal
            .map(|id| tabs::Position::indexed(root, id))
            .unwrap_or_default();
        self.load_at(false, position, cx);
    }

    fn activate(
        &mut self,
        index: usize,
        parent: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.rows.get(index) else {
            return;
        };
        let (root, id) = (row.root_id, row.id);
        if row.kind == "directory"
            && let Some(path) = self.live_path(row)
        {
            self.visit(path, window, cx);
        } else if parent || row.kind == "directory" {
            let mut trail = if self.query.searching() {
                row.trail.clone()
            } else {
                self.query.trail.clone()
            };
            if !parent {
                trail.push(Folder {
                    id,
                    name: row.name.clone(),
                });
            }
            if parent && !self.row_selected(index) {
                self.select_row(index, false, false);
            }
            self.navigate_to(root, trail, parent.then_some(id), window, cx);
        } else if row.kind == "file" {
            self.launch_file(root, id, self.live_path(row), row.category.clone(), cx);
        }
    }

    fn toggle_inspector(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inspector = !self.inspector;
        self.layout.inspector = self.inspector;
        self.focus.focus(window, cx);
        self.save_layout(cx);
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.setting_up() {
            self.setup_key(event, window, cx);
            return;
        }
        let key = &event.keystroke;
        if self.console_filter_focused(window, cx) {
            if matches!(key.key.as_str(), "escape" | "f12") && !event.is_held {
                self.toggle_console(window, cx);
            }
            return;
        }
        let primary = key.modifiers.control || key.modifiers.platform;
        let resize =
            primary && key.modifiers.alt && matches!(key.key.as_str(), "left" | "right" | "0");
        let dashboard = primary && key.modifiers.shift && !key.modifiers.alt && key.key == "h";
        if self.selecting_box() {
            if key.key == "escape" {
                self.cancel_box(window, cx);
            }
            cx.stop_propagation();
            return;
        }
        let global = resize
            || dashboard
            || (key.modifiers.alt && key.key == "f4")
            || matches!(key.key.as_str(), "f3" | "f12")
            || (key.key == "f6" && !key.modifiers.shift)
            || (primary && key.key == ",");
        // A pane command can already have focused an input that does not
        // appear in the rendered focus tree until the next frame.
        if self.secondary && global
            || !global && self.split.is_some() && self.key_from_secondary
            || self.overlay_peer(cx).is_some()
        {
            return;
        }
        if key.key == "escape" && self.stop_advancing() {
            return;
        }
        if self.pin_editor.is_some() {
            if key.key == "escape" {
                self.pin_editor = None;
                self.focus.focus(window, cx);
                cx.notify();
            }
            return;
        }
        if self.resizing.is_some() {
            if key.key == "escape" {
                self.resizing = None;
                cx.stop_active_drag(window);
                cx.notify();
            }
            return;
        }
        if self.typeahead_key(event, window, cx) {
            return;
        }
        let mut previous_selection = None;
        if self.pending_selection.is_some() {
            if (event.is_held && matches!(key.key.as_str(), "a" | "i" | "home" | "end"))
                || (self.focus.is_focused(window) && actions::requires_selection(key))
            {
                return;
            }
            // Cancel the read's intent as usual, but let a following motion
            // start at the requested row even if it hasn't arrived yet.
            previous_selection = self.pending_selection.take();
            cx.notify();
            if key.key == "escape" {
                return;
            }
        }
        if self.renaming_many() {
            if key.key == "escape" {
                self.cancel_bulk(window, cx);
            }
            return;
        }
        if resize
            && self.split.is_some()
            && self.edit.is_none()
            && !self.preview_open()
            && !self.section_open()
        {
            let ratio = match key.key.as_str() {
                "left" => self.visible_ratio(window) - 0.05,
                "right" => self.visible_ratio(window) + 0.05,
                _ => 0.5,
            };
            self.resize_split(ratio, window, cx);
            return;
        }
        if self.preview_open() && self.preview_key(event, window, cx) {
            return;
        }
        if dashboard && !event.is_held && self.edit.is_none() && !self.preview_open() {
            return self.toggle_dashboard(window, cx);
        }
        if !event.is_held && primary && !key.modifiers.shift && !key.modifiers.alt && key.key == "n"
        {
            self.new_window(cx);
            return;
        }
        if !self.secondary
            && !self.preview_open()
            && !event.is_held
            && self.edit.is_none()
            && !self.section_open()
        {
            if key.key == "f3" {
                return self.toggle_split(window, cx);
            }
            if key.key == "f6" && !key.modifiers.shift {
                return self.switch_focus(window, cx);
            }
        }
        if key.key == "f12" && !self.preview_open() {
            if !event.is_held {
                self.toggle_console(window, cx);
            }
            return;
        }
        if self.address_open() && key.key == "escape" {
            self.cancel_address(window, cx);
            return;
        }
        if key.key == "escape" && self.console_open() && !self.preview_open() {
            return self.toggle_console(window, cx);
        }
        if self.storage.open && !event.is_held {
            if key.modifiers.alt && key.key == "up" {
                self.storage_up(cx);
                return;
            }
            if key.key == "f5" {
                self.reload_storage(cx);
                return;
            }
        }
        if self.dashboard.open && !event.is_held && primary && !key.modifiers.alt {
            match key.key.as_str() {
                "e" | "f" => return self.dashboard_search(window, cx),
                "," => return self.open_settings(cx),
                "o" => {
                    self.leave_settings(cx);
                    return self.pick_folder(window, cx);
                }
                _ => {}
            }
        }
        if self.section_open() || self.preview_open() {
            if key.key == "escape" || (key.modifiers.alt && key.key == "left") {
                if self.dashboard.open {
                    return self.close_dashboard(window, cx);
                }
                if self.storage.open {
                    self.close_storage(window, cx);
                    return;
                }
                if self.preview_open() {
                    self.close_preview(cx);
                } else {
                    self.leave_settings(cx);
                }
                self.focus.focus(window, cx);
            }
            return;
        }
        if self.edit.is_none()
            && (key.key == "f4" && !key.modifiers.alt
                || key.key == "d" && key.modifiers.alt && !primary
                || (key.modifiers.control || key.modifiers.platform) && key.key == "l")
        {
            if key.modifiers.shift {
                self.copy_address(cx);
            } else {
                self.begin_address(window, cx);
            }
            return;
        }
        if self.edit.is_none() && self.tab_key(event, window, cx) {
            return;
        }
        if self.address_open() {
            return;
        }
        if key.modifiers.alt && key.key == "up" && self.edit.is_none() {
            self.go_up(window, cx);
            return;
        }
        if key.modifiers.alt && matches!(key.key.as_str(), "left" | "right") {
            self.go_history(key.key == "right", window, cx);
            return;
        }
        if self.edit.is_some() {
            if key.key == "escape"
                && !key.is_ime_in_progress()
                && !self.name.read(cx).is_composing()
            {
                self.cancel_edit(window, cx);
            }
            return;
        }
        if !event.is_held && (key.modifiers.control || key.modifiers.platform) && key.key == "o" {
            return self.pick_folder(window, cx);
        }
        if !self.in_split() && !event.is_held && key.modifiers.alt && key.key == "p" {
            self.toggle_inspector(window, cx);
            return;
        }
        if (key.modifiers.control || key.modifiers.platform) && key.key == "g" && !key.modifiers.alt
        {
            if !event.is_held {
                self.set_gallery(!self.gallery, window, cx);
            }
            return;
        }
        if primary && key.modifiers.shift && !key.modifiers.alt && key.key == "s" {
            if !event.is_held && !key.is_ime_in_progress() && !self.search.read(cx).is_composing() {
                self.toggle_search_pin(cx);
            }
            cx.stop_propagation();
            return;
        }
        if self.focus.is_focused(window)
            && self.action_key(event, previous_selection.as_ref(), window, cx)
        {
            return;
        }
        if key.key == "," && (key.modifiers.control || key.modifiers.platform) {
            self.open_settings(cx);
            return;
        }
        if matches!(key.key.as_str(), "f" | "e") && primary && !key.modifiers.alt {
            if self.at_home() {
                return self.begin_address(window, cx);
            }
            if key.modifiers.shift && !event.is_held {
                let scope = if self.query.global_scope() {
                    if self.query.live.is_some() {
                        engine::SearchScope::Direct
                    } else {
                        engine::SearchScope::Folder
                    }
                } else {
                    engine::SearchScope::All
                };
                return self.change_scope(scope, window, cx);
            }
            self.search.update(cx, |s, cx| {
                s.focus(window, cx);
                s.select_all(window, cx);
            });
            return;
        }
        if key.key == "escape" {
            if self.query.live.is_some() {
                self.clear_live_filters(window, cx);
            } else if let Some(root) = self.query.root {
                self.navigate(root, self.query.trail.clone(), window, cx);
            }
            return;
        }
        if !self.focus.is_focused(window) {
            return;
        }
        match key.key.as_str() {
            "f2" if self.selected.is_some() => self.start_edit(EditAction::Rename, window, cx),
            "n" if primary && key.modifiers.shift && !key.modifiers.alt && !event.is_held => {
                self.start_edit(EditAction::NewFolder, window, cx)
            }
            "n" if primary && key.modifiers.alt && !key.modifiers.shift && !event.is_held => {
                self.start_edit(EditAction::NewFile, window, cx)
            }
            "enter" => {
                if let Some(i) = self.selected {
                    self.activate(i, false, window, cx)
                }
            }
            "backspace" => self.go_up(window, cx),
            "f5" => self.refresh(None, cx),
            _ => {}
        }
    }
}

// A development copy can have a separate macOS permission grant. Identify
// isolated runs in the native window list and the build tooltip.
fn test_profile() -> bool {
    static ISOLATED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ISOLATED.get_or_init(|| {
        Engine::profile_override().is_some()
            || benchmark::enabled()
            || std::env::args_os()
                .skip(1)
                .any(|a| a == benchmark::folder::OPTION)
    })
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if benchmark::live::enabled() && args.len() != 1 {
        eprintln!("Use --benchmark-live or --benchmark-sync by itself.");
        std::process::exit(2)
    }
    let folder = benchmark::folder::parse(&args).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2)
    });
    if settings::handle_login() {
        return;
    }
    let profile = (benchmark::enabled() || folder.is_some())
        .then(|| tempfile::tempdir().expect("Cannot create benchmark profile"));
    let engine = Engine::with_profile(profile.as_ref().map(|dir| dir.path()))
        .expect("Cannot access application data");
    let _worker = benchmark::live::indexed().then(|| {
        benchmark::live::sync::Worker::start(&engine).expect("Cannot prepare sync benchmark")
    });
    if let Some(folder) = folder {
        if let Err(error) = benchmark::folder::prepare(&engine, &folder) {
            eprintln!("Cannot prepare benchmark. {error}");
            drop(profile);
            std::process::exit(1);
        }
    } else if benchmark::indexed() {
        benchmark::prepare_index(&engine).expect("Cannot prepare indexed scrolling benchmark");
    }
    gpui_platform::application()
        .with_assets(gpui_kit_assets::AllAssets)
        .run(move |cx| {
            gpui_component::init(cx);
            address::init(cx);
            edit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            open_explorer(engine, None, cx).detach_and_log_err(cx);
            cx.activate(true);
        });
}

fn open_explorer(
    engine: Engine,
    seed: Option<tabs::Tab>,
    cx: &mut App,
) -> Task<gpui::Result<WindowHandle<Root>>> {
    let mut bounds = Bounds::centered(None, size(px(1120.), px(716.)), cx);
    if seed.is_some() {
        bounds.origin += point(px(32.), px(32.));
    }
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(860.), px(480.))),
            titlebar: Some(TitlebarOptions {
                title: Some(
                    if test_profile() {
                        "JFFI — Test profile"
                    } else {
                        "JFFI"
                    }
                    .into(),
                ),
                ..gpui_component::TitleBar::title_bar_options()
            }),
            window_background: WindowBackgroundAppearance::Blurred,
            ..gpui_component::TitleBar::window_options()
        },
        move |window, cx| {
            #[cfg(windows)]
            window_accessibility::install(window);
            let explorer = cx.new(|cx| Explorer::new(engine, seed, false, window, cx));
            cx.new(|cx| Root::new(explorer, window, cx))
        },
    )
}
