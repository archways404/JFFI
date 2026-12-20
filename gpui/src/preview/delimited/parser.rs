use crate::table::item_number;
use gpui::SharedString;
use std::path::Path;

// The shared text reader bounds the input. Also cap the grid itself: a file
// made mostly of separators can otherwise create a cell for nearly every byte.
const MAX_ROWS: usize = 5_000;
const MAX_COLUMNS: usize = 32;
const CELL_CHARS: usize = 128;
const BAD_QUOTES: &str = "The quoting is inconsistent. Showing text instead.";

pub(in crate::preview) fn delimiter(path: &Path) -> Option<u8> {
    let extension = path.extension()?;
    if extension.eq_ignore_ascii_case("csv") {
        Some(b',')
    } else if extension.eq_ignore_ascii_case("tsv") {
        Some(b'\t')
    } else {
        None
    }
}

pub(in crate::preview) struct Table {
    pub(super) rows: Vec<Vec<SharedString>>,
    pub(super) widths: Vec<f32>,
    pub(super) summary: SharedString,
    pub(super) notice: Option<SharedString>,
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Start,
    Bare,
    Quoted,
    Closed,
}

// Prepare just one line for layout, tooltips and accessibility. Find and
// selection use the original decoded string, including quotes and line breaks.
fn display(value: &str) -> SharedString {
    let mut chars = value.chars().peekable();
    let mut text = String::new();
    for _ in 0..CELL_CHARS {
        let Some(ch) = chars.next() else { break };
        text.push(match ch {
            '"' => {
                // The parser has already validated doubled quotes.
                chars.next();
                '"'
            }
            '\n' | '\u{2028}' | '\u{2029}' => '↵',
            '\t' => '⇥',
            ch if ch.is_control() => '�',
            ch => ch,
        });
    }
    if chars.peek().is_some() {
        text.push('…');
    }
    text.into()
}

impl Table {
    // Called on the preview decoder task after BOM removal and CR/LF
    // normalization. A synthetic final newline commits an unterminated record
    // only at a known EOF. A partial read can stop anywhere, even between "".
    pub(in crate::preview) fn parse(
        text: &str,
        delimiter: u8,
        partial: bool,
    ) -> Result<Self, &'static str> {
        let mut rows = Vec::new();
        let mut row = Vec::new();
        let mut widths: Vec<f32> = Vec::new();
        let (mut columns, mut min, mut max) = (0, usize::MAX, 0);
        let mut limited = false;
        let mut state = Field::Start;
        let mut start = 0;
        for (i, byte) in text.bytes().chain((!partial).then_some(b'\n')).enumerate() {
            if columns == 0 && i == start && byte == b'\n' {
                start = i + 1;
                continue;
            }
            if rows.len() == MAX_ROWS {
                limited = true;
                break;
            }
            match (state, byte) {
                (Field::Quoted, b'"') => state = Field::Closed,
                (Field::Quoted, _) => {}
                (Field::Start | Field::Closed, b'"') => state = Field::Quoted,
                (_, b) if b == delimiter || b == b'\n' => {
                    if columns < MAX_COLUMNS {
                        let raw = if state == Field::Closed {
                            &text[start + 1..i - 1]
                        } else {
                            &text[start..i]
                        };
                        row.push(display(raw));
                    }
                    columns += 1;
                    state = Field::Start;
                    start = i + 1;
                    if b == b'\n' {
                        min = min.min(columns);
                        max = max.max(columns);
                        columns = 0;
                        // Only committed records can affect layout or counts.
                        widths.resize(widths.len().max(row.len()), 96.);
                        for (width, cell) in widths.iter_mut().zip(&row) {
                            let chars = cell.chars().take(28).count();
                            *width = width.max(20. + 8. * chars as f32);
                        }
                        rows.push(std::mem::take(&mut row));
                    }
                }
                (Field::Closed, _) | (Field::Bare, b'"') => return Err(BAD_QUOTES),
                _ => state = Field::Bare,
            }
        }
        if !partial && state == Field::Quoted {
            return Err("A quoted field is unfinished. Showing text instead.");
        }
        if partial && rows.is_empty() {
            return Err("No complete rows fit in the text preview.");
        }
        if max < 2 {
            return Err(if delimiter == b'\t' {
                "No tab-separated columns found. Showing text."
            } else {
                "No comma-separated columns found. Showing text."
            });
        }

        let count = item_number(rows.len());
        let noun = if rows.len() == 1 { "row" } else { "rows" };
        let columns = if min == max {
            item_number(max)
        } else {
            format!("{}–{}", item_number(min), item_number(max))
        };
        let summary = format!("{count} {noun} · {columns} columns").into();
        let mut notes = Vec::new();
        if limited {
            notes.push(format!("Only the first {count} rows are shown."));
        }
        if max > MAX_COLUMNS {
            notes.push(format!("Only the first {MAX_COLUMNS} columns are shown."));
        }
        if partial {
            notes.push("Only complete rows from the first 256 KiB are included.".to_owned());
        }
        Ok(Self {
            rows,
            widths,
            summary,
            notice: (!notes.is_empty()).then(|| notes.join(" ").into()),
        })
    }
}
