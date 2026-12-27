//! Reads this computer's motherboard model and looks up its ports in the boards
//! table. Local only: Windows asks WMI through PowerShell, Linux reads
//! /sys/class/dmi. Nothing goes over the network.

use buy_check_core::boards::{self, Board};
use buy_check_core::model::{Hardware, RamStick, Setup};
use buy_check_core::Edition;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct Detected {
    pub maker: String,
    pub product: String,
    pub board: Option<Board>,
}

/// The motherboard's maker and model as the PC reports them.
pub fn read_board() -> Result<(String, String), String> {
    #[cfg(windows)]
    {
        let out = std::process::Command::new(powershell())
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$b = Get-CimInstance Win32_BaseBoard; $b.Manufacturer + '|' + $b.Product",
            ])
            .output()
            .map_err(|e| format!("couldn't run PowerShell to read the motherboard: {e}"))?;
        if !out.status.success() {
            return Err("PowerShell couldn't read the motherboard model".into());
        }
        parse_pair(&String::from_utf8_lossy(&out.stdout))
    }
    #[cfg(not(windows))]
    {
        let read = |f: &str| std::fs::read_to_string(format!("/sys/class/dmi/id/{f}")).map(|s| s.trim().to_string());
        let maker = read("board_vendor").map_err(|e| format!("can't read the motherboard maker: {e}"))?;
        let product = read("board_name").map_err(|e| format!("can't read the motherboard model: {e}"))?;
        Ok((maker, product))
    }
}

/// Everything else about this PC's insides: CPU, memory sticks, internal drives,
/// graphics, Bluetooth. Local only (WMI and Windows' storage and device lists).
pub fn read_hardware() -> Result<Hardware, String> {
    #[cfg(windows)]
    {
        const SCRIPT: &str = r#"
$b = Get-CimInstance Win32_BaseBoard
$cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name
$ram = @(Get-CimInstance Win32_PhysicalMemory | ForEach-Object { [pscustomobject]@{ slot = ("$($_.BankLabel) $($_.DeviceLocator)").Trim(); bytes = [int64]$_.Capacity; speed = [int]$_.ConfiguredClockSpeed; part = ("$($_.PartNumber)").Trim(); type = [int]$_.SMBIOSMemoryType } })
$disks = @(Get-PhysicalDisk | ForEach-Object { [pscustomobject]@{ name = "$($_.FriendlyName)"; bus = "$($_.BusType)" } })
$gpus = @(Get-CimInstance Win32_VideoController | ForEach-Object { "$($_.Name)" })
$bt = @(Get-PnpDevice -Class Bluetooth -PresentOnly -ErrorAction SilentlyContinue).Count -gt 0
[pscustomobject]@{ board = "$($b.Product)"; cpu = "$cpu"; ram = $ram; disks = $disks; gpus = $gpus; bluetooth = $bt } | ConvertTo-Json -Depth 4 -Compress
"#;
        let out = std::process::Command::new(powershell())
            .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
            .output()
            .map_err(|e| format!("couldn't run PowerShell to read this PC's parts: {e}"))?;
        if !out.status.success() {
            return Err("PowerShell couldn't read this PC's parts".into());
        }
        parse_hardware(&String::from_utf8_lossy(&out.stdout), &buy_check_core::date::today())
    }
    #[cfg(not(windows))]
    {
        Err("reading memory and drives is only set up for Windows so far".into())
    }
}

