use super::*;
use gpui_component::input::{Input, InputEvent, InputState};

mod detail;
mod scroll;

#[derive(Default)]
pub(super) struct Page {
    pub pending: Option<usize>,
    pub jump: Option<Entity<InputState>>,
    pub error: Option<String>,
    detail: detail::Detail,
    swipe: scroll::Swipe,
    pub from_bottom: bool,
}

impl Page {
    fn begin(&mut self, number: usize) {
        self.pending = Some(number);
        self.error = None;
        self.detail = Default::default();
    }

    // Keep the readable page and its controls on a render failure. Errors
    // opening the file itself still belong in the main preview body.
    pub fn finish(&mut self, result: Result<Content, String>) -> Option<Result<Content, String>> {
        match (self.pending.take(), result) {
            (Some(_), Err(error)) => {
                self.error = Some(error);
                None
            }
            (_, result) => Some(result),
        }
    }
}

fn destination(key: &str, page: usize, total: usize) -> Option<usize> {
    let target = match key {
        "pageup" => page.checked_sub(1)?,
        "pagedown" => page.checked_add(1)?,
        "home" => 0,
        "end" => total.checked_sub(1)?,
        _ => return None,
    };
    (target < total && target != page).then_some(target)
}

fn page_number(value: &str, total: usize) -> Option<usize> {
    let number = value.trim().parse::<usize>().ok()?.checked_sub(1)?;
    (number < total).then_some(number)
}

impl Explorer {
    pub(super) fn pdf_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(dialog) = &self.preview.dialog else {
            return;
        };
        let Some(Ok(Content::Pdf { page, total, .. })) = &dialog.result else {
            return;
        };
        if let Some(number) = destination(key, dialog.page.pending.unwrap_or(*page), *total) {
            self.preview_page(number, false, cx);
        }
    }

    fn preview_page(&mut self, number: usize, from_bottom: bool, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.preview.dialog else {
            return;
        };
        let Some(Ok(Content::Pdf {
            data, page, total, ..
        })) = &dialog.result
        else {
            return;
        };
        if number >= *total || number == dialog.page.pending.unwrap_or(*page) {
            return;
        }
        let data = data.clone();
        dialog.page.begin(number);
        dialog.page.from_bottom = from_bottom;
        if dialog.page.jump.take().is_some() {
            let focus = dialog.focus.clone();
            self.defer_preview_focus(focus, cx);
        }
        self.load_preview(Box::new(move || media::pdf(data, number)), cx);
        cx.notify();
    }

    pub(super) fn begin_page_jump(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.preview.dialog else {
            return;
        };
        let Some(Ok(Content::Pdf { page, total, .. })) = &dialog.result else {
            return;
        };
        if *total <= 1 || dialog.page.jump.is_some() {
            return;
        }
        let total = *total;
        let current = dialog.page.pending.unwrap_or(*page) + 1;
        let field = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(current.to_string())
                .validate(|value, _| value.len() <= 20 && value.bytes().all(|b| b.is_ascii_digit()))
        });
        cx.subscribe_in(&field, window, move |this, field, event, window, cx| {
            let Some(dialog) = &mut this.preview.dialog else {
                return;
            };
            if dialog.page.jump.as_ref() != Some(field) {
                return;
            }
            match event {
                InputEvent::PressEnter { .. } => {
                    let Some(number) = page_number(&field.read(cx).value(), total) else {
                        dialog.page.error = Some(format!("Enter a page from 1 to {total}."));
                        cx.notify();
                        return;
                    };
                    dialog.page.jump = None;
                    dialog.page.error = None;
                    dialog.focus.focus(window, cx);
                    this.preview_page(number, false, cx);
                }
                InputEvent::Blur => {
                    dialog.page.jump = None;
                    dialog.page.error = None;
                }
                _ => return,
            }
            cx.notify();
        })
        .detach();
        field.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        dialog.page.error = None;
        dialog.page.jump = Some(field);
        cx.notify();
    }

    pub(super) fn pdf_controls(
        &self,
        dialog: &Dialog,
        page: usize,
        total: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let current = dialog.page.pending.unwrap_or(page);
        // Keep the viewport steady while the requested page is rendering.
        let label = if dialog.page.pending.is_some() {
            format!("Loading {}…", current + 1)
        } else {
            format!("Page {} of {total}", page + 1)
        };
        let controls = div()
            .flex()
            .items_center()
            .justify_center()
            .flex_wrap()
            .gap_2()
            .when(total > 1, |row| {
                row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            tool("pdf-previous", Icon::ChevronLeft, "Previous page (Page Up)")
                                .small()
                                .disabled(current == 0)
                                .on_click(cx.listener(|this, _, _, cx| this.pdf_key("pageup", cx))),
                        )
                        .map(|s| match &dialog.page.jump {
                            Some(field) => s
                                .child(
                                    div().w(crate::ui(70.)).child(
                                        Input::new(field)
                                            .small()
                                            .aria_label("Page number, Enter to go"),
                                    ),
                                )
                                .child(format!("of {total}")),
                            None => s.child(
                                Button::new("pdf-page")
                                    .ghost()
                                    .small()
                                    .label(label)
                                    .tooltip("Go to page (Ctrl+G) · First / last (Home / End)")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.begin_page_jump(window, cx)
                                    })),
                            ),
                        })
                        .child(
                            tool("pdf-next", Icon::ChevronRight, "Next page (Page Down)")
                                .small()
                                .disabled(current + 1 >= total)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.pdf_key("pagedown", cx)),
                                ),
                        ),
                )
            })
            .child(self.pdf_zoom_controls(&dialog.zoom, cx));
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .items_center()
            .pt_2()
            .child(controls)
            .when_some(dialog.page.error.clone(), |s, message| {
                s.child(
                    div()
                        .id("pdf-status")
                        .role(Role::Status)
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(message),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Page, destination, page_number};

    #[test]
    fn a_bad_page_keeps_the_last_render_and_clears_the_pending_target() {
        let mut page = Page {
            pending: Some(4),
            ..Default::default()
        };
        assert!(page.finish(Err("Damaged page".into())).is_none());
        assert!(page.pending.is_none());
        assert_eq!(page.error.as_deref(), Some("Damaged page"));
        let mut initial = Page::default();
        assert!(matches!(
            initial.finish(Err("Read failed".into())),
            Some(Err(_))
        ));
        assert!(initial.error.is_none());
    }

    #[test]
    fn page_jump_uses_one_based_numbers_and_checks_bounds() {
        assert_eq!(page_number("1", 38), Some(0));
        assert_eq!(page_number(" 38 ", 38), Some(37));
        for invalid in ["", "0", "39", "-1", "3.5", "18446744073709551616"] {
            assert_eq!(page_number(invalid, 38), None);
        }
        assert_eq!(page_number("1", 0), None);
    }

    #[test]
    fn navigation_stops_at_each_end_and_allows_direct_jumps() {
        assert_eq!(destination("pageup", 0, 3), None);
        assert_eq!(destination("pagedown", 2, 3), None);
        assert_eq!(destination("pagedown", 0, 3), Some(1));
        assert_eq!(destination("pageup", 2, 3), Some(1));
        assert_eq!(destination("home", 2, 3), Some(0));
        assert_eq!(destination("end", 0, 3), Some(2));
        assert_eq!(destination("end", 0, 1), None);
        assert_eq!(destination("end", 0, 0), None);
        assert_eq!(destination("right", 0, 4), None);
    }
}
