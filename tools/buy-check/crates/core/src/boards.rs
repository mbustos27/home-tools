//! Known motherboards and their rear-panel ports, so a PC's ports come from its
//! board model instead of being typed in. Pure data and matching: reading the board
//! model from the PC is the buy_check_detect crate's job.

use serde::Deserialize;

const BUILT_IN: &str = include_str!("../../../data/boards.toml");

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Board {
    pub names: Vec<String>,
    pub maker: String,
    pub ports: Vec<String>,
    /// Ports that need a case with the matching front connector.
    #[serde(default)]
    pub front: Vec<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub memory: Option<BoardMemory>,
    #[serde(default)]
    pub m2: Vec<M2Slot>,
    /// Full-length graphics slots, best first.
    #[serde(default)]
    pub pcie_x16: Vec<PcieSlot>,
    #[serde(default)]
    pub sata_ports: Option<u32>,
    /// Bluetooth version, when the board has it built in.
    #[serde(default)]
    pub bluetooth: Option<String>,
    pub source: String,
    pub checked: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BoardMemory {
    /// `ddr4` or `ddr5`.
    #[serde(rename = "type")]
    pub kind: String,
    /// `dimm` (desktop) or `so-dimm`.
    pub form: String,
    pub slots: u32,
    pub max_gb: u32,
    /// The fastest the maker lists (usually with EXPO/XMP), in MT/s.
    pub max_mts: u32,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct M2Slot {
    pub name: String,
    /// PCIe generation with Ryzen 7000/9000 (or the board's usual CPU).
    pub gen: u8,
    /// Generation with Ryzen 8000 CPUs, where it differs.
    #[serde(default)]
    pub gen_ryzen_8000: Option<u8>,
    /// Supported lengths, e.g. [2280] or [2242, 2260, 2280, 22110].
    pub lengths: Vec<u32>,
    /// Whether M.2 SATA drives work in it (unknown when the spec doesn't say).
    #[serde(default)]
    pub sata: Option<bool>,
}

impl M2Slot {
    /// The slot's PCIe generation with this CPU.
    pub fn gen_for(&self, cpu: &str) -> u8 {
        if is_ryzen_8000(cpu) {
            self.gen_ryzen_8000.unwrap_or(self.gen)
        } else {
            self.gen
        }
    }
}

/// "AMD Ryzen 7 8700G" → true.
fn is_ryzen_8000(cpu: &str) -> bool {
    let l = cpu.to_ascii_lowercase();
    l.contains("ryzen") && l.split_whitespace().any(|w| w.starts_with('8') && w.chars().take(4).filter(char::is_ascii_digit).count() == 4)
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PcieSlot {
    pub gen: u8,
    pub lanes: u8,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BoardsFile {
    #[serde(default)]
    board: Vec<Board>,
}

/// The built-in table plus an optional user table (`boards.toml` in the data
/// folder's base) for boards added later. User entries are checked first.
pub fn load(user_table: Option<&str>) -> Result<Vec<Board>, String> {
    let mut all = Vec::new();
    if let Some(text) = user_table {
        let f: BoardsFile = toml::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("boards.toml: {e}"))?;
        all.extend(f.board);
    }
    let f: BoardsFile = toml::from_str(BUILT_IN).map_err(|e| format!("built-in boards table: {e}"))?;
    all.extend(f.board);
    Ok(all)
}

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect()
}

/// Finds the board whose name matches what the PC reports.
pub fn find<'a>(boards: &'a [Board], reported: &str) -> Option<&'a Board> {
    let want = norm(reported);
    if want.is_empty() {
        return None;
    }
    boards.iter().find(|b| b.names.iter().any(|n| norm(n) == want))
}

