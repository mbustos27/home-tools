//! The window's two sections about moving caches: what could move, and the moves made so far.
//! Like the rest of the page they run no command.

use super::find::{Candidate, How};
use super::ledger::{Move, State};
use crate::fmt::{gb, gb2, html};
use crate::plan::age;

fn copy_row(id: &str, cmd: &str) -> String {
    format!(
        "<div class=cmd><code id={id}>{}</code><button type=button data-c={id}>Copy</button></div>",
        html(cmd)
    )
}

/// The moves made so far.
pub fn moves(moves: &[Move]) -> String {
    let mut move_rows = String::new();
    let mut n = 0;
    for m in moves.iter().rev() {
        let st = super::mover::status(m);
        let lines = st.lines;
        let mut details = String::new();
        for l in lines.iter().skip(1).map(|l| l.trim()) {
            // Lines that end in a command get a Copy button.
            match l
                .find("Remove-Item")
                .or_else(|| l.find("Get-ChildItem"))
                .or_else(|| l.find(": space-hunter ").map(|i| i + 2))
            {
                Some(at) => {
                    n += 1;
                    details.push_str(&format!("<div class=mute>{}</div>", html(l[..at].trim_end_matches([':', ' ']))));
                    details.push_str(&copy_row(&format!("m{n}"), &l[at..]));
                }
                None => details.push_str(&format!("<div class=mute>{}</div>", html(l))),
            }
        }
        if m.state == State::Moved && !lines.iter().any(|l| l.contains(": space-hunter back ")) {
            n += 1;
            details.push_str(&copy_row(&format!("m{n}"), &format!("space-hunter back {}", m.id)));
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

    format!("<h2 id=moves>Moved to another drive</h2>{moves_html}")
}

/// Caches on the scanned drives that could move instead of being deleted.
pub fn could_move(found: &[Candidate], to: Option<&str>, now: u64) -> String {
    let mut found_rows = String::new();
    for (i, c) in found.iter().enumerate() {
        let cmd = format!(
            "space-hunter move {} --to {}",
            crate::fmt::ps_quote(&c.path.display().to_string()),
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
    let total: u64 = found.iter().map(|c| c.bytes).sum();
    let list = if found.is_empty() {
        "<p class=mute>Nothing movable found on these drives.</p>".to_string()
    } else {
        format!(
            "<p class=mute>A moved cache keeps working from its old path. Each command is a dry run that shows exact sizes; add --yes to it to move.</p><table><thead><tr><th class=num>GB</th><th>Kind</th><th>Changed</th><th>Folder and command</th></tr></thead><tbody>{found_rows}</tbody></table>"
        )
    };
    format!(
        "<h2 id=move>Could move to another drive: {} GB in {} folder{}</h2>{list}",
        gb(total),
        found.len(),
        if found.len() == 1 { "" } else { "s" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caches::ledger::Method;
    use std::path::PathBuf;

    #[test]
    fn folder_names_are_shown_as_text() {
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
        let p = format!("{}{}", moves(&[m]), could_move(&[c], Some("D:"), 0));
        assert!(!p.contains("<b>evil") && !p.contains("<i>"), "folder names are text, not markup");
        assert!(p.contains("space-hunter move &#39;C:\\x\\&lt;b&gt;evil&lt;/b&gt;&#39; --to D:"));
        assert!(p.contains("space-hunter back 1"));
        assert!(p.contains(": 2.0 GB in 1 folder<"));
    }
}
