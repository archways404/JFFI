use super::bounds::Bounds;
use crate::engine::Entry;
use std::{range::Range, sync::Arc};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Filter {
    Extension,
    Size,
    Modified,
}

impl Filter {
    pub fn keyword(self) -> &'static str {
        match self {
            Self::Extension => "ext",
            Self::Size => "size",
            Self::Modified => "modified",
        }
    }
}

#[derive(Default, Debug)]
struct Parsed {
    raw: String,
    name: Option<String>,
    words: [Option<Range<usize>>; 3],
    size: Option<Bounds>,
    modified: Option<Bounds>,
}

/// Parse once per edit. History, worker snapshots, paging and direct jumps
/// share the original string and the same absolute calendar boundaries.
#[derive(Clone, Debug, Default)]
pub struct Terms(Option<Arc<Parsed>>);

impl From<String> for Terms {
    fn from(raw: String) -> Self {
        if raw.is_empty() {
            return Self::default();
        }
        let mut parsed = Parsed {
            raw,
            ..Default::default()
        };
        let mut rest = parsed.raw.as_str();
        let mut quoted = false;
        for word in parsed.raw.split_whitespace() {
            // Inside a quoted filename, "ext:pdf" is part of the name.
            // A filter immediately following the closing quote still applies.
            if quoted {
                quoted = !word.ends_with('"');
                continue;
            }
            if word.starts_with('"') {
                quoted = word.len() == 1 || !word.ends_with('"');
                continue;
            }
            let Some((key, value)) = word.split_once(':') else {
                continue;
            };
            let Some(field) = [Filter::Extension, Filter::Size, Filter::Modified]
                .into_iter()
                .find(|f| f.keyword().eq_ignore_ascii_case(key))
            else {
                continue;
            };
            if parsed.words[field as usize].is_some() {
                continue;
            }
            // Incomplete or invalid expressions remain literal text, so
            // editing one never briefly requests all files.
            match field {
                Filter::Extension => {
                    let ext = value.strip_prefix('.').unwrap_or(value);
                    if ext.is_empty() || ext.starts_with('.') || ext.contains(['/', '\\', '\0']) {
                        continue;
                    }
                }
                Filter::Size => {
                    let Some(range) = Bounds::size(value) else {
                        continue;
                    };
                    parsed.size = Some(range);
                }
                Filter::Modified => {
                    let Some(range) = Bounds::modified(value) else {
                        continue;
                    };
                    parsed.modified = Some(range);
                }
            }
            let at = rest
                .substr_range(word)
                .expect("a word from the search text");
            let name = parsed.name.get_or_insert_default();
            append(name, &rest[..at.start]);
            rest = &rest[at.end..];
            parsed.words[field as usize] = parsed.raw.substr_range(word);
        }
        if let Some(name) = &mut parsed.name {
            append(name, rest);
        }
        Self(Some(Arc::new(parsed)))
    }
}

impl From<&str> for Terms {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

fn append(text: &mut String, suffix: &str) {
    let tail = suffix.trim();
    if !tail.is_empty() {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(tail);
    }
}

impl Terms {
    pub fn clear(&mut self) {
        self.0 = None;
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    pub fn as_str(&self) -> &str {
        self.0.as_ref().map_or("", |t| &t.raw)
    }

    pub fn name(&self) -> &str {
        self.0
            .as_ref()
            .map_or("", |t| t.name.as_deref().unwrap_or(&t.raw))
    }

    pub fn has_filters(&self) -> bool {
        self.0.as_ref().is_some_and(|t| t.name.is_some())
    }

    pub fn value(&self, field: Filter) -> Option<&str> {
        let parsed = self.0.as_ref()?;
        let word = &parsed.raw[parsed.words[field as usize]?];
        let value = &word[field.keyword().len() + 1..];
        Some(if field == Filter::Extension {
            value.strip_prefix('.').unwrap_or(value)
        } else {
            value
        })
    }

    pub fn extension(&self) -> Option<&str> {
        self.value(Filter::Extension)
    }

    /// Keep other tokens in place, moving only the edited one to the end
    /// so its value can be selected in the search box.
    pub fn with_filter(&self, field: Filter, value: Option<&str>) -> String {
        let raw = self.as_str();
        let mut text = match self.0.as_ref().and_then(|t| t.words[field as usize]) {
            Some(at) => {
                let mut text = raw[..at.start].trim_end().to_owned();
                append(&mut text, &raw[at.end..]);
                text
            }
            None => raw.to_owned(),
        };
        if let Some(value) = value {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(field.keyword());
            text.push(':');
            text.push_str(value);
        }
        text
    }

    pub fn bounds(&self) -> impl Iterator<Item = (&'static str, &'static str, i64)> {
        let size = self.0.as_ref().and_then(|t| t.size).unwrap_or_default();
        let modified = self.0.as_ref().and_then(|t| t.modified).unwrap_or_default();
        [
            ("--min-size", "minSize", size.from),
            ("--max-size", "maxSize", size.before),
            ("--modified-from", "modifiedFrom", modified.from),
            ("--modified-before", "modifiedBefore", modified.before),
        ]
        .into_iter()
        .filter_map(|(arg, key, value)| Some((arg, key, value?)))
    }

    pub fn live_filter(&self, fuzzy: bool) -> impl Fn(&Entry) -> bool {
        let name =
            (!self.name().is_empty()).then(|| super::matching::Matcher::new(self.name(), fuzzy));
        let extension = self.extension();
        let size = self.0.as_ref().and_then(|terms| terms.size);
        let modified = self.0.as_ref().and_then(|terms| terms.modified);
        move |row| {
            extension.is_none_or(|ext| {
                row.kind == "file"
                    && row
                        .extension
                        .as_ref()
                        .is_some_and(|s| s.eq_ignore_ascii_case(ext))
            }) && size.is_none_or(|bounds| {
                row.kind == "file"
                    && row
                        .size
                        .and_then(|n| i64::try_from(n).ok())
                        .is_some_and(|n| bounds.contains(n))
            }) && modified
                .is_none_or(|bounds| row.modified_ms.is_some_and(|ms| bounds.contains(ms)))
                && name.as_ref().is_none_or(|m| m.matches(&row.name))
        }
    }
}

#[cfg(test)]
mod tests;
