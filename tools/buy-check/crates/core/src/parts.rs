//! "Fits inside my PC": memory, M.2 drives, graphics cards and internal SATA drives
//! against your board's published specs and what `detect` found installed, plus
//! Bluetooth for wireless keyboards, mice and headsets.

use crate::boards::{self, Board};
use crate::model::{Hardware, Item, Setup};
use crate::rules::{Level, Outcome};

pub(crate) const PERIPHERALS: &[&str] = &["keyboard", "mouse", "webcam", "headset", "usb-hub", "game-controller"];

pub(crate) fn check(item: &Item, setup: &Setup, out: &mut Outcome) {
    let category = item.category.as_deref().unwrap_or("").trim().to_ascii_lowercase();
    match category.as_str() {
        "ram" => with_board(setup, out, |hw, b, out| ram(item, hw, b, out)),
        "m2-ssd" => with_board(setup, out, |hw, b, out| m2(item, hw, b, out)),
        "gpu" => gpu(item, setup, out),
        "internal-drive" => {
            if let (Some(hw), Some(b)) = (setup.hardware.as_ref(), board(setup)) {
                if let Some(ports) = b.sata_ports {
                    let used = hw.sata.len() as u32;
                    out.push(
                        if used >= ports { Level::Caution } else { Level::Ok },
                        format!("Your board has {ports} SATA ports and {used} {} in use.", if used == 1 { "is" } else { "are" }),
                    );
                }
            }
        }
        c if PERIPHERALS.contains(&c) => wireless(item, setup, out),
        _ => {}
    }
}

fn board(setup: &Setup) -> Option<Board> {
    let hw = setup.hardware.as_ref()?;
    // Boards you've added yourself (boards.toml in the data folder) count too.
    let user = crate::edition::base_dir().ok().and_then(|b| std::fs::read_to_string(b.join("boards.toml")).ok());
    let table = boards::load(user.as_deref()).or_else(|_| boards::load(None)).ok()?;
    boards::find(&table, &hw.board).cloned()
}

/// Runs `f` when both the detected hardware and the board's specs are known,
/// otherwise says what's missing.
fn with_board(setup: &Setup, out: &mut Outcome, f: impl FnOnce(&Hardware, &Board, &mut Outcome)) {
    let Some(hw) = setup.hardware.as_ref() else {
        out.push(Level::Question, "Use \"Detect from this PC\" (My gear tab) so the check knows your board and what's installed.");
        return;
    };
    match board(setup) {
        Some(b) => f(hw, &b, out),
        None => out.push(Level::Question, format!("Your board ({}) isn't in the boards table yet, so fit inside the PC can't be checked.", hw.board)),
    }
}

