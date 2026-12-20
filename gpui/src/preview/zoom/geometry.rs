use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ImageLayout {
    pub view: Size<Pixels>,
    pub native: Size<Pixels>,
    pixel: Pixels,
}

impl ImageLayout {
    pub(super) fn new(
        source: Size<DevicePixels>,
        view: Size<Pixels>,
        scale_factor: f32,
    ) -> Option<Self> {
        if !scale_factor.is_finite() || scale_factor <= 0. {
            return None;
        }
        let native = source.to_pixels(scale_factor);
        let layout = Self {
            view,
            native,
            pixel: px(1. / scale_factor),
        };
        [view.width, view.height, native.width, native.height]
            .into_iter()
            .all(|v| v > px(0.) && f32::from(v).is_finite())
            .then_some(layout)
            .filter(|layout| layout.actual_log().is_finite())
    }

    pub(super) fn actual_log(self) -> f32 {
        (self.native.width / self.view.width)
            .max(self.native.height / self.view.height)
            .log2()
    }

    pub(super) fn surface(self) -> Surface {
        Surface(self.native.width / self.native.height)
    }

    pub(super) fn subpixel_fit(self) -> bool {
        let fit = self.surface().rect(self.view, 1.).size;
        fit.width < self.pixel || fit.height < self.pixel
    }

    pub(super) fn rect(self, scale: f32, actual: bool) -> Bounds<Pixels> {
        if actual {
            // Avoid a log2/exp2 round trip when laying out individual pixels.
            centered(self.view, self.native)
        } else {
            // A thin panorama must not round to a zero-pixel sprite.
            let size = self.surface().rect(self.view, scale).size;
            centered(self.view, size.map(|v| v.max(self.pixel)))
        }
    }

    // Keep the same point at the center when the pane, DPI, or orientation
    // changes. Work in fractions of the picture, excluding letterboxing.
    pub(super) fn focus(self, rect: Bounds<Pixels>, offset: Point<Pixels>) -> Point<f32> {
        let at = self.view.center() - offset - rect.origin;
        point(at.x / rect.size.width, at.y / rect.size.height)
    }

    pub(super) fn offset(self, rect: Bounds<Pixels>, focus: Point<f32>) -> Point<Pixels> {
        let at = point(rect.size.width * focus.x, rect.size.height * focus.y);
        clamp_offset(self.view, rect.size, self.view.center() - rect.origin - at)
    }
}

fn centered(view: Size<Pixels>, size: Size<Pixels>) -> Bounds<Pixels> {
    Bounds {
        origin: (view.center() - size.center()).max(&Point::default()),
        size,
    }
}

fn clamp_offset(view: Size<Pixels>, size: Size<Pixels>, offset: Point<Pixels>) -> Point<Pixels> {
    // The scroll handle's limits still describe the previous layout.
    let min = Point::from(view - size.max(&view));
    offset.clamp(&min, &Point::default())
}

// Use the same centered, aspect-preserving rectangle for layout, zoom
// anchors and panning. A page at 100% fits in both dimensions.
#[derive(Clone, Copy)]
pub(super) struct Surface(pub f32);

impl Surface {
    pub(super) fn rect(self, view: Size<Pixels>, scale: f32) -> Bounds<Pixels> {
        let fitted = size(
            view.width.min(view.height * self.0),
            view.height.min(view.width / self.0),
        );
        centered(view, fitted.map(|length| length * scale))
    }

    pub(super) fn width_scale(self, view: Size<Pixels>) -> f32 {
        if view.height <= px(0.) || view.width <= px(0.) {
            return 1.;
        }
        ((view.width / view.height) / self.0).clamp(1., MAX_LOG_SCALE.exp2())
    }
}

#[derive(Clone, Copy)]
pub(super) struct Anchor {
    surface: Surface,
    view: Size<Pixels>,
    at: Point<Pixels>,
    source: Point<Pixels>,
}

impl Anchor {
    pub(super) fn new(
        surface: Surface,
        view: Size<Pixels>,
        at: Point<Pixels>,
        offset: Point<Pixels>,
        scale: f32,
    ) -> Self {
        let rect = surface.rect(view, scale);
        // Store the point in fitted content coordinates, independent of both
        // zoom and the unscaled margins. An axis can stay centered for several
        // steps before there is enough overflow to hold the pointer steady.
        let source = (at - offset - rect.origin) / scale;
        Self {
            surface,
            view,
            at,
            source,
        }
    }

    pub(super) fn matches(self, view: Size<Pixels>, at: Point<Pixels>) -> bool {
        self.view == view && self.at == at
    }

    pub(super) fn offset(self, scale: f32) -> Point<Pixels> {
        let rect = self.surface.rect(self.view, scale);
        let offset = self.at - rect.origin - self.source * scale;
        clamp_offset(self.view, rect.size, offset)
    }
}
