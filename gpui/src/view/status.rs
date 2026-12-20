//! A single window footer carries notices from both panes. Keep the pane
//! selection controls and item counts next to their own file lists.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Kind {
    Location,
    Info,
    Operation,
    Input,
    Drive,
    Read,
    Error,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Status {
    kind: Kind,
    text: SharedString,
}

impl Status {
    fn new(kind: Kind, text: impl Into<SharedString>) -> Self {
        Self {
            kind,
            text: text.into(),
        }
    }

    fn control(&self) -> Option<(Icon, &'static str)> {
        match self.kind {
            Kind::Read => Some((Icon::RefreshCw, "Retry reading files")),
            Kind::Error | Kind::Drive => Some((Icon::X, "Dismiss message")),
            _ => None,
        }
    }

    fn render(
        self,
        right: bool,
        label_pane: bool,
        palette: Palette,
        cx: &Context<Explorer>,
    ) -> Div {
        let message = if label_pane {
            let pane = if right { "Right" } else { "Left" };
            SharedString::from(format!("{pane} pane · {}", self.text))
        } else {
            self.text.clone()
        };
        row()
            .min_w_0()
            .when(matches!(self.kind, Kind::Error | Kind::Read), |s| {
                s.text_color(rgb(palette.error()))
            })
            .child(
                div()
                    .id("status")
                    .role(Role::Status)
                    .min_w_0()
                    .truncate()
                    .child(message.clone())
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(message.clone()).build(w, cx)
                    }),
            )
            .when_some(self.control(), |s, (icon, label)| {
                s.child(tool("status-action", icon, label).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if !right {
                            this.act_on_status(&self, cx);
                        } else if let Some(other) = this.split.clone() {
                            other.update(cx, |pane, cx| pane.act_on_status(&self, cx));
                        }
                    },
                )))
            })
    }
}

/// Prefer the focused pane on ties. A quiet background pane cannot replace
/// foreground navigation hints, but failures and completed work stay visible.
fn choose(
    left: Option<Status>,
    right: Option<Status>,
    right_active: bool,
) -> Option<(bool, Status)> {
    let (active, other) = if right_active {
        (right, left)
    } else {
        (left, right)
    };
    let other = other.filter(|s| !matches!(s.kind, Kind::Location | Kind::Input));
    match (active, other) {
        (Some(a), Some(b)) if b.kind > a.kind => Some((!right_active, b)),
        (Some(a), _) => Some((right_active, a)),
        (None, other) => other.map(|s| (!right_active, s)),
    }
}

