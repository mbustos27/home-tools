//! `room`: how to get a goal amount of free space, on one drive if possible.
//! Pure arithmetic over each drive's size, free space, plan total and limit; nothing is read here.

use crate::fmt::gb;
use std::fmt::Write;

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub label: String,
    pub total: u64,
    pub free: u64,
    /// What the plan for this drive frees.
    pub found: u64,
    pub limit: Option<u8>,
}

impl Row {
    pub fn free_after(&self) -> u64 {
        self.free + self.found.min(self.total - self.free)
    }

    /// Free space that can be filled without passing the limit, after the plan. None without a limit.
    pub fn under_limit_after(&self) -> Option<u64> {
        let allowed = (self.total as f64 * self.limit? as f64 / 100.0) as u64;
        let used_after = self.total - self.free_after();
        Some(allowed.saturating_sub(used_after))
    }

    fn pct_if_filled(&self, goal: u64, today: bool) -> f64 {
        let free = if today { self.free } else { self.free_after() };
        let used = self.total - free + goal;
        used as f64 * 100.0 / self.total as f64
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// One drive holds the goal, within its limit (or it has no limit).
    One { label: String, today: bool },
    /// One drive holds the goal only past its limit.
    OnePastLimit { label: String, today: bool },
    /// Several drives together, biggest first.
    Split(Vec<String>),
    /// Not even all drives together.
    Short { total_after: u64 },
}

/// Rows in any order give the same answer: candidates are ranked by space, then by letter.
pub fn verdict(rows: &[Row], goal: u64) -> Verdict {
    let mut by_room: Vec<&Row> = rows.iter().collect();
    by_room.sort_by(|a, b| b.free_after().cmp(&a.free_after()).then_with(|| a.label.cmp(&b.label)));
    // Prefer a drive that needs no clearing, then the one with the most room after its plan.
    let pick = |today_ok: &dyn Fn(&Row) -> bool, after_ok: &dyn Fn(&Row) -> bool| -> Option<(String, bool)> {
        by_room
            .iter()
            .find(|r| r.free >= goal && today_ok(r))
            .map(|r| (r.label.clone(), true))
            .or_else(|| {
                by_room
                    .iter()
                    .find(|r| r.free_after() >= goal && after_ok(r))
                    .map(|r| (r.label.clone(), false))
            })
    };
    let within = pick(&|r| r.under_limit_now_ok(goal), &|r| {
        r.under_limit_after().is_none_or(|u| u >= goal)
    });
    if let Some((label, today)) = within {
        return Verdict::One { label, today };
    }
    if let Some((label, today)) = pick(&|_| true, &|_| true) {
        return Verdict::OnePastLimit { label, today };
    }
    let mut sum = 0;
    let mut parts = Vec::new();
    for r in &by_room {
        if sum >= goal {
            break;
        }
        sum += r.free_after();
        parts.push(r.label.clone());
    }
    if sum >= goal {
        Verdict::Split(parts)
    } else {
        Verdict::Short { total_after: sum }
    }
}

impl Row {
    /// Today's free space alone fits the goal within the limit (no plan needed).
    fn under_limit_now_ok(&self, goal: u64) -> bool {
        match self.limit {
            None => true,
            Some(l) => {
                let allowed = (self.total as f64 * l as f64 / 100.0) as u64;
                allowed.saturating_sub(self.total - self.free) >= goal
            }
        }
    }
}

pub fn text(rows: &[Row], goal: u64) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "Goal: {} GB free on one drive.\n", gb(goal));
    let _ = writeln!(
        o,
        "{:<6} {:>8} {:>9} {:>11} {:>11} {:>18}",
        "Drive", "Size GB", "Free now", "Plan frees", "Free after", "Under limit after"
    );
    let mut sorted: Vec<&Row> = rows.iter().collect();
    sorted.sort_by(|a, b| a.label.cmp(&b.label));
    for r in sorted {
        let under = match (r.under_limit_after(), r.limit) {
            (Some(u), Some(l)) => format!("{} ({l}%)", gb(u)),
            _ => "no limit set".into(),
        };
        let _ = writeln!(
            o,
            "{:<6} {:>8} {:>9} {:>11} {:>11} {:>18}",
            r.label,
            gb(r.total),
            gb(r.free),
            gb(r.found),
            gb(r.free_after()),
            under
        );
    }
    let _ = writeln!(o);
    let row = |label: &str| rows.iter().find(|r| r.label == label);
    match verdict(rows, goal) {
        Verdict::One { label, today: true } => {
            let r = row(&label).expect("verdict names a row");
            let _ = writeln!(
                o,
                "{label} has {} GB free now, within its limit. Nothing needs clearing.",
                gb(r.free)
            );
        }
        Verdict::One { label, today: false } => {
            let r = row(&label).expect("verdict names a row");
            let _ = writeln!(
                o,
                "{label} reaches {} GB free after its plan (below), within its limit.",
                gb(r.free_after())
            );
        }
        Verdict::OnePastLimit { label, today } => {
            let r = row(&label).expect("verdict names a row");
            let when = if today {
                "now".to_string()
            } else {
                "after its plan (below)".to_string()
            };
            let _ = writeln!(
                o,
                "{label} has {} GB free {when}. Filling {} GB there puts it at {:.0}% used, past its {}% limit; within the limit it has {} GB after its plan.",
                gb(if today { r.free } else { r.free_after() }),
                gb(goal),
                r.pct_if_filled(goal, today),
                r.limit.unwrap_or(100),
                gb(r.under_limit_after().unwrap_or(0))
            );
            let others: Vec<String> = rows
                .iter()
                .filter(|x| x.label != label && x.under_limit_after().is_some_and(|u| u > 0))
                .map(|x| format!("{} {} GB", x.label, gb(x.under_limit_after().unwrap_or(0))))
                .collect();
            if !others.is_empty() {
                let _ = writeln!(o, "Room within limits on the other drives: {}.", others.join(", "));
            }
        }
        Verdict::Split(parts) => {
            let shown: Vec<String> = parts
                .iter()
                .filter_map(|l| row(l).map(|r| format!("{l} {} GB", gb(r.free_after()))))
                .collect();
            let _ = writeln!(o, "No single drive reaches it. Split after the plans: {}.", shown.join(" + "));
        }
        Verdict::Short { total_after } => {
            let _ = writeln!(
                o,
                "Even all these drives together have {} GB free after their plans, short of {} GB.",
                gb(total_after),
                gb(goal)
            );
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: u64 = 1_073_741_824;

    fn row(label: &str, total: u64, free: u64, found: u64, limit: Option<u8>) -> Row {
        Row {
            label: label.into(),
            total: total * G,
            free: free * G,
            found: found * G,
            limit,
        }
    }

    #[test]
    fn one_drive_today_within_limit() {
        let rows = [row("J:", 1000, 500, 0, Some(85)), row("F:", 2000, 150, 300, Some(85))];
        assert_eq!(
            verdict(&rows, 300 * G),
            Verdict::One {
                label: "J:".into(),
                today: true
            }
        );
    }

    #[test]
    fn past_the_limit_is_said_and_order_does_not_matter() {
        // This PC on 2026-12-17: J: 452 free (312 under 85%), F: 156 free + 308 from the plan.
        let a = [
            row("J:", 931, 452, 0, Some(85)),
            row("F:", 1863, 156, 308, Some(85)),
            row("G:", 931, 274, 0, Some(85)),
        ];
        let mut b = a.clone();
        b.reverse();
        let v = verdict(&a, 400 * G);
        assert_eq!(v, verdict(&b, 400 * G));
        assert_eq!(
            v,
            Verdict::OnePastLimit {
                label: "J:".into(),
                today: true
            },
            "J: holds it today with nothing deleted"
        );
        let t = text(&a, 400 * G);
        assert!(
            t.contains("J: has 452.0 GB free now. Filling 400.0 GB there puts it at 94% used, past its 85% limit"),
            "{t}"
        );
        assert!(t.contains("Room within limits on the other drives"), "{t}");
    }

    #[test]
    fn split_and_short() {
        let rows = [row("G:", 500, 150, 0, None), row("H:", 500, 200, 0, None)];
        assert_eq!(verdict(&rows, 300 * G), Verdict::Split(vec!["H:".into(), "G:".into()]));
        assert!(matches!(verdict(&rows, 900 * G), Verdict::Short { .. }));
    }
}
