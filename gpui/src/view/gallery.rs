use super::*;
use crate::table::Lines;
use serde::{Deserialize, Serialize};
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum GallerySize {
    Tiny,
    Small,
    #[default]
    Medium,
    Large,
    ExtraLarge,
}

impl GallerySize {
    pub(crate) const ALL: [Self; 5] = [
        Self::Tiny,
        Self::Small,
        Self::Medium,
        Self::Large,
        Self::ExtraLarge,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Tiny => "Extra small",
            Self::Small => "Small",
            Self::Medium => "Medium",
            Self::Large => "Large",
            Self::ExtraLarge => "Extra large",
        }
    }

    pub(crate) fn art(self) -> f32 {
        match self {
            Self::Tiny => 60.,
            Self::Small => 80.,
            Self::Medium => 100.,
            Self::Large => 134.,
            Self::ExtraLarge => 174.,
        }
    }

    pub(crate) fn height(self) -> f32 {
        self.art() + 54.
    }

    fn columns(self, width: f32) -> usize {
        let target = match self {
            Self::Tiny => 104.,
            Self::Small => 128.,
            Self::Medium => 155.,
            Self::Large => 202.,
            Self::ExtraLarge => 254.,
        };
        (width / target).floor().max(1.) as usize
    }
}

fn next(current: Option<GallerySize>, step: isize) -> Option<GallerySize> {
    if step == 0 {
        return current.map(|_| GallerySize::default());
    }
    let level = current.map_or(0, |size| size as usize + 1);
    level
        .saturating_add_signed(step)
        .min(GallerySize::ALL.len())
        .checked_sub(1)
        .map(|index| GallerySize::ALL[index])
}

// Keep the same file near the pointer, or the selected row at its current
// height. An old selection outside the viewport must never pull us back to it.
#[derive(Clone, Copy)]
pub(crate) struct Anchor {
    index: usize,
    y: f32,
    fraction: f32,
}

impl Anchor {
    fn offset(self, count: usize, lines: Lines, height: f32, viewport: f32) -> f32 {
        let line = lines.line(self.index.min(count.saturating_sub(1)));
        let max = (lines.count(count) as f32 * height - viewport).max(0.);
        (self.y - (line as f32 + self.fraction) * height).clamp(-max, 0.)
    }
}

#[derive(Default)]
pub(crate) struct ZoomWheel {
    last: Option<Instant>,
    amount: f32,
}

impl ZoomWheel {
    fn push(&mut self, delta: ScrollDelta, now: Instant) -> isize {
        let amount = match delta {
            ScrollDelta::Lines(point) => point.y.clamp(-1., 1.),
            ScrollDelta::Pixels(point) => f32::from(point.y) / 70.,
        };
        if amount == 0. || !amount.is_finite() {
            return 0;
        }
        if self
            .last
            .is_none_or(|t| now.duration_since(t) > Duration::from_millis(250))
            || self.amount.signum() != amount.signum()
        {
            self.amount = 0.;
        }
        self.last = Some(now);
        self.amount += amount;
        if self.amount.abs() < 1. {
            return 0;
        }
        let step = self.amount.signum();
        self.amount = self.amount.fract();
        step as isize
    }
}

impl Explorer {
    pub(crate) fn listing_height(&self) -> f32 {
        if self.gallery {
            self.settings
                .zoom
                .scale(self.layout.gallery_size.height())
                .round()
        } else {
            self.file_row_height()
        }
    }

    fn zoom_anchor(&self, pointer: Option<Point<Pixels>>) -> Anchor {
        let handle = self.scroll.0.borrow();
        let bounds = handle.base_handle.bounds();
        let height = self.listing_height();
        let offset = f32::from(handle.base_handle.offset().y);
        let lines = self.listing_lines();
        let columns = lines.columns;
        let viewport = f32::from(bounds.size.height);
        if let Some(position) = pointer {
            let width = (f32::from(bounds.size.width) - 16.).max(1.);
            let column =
                ((f32::from(position.x - bounds.origin.x) - 8.) / width * columns as f32) as usize;
            let y = f32::from(position.y - bounds.origin.y).clamp(0., viewport.max(0.));
            let row = ((y - offset) / height).max(0.);
            let slot = row.floor() as usize * columns + column.min(columns - 1);
            if let Some(index) = slot
                .checked_sub(lines.leading)
                .filter(|i| *i < self.window_len())
            {
                return Anchor {
                    index,
                    y,
                    fraction: row.fract(),
                };
            }
        }
        if let Some(index) = self.selected.and_then(|i| self.local_row(i)) {
            let y = lines.line(index) as f32 * height + height / 2. + offset;
            if (0. ..=viewport).contains(&y) {
                return Anchor {
                    index,
                    y,
                    fraction: 0.5,
                };
            }
        }
        let top = (-offset / height).max(0.);
        Anchor {
            index: lines.first(top.floor() as usize),
            y: 0.,
            fraction: top.fract(),
        }
    }

    pub(crate) fn listing_columns(&self) -> usize {
        if self.gallery {
            self.layout.gallery_size.columns(self.file_width)
        } else {
            1
        }
    }

