//! The window over real HTTP: the routes, the Host and Origin rules, and that nothing outside a certificate folder is ever served.
use std::io::{Read, Write};
use std::net::TcpStream;

use drive_flipper::cert;
use drive_flipper::store::{Store, StoredSmart};
use drive_flipper::ui;

fn raw(port: u16, request: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.write_all(request.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

fn get(port: u16, path: &str, host: &str, extra: &str) -> String {
    raw(port, &format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n{extra}Connection: close\r\n\r\n"))
}

fn status(resp: &str) -> u16 {
    resp.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0)
}

#[test]
fn the_window_serves_certificates_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store { root: dir.path().to_path_buf() };
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/sata-ssd-healthy.json")).unwrap();
    let s = drive_flipper::smart::parse(&text).unwrap();
    store.save_smart(&text, &StoredSmart { read_utc: "2026-11-06T01:00:00Z".into(), report: s.clone() }).unwrap();
    let c = cert::build(&s, "2026-11-06T01:00:00Z", None, None, "2026-11-06T02:00:00Z", "0.1.0").unwrap();
    let (_, hash) = store.write_cert(&c).unwrap();
    // a second drive with SMART only: listed, but its folder serves nothing
    let other = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/nvme-healthy.json")).unwrap();
    let o = drive_flipper::smart::parse(&other).unwrap();
    store.save_smart(&other, &StoredSmart { read_utc: "t".into(), report: o.clone() }).unwrap();
    std::fs::write(dir.path().join("protect.txt"), "serial SECRET\n").unwrap();

    let (server, port) = ui::bind(0).unwrap();
    let root = dir.path().to_path_buf();
    std::thread::spawn(move || ui::serve(server, port, root));
    let host = format!("127.0.0.1:{port}");

    let index = get(port, "/", &host, "");
    assert_eq!(status(&index), 200, "{index}");
    assert!(index.contains("Samsung SSD 860 EVO 500GB") && index.contains("WD Blue SN570 1TB"));
    assert!(index.contains("Content-Security-Policy: default-src 'none'"));
    assert!(!index.to_ascii_lowercase().contains("access-control-allow"));

    let api = get(port, "/api/drives", &host, "");
    assert!(api.contains(&hash), "the listing carries the certificate hash");

    let card = get(port, &format!("/cert/{}/certificate.html", s.serial), &host, "");
    assert_eq!(status(&card), 200);
    assert!(card.contains(&hash));
    assert_eq!(status(&get(port, &format!("/cert/{}/certificate.sha256", s.serial), &host, "")), 200);

    assert_eq!(status(&get(port, &format!("/cert/{}/certificate.html", o.serial), &host, "")), 404, "no certificate, nothing served");
    assert_eq!(status(&get(port, &format!("/cert/{}/smart-raw.json", s.serial), &host, "")), 404);
    assert_eq!(status(&get(port, "/cert/..%2Fprotect.txt/certificate.json", &host, "")), 404);
    assert_eq!(status(&get(port, "/cert/NOPE/certificate.json", &host, "")), 404);
    assert_eq!(status(&get(port, "/", "evil.example", "")), 421, "DNS rebinding is refused");
    assert_eq!(status(&get(port, "/api/drives", &host, "Origin: https://evil.example\r\n")), 403);
    assert_eq!(status(&raw(port, &format!("POST / HTTP/1.1\r\nHost: {host}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"))), 405);
}
