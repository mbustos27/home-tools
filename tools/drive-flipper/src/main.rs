//! Drive Flipper's command line. The order of operations lives here; every decision is made by the library's pure modules.
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use drive_flipper::cert;
use drive_flipper::clock::{now_secs, now_utc};
use drive_flipper::grade;
use drive_flipper::protect::{self, ProtectList, norm_serial};
use drive_flipper::readpass::{self, human_duration};
use drive_flipper::safety::{self, DiskFacts, Facts, Gate};
use drive_flipper::smart::{self, SmartReport};
use drive_flipper::store::{Store, StoredSmart};
use drive_flipper::sys::{disks, smartctl, tool_letters};
use drive_flipper::{VERSION, ui, wipe};

const HELP: &str = "Drive Flipper: certify a used SSD or HDD for resale.

Usage (the drive commands need an admin terminal; smartctl cannot open disks otherwise):
  drive-flipper scan                              list attached disks by SMART model and serial (read-only)
  drive-flipper smart --disk N                    read and save SMART for disk N (read-only)
  drive-flipper smart --serial S                  same, finding the disk by its SMART serial
  drive-flipper smart --from-json FILE            save a smartctl -j -x output made elsewhere
  drive-flipper selftest --serial S [--apply]     start the drive's extended self-test (preview without --apply)
  drive-flipper readpass --serial S [--first-gb N] [--apply]
                                                  full read-only surface read (preview without --apply)
  drive-flipper wipe --serial S [--apply]         ERASE the drive: verified overwrite (preview without --apply;
                                                  with --apply you must type the serial back)
  drive-flipper certify --serial S                make certificate.json / .sha256 / .html from the saved records
  drive-flipper verify PATH                       check a certificate folder or certificate.json against its hash
  drive-flipper protect [seed [--apply]]          show the protect list, or add the drives in DEVICES.md to it
  drive-flipper ui [--port 8778]                  read-only window listing tested drives (127.0.0.1)

Records: %LOCALAPPDATA%\\drive-flipper (or DRIVE_FLIPPER_HOME). smartctl: DRIVE_FLIPPER_SMARTCTL, PATH, or the usual folders.";

struct Args {
    cmd: String,
    rest: Vec<String>,
    flags: BTreeMap<String, Option<String>>,
}

fn parse_args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let cmd = it.next().unwrap_or_else(|| "help".into());
    let mut rest = Vec::new();
    let mut flags = BTreeMap::new();
    let mut list: Vec<String> = it.collect();
    list.reverse();
    while let Some(a) = list.pop() {
        if let Some(name) = a.strip_prefix("--") {
            let takes_value = matches!(name, "disk" | "serial" | "from-json" | "first-gb" | "port");
            let value = if takes_value { Some(list.pop().ok_or(format!("--{name} needs a value"))?) } else { None };
            if !matches!(name, "disk" | "serial" | "from-json" | "first-gb" | "port" | "apply") {
                return Err(format!("unknown option --{name}"));
            }
            flags.insert(name.to_string(), value);
        } else {
            rest.push(a);
        }
    }
    Ok(Args { cmd, rest, flags })
}

impl Args {
    fn get(&self, k: &str) -> Option<&str> {
        self.flags.get(k).and_then(|v| v.as_deref())
    }
    fn has(&self, k: &str) -> bool {
        self.flags.contains_key(k)
    }
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    let r = match args.cmd.as_str() {
        "scan" => cmd_scan(),
        "smart" => cmd_smart(&args),
        "selftest" => cmd_selftest(&args),
        "readpass" => cmd_readpass(&args),
        "wipe" => cmd_wipe(&args),
        "certify" => cmd_certify(&args),
        "verify" => cmd_verify(&args),
        "protect" => cmd_protect(&args),
        "ui" => cmd_ui(&args),
        "help" | "-h" | "--help" => {
            println!("{HELP}");
            Ok(())
        }
        "--version" | "version" => {
            println!("drive-flipper {VERSION}");
            Ok(())
        }
        other => Err(format!("unknown command `{other}`\n\n{HELP}")),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(1)
        }
    }
}

