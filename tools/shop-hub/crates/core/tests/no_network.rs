//! shop_core has no network code (docs/DESIGN.md, "Crates"). Three checks keep it that way:
//! 1. its direct dependencies are a fixed allow-list;
//! 2. nothing it depends on, however deep (from Cargo.lock), is a network or TLS crate;
//! 3. its source never names a socket, HTTP client or process-spawning API (a crate could
//!    otherwise shell out to curl or PowerShell).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const ALLOWED_DEPS: &[&str] = &["rusqlite", "serde", "serde_json", "time", "toml"];

const NETWORK_CRATES: &[&str] = &[
    "ureq", "reqwest", "hyper", "h2", "h3", "http", "tiny_http", "native-tls", "schannel", "rustls", "openssl",
    "openssl-sys", "curl", "curl-sys", "socket2", "mio", "tokio", "async-std", "quinn", "trust-dns-resolver",
    "hickory-resolver", "gift_check_fetch", "buy_check_ebay", "shop_sources", "shop_track", "shop_ui",
];

const BANNED_IN_SOURCE: &[&str] = &[
    "std::net",
    " net::",
    "{net::",
    "TcpStream",
    "TcpListener",
    "UdpSocket",
    "ToSocketAddrs",
    "SocketAddr",
    "ureq",
    "reqwest",
    "hyper::",
    "tiny_http",
    "native_tls",
    "Command::new",
    "process::Command",
    "WSAStartup",
    "winhttp",
    "wininet",
    "ws2_32",
    "urlmon",
    "URLDownloadToFile",
];

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn table_keys(doc: &toml::Table, name: &str) -> Vec<String> {
    doc.get(name).and_then(|v| v.as_table()).map(|t| t.keys().cloned().collect()).unwrap_or_default()
}

#[test]
fn direct_dependencies_are_the_allow_list() {
    let text = std::fs::read_to_string(manifest_dir().join("Cargo.toml")).unwrap();
    let doc: toml::Table = text.parse().unwrap();
    for dep in table_keys(&doc, "dependencies") {
        assert!(ALLOWED_DEPS.contains(&dep.as_str()), "shop_core must not depend on {dep:?} (no network code here)");
    }
    for section in ["dev-dependencies", "build-dependencies", "target"] {
        assert!(table_keys(&doc, section).is_empty(), "shop_core has no [{section}]; keep it that way");
    }
    assert!(!manifest_dir().join("build.rs").exists(), "no build script");
}

#[test]
fn nothing_shop_core_pulls_in_can_open_a_connection() {
    let lock_path = manifest_dir().join("..").join("..").join("Cargo.lock");
    let text = std::fs::read_to_string(&lock_path).expect("the workspace Cargo.lock");
    let doc: toml::Table = text.parse().unwrap();
    let mut deps: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for pkg in doc.get("package").and_then(|p| p.as_array()).expect("[[package]] entries") {
        let name = pkg.get("name").and_then(|n| n.as_str()).unwrap().to_string();
        let list = pkg
            .get("dependencies")
            .and_then(|d| d.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|d| d.as_str())
                    .map(|d| d.split_whitespace().next().unwrap_or("").to_string())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        deps.entry(name).or_default().extend(list);
    }
    assert!(deps.contains_key("shop_core"), "shop_core is in Cargo.lock");

    let mut seen = BTreeSet::new();
    let mut todo = vec!["shop_core".to_string()];
    while let Some(name) = todo.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        todo.extend(deps.get(&name).cloned().unwrap_or_default());
    }
    for bad in NETWORK_CRATES {
        assert!(!seen.contains(*bad), "shop_core depends (maybe indirectly) on {bad}; core has no network code");
    }
    assert!(seen.contains("rusqlite") && seen.contains("time"), "the walk found the real dependencies: {seen:?}");
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn source_names_no_socket_http_or_process_api() {
    let mut files = Vec::new();
    rust_files(&manifest_dir().join("src"), &mut files);
    assert!(files.len() >= 10, "found the sources: {files:?}");
    let mut hits = Vec::new();
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap();
        for (n, line) in text.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue; // prose may mention what is banned
            }
            for banned in BANNED_IN_SOURCE {
                if line.contains(banned) {
                    hits.push(format!("{}:{}: {banned}", f.display(), n + 1));
                }
            }
        }
    }
    assert!(hits.is_empty(), "network or process APIs in shop_core:\n{}", hits.join("\n"));
}

#[test]
fn the_scanner_would_catch_a_socket() {
    // The check above is only worth something if it fires: run it over a planted line.
    let planted = "    let s = std::net::TcpStream::connect(addr)?;";
    assert!(BANNED_IN_SOURCE.iter().any(|b| planted.contains(b)));
    let planted = "    use std::{fs, net::UdpSocket};";
    assert!(BANNED_IN_SOURCE.iter().any(|b| planted.contains(b)));
    let planted = "    std::process::Command::new(\"curl\")";
    assert!(BANNED_IN_SOURCE.iter().any(|b| planted.contains(b)));
}
