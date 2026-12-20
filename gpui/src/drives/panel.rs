use super::*;
use crate::view::icon;
use gpui::{FontWeight, rgb, rgba};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
};
use gpui_kit_assets::IconName as Icon;

fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, disabled: bool) -> Button {
    Button::new(id).label(label).small().disabled(disabled)
}

fn row() -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .flex_shrink_0()
}

fn label(text: impl Into<SharedString>) -> Div {
    div().min_w_0().flex_1().truncate().child(text.into())
}

impl Explorer {
    pub(crate) fn drive_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let d = &self.drives;
        let mut bar = div().flex().flex_col().flex_shrink_0().text_sm().px_3();
        if let Some(active) = &d.scan {
            bar = bar.child(self.scan_activity(active, true, cx));
        } else {
            let busy = self.operation.is_some() || d.saving || d.reading;
            let mut prompts = div()
                .id("new-drives")
                .max_h(crate::ui(116.))
                .map(|el| self.smooth.vertical("new-drives", el, cx));
            let mut any = false;
            for (i, drive) in d
                .prompts
                .iter()
                .enumerate()
                .filter(|(_, drive)| drive.available(&self.roots))
            {
                any = true;
                let choice = d
                    .connected
                    .iter()
                    .flatten()
                    .find(|d| d.matches(&drive.path) && d.identity == drive.identity)
                    .cloned();
                let skip = drive.path.clone();
                prompts = prompts.child(
                    row()
                        .py_1()
                        .child(label(format!("New drive · {}", drive.title())))
                        .child(
                            button(("accept-drive", i), "Index drive", busy || choice.is_none())
                                .primary()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(drive) = &choice {
                                        this.scan_drive(drive.clone(), cx)
                                    }
                                })),
                        )
                        .child(button(("skip-drive", i), "Skip this time", busy).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.change_drive(Change::Dismiss(skip.clone()), cx)
                            }),
                        )),
                );
            }
            if any {
                bar = bar.child(prompts);
            }
        }
        bar
    }

    pub(crate) fn drives_panel(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let d = &self.drives;
        let busy = self.removal_busy();
        let divider = || {
            div()
                .border_t_1()
                .border_color(rgba((p.line << 8) | 0x46))
                .pt_4()
        };
        let mut panel = div().flex().flex_col().gap_4().text_sm();
        if let Some(active) = &d.scan {
            panel = panel.child(self.scan_activity(active, false, cx));
        } else if let Some(recovery) = self.sync_recovery {
            panel = panel.child(self.recovery_activity(recovery, cx));
        } else if let Some(done) = &d.completed {
            panel = panel.child(self.completed_activity(done, cx));
        }
        #[cfg(target_os = "macos")]
        let mut panel = panel.child(self.disk_access_settings(cx));

        let choices = d
            .connected
            .iter()
            .flatten()
            .filter(|drive| drive.available(&self.roots));
        let mut sources = div().flex().flex_col().gap_3().child(
            row()
                .child(label("Indexed locations").font_weight(FontWeight::SEMIBOLD))
                .child(
                    button("refresh-drives", "Refresh drives", busy || d.reading)
                        .ghost()
                        .icon(gpui_component::Icon::default().path(Icon::RefreshCw.path()))
                        .on_click(cx.listener(|this, _, _, cx| this.read_drives(cx))),
                )
                .child(
                    button("index-folder", "Add folder", busy)
                        .icon(gpui_component::Icon::default().path(Icon::FolderPlus.path()))
                        .on_click(cx.listener(|this, _, _, cx| this.choose(cx))),
                ),
        );
        if self.roots.is_empty() {
            sources = sources.child(
                div()
                    .text_color(rgb(p.muted))
                    .child("No indexed locations yet."),
            );
        }
        for root in &self.roots {
            sources = sources.child(self.location_row(root, busy, cx));
        }
        // Every available disk has a direct action. Don't show an empty picker
        // or a disabled “Index drive” when all the connected disks are indexed.
        let mut choices = choices.enumerate().peekable();
        if choices.peek().is_some() {
            sources = sources.child(
                div()
                    .mt_2()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Available drives"),
            );
        } else if d.connected.is_none() {
            sources = sources.child(div().text_color(rgb(p.muted)).child(if d.reading {
                "Finding connected drives…"
            } else {
                "Drive list unavailable."
            }));
        }
        for (i, drive) in choices {
            let selected = d.choice.as_ref() == Some(&drive.path);
            let drive = drive.clone();
            sources = sources.child(
                row()
                    .child(icon(Icon::HardDrive, p.accent).size(crate::ui(21.)))
                    .child(label(drive.title()))
                    .when(drive.startup, |s| {
                        s.child(div().text_color(rgb(p.muted)).child("Startup disk"))
                    })
                    .child(
                        button(("index-drive", i), "Index drive", busy)
                            .when(selected, |b| b.primary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.scan_drive(drive.clone(), cx)
                            })),
                    ),
            );
        }
        panel = panel.child(sources);
        let mut policies = row()
            .gap_1()
            .p(crate::ui(3.))
            .rounded_md()
            .border_1()
            .border_color(rgba((p.line << 8) | 0x35))
            .bg(rgba((p.panel << 8) | 0xa9));
        for (i, (policy, name)) in [
            (DrivePolicy::Ask, "Ask first"),
            (DrivePolicy::Automatic, "Index automatically"),
            (DrivePolicy::Manual, "Manual only"),
        ]
        .into_iter()
        .enumerate()
        {
            let active = d.policy == Some(policy);
            policies =
                policies.child(
                    button(
                        ("drive-policy", i),
                        name,
                        busy || d.reading || d.policy.is_none(),
                    )
                    .ghost()
                    .toggled(active)
                    .when(active, |b| b.bg(rgb(p.select)).text_color(rgb(p.accent)))
                    .when(!active, |b| b.text_color(rgb(p.muted)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change_drive(Change::Policy(policy), cx)
                    })),
                );
        }
        panel
            .child(
                divider().child(
                    row()
                        .justify_between()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child("Newly connected drives"),
                        )
                        .child(policies),
                ),
            )
            .child(divider().child(self.database_controls(busy, cx)))
    }

    fn database_controls(&self, busy: bool, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let header = row()
            .child(icon(Icon::Database, p.muted).size(crate::ui(21.)))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child("Index database"),
            )
            .child(label(crate::view::bytes(self.drives.database_bytes)).text_color(rgb(p.muted)));
        if self.drives.confirm == Some(Removal::Database) {
            return self.removal_prompt(header, Removal::Database, busy, cx);
        }
        header.child(
            button("ask-reset-index", "Reset database…", busy)
                .ghost()
                .when(!busy, |b| b.text_color(rgb(p.error())))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.drives.confirm = Some(Removal::Database);
                    cx.notify();
                })),
        )
    }

    fn removal_prompt(&self, header: Div, action: Removal, busy: bool, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let (detail, confirm) = match action {
            Removal::Location(_) => (
                "Stop syncing this location and remove its search results? Your files and pins stay in place.",
                "Remove from index",
            ),
            Removal::Database => (
                "Clear all indexed locations and choose drives again? Your files, pins and settings stay in place.",
                "Reset database",
            ),
        };
        // Keep Cancel in the original button's row. A double click on the
        // initial action must never confirm the destructive operation.
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(header.child(
                button("cancel-removal", "Cancel", false).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.drives.confirm = None;
                        cx.notify();
                    },
                )),
            ))
            .child(
                row()
                    .gap_3()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_color(rgb(p.muted))
                            .child(detail),
                    )
                    .child(button("confirm-removal", confirm, busy).danger().on_click(
                        cx.listener(move |this, _, _, cx| this.confirm_removal(action, cx)),
                    )),
            )
    }

    fn location_row(&self, root: &Location, busy: bool, cx: &Context<Self>) -> Div {
        let d = &self.drives;
        let p = self.palette();
        let id = root.root_id;
        let disabled = busy || root.indexing;
        let title = d.drive_title(&root.path);
        let symbol = if title.is_some() {
            Icon::HardDrive
        } else {
            Icon::Folder
        };
        let color = if root.offline { p.muted } else { p.accent };
        // Keep both the drive and the folder visible for long paths, including
        // while confirming which location to remove from the index.
        let path = root.path.clone();
        let name = label(title.unwrap_or_else(|| path.clone()))
            .id(("indexed-location", id as u64))
            .text_ellipsis_middle()
            .aria_label(path.clone())
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(path.clone()).build(window, cx)
            });
        let mut location = row()
            .child(icon(symbol, color).size(crate::ui(21.)))
            .child(name)
            .when(root.offline, |r| r.child("Offline"))
            .when(root.indexing, |r| r.child("Indexing…"));
        if d.confirm == Some(Removal::Location(id)) {
            return self.removal_prompt(location, Removal::Location(id), disabled, cx);
        } else {
            location = location
                .child(
                    button(
                        ("reindex-location", id as u64),
                        "Reindex",
                        disabled || root.offline,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.scan("reindex", id.to_string().into(), cx)
                    })),
                )
                .child(
                    button(
                        ("confirm-location", id as u64),
                        "Remove from index…",
                        disabled,
                    )
                    .ghost()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.drives.confirm = Some(Removal::Location(id));
                        cx.notify();
                    })),
                );
        }
        location
    }
}
