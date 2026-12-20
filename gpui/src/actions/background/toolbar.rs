//! Allocate the action row in the same zoom-independent units GPUI renders.
//! Order in the row is independent of which commands get space first.
use super::*;
use crate::view::{Palette, ToolbarFallbacks, pane_inset, tool};
use gpui_component::{Disableable, Selectable, button::Button};

const BUTTON: f32 = 32.;
const WIDE: f32 = 48.;
const GAP: f32 = 4.;
const GROUP_GAP: f32 = 8.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Create,
    Delete,
    Edit,
    Transfer,
    Folder,
    Display,
}

impl Action {
    fn group(self) -> Group {
        use Action::*;
        match self {
            NewFolder | NewFile => Group::Create,
            File(FileTool::Trash) => Group::Delete,
            File(FileTool::CopyAcross | FileTool::MoveAcross) => Group::Transfer,
            File(_) => Group::Edit,
            SelectAll | Open | CopyPath | Pin(_) | Index | Analyze | Refresh | NewWindow => {
                Group::Folder
            }
            Menu(_) => Group::Display,
        }
    }

    fn width(self) -> f32 {
        match self {
            Self::NewFolder | Self::NewFile | Self::File(FileTool::Trash) => WIDE,
            _ => BUTTON,
        }
    }

    // Every non-display group contributes one extra gap. The right-hand
    // display group always exists because it contains the filter.
    fn cost(self, placed: &[Self]) -> f32 {
        let group = self.group();
        let first = group != Group::Display && !placed.iter().any(|a| a.group() == group);
        self.width() + GAP + if first { GROUP_GAP } else { 0. }
    }

    pub(super) fn section_break(self, previous: Option<Self>) -> bool {
        previous.is_some_and(|prev| prev.group() != self.group())
    }

    fn divider_before(self, previous: Option<Self>) -> bool {
        previous.is_some_and(|prev| prev.group() == Group::Delete || self.group() == Group::Delete)
    }
}

// The divider adds a flex gap on each side. Keep the same total width
// as a normal group boundary so overflow and rendering agree.
fn delete_divider(p: Palette) -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .justify_center()
        .w(ui(GROUP_GAP - GAP))
        .child(div().w(px(1.)).h(ui(18.)).bg(rgba((p.line << 8) | 0x70)))
}

struct Layout {
    inline: Vec<Action>,
    overflow: Vec<Action>,
}

impl Layout {
    fn fit(mut actions: Vec<Action>, available: f32) -> Self {
        // Filter always stays reachable. Try the entire set before reserving
        // a More button, otherwise the final command can never replace it.
        let required = actions
            .iter()
            .enumerate()
            .map(|(i, action)| action.cost(&actions[..i]))
            .sum::<f32>()
            + BUTTON;
        let mut overflow = Vec::new();
        if required > available {
            let mut remaining = available - BUTTON - GAP - BUTTON;
            let mut inline = Vec::with_capacity(actions.len());
            for action in actions {
                let cost = action.cost(&inline);
                if cost <= remaining {
                    inline.push(action);
                    remaining -= cost;
                } else {
                    overflow.push(action);
                }
            }
            actions = inline;
        }
        actions.sort_unstable();
        overflow.sort_unstable();
        Self {
            inline: actions,
            overflow,
        }
    }
}

