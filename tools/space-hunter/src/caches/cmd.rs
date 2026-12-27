//! The commands `caches`, `move`, `moves` and `back`. A move and an undo are dry runs without --yes.

use super::find::{self, How, Places};
use super::{config, ledger, mover};
use crate::drives;
use crate::fmt::{count, gb, gb2};
use std::path::Path;
use std::process::ExitCode;

/// What the command line gave these commands.
pub struct Args {
    pub rest: Vec<String>,
    pub to: Option<String>,
    pub min_mb: u64,
    pub yes: bool,
    pub any: bool,
}

struct DriveLine {
    label: String,
    text: String,
}

fn bad(msg: &str) -> ExitCode {
    eprintln!("{msg}");
    ExitCode::from(2)
}

/// Scans each named drive or folder; returns (drive lines, candidates, any name missing).
fn find_all(
    names: &[String],
    places: &Places,
    moves: &[ledger::Move],
    min_bytes: u64,
) -> (Vec<DriveLine>, Vec<find::Candidate>, Vec<find::Candidate>, bool) {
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
        let scan = crate::scan::scan(&t.root, &cfg.skip);
        all.extend(find::candidates(&scan.root, places, &skip));
        if let Some(l) = t.letter {
            if let Some((total, free)) = drives::space(&t.root) {
                let used = total - free;
                let pct = used as f64 * 100.0 / total.max(1) as f64;
                let (limit, _) = cfg.limit(l);
                lines.push(DriveLine {
                    label: t.label.clone(),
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

pub fn list(a: &Args) -> ExitCode {
    if a.rest.is_empty() {
        return bad("Name at least one drive or folder, for example: space-hunter caches C:");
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
                crate::plan::age(c.newest, places.ctx.now),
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
        println!("Preview a move: space-hunter move <path> --to <drive>");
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

pub fn do_move(a: &Args) -> ExitCode {
    if a.rest.is_empty() {
        return bad("Name at least one folder, for example: space-hunter move C:\\Users\\you\\.nuget\\packages --to D:");
    }
    let cfg = config::load();
    let places = Places::from_env();
    let mut moves = ledger::load();
    let to = a.to.clone().or_else(|| cfg.to.clone());
    let mut srcs: Vec<std::path::PathBuf> = Vec::new();
    for s in &a.rest {
        let p = crate::caches::plain(&std::path::absolute(Path::new(s)).unwrap_or_else(|_| s.into()));
        if !srcs.iter().any(|q| crate::caches::same(q, &p)) {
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

pub fn status() -> ExitCode {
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

pub fn back(a: &Args) -> ExitCode {
    let Some(id) = a.rest.first().and_then(|s| s.trim_start_matches('#').parse::<u32>().ok()) else {
        return bad("Name the move number from `space-hunter moves`, for example: space-hunter back 3");
    };
    let mut moves = ledger::load();
    let Some(m) = moves.iter().find(|m| m.id == id).cloned() else {
        eprintln!("No move {id}. `space-hunter moves` lists them.");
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
