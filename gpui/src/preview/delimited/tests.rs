use super::{Columns, GUTTER, Grid, PANEL_MAX_WIDTH, ROW_HEIGHT, Table};
use gpui::{Axis, Keystroke, px};
use std::sync::Arc;

#[test]
fn csv_preserves_values_and_counts_logical_records_including_row_one() {
    let text = "\nname,note,formula,empty\n\"Åsa, Ö\",\"a \"\"quote\"\"\non two lines\",=1+2,\n\n  x ,\"\"\"\",001,\"\"";
    let table = Table::parse(text, b',', false).unwrap();
    assert_eq!(table.summary, "3 rows · 4 columns");
    assert_eq!(table.rows[0], ["name", "note", "formula", "empty"]);
    assert_eq!(
        table.rows[1],
        ["Åsa, Ö", "a \"quote\"↵on two lines", "=1+2", ""]
    );
    assert_eq!(table.rows[2], ["  x ", "\"", "001", ""]);
    assert!(table.notice.is_none());
}

#[test]
fn tsv_accepts_quoted_tabs_and_ragged_rows_without_shifting_columns() {
    let table = Table::parse("\t\"a\tb\"\tc,d\nonly one\n\t\n", b'\t', false).unwrap();
    assert_eq!(table.rows[0], ["", "a⇥b", "c,d"]);
    assert_eq!(table.rows[1], ["only one"]);
    assert_eq!(table.rows[2], ["", ""]);
    assert_eq!(table.summary, "3 rows · 1–3 columns");
    assert_eq!(table.widths.len(), 3);
    assert_eq!(
        Table::parse("a,b", b',', false).unwrap().summary,
        "1 row · 2 columns"
    );
}

#[test]
fn missing_columns_and_invalid_quoting_are_left_to_the_text_view() {
    for text in ["", "\n\n", "a\nb", "\"a,b\"\n\"c,d\"", "a\tb"] {
        assert!(Table::parse(text, b',', false).is_err(), "{text:?}");
    }
    for text in [
        "a,\"unclosed",
        "a,b\nc,\"d\n",
        "a,\"b\"bad\n",
        "a,b\"c\n",
        "a,\"\"\"",
    ] {
        let error = Table::parse(text, b',', false).err().unwrap();
        assert!(error.contains("quot"), "{text:?}");
    }
}

#[test]
fn partial_input_never_commits_a_cut_row_or_uses_it_to_size_columns() {
    let head = "id,note\n";
    let body = "2,\"one, \"\"two\"\"\nthree 🦊\",extra";
    let source = format!("{head}{body}");
    for (i, _) in body.char_indices().chain([(body.len(), '\n')]) {
        let table = Table::parse(&source[..head.len() + i], b',', true).unwrap();
        assert_eq!(table.rows.len(), 1);
        assert_eq!(table.widths, [96., 96.]);
        assert!(table.notice.unwrap().contains("256 KiB"));
    }
    let table = Table::parse(&format!("{source}\n"), b',', true).unwrap();
    assert_eq!(table.rows.len(), 2);
    assert_eq!(table.rows[1], ["2", "one, \"two\"↵three 🦊", "extra"]);
    assert!(Table::parse(body, b',', true).is_err());
}

#[test]
fn row_column_and_cell_limits_do_not_truncate_the_summary_silently() {
    let mut source = "a,b\n".repeat(5_000);
    let table = Table::parse(&source, b',', false).unwrap();
    assert!(table.notice.is_none());
    source.push_str("more,data\n");
    let table = Table::parse(&source, b',', false).unwrap();
    assert_eq!(table.rows.len(), 5_000);
    assert!(table.notice.unwrap().contains("5,000"));

    let text = format!("{},{}\n", "📁".repeat(130), ",".repeat(65_535));
    let table = Table::parse(&text, b',', false).unwrap();
    assert_eq!(table.summary, "1 row · 65,537 columns");
    assert!(table.notice.unwrap().contains("first 32 columns"));
    assert_eq!(table.rows[0].len(), 32);
    assert_eq!(table.widths.len(), 32);
    assert_eq!(table.rows[0][0], format!("{}…", "📁".repeat(128)));
}

#[test]
fn virtual_columns_keep_their_positions_and_cover_every_viewport() {
    let widths = [96., 244., 138., 100.].repeat(8);
    let total = GUTTER + widths.iter().sum::<f32>();
    for viewport in [228., 550., PANEL_MAX_WIDTH] {
        for offset in (0..=(total - viewport) as usize).step_by(13) {
            let left = offset as f32;
            let columns = Columns::new(&widths, left);
            assert!(columns.range.len() <= 11);
            assert_eq!(columns.width, total);
            assert_eq!(
                columns.before,
                widths[..columns.range.start].iter().sum::<f32>()
            );
            assert_eq!(
                columns.after,
                widths[columns.range.end..].iter().sum::<f32>()
            );
            let mut x = GUTTER;
            for (i, width) in widths.iter().enumerate() {
                if x + width > left && x < left + viewport {
                    assert!(columns.range.contains(&i));
                }
                x += width;
            }
        }
    }
    assert_eq!(Columns::new(&[96., 96.], 0.).range, 0..2);
}

#[test]
fn grid_keys_preserve_file_navigation_find_and_dismissal() {
    let grid = Grid::new(Arc::new(Table::parse("a,b\n1,2", b',', false).unwrap()));
    let press = |key| grid.key(&Keystroke::parse(key).unwrap(), px(16.));
    for key in [
        "left", "right", "ctrl-f", "cmd-f", "space", "escape", "alt-left", "shift-up",
    ] {
        assert!(press(key).is_none(), "{key}");
    }
    assert_eq!(press("up").unwrap().delta, px(ROW_HEIGHT));
    let up = Keystroke::parse("up").unwrap();
    assert_eq!(grid.key(&up, px(20.)).unwrap().delta, px(ROW_HEIGHT * 1.25));
    assert_eq!(press("down").unwrap().delta, -px(ROW_HEIGHT));
    assert!(press("pageup").unwrap().delta > px(0.));
    assert!(press("pagedown").unwrap().delta < px(0.));
    assert!(press("home").unwrap().jump);
    assert!(press("end").unwrap().jump);
    assert_eq!(press("shift-right").unwrap().axis, Axis::Horizontal);
    assert!(press("shift-left").unwrap().delta > px(0.));
}
