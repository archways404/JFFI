use super::*;
use std::time::Duration;

const SETTLE: Duration = Duration::from_millis(160);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Request {
    // A new raster gets a unique ID, even on reopening the same file/page.
    original: ImageId,
    page: usize,
    zoom: f32,
    width: u32,
}

#[derive(Default)]
pub(super) struct Detail {
    target: Option<Request>,
    delay: Option<Task<()>>,
}

impl Page {
    fn measure(
        &mut self,
        content: &Content,
        zoom: Option<f32>,
        pixels: f32,
        busy: bool,
    ) -> Option<Request> {
        let target = match (content, zoom) {
            (
                Content::Pdf {
                    image, ratio, page, ..
                },
                Some(zoom),
            ) if self.pending.is_none() => {
                media::detail_width(pixels, *ratio, image.size(0).width.0).map(|width| Request {
                    original: image.id,
                    page: *page,
                    zoom,
                    width,
                })
            }
            _ => None,
        };
        // Keep the last attempt on failure so a repaint doesn't retry it.
        if self.detail.target == target {
            return None;
        }
        self.detail.delay = None;
        // A running decode will request a fresh measurement on completion.
        // Never queue another document or permit a superseded result to land.
        self.detail.target = target.filter(|_| !busy);
        self.detail.target
    }

    fn current(&self, request: Request, content: &Content, zoom: Option<f32>) -> bool {
        self.pending.is_none()
            && self.detail.target == Some(request)
            && zoom == Some(request.zoom)
            && matches!(content, Content::Pdf { image, page, .. }
                if image.id == request.original && *page == request.page)
    }

    fn install(
        &self,
        request: Request,
        content: &mut Content,
        zoom: Option<f32>,
        result: Result<Content, String>,
    ) -> Option<Picture> {
        if !self.current(request, content, zoom) {
            return None;
        }
        let Content::Pdf { image, .. } = content else {
            return None;
        };
        let Ok(Content::Pdf {
            image: next, page, ..
        }) = result
        else {
            return None;
        };
        let old_size = image.size(0);
        let new_size = next.size(0);
        if page != request.page
            || new_size.width <= old_size.width
            || new_size.height < old_size.height
        {
            return None;
        }
        Some(std::mem::replace(image, next))
    }
}

impl Explorer {
    pub(in crate::preview) fn measure_pdf(
        &mut self,
        children: Vec<Bounds<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = &mut self.preview.dialog else {
            return;
        };
        let (Some(bounds), Some(Ok(content))) = (children.first(), &dialog.result) else {
            return;
        };
        if let Content::Pdf { ratio, .. } = content
            && dialog.zoom.measure_page(*ratio)
        {
            cx.on_next_frame(window, |_, _, cx| cx.notify());
            return;
        }
        // The child's laid-out width already includes zoom. Get physical
        // pixel demand here so resizing and changing displays work too.
        let Some(request) = dialog.page.measure(
            content,
            dialog.zoom.settled_zoom(),
            f32::from(bounds.size.width) * window.scale_factor(),
            self.preview.refining_pdf,
        ) else {
            return;
        };
        dialog.page.detail.delay = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = this.update(cx, |this, cx| this.refine_pdf(request, cx));
        }));
    }

    fn refine_pdf(&mut self, request: Request, cx: &mut Context<Self>) {
        let Some(dialog) = &self.preview.dialog else {
            return;
        };
        let Some(Ok(content @ Content::Pdf { data, .. })) = &dialog.result else {
            return;
        };
        if self.preview.refining_pdf
            || !dialog
                .page
                .current(request, content, dialog.zoom.settled_zoom())
        {
            return;
        }
        self.preview.refining_pdf = true;
        let data = data.clone();
        let task = cx
            .background_executor()
            .spawn_with_priority(Priority::Low, async move {
                decode(|| media::pdf_detail(data, request.page, request.width))
            });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.preview.refining_pdf = false;
                let Some(dialog) = &mut this.preview.dialog else {
                    return;
                };
                if let Some(Ok(content)) = &mut dialog.result
                    && let Some(old) =
                        dialog
                            .page
                            .install(request, content, dialog.zoom.settled_zoom(), result)
                {
                    cx.drop_image(old, None);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests;
