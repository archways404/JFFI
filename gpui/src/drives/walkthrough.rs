use super::{
    Drive, Explorer,
    activity::{clock, summary, timing},
    setup::{Setup, Status},
};
use crate::{
    settings::SetupState,
    view::{Palette, icon},
};
use gpui::{prelude::*, *};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
};
use gpui_kit_assets::IconName as Icon;

fn row() -> Div {
    div().flex().items_center().gap_2().min_w_0()
}

fn muted(p: Palette) -> Div {
    div().text_size(crate::ui(13.)).text_color(rgb(p.muted))
}

fn drive_info(drive: &Drive, detail: String, p: Palette, compact: bool) -> Div {
    row()
        .gap_3()
        .flex_1()
        .child(icon(Icon::HardDrive, p.accent).size(crate::ui(if compact { 20. } else { 24. })))
        .child(
            div()
                .flex()
                .min_w_0()
                .flex_1()
                .when(compact, |s| s.items_center().gap_3().justify_between())
                .when(!compact, |s| s.flex_col().gap_1())
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(drive.title()),
                )
                .child(
                    muted(p)
                        .truncate()
                        .when(compact, |s| s.flex_shrink_0().max_w(crate::ui(295.)))
                        .child(detail),
                ),
        )
}

pub(super) fn heading(
    p: Palette,
    glyph: Icon,
    title: &'static str,
    detail: impl Into<SharedString>,
    compact: bool,
) -> Div {
    let detail = detail.into();
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap_2()
        .when(!compact, |s| {
            let color = match glyph {
                Icon::ShieldCheck | Icon::CircleCheck => p.success(),
                _ => p.accent,
            };
            s.child(icon(glyph, color).size(crate::ui(38.)).mb_2())
        })
        .child(
            div()
                .id("setup-title")
                .role(Role::Status)
                .aria_label(format!("{title}. {detail}"))
                .text_size(crate::ui(if compact { 23. } else { 28. }))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .line_height(crate::ui(21.))
                .text_color(rgb(p.muted))
                .child(detail),
        )
}

fn drive_list(max_height: f32) -> Stateful<Div> {
    div()
        .id("setup-drives")
        .flex()
        .flex_col()
        .min_h_0()
        .gap_2()
        .max_h(crate::ui(max_height))
        .py_1()
        .pl_1()
        .pr_4()
}

