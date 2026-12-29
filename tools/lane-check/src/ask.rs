//! `lane-check league` and `lane-check deadlock`: what the window shows, as JSON. Deadlock answers by itself; League needs the
//! window's program, which holds the connection to the client.

use crate::deadlock::encode_query;
use serde_json::{json, Map, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

const LEAGUE: &str = "league what? state, scout, lookup id=NAME#TAG, match id=NUMBER, runes/apply index=N champion=NAME";
const DEADLOCK: &str = "deadlock what? heroes, items, hero id=N, me, search q=NAME, player id=N, match id=N; heroes, items and hero also take rank=all|low|mid|high";

type Pairs<'a> = Vec<(&'a str, &'a str)>;

fn pairs(words: &[String]) -> Result<Pairs<'_>, String> {
    words.iter().map(|w| w.split_once('=').ok_or(format!("{w:?} is not NAME=VALUE"))).collect()
}

fn query(pairs: &Pairs) -> String {
    pairs.iter().map(|(k, v)| format!("{k}={}", encode_query(v))).collect::<Vec<_>>().join("&")
}

/// The answer, or what the window would say instead of it.
fn read(status: u16, body: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_str(body).map_err(|_| format!("lane-check answered with code {status}"))?;
    match v["error"].as_str() {
        Some(e) if status != 200 => Err(e.to_string()),
        _ => Ok(v),
    }
}

pub fn deadlock(args: &[String], cache_dir: &Path) -> Result<Value, String> {
    let (what, rest) = args.split_first().ok_or(DEADLOCK)?;
    let query = query(&pairs(rest)?);
    let (status, body) = crate::deadlock::api(&format!("/api/dl/{what}"), &query, cache_dir).ok_or(DEADLOCK)?;
    read(status, &body)
}

pub fn league(args: &[String], port: u16) -> Result<Value, String> {
    let (what, rest) = args.split_first().ok_or(LEAGUE)?;
    let pairs = pairs(rest)?;
    let request = match what.as_str() {
        "state" | "scout" | "match" => format!("GET /api/{what}?{} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\n\r\n", query(&pairs)),
        "lookup" | "runes/apply" => {
            let body: Map<String, Value> = pairs.iter().map(|(k, v)| (k.to_string(), if *k == "index" { v.parse::<u64>().map_or(json!(v), |n| json!(n)) } else { json!(v) })).collect();
            let body = Value::from(body).to_string();
            format!("POST /api/{what} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nX-Lane-Check: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len())
        }
        _ => return Err(LEAGUE.to_string()),
    };
    let (status, body) = send(port, &request)?;
    read(status, &body)
}

fn send(port: u16, request: &str) -> Result<(u16, String), String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).map_err(|_| "Lane Check is not running. Start it first: lane-check ui --no-open".to_string())?;
    let broken = |e: std::io::Error| format!("Lane Check did not answer: {e}");
    stream.set_read_timeout(Some(Duration::from_secs(60))).map_err(broken)?;
    stream.write_all(request.as_bytes()).map_err(broken)?;
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).map_err(broken)?;
    let text = String::from_utf8_lossy(&bytes);
    let (head, body) = text.split_once("\r\n\r\n").ok_or("Lane Check sent half an answer")?;
    Ok((head.split(' ').nth(1).and_then(|code| code.parse().ok()).unwrap_or(0), body.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split('|').map(String::from).collect()
    }

    /// Answers one request with `answer` and returns what was asked.
    fn window(answer: &'static str) -> (u16, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = String::new();
            let mut part = [0u8; 2048];
            while !seen.contains("\r\n\r\n") || (seen.starts_with("POST") && !seen.ends_with('}')) {
                let n = stream.read(&mut part).unwrap();
                seen.push_str(&String::from_utf8_lossy(&part[..n]));
            }
            stream.write_all(answer.as_bytes()).unwrap();
            // Read until the other side hangs up, so the answer is not cut off.
            stream.shutdown(std::net::Shutdown::Write).unwrap();
            let _ = stream.read(&mut part);
            seen
        });
        (port, asked)
    }

    #[test]
    fn a_lookup_goes_to_the_window_with_its_marker() {
        let (port, asked) = window("HTTP/1.0 200 OK\r\n\r\n{\"name\":\"Someone\"}");
        assert_eq!(league(&words("lookup|id=Some One#1234"), port).unwrap()["name"], "Someone");
        let asked = asked.join().unwrap();
        assert!(asked.contains("X-Lane-Check: 1\r\n") && asked.ends_with(r#"{"id":"Some One#1234"}"#), "{asked}");
    }

    #[test]
    fn the_windows_own_words_say_why_not() {
        let (port, asked) = window("HTTP/1.0 409 Conflict\r\n\r\n{\"error\":\"The League client is not running.\"}");
        assert_eq!(league(&words("runes/apply|index=1"), port).unwrap_err(), "The League client is not running.");
        assert!(asked.join().unwrap().ends_with(r#"{"index":1}"#));
        assert!(league(&words("quit"), port).unwrap_err().starts_with("league what?"));
    }

    #[test]
    fn deadlock_checks_what_is_asked_before_going_online() {
        let nowhere = std::env::temp_dir().join("lane-check-ask");
        for (asked, says) in [("nothing", "deadlock what?"), ("hero|id=abc", "id must be"), ("heroes|rank=best", "rank must be"), ("search|q=", "q must be"), ("hero|7", "NAME=VALUE")] {
            assert!(deadlock(&words(asked), &nowhere).unwrap_err().contains(says), "{asked}");
        }
        assert_eq!(query(&vec![("q", "a b&c")]), "q=a%20b%26c");
    }
}
