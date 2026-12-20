mod archive;
mod delimited;
mod find;
mod inspector;
#[cfg(target_os = "macos")]
mod macos;
mod media;
mod navigation;
mod pdf;
mod photo;
mod playback;
mod thumbnails;
mod zoom;

use crate::view::tool;
use gpui_component::{Disableable, Selectable, Sizable};
use gpui_kit_assets::IconName as Icon;

use crate::{Explorer, ui};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, FocusTrapElement,
    button::{Button, ButtonVariants},
    input::{Enter, Escape, MoveLeft, MoveRight, Search, Textarea, TextareaState},
};

pub(crate) use inspector::SelectionSummary;
use media::{Content, Picture};
use navigation::{Files, Step};
use std::cell::{Cell, RefCell};
use thumbnails::Thumbnails;

const PANEL_MAX_WIDTH: f32 = 1120.;

#[derive(Default)]
pub(crate) struct Preview {
    dialog: Option<Dialog>,
    loads: Loads,
    // A synchronous detail render can outlive its dialog. Keep at most one
    // per pane, independent of the queue for opening files and turning pages.
    refining_pdf: bool,
    // Keep a single background rotation per pane, even across close/reopen.
    rotating: bool,
    thumbnails: RefCell<Thumbnails>,
    photo: RefCell<inspector::PhotoCache>,
    inspected: Cell<Option<(i64, i64)>>,
}

struct Dialog {
    recent: Option<crate::dashboard::FileLink>,
    files: Files,
    name: String,
    result: Option<Result<Content, String>>,
    text: Option<Entity<TextareaState>>,
    grid: Option<delimited::Grid>,
    find: Option<find::Find>,
    page: pdf::Page,
    playback: Option<Entity<playback::Playback>>,
    #[cfg(target_os = "macos")]
    document: Option<macos::Document>,
    archive_scroll: UniformListScrollHandle,
    zoom: zoom::Zoom,
    rotation: photo::Rotation,
    focus: FocusHandle,
    _updates: Subscription,
}

impl Dialog {
    fn searchable(&self) -> bool {
        self.text.is_some() || self.grid.is_some()
    }

    fn show_text(&mut self, window: &mut Window, cx: &mut Context<Explorer>) {
        if let Some(grid) = &mut self.grid {
            grid.raw = true;
        }
        // A table doesn't need a rope or a text layout until Text or Find is
        // requested. Keep the same selectable viewport across later switches.
        if self.text.is_none()
            && let Some(Ok(Content::Text(value, _))) = &self.result
            && !value.is_empty()
        {
            self.text =
                Some(cx.new(|cx| TextareaState::new(window, cx).default_value(value.clone())));
        }
    }

    fn clear_content(&mut self, cx: &mut App) {
        self.find = None;
        self.text = None;
        if self.grid.take().is_some() {
            self.focus = self.focus.clone().tab_stop(false);
        }
        self.rotation = Default::default();
        if let Some(playback) = self.playback.take() {
            // The previous frame may still own an entity handle.
            playback.update(cx, |player, _| player.stop());
        }
        #[cfg(target_os = "macos")]
        {
            self.document = None;
        }
        match self.result.take() {
            Some(Ok(Content::Image(image) | Content::Pdf { image, .. })) => {
                cx.drop_image(image, None)
            }
            Some(Ok(Content::Archive(_))) => {
                self.archive_scroll = Default::default();
                self.focus = self.focus.clone().tab_stop(false);
            }
            _ => {}
        }
    }
}

type Load = Box<dyn FnOnce() -> Result<Content, String> + Send>;

fn decode<T>(load: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(load))
        .unwrap_or_else(|_| Err("This preview couldn't be displayed.".into()))
}

// A synchronous decoder may keep running after its foreground task is
// dropped. Run one job at a time and retain only the latest requested job.
#[derive(Default)]
struct Loads {
    busy: bool,
    queued: Option<Load>,
}

