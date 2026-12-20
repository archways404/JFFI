//! Effective access is a sample, not the state of a System Settings switch.
//! Check on the access pages and when a worker needs an approved app to
//! take over. The regular drive poll never spawns a permission probe.
use super::{Explorer, activity::approved_icon, scan, walkthrough::heading};
use crate::view::icon;
use gpui::{prelude::*, *};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
};
use gpui_kit_assets::IconName as Icon;
use serde::Deserialize;
use std::path::PathBuf;

const DISK_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";

#[derive(Default, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum AccessCheck {
    Available,
    Limited,
    #[default]
    Unknown,
}

#[derive(Default)]
pub(super) struct DiskAccess {
    result: Option<AccessCheck>,
    checking: bool,
    worker_waiting: bool,
}

impl DiskAccess {
    fn available(&self) -> bool {
        self.result == Some(AccessCheck::Available)
    }

    fn pending(&self) -> bool {
        self.checking || self.result.is_none()
    }

    fn status(&self) -> &'static str {
        match self.result {
            None => "Checking protected folders…",
            Some(AccessCheck::Available) => "Protected folder check passed",
            Some(AccessCheck::Limited) => "Access is limited",
            Some(AccessCheck::Unknown) => "Couldn’t confirm access",
        }
    }

    fn guidance(&self, bundle: &str) -> Option<String> {
        match self.result? {
            AccessCheck::Available => None,
            AccessCheck::Limited => Some(format!(
                "In Privacy & Security → Full Disk Access, enable {bundle}. If it’s already on, use Show in Finder to check the copy you added, then reopen the app."
            )),
            AccessCheck::Unknown => Some(
                "The check couldn’t verify both folders. A folder may be missing. Review Full Disk Access in System Settings or try again.".into()
            ),
        }
    }
}

fn row() -> Div {
    div().flex().flex_shrink_0().items_center().gap_2()
}

fn current_app() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(
        exe.ancestors()
            .find(|path| path.extension().is_some_and(|ext| ext == "app"))
            .map_or_else(|| exe.clone(), |bundle| bundle.to_owned()),
    )
}

fn show_in_finder() -> Option<Button> {
    let bundle = current_app()?;
    Some(
        Button::new("show-bundle")
            .ghost()
            .label("Show in Finder")
            .on_click(move |_, _, cx| cx.reveal_path(&bundle)),
    )
}

fn copy_app_path() -> Option<Button> {
    let path = current_app()?.display().to_string();
    Some(
        Button::new("copy-app-path")
            .ghost()
            .small()
            .icon(gpui_component::Icon::default().path(Icon::Copy.path()))
            .accessibility_label("Copy app path")
            .tooltip(format!("Copy app path · {path}"))
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
            }),
    )
}

impl Explorer {
    pub(crate) fn worker_access_changed(&mut self, waiting: bool, cx: &mut Context<Self>) {
        if self.secondary || self.drives.access.worker_waiting == waiting {
            return;
        }
        self.drives.access.worker_waiting = waiting;
        if !self.customizing_appearance() && (waiting || self.drives.open) {
            self.check_disk_access(cx);
        }
        cx.notify();
    }

    pub(crate) fn watch_disk_access(&self, window: &mut Window, cx: &Context<Self>) {
        cx.observe_window_activation(window, |this, window, cx| {
            // Settings may have been opened directly, without our button.
            if window.is_window_active()
                && !this.customizing_appearance()
                && (this.reviewing_access()
                    || this.drives.open
                    || this.drives.access.worker_waiting)
            {
                this.check_disk_access(cx);
            }
        })
        .detach();
    }

