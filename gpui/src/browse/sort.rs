use crate::Entry;
use std::cmp::Ordering;

// Keep in sync with the indexed folder collation in indexer/index/name_order.zig.
pub(super) fn by_name(rows: &mut [Entry], descending: bool) {
    rows.sort_unstable_by(|a, b| {
        (b.kind == "directory")
            .cmp(&(a.kind == "directory"))
            .then_with(|| {
                let order = natural(&a.name, &b.name);
                if descending { order.reverse() } else { order }
            })
            .then_with(|| a.id.cmp(&b.id))
    });
}

// Consume one run and compare its significant digits without integer conversion.
fn digits<'a>(rest: &mut &'a [u8]) -> (&'a [u8], usize) {
    let zeros = rest.iter().take_while(|&&c| c == b'0').count();
    let significant = &rest[zeros..];
    let end = significant
        .iter()
        .take_while(|c| c.is_ascii_digit())
        .count();
    *rest = &significant[end..];
    (&significant[..end], zeros)
}

pub(crate) fn natural(left: &str, right: &str) -> Ordering {
    let (mut a, mut b) = (left.as_bytes(), right.as_bytes());
    let mut padding = Ordering::Equal;
    while !a.is_empty() && !b.is_empty() {
        let order = if a[0].is_ascii_digit() && b[0].is_ascii_digit() {
            let (x, x_zeros) = digits(&mut a);
            let (y, y_zeros) = digits(&mut b);
            padding = padding.then(x_zeros.cmp(&y_zeros));
            x.len().cmp(&y.len()).then_with(|| x.cmp(y))
        } else {
            let order = a[0].to_ascii_lowercase().cmp(&b[0].to_ascii_lowercase());
            a = &a[1..];
            b = &b[1..];
            order
        };
        if !order.is_eq() {
            return order;
        }
    }
    a.len()
        .cmp(&b.len())
        .then(padding)
        .then_with(|| left.cmp(right))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_runs_precede_padding_and_case_ties() {
        let huge = format!("sample-{}", "9".repeat(100));
        let larger = format!("Sample-1{}", "0".repeat(100));
        let sorted = [
            "0",
            "00",
            "1",
            "a",
            "a0",
            "A2-3",
            "a2-3",
            "a02-3",
            "a2-10",
            "Sample-2",
            "sample-02",
            "Sample-10",
            &huge,
            &larger,
            "東京2",
            "東京10",
        ];
        for (i, a) in sorted.iter().enumerate() {
            for (j, b) in sorted.iter().enumerate() {
                assert_eq!(natural(a, b), i.cmp(&j), "{a} vs {b}");
            }
        }
    }
}