impl Loads {
    fn submit(&mut self, load: Load) -> Option<Load> {
        if self.busy {
            self.queued = Some(load);
            return None;
        }
        self.busy = true;
        Some(load)
    }

    fn finished(&mut self) -> Option<Load> {
        self.busy = self.queued.is_some();
        self.queued.take()
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    large: bool,
    root: i64,
    id: i64,
    name: String,
    size: Option<u64>,
    modified: Option<i64>,
}

impl Key {
    fn new(row: &crate::Entry, large: bool) -> Self {
        Self {
            large: large && cfg!(windows),
            root: row.root_id,
            id: row.id,
            name: row.name.clone(),
            size: row.size,
            modified: row.modified_ms,
        }
    }
}

fn media_online(row: &crate::Entry, roots: &[crate::Location]) -> bool {
    row.kind == "file"
        && matches!(row.category.as_str(), "images" | "video")
        && (row.root_id == 0 || roots.iter().any(|r| r.root_id == row.root_id && !r.offline))
}

impl Explorer {
    fn step_preview(&mut self, forward: bool, held: bool, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.preview.dialog else {
            return;
        };
        let step = dialog.files.step(forward, self.more, held);
        if step != Step::Stay {
            let focus = dialog.focus.clone();
            self.defer_preview_focus(focus, cx);
        }
        self.apply_preview_step(step, cx);
        cx.notify();
    }

    fn apply_preview_step(&mut self, step: Step, cx: &mut Context<Self>) {
        match step {
            Step::Show(i) => self.show_preview(self.window_range().start + i, cx),
            Step::Append => self.append_page(cx),
            Step::Prepend => self.prepend_page(cx),
            Step::Stay => {}
        }
    }

    // Paging and the in-place index refresh both notify Explorer. Observe
    // only while Quick Look is open, including when a page was already in flight.
    fn sync_preview(&mut self, cx: &mut Context<Self>) {
        let span = self.window_range();
        let Some(dialog) = &mut self.preview.dialog else {
            return;
        };
        let fresh = dialog.files.sync(
            &self.rows[span.clone()],
            self.generation,
            self.revision.as_deref(),
            self.query.offset,
        );
        if self.loading || self.appending {
            return;
        }
        let row = dialog.files.row().map(|i| span.start + i);
        let step = if fresh && self.page_keys.failure.is_none() {
            // A newly inserted row can push the current file past the old boundary.
            dialog.files.prefetch(self.more)
        } else {
            dialog
                .files
                .settled(self.more, self.page_keys.failure.is_some())
        };
        let trim = if step == Step::Stay
            && !self.query.browsing()
            && self.actions.selected.len() < self.rows.len()
        {
            dialog.files.trim()
        } else {
            None
        };
        if let Some(i) = row {
            if fresh || self.selected != Some(i) {
                dialog.name.clone_from(&self.rows[i].name);
            }
            if self.selected != Some(i) {
                self.select_row(i, false, false);
            }
        }
        if let Some(keep) = trim {
            self.retain_window(keep, cx);
            if let Some(i) = self.selected {
                self.scroll_to_row(i, ScrollStrategy::Nearest);
            }
            cx.notify();
        }
        self.apply_preview_step(step, cx);
    }

