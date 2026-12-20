use gpui::SharedString;
use std::ops::Range;

// The reader already limits the preview to 256 KiB of input. Search only
// that decoded string. A paste or Select All must not create a huge query.
pub(super) const QUERY_LIMIT: usize = 1024;

pub(super) fn initial_query(text: &str, selection: Range<usize>) -> &str {
    text.get(selection)
        .filter(|s| s.len() <= QUERY_LIMIT && !s.contains(['\n', '\r', '\t']))
        .unwrap_or_default()
}

#[derive(Default)]
pub(super) struct Matches {
    text: SharedString,
    folded: String,
    origins: Vec<usize>,
    starts: Vec<usize>,
    width: usize,
    index: usize,
    match_case: bool,
}

impl Matches {
    pub(super) fn new(text: SharedString) -> Self {
        let mut folded = String::new();
        let mut origins = Vec::new();
        if text.is_ascii() {
            folded = text.to_ascii_lowercase();
        } else {
            folded.reserve(text.len());
            for (offset, ch) in text.char_indices() {
                folded.extend(ch.to_lowercase());
                // Most Unicode text preserves byte offsets. Only build a map
                // if a scalar changes width or expands (İ -> i + combining dot).
                if origins.is_empty() {
                    if folded.len() == offset + ch.len_utf8() {
                        continue;
                    }
                    origins.extend(0..offset);
                }
                origins.resize(folded.len(), offset);
            }
        }
        Self {
            text,
            folded,
            origins,
            ..Default::default()
        }
    }

    pub(super) fn match_case(&self) -> bool {
        self.match_case
    }

    pub(super) fn search(&mut self, query: &str, match_case: bool, anchor: usize) {
        self.match_case = match_case;
        self.starts.clear();
        self.index = 0;
        if query.is_empty() || query.len() > QUERY_LIMIT {
            return;
        }

        let lower;
        let (haystack, needle) = if self.match_case {
            (self.text.as_ref(), query)
        } else {
            lower = query
                .chars()
                .flat_map(char::to_lowercase)
                .collect::<String>();
            (self.folded.as_str(), lower.as_str())
        };
        // Literal, non-overlapping matches need only one offset per hit, even
        // on a preview full of identical bytes. Resolve only the active range.
        self.width = needle.len();
        self.starts
            .extend(haystack.match_indices(needle).map(|(start, _)| start));
        let next = self
            .starts
            .partition_point(|&start| self.range(start).end <= anchor);
        if next < self.starts.len() {
            self.index = next;
        }
    }

    fn range(&self, start: usize) -> Range<usize> {
        let end = start + self.width;
        if self.match_case || self.origins.is_empty() {
            start..end
        } else {
            // A query can end inside an expansion. Select the whole original scalar.
            self.origins[start]..self.text.ceil_char_boundary(self.origins[end - 1] + 1)
        }
    }

    pub(super) fn current(&self) -> Option<Range<usize>> {
        self.starts.get(self.index).map(|&start| self.range(start))
    }

    pub(super) fn position(&self) -> (usize, usize) {
        let total = self.starts.len();
        ((self.index + 1).min(total), total)
    }

