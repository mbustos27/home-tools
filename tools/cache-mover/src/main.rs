use cache_mover::find::{self, How, Places};
use cache_mover::{config, ledger, mover, ui};
use space_hunter::drives;
use space_hunter::fmt::{count, gb, gb2};
use std::path::Path;
use std::process::ExitCode;

const HELP: &str = "cache-mover: moves big caches that programs rebuild (build output, package caches, temp files,
game launcher caches) to a drive with room and leaves a junction, so programs keep using the same path.
Every move and undo is a dry run unless --yes is given. Old copies are kept; the command to delete
each one is printed. Nothing is deleted by cache-mover.

Usage:
  cache-mover list <drive or folder>... [--min-mb N]
      Movable caches, biggest first, with size, kind and last change. Items under N MB (default 100)
      are summed in one line.
  cache-mover move <folder>... [--to <drive or folder>] [--any] [--yes]
      Shows the move with exact sizes and the destination drive's use before and after.
      Several folders are checked together against the destination's room and limit; if any
      cannot move, none moves.
      With --yes: copies, checks every file, renames the original to <name>.cache-mover-old and
      leaves a junction. The temp folder is moved by pointing TEMP and TMP at the new folder.
      --any moves a folder that is not a known cache.
  cache-mover status
      Every move: where it went, whether the junction still points there, leftovers to delete.
  cache-mover back <move number> [--yes]
      Undoes a move: puts the folder back on its own drive (or TEMP and TMP back).
  cache-mover ui [drive or folder]... [--port N] [--min-mb N] [--no-open]
      The moves and what could move in a window at http://127.0.0.1:8794/. Runs no command.
      Opens your browser unless --no-open. The page's Stop button or Ctrl+C ends it.

--to defaults to `to = <drive>` in %USERPROFILE%\\.cache-mover\\config.toml (or %CACHE_MOVER_HOME%).
A drive letter means <drive>:\\cache-mover. Used-space limits: `limit.D = 85`; a drive with no line
uses space-hunter's limit for it, else 90.
Exit codes: 0 done, 2 usage, 3 refused or not found, 4 stopped partway (the original is back in place), 5 `status` found a move not in place.
";

struct Args {
    cmd: String,
    rest: Vec<String>,
    to: Option<String>,
    min_mb: u64,
    port: u16,
    yes: bool,
    any: bool,
    open: bool,
}

fn parse_args(raw: &[String]) -> Result<Args, String> {
    let mut a = Args {
        cmd: String::new(),
        rest: vec![],
        to: None,
        min_mb: 100,
        port: 8794,
        yes: false,
        any: false,
        open: true,
    };
    let mut it = raw.iter();
    while let Some(s) = it.next() {
        match s.as_str() {
            "--min-mb" => a.min_mb = it.next().and_then(|v| v.parse().ok()).ok_or("--min-mb needs a number.")?,
            "--port" => a.port = it.next().and_then(|v| v.parse().ok()).ok_or("--port needs a number up to 65535.")?,
            "--to" => a.to = Some(it.next().ok_or("--to needs a drive or folder.")?.clone()),
            "--yes" => a.yes = true,
            "--any" => a.any = true,
            "--no-open" => a.open = false,
            "--help" => a.cmd = "help".into(),
            f if f.starts_with("--") => return Err(format!("Unknown option {f}.")),
            _ if a.cmd.is_empty() => a.cmd = s.to_lowercase(),
            _ => a.rest.push(s.clone()),
        }
    }
    Ok(a)
}

fn usage(msg: &str) -> ExitCode {
    eprintln!("{msg}\n\n{HELP}");
    ExitCode::from(2)
}