    pub(crate) fn preview_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(dialog) = &mut self.preview.dialog else {
            return false;
        };
        let key = &event.keystroke;
        let m = key.modifiers;
        if key.key == "escape" || (m.alt && key.key == "left") {
            if !event.is_held {
                self.dismiss_preview(window, cx);
            }
            cx.stop_propagation();
            return true;
        }
        if dialog.searchable() && key.key == "f" && (m.control || m.platform) && !m.alt && !m.shift
        {
            if !event.is_held {
                self.find_preview_text(window, cx);
            }
            cx.stop_propagation();
            return true;
        }
        if let Some(find) = &dialog.find
            && find.field.focus_handle(cx).is_focused(window)
        {
            // Let the query own spaces, editing keys and text selection.
            return false;
        }
        if let Some(player) = &dialog.playback
            && let Some(command) = playback::Command::key(key)
        {
            if !event.is_held || matches!(command, playback::Command::Skip(_)) {
                player.update(cx, |player, cx| player.command(command, window, cx));
            }
            cx.stop_propagation();
            return true;
        }
        let pdf = matches!(dialog.result, Some(Ok(Content::Pdf { .. })));
        if pdf && key.key == "g" && (m.control || m.platform) && !m.alt && !m.shift {
            if !event.is_held {
                self.begin_page_jump(window, cx);
            }
            cx.stop_propagation();
            return true;
        }
        if dialog.page.jump.is_some() {
            return false;
        }
        if let Some(command) = dialog.archive_key(key, window) {
            if !event.is_held || matches!(command, archive::Command::Select(_)) {
                self.archive_command(command, window, cx);
            }
            cx.stop_propagation();
            return true;
        }
        if let Some(grid) = &dialog.grid
            && !grid.raw
            && dialog.focus.is_focused(window)
            && let Some(scroll) = grid.key(key, window.rem_size())
        {
            self.scroll_grid(scroll, window, cx);
            cx.stop_propagation();
            return true;
        }
        if matches!(dialog.result, Some(Ok(Content::Image(_))))
            && let Some(command) = photo::Command::key(key)
        {
            if !event.is_held {
                self.image_command(command, cx);
            }
            cx.stop_propagation();
            return true;
        }
        if m.alt || m.control || m.platform {
            return false;
        }
        match key.key.as_str() {
            "enter" if dialog.find.is_some() && dialog.focus.is_focused(window) => {
                self.step_preview_find(m.shift, window, cx);
            }
            // GPUI activates a tab-focused button on Space *up*. Leave that
            // key pair intact when focus has moved off the dialog itself.
            "space"
                if !m.shift
                    && (dialog.focus.is_focused(window) || self.focus.is_focused(window)) =>
            {
                if !event.is_held {
                    self.close_preview(cx);
                }
            }
            "left" | "right" if !m.shift => {
                self.step_preview(key.key == "right", event.is_held, cx)
            }
            "pageup" | "pagedown" | "home" | "end" if pdf && !m.shift => {
                self.pdf_key(&key.key, cx);
            }
            "up" | "down" if pdf && !m.shift => {
                let delta = window.line_height() * if key.key == "up" { 3. } else { -3. };
                self.scroll_document(delta, None, window, cx);
            }
            #[cfg(target_os = "macos")]
            "0" if matches!(
                dialog.result,
                Some(Ok(Content::Document(_, macos::Layout::Paper)))
            ) =>
            {
                self.fit_page(false, cx);
            }
            "+" | "=" | "-" | "0"
                if matches!(
                    dialog.result,
                    Some(Ok(Content::Image(_) | Content::Pdf { .. }))
                ) =>
            {
                self.change_zoom(
                    match key.key.as_str() {
                        "-" => -1,
                        "0" => 0,
                        _ => 1,
                    },
                    cx,
                );
            }
            _ => return false,
        }
        cx.stop_propagation();
        true
    }

    pub(crate) fn thumbnail(&self, i: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.cached_thumbnail(i, false, cx).map(|p| {
            img(p)
                .size(ui(crate::view::DETAIL_ART))
                .rounded_sm()
                .flex_shrink_0()
                .object_fit(ObjectFit::Cover)
                .into_any_element()
        })
    }

    pub(crate) fn preview_open(&self) -> bool {
        self.preview.dialog.is_some()
    }

