use space_hunter::caches;
use space_hunter::drives::{self, Target};
use space_hunter::kinds::Ctx;
use space_hunter::report::{self, DriveScan};
use space_hunter::{filegraph, fmt, ui};
use std::process::ExitCode;

const HELP: &str = "space-hunter: finds what is using space on a drive. It never deletes, and only
`move --yes` and `back --yes` change a scanned drive.

Usage:
  space-hunter scan <drive or folder>... [--top N] [--min-mb N] [--no-save]
      The N biggest folders (default 25) with size, kind and last-changed date, then the folders
      that grew or shrank by N MB (default 1024) since the last saved read.
      Saves the scan in FileGraph format to %USERPROFILE%\\.space-hunter\\filegraph.db unless --no-save.
  space-hunter plan <drive or folder>... [--min-mb N]
      Reclaimable items, biggest first, with the PowerShell command for each. Runs none of them.
      Items under N MB (default 100) are summed in one line.
  space-hunter ui <drive or folder>... [--port N] [--min-mb N] [--no-open]
      The same plan, what could move, the moves so far, folder lists and changes in a window at http://127.0.0.1:8787/.
      Opens your browser unless --no-open. The page's Stop button or Ctrl+C ends it.
  space-hunter room <GB> [drive]... [--min-mb N]
      Where to get that much free space, on one drive if possible: free space now, after each
      drive's plan, and within its limit. Without drives it checks every SSD.

  Moving a cache to a drive with room (programs keep using the same path; every move can be undone):
  space-hunter caches <drive or folder>... [--min-mb N]
      Caches that could move, biggest first.
  space-hunter move <folder>... [--to <drive or folder>] [--any] [--yes]
      Shows the move with exact sizes. With --yes: copies, checks every file, keeps the original as
      <name>.cache-mover-old and leaves a junction. Several folders move together or not at all.
      --any moves a folder that is not a known cache. --to defaults to `to = <drive>` in the settings.
  space-hunter moves
      Every move, whether it is still in place, and leftovers to delete.
  space-hunter back <move number> [--yes]
      Undoes a move.

Drives: C, C: or C:\\ all work. Example: space-hunter plan C: F:
Used-space limits per drive: lines like `limit.C = 80` in %USERPROFILE%\\.space-hunter\\config.toml
(or %SPACE_HUNTER_HOME%\\config.toml). `skip = D:\\Some\\Folder` there: a folder no command opens.
Exit codes: 0 done, 2 usage, 3 refused or not found, 4 stopped partway (the original is back in place),
5 `moves` found a move not in place.
";

struct Args {
    cmd: String,
    targets: Vec<String>,
    top: usize,
    /// None means each command's own default.
    min_mb: Option<u64>,
    port: u16,
    save: bool,
    open: bool,
    to: Option<String>,
    yes: bool,
    any: bool,
}

fn parse_args(raw: &[String]) -> Result<Args, String> {
    let mut a = Args {
        cmd: String::new(),
        targets: vec![],
        top: 25,
        min_mb: None,
        port: 8787,
        save: true,
        open: true,
        to: None,
        yes: false,
        any: false,
    };
    let mut it = raw.iter();
    while let Some(s) = it.next() {
        if s == "--to" {
            a.to = Some(it.next().ok_or("--to needs a drive or folder.")?.clone());
            continue;
        }
        let mut num = |name: &str| -> Result<u64, String> {
            it.next()
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| format!("{name} needs a number."))
        };
        match s.as_str() {
            "--top" => a.top = num("--top")? as usize,
            "--min-mb" => a.min_mb = Some(num("--min-mb")?),
            "--port" => a.port = u16::try_from(num("--port")?).map_err(|_| "--port needs a number up to 65535.".to_string())?,
            "--yes" => a.yes = true,
            "--any" => a.any = true,
            "--no-save" => a.save = false,
            "--no-open" => a.open = false,
            "--help" => a.cmd = "help".into(),
            f if f.starts_with("--") => return Err(format!("Unknown option {f}.")),
            _ if a.cmd.is_empty() => a.cmd = s.to_lowercase(),
            _ => a.targets.push(s.clone()),
        }
    }
    Ok(a)
}