impl Explorer {
    fn toolbar_actions(&self, missing: ToolbarFallbacks) -> Vec<Action> {
        use Action::*;
        use FileTool::*;
        use Options::*;
        let writable = self.writable_folder();
        let search = self.query.searching();
        let mut items = Vec::with_capacity(20);
        // Keep transfer shortcuts at hand in split panes. Selection and
        // clipboard changes only affect enablement, never button positions.
        if (writable || search) && self.in_split() {
            items.extend([File(CopyAcross), File(MoveAcross)]);
        }
        if writable {
            items.extend([NewFolder, NewFile]);
        }
        if writable || search {
            items.push(File(Trash));
            if writable {
                items.push(File(Paste));
            }
            items.extend([File(Copy), File(Cut), File(Rename)]);
        }
        if missing.refresh {
            items.push(Refresh);
        }
        if let Some(pinned) = self.folder_pinned() {
            items.push(Pin(pinned));
        }
        if !search {
            items.push(CopyPath);
        }
        if self.query.browsing() {
            items.push(Index);
        }
        items.push(Menu(Sort));
        if missing.view {
            items.push(Menu(View));
        }
        if !self.gallery {
            items.push(Menu(Columns));
        } else if !missing.view {
            items.push(Menu(Thumbnails));
        }
        items.push(Open);
        if !self.rows.is_empty() {
            items.push(SelectAll);
        }
        if self.analysis_target().is_some() {
            items.push(Analyze);
        }
        if missing.new_window {
            items.push(NewWindow);
        }
        items
    }

    fn action_button(&self, action: Action, p: Palette, cx: &Context<Self>) -> Button {
        let info = action.info(self.secondary);
        let disabled = !self.action_enabled(action);
        p.action_tool(info.id, info.icon, info.tip, disabled, cx)
            .selected(matches!(action, Action::Pin(true)))
            .w(ui(action.width()))
            .on_click(cx.listener(move |pane, event: &ClickEvent, w, cx| {
                pane.run_action(action, event.position(), w, cx);
            }))
    }

    pub(crate) fn file_toolbar(
        &self,
        width: f32,
        missing: ToolbarFallbacks,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.palette();
        let inset = pane_inset(width);
        let mut row = div()
            .flex()
            .items_center()
            .h(ui(40.))
            .px(ui(inset))
            .gap(ui(GAP))
            .flex_shrink_0();
        if self.at_home() {
            return row.child(
                p.action_tool(
                    "browse",
                    Icon::FolderOpen,
                    "Open folder (Ctrl+O)",
                    false,
                    cx,
                )
                .when(width >= 300., |b| b.label("Open folder"))
                .on_click(cx.listener(|this, _, w, cx| this.pick_folder(w, cx))),
            );
        }
        let Layout { inline, overflow } =
            Layout::fit(self.toolbar_actions(missing), width - 2. * inset);
        let mut previous = None;
        let mut display = div().flex().items_center().gap(ui(GAP));
        for action in inline {
            let button = self.action_button(action, p, cx);
            if action.group() == Group::Display {
                display = display.child(button);
            } else {
                if action.divider_before(previous) {
                    row = row.child(delete_divider(p)).child(button);
                } else {
                    row = row.child(
                        button.when(action.section_break(previous), |b| b.ml(ui(GROUP_GAP))),
                    );
                }
                previous = Some(action);
            }
        }
        // The last group stretches to the right edge, even when it contains
        // only Filter and More. Keep a little space after the file actions.
        display = display
            .flex_1()
            .justify_end()
            .when(previous.is_some(), |s| s.ml(ui(GROUP_GAP)))
            .child(self.type_filter(p, cx));
        if !overflow.is_empty() {
            display = display.child(
                tool("folder-actions", Icon::Ellipsis, "More actions")
                    .disabled(self.toolbar_busy())
                    .on_click(cx.listener(move |pane, event: &ClickEvent, w, cx| {
                        pane.more_actions(&overflow, event.position(), w, cx)
                    })),
            );
        }
        row.child(display)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Action, Action::*, BUTTON, FileTool::*, GAP, GROUP_GAP, Group, Icon, Layout, Options::*,
    };

    // Measure the rendered sequence independently of priority and allocation.
    fn row_width(buttons: &[Action], more: bool) -> f32 {
        let mut width = BUTTON;
        let mut group = Group::Display;
        for button in buttons.iter().rev() {
            if group != button.group() {
                group = button.group();
                width += GROUP_GAP;
            }
            width += GAP + button.width();
        }
        if more {
            width += GAP + BUTTON;
        }
        width
    }