    fn find_preview_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.preview.dialog
            && dialog.grid.as_ref().is_some_and(|grid| !grid.raw)
        {
            self.smooth.reset("preview-body");
            dialog.show_text(window, cx);
        }
        self.begin_preview_find(window, cx);
    }

    fn dismiss_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.preview.dialog else {
            return;
        };
        if let Some(text) = &dialog.text
            && dialog.find.take().is_some()
        {
            text.update(cx, |text, cx| {
                text.set_selection_focus(None, cx);
                text.focus(window, cx);
            });
            cx.notify();
        } else if dialog.page.jump.take().is_some() {
            dialog.page.error = None;
            dialog.focus.focus(window, cx);
            cx.notify();
        } else {
            self.close_preview(cx);
        }
    }

    pub(crate) fn close_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(mut dialog) = self.preview.dialog.take() {
            self.smooth.reset("preview-body");
            self.preview.loads.queued = None;
            dialog.clear_content(cx);
            if let Some(i) = dialog.files.row().map(|i| self.window_range().start + i)
                && self
                    .rows
                    .get(i)
                    .is_some_and(|r| (r.root_id, r.id) == dialog.files.file)
            {
                self.smooth.cancel_files();
                self.scroll_to_row(i, ScrollStrategy::Nearest);
            }
            self.defer_preview_focus(self.focus.clone(), cx);
            cx.notify();
        }
    }

    // The row, inspector, and context-menu entry points don't all pass a Window.
    // Let their event handlers finish restoring focus before focusing Quick Look.
    fn defer_preview_focus(&self, focus: FocusHandle, cx: &mut Context<Self>) {
        let window = self.window_handle;
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| focus.focus(window, cx));
        });
    }

    pub(crate) fn show_preview(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(i).filter(|r| r.kind == "file") else {
            return;
        };
        let Some(local) = self.local_row(i) else {
            return self.reveal_for(i, crate::actions::Follow::Preview, cx);
        };
        let (root, id, name) = (row.root_id, row.id, row.name.clone());
        let engine = self.engine.clone();
        let live = self.live_path(row);
        let recent = self.file_link(row);
        let opening = !self.preview_open();
        if !opening || !self.row_selected(i) {
            self.select_row(i, false, false);
        } else {
            self.pending_selection = None;
            self.selected = Some(i);
        }
        self.smooth.cancel_files();
        self.smooth.reset("preview-body");
        let span = self.window_range();
        let dialog = self.preview.dialog.get_or_insert_with(|| Dialog {
            recent: None,
            files: Files::default(),
            name: String::new(),
            result: None,
            text: None,
            grid: None,
            find: None,
            page: Default::default(),
            playback: None,
            #[cfg(target_os = "macos")]
            document: None,
            archive_scroll: Default::default(),
            zoom: Default::default(),
            rotation: Default::default(),
            focus: cx.focus_handle(),
            _updates: cx.observe_self(Self::sync_preview),
        });
        dialog.clear_content(cx);
        dialog.files.sync(
            &self.rows[span.clone()],
            self.generation,
            self.revision.as_deref(),
            self.query.offset,
        );
        dialog.files.select(&self.rows[span], local);
        dialog.name = name;
        dialog.recent = recent;
        dialog.page = Default::default();
        dialog.zoom = Default::default();
        let focus = dialog.focus.clone();
        if self.page_keys.failure.is_none() {
            let step = dialog.files.prefetch(self.more);
            self.apply_preview_step(step, cx);
        }
        // A late append completion must not steal focus from the other pane.
        if opening {
            self.defer_preview_focus(focus, cx);
        }
        self.load_preview(Box::new(move || media::load(&engine, root, id, live)), cx);
        cx.notify();
    }

    fn load_preview(&mut self, load: Load, cx: &mut Context<Self>) {
        let Some(mut load) = self.preview.loads.submit(load) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            loop {
                let result = cx.background_spawn(async move { decode(load) }).await;
                let Ok(Some(next)) = this.update_in(cx, |this, window, cx| {
                    if let Some(next) = this.preview.loads.finished() {
                        return Some(next);
                    }
                    let dialog = this.preview.dialog.as_mut()?;
                    if let Some(result) = dialog.page.finish(result) {
                        this.smooth.reset("preview-body");
                        dialog.zoom.reset_scroll();
                        dialog.clear_content(cx);
                        if let Ok(Content::Pdf { ratio, .. }) = &result {
                            dialog.zoom.page_changed(*ratio, dialog.page.from_bottom);
                        }
                        dialog.result = Some(result.and_then(|content| {
                            match &content {
                                Content::Stream(path, kind) => {
                                    dialog.playback = Some(playback::Playback::open(
                                        path,
                                        *kind,
                                        dialog.focus.clone(),
                                        window,
                                        cx,
                                    )?);
                                }
                                #[cfg(target_os = "macos")]
                                Content::Document(path, layout) => {
                                    dialog.document =
                                        Some(macos::Document::new(window, path, *layout)?);
                                }
                                _ => {}
                            }
                            Ok(content)
                        }));
                        if let Some(Ok(Content::Text(_, info))) = &dialog.result {
                            if let Some(Ok(table)) = &info.table {
                                dialog.grid = Some(delimited::Grid::new(table.clone()));
                            } else {
                                dialog.show_text(window, cx);
                            }
                        }
                        if dialog.grid.is_some()
                            || matches!(dialog.result, Some(Ok(Content::Archive(_))))
                        {
                            // The dialog owns the list's arrow keys. Tab must be
                            // able to return here from the header and controls.
                            dialog.focus = dialog.focus.clone().tab_stop(true);
                        }
                        if let Some(file) = dialog.recent.take()
                            && matches!(dialog.result, Some(Ok(_)))
                        {
                            this.record_file(file, cx);
                        }
                    }
                    cx.notify();
                    None
                }) else {
                    break;
                };
                load = next;
            }
        })
        .detach();
    }

    fn open_preview_file(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = &self.preview.dialog else {
            return;
        };
        let (root, id) = dialog.files.file;
        let Some(row) = dialog
            .files
            .row()
            .and_then(|i| self.rows.get(i))
            .filter(|r| (r.root_id, r.id) == (root, id))
        else {
            return;
        };
        let live = self.live_path(row);
        let category = row.category.clone();
        self.close_preview(cx);
        self.launch_file(root, id, live, category, cx);
    }

    pub(crate) fn preview_panel(
        &self,
        width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let Some(dialog) = &self.preview.dialog else {
            return div().id("preview-empty");
        };
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let label = dialog.files.label(self.more, self.listing_total());
        let compact = width < 550.;
        let open = if compact {
            tool("preview-open", Icon::ExternalLink, "Open file")
        } else {
            Button::new("preview-open").ghost().label("Open file")
        };
        let header = div()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_2()
            .flex_shrink_0()
            .border_b_1()
            .border_color(border)
            .child(
                tool("preview-back", Icon::ChevronLeft, "Previous file (Left)")
                    .small()
                    .disabled(!dialog.files.has_previous())
                    .on_click(cx.listener(|this, _, _, cx| this.step_preview(false, false, cx))),
            )
            .child(
                div()
                    .id("preview-position")
                    .role(Role::Status)
                    .aria_label(label.clone())
                    .text_xs()
                    .text_color(muted)
                    .min_w_0()
                    .truncate()
                    .child(label),
            )
            .child(
                tool("preview-forward", Icon::ChevronRight, "Next file (Right)")
                    .small()
                    .disabled(!dialog.files.can_advance(self.more))
                    .on_click(cx.listener(|this, _, _, cx| this.step_preview(true, false, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .mx_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(!compact, |s| s.child(dialog.name.clone())),
            )
            .when_some(
                dialog.result.as_ref().and_then(|result| match result {
                    Ok(Content::Image(image)) if !compact => {
                        let size = image.size(0);
                        Some(format!("{} × {} px", size.width.0, size.height.0))
                    }
                    _ => None,
                }),
                |s, dimensions| s.child(div().text_xs().text_color(muted).child(dimensions)),
            )
            .when(dialog.searchable(), |s| {
                s.child(
                    tool("preview-find", Icon::Search, find::SHORTCUT)
                        .small()
                        .selected(dialog.find.is_some())
                        .aria_expanded(dialog.find.is_some())
                        .on_click(
                            cx.listener(|this, _, window, cx| this.find_preview_text(window, cx)),
                        ),
                )
            })
            .child(
                open.small()
                    .disabled(dialog.files.row().is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.open_preview_file(cx))),
            )
            .child(
                tool("preview-close", Icon::X, "Close preview (Space or Esc)")
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.close_preview(cx))),
            );
        let mut panel = div()
            .id("preview-panel")
            .role(Role::Dialog)
            .aria_label(format!("Quick Look · {}", dialog.name))
            .flex()
            .flex_col()
            .w(relative(0.94))
            .max_w(ui(PANEL_MAX_WIDTH))
            .h(relative(0.94))
            .max_h(ui(1280.))
            .overflow_hidden()
            .rounded_xl()
            .border_1()
            .border_color(border)
            .shadow_lg()
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .text_sm()
            .when(dialog.searchable(), |s| {
                s.capture_action(cx.listener(|this, _: &Search, window, cx| {
                    cx.stop_propagation();
                    this.find_preview_text(window, cx);
                }))
            })
            .when(dialog.find.is_some(), |s| {
                // Both text controls bind Enter ahead of the raw key handler.
                s.capture_action(cx.listener(|this, action: &Enter, window, cx| {
                    if !action.secondary {
                        cx.stop_propagation();
                        this.step_preview_find(action.shift, window, cx);
                    }
                }))
            })
            .when(
                dialog.text.is_none()
                    || dialog.find.is_some()
                    || dialog.grid.as_ref().is_some_and(|grid| !grid.raw),
                |s| {
                    // After closing Find, let the read-only text bubble Escape to
                    // preview_key so holding the key cannot close both layers.
                    s.capture_action(cx.listener(|this, _: &Escape, window, cx| {
                        cx.stop_propagation();
                        this.dismiss_preview(window, cx);
                    }))
                },
            )
            // Don't arm the backdrop click when a text selection or image
            // drag starts inside the panel and finishes outside it.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if !window.default_prevented()
                        && let Some(dialog) = &this.preview.dialog
                    {
                        dialog.focus.focus(window, cx);
                    }
                    cx.stop_propagation();
                }),
            )
            .child(header)
            .when(compact, |s| {
                s.child(div().px_3().pt_2().truncate().child(dialog.name.clone()))
            })
            .when_some(dialog.find.as_ref(), |s, find| {
                s.child(self.preview_find_bar(find, cx))
            })
            .when_some(dialog.files.status(), |s, status| {
                s.child(
                    div()
                        .id("preview-page-status")
                        .role(Role::Status)
                        .px_3()
                        .pt_2()
                        .text_xs()
                        .text_color(muted)
                        .child(status),
                )
            });
        let body = div().id("preview-body").flex_1().min_h_0().min_w_0().p_3();
        panel = match &dialog.result {
            None => panel.child(body.child("Loading preview…")),
            Some(Err(message)) => panel.child(body.child(message.clone())),
            Some(Ok(Content::Archive(archive))) => {
                panel.child(body.child(self.archive_view(archive, &dialog.archive_scroll, cx)))
            }
            Some(Ok(Content::Text(_, info))) => {
                let mut body = body.flex().flex_col();
                if let Some(grid) = &dialog.grid {
                    body = body.child(self.grid_controls(grid, cx));
                }
                if let Some(Err(message)) = info.table {
                    body = body.child(div().mb_2().text_xs().text_color(muted).child(message));
                }
                let table = dialog.grid.as_ref().filter(|grid| !grid.raw);
                if info.partial && table.is_none() {
                    body = body.child(div().mb_3().text_color(muted).child(
                        if dialog.find.is_some() {
                            "Find searches only the first 256 KiB of this file."
                        } else {
                            "Showing the first 256 KiB of this file."
                        },
                    ));
                }
                if let Some(grid) = table {
                    panel.child(body.child(self.grid_view(grid, cx)))
                } else if let Some(text) = &dialog.text {
                    panel.child(
                        body
                            // Textarea keybindings run before raw key-down listeners.
                            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                                if event.keystroke.key == "space"
                                    && !event.keystroke.modifiers.modified()
                                {
                                    cx.stop_propagation();
                                    if !event.is_held {
                                        this.close_preview(cx);
                                    }
                                }
                            }))
                            .capture_action(cx.listener(|this, _: &MoveLeft, _, cx| {
                                cx.stop_propagation();
                                this.step_preview(false, false, cx);
                            }))
                            .capture_action(cx.listener(|this, _: &MoveRight, _, cx| {
                                cx.stop_propagation();
                                this.step_preview(true, false, cx);
                            }))
                            .child(
                                div().flex_1().min_h_0().child(
                                    Textarea::new(text)
                                        .readonly(true)
                                        .appearance(false)
                                        .bordered(false)
                                        .aria_label("File contents")
                                        .h(relative(1.))
                                        .font_family("monospace"),
                                ),
                            ),
                    )
                } else {
                    panel.child(body.child("This file is empty."))
                }
            }
            Some(Ok(Content::Stream(..))) => panel.child(body.children(dialog.playback.clone())),
            #[cfg(target_os = "macos")]
            Some(Ok(Content::Document(_, layout))) => {
                panel.child(body.child(self.document_view(dialog, *layout, cx)))
            }
            Some(Ok(Content::Image(image))) => panel
                .child(self.image_controls(dialog, cx))
                .child(body.child(self.image_view(&dialog.zoom, image.clone(), cx))),
            Some(Ok(Content::Pdf {
                image,
                page,
                total,
                ratio,
                ..
            })) => panel
                .child(self.pdf_controls(dialog, *page, *total, cx))
                .child(body.child(self.pdf_view(&dialog.zoom, image.clone(), *ratio, cx))),
        };
        div()
            .absolute()
            .inset_0()
            .size_full()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(if self.settings.light {
                0x53617827
            } else {
                0x06080e38
            }))
            .id("preview-overlay")
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.close_preview(cx);
                }),
            )
            .on_click(cx.listener(|this, _, _, cx| this.close_preview(cx)))
            .child(panel.focus_trap("preview-panel", &dialog.focus))
    }
}

