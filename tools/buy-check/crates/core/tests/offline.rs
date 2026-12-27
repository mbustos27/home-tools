//! The core must stay free of network code; only the buy_check_ebay crate talks to the
//! internet. This fails if someone adds a networking dependency or networking code to
//! the core.

use std::path::Path;

const ALLOWED: &[&str] = &["serde", "serde_json", "toml"];

fn dep_names(table: &toml::Value) -> Vec<String> {
    table.as_table().map(|t| t.keys().cloned().collect()).unwrap_or_default()
}

#[test]
fn core_has_no_network_dependencies() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
    let manifest: toml::Value = toml::from_str(&text).unwrap();
    let mut names = Vec::new();
    for key in ["dependencies", "dev-dependencies", "build-dependencies"] {
        if let Some(t) = manifest.get(key) {
            names.extend(dep_names(t));
        }
    }
    // [target.'cfg(…)'.dependencies] and friends
    if let Some(targets) = manifest.get("target").and_then(|t| t.as_table()) {
        for spec in targets.values() {
            for key in ["dependencies", "dev-dependencies", "build-dependencies"] {
                if let Some(t) = spec.get(key) {
                    names.extend(dep_names(t));
                }
            }
        }
    }
    let unexpected: Vec<_> = names.iter().filter(|n| !ALLOWED.contains(&n.as_str())).collect();
    assert!(unexpected.is_empty(), "core gained dependencies: {unexpected:?}");
}

#[test]
fn core_source_has_no_networking_code() {
    let forbidden = ["std::net", "TcpStream", "UdpSocket", "Command::new", "process::Command"];
    let mut stack = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
    let mut checked = 0;
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                for word in forbidden {
                    assert!(!text.contains(word), "{} contains {word}", path.display());
                }
                checked += 1;
            }
        }
    }
    assert!(checked >= 9, "expected to scan the core source, scanned {checked} files");
}
