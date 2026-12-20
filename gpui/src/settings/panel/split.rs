use super::*;
use std::path::PathBuf;

impl Explorer {
    fn choose_split_folders(&mut self, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Add to split view".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = picker.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(Some(paths))) => {
                    let mut skipped = 0;
                    this.change_destinations(cx, |folders| {
                        for path in paths {
                            if !folders.add(&path) {
                                skipped += 1;
                            }
                        }
                    });
                    if skipped != 0 {
                        let limit = crate::tabs::session::PER_PANE;
                        this.inform(
                            format!("Skipped {skipped} · Choose up to {limit} distinct folders"),
                            cx,
                        );
                    }
                }
                Ok(Err(e)) => this.inform(e.to_string(), cx),
                _ => {}
            });
        })
        .detach();
    }

    pub(super) fn split_settings(&self, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let folders = &self.layout.split_folders;
        let paths = folders.paths();
        let active = self
            .split
            .as_ref()
            .filter(|_| self.right_active)
            .map_or(self, |other| other.read(cx));
        let current = active
            .current_address()
            .map(PathBuf::from)
            .filter(|path| !paths.contains(path) && !active.query.searching());
        let add = strip()
            .flex_wrap()
            .py_2()
            .child(
                Button::new("pick-destinations")
                    .primary()
                    .compact()
                    .icon(gpui_component::Icon::default().path(Icon::FolderPlus.path()))
                    .label("Add folders…")
                    .disabled(folders.full())
                    .on_click(cx.listener(|this, _, _, cx| this.choose_split_folders(cx))),
            )
            .when_some(current, |s, current| {
                s.child(
                    Button::new("add-current-destination")
                        .compact()
                        .label("Add current folder")
                        .tooltip(current.display().to_string())
                        .disabled(folders.full())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.change_destinations(cx, |folders| {
                                folders.add(&current);
                            });
                        })),
                )
            });
        let mut content = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_size(ui(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Split view folders"),
            )
            .child(div().text_color(rgb(p.muted)).child(
                "Press F3 to keep your current folder on the left and open these folders as tabs on the right. The first available tab is selected."
            ))
            .child(add);
        if paths.is_empty() {
            return content.child(
                strip()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(p.line))
                    .p_3()
                    .gap_3()
                    .child(icon(Icon::Columns2, p.accent))
                    .child(div().flex_1().child(
                        "With no saved folders, Split opens a second copy of the current tab.",
                    )),
            );
        }
        for (index, path) in paths.iter().enumerate() {
            let name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned();
            let text = path.display().to_string();
            let mut item = strip()
                .py_2()
                .border_t_1()
                .border_color(rgba((p.line << 8) | 0x55))
                .child(FolderIcon::Automatic.resolve(&name).art(p, 26.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .flex_1()
                        .gap_1()
                        .child(
                            strip()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(name),
                                )
                                .when(index == 0, |row| {
                                    row.child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(ui(11.))
                                            .text_color(rgb(p.accent))
                                            .child("Opens first"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .id(("destination-path", index))
                                .truncate()
                                .text_size(ui(12.))
                                .text_color(rgb(p.muted))
                                .child(text.clone())
                                .tooltip(move |w, cx| {
                                    gpui_component::tooltip::Tooltip::new(text.clone()).build(w, cx)
                                }),
                        ),
                );
            for (id, label, glyph, offset, disabled) in [
                (
                    "destination-up",
                    "Move up",
                    Icon::ArrowUp,
                    Some(-1),
                    index == 0,
                ),
                (
                    "destination-down",
                    "Move down",
                    Icon::ArrowDown,
                    Some(1),
                    index + 1 == paths.len(),
                ),
                (
                    "destination-remove",
                    "Remove from split view",
                    Icon::X,
                    None,
                    false,
                ),
            ] {
                let key = path.clone();
                item = item.child(
                    Button::new((id, index))
                        .ghost()
                        .compact()
                        .icon(gpui_component::Icon::default().path(glyph.path()))
                        .tooltip(label)
                        .accessibility_label(label)
                        .disabled(disabled)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.change_destinations(cx, |folders| folders.edit(&key, offset));
                        })),
                );
            }
            content = content.child(item);
        }
        content.child(div().pt_2().text_size(ui(12.)).text_color(rgb(p.muted)).child(
            "Changes apply the next time you open Split. Between indexed folders, use Shift+F5 to copy or Shift+F6 to move the selection to the other pane."
        ))
    }
}