/// `room <GB> [drives]`: where to get that much free space, on one drive if possible.
fn room(args: &Args) -> ExitCode {
    let Some(goal_gb) = args.targets.first().and_then(|g| g.parse::<f64>().ok()).filter(|g| *g > 0.0) else {
        eprintln!("Give the free space wanted in GB, for example: space-hunter room 400");
        return ExitCode::from(2);
    };
    let goal = (goal_gb * 1_073_741_824.0) as u64;
    let mut missing = false;
    let mut targets: Vec<Target> = Vec::new();
    let cfg = space_hunter::config::load();
    if args.targets.len() > 1 {
        for t in &args.targets[1..] {
            match drives::parse(t) {
                Ok(t) if t.letter.is_none() => {
                    eprintln!("{}: room works on drives, not folders.", t.label);
                    missing = true;
                }
                Ok(t) if !targets.contains(&t) => targets.push(t),
                Ok(_) => {}
                Err(e) => {
                    eprintln!("{e}");
                    missing = true;
                }
            }
        }
    } else {
        // Every fixed drive Windows reports as solid-state; small reserved partitions are skipped.
        let fixed: Vec<char> = drives::fixed_drives()
            .into_iter()
            .filter(|l| drives::space(std::path::Path::new(&format!("{l}:\\"))).is_some_and(|(t, _)| t >= 1_073_741_824))
            .collect();
        // The config's kind.X wins; then Windows' answer. A drive neither can classify is checked too, and named.
        let kinds: Vec<(char, Option<bool>)> = fixed
            .iter()
            .map(|l| (*l, cfg.ssd.get(l).copied().or_else(|| drives::is_ssd(*l))))
            .collect();
        let chosen: Vec<char> = kinds.iter().filter(|(_, k)| *k != Some(false)).map(|(l, _)| *l).collect();
        let names: Vec<String> = kinds
            .iter()
            .filter(|(_, k)| *k == Some(true))
            .map(|(l, _)| format!("{l}:"))
            .collect();
        let unknown: Vec<String> = kinds.iter().filter(|(_, k)| k.is_none()).map(|(l, _)| format!("{l}:")).collect();
        println!("SSDs: {}", if names.is_empty() { "none named".into() } else { names.join(" ") });
        if !unknown.is_empty() {
            println!(
                "Type unknown, checked too: {} (set kind.X = ssd or hdd in {}).",
                unknown.join(" "),
                space_hunter::config::path().display()
            );
        }
        targets = chosen.iter().filter_map(|l| drives::parse(&format!("{l}:")).ok()).collect();
    }
    targets.sort_by_key(|t| t.label.to_lowercase());
    if targets.is_empty() {
        return ExitCode::from(3);
    }
    let ctx = Ctx::from_env();
    let min_bytes = args.min_mb.unwrap_or(100) * 1_048_576;
    let scans: Vec<DriveScan> = targets
        .into_iter()
        .map(|t| {
            eprintln!("Scanning {} ...", t.label);
            DriveScan::run(t, &cfg)
        })
        .collect();
    let (items, _) = report::plan_items(&scans, &ctx, min_bytes);
    let rows: Vec<space_hunter::room::Row> = scans
        .iter()
        .filter_map(|ds| {
            let (total, free) = ds.space?;
            Some(space_hunter::room::Row {
                label: ds.target.label.clone(),
                total,
                free,
                found: items.iter().filter(|i| i.drive == ds.target.label).map(|i| i.bytes).sum(),
                limit: ds.limit,
            })
        })
        .collect();
    print!("{}", space_hunter::room::text(&rows, goal));
    // The plan only for the drives the answer leans on, when clearing is part of it.
    use space_hunter::room::Verdict;
    let needs_plan: Vec<String> = match space_hunter::room::verdict(&rows, goal) {
        Verdict::One { label, today: false } | Verdict::OnePastLimit { label, today: false } => vec![label],
        Verdict::Split(parts) => parts,
        _ => vec![],
    };
    let chosen: Vec<DriveScan> = scans.into_iter().filter(|d| needs_plan.contains(&d.target.label)).collect();
    if !chosen.is_empty() {
        println!();
        print!("{}", report::plan_text(&chosen, &ctx, min_bytes, None));
    }
    if missing {
        ExitCode::from(3)
    } else {
        ExitCode::SUCCESS
    }
}

