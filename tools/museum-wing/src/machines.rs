//! The Machine Room: this PC and every drive, read-only from what other tools in your PC
//! already keep: buy-check's `hardware.toml` (the parts), the drive inventory, `inventory.json`
//! (every drive, its SMART summary and verdict; `DEVICES.md` if the JSON is missing), plus
//! Windows' own health for each connected disk, asked when the museum opens.

use std::fs;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartKind {
    Cpu,
    Gpu,
    Ram,
    Board,
    Nvme,
    Ssd,
    Hdd,
    Usb,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub kind: PartKind,
    pub name: String,
    /// Short label for the wall ("CPU", "Boot SSD").
    pub label: String,
    pub facts: Vec<String>,
    /// A drive that died or is retired: it goes on the ofrenda.
    pub fallen: bool,
    /// Serial number, for matching Windows' live health.
    pub serial: String,
    /// The verdict word on the wall ("OK", "Watch", "Failing").
    pub verdict: String,
}

fn toml_str(line: &str) -> Option<String> {
    let v = line.split_once('=')?.1.trim();
    Some(v.trim_matches('"').to_string())
}

fn toml_list(line: &str) -> Vec<String> {
    let Some((_, v)) = line.split_once('=') else { return Vec::new() };
    v.trim().trim_start_matches('[').trim_end_matches(']').split(',').map(|s| s.trim().trim_matches('"').to_string()).filter(|s| !s.is_empty()).collect()
}

/// Parses the small, flat `hardware.toml` buy-check writes (no general TOML needed).
pub fn parts_from_hardware(text: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut ram: Vec<(String, String, String)> = Vec::new(); // (capacity, speed, rated)
    let mut cur: Option<(String, String, String)> = None;
    let mut part_no = String::new();
    let mut mem_type = String::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            if let Some(r) = cur.take() {
                ram.push(r);
            }
            if line == "[[ram]]" {
                cur = Some(Default::default());
            }
            continue;
        }
        let key = line.split('=').next().unwrap_or("").trim();
        if let Some(r) = cur.as_mut() {
            match key {
                "capacity_gb" => r.0 = toml_str(line).unwrap_or_default(),
                "speed_mts" => r.1 = toml_str(line).unwrap_or_default(),
                "rated_mts" => r.2 = toml_str(line).unwrap_or_default(),
                "part" => part_no = toml_str(line).unwrap_or_default(),
                "memory_type" => mem_type = toml_str(line).unwrap_or_default().to_ascii_uppercase(),
                _ => {}
            }
            continue;
        }
        match key {
            "cpu" => {
                let name = toml_str(line).unwrap_or_default();
                let name = name.split(" Processor").next().unwrap_or(&name).split_whitespace().filter(|w| !w.ends_with("-Core")).collect::<Vec<_>>().join(" ");
                parts.push(Part { kind: PartKind::Cpu, label: "CPU".into(), facts: vec!["The brain of the PC.".into()], name, fallen: false, serial: String::new(), verdict: String::new() });
            }
            "board" => {
                let name = toml_str(line).unwrap_or_default();
                parts.push(Part { kind: PartKind::Board, label: "Motherboard".into(), facts: vec!["Everything plugs into this.".into()], name, fallen: false, serial: String::new(), verdict: String::new() });
            }
            "gpus" => {
                for g in toml_list(line) {
                    let low = g.to_ascii_lowercase();
                    // Virtual display adapters and the CPU's own graphics are not cards.
                    if low.contains("virtual") || low.contains("(tm) graphics") || low.contains("basic display") {
                        continue;
                    }
                    parts.push(Part { kind: PartKind::Gpu, label: "Graphics card".into(), facts: vec!["Draws every frame.".into()], name: g, fallen: false, serial: String::new(), verdict: String::new() });
                }
            }
            _ => {}
        }
    }
    if let Some(r) = cur.take() {
        ram.push(r);
    }
    if !ram.is_empty() {
        let total: u32 = ram.iter().filter_map(|r| r.0.parse::<u32>().ok()).sum();
        let mut facts = vec![format!("{} sticks, {total} GB in all.", ram.len())];
        if let Some((_, speed, rated)) = ram.first()
            && !speed.is_empty() && !rated.is_empty() {
                facts.push(format!("Running at {speed} MT/s; rated for {rated}."));
            }
        if !part_no.is_empty() {
            facts.push(format!("Part {part_no}."));
        }
        let name = if mem_type.is_empty() { format!("{total} GB memory") } else { format!("{total} GB {mem_type}") };
        parts.push(Part { kind: PartKind::Ram, label: "Memory".into(), name, facts, fallen: false, serial: String::new(), verdict: String::new() });
    }
    parts
}