impl Explorer {
    pub(super) fn sync_control(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        use gpui_component::button::{Button, ButtonVariants};
        let p = self.palette();
        let running = self.sync == "running";
        let (text, color) = match self.sync_recovery {
            Some(recovery) => (
                if recovery.access && recovery.checked == 0 {
                    "Checking folders…".into()
                } else if recovery.checked == 0 {
                    "Checking drive…".into()
                } else {
                    format!("{} checked", table::item_number(recovery.checked as usize))
                },
                p.category_color("archives"),
            ),
            None if running => ("Sync active".into(), p.success()),
            None => (
                match self.sync.as_str() {
                    "" => "Checking sync…".into(),
                    "starting" => "Starting sync…".into(),
                    "pausing" => "Pausing sync…".into(),
                    state => format!("Sync {state}"),
                },
                p.muted,
            ),
        };
        let action = if running { "Pause sync" } else { "Resume sync" };
        let enabled = matches!(
            self.sync.as_str(),
            "running" | "paused" | "stopped" | "waiting"
        );
        Button::new("sync")
            .ghost()
            .compact()
            .ml(ui(-6.))
            .px(ui(6.))
            .h(ui(26.))
            .disabled(!enabled)
            .accessibility_label(if enabled {
                format!("{text}. {action}")
            } else {
                text.clone()
            })
            .when(enabled, |b| b.tooltip(action))
            .child(
                row()
                    .gap(ui(5.))
                    .text_size(ui(12.))
                    .text_color(rgb(p.muted))
                    .child(div().size(ui(7.)).rounded_full().bg(rgb(color)))
                    .child(text),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.set_sync(!running, cx)))
    }

    pub(crate) fn pane_status(&self) -> Option<Status> {
        if let Some(error) = &self.error {
            return Some(Status::new(Kind::Error, error.clone()));
        }
        if let Some(failure) = &self.page_keys.failure {
            return Some(Status::new(
                Kind::Read,
                format!("Couldn’t read more files · {}", failure.message),
            ));
        }
        if let Some(text) = self.box_status() {
            return Some(Status::new(Kind::Input, text));
        }
        if let Some(operation) = self.operation {
            return Some(Status::new(Kind::Operation, operation));
        }
        if let Some(edit) = self.edit {
            let text = if edit.action == EditAction::Rename && self.file_width >= 545. {
                "Enter to save · Tab for next · Esc to cancel"
            } else {
                "Enter to save · Esc to cancel"
            };
            return Some(Status::new(Kind::Input, text));
        }
        if let Some(text) = self.typing_status() {
            return Some(Status::new(Kind::Input, text.to_owned()));
        }
        if let Some(request) = &self.pending_selection {
            let text = match request {
                actions::FolderSelection::Reveal(_) | actions::FolderSelection::Prefix { .. } => {
                    "Locating item · Esc to cancel"
                }
                actions::FolderSelection::End { extend: false, .. } => {
                    "Finding last item · Esc to cancel"
                }
                _ => "Selecting items · Esc to cancel",
            };
            return Some(Status::new(Kind::Input, text));
        }
        if let Some(text) = self.drives.footer_notice() {
            return Some(Status::new(Kind::Drive, text.to_owned()));
        }
        if let Some(text) = &self.info {
            return Some(Status::new(Kind::Info, text.clone()));
        }
        if self.section_open() {
            return None;
        }
        self.query.browsing().then(|| {
            Status::new(
                Kind::Location,
                if cfg!(windows) {
                    "Local folder · Not indexed"
                } else {
                    "Read only · Not indexed"
                },
            )
        })
    }

    fn act_on_status(&mut self, shown: &Status, cx: &mut Context<Self>) {
        if self.pane_status().as_ref() != Some(shown) {
            return;
        }
        match shown.kind {
            Kind::Error => self.error = None,
            Kind::Read => self.retry_listing_read(cx),
            Kind::Drive => self.drives.clear_notice(),
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn window_status(&self, split: bool, cx: &Context<Self>) -> Option<Div> {
        let right = self
            .split
            .as_ref()
            .filter(|_| split)
            .and_then(|pane| pane.read(cx).pane_status());
        let active = split && self.right_active;
        let (right, status) = choose(self.pane_status(), right, active)?;
        let label_pane = split && (right != active || status.control().is_some());
        Some(status.render(right, label_pane, self.palette(), cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind::*, Status, choose};

    #[test]
    fn only_the_current_folder_contributes_idle_status() {
        let local = Some(Status::new(Location, "Local"));
        assert!(choose(local.clone(), None, true).is_none());
        assert!(choose(None, local.clone(), false).is_none());
        assert_eq!(
            choose(local.clone(), local, true),
            Some((true, Status::new(Location, "Local")))
        );
        assert!(choose(None, Some(Status::new(Input, "Escape to cancel")), false).is_none());
    }

    #[test]
    fn an_error_in_either_pane_survives_focus_changes() {
        let left = Status::new(Error, "Write failed");
        let right = Status::new(Error, "Read failed");
        let loc = Status::new(Location, "Local");
        assert_eq!(
            choose(Some(left.clone()), Some(loc.clone()), true),
            Some((false, left.clone()))
        );
        assert_eq!(
            choose(Some(loc), Some(right.clone()), false),
            Some((true, right.clone()))
        );
        for focus in [false, true] {
            let (owner, notice) = choose(Some(left.clone()), Some(right.clone()), focus).unwrap();
            assert_eq!(owner, focus);
            assert!(notice.control().is_some());
            assert_eq!(notice, if focus { right.clone() } else { left.clone() });
        }
    }

    #[test]
    fn retry_belongs_to_the_affected_pane_and_preserves_a_file_error() {
        let read = Status::new(Read, "Read failed");
        let write = Status::new(Error, "Copy failed");
        assert_eq!(read.control().unwrap().1, "Retry reading files");
        assert_eq!(write.control().unwrap().1, "Dismiss message");
        assert_eq!(
            choose(Some(read.clone()), Some(write.clone()), false),
            Some((true, write))
        );
        assert_eq!(
            choose(Some(read.clone()), Some(Status::new(Info, "Copied")), true),
            Some((false, read))
        );
    }

    #[test]
    fn completed_work_outweighs_location_but_not_current_editing() {
        let done = Status::new(Info, "Copied");
        let edit = Status::new(Input, "Enter to save");
        assert_eq!(
            choose(
                Some(Status::new(Location, "Local")),
                Some(done.clone()),
                false
            ),
            Some((true, done.clone()))
        );
        assert_eq!(
            choose(Some(done), Some(edit.clone()), true),
            Some((true, edit))
        );
    }
}
