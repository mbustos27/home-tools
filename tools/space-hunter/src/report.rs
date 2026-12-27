//! What the person reads: the scan list and the plan, as plain text.

use crate::config::Config;
use crate::drives::{self, StorageSense, Target};
use crate::fmt::{count, date, gb, gb2};
use crate::kinds::{classify, Ctx};
use crate::plan::{self, age, Item};
use crate::scan::{self, Node, Scan};
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::fmt::Write;

pub struct DriveScan {
    pub target: Target,
    /// (total, free) for drives.
    pub space: Option<(u64, u64)>,
    /// Used-space limit in percent, from the config file.
    pub limit: Option<u8>,
    pub scan: Scan,
    /// What changed since the last saved read, when there is one.
    pub changes: Option<crate::changes::ChangeSet>,
}

impl DriveScan {
    pub fn run(target: Target, cfg: &Config) -> DriveScan {
        let space = target.letter.and_then(|_| drives::space(&target.root));
        let limit = target.letter.and_then(|l| cfg.limits.get(&l).copied());
        let scan = scan::scan(&target.root, &cfg.skip);
        DriveScan {
            target,
            space,
            limit,
            scan,
            changes: None,
        }
    }

    pub fn used(&self) -> Option<u64> {
        self.space.map(|(t, f)| t.saturating_sub(f))
    }

    pub fn used_pct(&self) -> Option<f64> {
        self.space.filter(|(t, _)| *t > 0).map(|(t, f)| (t - f) as f64 * 100.0 / t as f64)
    }

    /// Bytes to free to get back under the limit (0 when already under).
    pub fn over_limit(&self) -> Option<u64> {
        let (total, free) = self.space?;
        let allowed = (total as f64 * self.limit? as f64 / 100.0) as u64;
        Some((total - free).saturating_sub(allowed))
    }
}

/// Orders folders by size, then by path (reversed, so the smaller path pops first on ties).
struct BySize<'a>(&'a Node);

impl PartialEq for BySize<'_> {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for BySize<'_> {}
impl PartialOrd for BySize<'_> {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for BySize<'_> {
    fn cmp(&self, o: &Self) -> Ordering {
        self.0.total_bytes.cmp(&o.0.total_bytes).then_with(|| o.0.path.cmp(&self.0.path))
    }
}

/// Whether a folder is where its space sits: a recognized kind, no subfolders, mostly its own
/// files, or no subfolder holding a tenth of it. Otherwise the list looks inside it.
fn settled(d: &Node, ctx: &Ctx) -> bool {
    let biggest = d.children.first().map(|c| c.total_bytes).unwrap_or(0);
    classify(d, ctx).is_some() || d.children.is_empty() || d.own_bytes * 2 >= d.total_bytes || biggest * 10 < d.total_bytes
}

/// The biggest folders where the space actually sits, opening any folder whose space is
/// spread over subfolders, so the list names things a person can act on. Sizes never overlap.
pub fn top_folders<'a>(root: &'a Node, ctx: &Ctx, n: usize) -> Vec<&'a Node> {
    let mut heap: BinaryHeap<BySize<'a>> = root.children.iter().map(BySize).collect();
    let mut out = Vec::new();
    while out.len() < n {
        let Some(BySize(d)) = heap.pop() else { break };
        if d.total_bytes == 0 {
            break;
        }
        if settled(d, ctx) {
            out.push(d);
        } else {
            heap.extend(d.children.iter().map(BySize));
        }
    }
    out
}

pub fn kind_label(d: &Node, ctx: &Ctx) -> &'static str {
    classify(d, ctx).map(|k| k.label()).unwrap_or("folder")
}

pub fn coverage_line(ds: &DriveScan) -> String {
    let s = &ds.scan;
    let mut line = format!(
        "{}  {} GB in {} files ({:.0} s to read).",
        ds.target.label,
        gb(s.root.total_bytes),
        count(s.root.total_files),
        s.seconds
    );
    if let Some(used) = ds.used() {
        let pct = if used > 0 {
            s.root.total_bytes as f64 * 100.0 / used as f64
        } else {
            100.0
        };
        let _ = write!(line, " Windows reports {} GB used; this read found {:.1}% of that.", gb(used), pct);
        if !s.skipped.is_empty() {
            line.push_str(" Skipped folders are not in this figure.");
        }
        if pct > 100.5 {
            line.push_str(" Over 100%: a file with several hard links counts once per link, as in Explorer.");
        }
    }
    line
}

/// The folders `skip` lines in config.toml kept the read out of.
pub fn skipped_line(s: &Scan) -> Option<String> {
    if s.skipped.is_empty() {
        return None;
    }
    let names: Vec<String> = s.skipped.iter().map(|p| p.display().to_string()).collect();
    Some(format!("Not opened (skip in config.toml): {}", names.join(", ")))
}

pub fn unreadable_line(s: &Scan) -> Option<String> {
    let first = s.unreadable.first()?;
    Some(format!(
        "Could not read {} folders (counted as 0), for example {}",
        count(s.unreadable.len() as u64),
        first.display()
    ))
}