fn eq(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

fn ram(item: &Item, hw: &Hardware, b: &Board, out: &mut Outcome) {
    let Some(mem) = &b.memory else {
        out.push(Level::Question, "The boards table has no memory specs for your board.");
        return;
    };
    let kind = mem.kind.to_uppercase();
    match item.memory_type.as_deref() {
        Some(t) if !eq(t, &mem.kind) => {
            out.push(Level::Blocker, format!("This is {} memory; your board takes {kind}.", t.to_uppercase()));
            return;
        }
        Some(_) => out.push(Level::Ok, format!("{kind} fits your board.")),
        None => out.push(Level::Question, format!("The listing doesn't say DDR4 or DDR5; your board takes {kind}.")),
    }
    if let Some(form) = item.memory_form.as_deref() {
        if !eq(form, &mem.form) {
            let (it, slots) = if eq(form, "so-dimm") { ("laptop memory (SO-DIMM)", "desktop slots") } else { ("desktop memory (DIMM)", "laptop slots (SO-DIMM)") };
            out.push(Level::Blocker, format!("This is {it}; your board has {slots}."));
            return;
        }
    }

    let installed = hw.ram.len() as u32;
    let installed_gb: u32 = hw.ram.iter().map(|r| r.capacity_gb).sum();
    let free = mem.slots.saturating_sub(installed);
    match (item.modules, item.module_gb) {
        (Some(n), Some(gb)) => {
            let kit_gb = n.saturating_mul(gb);
            if n > mem.slots {
                out.push(Level::Blocker, format!("The kit has {n} sticks; your board has {} slots.", mem.slots));
                return;
            }
            let (total, filled) = if n > free {
                out.push(
                    Level::Caution,
                    format!(
                        "Your board has {} slots and {installed} are in use ({installed_gb} GB): you'd take your current memory out to fit this kit.",
                        mem.slots
                    ),
                );
                (kit_gb, n)
            } else {
                if installed > 0 {
                    out.push(
                        Level::Caution,
                        format!(
                            "Added to your current {installed_gb} GB, that's {} GB, but mixing kits can be unstable. A single matched kit is the safe choice.",
                            installed_gb + kit_gb
                        ),
                    );
                } else {
                    out.push(Level::Ok, format!("Fits in your {free} free slots."));
                }
                (installed_gb + kit_gb, installed + n)
            };
            if total > mem.max_gb {
                out.push(Level::Blocker, format!("That's {total} GB; your board takes up to {} GB.", mem.max_gb));
            }
            if filled == 4 && eq(&mem.kind, "ddr5") {
                out.push(Level::Caution, "With all 4 slots filled, DDR5 usually has to run well below its rated speed. Two sticks run faster.");
            }
        }
        _ => out.push(Level::Question, "The listing doesn't say how many sticks are in the kit or how big each is."),
    }

    if let Some(speed) = item.speed_mts {
        if speed > mem.max_mts {
            out.push(Level::Caution, format!("Rated for {speed} MT/s; your board lists up to {} MT/s.", mem.max_mts));
        }
        let base = if eq(&mem.kind, "ddr5") { 4800 } else { 3200 };
        if speed > base {
            match hw.memory_below_rated() {
                Some((now, rated)) => out.push(
                    Level::Caution,
                    format!(
                        "It only runs at {speed} MT/s with EXPO turned on in the BIOS. Your current memory is rated {rated} but runs at {now}, so EXPO looks off."
                    ),
                ),
                None => out.push(Level::Ok, format!("Runs at {speed} MT/s with EXPO (or XMP) on in the BIOS.")),
            }
        }
    }
}

fn m2(item: &Item, hw: &Hardware, b: &Board, out: &mut Outcome) {
    if b.m2.is_empty() {
        out.push(Level::Question, "The boards table has no M.2 slot specs for your board.");
        return;
    }
    if item.bay_interface.as_deref().is_some_and(|i| eq(i, "sata")) {
        if b.m2.iter().all(|s| s.sata == Some(false)) {
            out.push(Level::Blocker, "This is an M.2 SATA drive; your board's M.2 slots are NVMe only.");
            return;
        } else if !b.m2.iter().any(|s| s.sata == Some(true)) {
            out.push(Level::Caution, "This is an M.2 SATA drive; your board's spec lists its M.2 slots as PCIe (NVMe). Check the manual before buying.");
        }
    }
    let fits: Vec<_> = match item.m2_length {
        Some(len) => {
            let f: Vec<_> = b.m2.iter().filter(|s| s.lengths.contains(&len)).collect();
            if f.is_empty() {
                let all: Vec<String> = b.m2.iter().flat_map(|s| s.lengths.iter().map(|l| l.to_string())).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
                out.push(Level::Blocker, format!("{len} drives don't fit your M.2 slots (they take {}).", all.join(", ")));
                return;
            }
            if f.len() < b.m2.len() {
                out.push(Level::Ok, format!("A {len} drive fits {}.", f.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(" or ")));
            }
            f
        }
        None => b.m2.iter().collect(),
    };
    let used = hw.nvme.len();
    let total = b.m2.len();
    if used >= total {
        out.push(Level::Caution, format!("All {total} M.2 slots are in use: you'd swap out a drive."));
    } else {
        out.push(Level::Ok, format!("{} of your {total} M.2 slots are free.", total - used));
    }
    if let Some(gen) = item.pcie_gen {
        let best = fits.iter().map(|s| s.gen_for(&hw.cpu)).max().unwrap_or(0);
        let fastest: Vec<_> = fits.iter().filter(|s| s.gen_for(&hw.cpu) == best).collect();
        if gen > best {
            out.push(Level::Caution, format!("A PCIe {gen} drive; your fastest M.2 slot for it is PCIe {best}, so it runs at PCIe {best} speed."));
        } else if gen == best && fastest.len() == 1 && used > 0 {
            out.push(
                Level::Question,
                format!(
                    "Only {} runs PCIe {gen}. If your current drive is in it, this one runs at PCIe {} speed in another slot (still fast).",
                    fastest[0].name,
                    gen.saturating_sub(1).max(3)
                ),
            );
        } else {
            out.push(Level::Ok, format!("Runs at full PCIe {gen} speed."));
        }
    }
}

fn gpu(item: &Item, setup: &Setup, out: &mut Outcome) {
    if let Some(slot) = board(setup).and_then(|b| b.pcie_x16.first().cloned()) {
        out.push(Level::Ok, format!("Fits your board's PCIe {} x16 slot.", slot.gen));
        if item.pcie_gen.is_some_and(|g| g > slot.gen) {
            out.push(Level::Caution, format!("A PCIe {} card in a PCIe {} slot runs a little slower (rarely noticeable).", item.pcie_gen.unwrap_or(0), slot.gen));
        }
    }
    if let Some(hw) = &setup.hardware {
        let have = hw.discrete_gpus();
        if !have.is_empty() {
            out.push(Level::Caution, format!("You already have {}; this would replace it.", have.join(", ")));
        }
    }
    let psu = setup.gear.iter().find(|g| g.kind.eq_ignore_ascii_case("psu")).and_then(|g| g.watts);
    match (item.psu_watts, psu) {
        (Some(need), Some(have)) if need > have => {
            out.push(Level::Blocker, format!("The maker recommends a {need} W power supply; yours is {have} W."))
        }
        (Some(need), Some(have)) => out.push(Level::Ok, format!("Your {have} W power supply covers the recommended {need} W.")),
        (Some(need), None) => out.push(
            Level::Question,
            format!("The maker recommends a {need} W power supply. Add yours to setup.toml (kind = \"psu\", watts = …) to check it."),
        ),
        (None, _) => out.push(Level::Question, "The listing doesn't give a recommended power supply size."),
    }
    let case = setup.gear.iter().find(|g| g.kind.eq_ignore_ascii_case("case")).and_then(|g| g.max_gpu_mm);
    match (item.length_mm, case) {
        (Some(len), Some(max)) if len > max => out.push(Level::Blocker, format!("The card is {len} mm long; your case fits up to {max} mm.")),
        (Some(len), Some(max)) => out.push(Level::Ok, format!("At {len} mm it fits your case (up to {max} mm).")),
        (Some(len), None) => out.push(
            Level::Question,
            format!("The card is {len} mm long. Add your case to setup.toml (kind = \"case\", max_gpu_mm = …) to check it fits."),
        ),
        (None, _) => out.push(Level::Question, "The listing doesn't give the card's length; check it against your case."),
    }
}

fn wireless(item: &Item, setup: &Setup, out: &mut Outcome) {
    let Some(w) = item.wireless.as_deref().map(str::to_ascii_lowercase) else {
        return;
    };
    if w == "bluetooth" || w == "both" {
        // What `detect` found wins over the board's spec sheet (the module can be missing or off).
        let version = board(setup).and_then(|b| b.bluetooth);
        let bt = match &setup.hardware {
            Some(h) => h.bluetooth,
            None => version.is_some(),
        };
        if bt {
            out.push(Level::Ok, format!("Your PC has Bluetooth{}.", version.map(|v| format!(" {v}")).unwrap_or_default()));
        } else if setup.hardware.is_some() {
            let level = if w == "both" { Level::Ok } else { Level::Caution };
            let text = if w == "both" {
                "Your PC shows no Bluetooth; use its USB receiver instead."
            } else {
                "It connects by Bluetooth and your PC doesn't show any; you'd need a Bluetooth adapter."
            };
            out.push(level, text);
        }
    }
    if w == "receiver" {
        let usb_a = setup
            .gear
            .iter()
            .filter(|g| g.kind.eq_ignore_ascii_case("computer"))
            .flat_map(|g| g.ports.iter())
            .any(|p| p.to_ascii_lowercase().starts_with("usb-a"));
        if usb_a {
            out.push(Level::Ok, "Uses its own USB receiver, which plugs into one of your USB-A ports.");
        } else {
            out.push(Level::Question, "It uses its own USB receiver (usually USB-A); your setup lists no USB-A port.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ledger::Ledger;
    use crate::model::{Gear, RamStick};
    use crate::Edition;

    fn hw() -> Hardware {
        let stick = |slot: &str| RamStick {
            slot: slot.into(),
            capacity_gb: 16,
            memory_type: Some("ddr5".into()),
            speed_mts: Some(4800),
            rated_mts: Some(6000),
            part: "CMK32GX5M2B6000C36".into(),
        };
        Hardware {
            board: "TUF GAMING B650E-E WIFI".into(),
            cpu: "AMD Ryzen 5 7600 6-Core Processor".into(),
            ram: vec![stick("A"), stick("B")],
            nvme: vec!["990 EVO Plus".into()],
            sata: vec!["870 EVO".into()],
            gpus: vec!["AMD Radeon RX 7700 XT".into(), "AMD Radeon(TM) Graphics".into()],
            bluetooth: true,
            read_on: "2026-10-25".into(),
        }
    }

    fn setup(extra: Vec<Gear>) -> Setup {
        let mut gear = vec![Gear { name: "PC".into(), kind: "computer".into(), qty: 1, ports: vec!["usb-a-5gbps".into(), "usb-c-10gbps".into()], ..Default::default() }];
        gear.extend(extra);
        Setup { gear, policy: None, hardware: Some(hw()), hardware_error: None }
    }

    fn run(item: &Item, s: &Setup) -> Outcome {
        crate::rules::check(Edition::Personal, item, s, &Ledger::default())
    }

    fn has(out: &Outcome, lvl: Level, s: &str) -> bool {
        out.findings.iter().any(|f| f.level == lvl && f.text.contains(s))
    }

    fn ram_item(kind: &str, n: u32, gb: u32, speed: u32) -> Item {
        Item {
            title: "kit".into(),
            category: Some("ram".into()),
            memory_type: Some(kind.into()),
            modules: Some(n),
            module_gb: Some(gb),
            speed_mts: Some(speed),
            price: Some(100.0),
            shipping: Some(0.0),
            condition: Some("new".into()),
            seller: Some("Amazon.com".into()),
            ..Default::default()
        }
    }

    #[test]
    fn memory_type_and_form() {
        assert!(has(&run(&ram_item("ddr4", 2, 16, 3200), &setup(vec![])), Level::Blocker, "your board takes DDR5"));
        let mut laptop = ram_item("ddr5", 2, 16, 5600);
        laptop.memory_form = Some("so-dimm".into());
        assert!(has(&run(&laptop, &setup(vec![])), Level::Blocker, "laptop memory"));
    }

    #[test]
    fn memory_slots_mixing_four_sticks_and_expo() {
        // 2 more sticks into the 2 free slots: fits, but mixing and 4-stick cautions, and EXPO is off.
        let out = run(&ram_item("ddr5", 2, 16, 6000), &setup(vec![]));
        assert!(has(&out, Level::Caution, "mixing kits"));
        assert!(has(&out, Level::Caution, "all 4 slots filled"));
        assert!(has(&out, Level::Caution, "EXPO looks off"));
        assert!(!out.has_blocker());
        // A 4-stick kit can't go in beside the current two: replace them.
        let out = run(&ram_item("ddr5", 4, 32, 6000), &setup(vec![]));
        assert!(has(&out, Level::Caution, "take your current memory out"));
        // Over the board's maximum.
        let out = run(&ram_item("ddr5", 4, 96, 6000), &setup(vec![]));
        assert!(has(&out, Level::Blocker, "up to 256 GB"));
    }

    fn m2_item(len: u32, gen: u8) -> Item {
        Item { title: "ssd".into(), category: Some("m2-ssd".into()), m2_length: Some(len), pcie_gen: Some(gen), bay_interface: Some("nvme".into()), ..Default::default() }
    }

    #[test]
    fn m2_length_free_slots_and_speed() {
        let s = setup(vec![]);
        let out = run(&m2_item(2280, 4), &s);
        assert!(has(&out, Level::Ok, "2 of your 3 M.2 slots are free"));
        assert!(has(&out, Level::Ok, "full PCIe 4 speed"));
        assert!(has(&run(&m2_item(22110, 4), &s), Level::Ok, "fits M.2_3"));
        assert!(has(&run(&m2_item(2230, 4), &s), Level::Blocker, "don't fit your M.2 slots"));
        // Gen 5: only M.2_1, which may hold the current drive.
        assert!(has(&run(&m2_item(2280, 5), &s), Level::Question, "Only M.2_1 runs PCIe 5"));
        // An M.2 SATA drive: spec doesn't say, so caution.
        let mut sata = m2_item(2280, 3);
        sata.bay_interface = Some("sata".into());
        assert!(has(&run(&sata, &s), Level::Caution, "M.2 SATA"));
    }

    #[test]
    fn ryzen_8000_slows_the_first_slot() {
        let mut s = setup(vec![]);
        s.hardware.as_mut().unwrap().cpu = "AMD Ryzen 7 8700G".into();
        assert!(has(&run(&m2_item(2280, 5), &s), Level::Caution, "runs at PCIe 4 speed"));
    }

    #[test]
    fn graphics_cards() {
        let card = |watts: Option<u32>, len: Option<u32>| Item { title: "gpu".into(), category: Some("gpu".into()), psu_watts: watts, length_mm: len, ..Default::default() };
        let out = run(&card(Some(850), Some(340)), &setup(vec![]));
        assert!(has(&out, Level::Caution, "already have AMD Radeon RX 7700 XT"));
        assert!(has(&out, Level::Question, "Add yours to setup.toml"));
        assert!(has(&out, Level::Ok, "PCIe 5 x16"));
        let psu = Gear { name: "PSU".into(), kind: "psu".into(), qty: 1, watts: Some(750), ..Default::default() };
        let case = Gear { name: "Case".into(), kind: "case".into(), qty: 1, max_gpu_mm: Some(330), ..Default::default() };
        let out = run(&card(Some(850), Some(340)), &setup(vec![psu, case]));
        assert!(has(&out, Level::Blocker, "850 W power supply; yours is 750 W"));
        assert!(has(&out, Level::Blocker, "fits up to 330 mm"));
    }

    #[test]
    fn bluetooth_and_receivers() {
        let kb = |w: &str| Item { title: "kb".into(), category: Some("keyboard".into()), wireless: Some(w.into()), ..Default::default() };
        assert!(has(&run(&kb("bluetooth"), &setup(vec![])), Level::Ok, "Bluetooth 5.3"));
        let mut no_bt = setup(vec![]);
        no_bt.hardware.as_mut().unwrap().bluetooth = false;
        assert!(has(&run(&kb("bluetooth"), &no_bt), Level::Caution, "Bluetooth adapter"));
        assert!(has(&run(&kb("receiver"), &setup(vec![])), Level::Ok, "USB receiver"));
        // A wireless keyboard isn't asked for its connection.
        assert!(!run(&kb("receiver"), &setup(vec![])).findings.iter().any(|f| f.text.contains("connection")));
    }

    #[test]
    fn without_detect_it_says_so() {
        let mut s = setup(vec![]);
        s.hardware = None;
        assert!(has(&run(&ram_item("ddr5", 2, 16, 6000), &s), Level::Question, "Detect from this PC"));
    }
}
