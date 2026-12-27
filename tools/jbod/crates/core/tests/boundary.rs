//! The core must stay pure: it may not touch processes, the environment, the file system, the network, or Windows. Same idea as buy-check's "core must not gain networking".
use std::fs;
use std::path::Path;

fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Code with comments and string literals removed, so only real identifiers are looked at.
fn code_only(text: &str) -> String {
    let mut out = String::new();
    let (mut in_str, mut prev) = (false, ' ');
    for line in text.lines() {
        let line = line.split("//").next().unwrap_or("");
        for c in line.chars() {
            if c == '"' && prev != '\\' {
                in_str = !in_str;
            } else if !in_str {
                out.push(c);
            }
            prev = c;
        }
        out.push('\n');
    }
    out
}

/// Identifiers that mean "this touches the machine". Matched as whole words, so `use std::{fs, env}` and `std::process::exit` are both caught, and `defaults` is not.
const FORBIDDEN_WORDS: &[&str] = &[
    "fs",
    "env",
    "process",
    "net",
    "stdin",
    "stdout",
    "stderr",
    "windows",
    "windows_sys",
    "Command",
    "File",
    "OpenOptions",
    "SystemTime",
    "Instant",
    "thread",
    "TcpStream",
];

#[test]
fn the_core_cannot_reach_the_machine() {
    let mut files = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    assert!(files.len() >= 6, "found only {} source files: the boundary test is looking in the wrong place", files.len());
    let mut hits = Vec::new();
    for f in files {
        // a `#[cfg(test)]` module may use the file system for fixtures; the shipped code may not
        let text = fs::read_to_string(&f).unwrap();
        let shipped = text.split("#[cfg(test)]").next().unwrap_or("");
        for (n, line) in code_only(shipped).lines().enumerate() {
            for word in line.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()) {
                if FORBIDDEN_WORDS.contains(&word) {
                    hits.push(format!("{}:{}: `{}` in `{}`", f.display(), n + 1, word, line.trim()));
                }
            }
        }
    }
    assert!(hits.is_empty(), "the pure core touched the machine:\n{}", hits.join("\n"));
}

#[test]
fn the_boundary_test_would_catch_a_grouped_import() {
    let sneaky = "use std::{fs, env};\nfn f() { let _ = std::process::id(); }\nlet s = \"fs env\"; // fs env";
    let words: Vec<String> = code_only(sneaky).split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).map(String::from).collect();
    for expected in ["fs", "env", "process"] {
        assert!(words.iter().any(|w| w == expected), "{expected} must be seen in {words:?}");
    }
    assert_eq!(words.iter().filter(|w| *w == "fs").count(), 1, "the string literal and the comment are ignored");
}

#[test]
fn the_core_depends_on_nothing_that_could_reach_the_machine() {
    let manifest = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    for bad in ["windows", "wmi", "tokio", "reqwest", "tiny_http", "clap", "tempfile", "sha2"] {
        assert!(
            !manifest.contains(&format!("{bad} ")) && !manifest.contains(&format!("{bad}=")) && !manifest.contains(&format!("{bad}.")),
            "jbod_core must not depend on {bad}"
        );
    }
}
