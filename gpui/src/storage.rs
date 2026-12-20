//! Mounted capacity and indexed file lengths have different scopes and sources.
use super::*;
use crate::view::{Palette, bytes, icon, tool};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    tooltip::Tooltip,
};
use gpui_kit_assets::IconName as Icon;

mod indexed;

#[derive(Default)]
pub(crate) struct Storage {
    pub open: bool,
    indexed_only: bool,
    from_right: bool,
    volumes: Vec<Volume>,
    reading: bool,
    indexed: indexed::Indexed,
}

struct Volume {
    root: String,
    label: String,
    network: bool,
    space: Option<Space>,
}

impl Volume {
    fn matches(&self, path: &str) -> bool {
        if cfg!(windows) {
            self.root
                .trim_end_matches(['\\', '/'])
                .eq_ignore_ascii_case(path.trim_end_matches(['\\', '/']))
        } else {
            self.root == path
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Space {
    total: u64,
    free: u64,
}
impl Space {
    fn new(total: u64, free: u64) -> Option<Self> {
        (total > 0 && free <= total).then_some(Self { total, free })
    }
    fn used(self) -> u64 {
        self.total - self.free
    }
    fn ratio(self) -> f32 {
        self.used() as f32 / self.total.max(1) as f32
    }
}

fn local_total(volumes: &[Volume]) -> Space {
    volumes
        .iter()
        .filter(|v| !v.network)
        .filter_map(|v| v.space)
        .fold(Space::default(), |a, b| Space {
            total: a.total.saturating_add(b.total),
            free: a.free.saturating_add(b.free),
        })
}

#[cfg(windows)]
fn volumes(network: bool) -> Vec<Volume> {
    use windows::{Win32::Storage::FileSystem::*, core::PCWSTR};
    const FIXED: u32 = 3;
    const REMOVABLE: u32 = 2;
    const REMOTE: u32 = 4;
    let mut result = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mask = unsafe { GetLogicalDrives() };
    for n in 0..26 {
        if mask & (1 << n) == 0 {
            continue;
        }
        let letter = (b'A' + n) as char;
        let root = [letter as u16, 58, 92, 0];
        let path = PCWSTR(root.as_ptr());
        // All pointers refer to stack buffers that outlive these synchronous calls.
        let kind = unsafe { GetDriveTypeW(path) };
        if !matches!(kind, FIXED | REMOVABLE | REMOTE) || network != (kind == REMOTE) {
            continue;
        }
        if !network {
            let mut guid = [0u16; 64];
            if unsafe { GetVolumeNameForVolumeMountPointW(path, &mut guid) }.is_ok()
                && !seen.insert(guid)
            {
                continue;
            }
        }
        let (mut free, mut total) = (0, 0);
        let space = unsafe { GetDiskFreeSpaceExW(path, Some(&mut free), Some(&mut total), None) }
            .ok()
            .and_then(|_| Space::new(total, free));
        let mut name = [0u16; 261];
        let label = if !network
            && space.is_some()
            && unsafe { GetVolumeInformationW(path, Some(&mut name), None, None, None, None) }
                .is_ok()
            && name[0] != 0
        {
            String::from_utf16_lossy(
                &name[..name.iter().position(|v| *v == 0).unwrap_or(name.len())],
            )
        } else if network {
            "Network drive".into()
        } else if kind == REMOVABLE {
            "Removable drive".into()
        } else {
            "Local disk".into()
        };
        result.push(Volume {
            root: format!("{letter}:\\"),
            label: format!("{label} ({letter}:)"),
            network,
            space,
        });
    }
    result
}

#[cfg(unix)]
fn mounted(paths: Vec<(String, String)>) -> Vec<Volume> {
    use std::{ffi::CString, os::unix::fs::MetadataExt};
    let mut seen = std::collections::HashSet::new();
    paths
        .into_iter()
        .filter_map(|(path, label)| {
            if !seen.insert(std::fs::metadata(&path).ok()?.dev()) {
                return None;
            }
            let root = path;
            let path = CString::new(root.as_str()).ok()?;
            let mut stat = std::mem::MaybeUninit::uninit();
            // statvfs initializes the output buffer only on success.
            let space = if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } == 0 {
                let stat = unsafe { stat.assume_init() };
                let unit = stat.f_frsize;
                Space::new(
                    (stat.f_blocks as u64).saturating_mul(unit),
                    (stat.f_bfree as u64).saturating_mul(unit),
                )
            } else {
                None
            };
            Some(Volume {
                root,
                label,
                network: false,
                space,
            })
        })
        .collect()
}

fn bar(p: Palette, space: Space, height: f32) -> Div {
    // Keep ordinary usage green, approaching amber at 80% and red at 95%.
    let pressure = ((space.ratio() - 0.55) / 0.4).clamp(0., 1.);
    let fill = hsla(
        (145. - 142. * pressure) / 360.,
        0.65,
        if p.text > p.base { 0.65 } else { 0.38 },
        1.,
    );
    div()
        .h(ui(height))
        .w_full()
        .rounded_full()
        .overflow_hidden()
        .bg(rgba((p.line << 8) | 0x45))
        .child(
            div()
                .h_full()
                .w(relative(space.ratio()))
                .rounded_full()
                .bg(fill),
        )
}
fn row() -> Div {
    div().flex().items_center().gap_3()
}

fn glass(p: Palette) -> Div {
    div()
        .rounded_lg()
        .border_1()
        .border_color(rgba((p.line << 8) | 0x32))
        .bg(rgba((p.panel << 8) | 0x65))
}

fn volume_graph(p: Palette, volume: &Volume, compact: bool) -> Div {
    let mut label = row()
        .gap_2()
        .child(
            icon(
                if volume.network {
                    Icon::Cloud
                } else {
                    Icon::HardDrive
                },
                p.accent,
            )
            .size(ui(19.)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(volume.label.clone()),
        );
    let graph = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap_2()
        .text_size(ui(14.));
    let Some(space) = volume.space else {
        return graph.child(label).child(
            div()
                .text_xs()
                .text_color(rgb(p.muted))
                .child("Capacity unavailable"),
        );
    };
    label = label.child(
        div()
            .flex_shrink_0()
            .text_size(ui(13.))
            .font_weight(FontWeight::MEDIUM)
            .child(format!("{:.0}% used", space.ratio() * 100.)),
    );
    let mut detail = row().gap_1().text_xs().text_color(rgb(p.muted));
    if !compact {
        detail = detail
            .child(format!(
                "{} used of {}",
                bytes(Some(space.used())),
                bytes(Some(space.total))
            ))
            .child(div().flex_1())
            .child(format!("{} free", bytes(Some(space.free))));
    } else {
        detail = detail.child(format!(
            "{} free of {}",
            bytes(Some(space.free)),
            bytes(Some(space.total))
        ));
    }
    graph.child(label).child(bar(p, space, 7.)).child(detail)
}

impl Storage {
    pub(crate) fn hide(&mut self) {
        self.open = false;
        self.indexed.reader = None;
        self.indexed.clear_measurement();
    }

    pub(crate) fn capacity_label(&self, path: &str) -> Option<String> {
        let space = self.volumes.iter().find(|v| v.matches(path))?.space?;
        Some(format!(
            "{} free of {}",
            bytes(Some(space.free)),
            bytes(Some(space.total))
        ))
    }

    pub(crate) fn drive_meter(&self, path: &str, title: String, p: Palette) -> Div {
        let space = self
            .volumes
            .iter()
            .find(|volume| volume.matches(path))
            .and_then(|v| v.space);
        let label = row()
            .gap_1()
            .child(div().min_w_0().flex_1().truncate().child(title));
        let meter = div().flex().flex_col().gap_1().min_w_0().flex_1();
        if let Some(space) = space {
            meter
                .child(
                    label.child(
                        div()
                            .flex_shrink_0()
                            .text_size(ui(11.))
                            .text_color(rgb(p.muted))
                            .child(format!("{:.0}%", space.ratio() * 100.)),
                    ),
                )
                .child(bar(p, space, 3.))
        } else {
            meter.child(label)
        }
    }
}

impl Explorer {
    pub(crate) fn open_storage(&mut self, cx: &mut Context<Self>) {
        self.leave_settings(cx);
        self.storage.open = true;
        self.storage.from_right = self.right_active;
        self.storage.indexed_only = false;
        self.smooth.reset("storage-scroll");
        self.refresh_indexed_storage(cx);
        self.refresh_storage(cx);
        cx.notify();
    }

    pub(crate) fn close_storage(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.leave_settings(cx);
        self.right_active = self.storage.from_right && self.split.is_some();
        self.in_active_pane(cx, |pane, cx| pane.focus.focus(w, cx));
    }

    fn indexed_only(&self) -> bool {
        self.storage.indexed_only && self.roots.iter().any(|r| !r.indexing)
    }

    pub(crate) fn reload_storage(&mut self, cx: &mut Context<Self>) {
        if !self.indexed_only() {
            self.refresh_storage(cx);
        }
        self.refresh_indexed_storage(cx);
    }

    pub(crate) fn analyze_folder(
        &mut self,
        root: i64,
        parent: Option<i64>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Storage spans both panes. Keep the invoking pane as the destination
        // when a result is opened, even after the dashboard takes focus.
        if self.secondary {
            if let Some(owner) = self.parent_pane.as_ref().and_then(|view| view.upgrade()) {
                owner.update(cx, |this, cx| {
                    this.show_breakdown(root, parent, true, w, cx)
                });
            }
        } else {
            self.show_breakdown(root, parent, false, w, cx);
        }
    }

    fn show_breakdown(
        &mut self,
        root: i64,
        parent: Option<i64>,
        from_right: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.roots.iter().any(|r| r.root_id == root && !r.indexing) {
            return self.inform("Indexed location unavailable", cx);
        }
        self.leave_settings(cx);
        self.storage.open = true;
        self.storage.from_right = from_right;
        self.focus.focus(w, cx);
        self.focus_storage(root, parent, cx);
    }

    pub(super) fn focus_storage(&mut self, root: i64, parent: Option<i64>, cx: &mut Context<Self>) {
        self.storage.indexed_only = true;
        self.smooth.reset("storage-scroll");
        self.inspect_storage(root, parent, cx);
    }

    pub(crate) fn refresh_storage(&mut self, cx: &mut Context<Self>) {
        if self.storage.reading {
            return;
        }
        self.storage.reading = true;
        #[cfg(unix)]
        let paths = self
            .drives
            .sidebar_drives(&[])
            .map(|(path, name)| (path.to_owned(), name.to_owned()))
            .collect();
        cx.spawn(async move |this, cx| {
            #[cfg(windows)]
            let local = cx.background_spawn(async { volumes(false) }).await;
            #[cfg(unix)]
            let local = cx.background_spawn(async move { mounted(paths) }).await;
            if this
                .update(cx, |this, cx| {
                    this.storage.volumes = local;
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
            // A sleeping network share must not hold up the local capacity display.
            #[cfg(windows)]
            let remote = cx.background_spawn(async { volumes(true) }).await;
            let _ = this.update(cx, |this, cx| {
                #[cfg(windows)]
                this.storage.volumes.extend(remote);
                this.storage.reading = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn storage_panel(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let data = &self.storage;
        let indexed_only = self.indexed_only();
        let compact = width < 565.;
        let padding = ui(if compact { 16. } else { 28. });
        let reading = data.indexed.reader.is_some() || (!indexed_only && data.reading);
        let heading = row()
            .px(padding)
            .h(ui(60.))
            .flex_shrink_0()
            .gap_2()
            .child(
                tool("close-storage", Icon::ArrowLeft, "Back to files (Esc)")
                    .on_click(cx.listener(|this, _, w, cx| this.close_storage(w, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(ui(21.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Storage"),
            )
            .when(indexed_only, |s| {
                s.child(
                    Button::new("storage-overview")
                        .ghost()
                        .small()
                        .label("All drives")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.smooth.reset("storage-scroll");
                            this.storage.indexed_only = false;
                            this.refresh_storage(cx);
                            cx.notify();
                        })),
                )
            })
            .child(
                tool("refresh-space", Icon::RotateCw, "Refresh storage")
                    .disabled(reading)
                    .on_click(cx.listener(|this, _, _, cx| this.reload_storage(cx))),
            );
        let mut content = div().flex().flex_col().px(padding).pb_5().gap_4();
        if !indexed_only {
            content = self.drive_overview(content, p, compact, cx);
        }
        content = content.child(self.indexed_storage(p, compact, cx));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .max_w(ui(1040.))
            .mx_auto()
            .child(heading)
            .child(
                div()
                    .id("storage-scroll")
                    .min_h_0()
                    .flex_1()
                    .map(|el| self.smooth.vertical("storage-scroll", el, cx))
                    .child(content),
            )
    }

    fn drive_overview(
        &self,
        mut content: Div,
        p: Palette,
        compact: bool,
        cx: &Context<Self>,
    ) -> Div {
        let data = &self.storage;
        if data.volumes.is_empty() {
            return content.child(div().text_sm().text_color(rgb(p.muted)).child(
                if data.reading {
                    "Reading drive capacity…"
                } else {
                    "Drive capacity is unavailable."
                },
            ));
        }
        let total = local_total(&data.volumes);
        if data
            .volumes
            .iter()
            .filter(|v| !v.network && v.space.is_some())
            .count()
            > 1
        {
            content = content.child(div().text_sm().text_color(rgb(p.muted)).child(format!(
                "{} free of {} across local drives",
                bytes(Some(total.free)),
                bytes(Some(total.total))
            )));
        }
        let mut group = div().flex().flex_col().gap_2();
        for volume in &data.volumes {
            let path = std::path::PathBuf::from(&volume.root);
            let root = self
                .roots
                .iter()
                .find(|r| !r.indexing && !r.offline && volume.matches(&r.path))
                .map(|r| r.root_id);
            let action = if root.is_some() {
                "View indexed sizes"
            } else {
                "Browse drive"
            };
            let disabled = volume.space.is_none() && root.is_none();
            let card = glass(p)
                .id(SharedString::from(format!(
                    "storage-volume-{}",
                    volume.root
                )))
                .flex()
                .items_center()
                .gap_4()
                .px_4()
                .py_3()
                .min_w_0()
                .child(volume_graph(p, volume, compact))
                .when(!disabled, |s| {
                    s.role(Role::Button)
                        .aria_label(format!("{action} for {}", volume.label))
                        .cursor_pointer()
                        .hover(move |s| s.bg(rgba((p.text << 8) | 0x10)))
                        .child(icon(Icon::ChevronRight, p.muted))
                        .tooltip(move |w, cx| Tooltip::new(action).build(w, cx))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if let Some(root) = root {
                                this.focus_storage(root, None, cx);
                            } else {
                                this.close_storage(w, cx);
                                this.in_active_pane(cx, |pane, cx| {
                                    pane.browse_folder(path.clone(), w, cx)
                                });
                            }
                        }))
                });
            group = group.child(card);
        }
        content.child(group)
    }
}

#[cfg(test)]
mod tests {
    use super::{Space, Volume, local_total};

    #[test]
    fn a_nested_index_is_not_the_entire_drive() {
        let root = if cfg!(windows) { "D:\\" } else { "/Volumes/D" };
        let volume = Volume {
            root: root.into(),
            label: String::new(),
            network: false,
            space: None,
        };
        assert!(volume.matches(root));
        if cfg!(windows) {
            assert!(volume.matches("d:"));
            assert!(volume.matches("D:/"));
            assert!(!volume.matches("D:\\Projects"));
        } else {
            assert!(!volume.matches("/Volumes/D/Projects"));
        }
    }

    #[test]
    fn only_readable_local_volumes_count() {
        let vol = |network, space| Volume {
            root: String::new(),
            label: String::new(),
            network,
            space,
        };
        let total = local_total(&[
            vol(false, Space::new(100, 30)),
            vol(false, None),
            vol(true, Space::new(900, 600)),
            vol(false, Space::new(50, 20)),
        ]);
        assert_eq!((total.total, total.used(), total.free), (150, 100, 50));
        assert!(Space::new(0, 0).is_none());
        assert!(Space::new(10, 11).is_none());
    }
}