/// Replaces (or adds) the `ports = [...]` line of the first computer in a setup
/// file, keeping every other line and comment as it was. `None` when the file has
/// no `kind = "computer"` entry.
///
/// This is a careful text edit, not a re-serialisation, so the user's comments
/// survive. Anything it isn't sure about (a multi-line array, odd quoting) returns
/// `None`; callers must still re-parse the result before writing it.
pub fn set_computer_ports(setup_text: &str, ports: &[String]) -> Option<String> {
    let crlf = setup_text.contains("\r\n");
    let lines: Vec<&str> = setup_text.lines().collect();

    // Which lines are real TOML lines, not the inside of a multi-line string.
    let mut real = vec![true; lines.len()];
    let mut open: Option<&str> = None;
    for (i, l) in lines.iter().enumerate() {
        if open.is_some() {
            real[i] = false;
        }
        for delim in ["\"\"\"", "'''"] {
            let n = l.matches(delim).count();
            if n % 2 == 1 {
                open = match open {
                    Some(d) if d == delim => None,
                    None => Some(delim),
                    other => other,
                };
            }
        }
    }

    let key_of = |l: &str| -> Option<String> {
        let (k, _) = l.split_once('=')?;
        let k = k.trim().trim_matches(|c| c == '"' || c == '\'');
        (!k.is_empty() && !k.contains(char::is_whitespace)).then(|| k.to_ascii_lowercase())
    };
    let value_of = |l: &str| l.split_once('=').map(|(_, v)| v.trim().to_string()).unwrap_or_default();
    let is_header = |i: usize| real[i] && lines[i].trim_start().starts_with('[');
    let is_computer = |i: usize| {
        real[i]
            && key_of(lines[i]).as_deref() == Some("kind")
            && value_of(lines[i]).trim_matches(|c| c == '"' || c == '\'').eq_ignore_ascii_case("computer")
    };

    // The block (one header to the next) holding kind = "computer".
    let mut start = 0;
    let mut found: Option<(usize, usize)> = None;
    for i in 0..=lines.len() {
        if i == lines.len() || (i > start && is_header(i)) {
            if (start..i).any(is_computer) {
                found = Some((start, i));
                break;
            }
            start = i;
        }
    }
    let (from, to) = found?;
    let quoted: Vec<String> = ports.iter().map(|p| format!("\"{}\"", p.replace(['"', '\\'], ""))).collect();
    let new_line = format!("ports = [{}]", quoted.join(", "));
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    let ports_lines: Vec<usize> = (from..to).filter(|&i| real[i] && key_of(lines[i]).as_deref() == Some("ports")).collect();
    match ports_lines.as_slice() {
        [i] => {
            // Only a one-line array whose brackets balance (ignoring a trailing comment).
            let v = value_of(lines[*i]);
            let v = v.split('#').next().unwrap_or("").trim();
            let balanced = v.starts_with('[') && v.ends_with(']') && v.matches('[').count() == v.matches(']').count();
            if !balanced {
                return None;
            }
            out[*i] = new_line;
        }
        [] => {
            let kind_line = (from..to).find(|&i| is_computer(i))?;
            out.insert(kind_line + 1, new_line);
        }
        _ => return None,
    }
    let nl = if crlf { "\r\n" } else { "\n" };
    let mut text = out.join(nl);
    if setup_text.ends_with('\n') {
        text.push_str(nl);
    }
    Some(text)
}

