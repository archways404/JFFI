mod geometry;

use super::*;
use geometry::{Anchor, ImageLayout, Surface};
use std::time::Instant;

const LEVELS: [f32; 8] = [1., 1.25, 1.5, 2., 3., 4., 6., 8.];
const MAX_LOG_SCALE: f32 = 3.; // log2(8)

#[derive(Default)]
pub(super) struct Zoom {
    // Equal wheel distances should give equal ratios, including on reversal.
    log_scale: f32,
    image: Option<ImageLayout>,
    page_view: Size<Pixels>,
    pub(super) fit_width: bool,
    // Keep 1:1 pinned across viewport and monitor changes, including when
    // the source happens to be exactly the fitted size on the old display.
    pub(super) actual: bool,
    pub(super) scroll: ScrollHandle,
    drag: Option<Point<Pixels>>,
    anchor: Option<Anchor>,
    motion: Option<Motion>,
}

struct Motion {
    target: f32,
    last: Instant,
}

fn wheel_delta(event: &ScrollEvent) -> Option<f32> {
    let m = event.modifiers;
    if !(m.control || m.platform) || m.shift || m.alt {
        return None;
    }
    // A Windows wheel detent can report several lines. Four detents double
    // the scale. Trackpads keep their fractional input without a threshold.
    Some(match event.delta {
        ScrollDelta::Lines(d) if d.y.is_finite() => d.y.clamp(-1., 1.) / 4.,
        ScrollDelta::Lines(_) => 0.,
        ScrollDelta::Pixels(d) => f32::from(d.y) / 280.,
    })
}

fn detail_click(event: &ClickEvent) -> bool {
    // GPUI counts rapid pairs as 2, 4, ... and can also send a click when
    // a drag ends over the element where it started.
    let count = event.click_count();
    count >= 2
        && count.is_multiple_of(2)
        && !event.modifiers().modified()
        && !matches!(event, ClickEvent::Mouse(e) if (e.up.position - e.down.position).magnitude() > 2.)
}

impl Dialog {
    fn surface(&self) -> Option<Surface> {
        match self.result.as_ref()? {
            Ok(Content::Image(_)) => self.zoom.image.map(ImageLayout::surface),
            Ok(Content::Pdf { ratio, .. }) => Some(Surface(*ratio)),
            _ => None,
        }
    }
}

impl Zoom {
    fn scale(&self) -> f32 {
        self.log_scale.exp2()
    }

    pub(super) fn is_fit(&self) -> bool {
        !self.actual && self.log_scale == 0.
    }

    pub(super) fn image_label(&self) -> String {
        if self.actual {
            "Actual pixels".into()
        } else if self.scale() < 0.01 {
            "<1% of fit".into()
        } else {
            format!("{:.0}% of fit", self.scale() * 100.)
        }
    }

    fn limits(&self) -> (f32, f32) {
        let native = self.image.map_or(0., ImageLayout::actual_log);
        (native.min(0.), native.max(MAX_LOG_SCALE))
    }

    pub(super) fn toggle_actual(&mut self) {
        let Some(image) = self.image else {
            return;
        };
        if self.actual {
            self.change(0, image.surface());
            return;
        }
        self.reflow(image, true, 0);
    }

    pub(super) fn rotate(&mut self, turns: u8) {
        let Some(mut image) = self.image else {
            self.reset_scroll();
            return;
        };
        if !turns.is_multiple_of(2) {
            std::mem::swap(&mut image.native.width, &mut image.native.height);
        }
        self.reflow(image, self.actual, turns);
    }

    fn reflow(&mut self, image: ImageLayout, actual: bool, turns: u8) {
        let mut focus = self.image.map_or(point(0.5, 0.5), |old| {
            old.focus(old.rect(self.scale(), self.actual), self.scroll.offset())
        });
        for _ in 0..turns {
            focus = point(1. - focus.y, focus.x);
        }
        self.cancel_gesture();
        self.drag = None;
        self.image = Some(image);
        self.actual = actual;
        let (min, max) = self.limits();
        self.log_scale = if actual {
            image.actual_log()
        } else {
            self.log_scale.clamp(min, max)
        };
        let rect = image.rect(self.scale(), actual);
        self.scroll.set_offset(image.offset(rect, focus));
    }

    // Only the viewport determines the displayed page. Higher quality
    // rasters and pages with different physical sizes keep the same fit.
    pub(super) fn measure_page(&mut self, aspect: f32) -> bool {
        let view = self.scroll.bounds().size;
        let old = self.page_view;
        self.page_view = view;
        if self.fit_width {
            let next = Surface(aspect).width_scale(view).log2();
            if next != self.log_scale {
                self.log_scale = next;
                return true;
            }
        }
        old != view
    }

