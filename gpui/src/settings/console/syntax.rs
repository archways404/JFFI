//! Highlight the visible rows only. Logs interleave JSON, stderr and plain
//! text, and a bounded tail can start or end in the middle of a record.
use crate::view::Palette;
use gpui::{HighlightStyle, SharedString, StyledText, rgb};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Token {
    Key,
    String,
    Number,
    Literal,
    Time,
    Error,
    Warning,
    Success,
    Source,
    Punctuation,
}

impl Token {
    fn color(self, p: Palette) -> u32 {
        match self {
            Self::Key => p.category_color("documents"),
            Self::String => p.mint(),
            Self::Number | Self::Warning => p.category_color("archives"),
            Self::Literal => p.category_color("video"),
            Self::Time | Self::Punctuation => p.muted,
            Self::Error => p.error(),
            Self::Success => p.success(),
            Self::Source => p.category_color("code"),
        }
    }
}

fn word(value: &str) -> Option<Token> {
    let matches = |words: &[&str]| words.iter().any(|w| value.eq_ignore_ascii_case(w));
    if matches(&[
        "error", "failed", "fatal", "panic", "stderr", "denied", "failure",
    ]) {
        Some(Token::Error)
    } else if matches(&["warning", "warn", "skipped", "truncated"]) {
        Some(Token::Warning)
    } else if matches(&["success", "ok", "complete", "ready"]) {
        Some(Token::Success)
    } else if matches(&["stdout", "sync", "gpui", "debug", "info", "trace"]) {
        Some(Token::Source)
    } else if matches(&["true", "false", "null", "none", "some"]) {
        Some(Token::Literal)
    } else if value.starts_with(['-', '+']) || value.as_bytes()[0].is_ascii_digit() {
        value
            .trim_end_matches("ms")
            .parse::<f64>()
            .ok()
            .map(|_| Token::Number)
    } else {
        None
    }
}

fn tokens(line: &str, mut emit: impl FnMut(Range<usize>, Token)) {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let b = bytes[i];
        i += 1;
        let kind = match b {
            b'"' => {
                while i < bytes.len() {
                    let c = bytes[i];
                    i += 1;
                    if c == b'"' {
                        break;
                    }
                    if c == b'\\' && i < bytes.len() {
                        i += 1;
                    }
                }
                Some(if line[i..].trim_start().starts_with(':') {
                    Token::Key
                } else {
                    Token::String
                })
            }
            b'{' | b'}' | b'[' | b']' | b',' | b':' | b'=' | b'(' | b')' => {
                Some(Token::Punctuation)
            }
            b'0'..=b'9'
                if bytes.get(start + 2) == Some(&b':') && bytes.get(start + 5) == Some(&b':') =>
            {
                while i < bytes.len()
                    && (bytes[i].is_ascii_digit() || matches!(bytes[i], b':' | b'.'))
                {
                    i += 1;
                }
                Some(Token::Time)
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'+' | b'_' => {
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric()
                        || matches!(bytes[i], b'-' | b'+' | b'_' | b'.'))
                {
                    i += 1;
                }
                let value = &line[start..i];
                if bytes.get(i) == Some(&b'=') {
                    Some(Token::Key)
                } else {
                    word(value)
                }
            }
            _ => None,
        };
        // Delimiters are ASCII. Never slice or emit inside a UTF-8 codepoint.
        if let Some(kind) = kind {
            emit(start..i, kind);
        }
    }
}

// Parse a logical record once when it first scrolls into view. A quoted
// string can span many wrapped display rows and keeps its color throughout.
pub(super) struct Syntax(Vec<(Range<usize>, Token)>);

impl Syntax {
    pub(super) fn parse(text: &str) -> Self {
        let mut spans = Vec::new();
        tokens(text, |span, kind| spans.push((span, kind)));
        Self(spans)
    }

    pub(super) fn highlight(
        &self,
        line: &SharedString,
        part: Range<usize>,
        palette: Palette,
    ) -> StyledText {
        let first = self.0.partition_point(|(range, _)| range.end <= part.start);
        let spans = self.0[first..]
            .iter()
            .take_while(|(r, _)| r.start < part.end)
            .map(|(r, token)| {
                let local = r.start.saturating_sub(part.start)..r.end.min(part.end) - part.start;
                (
                    local,
                    HighlightStyle {
                        color: Some(rgb(token.color(palette)).into()),
                        ..Default::default()
                    },
                )
            });
        let text = if part == (0..line.len()) {
            line.clone()
        } else {
            line[part.clone()].to_owned().into()
        };
        StyledText::new(text).with_highlights(spans)
    }
}

#[cfg(test)]
mod tests {
    use super::{Token::*, tokens};

    #[test]
    fn ranges_cover_json_and_log_tokens_without_splitting_utf8() {
        let line = r#"09:08:07.006  stdout {"路径": "a\"b🪶", "n":-1.24e+2,"ok":true,"x":null} WARN Error: loaded=12"#;
        let mut spans = Vec::new();
        let mut end = 0;
        tokens(line, |r, kind| {
            assert!(r.start >= end);
            end = r.end;
            if kind != Punctuation {
                spans.push((&line[r], kind));
            }
        });
        assert_eq!(
            spans,
            [
                ("09:08:07.006", Time),
                ("stdout", Source),
                ("\"路径\"", Key),
                (r#""a\"b🪶""#, String),
                ("\"n\"", Key),
                ("-1.24e+2", Number),
                ("\"ok\"", Key),
                ("true", Literal),
                ("\"x\"", Key),
                ("null", Literal),
                ("WARN", Warning),
                ("Error", Error),
                ("loaded", Key),
                ("12", Number),
            ]
        );
        for (index, _) in line.char_indices() {
            for part in [&line[..index], &line[index..]] {
                tokens(part, |r, _| assert!(!part[r].is_empty()));
            }
        }
    }
}
