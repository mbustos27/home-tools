//! Reading one-line SMART summaries ("realloc 2, uncorrectable 0, CRC 0, hours 22,063").
//! This mirrors the Python regex `([A-Za-z][A-Za-z ]*?)\s+(\d[\d,]*)(%?)` run with findall, byte for byte on ASCII, so both suites read the same keys:
//! a lazy name made of letters and spaces, whitespace, a number that may carry thousands separators, and an optional percent sign.
//! Differences from Python are deliberate and recorded: digits are ASCII only, whitespace is ASCII only, and an enormous number saturates instead of growing without bound.
use std::collections::BTreeMap;

fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b' '
}

/// If `b[k..]` starts with whitespace, then a number, return where the match ends (after an optional `%`) and the number's text.
fn tail(b: &[u8], k: usize) -> Option<(usize, &[u8])> {
    let mut p = k;
    while p < b.len() && b[p].is_ascii_whitespace() {
        p += 1;
    }
    if p == k || p >= b.len() || !b[p].is_ascii_digit() {
        return None;
    }
    let start = p;
    while p < b.len() && (b[p].is_ascii_digit() || b[p] == b',') {
        p += 1;
    }
    let digits = &b[start..p];
    if p < b.len() && b[p] == b'%' {
        p += 1;
    }
    Some((p, digits))
}

fn to_i64(digits: &[u8]) -> i64 {
    let mut v: i64 = 0;
    for &d in digits.iter().filter(|d| **d != b',') {
        v = v.saturating_mul(10).saturating_add((d - b'0') as i64);
    }
    v
}

/// `{"realloc": 2, "crc": 0, "hours": 22063}` from a summary line. A later duplicate key wins, as in Python. Text with no `name number` pair gives an empty map.
pub fn parse_summary(text: &str) -> BTreeMap<String, i64> {
    let b = text.as_bytes();
    let mut out = BTreeMap::new();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let mut k = i + 1;
        let mut found = None;
        loop {
            if let Some((end, digits)) = tail(b, k) {
                found = Some((k, end, digits));
                break;
            }
            if k < b.len() && is_name_byte(b[k]) {
                k += 1;
            } else {
                break;
            }
        }
        match found {
            Some((k, end, digits)) => {
                let name = String::from_utf8_lossy(&b[i..k]).trim().to_ascii_lowercase().replace(' ', "_");
                out.insert(name, to_i64(digits));
                i = end;
            }
            None => i += 1,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, i64)]) -> BTreeMap<String, i64> {
        pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    #[test]
    fn a_summary_with_thousands_separators() {
        assert_eq!(
            parse_summary("realloc 2, uncorrectable 0, reserve used 2, runtime bad blocks 2, CRC 0, hours 22,063"),
            map(&[("realloc", 2), ("uncorrectable", 0), ("reserve_used", 2), ("runtime_bad_blocks", 2), ("crc", 0), ("hours", 22063)])
        );
    }

    #[test]
    fn nvme_percentages() {
        assert_eq!(
            parse_summary("spare 100%, used 0%, media errors 0, hours 1,060"),
            map(&[("spare", 100), ("used", 0), ("media_errors", 0), ("hours", 1060)])
        );
    }

    #[test]
    fn nothing_to_read_gives_an_empty_map() {
        assert!(parse_summary("").is_empty());
        assert!(parse_summary("no answer").is_empty());
        assert!(parse_summary("1234").is_empty());
        assert!(parse_summary(", , ,").is_empty());
    }

    #[test]
    fn the_five_strings_the_review_said_read_as_ok_are_not_understood_here_either() {
        // finding 7: these must reach the model as "a summary that yields no known key" (the model decides UNKNOWN); the parser must not invent keys
        for s in ["Reallocated_Sector_Ct: 12", "realloc=5 pending=3"] {
            assert!(parse_summary(s).is_empty(), "{s}");
        }
        assert_eq!(parse_summary("Media and Data Integrity Errors 9"), map(&[("media_and_data_integrity_errors", 9)]));
        assert_eq!(parse_summary("temperature 70"), map(&[("temperature", 70)]));
        assert_eq!(parse_summary("spare 3%, used 100%"), map(&[("spare", 3), ("used", 100)]));
    }

    #[test]
    fn the_name_is_lazy_and_may_swallow_leading_words_exactly_as_the_python_regex_does() {
        assert_eq!(parse_summary("xx realloc 2"), map(&[("xx_realloc", 2)]));
        assert_eq!(parse_summary("runtime bad blocks 2"), map(&[("runtime_bad_blocks", 2)]));
        assert_eq!(parse_summary("ab  c 5"), map(&[("ab__c", 5)]));
    }

    #[test]
    fn a_later_duplicate_wins() {
        assert_eq!(parse_summary("hours 1, hours 2"), map(&[("hours", 2)]));
    }

    #[test]
    fn a_trailing_comma_in_a_number_and_huge_numbers_do_not_break_it() {
        assert_eq!(parse_summary("hours 1, "), map(&[("hours", 1)]));
        assert_eq!(parse_summary("big 99999999999999999999999999"), map(&[("big", i64::MAX)]));
    }

    #[test]
    fn non_ascii_text_is_skipped_without_panicking() {
        // the accent breaks the word, so the name starts after it (Python's [A-Za-z] class behaves the same way)
        assert_eq!(parse_summary("réalloc 4, hours 9"), map(&[("alloc", 4), ("hours", 9)]));
        assert_eq!(parse_summary("\u{1F600} hours 5 \u{1F600}"), map(&[("hours", 5)]));
    }
}
