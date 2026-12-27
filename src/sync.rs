//! Copies each tool's newest commit into `tools/`, without its history.
//! What must not ship is named in `~/.home-tools/sync.toml`, which stays on the maintainer's computer.
use crate::catalog::Folder;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Notes and settings for working on a tool, not for using it. `*` ends a name that only has to start this way.
const LEAVE_OUT: &[&str] = &[
    ".github",
    ".cargo",
    ".release-scrub-baseline.json",
    "run.ps1",
    "dist.ps1",
    "PLAN*",
    "docs/PLAN.md",
    "docs/agents",
    "docs/research",
    "docs/reviews",
    "docs/HANDOFF*",
    "docs/REVIEW*",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    from: String,
    #[serde(default)]
    must_not_ship: Vec<String>,
    /// Text that may ship although it contains one of those.
    #[serde(default)]
    allowed: Vec<String>,
    #[serde(default)]
    replace: Vec<(String, String)>,
}

pub fn run(tools: &[Folder]) -> Result<(), String> {
    if !Path::new("tools.toml").is_file() {
        return Err("run sync in the package's source folder".into());
    }
    let file = crate::user_home().join(".home-tools").join("sync.toml");
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let rules: Rules = toml::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    let from = match rules.from.strip_prefix("~/") {
        Some(rest) => crate::user_home().join(rest),
        None => PathBuf::from(&rules.from),
    };
    let mut refused = Vec::new();
    for t in tools {
        let found = one(t, &from.join(t.source.as_ref().unwrap_or(&t.folder)), &rules)?;
        println!(
            "{:<16} {}",
            t.folder,
            if found.is_empty() {
                "copied"
            } else {
                "REFUSED, the old copy is kept"
            }
        );
        refused.extend(found);
    }
    if refused.is_empty() {
        Ok(())
    } else {
        Err(format!("these lines must not ship:\n  {}", refused.join("\n  ")))
    }
}

/// Builds the copy beside the old one and swaps them only when nothing in it must stay home.
fn one(t: &Folder, repo: &Path, rules: &Rules) -> Result<Vec<String>, String> {
    let say = |e: std::io::Error| format!("{}: {e}", t.folder);
    let (new, old) = (
        Path::new("tools").join(format!(".new-{}", t.folder)),
        Path::new("tools").join(&t.folder),
    );
    if new.exists() {
        std::fs::remove_dir_all(&new).map_err(say)?;
    }
    std::fs::create_dir_all(&new).map_err(say)?;
    let mut git = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["-c", "core.autocrlf=false", "archive", "--format=tar", "HEAD"])
        .stdout(Stdio::piped())
        .spawn()
        .map_err(say)?;
    let tar = Command::new("tar")
        .args(["-xmf", "-"])
        .current_dir(&new)
        .stdin(git.stdout.take().unwrap())
        .status()
        .map_err(say)?;
    if !git.wait().map_err(say)?.success() || !tar.success() {
        return Err(format!("could not read the last commit of {}", repo.display()));
    }
    patch(t, Path::new("patches"))?;
    let mut files = Vec::new();
    walk(&new, "", &mut |rel| files.push(rel.to_string())).map_err(say)?;
    let (gone, kept): (Vec<_>, Vec<_>) = files.into_iter().partition(|f| {
        LEAVE_OUT
            .iter()
            .copied()
            .chain(t.leave_out.iter().map(String::as_str))
            .any(|p| matches(p, f))
    });
    for f in &gone {
        std::fs::remove_file(new.join(f)).map_err(say)?;
    }
    drop_empty(&new).map_err(say)?;
    let mut found = Vec::new();
    for f in &kept {
        let path = new.join(f);
        let Ok(text) = String::from_utf8(std::fs::read(&path).map_err(say)?) else {
            continue;
        };
        let mut clean = rules.replace.iter().fold(text.clone(), |s, (a, b)| s.replace(a, b));
        if f.ends_with(".md") {
            clean = unlink(&clean, |link| new.join(f).parent().unwrap().join(link).exists());
        }
        if clean != text {
            std::fs::write(&path, clean).map_err(say)?;
        }
    }
    patch(t, &crate::user_home().join(".home-tools").join("patches"))?;
    walk(&new, "", &mut |f| {
        if let Ok(text) = std::fs::read_to_string(new.join(f)) {
            found.extend(must_stay(&text, rules).map(|n| format!("{}/{f}:{n}", t.folder)));
        }
    })
    .map_err(say)?;
    if found.is_empty() {
        if old.exists() {
            std::fs::remove_dir_all(&old).map_err(say)?;
        }
        std::fs::rename(&new, &old).map_err(say)?;
    } else {
        std::fs::remove_dir_all(&new).map_err(say)?;
    }
    Ok(found)
}

