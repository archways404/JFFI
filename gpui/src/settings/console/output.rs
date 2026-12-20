use super::*;
use crate::view::tool;
use gpui_component::{Sizable, scroll::Scrollbar};
use gpui_kit_assets::IconName as Icon;
use std::{
    cell::{OnceCell, RefCell},
    ops::Range,
    rc::Rc,
};
use unicode_width::UnicodeWidthChar;

type Lines = Rc<[SharedString]>;

struct Rows {
    input: Lines,
    filter: SharedString,
    columns: usize,
    lines: Lines,
    syntax: Vec<OnceCell<syntax::Syntax>>,
    parts: Vec<(usize, Range<usize>)>,
    widest: Option<usize>,
}

fn wrap_line(text: &str, columns: usize, mut emit: impl FnMut(Range<usize>)) {
    if columns == 0 || text.len() <= columns {
        return emit(0..text.len());
    }
    let mut start = 0;
    while start < text.len() {
        let mut used = 0;
        let mut end = text.len();
        let mut word = None;
        for (i, c) in text[start..].char_indices() {
            used += c.width().unwrap_or(1);
            if used > columns && i > 0 {
                end = start + word.unwrap_or(i);
                break;
            }
            if used >= columns / 2 && matches!(c, ' ' | ',' | '/' | '\\') {
                word = Some(i + c.len_utf8());
            }
        }
        emit(start..end);
        start = end;
    }
}

#[derive(Default)]
pub(super) struct OutputView {
    cached: OnceCell<Lines>,
    rows: RefCell<Option<Rc<Rows>>>,
    paused: bool,
    scroll: UniformListScrollHandle,
}

impl OutputView {
    pub(super) fn invalidate(&mut self) {
        if !self.paused {
            self.cached.take();
        }
    }

    pub(super) fn paused(&self) -> bool {
        self.paused
    }

    fn rows(&self, input: Lines, filter: SharedString, columns: usize) -> Rc<Rows> {
        if let Some(old) = &*self.rows.borrow()
            && Rc::ptr_eq(&input, &old.input)
            && old.filter == filter
            && old.columns == columns
        {
            return old.clone();
        }
        let lines = filtered(&input, &filter);
        let mut parts = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            wrap_line(line, columns, |range| parts.push((i, range)));
        }
        let widest = parts
            .iter()
            .enumerate()
            .max_by_key(|(_, (_, range))| range.len())
            .map(|(i, _)| i);
        let syntax = (0..lines.len()).map(|_| OnceCell::new()).collect();
        let rows = Rc::new(Rows {
            input,
            filter,
            columns,
            lines,
            syntax,
            parts,
            widest,
        });
        self.rows.replace(Some(rows.clone()));
        rows
    }

    fn snapshot(&self, source: Source, read: impl FnOnce() -> Lines) -> Lines {
        // State includes live preferences and counts. Event sources invalidate
        // their snapshots only on new data, not on every explorer frame.
        if source == Source::State && !self.paused {
            return read();
        }
        self.cached.get_or_init(read).clone()
    }
}

fn filtered(lines: &Lines, filter: &str) -> Lines {
    let filter = filter.trim().to_lowercase();
    if filter.is_empty() {
        return lines.clone();
    }
    lines
        .iter()
        .filter(|line| line.to_lowercase().contains(&filter))
        .cloned()
        .collect()
}

fn plain_text(lines: &[SharedString]) -> String {
    lines
        .iter()
        .map(|line| line.as_ref())
        .collect::<Vec<&str>>()
        .join("\n")
}

impl Explorer {
    pub(in crate::settings) fn reset_console_scroll(&mut self) {
        self.settings.session.console.output.scroll = UniformListScrollHandle::new();
    }

    pub(crate) fn console_filter_focused(&self, w: &Window, cx: &App) -> bool {
        let c = &self.settings.session.console;
        c.open
            && c.source != Source::Performance
            && c.filter
                .as_ref()
                .is_some_and(|field| field.focus_handle(cx).is_focused(w))
    }