    pub(super) fn reflow_gallery(&mut self) {
        let columns = self.listing_columns();
        if columns == self.gallery_cols && self.view_anchor.is_none() {
            return;
        }
        let anchor = self
            .view_anchor
            .take()
            .unwrap_or_else(|| self.zoom_anchor(None));
        self.smooth.cancel_files();
        self.gallery_cols = columns;
        if self.rows.is_empty() {
            return;
        }
        let state = self.scroll.0.borrow();
        if state.deferred_scroll_to_item.is_some() {
            return;
        }
        let handle = &state.base_handle;
        let offset = anchor.offset(
            self.window_len(),
            self.listing_lines(),
            self.listing_height(),
            f32::from(handle.bounds().size.height),
        );
        handle.set_offset(point(px(0.), px(offset)));
        drop(state);
        // Switching to Details adds a header, and the next row may be
        // taller. Let GPUI use the final viewport to reveal either edge.
        if self.selected.and_then(|i| self.local_row(i)) == Some(anchor.index) {
            self.scroll.scroll_to_item(
                self.listing_lines().line(anchor.index),
                ScrollStrategy::Nearest,
            );
        }
    }

    pub(crate) fn set_gallery(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_thumbnail_size(
            enabled.then_some(self.layout.gallery_size),
            None,
            window,
            cx,
        );
    }

    pub(crate) fn remember_listing_position(&mut self, pointer: Option<Point<Pixels>>) {
        if self.view_anchor.is_none() {
            self.view_anchor = Some(self.zoom_anchor(pointer));
        }
    }

    pub(crate) fn set_thumbnail_size(
        &mut self,
        size: Option<GallerySize>,
        pointer: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        if self.gallery.then_some(self.layout.gallery_size) == size {
            return;
        }
        self.remember_listing_position(pointer);
        self.gallery = size.is_some();
        if let Some(size) = size {
            self.layout.gallery_size = size;
        }
        self.layout.gallery = self.gallery;
        self.save_layout(cx);
    }

    pub(crate) fn step_gallery(
        &mut self,
        step: isize,
        pointer: Option<Point<Pixels>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let size = next(self.gallery.then_some(self.layout.gallery_size), step);
        self.set_thumbnail_size(size, pointer, w, cx);
    }

    pub(crate) fn zoom_files(
        &mut self,
        event: &ScrollEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = event.modifiers;
        if !(m.control || m.platform)
            || m.alt
            || m.shift
            || self.preview_open()
            || self.edit.is_some()
            || self.renaming_many()
        {
            return false;
        }
        let step = self.zoom_wheel.push(event.delta, Instant::now());
        if step != 0 {
            self.step_gallery(step, Some(event.position), w, cx);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Anchor, GallerySize, Lines, ZoomWheel, next};
    use gpui::{ScrollDelta, point, px};
    use std::time::{Duration, Instant};

    #[test]
    fn bounded_steps_reach_details_and_reset_only_the_gallery() {
        let mut size = None;
        for expected in GallerySize::ALL {
            size = next(size, 1);
            assert_eq!(size, Some(expected));
        }
        assert_eq!(next(size, 1), size);
        assert_eq!(next(size, 0), Some(GallerySize::Medium));
        for expected in GallerySize::ALL.into_iter().rev() {
            assert_eq!(size, Some(expected));
            size = next(size, -1);
        }
        assert_eq!(size, None);
        assert_eq!(next(size, -1), None);
        assert_eq!(next(size, 0), None);
    }

    #[test]
    fn columns_fit_narrow_panes_and_shrink_with_larger_art() {
        let mut previous = usize::MAX;
        for size in GallerySize::ALL {
            assert_eq!(size.columns(86.), 1);
            assert!(size.columns(1180.) < previous);
            previous = size.columns(1180.);
        }
        assert_eq!(GallerySize::Medium.height(), 154.);
        assert_eq!(GallerySize::Medium.columns(930.), 6);
    }

    #[test]
    fn zoom_anchor_preserves_a_file_position_and_clamps_near_the_edges() {
        let anchor = Anchor {
            index: 51,
            y: 175.,
            fraction: 0.25,
        };
        let offset = anchor.offset(200, Lines::new(0, 3), 200., 500.);
        assert_eq!(offset + 17. * 200. + 50., 175.);
        assert_eq!(anchor.offset(4, Lines::new(0, 4), 200., 500.), 0.);
        assert_eq!(anchor.offset(52, Lines::new(0, 4), 100., 500.), -800.);
        assert_eq!(anchor.offset(0, Lines::new(0, 1), 200., 500.), 0.);
        let reflow = anchor.offset(200, Lines::new(203, 4), 200., 500.);
        assert_eq!(reflow + 13. * 200. + 50., 175.);
    }

    #[test]
    fn small_wheel_events_accumulate_without_leaking_into_a_new_gesture() {
        let mut wheel = ZoomWheel::default();
        let pixels = |d| ScrollDelta::Pixels(point(px(0.), px(d)));
        let t = Instant::now();
        assert_eq!(wheel.push(pixels(43.), t), 0);
        assert_eq!(wheel.push(pixels(29.), t), 1);
        assert_eq!(wheel.push(pixels(-60.), t), 0);
        assert_eq!(wheel.push(pixels(-20.), t + Duration::from_secs(1)), 0);
        assert_eq!(wheel.push(ScrollDelta::Lines(point(0., -3.)), t), -1);
    }
}