    #[test]
    fn delete_has_dividers_only_between_visible_actions() {
        let row = Layout::fit(
            vec![File(Copy), File(Cut), NewFile, File(Trash), NewFolder],
            600.,
        );
        assert_eq!(
            row.inline,
            [NewFolder, NewFile, File(Trash), File(Cut), File(Copy)]
        );
        assert!(!NewFile.divider_before(Some(NewFolder)));
        assert!(File(Trash).divider_before(Some(NewFile)));
        assert!(File(Cut).divider_before(Some(File(Trash))));
        assert!(!File(Copy).divider_before(Some(File(Cut))));
        // Search has no creation tools, and narrow panes can overflow Delete.
        assert!(!File(Trash).divider_before(None));
        assert!(!File(Cut).divider_before(Some(NewFile)));
    }

    #[test]
    fn primary_buttons_share_a_wide_target_and_fit_at_the_exact_boundary() {
        let buttons = vec![NewFolder, NewFile, File(Trash)];
        for button in &buttons {
            assert_eq!(button.width(), 48.);
            assert!(!button.info(false).tip.is_empty());
        }
        assert_eq!(File(Copy).width(), 32.);
        let width = row_width(&buttons, false);
        let full = Layout::fit(buttons.clone(), width);
        assert!(full.overflow.is_empty());
        assert_eq!(full.inline, buttons);
        let narrow = Layout::fit(buttons, width - 0.1);
        assert_eq!(narrow.inline, [NewFolder, NewFile]);
        assert_eq!(narrow.overflow, [File(Trash)]);
    }

    #[test]
    fn a_smaller_command_can_fill_space_left_by_a_wide_one() {
        let row = Layout::fit(vec![NewFolder, NewFile, File(Trash), Menu(Sort)], 216.);
        assert_eq!(row.inline, [NewFolder, NewFile, Menu(Sort)]);
        assert_eq!(row.overflow, [File(Trash)]);
        assert_eq!(row_width(&row.inline, true), 216.);
    }

    #[test]
    fn split_panes_keep_both_transfer_directions_even_when_narrow() {
        let transfers = [File(CopyAcross), File(MoveAcross)];
        let mut buttons = transfers.to_vec();
        buttons.extend([
            NewFolder,
            NewFile,
            File(Paste),
            File(Trash),
            Menu(View),
            NewWindow,
        ]);
        let row = Layout::fit(buttons, 180.);
        assert_eq!(row.inline, transfers);
        assert!(row.overflow.contains(&Menu(View)));
        assert!(row.overflow.contains(&NewWindow));
        assert_eq!(File(MoveAcross).info(false).icon, Icon::ArrowRightToLine);
        assert_eq!(File(MoveAcross).info(true).icon, Icon::ArrowLeftToLine);
    }

    #[test]
    fn every_width_has_one_copy_of_each_command_and_no_wasted_slot() {
        let priority = vec![
            File(CopyAcross),
            File(MoveAcross),
            NewFolder,
            NewFile,
            File(Paste),
            File(Trash),
            File(Cut),
            File(Copy),
            File(Rename),
            Refresh,
            Pin(true),
            CopyPath,
            Menu(Sort),
            Menu(View),
            Menu(Columns),
            Open,
            SelectAll,
            Analyze,
            NewWindow,
        ];
        let mut all = priority.clone();
        all.sort_unstable();
        let full_width = row_width(&all, false);
        for half in 280..=2000 {
            let available = half as f32 * 0.5;
            let Layout { inline, overflow } = Layout::fit(priority.clone(), available);
            assert!(inline.is_sorted() && overflow.is_sorted());
            assert_eq!(overflow.is_empty(), available >= full_width);
            assert!(row_width(&inline, !overflow.is_empty()) <= available);
            let mut total = inline.clone();
            total.extend(&overflow);
            total.sort_unstable();
            assert_eq!(total, all);
            for &hidden in &overflow {
                let mut candidate = inline.clone();
                candidate.push(hidden);
                candidate.sort_unstable();
                assert!(
                    row_width(&candidate, overflow.len() > 1) > available,
                    "{available} {hidden:?}"
                );
            }
        }
    }
}