    pub(super) fn page_changed(&mut self, aspect: f32, from_bottom: bool) {
        self.measure_page(aspect);
        if from_bottom {
            let rect = Surface(aspect).rect(self.page_view, self.scale());
            let y = (self.page_view.height - rect.size.height).min(px(0.));
            self.scroll.set_offset(point(px(0.), y));
        }
    }

    pub(super) fn settled_zoom(&self) -> Option<f32> {
        (self.log_scale > 0. && self.motion.is_none()).then(|| self.scale())
    }

    pub(super) fn cancel_gesture(&mut self) {
        self.anchor = None;
        self.motion = None;
    }

    pub(super) fn reset_scroll(&mut self) {
        self.cancel_gesture();
        self.scroll.set_offset(Point::default());
        self.drag = None;
    }

    fn anchor_at(&self, surface: Surface, view: Bounds<Pixels>, position: Point<Pixels>) -> Anchor {
        let at = position - view.origin;
        self.anchor
            .filter(|a| a.matches(view.size, at))
            .unwrap_or_else(|| {
                Anchor::new(surface, view.size, at, self.scroll.offset(), self.scale())
            })
    }

    fn apply(&mut self, log_scale: f32, anchor: Anchor) {
        self.actual = false;
        self.fit_width = false;
        self.log_scale = log_scale;
        self.scroll.set_offset(anchor.offset(self.scale()));
        self.drag = None;
        self.anchor = (log_scale != 0. || self.motion.is_some()).then_some(anchor);
    }

    fn change(&mut self, step: isize, surface: Surface) {
        self.cancel_gesture();
        // Compare in log space. Rounding a preset through exp2 can otherwise
        // make the next +/- select the very same preset.
        let (min, max) = self.limits();
        let mut levels = LEVELS.into_iter().map(f32::log2);
        let next = match step {
            // Outside the ordinary presets, double/halve toward the next
            // power of two instead of jumping from a tiny source to fit.
            1 if self.log_scale < 0. || self.log_scale >= MAX_LOG_SCALE => {
                self.log_scale.floor() + 1.
            }
            -1 if self.log_scale <= 0. || self.log_scale > MAX_LOG_SCALE => {
                self.log_scale.ceil() - 1.
            }
            1 => levels.find(|&s| s > self.log_scale).unwrap_or(max),
            -1 => levels.rfind(|&s| s < self.log_scale).unwrap_or(min),
            _ => 0.,
        }
        .clamp(min, max);
        if step != 0 && next == self.log_scale {
            return;
        }
        let view = self.scroll.bounds();
        self.apply(next, self.anchor_at(surface, view, view.center()));
    }

    fn toggle_detail(&mut self, surface: Surface, view: Bounds<Pixels>, position: Point<Pixels>) {
        let at = position - view.origin - self.scroll.offset();
        let rect = self.image.map_or_else(
            || surface.rect(view.size, self.scale()),
            |image| image.rect(self.scale(), self.actual),
        );
        if !rect.contains(&at) {
            return;
        }
        self.cancel_gesture();
        let next = if self.is_fit() { 1. } else { 0. };
        self.apply(next, self.anchor_at(surface, view, position));
    }

    // Only the first notch starts a frame loop. Keep equal and opposite
    // notches reversible, but discard a backlog that would keep moving in
    // the wrong direction after the wheel reverses.
    fn zoom_by(&mut self, delta: f32, anchor: Anchor, immediate: bool, now: Instant) -> bool {
        let requested = self
            .motion
            .as_ref()
            .filter(|_| !immediate)
            .map(|m| m.target + delta)
            .filter(|&next| (next - self.log_scale) * delta >= 0.)
            .unwrap_or(self.log_scale + delta);
        // A pinch followed by its inverse can miss fit by a few float bits.
        // Snap only numerical noise so fit and the pan cursor agree.
        let tolerance = 4. * f32::EPSILON;
        let (min, max) = self.limits();
        let target = if requested.abs() <= tolerance {
            0.
        } else if requested <= min + tolerance {
            min
        } else if requested >= max - tolerance {
            max
        } else {
            requested
        };
        if target == self.log_scale {
            self.motion = None;
            return false;
        }
        if immediate {
            self.motion = None;
            self.apply(target, anchor);
            return false;
        }
        self.anchor = Some(anchor);
        if let Some(motion) = &mut self.motion {
            motion.target = target;
            false
        } else {
            self.motion = Some(Motion { target, last: now });
            true
        }
    }

    fn advance(&mut self, now: Instant, reduced: bool) -> bool {
        let (Some(motion), Some(anchor)) = (&mut self.motion, self.anchor) else {
            return false;
        };
        let elapsed = now.duration_since(motion.last).as_secs_f32();
        motion.last = now;
        let remaining = (self.log_scale - motion.target) * (-elapsed / 0.035).exp();
        let done = reduced || remaining.abs() < 0.0001;
        let next = if done {
            motion.target
        } else {
            motion.target + remaining
        };
        if done {
            self.motion = None;
        }
        self.apply(next, anchor);
        !done
    }
}

