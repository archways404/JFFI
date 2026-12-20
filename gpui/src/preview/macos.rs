//! Embed a native Quick Look view for formats the GPUI readers cannot display.
use super::{Dialog, Explorer};
use gpui::{Bounds, Context, Div, Pixels, Window, div, prelude::*};
use objc2::{MainThreadMarker, MainThreadOnly, rc::Retained, runtime::ProtocolObject};
use objc2_app_kit::NSView;
use objc2_foundation::{NSPoint, NSRect, NSSize, NSURL};
use objc2_quick_look_ui::QLPreviewView;
use std::path::Path;

pub(super) use crate::window_frame::host;

pub(super) fn frame(bounds: Bounds<Pixels>, height: f64, flipped: bool) -> NSRect {
    let x = f64::from(f32::from(bounds.left()));
    let y = f64::from(f32::from(bounds.top()));
    let w = f64::from(f32::from(bounds.size.width));
    let h = f64::from(f32::from(bounds.size.height));
    NSRect::new(
        NSPoint::new(x, if flipped { y } else { height - y - h }),
        NSSize::new(w, h),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Layout {
    Paper,
    Flexible,
}

impl Layout {
    pub(super) fn for_extension(extension: &str) -> Option<Self> {
        match extension {
            "doc" | "docx" | "docm" | "dot" | "dotx" | "rtf" | "odt" | "pages" => Some(Self::Paper),
            "ppt" | "pptx" | "pptm" | "pps" | "ppsx" | "key" | "odp" | "xls" | "xlsx" | "xlsm"
            | "xlsb" | "numbers" | "ods" => Some(Self::Flexible),
            "heic" | "heif" | "heics" | "heifs" | "tif" | "tiff" | "avif" | "psd" | "ico"
            | "arw" | "cr2" | "cr3" | "dng" | "nef" | "orf" | "raf" | "rw2" => Some(Self::Flexible),
            _ => None,
        }
    }

    // Quick Look lays out word-processing files in points, with its own
    // vertical scroll view. Scale that viewport as a unit so the text doesn't
    // reflow whenever the window shrinks. Allow room for the page gutter.
    fn viewport(self, area: NSRect, wide: bool) -> (NSRect, NSSize) {
        if self == Self::Flexible || area.size.width <= 0. || area.size.height <= 0. {
            return (area, area.size);
        }
        let sheet = NSSize::new(595. + 25., 842.);
        let width_scale = area.size.width / sheet.width;
        let scale = if wide {
            width_scale
        } else {
            width_scale.min(area.size.height / sheet.height)
        };
        let logical = if wide {
            NSSize::new(sheet.width, area.size.height / scale)
        } else {
            sheet
        };
        let size = NSSize::new(logical.width * scale, logical.height * scale);
        let origin = NSPoint::new(
            area.origin.x + (area.size.width - size.width) / 2.,
            area.origin.y + (area.size.height - size.height) / 2.,
        );
        (NSRect::new(origin, size), logical)
    }
}

pub(super) struct Document {
    container: Retained<NSView>,
    preview: Retained<QLPreviewView>,
    layout: Layout,
}

impl Document {
    pub(super) fn new(window: &Window, path: &Path, layout: Layout) -> Result<Self, &'static str> {
        const ERROR: &str = "Quick Look couldn’t open this document.";
        let mtm = MainThreadMarker::new().ok_or(ERROR)?;
        let parent = host(window).ok_or(ERROR)?;
        let url = NSURL::from_file_path(path).ok_or(ERROR)?;
        let (rect, logical) = layout.viewport(parent.bounds(), false);
        let container = NSView::initWithFrame(NSView::alloc(mtm), rect);
        container.setAutoresizesSubviews(false);
        container.setBoundsSize(logical);
        container.setHidden(true);
        // SAFETY: NSURL conforms to QLPreviewItem. The preview retains it and
        // loads asynchronously. We explicitly close the view on every exit.
        unsafe {
            let preview =
                QLPreviewView::initWithFrame(QLPreviewView::alloc(mtm), container.bounds())
                    .ok_or(ERROR)?;
            preview.setShouldCloseWithWindow(false);
            container.addSubview(&preview);
            parent.addSubview(&container);
            preview.setPreviewItem(Some(ProtocolObject::from_ref(&*url)));
            Ok(Self {
                container,
                preview,
                layout,
            })
        }
    }

    fn place(&self, bounds: Bounds<Pixels>, window: &Window, wide: bool) {
        let Some(parent) = host(window) else { return };
        let area = frame(bounds, parent.bounds().size.height, parent.isFlipped());
        if area.size.width <= 0. || area.size.height <= 0. {
            self.container.setHidden(true);
            return;
        }
        let (rect, logical) = self.layout.viewport(area, wide);
        let previous = self.container.bounds().size;
        // AppKit round-trips the scaled bounds through a transform.
        if self.container.frame() != rect
            || (previous.width - logical.width).abs() > 0.01
            || (previous.height - logical.height).abs() > 0.01
        {
            self.container.setFrame(rect);
            self.container.setBoundsSize(logical);
            self.preview.setFrame(self.container.bounds());
        }
        if self.container.isHidden() {
            self.container.setHidden(false);
        }
    }
}

impl Drop for Document {
    fn drop(&mut self) {
        unsafe { self.preview.close() };
        self.container.removeFromSuperview();
    }
}

impl Explorer {
    pub(super) fn document_view(
        &self,
        dialog: &Dialog,
        layout: Layout,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .when(layout == Layout::Paper, |v| {
                v.gap_2().child(self.page_fit_controls(&dialog.zoom, cx))
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .on_children_prepainted(cx.processor(
                        |this, children: Vec<Bounds<Pixels>>, window, _| {
                            if let Some(bounds) = children.first()
                                && let Some(dialog) = &this.preview.dialog
                                && let Some(document) = &dialog.document
                            {
                                document.place(*bounds, window, dialog.zoom.fit_width);
                            }
                        },
                    ))
                    .child(div().size_full()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Layout, NSPoint, NSRect, NSSize, frame};
    use gpui::{Bounds, point, px, size};

    #[test]
    fn host_frames_match_both_appkit_coordinate_systems() {
        let bounds = Bounds::new(point(px(85.), px(20.)), size(px(500.), px(270.)));
        for (flipped, y) in [(true, 20.), (false, 310.)] {
            let rect = frame(bounds, 600., flipped);
            assert_eq!(rect.origin, NSPoint::new(85., y));
            assert_eq!(rect.size, NSSize::new(500., 270.));
        }
    }

    #[test]
    fn paper_scales_without_reflow_and_wide_content_keeps_the_whole_host() {
        for size in [NSSize::new(900., 540.), NSSize::new(295., 700.)] {
            let area = NSRect::new(NSPoint::new(40., 65.), size);
            let (page, logical) = Layout::Paper.viewport(area, false);
            assert!(page.size.width <= size.width && page.size.height <= size.height);
            assert_eq!(logical, NSSize::new(620., 842.));
            assert!((page.size.width / page.size.height - 620. / 842.).abs() < 0.0001);
            let (wide, viewport) = Layout::Paper.viewport(area, true);
            assert_eq!(wide, area);
            assert_eq!(viewport.width, logical.width);
            assert_eq!(Layout::Flexible.viewport(area, false), (area, size));
        }
    }
}