/// Splits one Markdown table row into trimmed cells.
fn cells(line: &str) -> Vec<String> {
    let inner = line.trim().trim_start_matches('|').trim_end_matches('|');
    inner.split('|').map(|c| c.trim().trim_matches('*').trim().to_string()).collect()
}

/// Reads the drive table from a DEVICES.md file. Unnamed, never-tested rows are left
/// out; a drive whose name or verdict says it failed or is retired is marked fallen.
pub fn drives_from_devices(text: &str) -> Vec<Part> {
    let mut header: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for line in text.lines() {
        if !line.trim_start().starts_with('|') {
            continue;
        }
        let c = cells(line);
        if header.is_empty() {
            header = c.iter().map(|h| h.to_ascii_lowercase()).collect();
            continue;
        }
        if c.iter().all(|x| x.chars().all(|ch| ch == '-' || ch == ':' || ch == ' ')) {
            continue;
        }
        let get = |name: &str| header.iter().position(|h| h == name).and_then(|i| c.get(i)).cloned().unwrap_or_default();
        let name = get("name");
        if name.is_empty() {
            continue;
        }
        let model = get("drive");
        let kind_text = get("type").to_ascii_lowercase();
        let kind = if kind_text.contains("nvme") {
            PartKind::Nvme
        } else if kind_text.contains("hdd") {
            PartKind::Hdd
        } else if kind_text.contains("ssd") {
            PartKind::Ssd
        } else {
            PartKind::Usb
        };
        let verdict = get("verdict");
        let low = format!("{name} {verdict}").to_ascii_lowercase();
        let fallen = low.contains("fail") || low.contains("retire") || low.contains("dead");
        let unconfirmed = low.contains("unconfirmed") || verdict.eq_ignore_ascii_case("not tested");
        if unconfirmed && !fallen {
            continue;
        }
        let mut facts = Vec::new();
        let letter = get("home letter");
        let size = get("size");
        if !model.is_empty() {
            facts.push(model.clone());
        }
        let mut where_ = Vec::new();
        if !letter.is_empty() {
            where_.push(format!("Drive {letter}"));
        }
        if !size.is_empty() {
            where_.push(size);
        }
        if !where_.is_empty() {
            facts.push(where_.join(", "));
        }
        let role = get("role");
        if !role.is_empty() {
            facts.push(role);
        }
        if !verdict.is_empty() {
            facts.push(format!("Health: {verdict}"));
        }
        out.push(Part { kind, name: crate::catalog::fold_ascii(&name), label: if fallen { "Rest in peace".into() } else { "Drive".into() }, facts: facts.iter().map(|f| crate::catalog::fold_ascii(f)).collect(), fallen, serial: get("serial"), verdict: crate::catalog::fold_ascii(&verdict) });
    }
    out
}

/// One exhibit for the whole PC: its parts, one line each.
pub fn this_pc(parts: &[Part]) -> Option<Part> {
    if parts.is_empty() {
        return None;
    }
    let pick = |k: PartKind| parts.iter().find(|p| p.kind == k);
    let mut facts = Vec::new();
    for (k, label) in [(PartKind::Cpu, "CPU"), (PartKind::Gpu, "Graphics"), (PartKind::Ram, "Memory"), (PartKind::Board, "Board")] {
        if let Some(p) = pick(k) {
            facts.push(format!("{label}: {}", p.name));
        }
    }
    if let Some(ram) = pick(PartKind::Ram) {
        facts.extend(ram.facts.iter().skip(1).cloned());
    }
    Some(Part { kind: PartKind::Board, name: "This PC".into(), label: "The machine".into(), facts, fallen: false, serial: String::new(), verdict: String::new() })
}