    pub(super) fn check_disk_access(&mut self, cx: &mut Context<Self>) {
        if self.drives.access.checking {
            return;
        }
        self.drives.access.checking = true;
        let engine = self.engine.clone();
        let task = cx.background_spawn(async move {
            let result =
                scan::system_query::<AccessCheck>(&engine, "check-disk-access").unwrap_or_default();
            let error = if result == AccessCheck::Available {
                crate::worker::refresh_access(&engine.db, crate::settings::trace_level()).err()
            } else {
                None
            };
            (result, error)
        });
        cx.spawn(async move |this, cx| {
            let (result, error) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.drives.access.result = Some(result);
                this.drives.access.checking = false;
                if let Some(error) = error {
                    this.drives.error =
                        Some(format!("Couldn’t refresh background access. {error}"));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn review_disk_access(&mut self, cx: &mut Context<Self>) {
        if let Some(setup) = &mut self.drives.setup
            && setup.jobs.is_empty()
        {
            setup.access_reviewed = false;
            self.check_disk_access(cx);
        }
    }

    fn continue_to_drives(&mut self, cx: &mut Context<Self>) {
        if !self.reviewing_access() || self.drives.access.pending() {
            return;
        }
        let d = &mut self.drives;
        let setup = d.setup.as_mut().unwrap();
        setup.access_reviewed = true;
        setup.reconcile(d.connected.as_deref().unwrap_or_default(), &self.roots);
        self.read_drives(cx);
        self.refresh_storage(cx);
        cx.notify();
    }

    pub(super) fn access_key(
        &mut self,
        event: &KeyDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        if key.key == "enter" && self.focus.is_focused(window) {
            if self.drives.access.available() {
                self.continue_to_drives(cx);
            } else {
                self.check_disk_access(cx);
            }
        } else if key.key == "f5" || (key.modifiers.platform && key.key == "r") {
            self.check_disk_access(cx);
        }
    }

    fn access_status(&self, setup: bool, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let access = &self.drives.access;
        let (glyph, color) = match access.result {
            Some(AccessCheck::Available) => (approved_icon(p), p.success()),
            None => (
                div().child(icon(Icon::RefreshCw, p.muted).size(crate::ui(26.))),
                p.muted,
            ),
            _ => {
                let amber = p.category_color("archives");
                (
                    div().child(icon(Icon::CircleAlert, amber).size(crate::ui(28.))),
                    amber,
                )
            }
        };
        let details = div()
            .flex()
            .flex_1()
            .min_w_0()
            .flex_col()
            .gap_1()
            .when(!setup, |s| {
                s.child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Full Disk Access"),
                )
            })
            .child(
                div()
                    .id("disk-access-status")
                    .role(Role::Status)
                    .aria_label(format!("Full Disk Access. {}", access.status()))
                    .text_color(rgb(color))
                    .text_size(crate::ui(if setup { 15. } else { 13. }))
                    .font_weight(FontWeight::MEDIUM)
                    .child(access.status()),
            );
        row().gap_3().child(glyph).child(details).child(
            Button::new("disk-access-check")
                .small()
                .ghost()
                .icon(gpui_component::Icon::default().path(Icon::RefreshCw.path()))
                .label(if access.pending() {
                    "Checking…"
                } else {
                    "Check again"
                })
                .disabled(access.pending())
                .on_click(cx.listener(|this, _, _, cx| this.check_disk_access(cx))),
        )
    }

    fn access_help(&self) -> Option<Div> {
        let bundle = current_app();
        let name = bundle
            .as_deref()
            .and_then(|path| path.file_name()?.to_str())
            .unwrap_or("jffi");
        let text = self.drives.access.guidance(name)?;
        Some(
            div()
                .text_size(crate::ui(13.))
                .line_height(crate::ui(19.))
                .text_color(rgb(self.palette().muted))
                .child(text),
        )
    }

    fn disk_settings_button() -> Button {
        Button::new("disk-access-settings")
            .label("Open System Settings")
            .icon(gpui_component::Icon::default().path(Icon::ExternalLink.path()))
            .on_click(|_, _, cx| cx.open_url(DISK_SETTINGS))
    }

    pub(super) fn access_setup(
        &self,
        content: Div,
        compact: bool,
        cx: &Context<Self>,
    ) -> (Div, Div) {
        let p = self.palette();
        let access = &self.drives.access;
        let available = access.available();
        let border = if available { p.success() } else { p.line };
        let status = div()
            .flex()
            .flex_col()
            .gap_3()
            .flex_shrink_0()
            .p(crate::ui(if compact { 12. } else { 16. }))
            .rounded_lg()
            .border_1()
            .border_color(rgba((border << 8) | 0x5c))
            .bg(rgba((p.panel << 8) | 0x85))
            .child(self.access_status(true, cx))
            .children(self.access_help())
            .when(!available, |s| {
                s.child(
                    row()
                        .gap_1()
                        .children(show_in_finder().map(|b| b.small()))
                        .children(copy_app_path()),
                )
            });
        let instructions = div().flex().flex_col()
            .gap(crate::ui(if compact { 12. } else { 20. }))
            .child(heading(
                p, if available { Icon::ShieldCheck } else { Icon::Shield }, "Full Disk Access",
                "This permission lets JFFI index protected folders with fewer prompts. It also gives the app access to private data across your Mac.",
                compact,
            ))
            .child(status)
            .child(div().text_size(crate::ui(13.)).line_height(crate::ui(19.)).text_color(rgb(p.muted))
                .child(if available {
                    "Both folders were accessible. macOS may still restrict individual items. Names and metadata stay on this Mac."
                } else {
                    "Names and metadata stay on this Mac. If you skip this step, macOS may ask about individual folders or block access."
                }));
        let body = content.child(
            div()
                .id("setup-access")
                .min_h_0()
                .pr_4()
                .child(instructions)
                .map(|s| self.smooth.vertical_with_scrollbar("setup-access", s, cx)),
        );
        let next = Button::new("disk-access-next")
            .label(if available {
                "Choose drives"
            } else {
                "Continue anyway"
            })
            .disabled(access.pending())
            .on_click(cx.listener(|this, _, _, cx| this.continue_to_drives(cx)));
        let footer = if available {
            row().justify_end().child(next.primary())
        } else {
            row()
                .justify_end()
                .child(next.ghost())
                .child(Self::disk_settings_button().primary())
        };
        (body, footer)
    }

    pub(super) fn disk_access_settings(&self, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let help = self.access_help();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .flex_shrink_0()
            .border_b_1()
            .border_color(rgba((p.line << 8) | 0x46))
            .pb_4()
            .child(self.access_status(false, cx))
            .when(
                self.drives.access.worker_waiting && self.sync_recovery.is_none(),
                |s| {
                    s.child(
                        div()
                            .text_size(crate::ui(13.))
                            .text_color(rgb(p.muted))
                            .child(if self.drives.access.available() {
                                "Sync is reconnecting to check skipped folders."
                            } else {
                                "Sync will check skipped folders automatically when access returns."
                            }),
                    )
                },
            )
            .when_some(help, |s, help| {
                s.child(help).child(
                    row()
                        .flex_wrap()
                        .child(Self::disk_settings_button().small())
                        .children(show_in_finder().map(|b| b.small()))
                        .children(copy_app_path().map(|b| b.label("Copy app path"))),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{AccessCheck, DiskAccess};
    #[test]
    fn only_a_failed_check_offers_permission_instructions() {
        let mut access = DiskAccess::default();
        assert!(access.pending());
        assert_eq!(access.status(), "Checking protected folders…");
        assert!(access.guidance("Test.app").is_none());
        access.result = Some(AccessCheck::Limited);
        assert!(access.guidance("Test.app").unwrap().contains("Test.app"));
        access.result = Some(AccessCheck::Unknown);
        assert!(!access.available());
        assert!(!access.guidance("Test.app").unwrap().contains("enable"));
        access.result = Some(AccessCheck::Available);
        assert!(access.available());
        assert!(access.guidance("Test.app").is_none());
        access.checking = true;
        assert!(access.pending());
        assert!(access.available());
        assert!(access.guidance("Test.app").is_none());
    }
}