pub fn scan_text(ds: &DriveScan, ctx: &Ctx, top: usize) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "{}", coverage_line(ds));
    if let Some(l) = skipped_line(&ds.scan) {
        let _ = writeln!(o, "{l}");
    }
    if let Some(u) = unreadable_line(&ds.scan) {
        let _ = writeln!(o, "{u}");
    }
    let _ = writeln!(o);
    let rows = top_folders(&ds.scan.root, ctx, top);
    if rows.is_empty() {
        let _ = writeln!(o, "No folders with files in them.");
        return o;
    }
    let _ = writeln!(o, "{:>3}  {:>8}  {:<12}  {:<27}  Folder", "#", "GB", "Last changed", "Kind");
    for (i, d) in rows.iter().enumerate() {
        let _ = writeln!(
            o,
            "{:>3}  {:>8}  {:<12}  {:<27}  {}",
            i + 1,
            gb2(d.total_bytes),
            date(d.newest),
            kind_label(d, ctx),
            d.path.display()
        );
    }
    if let Some(cs) = &ds.changes {
        let _ = writeln!(o);
        o.push_str(&crate::changes::text(cs, ctx.now));
    }
    o
}

/// Items for all drives, ranked, plus the ones under `min_bytes` that were left out.
pub fn plan_items(scans: &[DriveScan], ctx: &Ctx, min_bytes: u64) -> (Vec<Item>, Vec<Item>) {
    let mut all: Vec<Item> = scans.iter().flat_map(|d| plan::items(&d.target.label, &d.scan.root, ctx)).collect();
    plan::rank(&mut all);
    all.into_iter().partition(|i| i.bytes >= min_bytes)
}

pub fn drive_line(ds: &DriveScan, found: u64) -> String {
    let mut line = ds.target.label.clone();
    let Some(pct) = ds.used_pct() else {
        let _ = write!(line, ": the plan frees {} GB.", gb(found));
        return line;
    };
    let _ = write!(line, "  {pct:.0}% used");
    match (ds.limit, ds.over_limit()) {
        (Some(limit), Some(0)) => {
            let _ = write!(line, ", limit {limit}%: under the limit.");
        }
        (Some(limit), Some(over)) => {
            let _ = write!(line, ", limit {limit}%: {} GB over.", gb(over));
        }
        _ => line.push_str(", no limit set."),
    }
    if let Some((total, free)) = ds.space.filter(|(t, _)| *t > 0) {
        let after = (total - free).saturating_sub(found) as f64 * 100.0 / total as f64;
        let _ = write!(line, " The plan frees {} GB, which brings it to {after:.0}%.", gb(found));
    }
    line
}

pub fn plan_text(scans: &[DriveScan], ctx: &Ctx, min_bytes: u64, sense: Option<&StorageSense>) -> String {
    let (items, small) = plan_items(scans, ctx, min_bytes);
    let mut o = String::new();
    for ds in scans {
        let found: u64 = items.iter().filter(|i| i.drive == ds.target.label).map(|i| i.bytes).sum();
        let _ = writeln!(o, "{}", drive_line(ds, found));
    }
    if scans.iter().any(|d| d.target.letter.is_some() && d.limit.is_none()) {
        let _ = writeln!(
            o,
            "Limits come from {} (a line like: limit.D = 85).",
            crate::config::path().display()
        );
    }
    if let Some(s) = sense {
        let _ = writeln!(o, "{}", sense_line(s));
    }
    let _ = writeln!(o);
    if items.is_empty() {
        let _ = writeln!(o, "No reclaimable items of {} MB or more.", min_bytes / 1_048_576);
    } else {
        let _ = writeln!(o, "{:>7}  {:<5}  {:<27}  {:<12}  Path", "GB", "Drive", "Kind", "Changed");
        for i in &items {
            let _ = writeln!(
                o,
                "{:>7}  {:<5}  {:<27}  {:<12}  {}",
                gb2(i.bytes),
                i.drive,
                i.kind.label(),
                age(i.newest, ctx.now),
                i.path.display()
            );
            let _ = writeln!(o, "{:>7}  run:  {}", "", i.command);
            if !i.note.is_empty() {
                let _ = writeln!(o, "{:>7}  note: {}", "", i.note);
            }
        }
        let total: u64 = items.iter().map(|i| i.bytes).sum();
        let _ = writeln!(o, "\nTotal: {} GB in {} items.", gb(total), items.len());
    }
    if !small.is_empty() {
        let _ = writeln!(
            o,
            "Not listed: {} items under {} MB, {} GB in all (--min-mb 0 lists them).",
            small.len(),
            min_bytes / 1_048_576,
            gb(small.iter().map(|i| i.bytes).sum())
        );
    }
    let _ = writeln!(o, "space-hunter ran none of these commands.");
    o
}

pub fn sense_line(s: &StorageSense) -> String {
    if !s.on {
        return "Storage Sense: off.".into();
    }
    let temp = if s.cleans_temp { "clears temp files" } else { "leaves temp files" };
    let dl = if s.downloads_days == 0 {
        "leaves Downloads alone".to_string()
    } else {
        format!("clears Downloads after {} days", s.downloads_days)
    };
    let when = match s.every_days {
        0 => "runs only when free space is low".to_string(),
        1 => "runs every day".to_string(),
        d => format!("runs every {d} days"),
    };
    format!("Storage Sense: on, {when}; {temp}, {dl}.")
}