/// Applies `<dir>/<tool>.patch` to the new copy, when there is one.
fn patch(t: &Folder, dir: &Path) -> Result<(), String> {
    let patch = dir.join(format!("{}.patch", t.folder));
    if !patch.is_file() {
        return Ok(());
    }
    let done = Command::new("git")
        .args(["-c", "core.autocrlf=false", "apply", "--whitespace=nowarn"])
        .arg(format!("--directory=tools/.new-{}", t.folder))
        .arg(&patch)
        .status()
        .map_err(|e| format!("{}: {e}", t.folder))?;
    if done.success() {
        Ok(())
    } else {
        Err(format!("{} no longer fits the tool; make it again, or delete it", patch.display()))
    }
}

fn walk(dir: &Path, rel: &str, each: &mut impl FnMut(&str)) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let name = format!("{rel}{}", e.file_name().to_string_lossy());
        if e.file_type()?.is_dir() {
            walk(&e.path(), &format!("{name}/"), each)?
        } else {
            each(&name)
        }
    }
    Ok(())
}

fn drop_empty(dir: &Path) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        if p.is_dir() {
            drop_empty(&p)?;
            let _ = std::fs::remove_dir(&p); // fails unless empty
        }
    }
    Ok(())
}

pub fn matches(pattern: &str, file: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(start) => file.starts_with(start),
        None => file == pattern || file.strip_prefix(pattern).is_some_and(|r| r.starts_with('/')),
    }
}

/// Line numbers that still hold something that must not ship, in any case.
pub fn must_stay<'a>(text: &'a str, rules: &'a Rules) -> impl Iterator<Item = usize> + 'a {
    text.lines().enumerate().filter_map(|(n, line)| {
        let low = rules
            .allowed
            .iter()
            .fold(line.to_lowercase(), |s, a| s.replace(&a.to_lowercase(), ""));
        rules.must_not_ship.iter().any(|w| low.contains(&w.to_lowercase())).then_some(n + 1)
    })
}

/// `[text](path)` becomes `text`, and `![alt](path)` goes, when the copy does not have the path.
pub fn unlink(md: &str, exists: impl Fn(&str) -> bool) -> String {
    pass(&pass(md, true, &exists), false, &exists)
}

fn pass(md: &str, images: bool, exists: &impl Fn(&str) -> bool) -> String {
    let (mut out, mut rest) = (String::new(), md);
    while let Some(mid) = rest.find("](") {
        let end = rest[mid + 2..].find(')').map(|e| mid + 2 + e);
        if let (Some(open), Some(end)) = (rest[..mid].rfind('['), end) {
            let link = rest[mid + 2..end].split('#').next().unwrap_or("");
            let local = !link.is_empty() && !link.contains(':') && !link.contains(char::is_whitespace);
            if local && rest[..open].ends_with('!') == images && !exists(link) {
                out += if images { &rest[..open - 1] } else { &rest[..open] };
                out += if images { "" } else { &rest[open + 1..mid] };
                rest = &rest[end + 1..];
                continue;
            }
        }
        out += &rest[..mid + 2];
        rest = &rest[mid + 2..];
    }
    out + rest
}

#[cfg(test)]
pub fn rules(text: &str) -> Rules {
    toml::from_str(text).unwrap()
}