fn smartctl_exe() -> Result<PathBuf, String> {
    smartctl::find().ok_or_else(|| "smartctl not found: install smartmontools, or set DRIVE_FLIPPER_SMARTCTL to smartctl.exe".to_string())
}

/// One attached disk as SMART sees it.
struct Seen {
    entry: smartctl::ScanEntry,
    report: Result<(SmartReport, String), String>,
}

fn look(exe: &PathBuf) -> Result<Vec<Seen>, String> {
    let entries = smartctl::scan(exe)?;
    Ok(entries
        .into_iter()
        .map(|e| {
            let report = match &e.open_error {
                Some(err) => Err(if err.contains("Error=5") { format!("{err} (needs an admin terminal)") } else { err.clone() }),
                None => smartctl::read(exe, &e.name, &e.dtype).and_then(|raw| smart::parse(&raw).map(|r| (r, raw)).map_err(|x| x.to_string())),
            };
            Seen { entry: e, report }
        })
        .collect())
}

/// The one disk reporting this serial, and how many did.
fn find_serial<'a>(seen: &'a [Seen], serial: &str) -> Result<(&'a Seen, usize), String> {
    let want = norm_serial(serial);
    let hits: Vec<&Seen> = seen.iter().filter(|s| s.report.as_ref().is_ok_and(|(r, _)| norm_serial(&r.serial) == want)).collect();
    let unread = seen.iter().filter(|s| s.report.is_err()).count();
    match hits.first() {
        Some(h) => Ok((h, hits.len())),
        None => Err(format!(
            "no attached disk reports serial {serial} through SMART{}",
            if unread > 0 {
                format!(" ({unread} disk(s) could not be read; run from an admin terminal and check `drive-flipper scan`)")
            } else {
                String::new()
            }
        )),
    }
}

fn summary(r: &SmartReport) -> String {
    let n = |v: Option<u64>| v.map(|x| x.to_string()).unwrap_or_else(|| "-".into());
    format!(
        "{} | {} | {} | {} | health {} | {} h | realloc {} pending {} uncorrectable {} | wear {}% | {} C",
        r.model,
        r.serial,
        r.kind.label(),
        r.capacity_bytes.map(cert::capacity_label).unwrap_or_default(),
        match r.smart_passed {
            Some(true) => "PASSED",
            Some(false) => "FAILED",
            None => "?",
        },
        n(r.power_on_hours),
        n(r.reallocated),
        n(r.pending),
        n(r.uncorrectable),
        n(r.wear_used_pct),
        r.temperature_c.map(|t| t.to_string()).unwrap_or_else(|| "-".into()),
    )
}

