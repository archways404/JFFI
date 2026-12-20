//! File length and local calendar filters. Both the index and live browsing
//! consume exactly the same half-open intervals.
use chrono::{Datelike, Days, Local, NaiveDate, TimeZone};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Bounds {
    pub from: Option<i64>,
    pub before: Option<i64>,
}

impl Bounds {
    pub fn contains(self, value: i64) -> bool {
        self.from.is_none_or(|n| value >= n) && self.before.is_none_or(|n| value < n)
    }

    fn parse(value: &str, atom: impl Fn(&str) -> Option<(i64, i64)>) -> Option<Self> {
        let (from, before) = if let Some((a, b)) = value.split_once("..") {
            (Some(atom(a)?.0), Some(atom(b)?.1))
        } else if let Some(raw) = value.strip_prefix(">=") {
            (Some(atom(raw)?.0), None)
        } else if let Some(raw) = value.strip_prefix("<=") {
            (None, Some(atom(raw)?.1))
        } else if let Some(raw) = value.strip_prefix('>') {
            (Some(atom(raw)?.1), None)
        } else if let Some(raw) = value.strip_prefix('<') {
            (None, Some(atom(raw)?.0))
        } else {
            let (start, end) = atom(value)?;
            (Some(start), Some(end))
        };
        if let (Some(a), Some(b)) = (from, before)
            && a >= b
        {
            return None;
        }
        Some(Self { from, before })
    }

    pub(super) fn size(value: &str) -> Option<Self> {
        let bounds = Self::parse(value, |raw| {
            let n = bytes(raw)?;
            Some((n, n.checked_add(1)?))
        })?;
        (bounds.before != Some(0)).then_some(bounds)
    }

    pub(super) fn modified(value: &str) -> Option<Self> {
        Self::calendar(value, Local::now().date_naive(), Local)
    }

    fn calendar(value: &str, today: NaiveDate, zone: impl TimeZone) -> Option<Self> {
        Self::parse(value, |raw| {
            let (first, last) = match raw.to_ascii_lowercase().as_str() {
                "today" => (today, today),
                "yesterday" => (today.pred_opt()?, today.pred_opt()?),
                "7d" => (today.checked_sub_days(Days::new(6))?, today),
                "30d" => (today.checked_sub_days(Days::new(29))?, today),
                "thismonth" => (today.with_day(1)?, today),
                "thisyear" => (today.with_ordinal(1)?, today),
                _ => {
                    // A partial date in the editor is still a filename.
                    if raw.len() != 10 || raw.as_bytes()[4] != b'-' || raw.as_bytes()[7] != b'-' {
                        return None;
                    }
                    let day = NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok()?;
                    (day, day)
                }
            };
            // Resolve both local midnights independently. Days that cross a
            // daylight-saving boundary are not always 24 hours long.
            let start = |day: NaiveDate| {
                let midnight = day.and_hms_opt(0, 0, 0)?;
                // A few zones advance their clocks at midnight.
                (0..=180).find_map(|minutes| {
                    let local = midnight.checked_add_signed(chrono::Duration::minutes(minutes))?;
                    zone.from_local_datetime(&local)
                        .earliest()
                        .map(|t| t.timestamp_millis())
                })
            };
            Some((start(first)?, start(last.succ_opt()?)?))
        })
    }
}

// Use the same binary units as the file list. Fixed-point arithmetic keeps
// exact byte boundaries for large files and fractional KB/MB values.
fn bytes(raw: &str) -> Option<i64> {
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(raw.len());
    let (number, unit) = raw.split_at(end);
    let shift = match unit.to_ascii_lowercase().as_str() {
        "" | "b" => 0,
        "kb" | "kib" => 10,
        "mb" | "mib" => 20,
        "gb" | "gib" => 30,
        "tb" | "tib" => 40,
        _ => return None,
    };
    let (integer, fraction) = match number.split_once('.') {
        Some((integer, decimal)) if !decimal.is_empty() && decimal.len() <= 9 && shift != 0 => {
            let numerator = decimal.parse::<u64>().ok()?;
            let denominator = 10u128.pow(decimal.len() as u32);
            (integer, (u128::from(numerator) << shift) / denominator)
        }
        Some(_) => return None,
        None => (number, 0),
    };
    let base = u128::from(integer.parse::<u64>().ok()?);
    i64::try_from((base << shift) + fraction).ok()
}