/// The JSON the PowerShell script prints → `Hardware`.
pub fn parse_hardware(json: &str, today: &str) -> Result<Hardware, String> {
    let v: serde_json::Value = serde_json::from_str(json.trim()).map_err(|e| format!("couldn't read the parts list: {e}"))?;
    let s = |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    // PowerShell writes a one-item array as a bare object.
    let list = |k: &str| match v.get(k) {
        Some(serde_json::Value::Array(a)) => a.clone(),
        Some(serde_json::Value::Null) | None => vec![],
        Some(one) => vec![one.clone()],
    };
    let ram = list("ram")
        .iter()
        .filter_map(|r| {
            let bytes = r.get("bytes").and_then(|b| b.as_u64())?;
            let part = s(r, "part");
            Some(RamStick {
                slot: s(r, "slot"),
                capacity_gb: u32::try_from(bytes / (1024 * 1024 * 1024)).ok()?,
                memory_type: match r.get("type").and_then(|t| t.as_u64()) {
                    Some(34) => Some("ddr5".into()),
                    Some(26) => Some("ddr4".into()),
                    _ => None,
                },
                speed_mts: r.get("speed").and_then(|x| x.as_u64()).and_then(|x| u32::try_from(x).ok()).filter(|x| *x > 0),
                rated_mts: rated_from_part(&part),
                part,
            })
        })
        .collect();
    let disks = list("disks");
    let on_bus = |bus: &str| disks.iter().filter(|d| s(d, "bus").eq_ignore_ascii_case(bus)).map(|d| s(d, "name")).collect::<Vec<_>>();
    Ok(Hardware {
        board: s(&v, "board"),
        cpu: s(&v, "cpu"),
        ram,
        nvme: on_bus("NVMe"),
        sata: on_bus("SATA"),
        gpus: list("gpus").iter().filter_map(|g| g.as_str().map(str::to_string)).filter(|g| !g.is_empty()).collect(),
        bluetooth: v.get("bluetooth").and_then(|b| b.as_bool()).unwrap_or(false),
        read_on: today.to_string(),
    })
}

/// The rated speed from a memory part number: Corsair "CMK32GX5M2B6000C36" → 6000,
/// Corsair "CMK32GX5M2B6000C36" → 6000, Kingston "KF560C36BBE-16" → 6000.
pub fn rated_from_part(part: &str) -> Option<u32> {
    let p = part.to_ascii_uppercase();
    // Kingston Fury: KF + DDR generation digit + speed in hundreds ("KF560" = DDR5-6000,
    // "KF432" = DDR4-3200).
    if let Some(rest) = p.strip_prefix("KF") {
        let d: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if d.len() == 3 && (d.starts_with('4') || d.starts_with('5')) {
            return d[1..].parse::<u32>().ok().map(|n| n * 100).filter(|n| (1600..=9999).contains(n));
        }
    }
    let runs: Vec<&str> = p.split(|c: char| !c.is_ascii_digit()).filter(|r| !r.is_empty()).collect();
    runs.iter().filter_map(|r| r.parse::<u32>().ok()).find(|n| (3200..=9999).contains(n))
}

const HARDWARE_HEADER: &str = "# Written by buy-check's `detect`; it's replaced each time you detect again.\n# Your own gear goes in setup.toml.\n\n";

/// Saves what was read into this edition's hardware.toml.
pub fn save_hardware(edition: Edition, hw: &Hardware) -> Result<PathBuf, String> {
    let dir = edition.data_dir()?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    let path = dir.join("hardware.toml");
    let text = toml::to_string(hw).map_err(|e| e.to_string())?;
    let tmp = dir.join("hardware.toml.writing");
    std::fs::write(&tmp, format!("{HARDWARE_HEADER}{text}"))
        .and_then(|_| std::fs::rename(&tmp, &path))
        .map_err(|e| format!("can't write {}: {e}", path.display()))?;
    Ok(path)
}

/// Windows PowerShell by its full path, so a stray powershell.exe next to the
/// program can never be picked up instead.
pub fn powershell() -> std::path::PathBuf {
    let root = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
    root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe")
}

/// "Maker|Product" → (maker, product).
pub fn parse_pair(s: &str) -> Result<(String, String), String> {
    let line = s.lines().map(str::trim).find(|l| l.contains('|')).ok_or("the motherboard model came back empty")?;
    let (maker, product) = line.split_once('|').unwrap_or(("", ""));
    if product.trim().is_empty() {
        return Err("the motherboard model came back empty".into());
    }
    Ok((maker.trim().to_string(), product.trim().to_string()))
}

fn user_boards(base: &Path) -> Result<Option<String>, String> {
    let path = base.join("boards.toml");
    match std::fs::read_to_string(&path) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("can't read {}: {e}", path.display())),
    }
}