fn load_protect(store: &Store) -> Result<ProtectList, String> {
    let mut list = ProtectList::default();
    let file = store.protect_path();
    let devices = devices_md();
    let mut sources = 0;
    match std::fs::read_to_string(&file) {
        Ok(t) => {
            list.merge(&protect::parse_protect_file(&t)?);
            sources += 1;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{}: {e}", file.display())),
    }
    match std::fs::read_to_string(&devices) {
        Ok(t) => {
            list.merge(&protect::parse_devices_md(&t).map_err(|e| format!("{}: {e}", devices.display()))?);
            sources += 1;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{}: {e}", devices.display())),
    }
    if sources == 0 {
        return Err(format!("neither {} nor {} exists; run `drive-flipper protect seed --apply` first", file.display(), devices.display()));
    }
    Ok(list)
}

fn devices_md() -> PathBuf {
    std::env::var_os("DRIVE_FLIPPER_DEVICES_MD")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(".jbod-suite").join("DEVICES.md"))
}

fn cmd_scan() -> Result<(), String> {
    let exe = smartctl_exe()?;
    let seen = look(&exe)?;
    let facts = disks::query_disks();
    let protect = load_protect(&Store::open());
    println!("smartctl: {}", exe.display());
    for s in &seen {
        let n = s.entry.disk_number.map(|n| n.to_string()).unwrap_or_else(|| "?".into());
        match &s.report {
            Ok((r, _)) => {
                let mut tags = Vec::new();
                if let Ok(ds) = &facts
                    && let Some(d) = ds.iter().find(|d| Some(d.number) == s.entry.disk_number)
                {
                    if d.is_system || d.is_boot {
                        tags.push("SYSTEM".to_string());
                    }
                    if !d.letters.is_empty() {
                        tags.push(d.letters.iter().map(|l| format!("{l}:")).collect::<Vec<_>>().join(" "));
                    }
                }
                match &protect {
                    Ok(p) if p.reason(&r.model, &r.serial).is_some() => tags.push("PROTECTED".into()),
                    Ok(_) => {}
                    Err(_) => tags.push("protect list unreadable".into()),
                }
                println!("disk {n:>2}  {}  [{}]", summary(r), tags.join(", "));
            }
            Err(e) => println!("disk {n:>2}  {}  could not be read: {e}", s.entry.name),
        }
    }
    if let Err(e) = facts {
        println!("note: Windows' disk facts could not be read: {e}");
    }
    Ok(())
}

fn save_and_show(store: &Store, raw: &str, r: SmartReport, read_utc: String) -> Result<(), String> {
    let dir = store.save_smart(raw, &StoredSmart { read_utc, report: r.clone() }).map_err(|e| e.to_string())?;
    println!("{}", summary(&r));
    let reads = store.load_reads(&r.serial).unwrap_or_default();
    let v = grade::grade(&r, cert::pick_read(&reads));
    println!("grade if certified now: {}", v.grade.label());
    for reason in &v.reasons {
        println!("  {reason}");
    }
    println!("saved to {}", dir.display());
    Ok(())
}

fn cmd_smart(a: &Args) -> Result<(), String> {
    let store = Store::open();
    if let Some(file) = a.get("from-json") {
        let raw = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
        let r = smart::parse(&raw).map_err(|e| e.to_string())?;
        return save_and_show(&store, &raw, r, now_utc());
    }
    let exe = smartctl_exe()?;
    let entries = smartctl::scan(&exe)?;
    let entry = if let Some(n) = a.get("disk") {
        let n: u32 = n.parse().map_err(|_| format!("--disk {n}: not a number"))?;
        entries.into_iter().find(|e| e.disk_number == Some(n)).ok_or(format!("smartctl does not list disk {n}"))?
    } else if let Some(serial) = a.get("serial") {
        let seen = look(&exe)?;
        let (hit, _) = find_serial(&seen, serial)?;
        hit.entry.clone()
    } else {
        return Err("smart needs --disk N, --serial S or --from-json FILE".into());
    };
    if let Some(e) = &entry.open_error {
        return Err(format!("{}: {e} (run from an admin terminal)", entry.name));
    }
    let raw = smartctl::read(&exe, &entry.name, &entry.dtype)?;
    let r = smart::parse(&raw).map_err(|e| e.to_string())?;
    save_and_show(&store, &raw, r, now_utc())
}

fn cmd_selftest(a: &Args) -> Result<(), String> {
    let serial = a.get("serial").ok_or("selftest needs --serial S")?;
    let exe = smartctl_exe()?;
    let seen = look(&exe)?;
    let (hit, _) = find_serial(&seen, serial)?;
    let (r, _) = hit.report.as_ref().map_err(String::clone)?;
    println!("Drive: {}", summary(r));
    if let Some(left) = r.self_test_running_remaining_pct {
        return Err(format!("a self-test is already running ({left}% left); check later with `drive-flipper smart --serial {serial}`"));
    }
    if !a.has("apply") {
        println!(
            "Preview: would start the drive's EXTENDED self-test on disk {:?} ({}). It runs inside the drive and only reads;",
            hit.entry.disk_number, hit.entry.name
        );
        println!("it takes minutes on an SSD and hours on an HDD. Keep the drive powered. Run again with --apply to start it.");
        return Ok(());
    }
    let said = smartctl::start_long_test(&exe, &hit.entry.name, &hit.entry.dtype)?;
    println!("{}", said.lines().filter(|l| l.contains("test") || l.contains("Test")).collect::<Vec<_>>().join("\n"));
    println!("Started. Read the result later with `drive-flipper smart --serial {serial}`.");
    Ok(())
}

fn progress_printer(label: &'static str) -> impl FnMut(u64, u64) {
    let start = Instant::now();
    let mut last = Instant::now() - std::time::Duration::from_secs(10);
    move |done, total| {
        if last.elapsed().as_secs() < 2 && done < total {
            return;
        }
        last = Instant::now();
        let secs = start.elapsed().as_secs().max(1);
        let speed = done / secs / 1_000_000;
        let eta = ((total - done) * secs).checked_div(done).unwrap_or(0);
        eprint!(
            "\r{label}: {:>3}%  {} / {} GB  {speed} MB/s  {} left      ",
            done * 100 / total.max(1),
            done / 1_000_000_000,
            total / 1_000_000_000,
            human_duration(eta)
        );
        let _ = std::io::stderr().flush();
        if done >= total {
            eprintln!();
        }
    }
}

#[cfg(windows)]
fn cmd_readpass(a: &Args) -> Result<(), String> {
    use drive_flipper::runner::{ReadJob, Sizes, read_pass};
    use drive_flipper::sys::rawdisk;
    let serial = a.get("serial").ok_or("readpass needs --serial S")?;
    let limit = a.get("first-gb").map(|g| g.parse::<u64>().map(|g| g * 1_000_000_000).map_err(|_| format!("--first-gb {g}: not a number"))).transpose()?;
    let exe = smartctl_exe()?;
    let seen = look(&exe)?;
    let (hit, count) = find_serial(&seen, serial)?;
    if count != 1 {
        return Err(format!("{count} disks report serial {serial}; refusing to guess which to read"));
    }
    let (r, _) = hit.report.as_ref().map_err(String::clone)?;
    let n = hit.entry.disk_number.ok_or("smartctl gave no disk number for this drive")?;
    let total = r.capacity_bytes.unwrap_or(0);
    let bytes = limit.map_or(total, |l| l.min(total));
    println!("Drive: {}", summary(r));
    println!(
        "Plan: read {} of disk {n} ({}), read-only, about {}.",
        if limit.is_some() { format!("the first {} GB", bytes / 1_000_000_000) } else { "every byte".into() },
        hit.entry.name,
        human_duration(readpass::estimate_secs(bytes, r.kind.is_ssd(), r.kind == smart::DriveKind::Nvme))
    );
    if !a.has("apply") {
        println!("Preview only. Run again with --apply to start the read.");
        return Ok(());
    }
    let disk = rawdisk::open_read(n).map_err(|e| format!("could not open disk {n} for reading: {e} (admin terminal?)"))?;
    if r.capacity_bytes.is_some_and(|c| c != disk.len) {
        return Err(format!("disk {n} is {} bytes but SMART says {} bytes; the disk number may have moved, stopping", disk.len, total));
    }
    let mut buf = rawdisk::AlignedBuf::new(readpass::CHUNK as usize);
    let res = read_pass(
        &disk,
        ReadJob { serial: &r.serial, total: disk.len, limit, z: Sizes::real(disk.sector) },
        &mut buf,
        &mut progress_printer("reading"),
        &now_utc,
    );
    let p = Store::open().save_read(&res).map_err(|e| e.to_string())?;
    println!(
        "Read pass {:?}: {} of {} bytes, {} unreadable range(s), {} slow spot(s), avg {} MB/s (min {}, max {}), {}.",
        res.status,
        res.bytes_read,
        res.bytes_total,
        res.bad.len(),
        res.slow_chunks,
        res.avg_mb_s,
        res.min_mb_s,
        res.max_mb_s,
        human_duration(res.duration_secs)
    );
    if let Some(why) = &res.stop_reason {
        println!("Stopped: {why}");
    }
    println!("saved to {}", p.display());
    Ok(())
}

#[cfg(not(windows))]
fn cmd_readpass(_: &Args) -> Result<(), String> {
    Err("the surface read is only built for Windows".into())
}

/// Ask for the serial on the terminal. Closed input is None (= no).
fn ask(prompt: &str) -> Option<String> {
    print!("{prompt}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line),
    }
}

/// Everything the wipe's rules need, gathered fresh. Called before the serial prompt and again after it, so a wait at the prompt cannot leave stale facts.
#[cfg(windows)]
struct WipeCheck {
    entry: smartctl::ScanEntry,
    report: SmartReport,
    disk: Option<DiskFacts>,
    refusals: Vec<safety::Refusal>,
    unread: Vec<String>,
}

#[cfg(windows)]
fn wipe_check(exe: &PathBuf, store: &Store, serial: &str) -> Result<WipeCheck, String> {
    let seen = look(exe)?;
    let (hit, count) = find_serial(&seen, serial)?;
    let (r, _) = hit.report.as_ref().map_err(String::clone)?;
    let unread = seen.iter().filter(|s| s.report.is_err()).map(|s| s.entry.name.clone()).collect();
    let all = disks::query_disks();
    let disk: Result<DiskFacts, String> = match (&all, hit.entry.disk_number) {
        (Ok(list), Some(n)) => list.iter().find(|d| d.number == n).cloned().ok_or(format!("Windows does not list disk {n}")),
        (Err(e), _) => Err(e.clone()),
        (_, None) => Err("smartctl gave no disk number".into()),
    };
    let bitlocker = disks::query_bitlocker();
    let protect = load_protect(store);
    let exe_path = std::env::current_exe().unwrap_or_default();
    let letters = tool_letters(&[exe_path, store.root.clone(), std::env::current_dir().unwrap_or_default()]);
    let empty: Vec<DiskFacts> = Vec::new();
    let refusals = safety::refusals(&Facts {
        asked_serial: serial,
        smart_model: &r.model,
        smart_serial: &r.serial,
        disks_with_serial: count,
        disk: disk.as_ref().map_err(String::clone),
        all_disks: all.as_deref().unwrap_or(&empty),
        bitlocker: bitlocker.as_deref().map_err(String::clone),
        protect: protect.as_ref().map_err(String::clone),
        tool_letters: &letters,
    });
    Ok(WipeCheck { entry: hit.entry.clone(), report: r.clone(), disk: disk.ok(), refusals, unread })
}

#[cfg(windows)]
fn cmd_wipe(a: &Args) -> Result<(), String> {
    use drive_flipper::runner::{Sizes, overwrite, verify};
    use drive_flipper::sys::rawdisk;
    use drive_flipper::wipe::{WipeRecord, WipeStatus};
    let serial = a.get("serial").ok_or("wipe needs --serial S (the serial the drive reports through SMART; see `drive-flipper scan`)")?;
    let store = Store::open();
    let exe = smartctl_exe()?;
    let first = wipe_check(&exe, &store, serial)?;
    let r = &first.report;
    println!("Drive: {}", summary(r));
    if !first.refusals.is_empty() {
        println!("REFUSED. This drive will not be wiped:");
        for x in &first.refusals {
            println!("  - {x}");
        }
        return Err("wipe refused".into());
    }
    let d = first.disk.clone().ok_or("no disk facts (checked by the rules)")?;
    let p = wipe::plan(r);
    println!("Target: disk {} ({}), {} bytes, letters {:?}", d.number, first.entry.name, d.size_bytes, d.letters);
    println!("Method: {}", p.method);
    for n in &p.notes {
        println!("  note: {n}");
    }
    if !first.unread.is_empty() {
        println!("  note: these disks could not be read and were not compared: {}", first.unread.join(", "));
    }
    let secs = readpass::estimate_secs(d.size_bytes, r.kind.is_ssd(), r.kind == smart::DriveKind::Nvme) * 2;
    println!("Everything on this drive will be destroyed. Write + read-back takes about {}.", human_duration(secs));
    let typed = if a.has("apply") { ask(&format!("Type the serial {} exactly to erase it (anything else stops): ", r.serial)) } else { None };
    match safety::gate(a.has("apply"), &r.serial, typed.as_deref()) {
        Gate::Preview => {
            println!("Preview only: nothing was written. Run again with --apply to be asked for the serial.");
            return Ok(());
        }
        Gate::Mismatch => return Err("the typed text was not the serial: nothing was written".into()),
        Gate::Go => {}
    }
    // every rule again: the prompt may have waited for a long time, and the dock may have moved things
    let second = wipe_check(&exe, &store, serial)?;
    if !second.refusals.is_empty() {
        let why: Vec<String> = second.refusals.iter().map(|x| x.to_string()).collect();
        return Err(format!("refused on the second check: {}. Nothing was written.", why.join("; ")));
    }
    if second.entry != first.entry || second.disk.as_ref() != Some(&d) {
        return Err("the disk's number, name or volumes changed while waiting; nothing was written. Run the wipe again.".into());
    }
    // open first: the handle stays bound to that device even if the numbering changes afterwards; then prove through SMART that it is the drive
    let dev = rawdisk::open_write(d.number).map_err(|e| format!("could not open disk {} for writing: {e}", d.number))?;
    let again = smartctl::read(&exe, &first.entry.name, &first.entry.dtype).and_then(|raw| smart::parse(&raw).map_err(|e| e.to_string()))?;
    if norm_serial(&again.serial) != norm_serial(&r.serial) || again.model != r.model {
        return Err(format!("disk {} now reports {} {}; it moved. Nothing was written.", d.number, again.model, again.serial));
    }
    match again.capacity_bytes {
        Some(c) if c == dev.len && c == d.size_bytes => {}
        other => {
            return Err(format!(
                "the open disk is {} bytes, SMART says {:?}, Windows said {}: they must all agree. Nothing was written.",
                dev.len, other, d.size_bytes
            ));
        }
    }
    let _locks = rawdisk::lock_volumes(&d.access_paths).map_err(|e| format!("{e}. Nothing was written."))?;
    let seed = now_secs() ^ (u64::from(std::process::id()) << 32) ^ 0x5DEE_CE66_D1CE_B00Cu64;
    let started = now_utc();
    let wall = Instant::now();
    let z = Sizes::real(dev.sector);
    let mut buf = rawdisk::AlignedBuf::new(readpass::CHUNK as usize);
    let w = overwrite(&dev, dev.len, seed, z, &mut buf, &mut progress_printer("writing"));
    let v = if w.stop.is_none() { verify(&dev, dev.len, seed, z, &mut buf, &mut progress_printer("checking")) } else { Default::default() };
    let total = dev.len / dev.sector * dev.sector;
    let stop = w.stop.clone().or(v.stop.clone());
    let rec = WipeRecord {
        serial: r.serial.clone(),
        model: r.model.clone(),
        method: p.method,
        notes: p.notes,
        seed,
        status: if stop.is_some() { WipeStatus::Stopped } else { WipeStatus::Complete },
        stop_reason: stop,
        bytes_total: total,
        bytes_written: w.bytes_ok,
        bytes_verified: v.bytes_ok,
        write_errors: w.bad,
        mismatches: v.bad,
        started_utc: started,
        finished_utc: now_utc(),
        duration_secs: wall.elapsed().as_secs(),
    };
    let path = store.save_wipe(&rec).map_err(|e| e.to_string())?;
    println!(
        "Wipe {}: {} of {} bytes written, {} read back equal, {} write error range(s), {} mismatch range(s), {}.",
        if rec.verified() { "VERIFIED" } else { "NOT verified" },
        rec.bytes_written,
        rec.bytes_total,
        rec.bytes_verified,
        rec.write_errors.len(),
        rec.mismatches.len(),
        human_duration(rec.duration_secs)
    );
    if let Some(why) = &rec.stop_reason {
        println!("Stopped: {why}");
    }
    println!("saved to {}", path.display());
    Ok(())
}

#[cfg(not(windows))]
fn cmd_wipe(_: &Args) -> Result<(), String> {
    Err("the wipe is only built for Windows".into())
}

fn cmd_certify(a: &Args) -> Result<(), String> {
    let serial = a.get("serial").ok_or("certify needs --serial S")?;
    let store = Store::open();
    let s = store
        .load_smart(serial)
        .map_err(|e| e.to_string())?
        .ok_or(format!("no SMART record for {serial}; run `drive-flipper smart --serial {serial}` first"))?;
    let reads = store.load_reads(serial).map_err(|e| e.to_string())?;
    let wipes = store.load_wipes(serial).map_err(|e| e.to_string())?;
    let c = cert::build_from_runs(&s.report, &s.read_utc, &reads, &wipes, &now_utc(), VERSION).map_err(|m| m.0)?;
    let (dir, hash) = store.write_cert(&c).map_err(|e| e.to_string())?;
    println!("Grade {}: {}", c.grade.letter, c.grade.meaning);
    for r in &c.grade.reasons {
        println!("  {r}");
    }
    for n in &c.notes {
        println!("  note: {n}");
    }
    println!("Surface read: {} · Wipe: {}", c.read_pass.result, c.wipe.result);
    println!("SHA-256 {hash}");
    println!("{}", dir.join("certificate.html").display());
    Ok(())
}

fn cmd_verify(a: &Args) -> Result<(), String> {
    let p = PathBuf::from(a.rest.first().ok_or("verify needs a certificate folder or certificate.json")?);
    let dir: &Path = if p.is_dir() { &p } else { p.parent().unwrap_or(Path::new(".")) };
    let json = std::fs::read(dir.join("certificate.json")).map_err(|e| format!("{}: {e}", dir.join("certificate.json").display()))?;
    let sha = std::fs::read_to_string(dir.join("certificate.sha256")).ok();
    let html = std::fs::read_to_string(dir.join("certificate.html")).ok();
    let c = cert::check(&json, sha.as_deref(), html.as_deref());
    println!("certificate.json SHA-256: {}", c.computed);
    println!("certificate.sha256 says:  {}", c.sha_file.as_deref().unwrap_or("(missing)"));
    println!("certificate.html says:    {}", c.html.as_deref().unwrap_or("(missing)"));
    println!("card rebuilt from JSON:   {}", if c.card_matches { "identical" } else { "DIFFERENT (the card was edited, or is missing)" });
    if c.ok() {
        println!("OK: the card and the JSON match, and the JSON is unchanged.");
        Ok(())
    } else {
        Err("MISMATCH: the JSON was changed, or the files are not from the same certificate".into())
    }
}

fn cmd_protect(a: &Args) -> Result<(), String> {
    let store = Store::open();
    let file = store.protect_path();
    if a.rest.first().map(String::as_str) == Some("seed") {
        let devices = devices_md();
        let from = protect::parse_devices_md(&std::fs::read_to_string(&devices).map_err(|e| format!("{}: {e}", devices.display()))?)?;
        let existing = match std::fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        let list = protect::parse_protect_file(&existing)?;
        let (text, added) = protect::seed_text(&existing, &list, &from);
        let new_lines: Vec<&str> = text.lines().skip(existing.lines().count()).collect();
        if added == 0 {
            println!("{} already has every drive in {}.", file.display(), devices.display());
            return Ok(());
        }
        println!("{} entr(ies) from {} to add to {}:", added, devices.display(), file.display());
        for l in new_lines.iter().filter(|l| !l.starts_with('#')) {
            println!("  + {l}");
        }
        if !a.has("apply") {
            println!("Preview only. Run `drive-flipper protect seed --apply` to write them.");
            return Ok(());
        }
        drive_flipper::store::write_atomic(&file, text.as_bytes()).map_err(|e| e.to_string())?;
        println!("written.");
        return Ok(());
    }
    let list = load_protect(&store)?;
    println!("Protected serials ({}):", list.serials.len());
    for (s, why) in &list.serials {
        println!("  {s}  {why}");
    }
    println!("Protected models ({}):", list.models.len());
    for (m, why) in &list.models {
        println!("  {m}  {why}");
    }
    Ok(())
}

fn cmd_ui(a: &Args) -> Result<(), String> {
    let port: u16 = a.get("port").map(|p| p.parse().map_err(|_| format!("--port {p}: not a port"))).transpose()?.unwrap_or(ui::DEFAULT_PORT);
    let (server, port) = ui::bind(port)?;
    let store = Store::open();
    println!("Drive Flipper window: http://127.0.0.1:{port}/  (read-only; Ctrl+C to stop)");
    println!("records: {}", store.root.display());
    ui::serve(server, port, store.root);
    Ok(())
}