impl Explorer {
    pub(crate) fn setup_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.is_held {
            return;
        }
        if self.customizing_appearance() {
            let key = &event.keystroke;
            if key.key == "enter" && !key.modifiers.modified() && self.focus.is_focused(window) {
                self.finish_appearance(window, cx);
            }
            return;
        }
        #[cfg(target_os = "macos")]
        if self.reviewing_access() {
            self.access_key(event, window, cx);
            return;
        }
        let key = &event.keystroke;
        if key.key == "enter" && self.focus.is_focused(window) {
            if self.drives.setup.as_ref().is_some_and(Setup::complete) {
                self.leave_setup(cx);
            } else if self.error.is_none() {
                self.begin_setup_scan(cx);
            }
        } else if (key.key == "f5" || (key.modifiers.platform && key.key == "r"))
            && self.operation.is_none()
        {
            self.read_drives(cx);
            self.refresh_storage(cx);
        }
    }

    pub(crate) fn drive_setup(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let height = self
            .settings
            .zoom
            .units(window.viewport_size().height.into());
        let compact = height < 620.;
        let setup = self.drives.setup.as_ref().unwrap();
        if setup.customizing {
            return self.appearance_setup(window, setup.error.as_deref(), cx);
        }
        let list = drive_list((height - if compact { 260. } else { 430. }).max(100.));
        let content = div()
            .flex()
            .flex_col()
            .w(crate::ui(552.))
            .max_h_full()
            .gap(crate::ui(if compact { 12. } else { 20. }))
            .text_size(crate::ui(15.));
        let (body, footer) = match setup {
            #[cfg(target_os = "macos")]
            s if s.reviewing_access() => self.access_setup(content, compact, cx),
            s if s.jobs.is_empty() => self.setup_choices(content, list, s, compact, cx),
            s => self.setup_progress(content, list, s, compact, cx),
        };
        let can_go_back = self.settings.setup == SetupState::Drives
            && setup.jobs.is_empty()
            && (!cfg!(target_os = "macos") || setup.reviewing_access());
        let footer = if can_go_back {
            row()
                .justify_between()
                .child(
                    Button::new("setup-appearance-back")
                        .ghost()
                        .label("Back")
                        .icon(gpui_component::Icon::default().path(Icon::ChevronLeft.path()))
                        .disabled(self.operation.is_some())
                        .on_click(cx.listener(|this, _, w, cx| this.review_appearance(w, cx))),
                )
                .child(footer)
        } else {
            footer
        };
        let error = setup
            .error
            .as_ref()
            .or(self.error.as_ref())
            .or(self.drives.notice.as_ref())
            .or(self.drives.error.as_ref());
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .px_6()
            .pb(crate::ui(if compact { 12. } else { 44. }))
            .child(
                body.when_some(error, |s, error| {
                    s.child(
                        div()
                            .id("setup-error")
                            .role(Role::Alert)
                            .text_sm()
                            .text_color(rgb(p.error()))
                            .child(error.clone()),
                    )
                })
                .child(footer.flex_shrink_0()),
            )
    }

    fn setup_choices(
        &self,
        content: Div,
        mut list: Stateful<Div>,
        setup: &Setup,
        compact: bool,
        cx: &Context<Self>,
    ) -> (Div, Div) {
        let d = &self.drives;
        let p = self.palette();
        let busy = self.operation.is_some();
        let choices = d
            .connected
            .iter()
            .flatten()
            .filter(|drive| drive.available(&self.roots));
        let mut available = 0;
        for (i, drive) in choices.enumerate() {
            available += 1;
            let selected = setup.selected.contains(drive);
            let name = drive.title();
            let kind = if drive.startup {
                "Startup disk"
            } else {
                "Local drive"
            };
            let detail = self
                .storage
                .capacity_label(&drive.path)
                .map_or_else(|| kind.to_owned(), |space| format!("{kind}  ·  {space}"));
            let choice = drive.clone();
            list = list.child(
                Checkbox::new(("setup-drive", i))
                    .w_full()
                    .flex_shrink_0()
                    .items_center()
                    .gap_4()
                    .px_4()
                    .py(crate::ui(if compact { 9. } else { 12. }))
                    .rounded_lg()
                    .border_1()
                    .bg(rgba((p.panel << 8) | 0x85))
                    .border_color(rgba((p.line << 8) | 0x67))
                    .when(selected, |s| {
                        s.border_color(rgba((p.accent << 8) | 0x9a))
                            .bg(rgba((p.accent << 8) | 0x10))
                    })
                    .hover(move |s| s.bg(rgba((p.text << 8) | 0x10)))
                    .accessibility_label(format!("Index {name}, {detail}"))
                    .checked(selected)
                    .disabled(busy)
                    .child(drive_info(drive, detail, p, compact))
                    .on_change(cx.listener(move |this, checked, _, cx| {
                        if let Some(setup) = &mut this.drives.setup {
                            setup.select(&choice, *checked);
                            cx.notify();
                        }
                    })),
            );
        }
        if available == 0 {
            let text = if !d.initialized && self.error.is_none() {
                "Finding connected drives…"
            } else if d.connected.is_none() {
                "Couldn’t load drives. Refresh to try again."
            } else if self.roots.is_empty() {
                "No local drives found. Connect a drive and refresh."
            } else {
                "All connected drives are already indexed."
            };
            list = list.child(muted(p).py_3().child(text));
        }
        let description = if self.settings.setup == SetupState::Indexing {
            "Setup was interrupted. Completed drives are saved. Choose the drives you still want to index."
        } else if compact {
            "Search entire drives. Sync continues after you close JFFI."
        } else {
            "Search by name across entire drives. JFFI keeps the index up to date in the background, even after you close the window."
        };
        let header = row()
            .justify_between()
            .flex_shrink_0()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_sm()
                    .child(if available > 1 {
                        format!("Connected drives ({available})")
                    } else {
                        "Connected drives".to_owned()
                    }),
            )
            .child(
                Button::new("setup-refresh")
                    .ghost()
                    .small()
                    .icon(gpui_component::Icon::default().path(Icon::RefreshCw.path()))
                    .label("Refresh")
                    .disabled(busy || d.reading)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.error.is_some() || this.drives.notice.is_some() {
                            this.open_index(false, cx);
                        }
                        this.read_drives(cx);
                        this.refresh_storage(cx);
                    })),
            );
        let body = content
            .child(heading(
                p,
                Icon::HardDrive,
                "Choose drives to index",
                description,
                compact,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .gap_1()
                    .child(header)
                    .child(
                        self.smooth
                            .vertical_with_scrollbar("setup-drives", list, cx),
                    ),
            )
            .child(
                row()
                    .flex_shrink_0()
                    .child(icon(Icon::LockKeyhole, p.muted))
                    .child(muted(p).child(
                        "Names and metadata stay on this computer. Inaccessible items are skipped.",
                    )),
            );
        let count = setup.selected.len();
        let label = if count > 1 {
            format!("Index {count} drives")
        } else {
            "Start indexing".into()
        };
        let footer = row()
            .justify_end()
            .child(
                Button::new("setup-later")
                    .ghost()
                    .label(if self.roots.is_empty() {
                        "Set up later"
                    } else {
                        "Continue"
                    })
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.leave_setup(cx);
                        this.focus.focus(w, cx);
                    })),
            )
            .child(
                Button::new("setup-index")
                    .primary()
                    .label(label)
                    .disabled(busy || available == 0 || count == 0 || self.error.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.begin_setup_scan(cx))),
            );
        #[cfg(target_os = "macos")]
        let footer = row()
            .justify_between()
            .child(
                Button::new("setup-back")
                    .ghost()
                    .label("Back")
                    .icon(gpui_component::Icon::default().path(Icon::ChevronLeft.path()))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.review_disk_access(cx))),
            )
            .child(footer);
        (body, footer)
    }

    fn setup_progress(
        &self,
        content: Div,
        mut list: Stateful<Div>,
        setup: &Setup,
        compact: bool,
        cx: &Context<Self>,
    ) -> (Div, Div) {
        let p = self.palette();
        let active = self.drives.scan.as_ref();
        let activity = active
            .map(|a| a.scan.activity(a.started))
            .unwrap_or_default();
        let (current, stopping) = (activity.counts, activity.stopping);
        let total = setup.totals(current);
        let single = setup.jobs.len() == 1;
        let title = if stopping {
            "Stopping indexing…"
        } else if active.is_some() {
            if single {
                "Indexing your drive"
            } else {
                "Indexing your drives"
            }
        } else if setup.complete() {
            "Your index is ready"
        } else if setup
            .jobs
            .iter()
            .any(|j| matches!(j.status, Status::Failed(_)))
        {
            if single {
                "Couldn’t index this drive"
            } else {
                "Some drives need attention"
            }
        } else {
            "Indexing stopped"
        };
        let mut overview = summary(total);
        if !single
            && let Some(index) = setup
                .jobs
                .iter()
                .position(|job| matches!(job.status, Status::Indexing(_)))
        {
            overview = format!("Drive {} of {}  ·  {overview}", index + 1, setup.jobs.len());
        }
        let body = content
            .child(heading(
                p,
                if setup.complete() {
                    Icon::CircleCheck
                } else {
                    Icon::Database
                },
                title,
                overview.clone(),
                compact,
            ))
            .when_some(active, |body, a| {
                body.child(self.progress_track(
                    current.estimate(),
                    format!("{} · {overview} · {}", a.label, activity.status()),
                    cx,
                ))
            });
        for (index, job) in setup.jobs.iter().enumerate() {
            let (detail, indicator) = match &job.status {
                Status::Waiting => (
                    "Waiting".to_owned(),
                    icon(Icon::Clock, p.muted).into_any_element(),
                ),
                Status::Indexing(started) => {
                    let elapsed = clock(started.elapsed());
                    (
                        if stopping || current.finishing || single {
                            activity.status()
                        } else if activity.items_per_second.is_some()
                            || activity.remaining.is_some()
                        {
                            format!("{}  ·  {}", summary(current), activity.status())
                        } else {
                            summary(current)
                        },
                        div()
                            .text_sm()
                            .text_color(rgb(p.accent_text()))
                            .child(elapsed)
                            .into_any_element(),
                    )
                }
                Status::Done(counts, elapsed) => (
                    if single {
                        format!("Indexed in {}", timing(*counts, *elapsed))
                    } else {
                        format!("{}  ·  {}", summary(*counts), timing(*counts, *elapsed))
                    },
                    icon(Icon::CircleCheck, p.success())
                        .size(crate::ui(20.))
                        .into_any_element(),
                ),
                Status::Failed(reason) => (
                    reason.clone(),
                    icon(Icon::CircleAlert, p.error()).into_any_element(),
                ),
                Status::Stopped => (
                    "Stopped".into(),
                    icon(Icon::CircleStop, p.muted).into_any_element(),
                ),
            };
            list = list.child(
                row()
                    .id(("setup-job", index))
                    .px_4()
                    .py(crate::ui(if compact { 9. } else { 12. }))
                    .flex_shrink_0()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgba((p.line << 8) | 0x52))
                    .bg(rgba((p.panel << 8) | 0x85))
                    .child(drive_info(&job.drive, detail.clone(), p, compact))
                    .child(indicator)
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(detail.clone()).build(w, cx)
                    }),
            );
        }
        let mut footer = row().justify_end();
        let detail = if active.is_some() {
            footer = footer.child(
                Button::new("setup-stop")
                    .label(if stopping {
                        "Stopping…"
                    } else {
                        "Stop indexing"
                    })
                    .disabled(stopping || current.finishing)
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_scan(cx))),
            );
            if single {
                "Keep this window open. Stopping discards the unfinished scan."
            } else {
                "Keep this window open. Stopping saves only completed drives."
            }
        } else {
            let busy = self.operation.is_some();
            if !setup.complete() {
                footer = footer.child(
                    Button::new("setup-review")
                        .label("Review drives")
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.review_drives(cx))),
                );
            }
            if self.sync == "paused" && !self.roots.is_empty() {
                footer = footer.child(
                    Button::new("setup-sync")
                        .label("Resume sync")
                        .on_click(cx.listener(|this, _, _, cx| this.set_sync(true, cx))),
                );
            }
            footer = footer.child(
                Button::new("setup-open")
                    .primary()
                    .label(if setup.complete() {
                        "Open JFFI"
                    } else {
                        "Continue"
                    })
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.leave_setup(cx);
                        this.focus.focus(w, cx);
                    })),
            );
            if !setup.complete() {
                "Review your drives to try again. Completed drives stay indexed."
            } else if self.sync == "paused" {
                "Background sync is paused. Resume it to keep this index up to date."
            } else if total.skipped > 0 {
                "Some items were inaccessible or changed during the scan. You can reindex in Settings."
            } else {
                "JFFI keeps your index up to date even after you close the window."
            }
        };
        let body = body
            .child(
                self.smooth
                    .vertical_with_scrollbar("setup-drives", list, cx),
            )
            .child(muted(p).line_height(crate::ui(19.)).child(detail))
            .when(setup.complete(), |s| s.child(self.login_option(cx)));
        let footer = if active.is_none() && self.sync == "running" && !self.roots.is_empty() {
            row()
                .justify_between()
                .child(
                    row()
                        .child(icon(Icon::RefreshCw, p.success()))
                        .child(muted(p).child("Sync active")),
                )
                .child(footer)
        } else {
            footer
        };
        (body, footer)
    }
}