/// Scans each named drive or folder; returns (drive lines, candidates, any name missing).
fn find_all(
    names: &[String],
    places: &Places,
    moves: &[ledger::Move],
    min_bytes: u64,
) -> (Vec<ui::DriveLine>, Vec<find::Candidate>, Vec<find::Candidate>, bool) {
    let cfg = config::load();
    let mut missing = false;
    let mut targets: Vec<drives::Target> = Vec::new();
    for n in names {
        match drives::parse(n) {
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
    let skip: Vec<_> = moves.iter().map(|m| m.dest.clone()).collect();
    let (mut lines, mut all) = (Vec::new(), Vec::new());
    for t in targets {
        eprintln!("Scanning {} ...", t.label);
        let scan = space_hunter::scan::scan(&t.root, &cfg.skip);
        all.extend(find::candidates(&scan.root, places, &skip));
        if let Some(l) = t.letter {
            if let Some((total, free)) = drives::space(&t.root) {
                let used = total - free;
                let pct = used as f64 * 100.0 / total.max(1) as f64;
                let (limit, _) = cfg.limit(l);
                lines.push(ui::DriveLine {
                    label: t.label.clone(),
                    used_pct: Some(pct),
                    limit,
                    text: format!(
                        "{:.0}% used ({} of {} GB), {} GB free; limit {limit}%.",
                        pct,
                        gb(used),
                        gb(total),
                        gb(free)
                    ),
                });
            }
        }
    }
    all.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    let (big, small): (Vec<_>, Vec<_>) = all.into_iter().partition(|c| c.bytes >= min_bytes);
    (lines, big, small, missing)
}

fn list(a: &Args) -> ExitCode {
    if a.rest.is_empty() {
        return usage("Name at least one drive or folder, for example: cache-mover list C:");
    }
    let places = Places::from_env();
    let moves = ledger::load();
    let min_bytes = a.min_mb * 1_048_576;
    let (lines, big, small, missing) = find_all(&a.rest, &places, &moves, min_bytes);
    for l in &lines {
        println!("{}  {}", l.label, l.text);
    }
    if big.is_empty() {
        println!("Nothing movable found.");
    } else {
        println!();
        println!("{:>7}  {:>9}  {:<34}  {:<12}  Path", "GB", "Files", "Kind", "Changed");
        for c in &big {
            let kind = if c.how == How::TempVars {
                format!("{} (TEMP and TMP)", c.kind)
            } else {
                c.kind.to_string()
            };
            println!(
                "{:>7}  {:>9}  {:<34}  {:<12}  {}",
                gb2(c.bytes),
                count(c.files),
                kind,
                space_hunter::plan::age(c.newest, places.ctx.now),
                c.path.display()
            );
        }
        println!();
        println!(
            "Total: {} GB in {}.",
            gb(big.iter().map(|c| c.bytes).sum()),
            plural(big.len(), "folder")
        );
    }
    if !small.is_empty() {
        println!(
            "Not listed: {} under {} MB, {} GB in all (--min-mb 0 lists them).",
            plural(small.len(), "folder"),
            a.min_mb,
            gb2(small.iter().map(|c| c.bytes).sum())
        );
    }
    if !big.is_empty() {
        println!("Preview a move: cache-mover move <path> --to <drive>");
    }
    if missing {
        ExitCode::from(3)
    } else {
        ExitCode::SUCCESS
    }
}

fn plural(n: usize, word: &str) -> String {
    format!("{} {word}{}", count(n as u64), if n == 1 { "" } else { "s" })
}

fn do_move(a: &Args) -> ExitCode {
    if a.rest.is_empty() {
        return usage("Name at least one folder, for example: cache-mover move C:\\Users\\you\\.nuget\\packages --to D:");
    }
    let cfg = config::load();
    let places = Places::from_env();
    let mut moves = ledger::load();
    let to = a.to.clone().or_else(|| cfg.to.clone());
    let mut srcs: Vec<std::path::PathBuf> = Vec::new();
    for s in &a.rest {
        let p = cache_mover::plain(&std::path::absolute(Path::new(s)).unwrap_or_else(|_| s.into()));
        if !srcs.iter().any(|q| cache_mover::same(q, &p)) {
            srcs.push(p);
        }
    }
    // Same output whichever order the folders were typed in.
    srcs.sort_by_key(|p| p.to_string_lossy().to_lowercase());
    let mut plans: Vec<mover::Plan> = srcs
        .iter()
        .map(|s| mover::plan(s, to.as_deref(), a.any, &cfg, &places, &moves))
        .collect();
    mover::check_together(&mut plans);
    let single = plans.len() == 1;
    for (i, p) in plans.iter().enumerate() {
        if i > 0 {
            println!();
        }
        print!("{}", mover::plan_text(p, single && !a.yes));
    }
    if !single {
        print!("{}", mover::together_text(&plans));
    }
    if plans.iter().any(|p| !p.problems.is_empty()) {
        if !single {
            println!("Nothing was moved: every folder must be able to move.");
        }
        return ExitCode::from(3);
    }
    if !a.yes {
        if !single {
            println!("Dry run: nothing was changed. Add --yes to move all {}.", plans.len());
        }
        return ExitCode::SUCCESS;
    }
    for (i, p) in plans.iter().enumerate() {
        println!();
        let r = match p.how {
            How::Junction => mover::run_junction(p, &mut moves),
            How::TempVars => mover::run_temp(p, &mut moves),
        };
        match r {
            Ok(s) => print!("{s}"),
            Err(e) => {
                eprintln!("{e}");
                if !single {
                    let left: Vec<String> = plans[i + 1..].iter().map(|q| q.source.display().to_string()).collect();
                    eprintln!(
                        "Moved {} of {}. Not started: {}.",
                        i,
                        plans.len(),
                        if left.is_empty() { "none".to_string() } else { left.join(", ") }
                    );
                }
                return ExitCode::from(4);
            }
        }
    }
    ExitCode::SUCCESS
}

fn status() -> ExitCode {
    let moves = ledger::load();
    if moves.is_empty() {
        println!("No moves yet. Record: {}", ledger::path().display());
        return ExitCode::SUCCESS;
    }
    let mut wrong = 0;
    for m in &moves {
        let st = mover::status(m);
        wrong += usize::from(st.attention);
        for l in st.lines {
            println!("{l}");
        }
    }
    let n = moves.len();
    if wrong == 0 {
        println!(
            "\n{}",
            if n == 1 {
                "The move is in place.".to_string()
            } else {
                format!("All {n} moves are in place.")
            }
        );
        ExitCode::SUCCESS
    } else {
        println!(
            "\n{wrong} of {n} {} not in place.",
            if wrong == 1 { "move is" } else { "moves are" }
        );
        ExitCode::from(5)
    }
}

fn back(a: &Args) -> ExitCode {
    let Some(id) = a.rest.first().and_then(|s| s.trim_start_matches('#').parse::<u32>().ok()) else {
        return usage("Name the move number from `cache-mover status`, for example: cache-mover back 3");
    };
    let mut moves = ledger::load();
    let Some(m) = moves.iter().find(|m| m.id == id).cloned() else {
        eprintln!("No move {id}. `cache-mover status` lists them.");
        return ExitCode::from(3);
    };
    let u = mover::undo_plan(&m, &config::load());
    let text = if a.yes {
        u.text.replace("Dry run: nothing was changed. Add --yes to undo.\n", "")
    } else {
        u.text
    };
    print!("{text}");
    if !u.ok {
        return ExitCode::from(3);
    }
    if !a.yes {
        return ExitCode::SUCCESS;
    }
    println!();
    match mover::undo(id, &mut moves) {
        Ok(s) => {
            print!("{s}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(4)
        }
    }
}

fn window(a: &Args) -> ExitCode {
    let places = Places::from_env();
    let moves = ledger::load();
    let cfg = config::load();
    let (lines, big, _, missing) = find_all(&a.rest, &places, &moves, a.min_mb * 1_048_576);
    let to = a.to.clone().or(cfg.to);
    let page = ui::page(&moves, !a.rest.is_empty(), &lines, &big, to.as_deref(), places.ctx.now);
    let open = a.open.then_some(&space_hunter::ui::open_url as &dyn Fn(&str));
    if let Err(e) = space_hunter::ui::serve_as(&page, a.port, "cache-mover ui", open) {
        eprintln!("{e}");
        return ExitCode::from(4);
    }
    if missing {
        ExitCode::from(3)
    } else {
        ExitCode::SUCCESS
    }
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let a = match parse_args(&raw) {
        Ok(a) => a,
        Err(e) => return usage(&e),
    };
    match a.cmd.as_str() {
        "" | "help" | "-h" | "--help" => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        "list" => list(&a),
        "move" => do_move(&a),
        "status" => status(),
        "back" => back(&a),
        "ui" => window(&a),
        other => usage(&format!("Unknown command {other}.")),
    }
}
