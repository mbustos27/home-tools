//! The read-only window: the moves made so far and, for the drives named, what could move.
//! Served by space-hunter's window code (same look, same 127.0.0.1-only rules, Copy and Stop
//! buttons). The page runs no command.

use crate::find::{Candidate, How};
use crate::ledger::{Move, State};
use space_hunter::fmt::{gb, gb2, html};
use space_hunter::plan::age;

pub struct DriveLine {
    pub label: String,
    pub used_pct: Option<f64>,
    pub limit: u8,
    pub text: String,
}

fn copy_row(id: &str, cmd: &str) -> String {
    format!(
        "<div class=cmd><code id={id}>{}</code><button type=button data-c={id}>Copy</button></div>",
        html(cmd)
    )
}

/// `scanned` is false when no drive or folder was named, so there is no list of what could move.
pub fn page(moves: &[Move], scanned: bool, drives: &[DriveLine], found: &[Candidate], to: Option<&str>, now: u64) -> String {
    let mut drive_html = String::new();
    for d in drives {
        let bar = d
            .used_pct
            .map(|p| {
                format!(
                    "<div class=bar aria-hidden=true><div class=\"fill{}\" style=\"width:{p:.1}%\"></div><div class=lim style=\"left:{}%\"></div></div>",
                    if p > f64::from(d.limit) { " over" } else { "" },
                    d.limit
                )
            })
            .unwrap_or_default();
        drive_html.push_str(&format!(
            "<section class=drive><h2>{}</h2>{bar}<p>{}</p></section>",
            html(&d.label),
            html(&d.text)
        ));
    }

    let mut move_rows = String::new();
    let mut n = 0;
    for m in moves.iter().rev() {
        let st = crate::mover::status(m);
        let lines = st.lines;
        let mut details = String::new();
        for l in lines.iter().skip(1).map(|l| l.trim()) {
            // Lines that end in a command get a Copy button.
            match l
                .find("Remove-Item")
                .or_else(|| l.find("Get-ChildItem"))
                .or_else(|| l.find(": cache-mover ").map(|i| i + 2))
            {
                Some(at) => {
                    n += 1;
                    details.push_str(&format!("<div class=mute>{}</div>", html(l[..at].trim_end_matches([':', ' ']))));
                    details.push_str(&copy_row(&format!("m{n}"), &l[at..]));
                }
                None => details.push_str(&format!("<div class=mute>{}</div>", html(l))),
            }
        }
        if m.state == State::Moved && !lines.iter().any(|l| l.contains(": cache-mover back ")) {
            n += 1;
            details.push_str(&copy_row(&format!("m{n}"), &format!("cache-mover back {}", m.id)));
        }
        move_rows.push_str(&format!(
            "<tr><td class=num>{}</td><td>{}</td><td>{}</td><td class=num>{}</td><td><div class=path>{}</div>{details}</td></tr>",
            m.id,
            html(&m.when),
            match (m.state, st.attention) {
                (State::Undone, _) => "undone",
                (_, true) => "not in place",
                _ => "moved",
            },
            gb2(m.bytes),
            html(&m.source.display().to_string()),
        ));
    }
    let moves_html = if moves.is_empty() {
        "<p class=mute>No moves yet.</p>".to_string()
    } else {
        format!(
            "<table><thead><tr><th class=num>#</th><th>When</th><th>State</th><th class=num>GB</th><th>Folder, state and leftovers</th></tr></thead><tbody>{move_rows}</tbody></table>"
        )
    };

    let mut found_rows = String::new();
    for (i, c) in found.iter().enumerate() {
        let cmd = format!(
            "cache-mover move {} --to {}",
            space_hunter::fmt::ps_quote(&c.path.display().to_string()),
            to.unwrap_or("<drive>")
        );
        found_rows.push_str(&format!(
            "<tr><td class=num>{}</td><td>{}{}</td><td>{}</td><td><div class=path>{}</div>{}</td></tr>",
            gb2(c.bytes),
            html(c.kind),
            if c.how == How::TempVars { " (TEMP and TMP)" } else { "" },
            html(&age(c.newest, now)),
            html(&c.path.display().to_string()),
            copy_row(&format!("f{i}"), &cmd)
        ));
    }
    let found_html = if !scanned {
        "<p class=mute>Name drives to list what could move, for example: cache-mover ui C:</p>".to_string()
    } else if found.is_empty() {
        "<p class=mute>Nothing movable found on these drives.</p>".to_string()
    } else {
        format!(
            "<p class=mute>Each command is a dry run that shows exact sizes; add --yes to it to move.</p><table><thead><tr><th class=num>GB</th><th>Kind</th><th>Changed</th><th>Folder and command</th></tr></thead><tbody>{found_rows}</tbody></table>"
        )
    };
    let total: u64 = found.iter().map(|c| c.bytes).sum();
    let stamp = html(&space_hunter::fmt::local_stamp());
    format!(
        r#"<!DOCTYPE html><html lang=en><head><meta charset=utf-8><meta name=viewport content="width=device-width,initial-scale=1"><title>cache-mover</title>
<style>{css}</style></head><body><main>
<header><h1>cache-mover</h1><button type=button id=stop>Stop window</button></header>
<p id=state role=status class=mute>Read {stamp}. This page does not refresh: run the command again for a new read. cache-mover ran none of the commands below.</p>
<noscript><p class=mute>Copy and Stop need JavaScript. Select a command to copy it; press Ctrl+C in the terminal to stop.</p></noscript>
<div class=drives>{drive_html}</div>
<h2>Moves</h2>{moves_html}
<h2>Could move: {total_gb} GB in {count} folder{s}</h2>{found_html}
</main><script src="/app.js"></script></body></html>"#,
        css = space_hunter::ui::CSS,
        total_gb = gb(total),
        count = found.len(),
        s = if found.len() == 1 { "" } else { "s" },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ledger::Method;
    use std::path::PathBuf;

    #[test]
    fn drive_text_is_shown_as_text() {
        let c = Candidate {
            path: PathBuf::from(r"C:\x\<b>evil</b>"),
            kind: "NuGet cache",
            how: How::Junction,
            bytes: 2 * 1_073_741_824,
            files: 3,
            newest: 0,
        };
        let m = Move {
            id: 1,
            when: "2026-12-18 7:42 PM".into(),
            method: Method::Junction,
            source: PathBuf::from(r"C:\nowhere-xyz\<i>"),
            dest: PathBuf::from(r"D:\nowhere-xyz"),
            old: None,
            bytes: 1,
            files: 1,
            state: State::Moved,
            prev: String::new(),
        };
        let d = DriveLine {
            label: "C:".into(),
            used_pct: Some(94.0),
            limit: 90,
            text: "C: 94% used".into(),
        };
        let p = page(&[m], true, &[d], &[c], Some("D:"), 0);
        assert!(
            !p.contains("<b>evil") && p.contains("&lt;b&gt;evil"),
            "folder names are text, not markup"
        );
        assert!(p.contains("cache-mover move &#39;C:\\x\\&lt;b&gt;evil&lt;/b&gt;&#39; --to D:"));
        assert!(p.contains("cache-mover back 1"));
        assert!(p.contains("fill over"));
        assert!(p.contains("Could move: 2.0 GB in 1 folder<"));
    }
}