impl Explorer {
    fn zoom_frame(last: Instant, window: &mut Window, cx: &mut Context<Self>) {
        cx.on_next_frame(window, move |this, window, cx| {
            let Some(dialog) = &mut this.preview.dialog else {
                return;
            };
            // Navigation or a new gesture can supersede an already queued frame.
            if dialog.zoom.motion.as_ref().is_none_or(|m| m.last != last) {
                return;
            }
            let now = Instant::now();
            if dialog
                .zoom
                .advance(now, this.settings.reduce_motion || cx.reduce_motion())
            {
                Self::zoom_frame(now, window, cx);
            }
            cx.notify();
        });
    }

    fn pointer_zoom(
        &mut self,
        position: Point<Pixels>,
        delta: f32,
        precise: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        if !delta.is_finite() || delta == 0. {
            return;
        }
        let Some(dialog) = &mut self.preview.dialog else {
            return;
        };
        let Some(surface) = dialog.surface() else {
            return;
        };
        self.smooth.reset("preview-body");
        let zoom = &mut dialog.zoom;
        let anchor = zoom.anchor_at(surface, zoom.scroll.bounds(), position);
        let immediate = precise || self.settings.reduce_motion || cx.reduce_motion();
        let now = Instant::now();
        if zoom.zoom_by(delta, anchor, immediate, now) {
            Self::zoom_frame(now, window, cx);
        }
        cx.notify();
    }