/// Reads the board and finds its ports.
pub fn detect() -> Result<Detected, String> {
    let (maker, product) = read_board()?;
    let base = buy_check_core::edition::base_dir()?;
    let table = boards::load(user_boards(&base)?.as_deref())?;
    let board = boards::find(&table, &product).cloned();
    Ok(Detected { maker, product, board })
}

/// What `apply` did.
#[derive(Debug, Clone, PartialEq)]
pub struct Applied {
    pub backup: PathBuf,
    pub ports: Vec<String>,
    /// Ports you had added yourself that the board list lacks; kept.
    pub kept: Vec<String>,
}

fn first_computer_ports(s: &Setup) -> Option<&Vec<String>> {
    s.gear.iter().find(|g| g.kind.eq_ignore_ascii_case("computer")).map(|g| &g.ports)
}

/// Writes the board's ports (plus any you added yourself) into this edition's
/// setup.toml. The edit is re-parsed and must change nothing but those ports; the
/// old file is backed up first and the new one replaces it in one step.
pub fn apply(edition: Edition, board_ports: &[String]) -> Result<Applied, String> {
    let dir = edition.data_dir()?;
    let path = dir.join("setup.toml");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("can't read {}: {e} (run `init` first)", path.display()))?;
    let old = Setup::from_toml(text.trim_start_matches('\u{feff}'))?;
    let existing = first_computer_ports(&old).ok_or("setup.toml has no gear entry with kind = \"computer\"")?;
    let (ports, kept) = boards::merge_ports(board_ports, existing);
    let refuse = "setup.toml's computer entry is laid out in a way this can't safely edit (e.g. a ports list over several lines); \
                  put `ports = []` on one line under kind = \"computer\" and try again";
    let new_text = boards::set_computer_ports(&text, &ports).ok_or(refuse)?;
    // Re-read the edit: it must parse, carry exactly these ports, and change nothing else.
    let new = Setup::from_toml(new_text.trim_start_matches('\u{feff}')).map_err(|_| refuse.to_string())?;
    let mut expected = old.clone();
    if let Some(g) = expected.gear.iter_mut().find(|g| g.kind.eq_ignore_ascii_case("computer")) {
        g.ports = ports.clone();
    }
    if new != expected {
        return Err(refuse.into());
    }

    let backup = backup_path(&dir)?;
    std::fs::write(&backup, &text).map_err(|e| format!("can't save a backup at {}: {e}", backup.display()))?;
    let tmp = dir.join("setup.toml.writing");
    let write = std::fs::write(&tmp, &new_text).and_then(|_| std::fs::rename(&tmp, &path));
    if let Err(e) = write {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("can't write {}: {e}. The previous version is saved as {}.", path.display(), backup.display()));
    }
    Ok(Applied { backup, ports, kept })
}

fn backup_path(dir: &Path) -> Result<PathBuf, String> {
    let today = buy_check_core::date::today();
    for n in 1..1000 {
        let p = if n == 1 { dir.join(format!("setup.toml.{today}.bak")) } else { dir.join(format!("setup.toml.{today}-{n}.bak")) };
        if !p.exists() {
            return Ok(p);
        }
    }
    Err("too many setup backups today".into())
}