    fn read_console_lines(&self) -> Lines {
        let c = &self.settings.session.console;
        let mut lines: Vec<SharedString> = Vec::new();
        if matches!(c.source, Source::Terminal | Source::Engine)
            && let Ok(log) = LOG.lock()
        {
            let mut remaining = TAIL;
            for entry in log.iter().rev() {
                let Some(next) = remaining.checked_sub(entry.len()) else {
                    break;
                };
                remaining = next;
                lines.extend(entry.lines().map(|s| SharedString::from(s.to_owned())));
            }
        }
        if c.source == Source::Terminal {
            lines.extend(
                c.events
                    .iter()
                    .flat_map(|event| event.lines())
                    .map(|s| SharedString::from(s.to_owned())),
            );
            lines.extend(
                c.sync
                    .lines()
                    .rev()
                    .take(100)
                    .map(|s| format!("sync  {s}").into()),
            );
        }
        if matches!(c.source, Source::Errors | Source::Terminal) {
            lines.extend(
                c.errors
                    .iter()
                    .flat_map(|error| error.lines())
                    .map(|s| SharedString::from(s.to_owned())),
            );
        }
        if c.source == Source::Sync {
            lines.extend(
                c.sync
                    .lines()
                    .rev()
                    .take(500)
                    .map(|s| SharedString::from(s.to_owned())),
            );
        }
        if c.source == Source::State {
            let state = serde_json::json!({
                "browsing":self.query.browsing(), "gallery":self.gallery, "tabs":self.tabs.count(),
                "root":self.query.root, "depth":self.query.trail.len(), "searching":self.query.searching(),
                "offset":self.query.offset,"rows":self.rows.len(),"locations":self.roots.len(),
                "loading":self.loading,"operation":self.operation,"sync":self.sync,"selected":self.selected,
                "frameLimit":self.settings.frame_limit(), "preferences":self.settings,
            });
            lines.extend(
                format!("{state:#}")
                    .lines()
                    .map(|s| SharedString::from(s.to_owned())),
            );
        }
        lines.into()
    }

    fn toggle_output_pause(&mut self, w: &Window, cx: &mut Context<Self>) {
        let paused = self.settings.session.console.output.paused;
        let snapshot = (!paused).then(|| self.read_console_lines());
        let output = &mut self.settings.session.console.output;
        output.paused = !paused;
        output.cached = snapshot.map(OnceCell::from).unwrap_or_default();
        if paused {
            self.reset_console_scroll();
        }
        self.poll_console(w, cx);
        cx.notify();
    }

