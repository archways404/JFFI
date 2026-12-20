use super::*;
use image::{Frame, ImageBuffer, Rgba, imageops};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Actual,
    Left,
    Right,
}

impl Command {
    pub(super) fn key(key: &Keystroke) -> Option<Self> {
        let m = key.modifiers;
        if m.control || m.platform || m.alt || m.function {
            return None;
        }
        match key.key.as_str() {
            "1" if !m.shift => Some(Self::Actual),
            "r" if m.shift => Some(Self::Left),
            "r" => Some(Self::Right),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Rotation {
    // Relative to the currently displayed pixels. Opposite turns cancel
    // even if the worker has already started processing the first one.
    pending: u8,
    failed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Request {
    source: ImageId,
    turns: u8,
}

impl Rotation {
    fn turn(&mut self, clockwise: bool) {
        self.pending = (self.pending + if clockwise { 1 } else { 3 }) % 4;
        self.failed = false;
    }

    fn request(&self, picture: &Picture) -> Option<Request> {
        (self.pending != 0).then_some(Request {
            source: picture.id,
            turns: self.pending,
        })
    }

    fn install(
        &mut self,
        current: &mut Picture,
        request: Request,
        result: Result<Picture, String>,
    ) -> Option<Picture> {
        // A newly opened preview has a new image ID, even for the same path.
        if self.request(current) != Some(request) {
            return None;
        }
        self.pending = 0;
        self.failed = result.is_err();
        Some(std::mem::replace(current, result.ok()?))
    }
}

// GPUI's full-color sprites cannot be transformed. Borrow the already
// decoded BGRA pixels and allocate only the destination, preserving timing
// and alpha for animated images. No source path or encoded bytes are needed.
fn rotate(picture: &Picture, turns: u8) -> Result<Picture, String> {
    const ERROR: &str = "Couldn't rotate this image.";
    let size = picture.size(0);
    let (w, h) = (size.width.0 as u32, size.height.0 as u32);
    let limit = media::frame_limit(w, h).ok_or(ERROR)?;
    if !(1..=limit).contains(&picture.frame_count()) {
        return Err(ERROR.into());
    }
    let mut frames = Vec::with_capacity(picture.frame_count());
    for i in 0..picture.frame_count() {
        if picture.size(i) != size {
            return Err(ERROR.into());
        }
        let bytes = picture.as_bytes(i).ok_or(ERROR)?;
        let source = ImageBuffer::<Rgba<u8>, _>::from_raw(w, h, bytes).ok_or(ERROR)?;
        let buffer = match turns {
            1 => imageops::rotate90(&source),
            2 => imageops::rotate180(&source),
            3 => imageops::rotate270(&source),
            _ => return Err(ERROR.into()),
        };
        frames.push(Frame::from_parts(buffer, 0, 0, picture.delay(i)));
    }
    Ok(Arc::new(RenderImage::new(frames)))
}

impl Explorer {
    pub(super) fn image_command(&mut self, command: Command, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.preview.dialog else {
            return;
        };
        if !matches!(dialog.result, Some(Ok(Content::Image(_)))) {
            return;
        }
        self.smooth.reset("preview-body");
        match command {
            Command::Actual => dialog.zoom.toggle_actual(),
            Command::Left | Command::Right => {
                dialog.rotation.turn(command == Command::Right);
                self.start_rotation(cx);
            }
        }
        cx.notify();
    }

    fn start_rotation(&mut self, cx: &mut Context<Self>) {
        if self.preview.rotating {
            return;
        }
        let Some(dialog) = &self.preview.dialog else {
            return;
        };
        let Some(Ok(Content::Image(image))) = &dialog.result else {
            return;
        };
        let Some(request) = dialog.rotation.request(image) else {
            return;
        };
        self.preview.rotating = true;
        let image = image.clone();
        let task = cx
            .background_executor()
            .spawn_with_priority(Priority::Low, async move {
                decode(|| rotate(&image, request.turns))
            });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.preview.rotating = false;
                let Some(dialog) = &mut this.preview.dialog else {
                    return;
                };
                let Some(Ok(Content::Image(image))) = &mut dialog.result else {
                    return;
                };
                if let Some(old) = dialog.rotation.install(image, request, result) {
                    dialog.zoom.rotate(request.turns);
                    cx.drop_image(old, None);
                }
                // Only the latest outstanding orientation, if any, can run.
                this.start_rotation(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn image_controls(&self, dialog: &Dialog, cx: &mut Context<Self>) -> Div {
        let zoom = &dialog.zoom;
        let label = if dialog.rotation.pending != 0 {
            "Rotating…".into()
        } else {
            zoom.image_label()
        };
        // Wrap between control groups so a split pane never separates a pair.
        let group = || div().flex().flex_shrink_0().items_center().gap_1();
        let sizing = group()
            .child(
                tool("zoom-fit", Icon::Scan, "Fit image (0)")
                    .small()
                    .selected(zoom.is_fit())
                    .on_click(cx.listener(|this, _, _, cx| this.change_zoom(0, cx))),
            )
            .child(
                Button::new("zoom-actual")
                    .ghost()
                    .small()
                    .label("1:1")
                    .tooltip("Actual pixels (1) · Press again to fit")
                    .accessibility_label("Actual pixels (1), toggle to fit")
                    .selected(zoom.actual)
                    .toggled(zoom.actual)
                    .on_click(
                        cx.listener(|this, _, _, cx| this.image_command(Command::Actual, cx)),
                    ),
            );
        let rotation = group()
            .child(
                tool(
                    "rotate-left",
                    Icon::RotateCcw,
                    "Rotate preview left (Shift+R)",
                )
                .small()
                .on_click(cx.listener(|this, _, _, cx| this.image_command(Command::Left, cx))),
            )
            .child(
                tool("rotate-right", Icon::RotateCw, "Rotate preview right (R)")
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.image_command(Command::Right, cx))),
            );
        let controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap_2()
            .child(self.zoom_buttons(zoom, label, cx).gap_1())
            .child(sizing)
            .child(rotation);
        div()
            .flex_shrink_0()
            .pt_2()
            .child(controls)
            .when(dialog.rotation.failed, |row| {
                row.child(
                    div()
                        .id("preview-rotation-status")
                        .role(Role::Status)
                        .text_center()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("Couldn't rotate this image."),
                )
            })
    }
}

#[cfg(test)]
mod tests;