/// A short plain-text summary of the parts inside.
pub fn describe_hardware(hw: &Hardware) -> String {
    let mut s = String::new();
    if !hw.cpu.is_empty() {
        s.push_str(&format!("Processor: {}\n", hw.cpu));
    }
    if !hw.ram.is_empty() {
        let total: u32 = hw.ram.iter().map(|r| r.capacity_gb).sum();
        let first = &hw.ram[0];
        s.push_str(&format!(
            "Memory: {} × {} GB {} ({} GB){}\n",
            hw.ram.len(),
            first.capacity_gb,
            first.memory_type.as_deref().unwrap_or("").to_uppercase(),
            total,
            first.speed_mts.map(|m| format!(", running at {m} MT/s")).unwrap_or_default()
        ));
        if let Some((now, rated)) = hw.memory_below_rated() {
            s.push_str(&format!("  Rated for {rated} MT/s but running at {now}: turn on EXPO (or XMP) in the BIOS to get the full speed.\n"));
        }
    }
    if !hw.nvme.is_empty() {
        s.push_str(&format!("M.2 (NVMe) drives: {}\n", hw.nvme.join(", ")));
    }
    if !hw.sata.is_empty() {
        s.push_str(&format!("SATA drives inside: {}\n", hw.sata.join(", ")));
    }
    let gpus = hw.discrete_gpus();
    if !gpus.is_empty() {
        s.push_str(&format!("Graphics card: {}\n", gpus.join(", ")));
    }
    s.push_str(if hw.bluetooth { "Bluetooth: yes\n" } else { "Bluetooth: none found\n" });
    s
}