/// The window's sections about moving caches, from the same scan as the plan.
fn move_sections(scans: &[DriveScan], min_bytes: u64) -> String {
    let moves = caches::ledger::load();
    let skip: Vec<_> = moves.iter().map(|m| m.dest.clone()).collect();
    let places = caches::find::Places::from_env();
    let mut found: Vec<_> = scans
        .iter()
        .flat_map(|ds| caches::find::candidates(&ds.scan.root, &places, &skip))
        .filter(|c| c.bytes >= min_bytes)
        .collect();
    found.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    let to = caches::config::load().to;
    caches::page::could_move(&found, to.as_deref(), places.ctx.now) + &caches::page::moves(&moves)
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let args = match parse_args(&raw) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    match args.cmd.as_str() {
        "" | "help" | "-h" | "--help" => {
            print!("{HELP}");
            return ExitCode::SUCCESS;
        }
        "scan" | "plan" | "ui" => {}
        "room" => return room(&args),
        "caches" | "move" | "moves" | "back" => {
            let a = caches::cmd::Args {
                rest: args.targets,
                to: args.to,
                min_mb: args.min_mb.unwrap_or(100),
                yes: args.yes,
                any: args.any,
            };
            return match args.cmd.as_str() {
                "caches" => caches::cmd::list(&a),
                "move" => caches::cmd::do_move(&a),
                "moves" => caches::cmd::status(),
                _ => caches::cmd::back(&a),
            };
        }
        other => {
            eprintln!("Unknown command {other}.\n\n{HELP}");
            return ExitCode::from(2);
        }
    }
    if args.targets.is_empty() {
        eprintln!("Name at least one drive or folder, for example: space-hunter {} C:", args.cmd);
        return ExitCode::from(2);
    }

    // Bad names are reported and skipped; the rest still run. Duplicates are scanned once.
    let mut missing = false;
    let mut targets: Vec<Target> = Vec::new();
    for t in &args.targets {
        match drives::parse(t) {
            Ok(t) if !targets.contains(&t) => targets.push(t),
            Ok(_) => {}
            Err(e) => {
                eprintln!("{e}");
                missing = true;
            }
        }
    }
    // Same output whichever order the drives were typed in.
    targets.sort_by_key(|t| t.label.to_lowercase());
    if targets.is_empty() {
        return ExitCode::from(3);
    }

    let ctx = Ctx::from_env();
    let cfg = space_hunter::config::load();
    // Plan items under this size are summed; folder changes under --min-mb (default 1 GB) are left out.
    let min_bytes = args.min_mb.unwrap_or(100) * 1_048_576;
    let change_bytes = args.min_mb.unwrap_or(1024) * 1_048_576;
    let db = filegraph::db_path();
    let mut scans = Vec::new();
    for t in targets {
        eprintln!("Scanning {} ...", t.label);
        let started = fmt::now() as f64;
        let mut ds = DriveScan::run(t, &cfg);
        if args.cmd != "plan" {
            ds.changes = filegraph::previous(&db, &ds.scan.root.path).map(|mut p| {
                p.leave_out(&cfg.skip);
                space_hunter::changes::compare(&ds.scan.root, &p, change_bytes)
            });
        }
        if args.cmd == "scan" && args.save {
            match filegraph::save(&db, &ds.scan, started) {
                Ok(_) => eprintln!("Saved to {} (FileGraph format).", db.display()),
                Err(e) => eprintln!("Could not save to {}: {e}", db.display()),
            }
        }
        scans.push(ds);
    }

    match args.cmd.as_str() {
        "scan" => {
            for (i, ds) in scans.iter().enumerate() {
                if i > 0 {
                    println!();
                }
                print!("{}", report::scan_text(ds, &ctx, args.top));
            }
        }
        "plan" => {
            let sense = drives::storage_sense();
            print!("{}", report::plan_text(&scans, &ctx, min_bytes, sense.as_ref()));
        }
        _ => {
            let sense = drives::storage_sense();
            let page = ui::page(&scans, &ctx, min_bytes, sense.as_ref(), &move_sections(&scans, min_bytes));
            if let Err(e) = ui::serve(&page, args.port, args.open.then_some(&ui::open_url as &dyn Fn(&str))) {
                eprintln!("{e}");
                return ExitCode::from(4);
            }
        }
    }
    if missing {
        ExitCode::from(3)
    } else {
        ExitCode::SUCCESS
    }
}