fn s(v: &serde_json::Value, k: &str) -> String {
    match v.get(k) {
        Some(serde_json::Value::String(x)) => x.trim().to_string(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// Short verdict for the wall from the inventory's sentence ("Watch: early bad blocks" -> "Watch").
pub fn verdict_word(v: &str) -> String {
    let low = v.to_ascii_lowercase();
    // The leading word decides ("OK - no failures" is OK); only then look inside.
    let first = low.split(|c: char| !c.is_ascii_alphanumeric()).find(|w| !w.is_empty()).unwrap_or("");
    match first {
        "ok" | "healthy" | "good" | "fine" => return "OK".into(),
        "watch" | "warning" | "caution" => return "Watch".into(),
        "failing" | "failed" | "fail" | "dead" | "retired" | "retire" => return "Failing".into(),
        _ => {}
    }
    if low.contains("fail") || low.contains("retire") || low.contains("dead") {
        "Failing".into()
    } else if low.starts_with("watch") || low.contains("watch") {
        "Watch".into()
    } else if low.starts_with("ok") || low.contains("healthy") || low.contains("good") {
        "OK".into()
    } else if low.contains("not tested") || low.is_empty() {
        String::new()
    } else {
        v.split(':').next().unwrap_or(v).trim().to_string()
    }
}

/// Drives from the drive inventory, `inventory.json` (a list of drive objects).
pub fn drives_from_inventory(text: &str) -> Vec<Part> {
    let text = text.trim_start_matches('\u{feff}');
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(text) else { return Vec::new() };
    let mut out = Vec::new();
    for d in &items {
        let name = s(d, "Name");
        let verdict = s(d, "Verdict");
        let low = format!("{name} {verdict}").to_ascii_lowercase();
        let name_low = name.to_ascii_lowercase();
        let fallen = verdict_word(&verdict) == "Failing" || name_low.contains("retire") || name_low.contains("failing") || name_low.contains("dead");
        if name.is_empty() || (!fallen && (verdict.to_ascii_lowercase().contains("not tested") || low.contains("unconfirmed"))) {
            continue;
        }
        let kind_text = s(d, "Type").to_ascii_lowercase();
        let kind = if kind_text.contains("nvme") {
            PartKind::Nvme
        } else if kind_text.contains("hdd") {
            PartKind::Hdd
        } else if kind_text.contains("ssd") {
            PartKind::Ssd
        } else {
            PartKind::Usb
        };
        let mut facts = Vec::new();
        let model = s(d, "Model");
        if !model.is_empty() {
            facts.push(model);
        }
        let mut place = Vec::new();
        let letter = s(d, "Letter");
        if !letter.is_empty() {
            place.push(format!("Drive {}:", letter.trim_end_matches(':')));
        }
        let size = s(d, "SizeGB");
        if !size.is_empty() {
            place.push(format!("{size} GB"));
        }
        let (used, free) = (s(d, "UsedGB"), s(d, "FreeGB"));
        if !free.is_empty() && !used.is_empty() {
            place.push(format!("{free} GB free"));
        }
        if !place.is_empty() {
            facts.push(place.join(", "));
        }
        let role = s(d, "Role");
        if !role.is_empty() {
            facts.push(role);
        }
        if !verdict.is_empty() {
            facts.push(format!("Verdict: {verdict}"));
        }
        let smart = s(d, "SmartSummary");
        if !smart.is_empty() {
            let when = s(d, "SmartDate");
            facts.push(if when.is_empty() { format!("SMART: {smart}") } else { format!("SMART ({}): {smart}", when.get(0..10).unwrap_or(&when)) });
        }
        out.push(Part {
            kind,
            name: crate::catalog::fold_ascii(&name),
            label: if fallen { "Rest in peace".into() } else { verdict_word(&verdict) },
            facts: facts.iter().map(|f| crate::catalog::fold_ascii(f)).collect(),
            fallen,
            // Windows names some drives by another serial (an NVMe's EUI); the inventory
            // records it, so prefer that one for matching Windows' live health.
            serial: if s(d, "WindowsSerial").is_empty() { s(d, "Serial") } else { s(d, "WindowsSerial") },
            verdict: verdict_word(&verdict),
        });
    }
    out
}

/// Windows' health for each disk it can see right now: (serial, "Healthy"/"Warning"/...).
/// Read-only, no admin rights needed. Empty when PowerShell is unavailable.
#[cfg(windows)]
pub fn windows_health() -> Vec<(String, String)> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    use std::io::Read;
    // The system's own PowerShell by full path (never one found in the app's folder).
    let root = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
    let ps = root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let Ok(mut child) = std::process::Command::new(ps)
        .args(["-NoProfile", "-NonInteractive", "-Command", "Get-PhysicalDisk | Select-Object SerialNumber,HealthStatus | ConvertTo-Json -Compress"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    else {
        return Vec::new();
    };
    // A dropped dock bay can make the query hang: give it 8 seconds, then stop it.
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < std::time::Duration::from_secs(8) => std::thread::sleep(std::time::Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Vec::new();
            }
        }
    }
    let mut out = String::new();
    if let Some(mut so) = child.stdout.take() {
        let _ = so.read_to_string(&mut out);
    }
    parse_windows_health(&out)
}

#[cfg(not(windows))]
pub fn windows_health() -> Vec<(String, String)> {
    Vec::new()
}

/// Parses `Get-PhysicalDisk | ConvertTo-Json` (one object or a list).
pub fn parse_windows_health(json: &str) -> Vec<(String, String)> {
    let v: serde_json::Value = match serde_json::from_str(json.trim()) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    let list = match v {
        serde_json::Value::Array(a) => a,
        o @ serde_json::Value::Object(_) => vec![o],
        _ => return Vec::new(),
    };
    list.iter()
        .filter_map(|d| {
            let serial = s(d, "SerialNumber");
            let health = match d.get("HealthStatus") {
                Some(serde_json::Value::String(h)) => h.clone(),
                // Older PowerShell writes the enum as a number: 0 Healthy, 1 Warning, 2 Unhealthy.
                Some(serde_json::Value::Number(n)) => match n.as_u64() {
                    Some(0) => "Healthy".into(),
                    Some(1) => "Warning".into(),
                    Some(2) => "Unhealthy".into(),
                    _ => "Unknown".into(),
                },
                _ => return None,
            };
            (!serial.is_empty()).then_some((serial, health))
        })
        .collect()
}

/// Adds Windows' live health to each drive it recognises by serial.
pub fn apply_live(drives: &mut [Part], live: &[(String, String)]) -> usize {
    let norm = |s: &str| s.trim().trim_end_matches('.').to_ascii_uppercase();
    let mut matched = 0;
    for d in drives.iter_mut() {
        if d.serial.is_empty() {
            continue;
        }
        let want = norm(&d.serial);
        let hits: Vec<&(String, String)> = live.iter().filter(|(s, _)| norm(s) == want).collect();
        // A USB dock reports one adapter serial for every bay: an ambiguous serial says
        // nothing about which drive is healthy.
        if let [(_, h)] = hits.as_slice() {
            d.facts.insert(0, format!("Windows says {h}, right now"));
            matched += 1;
        }
    }
    matched
}

/// One sentence for the plaque: how the drives are doing.
pub fn health_summary(drives: &[Part], live_matched: usize) -> String {
    let alive: Vec<&Part> = drives.iter().filter(|d| !d.fallen).collect();
    let ok = alive.iter().filter(|d| d.verdict == "OK").count();
    let watch = alive.iter().filter(|d| d.verdict == "Watch").count();
    let fallen = drives.len() - alive.len();
    let mut s = format!("{} drives: {ok} OK", alive.len());
    if watch > 0 {
        s.push_str(&format!(", {watch} to watch"));
    }
    s.push('.');
    if live_matched > 0 {
        s.push_str(&format!(" Windows checked {live_matched} of them just now."));
    }
    if fallen > 0 {
        s.push_str(&format!(" {} retired, on the ofrenda.", if fallen == 1 { "One".to_string() } else { fallen.to_string() }));
    }
    s
}

/// The room: one exhibit for the PC, then the drives (live health added), fallen last.
/// Returns the items and the plaque sentence.
pub fn load(hardware: &Path, inventory: &Path, devices: &Path, live: &[(String, String)]) -> (Vec<Part>, String) {
    let parts = fs::read_to_string(hardware).map(|t| parts_from_hardware(&t)).unwrap_or_default();
    let mut drives = fs::read_to_string(inventory).map(|t| drives_from_inventory(&t)).unwrap_or_default();
    if drives.is_empty() {
        drives = fs::read_to_string(devices).map(|t| drives_from_devices(&t)).unwrap_or_default();
    }
    let matched = apply_live(&mut drives, live);
    drives.sort_by_key(|d| d.fallen);
    let summary = health_summary(&drives, matched);
    let mut items: Vec<Part> = this_pc(&parts).into_iter().collect();
    items.extend(drives);
    (items, summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HW: &str = r#"# Written by buy-check's `detect`
board = "TUF GAMING B650E-E WIFI"
cpu = "AMD Ryzen 5 7600 6-Core Processor"
nvme = ["WD Black SN770 1TB"]
gpus = ["Example Virtual Display Adapter", "AMD Radeon RX 7700 XT", "AMD Radeon(TM) Graphics"]

[[ram]]
capacity_gb = 16
memory_type = "ddr5"
speed_mts = 4800
rated_mts = 6000
part = "CMK32GX5M2B6000C36"

[[ram]]
capacity_gb = 16
speed_mts = 4800
rated_mts = 6000
"#;

    #[test]
    fn hardware_parts() {
        let p = parts_from_hardware(HW);
        let names: Vec<_> = p.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["TUF GAMING B650E-E WIFI", "AMD Ryzen 5 7600", "AMD Radeon RX 7700 XT", "32 GB DDR5"]);
        let ram = p.iter().find(|x| x.kind == PartKind::Ram).unwrap();
        assert!(ram.facts.iter().any(|f| f.contains("4800") && f.contains("6000")));
    }

    const DEV: &str = "# Drives\n\n| | Name | Home letter | Drive | Role | Serial | Type | Size | Verdict |\n|---|---|---|---|---|---|---|---|---|\n\
| connected | **Boot SSD** | C: | Crucial MX500 500GB | Windows boot drive | S62 | SATA SSD | 465.8 GB | **OK** |\n\
| - | **** |  | ST1000DM |  |  |  |  | **Not tested** |\n\
| - | **Old SSD (retire)** |  | Example SSD 1TB | Was a clone; failing |  | SATA SSD | 931.5 GB | **Failing** |\n\
| - | **SD Card Reader (unconfirmed)** |  | Generic |  |  | Card reader |  |  |\n\
| connected | **Cold Storage HDD** | E: | WDC WD10EZEX | Cold storage | WD | HDD | 931 GB | OK |\n";

    #[test]
    fn drives_from_the_table() {
        let d = drives_from_devices(DEV);
        let names: Vec<_> = d.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["Boot SSD", "Old SSD (retire)", "Cold Storage HDD"]);
        assert!(d[1].fallen && !d[0].fallen);
        assert_eq!(d[2].kind, PartKind::Hdd);
        assert!(d[0].facts.iter().any(|f| f == "Drive C:, 465.8 GB"));
    }

    #[test]
    fn keys_after_the_ram_tables_still_count() {
        let p = parts_from_hardware("[[ram]]\ncapacity_gb = 8\n\n[other]\nx = 1\n");
        assert_eq!(p.iter().find(|x| x.kind == PartKind::Ram).unwrap().name, "8 GB memory");
        let q = parts_from_hardware("[[ram]]\ncapacity_gb = 8\n[meta]\ncpu = \"Late CPU\"\n");
        assert!(q.iter().any(|x| x.kind == PartKind::Cpu && x.name == "Late CPU"), "a cpu line after the RAM block is read");
    }

    const INV: &str = r#"[
 {"Model":"Crucial MX500 500GB","Serial":"S62","Type":"SATA SSD","SizeGB":465.8,"UsedGB":252.6,"FreeGB":212.9,"Role":"Windows boot drive","Verdict":"Watch: early bad blocks","SmartSummary":"realloc 2","SmartDate":"2026-10-26 19:02","Name":"Boot SSD","Letter":"C"},
 {"Model":"ST1000DM","Name":"","Verdict":"Not tested"},
 {"Model":"Example SSD 1TB","Serial":"X1","Type":"SATA SSD","Name":"Old SSD (retire)","Verdict":"Failing: froze"},
 {"Model":"WDC","Serial":"WD-1","Type":"HDD","Name":"Cold Storage HDD","Verdict":"OK","Letter":"E"}
]"#;

    #[test]
    fn drives_from_the_inventory_with_live_health() {
        let mut d = drives_from_inventory(INV);
        assert_eq!(d.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Boot SSD", "Old SSD (retire)", "Cold Storage HDD"]);
        assert_eq!(d[0].verdict, "Watch");
        assert!(d[0].facts.iter().any(|f| f.starts_with("SMART (2026-10-26)")));
        assert!(d[1].fallen);
        let live = parse_windows_health(r#"[{"SerialNumber":"S62 ","HealthStatus":"Healthy"},{"SerialNumber":"WD-1","HealthStatus":1}]"#);
        assert_eq!(apply_live(&mut d, &live), 2);
        assert_eq!(d[0].facts[0], "Windows says Healthy, right now");
        assert_eq!(d[2].facts[0], "Windows says Warning, right now");
        assert_eq!(health_summary(&d, 2), "2 drives: 1 OK, 1 to watch. Windows checked 2 of them just now. One retired, on the ofrenda.");
        assert_eq!(parse_windows_health(r#"{"SerialNumber":"A","HealthStatus":"Healthy"}"#).len(), 1, "a single disk is an object, not a list");
        // The dock's shared adapter serial is ambiguous and never matched; a trailing dot is ignored.
        let mut e = drives_from_inventory(r#"[{"Name":"A","Serial":"S","WindowsSerial":"0025_38.","Verdict":"OK"},{"Name":"B","Serial":"DOCK","Verdict":"OK"}]"#);
        let live = parse_windows_health(r#"[{"SerialNumber":"0025_38","HealthStatus":"Healthy"},{"SerialNumber":"DOCK","HealthStatus":"Healthy"},{"SerialNumber":"DOCK","HealthStatus":"Healthy"}]"#);
        assert_eq!(apply_live(&mut e, &live), 1);
        assert!(e[0].facts[0].starts_with("Windows says"));
        assert!(!e[1].facts.iter().any(|f| f.starts_with("Windows says")));
        assert!(parse_windows_health("").is_empty());
    }

    #[test]
    fn verdicts_are_read_by_their_leading_word() {
        assert_eq!(verdict_word("OK - no failures"), "OK");
        assert_eq!(verdict_word("Watch: early bad blocks"), "Watch");
        assert_eq!(verdict_word("Failing: froze"), "Failing");
        assert_eq!(verdict_word("Healthy"), "OK");
        assert_eq!(verdict_word("Drive has failed"), "Failing");
        let d = drives_from_inventory(r#"[{"Name":"Data","Serial":"A","Verdict":"OK - no failures"}]"#);
        assert!(!d[0].fallen, "an OK drive is never put on the ofrenda");
    }

    #[test]
    fn the_pc_is_one_exhibit() {
        let pc = this_pc(&parts_from_hardware(HW)).unwrap();
        assert_eq!(pc.name, "This PC");
        assert!(pc.facts.iter().any(|f| f == "CPU: AMD Ryzen 5 7600"));
        assert!(pc.facts.iter().any(|f| f.contains("4800")));
        assert!(this_pc(&[]).is_none());
    }

    #[test]
    fn missing_files_mean_an_empty_room() {
        assert!(load(Path::new("Z:/nope.toml"), Path::new("Z:/nope.json"), Path::new("Z:/nope.md"), &[]).0.is_empty());
        assert!(drives_from_devices("no table here").is_empty());
    }
}