/// `buy-personal detect [--apply]`.
pub fn cli(edition: Edition, args: &[String]) -> Result<String, String> {
    let apply_it = match args {
        [] => false,
        [a] if a == "--apply" => true,
        _ => return Err("usage: detect [--apply]".into()),
    };
    let d = detect()?;
    let mut s = format!("Motherboard: {} {}\n", d.maker, d.product);
    // The parts inside (memory, drives, graphics) don't depend on the boards table.
    match read_hardware() {
        Ok(hw) => {
            s.push_str(&describe_hardware(&hw));
            if apply_it {
                let path = save_hardware(edition, &hw)?;
                s.push_str(&format!("Saved to {}.\n", path.display()));
            }
        }
        Err(e) => s.push_str(&format!("Couldn't read the parts inside: {e}\n")),
    }
    let Some(b) = d.board else {
        s.push_str(
            "The board isn't in the boards table yet. Look up its rear-panel ports on the maker's spec page and add an entry to \
             boards.toml in the data folder (same format as data/boards.toml in the repo).\n",
        );
        return Ok(s);
    };
    s.push_str(&format!("Rear ports (from {}, checked {}):\n  {}\n", b.source, b.checked, b.ports.join(", ")));
    if !b.front.is_empty() {
        s.push_str(&format!(
            "Front header, only if your case has the port: {} (add it to setup.toml by hand if it does).\n",
            b.front.join(", ")
        ));
    }
    if let Some(n) = &b.note {
        s.push_str(&format!("Note: {n}\n"));
    }
    if apply_it {
        let done = apply(edition, &b.ports)?;
        s.push_str(&format!("Updated setup.toml (old copy saved as {}).\n", done.backup.display()));
        if !done.kept.is_empty() {
            s.push_str(&format!("Kept the ports you added yourself: {}.\n", done.kept.join(", ")));
        }
    } else {
        s.push_str("Run `detect --apply` to write these into setup.toml.\n");
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape PowerShell prints, trimmed.
    #[test]
    fn hardware_parses_from_powershell_json() {
        let json = r#"{"board":"TUF GAMING B650E-E WIFI","cpu":"AMD Ryzen 5 7600 6-Core Processor           ",
          "ram":[{"slot":"P0 CHANNEL A DIMM 1","bytes":17179869184,"speed":4800,"part":"CMK32GX5M2B6000C36","type":34},
                 {"slot":"P0 CHANNEL B DIMM 1","bytes":17179869184,"speed":4800,"part":"CMK32GX5M2B6000C36","type":34}],
          "disks":[{"name":"Samsung SSD 850 EVO 500GB","bus":"SATA"},{"name":"Samsung SSD 980 PRO 2TB","bus":"NVMe"},{"name":"Samsung SSD 840 EVO 500G","bus":"USB"}],
          "gpus":["Example Virtual Display Adapter","AMD Radeon RX 7700 XT","AMD Radeon(TM) Graphics"],"bluetooth":true}"#;
        let hw = parse_hardware(json, "2026-10-25").unwrap();
        assert_eq!(hw.cpu, "AMD Ryzen 5 7600 6-Core Processor");
        assert_eq!(hw.ram.len(), 2);
        assert_eq!((hw.ram[0].capacity_gb, hw.ram[0].memory_type.as_deref(), hw.ram[0].speed_mts, hw.ram[0].rated_mts), (16, Some("ddr5"), Some(4800), Some(6000)));
        assert_eq!(hw.nvme, ["Samsung SSD 980 PRO 2TB"]);
        assert_eq!(hw.sata, ["Samsung SSD 850 EVO 500GB"], "USB drives aren't inside the PC");
        assert_eq!(hw.discrete_gpus(), ["AMD Radeon RX 7700 XT"]);
        assert_eq!(hw.memory_below_rated(), Some((4800, 6000)));
        assert!(describe_hardware(&hw).contains("turn on EXPO"));
        // One stick: PowerShell prints an object, not a list.
        let one = parse_hardware(r#"{"board":"X","cpu":"Y","ram":{"slot":"A","bytes":8589934592,"speed":3200,"part":"","type":26},"disks":null,"gpus":"GPU","bluetooth":false}"#, "2026-10-25").unwrap();
        assert_eq!((one.ram.len(), one.ram[0].memory_type.as_deref(), one.gpus.len()), (1, Some("ddr4"), 1));
    }

    #[test]
    fn rated_speeds_from_part_numbers() {
        assert_eq!(rated_from_part("CMK32GX5M2B6000C36"), Some(6000));
        assert_eq!(rated_from_part("CMK32GX5M2B6000C36"), Some(6000));
        assert_eq!(rated_from_part("KF560C36BBE-16"), Some(6000));
        assert_eq!(rated_from_part("KF556C40BBK2-32"), Some(5600));
        assert_eq!(rated_from_part("KF432C16BB/16"), Some(3200));
        assert_eq!(rated_from_part("M323R2GA3BB0-CQKOD"), None);
        assert_eq!(rated_from_part(""), None);
    }

    #[test]
    fn board_pair_parses() {
        assert_eq!(
            parse_pair("ASUSTeK COMPUTER INC.|TUF GAMING B650E-E WIFI\r\n").unwrap(),
            ("ASUSTeK COMPUTER INC.".into(), "TUF GAMING B650E-E WIFI".into())
        );
        assert!(parse_pair("").is_err());
        assert!(parse_pair("Maker|").is_err());
    }

    /// The only test in this crate that sets BUY_CHECK_HOME.
    #[test]
    fn apply_merges_backs_up_and_refuses_unsafe_layouts() {
        let home = std::env::temp_dir().join(format!("buy-check-detect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let dir = home.join("personal");
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("BUY_CHECK_HOME", &home);
        let setup = dir.join("setup.toml");
        let original = "# mine\n[[gear]]\nname = \"PC\"\nkind = \"computer\"\nports = [\"usb-c-20gbps\"]\n";
        std::fs::write(&setup, original).unwrap();

        let done = apply(Edition::Personal, &["usb-c-10gbps".into(), "hdmi".into()]).unwrap();
        assert_eq!(done.ports, ["usb-c-10gbps", "hdmi", "usb-c-20gbps"]);
        assert_eq!(done.kept, ["usb-c-20gbps"]);
        assert_eq!(std::fs::read_to_string(&done.backup).unwrap(), original);
        let now = std::fs::read_to_string(&setup).unwrap();
        assert!(now.starts_with("# mine\n") && now.contains("ports = [\"usb-c-10gbps\", \"hdmi\", \"usb-c-20gbps\"]"));
        assert!(!dir.join("setup.toml.writing").exists());

        // A layout it can't edit safely is refused and the file is left as it was.
        let tricky = "[[gear]]\nkind = \"computer\"\nports = [\n  \"hdmi\",\n]\n";
        std::fs::write(&setup, tricky).unwrap();
        assert!(apply(Edition::Personal, &["hdmi".into()]).is_err());
        assert_eq!(std::fs::read_to_string(&setup).unwrap(), tricky);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn this_pc_reports_a_board() {
        // Runs the real local query; only checks that something sensible comes back.
        if let Ok((_, product)) = read_board() {
            assert!(!product.is_empty());
        }
    }
}