/// The board's ports plus any ports you added yourself that the board list doesn't
/// have (a front USB-C, an add-in card). Returns the merged list and the kept extras.
pub fn merge_ports(board: &[String], existing: &[String]) -> (Vec<String>, Vec<String>) {
    let extra: Vec<String> = existing
        .iter()
        .filter(|p| !board.iter().any(|b| b.eq_ignore_ascii_case(p)))
        .cloned()
        .collect();
    let mut merged = board.to_vec();
    merged.extend(extra.iter().cloned());
    (merged, extra)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_table_loads_and_matches_loosely() {
        let boards = load(None).unwrap();
        let b = find(&boards, "TUF GAMING B650E-E WIFI").unwrap();
        assert_eq!(b.maker, "ASUS");
        assert!(b.ports.contains(&"usb-c-10gbps".to_string()));
        assert!(find(&boards, "tuf gaming b650-e wifi").is_some());
        assert!(find(&boards, "PRIME B650M-A").is_none());
        assert!(find(&boards, "").is_none());
    }

    #[test]
    fn user_table_entries_come_first() {
        let user = "[[board]]\nnames=[\"TUF GAMING B650E-E WIFI\"]\nmaker=\"Mine\"\nports=[\"hdmi\"]\nsource=\"x\"\nchecked=\"2026-10-24\"\n";
        let boards = load(Some(user)).unwrap();
        assert_eq!(find(&boards, "TUF GAMING B650E-E WIFI").unwrap().maker, "Mine");
        assert!(load(Some("[[board]]\nnames=[]\nmaker=1\n")).is_err());
    }

    #[test]
    fn ports_line_is_replaced_and_comments_kept() {
        let text = "# my gear\n[[gear]]\nname = \"PC\"\nkind = \"computer\"\n# TODO ports\nports = []\n\n[[gear]]\nname = \"SSD\"\nkind = \"drive\"\n";
        let out = set_computer_ports(text, &["usb-c-10gbps".into(), "hdmi".into()]).unwrap();
        assert!(out.contains("ports = [\"usb-c-10gbps\", \"hdmi\"]"));
        assert!(out.contains("# my gear") && out.contains("# TODO ports") && out.contains("name = \"SSD\""));
        assert_eq!(out.matches("ports =").count(), 1);
        assert!(out.ends_with('\n'));
    }

    #[test]
    fn ports_line_is_added_when_missing_and_other_blocks_untouched() {
        let text = "[[gear]]\nname = \"SSD\"\nkind = \"drive\"\nports = [\"x\"]\n[[gear]]\nname = \"PC\"\nkind = \"computer\"\n";
        let out = set_computer_ports(text, &["hdmi".into()]).unwrap();
        assert!(out.contains("kind = \"computer\"\nports = [\"hdmi\"]"));
        assert!(out.contains("ports = [\"x\"]"), "the drive's line stays");
    }

    #[test]
    fn tricky_files_are_handled_or_refused() {
        // Quoted key: replaced, not duplicated.
        let out = set_computer_ports("[[gear]]\nkind = \"computer\"\n\"ports\" = [\"x\"]\n", &["hdmi".into()]).unwrap();
        assert_eq!(out.matches("ports").count(), 1, "{out}");
        // A multi-line string containing "[..." and kind = "computer" is not TOML structure.
        let text = "[[gear]]\nname = \"SSD\"\nkind = \"drive\"\nnotes = \"\"\"\n[GPU] has 3 DP\nkind = \"computer\"\n\"\"\"\n[[gear]]\nname = \"PC\"\nKind = \"Computer\"\nports = []\n";
        let out = set_computer_ports(text, &["hdmi".into()]).unwrap();
        assert!(out.contains("Kind = \"Computer\"\nports = [\"hdmi\"]"), "{out}");
        assert!(out.contains("[GPU] has 3 DP\nkind = \"computer\"\n\"\"\""), "notes untouched: {out}");
        // A multi-line array whose first line has a ']' in a comment is refused.
        assert!(set_computer_ports("[[gear]]\nkind=\"computer\"\nports = [ # see [1]\n \"a\",\n]\n", &["x".into()]).is_none());
        // CRLF stays CRLF.
        let out = set_computer_ports("[[gear]]\r\nkind = \"computer\"\r\nports = []\r\n", &["hdmi".into()]).unwrap();
        assert_eq!(out, "[[gear]]\r\nkind = \"computer\"\r\nports = [\"hdmi\"]\r\n");
    }

    #[test]
    fn merge_keeps_ports_added_by_hand() {
        let board: Vec<String> = vec!["usb-c-10gbps".into(), "hdmi".into()];
        let (merged, extra) = merge_ports(&board, &["HDMI".into(), "usb-c-20gbps".into()]);
        assert_eq!(merged, ["usb-c-10gbps", "hdmi", "usb-c-20gbps"]);
        assert_eq!(extra, ["usb-c-20gbps"]);
    }

    #[test]
    fn no_computer_or_multiline_array_leaves_it_alone() {
        assert!(set_computer_ports("[[gear]]\nname=\"a\"\nkind=\"drive\"\n", &[]).is_none());
        assert!(set_computer_ports("[[gear]]\nkind=\"computer\"\nports = [\n \"hdmi\",\n]\n", &["x".into()]).is_none());
    }
}