    // Handle modified input on the content before the viewport's built-in
    // wheel listener can also pan. Ordinary scrolling still bubbles to it.
    fn zoom_gestures<E: InteractiveElement>(content: E, cx: &Context<Self>) -> E {
        content
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                if let Some(delta) = wheel_delta(event) {
                    this.pointer_zoom(event.position, delta, event.delta.precise(), window, cx);
                } else if let Some(dialog) = &mut this.preview.dialog {
                    dialog.zoom.cancel_gesture();
                }
            }))
            .on_pinch(cx.listener(|this, event: &PinchEvent, window, cx| {
                this.pointer_zoom(event.position, (1. + event.delta).log2(), true, window, cx);
            }))
    }

    fn photo_click(&mut self, event: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !detail_click(event) {
            return;
        }
        let Some(dialog) = &mut self.preview.dialog else {
            return;
        };
        let Some(surface) = dialog.surface() else {
            return;
        };
        let zoom = &mut dialog.zoom;
        zoom.toggle_detail(surface, zoom.scroll.bounds(), event.position());
        cx.notify();
    }

    pub(super) fn change_zoom(&mut self, step: isize, cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.preview.dialog {
            let Some(surface) = dialog.surface() else {
                return;
            };
            self.smooth.reset("preview-body");
            dialog.zoom.change(step, surface);
            cx.notify();
        }
    }

    pub(super) fn zoom_buttons(&self, zoom: &Zoom, label: String, cx: &mut Context<Self>) -> Div {
        let (min, max) = zoom.limits();
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .gap_2()
            .child(
                tool("zoom-out", Icon::Minus, "Zoom out (-)")
                    .small()
                    .disabled(zoom.log_scale <= min)
                    .on_click(cx.listener(|this, _, _, cx| this.change_zoom(-1, cx))),
            )
            .child(
                div()
                    .id("zoom-level")
                    .role(Role::Status)
                    .aria_label(label.clone())
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .when(zoom.image.is_some(), |s| {
                        s.w(crate::ui(78.)).text_center().truncate()
                    })
                    .child(label),
            )
            .child(
                tool("zoom-in", Icon::Plus, "Zoom in (+)")
                    .small()
                    .disabled(zoom.log_scale >= max)
                    .on_click(cx.listener(|this, _, _, cx| this.change_zoom(1, cx))),
            )
    }

    pub(super) fn pdf_zoom_controls(&self, zoom: &Zoom, cx: &mut Context<Self>) -> Div {
        self.zoom_buttons(zoom, format!("{:.0}%", zoom.scale() * 100.), cx)
            .child(self.page_fit_controls(zoom, cx))
    }

    pub(super) fn fit_page(&mut self, wide: bool, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.preview.dialog else {
            return;
        };
        self.smooth.reset("preview-body");
        let surface = dialog.surface();
        let zoom = &mut dialog.zoom;
        zoom.reset_scroll();
        zoom.fit_width = wide;
        zoom.log_scale = surface
            .filter(|_| wide)
            .map_or(0., |s| s.width_scale(zoom.scroll.bounds().size).log2());
        cx.notify();
    }

    pub(super) fn page_fit_controls(&self, zoom: &Zoom, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .child(
                Button::new("zoom-fit")
                    .ghost()
                    .small()
                    .label("Fit page")
                    .selected(zoom.is_fit() && !zoom.fit_width)
                    .tooltip("Show the entire page (0)")
                    .on_click(cx.listener(|this, _, _, cx| this.fit_page(false, cx))),
            )
            .child(
                Button::new("zoom-width")
                    .ghost()
                    .small()
                    .label("Fit width")
                    .selected(zoom.fit_width)
                    .tooltip("Fill the available width")
                    .on_click(cx.listener(|this, _, _, cx| this.fit_page(true, cx))),
            )
    }

    fn measure_image(
        &mut self,
        _: Vec<Bounds<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = &mut self.preview.dialog else {
            return;
        };
        let Some(Ok(Content::Image(picture))) = &dialog.result else {
            return;
        };
        let zoom = &mut dialog.zoom;
        let view = zoom.scroll.bounds().size;
        if let Some(layout) = ImageLayout::new(picture.size(0), view, window.scale_factor())
            && zoom.image != Some(layout)
        {
            zoom.reflow(layout, zoom.actual, 0);
            // Prepaint is already drawing the old layout. Ask for exactly
            // one fresh frame once the new viewport or DPI is known.
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
    }

    pub(super) fn image_view(
        &self,
        zoom: &Zoom,
        picture: Picture,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let viewport = div()
            .on_children_prepainted(cx.processor(Self::measure_image))
            .id("image-viewport")
            .size_full()
            .overflow_scroll()
            .track_scroll(&zoom.scroll)
            .on_click(cx.listener(Self::photo_click));
        // A fitted image can fill the viewport on the very first frame.
        // For other scales the image and the scroll canvas have distinct
        // sizes: a tiny 1:1 image must stay centered without expanding.
        let mut canvas = div().relative().flex_shrink_0().size_full();
        let mut image = img(picture);
        if let Some(layout) = zoom
            .image
            .filter(|layout| !zoom.is_fit() || layout.subpixel_fit())
        {
            let display = layout.rect(zoom.scale(), zoom.actual).size;
            let extent = display.max(&layout.view);
            canvas = canvas
                .flex()
                .items_center()
                .justify_center()
                .w(extent.width)
                .h(extent.height);
            image = image
                .flex_none()
                .w(display.width)
                .h(display.height)
                .object_fit(ObjectFit::Fill);
        } else {
            image = image
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(ObjectFit::Contain);
        }
        // GPUI only schedules animated image frames for stateful images.
        let image = if self.settings.reduce_motion || cx.reduce_motion() {
            image.into_any_element()
        } else {
            image.id("preview-image").into_any_element()
        };
        self.pan_view(viewport, zoom, cx)
            .child(Self::zoom_gestures(canvas.child(image), cx))
    }

    pub(super) fn pdf_view(
        &self,
        zoom: &Zoom,
        picture: Picture,
        aspect: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let viewport = div()
            .id("pdf-viewport")
            .size_full()
            .overflow_hidden()
            .track_scroll(&zoom.scroll)
            .on_scroll(cx.listener(Self::pdf_scroll));
        // At fit, Contain also works on the very first frame before the
        // viewport has been measured. Extra room is outside the scroll range.
        let view = zoom.page_view;
        let mut canvas = div()
            .size_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .on_children_prepainted(cx.processor(Self::measure_pdf));
        let mut page = img(picture).flex_none().object_fit(ObjectFit::Contain);
        if view.width > px(0.) && view.height > px(0.) && !zoom.is_fit() {
            let display = Surface(aspect).rect(view, zoom.scale()).size;
            let extent = display.max(&view);
            canvas = canvas.w(extent.width).h(extent.height);
            page = page.w(display.width).h(display.height);
        } else {
            page = page.size_full();
        }
        self.pan_view(viewport, zoom, cx)
            .child(Self::zoom_gestures(canvas.child(page), cx))
    }

    fn pan_view(
        &self,
        viewport: Stateful<Div>,
        zoom: &Zoom,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        viewport.when(zoom.log_scale > 0., |view| {
            view.cursor(if zoom.drag.is_some() {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.smooth.reset("preview-body");
                    if let Some(dialog) = &mut this.preview.dialog {
                        dialog.zoom.cancel_gesture();
                        dialog.zoom.drag = Some(event.position);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if let Some(dialog) = &mut this.preview.dialog {
                    let zoom = &mut dialog.zoom;
                    if let Some(last) = zoom.drag.take() {
                        if event.pressed_button == Some(MouseButton::Left) {
                            zoom.scroll
                                .set_offset(zoom.scroll.offset() + (event.position - last));
                            zoom.drag = Some(event.position);
                        }
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::end_pan))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::end_pan))
        })
    }

    fn end_pan(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.preview.dialog
            && dialog.zoom.drag.take().is_some()
        {
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests;
