//! The protect list: drives the wipe must never touch. Pure parsing; the program reads the files.
//!
//! The sources, all checked on every wipe: the protect file (`protect.txt` in the state folder, seeded from the user's drive list), the user's live drive list
//! (`~/.jbod-suite/DEVICES.md`). Matching is by the
//! serial the drive itself reports through SMART, never by drive letter or by the dock's adapter serial.
use std::collections::BTreeMap;

/// Serials compare without spaces and case: smartctl and Windows pad and case them differently.
pub fn norm_serial(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_uppercase()
}

pub fn norm_model(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProtectList {
    /// Normalized serial -> why it is protected (the drive's name).
    pub serials: BTreeMap<String, String>,
    /// Normalized model -> why.
    pub models: BTreeMap<String, String>,
}

impl ProtectList {
    pub fn merge(&mut self, other: &ProtectList) {
        for (k, v) in &other.serials {
            self.serials.entry(k.clone()).or_insert_with(|| v.clone());
        }
        for (k, v) in &other.models {
            self.models.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    /// Why this drive is protected, or None.
    pub fn reason(&self, model: &str, serial: &str) -> Option<String> {
        if let Some(why) = self.serials.get(&norm_serial(serial)) {
            return Some(format!("serial {serial} is on the protect list ({why})"));
        }
        self.models.get(&norm_model(model)).map(|why| format!("model {model} is on the protect list ({why})"))
    }
}

fn cells(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    t.split('|').map(|c| c.trim().trim_matches(|ch| ch == '*' || ch == '`').trim().to_string()).collect()
}

/// The drives in the user's DEVICES.md table: every row with a serial is protected; a row marked "Failing" with no serial protects its model.
pub fn parse_devices_md(text: &str) -> Result<ProtectList, String> {
    let mut all = text.lines();
    let header =
        all.find(|l| l.trim_start().starts_with('|') && cells(l).iter().any(|c| c.eq_ignore_ascii_case("serial"))).ok_or("no table with a Serial column")?;
    // only this table: it ends at the first line that is not a table row, so a later table with other columns is never read with these
    let lines = all.take_while(|l| l.trim_start().starts_with('|'));
    let head = cells(header);
    let col = |name: &str| head.iter().position(|c| c.eq_ignore_ascii_case(name));
    let serial_at = col("serial").ok_or("no Serial column")?;
    let (drive_at, name_at, verdict_at) = (col("drive"), col("name"), col("verdict"));
    let mut out = ProtectList::default();
    for l in lines {
        let c = cells(l);
        if c.iter().all(|x| x.chars().all(|ch| matches!(ch, '-' | ':' | ' '))) {
            continue; // the |---|---| line
        }
        let get = |i: Option<usize>| i.and_then(|i| c.get(i)).map(String::as_str).unwrap_or("");
        let (serial, drive, name, verdict) = (get(Some(serial_at)), get(drive_at), get(name_at), get(verdict_at));
        let label = if name.is_empty() { drive.to_string() } else { format!("{name}, {drive}") };
        let serial = if matches!(serial, "-" | "\u{2014}" | "?") { "" } else { serial };
        if serial.chars().any(|c| c.is_whitespace() || "()[]{}<>,;".contains(c)) {
            return Err(format!(
                "the serial cell `{serial}` for {label} is not a plain serial; fix DEVICES.md (a drive must never drop off the protect list unnoticed)"
            ));
        }
        if !serial.is_empty() {
            out.serials.insert(norm_serial(serial), format!("DEVICES.md: {label}"));
        } else if verdict.to_ascii_lowercase().contains("failing") && !drive.is_empty() {
            out.models.insert(norm_model(drive), format!("DEVICES.md: {label}, marked failing"));
        }
    }
    Ok(out)
}

/// The protect file: one entry per line, `serial <SERIAL>` or `model <MODEL>`, with `# notes`. Any other line is an error: a typo must not silently drop a protection.
pub fn parse_protect_file(text: &str) -> Result<ProtectList, String> {
    let mut out = ProtectList::default();
    for (i, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let (body, note) = match raw.split_once('#') {
            Some((b, n)) => (b.trim(), n.trim()),
            None => (raw.trim(), ""),
        };
        if body.is_empty() {
            continue;
        }
        let (kind, value) = body.split_once(char::is_whitespace).map(|(k, v)| (k, v.trim())).unwrap_or((body, ""));
        let why = if note.is_empty() { "protect.txt".to_string() } else { format!("protect.txt: {note}") };
        match kind.to_ascii_lowercase().as_str() {
            "serial" if !value.is_empty() => {
                out.serials.insert(norm_serial(value), why);
            }
            "model" if !value.is_empty() => {
                out.models.insert(norm_model(value), why);
            }
            _ => return Err(format!("protect.txt line {}: expected `serial <SERIAL>` or `model <MODEL>`, found `{}`", i + 1, raw.trim())),
        }
    }
    Ok(out)
}

/// The protect file after adding `add` to `existing`. Never removes a line; returns the new text and how many entries were added.
pub fn seed_text(existing: &str, existing_list: &ProtectList, add: &ProtectList) -> (String, usize) {
    let mut text = existing.to_string();
    if text.trim().is_empty() {
        text = "# Drive Flipper protect list: the wipe refuses every drive here. One entry per line: `serial <SERIAL>` or `model <MODEL>`.\n\
                # Seeded from ~/.jbod-suite/DEVICES.md. Lines are only ever added by the tool; remove one by hand only for a drive you mean to sell.\n"
            .to_string();
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    let mut added = 0;
    for (serial, why) in &add.serials {
        if !existing_list.serials.contains_key(serial) {
            text.push_str(&format!("serial {serial}  # {}\n", why.replace('\n', " ")));
            added += 1;
        }
    }
    for (model, why) in &add.models {
        if !existing_list.models.contains_key(model) {
            text.push_str(&format!("model {model}  # {}\n", why.replace('\n', " ")));
            added += 1;
        }
    }
    (text, added)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICES: &str = "# Drives\n\n| | Name | Home letter | Drive | Role | Serial | Type | Verdict |\n|---|---|---|---|---|---|---|---|\n\
        | connected | **Boot SSD** | C: | Samsung SSD 850 EVO 500GB | boot | S62TEST0000001D | SATA SSD | **Watch** |\n\
        | - | **** |  | ST1000DM 010-2EP102 |  |  |  | **Not tested** |\n\
        | - | **Old SSD (retire)** |  | Example SSD 1TB | failing |  | SATA SSD | **Failing** |\n\
        | connected | **Backup HDD** | L: | TOSHIBA HDWD110 | backup | 95TEST0AT | HDD | **Healthy** |\n";

    #[test]
    fn devices_md_rows_with_a_serial_are_protected_and_failing_models_too() {
        let p = parse_devices_md(DEVICES).unwrap();
        assert_eq!(p.serials.len(), 2);
        assert!(p.serials["S62TEST0000001D"].contains("Boot SSD"));
        assert!(p.serials.contains_key("95TEST0AT"));
        assert!(p.models.contains_key("example ssd 1tb"));
        assert!(!p.models.contains_key("st1000dm 010-2ep102"), "an untested drive with no serial is not protected by model");
    }

    #[test]
    fn the_real_devices_md_parses_if_it_is_here() {
        let path = std::path::Path::new(&std::env::var("USERPROFILE").unwrap_or_default()).join(".jbod-suite/DEVICES.md");
        if let Ok(text) = std::fs::read_to_string(path) {
            let p = parse_devices_md(&text).unwrap();
            assert!(p.serials.len() >= 5, "{:?}", p.serials);

        }
    }

    #[test]
    fn a_table_without_a_serial_column_is_an_error_not_an_empty_list() {
        assert!(parse_devices_md("| a | b |\n|---|---|\n| 1 | 2 |\n").is_err());
        assert!(parse_devices_md("").is_err());
    }

    #[test]
    fn only_the_first_table_is_read_and_odd_serial_cells_are_errors() {
        let two = format!("{DEVICES}\nSome text.\n\n| Serial | Name |\n|---|---|\n| WRONGCOL | x |\n");
        let p = parse_devices_md(&two).unwrap();
        assert!(!p.serials.contains_key("WRONGCOL") && !p.serials.contains_key("X"), "{:?}", p.serials);
        assert_eq!(p.serials.len(), 2);
        let ticked = "| Name | Drive | Serial |\n|---|---|---|\n| A | M | `ABC123` |\n";
        assert!(parse_devices_md(ticked).unwrap().serials.contains_key("ABC123"));
        let noted = "| Name | Drive | Serial |\n|---|---|---|\n| A | M | ABC123 (smartctl) |\n";
        assert!(parse_devices_md(noted).is_err());
        let dash = "| Name | Drive | Serial |\n|---|---|---|\n| A | M | - |\n";
        assert!(parse_devices_md(dash).unwrap().serials.is_empty());
    }

    #[test]
    fn matching_ignores_case_and_padding_but_nothing_else() {
        let mut p = ProtectList::default();
        p.merge(&parse_devices_md(DEVICES).unwrap());
        assert!(p.reason("anything", "  s62test0000001d ").is_some());
        assert!(p.reason("anything", "S62TEST0000001E").is_none());
        assert!(p.reason("Example  SSD 1TB", "UNKNOWN").unwrap().contains("model"));
        assert!(p.reason("Samsung SSD 850 EVO 500GB", "OTHER").is_none(), "the 500GB is protected by serial, not model");
    }

    #[test]
    fn the_protect_file_parses_and_rejects_typos() {
        let p = parse_protect_file("# header\nserial ABC123  # my drive\n\nmodel Some Disk 1TB\n").unwrap();
        assert_eq!(p.serials["ABC123"], "protect.txt: my drive");
        assert!(p.models.contains_key("some disk 1tb"));
        assert!(parse_protect_file("seral ABC123\n").unwrap_err().contains("line 1"));
        assert!(parse_protect_file("serial\n").is_err(), "an empty serial is an error");
    }

    #[test]
    fn seeding_adds_only_new_entries_and_keeps_every_existing_line() {
        let existing = "serial S62TEST0000001D  # hand-written note\nserial KEEPME\n";
        let list = parse_protect_file(existing).unwrap();
        let (text, added) = seed_text(existing, &list, &parse_devices_md(DEVICES).unwrap());
        assert_eq!(added, 2, "95TEST0AT and the 870 model");
        assert!(text.starts_with(existing));
        let again = parse_protect_file(&text).unwrap();
        assert!(again.serials.contains_key("KEEPME") && again.serials.contains_key("95TEST0AT"));
        let (_, none) = seed_text(&text, &again, &parse_devices_md(DEVICES).unwrap());
        assert_eq!(none, 0);
    }
}