#[cfg(test)]
mod tests {
    use super::{Load, Loads};

    fn job(label: &'static str) -> Load {
        Box::new(move || Err(label.into()))
    }

    #[test]
    fn a_navigation_burst_keeps_only_the_last_queued_decode() {
        let mut loads = Loads::default();
        let first = loads.submit(job("first")).unwrap();
        for _ in 0..100 {
            assert!(loads.submit(job("skipped")).is_none());
        }
        assert!(loads.submit(job("latest")).is_none());
        assert_eq!(first().err().as_deref(), Some("first"));
        let latest = loads.finished().unwrap();
        assert!(loads.busy);
        assert_eq!(latest().err().as_deref(), Some("latest"));
        assert!(loads.finished().is_none());
        assert!(!loads.busy);
        assert!(loads.submit(job("retry")).is_some());
    }

    #[test]
    fn reopening_while_a_decode_finishes_cannot_publish_the_old_result() {
        let mut loads = Loads::default();
        assert!(loads.submit(job("old")).is_some());
        assert!(loads.submit(job("cancelled")).is_none());
        loads.queued = None;
        assert!(loads.submit(job("reopened")).is_none());
        let next = loads.finished().unwrap();
        assert_eq!(next().err().as_deref(), Some("reopened"));
        assert!(loads.finished().is_none());
    }
}
