//! What `library status` prints: how big the library is and what it rests on.
use crate::basis::Basis;
use crate::date::Date;
use crate::manifest::Manifest;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub items: usize,
    pub bytes: u64,
    /// Items and bytes per basis, in the order of `Basis`, only the ones in use.
    pub by_basis: BTreeMap<Basis, (usize, u64)>,
    pub unsettled: usize,
    /// The oldest "checked" date: the rights that have waited longest for a second look.
    pub oldest_check: Option<Date>,
}

pub fn summarize(manifest: &Manifest) -> Summary {
    let mut by_basis: BTreeMap<Basis, (usize, u64)> = BTreeMap::new();
    for e in &manifest.entries {
        let slot = by_basis.entry(e.basis).or_default();
        slot.0 += 1;
        slot.1 += e.bytes;
    }
    Summary {
        items: manifest.entries.len(),
        bytes: manifest.entries.iter().map(|e| e.bytes).sum(),
        unsettled: by_basis.get(&Basis::Unknown).map_or(0, |s| s.0),
        by_basis,
        oldest_check: manifest.entries.iter().map(|e| e.checked).min(),
    }
}

/// `1.5 GB`, `340 MB`, `12 KB`, `7 B`: binary units (1 GB = 1024^3 bytes), the way Windows shows drive sizes.
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Entry;

    fn entry(path: &str, bytes: u64, basis: Basis, checked: &str) -> Entry {
        Entry {
            path: path.into(),
            sha256: "0".repeat(64),
            bytes,
            source: "local".into(),
            basis,
            note: String::new(),
            checked: Date::parse(checked).unwrap(),
            added: Date::parse("2026-10-30").unwrap(),
        }
    }

    #[test]
    fn totals_group_by_basis_and_count_the_unsettled() {
        let mut m = Manifest::default();
        m.insert(entry("a", 100, Basis::PublicDomain, "2026-10-30")).unwrap();
        m.insert(entry("b", 50, Basis::PublicDomain, "2025-01-02")).unwrap();
        m.insert(entry("c", 10, Basis::Unknown, "2026-01-01")).unwrap();
        let s = summarize(&m);
        assert_eq!((s.items, s.bytes, s.unsettled), (3, 160, 1));
        assert_eq!(s.by_basis[&Basis::PublicDomain], (2, 150));
        assert_eq!(s.oldest_check, Date::parse("2025-01-02"));
    }

    #[test]
    fn an_empty_library_summarises_to_zero() {
        let s = summarize(&Manifest::default());
        assert_eq!((s.items, s.bytes, s.unsettled, s.oldest_check), (0, 0, 0, None));
    }

    #[test]
    fn sizes_read_like_windows_shows_them() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(1023), "1023 B");
        assert_eq!(human_bytes(1024), "1.0 KB");
        assert_eq!(human_bytes(1_572_864), "1.5 MB");
        assert_eq!(human_bytes(49 * 1024 * 1024 * 1024), "49.0 GB");
        assert_eq!(human_bytes(340 * 1024 * 1024), "340 MB");
        assert_eq!(human_bytes(u64::MAX), "16777216 TB");
    }
}