    pub(super) fn console_output(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let c = &self.settings.session.console;
        let view = &c.output;
        let all = view.snapshot(c.source, || self.read_console_lines());
        let filter = c
            .filter
            .as_ref()
            .map(|field| field.read(cx).value())
            .unwrap_or_default();
        let wrap = c.wrap.unwrap_or(width < 650.);
        // Reserve the gutter, side grip and scrollbar, then estimate cells
        // for the 12-point monospace font. Horizontal scrolling remains
        // available for unusually wide glyphs and custom system fonts.
        let columns = if wrap {
            ((width - 86.) / 7.6).max(16.) as usize
        } else {
            0
        };
        let rows = view.rows(all.clone(), filter, columns);
        let visible = &rows.lines;
        let empty = visible.is_empty();
        let paused = view.paused;
        let copy = visible.clone();
        let mut controls = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .when_some(c.filter.as_ref(), |s, field| {
                s.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .max_w(ui(430.))
                        .child(Input::new(field).small().cleanable(true)),
                )
            })
            .when(width >= 480., |s| {
                s.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(p.muted))
                        .child(if paused {
                            format!("Paused · {} lines", visible.len())
                        } else {
                            format!("{} lines", visible.len())
                        }),
                )
            })
            .child(
                tool("wrap-output", Icon::TextWrap, "Wrap long lines")
                    .small()
                    .selected(wrap)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.session.console.wrap = Some(!wrap);
                        this.reset_console_scroll();
                        cx.notify();
                    })),
            )
            .child(
                tool(
                    "pause-output",
                    if paused { Icon::Play } else { Icon::Pause },
                    if paused {
                        "Resume live output"
                    } else {
                        "Pause output for reading"
                    },
                )
                .small()
                .selected(paused)
                .on_click(cx.listener(|this, _, w, cx| this.toggle_output_pause(w, cx))),
            )
            .child(
                tool(
                    "copy-console",
                    Icon::Copy,
                    "Copy visible output including any file paths",
                )
                .small()
                .disabled(empty)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(plain_text(&copy)));
                    this.inform("Console output copied", cx);
                })),
            );
        if matches!(c.source, Source::Terminal | Source::Engine) {
            controls = controls.child(self.check_button("console-check", cx).small());
        }
        if c.source == Source::Errors {
            controls = controls.child(
                tool("clear-errors", Icon::Trash, "Clear error history")
                    .small()
                    .disabled(c.errors.is_empty())
                    .on_click(cx.listener(|this, _, w, cx| {
                        let console = &mut this.settings.session.console;
                        console.errors.clear();
                        console.output = Default::default();
                        this.poll_console(w, cx);
                        cx.notify();
                    })),
            );
        }
        let mut content = div()
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .flex_1()
            .child(controls);
        if matches!(c.source, Source::Terminal | Source::Engine)
            && let Some(message) = &self.settings.session.result
        {
            content = content.child(div().px_3().text_color(rgb(p.muted)).child(message.clone()));
        }
        if empty {
            let message = if !all.is_empty() {
                "No lines match this filter."
            } else {
                match c.source {
                    Source::Errors => "No errors in this window.",
                    Source::Sync => "No background sync messages yet.",
                    Source::Engine | Source::Terminal => {
                        "Open a folder or run an engine check to see activity."
                    }
                    _ => "No output yet.",
                }
            };
            return content.child(div().p_3().text_color(rgb(p.muted)).child(message));
        }
        let widest = rows.widest;
        let list = uniform_list("console-lines", rows.parts.len(), move |range, _, _| {
            range
                .map(|index| {
                    let (i, part) = &rows.parts[index];
                    let line = &rows.lines[*i];
                    let syntax = rows.syntax[*i].get_or_init(|| syntax::Syntax::parse(line));
                    div()
                        .flex()
                        .items_center()
                        .h(ui(20.))
                        .gap_2()
                        .pr_3()
                        .whitespace_nowrap()
                        .hover(move |el| el.bg(rgb(p.hover)))
                        .child(
                            div()
                                .w(ui(46.))
                                .flex_shrink_0()
                                .text_right()
                                .text_color(rgb(p.muted))
                                .border_r_1()
                                .border_color(rgba((p.line << 8) | 0x80))
                                .pr_2()
                                .when(part.start == 0, |s| s.child((i + 1).to_string())),
                        )
                        .child(syntax.highlight(line, part.clone(), p))
                })
                .collect::<Vec<_>>()
        })
        .size_full()
        .font_family(Theme::global(cx).mono_font_family.clone())
        .text_size(ui(12.))
        .line_height(ui(20.))
        .with_width_from_item(widest)
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .track_scroll(&view.scroll);
        content.child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_hidden()
                .child(list)
                .child(Scrollbar::new(&view.scroll).viewport_from_layout()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Lines, OutputView, Source, filtered, plain_text, wrap_line};

    #[test]
    fn wrapping_is_lossless_for_long_records_empty_lines_and_wide_paths() {
        use unicode_width::UnicodeWidthStr;
        for text in [
            "",
            "hello",
            "路径/ダウンロード/下载/🔍",
            r#"{"name": "Log output from the engine", "total": 42}"#,
        ] {
            let mut rows = Vec::new();
            wrap_line(text, 9, |range| rows.push(&text[range]));
            assert!(!rows.is_empty());
            assert_eq!(rows.concat(), text);
            assert!(rows.iter().all(|row| row.width() <= 9));
        }
    }

    #[test]
    fn filter_and_copy_preserve_original_text_and_utf8() {
        let lines: Lines = vec!["  \"ÅÄ\": 2,".into(), "Unrelated".into(), "åä".into()].into();
        assert_eq!(plain_text(&filtered(&lines, " åÄ ")), "  \"ÅÄ\": 2,\nåä");
        assert_eq!(filtered(&lines, "  "), lines);
        assert!(filtered(&lines, "absent").is_empty());
    }

    #[test]
    fn freezing_output_prevents_events_from_replacing_what_is_being_read() {
        let mut view = OutputView::default();
        let old = view.snapshot(Source::Engine, || vec!["old".into()].into());
        view.paused = true;
        view.invalidate();
        assert_eq!(view.snapshot(Source::Engine, || panic!()), old);
        view.paused = false;
        view.invalidate();
        assert!(view.snapshot(Source::Engine, || vec![].into()).is_empty());
    }
}