#[cfg(test)]
mod tests {
    use super::{Bounds, bytes};
    use chrono::{FixedOffset, NaiveDate, TimeZone};

    #[test]
    fn size_ranges_and_comparisons_match_bytes_at_every_boundary() {
        assert_eq!(bytes("1.5MiB"), Some(1_572_864));
        assert_eq!(bytes("2tb"), Some(2 << 40));
        assert_eq!(bytes("0.001KB"), Some(1));
        assert_eq!(bytes("9007199254740993B"), Some(9_007_199_254_740_993));
        for (expr, start, end) in [
            ("0", Some(0), Some(1)),
            ("<1KB", None, Some(1024)),
            ("<=1KB", None, Some(1025)),
            (">1GB", Some((1 << 30) + 1), None),
            (">=1gb", Some(1 << 30), None),
            ("1KB..1.5mb", Some(1024), Some(1_572_865)),
        ] {
            let range = Bounds::size(expr).unwrap();
            assert_eq!((range.from, range.before), (start, end));
            if let Some(n) = start {
                assert!(range.contains(n));
                assert!(!range.contains(n - 1));
            }
            if let Some(n) = end {
                assert!(range.contains(n - 1));
                assert!(!range.contains(n));
            }
        }
        for expr in [
            "",
            "-1",
            "<0",
            "0.",
            "1.",
            "1.5",
            ".5MB",
            "2..1",
            "3..",
            "1...2",
            "1.3.4MB",
            "2G",
            "10EB",
            "9223372036854775808",
            "18446744073709551615TB",
        ] {
            assert!(Bounds::size(expr).is_none(), "{expr}");
        }
    }

    #[test]
    fn date_presets_include_whole_local_days_across_months_and_years() {
        let zone = FixedOffset::east_opt(5 * 3600 + 30 * 60).unwrap();
        let today = NaiveDate::from_ymd_opt(2024, 1, 2).unwrap();
        let read = |s| Bounds::calendar(s, today, zone);
        let at = |year, month, day| {
            zone.with_ymd_and_hms(year, month, day, 0, 0, 0)
                .unwrap()
                .timestamp_millis()
        };
        let first = at(2024, 1, 1);
        let second = at(2024, 1, 2);
        let third = at(2024, 1, 3);
        for (expr, from, before) in [
            ("TODAY", Some(second), Some(third)),
            ("yesterday", Some(first), Some(second)),
            ("thismonth", Some(first), Some(third)),
            ("thisyear", Some(first), Some(third)),
            ("7d", Some(at(2023, 12, 27)), Some(third)),
            ("30d", Some(at(2023, 12, 4)), Some(third)),
            ("2024-01-01..2024-01-02", Some(first), Some(third)),
            ("<2024-01-01", None, Some(first)),
            ("<=2024-01-01", None, Some(second)),
            (">2024-01-01", Some(second), None),
            (">=2024-01-01", Some(first), None),
            ("2024-02-29", Some(at(2024, 2, 29)), Some(at(2024, 3, 1))),
        ] {
            assert_eq!(read(expr), Some(Bounds { from, before }), "{expr}");
        }
        for bad in [
            "2023-02-29",
            "2026-02-1",
            "2025-03",
            "dec",
            "2025-12-01..2024-12-01",
            "today..",
            ">=x",
        ] {
            assert!(read(bad).is_none(), "{bad}");
        }
    }
}