    pub(super) fn step(&mut self, previous: bool) {
        let count = self.starts.len();
        if count > 0 {
            self.index = (self.index + if previous { count - 1 } else { 1 }) % count;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ranges(matches: &Matches) -> Vec<Range<usize>> {
        matches
            .starts
            .iter()
            .map(|&start| matches.range(start))
            .collect()
    }

    #[test]
    fn queries_from_a_selection_are_bounded_and_fit_a_single_line() {
        let text = "ö 🦀\nline\ttwo";
        assert_eq!(initial_query(text, 0..7), "ö 🦀");
        assert_eq!(initial_query(text, 0..1), "");
        assert_eq!(initial_query(text, 0..8), "");
        assert_eq!(initial_query(text, 8..text.len()), "");
        assert_eq!(initial_query(text, 0..usize::MAX), "");
        let long = "x".repeat(QUERY_LIMIT + 1);
        assert_eq!(initial_query(&long, 0..QUERY_LIMIT).len(), QUERY_LIMIT);
        assert_eq!(initial_query(&long, 0..long.len()), "");
    }

    #[test]
    fn literal_non_overlapping_matches_preserve_punctuation_and_spaces() {
        let text = "aaaaa .*  .*";
        let mut matches = Matches::new(text.into());
        matches.search("aa", false, 0);
        assert_eq!(ranges(&matches), [0..2, 2..4]);
        matches.search(" .*", false, 0);
        assert_eq!(ranges(&matches), [5..8, 9..12]);
        matches.search(" ", true, 0);
        assert_eq!(ranges(&matches), [5..6, 8..9, 9..10]);
    }

    #[test]
    fn insensitive_results_use_original_utf8_offsets_after_expansion_and_contraction() {
        let text = "İK 🦀 ÅÄÖ åäö 🦀 İ";
        let mut matches = Matches::new(text.into());
        matches.search("åäö", false, 0);
        assert_eq!(matches.position(), (1, 2));
        assert_eq!(&text[matches.current().unwrap()], "ÅÄÖ");
        matches.step(false);
        assert_eq!(&text[matches.current().unwrap()], "åäö");
        matches.search("åäö", true, 0);
        assert_eq!(matches.position(), (1, 1));
        assert_eq!(&text[matches.current().unwrap()], "åäö");
        for (needle, expected) in [
            ("i", vec!["İ", "İ"]),
            ("i\u{307}k", vec!["İK"]),
            ("k", vec!["K"]),
            ("🦀", vec!["🦀", "🦀"]),
        ] {
            matches.search(needle, false, 0);
            let actual: Vec<_> = ranges(&matches).into_iter().map(|r| &text[r]).collect();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn offsets_stay_aligned_across_a_late_width_change_and_case_switch() {
        let prefix = "Ö🦀 café";
        assert!(Matches::new(prefix.into()).origins.is_empty());
        let text = "Ö🦀 café İ🦀K café";
        let mut matches = Matches::new(text.into());
        let last = text.rfind("café").unwrap();
        matches.search("CAFÉ", false, last);
        assert_eq!(matches.current(), Some(last..text.len()));
        matches.step(false);
        assert_eq!(matches.current(), Some("Ö🦀 ".len()..prefix.len()));
        matches.search("🦀", true, 0);
        assert_eq!(matches.position(), (1, 2));
        matches.step(true);
        assert_eq!(matches.current().unwrap().start, text.rfind('🦀').unwrap());
        matches.search("CAFÉ", true, 0);
        assert_eq!(matches.position(), (0, 0));
    }

    #[test]
    fn find_starts_at_the_viewport_or_selection_and_wraps_in_both_directions() {
        let text = "hit HIT hit";
        let mut matches = Matches::new(text.into());
        matches.search("hit", false, 5);
        assert_eq!(matches.position(), (2, 3));
        assert_eq!(matches.current(), Some(4..7));
        matches.step(false);
        assert_eq!(matches.position(), (3, 3));
        matches.step(false);
        assert_eq!(matches.position(), (1, 3));
        matches.step(true);
        assert_eq!(matches.position(), (3, 3));
        matches.search("hit", false, 3);
        assert_eq!(matches.position(), (2, 3));
        matches.search("hit", false, text.len());
        assert_eq!(matches.position(), (1, 3));
    }

    #[test]
    fn empty_missing_and_oversized_queries_clear_the_active_match() {
        let text = "just one";
        let mut matches = Matches::new(text.into());
        for query in ["", "none", &"x".repeat(QUERY_LIMIT + 1)] {
            matches.search("one", false, 0);
            matches.step(true);
            matches.step(false);
            assert_eq!(matches.current(), Some(5..8));
            matches.search(query, false, 0);
            matches.step(true);
            matches.step(false);
            assert_eq!(matches.current(), None);
            assert_eq!(matches.position(), (0, 0));
        }
    }

    #[test]
    fn dense_full_size_preview_keeps_exact_count_and_the_final_match() {
        let text = "a".repeat(256 * 1024);
        let mut matches = Matches::new(text.clone().into());
        matches.search("A", false, 0);
        assert_eq!(matches.position(), (1, text.len()));
        matches.step(true);
        assert_eq!(matches.current(), Some(text.len() - 1..text.len()));
        matches.step(false);
        assert_eq!(matches.current(), Some(0..1));
        matches.search(&"a".repeat(QUERY_LIMIT), false, 0);
        assert_eq!(matches.position(), (1, text.len() / QUERY_LIMIT));
        matches.search(&"a".repeat(QUERY_LIMIT + 1), false, 0);
        assert_eq!(matches.position(), (0, 0));
    }

    #[test]
    fn search_never_crosses_the_decoded_preview_boundary() {
        let limit = 256 * 1024;
        let file = format!("{}abc🦀tail", " ".repeat(limit - 5));
        let preview = &file[..file.floor_char_boundary(limit)];
        let mut matches = Matches::new(preview.to_owned().into());
        matches.search("ABC", false, 0);
        assert_eq!(matches.current(), Some(limit - 5..limit - 2));
        for needle in ["c🦀", "🦀", "tail"] {
            matches.search(needle, false, 0);
            assert_eq!(matches.current(), None);
        }
    }
}
