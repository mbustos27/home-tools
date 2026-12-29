//! `gamenight ask`: everything the page can do, as a command that prints JSON. Asks the Game Night that runs, else works on the data itself.

use crate::app::App;
use crate::util::Json;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

pub const HELP: &str = "gamenight ask WHAT [NAME=VALUE ...]    prints JSON; works whether or not Game Night is open

Picking
  pick, preview, finalists, plan   where=couch|online  len=quick|evening|long  n=PLAYERS  A=silly,cozy
                                   platform=NAME  gap=1..5  owned=true  fresh=true  one=true
  similar title=T                  games like it
  confirm title=T                  this is tonight's game; it goes in the history
  veto title=T  |  clear-vetoes    not tonight
  turn who=ID                      whose pick it is
  launch title=T [dry=true]        start the game (dry: only say what would start)
The shelf
  bootstrap                        games, players, settings: everything the page starts with
  library                          installed games that are not on the shelf yet
  games, library/import            add or change games: JSON from a pipe, see below
  games/delete title=T             take a game off the shelf
  marks title=T who=ID mark=loved|curious|pass|meh|played    without mark: clears it
  progress title=T note=TEXT ongoing=true
  scrape title=T provider=NAME     look the game up; providers lists the names
  sample                           add the made-up example games
Play sessions
  now                              what is being played
  session/end id=S  |  session/rate id=S who=ID rating=up|down|skip
  session/outcome id=S outcome=again|done|finished
  session/started id=S ok=true  |  session/dismiss id=S
Looking back
  history, nights, memories, taste, weights, health, export  |  recap days=30  |  year y=2027
The rest
  mode mode=couch|online  |  settings NAME=VALUE  |  wishlist  |  refresh  |  steam/refresh
  repair-moved, folder-suggestions, providers, import

Nested data goes in as JSON from a pipe, with - in place of NAME=VALUE:
  type game.json | gamenight ask games -        {\"create\": true, \"game\": {...}}, the shape `export` shows
--port and --data-dir work here too.";

/// These are text even when they look like a number.
const TEXT: [&str; 11] = ["title", "oldTitle", "who", "id", "note", "rating", "outcome", "mark", "mode", "provider", "platform"];
/// These want what was given inside `filters`.
const FILTERED: [&str; 4] = ["pick", "preview", "finalists", "plan"];

/// NAME=VALUE words as the JSON the page would send.
fn body(what: &str, words: &[String]) -> Result<Option<Value>, String> {
    let mut d = serde_json::Map::new();
    for w in words {
        let (k, v) = w.split_once('=').ok_or(format!("{w:?} is not NAME=VALUE"))?;
        let v = if TEXT.contains(&k) {
            json!(v)
        } else if matches!(k, "A" | "B" | "seen") && !v.starts_with('[') {
            v.split(',').map(str::trim).filter(|x| !x.is_empty()).collect()
        } else {
            serde_json::from_str(v).unwrap_or(json!(v))
        };
        d.insert(k.into(), v);
    }
    if FILTERED.contains(&what) && !d.contains_key("filters") {
        let seen = d.remove("seen").unwrap_or(json!([]));
        return Ok(Some(json!({"filters": d, "seen": seen})));
    }
    Ok((!d.is_empty()).then_some(d.into()))
}

/// The words after `ask`, without the program's own options.
fn words(args: &[String]) -> Vec<String> {
    let mut out = vec![];
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--port" | "--data-dir" => {
                it.next();
            }
            _ => out.push(a.clone()),
        }
    }
    out
}

pub fn run(args: &[String], app: &App, port: u16) -> Result<Json, String> {
    let w = words(args);
    let (what, rest) = w.split_first().ok_or("ask what? `gamenight ask --help` has the list")?;
    let d = if rest == ["-"] {
        let mut t = String::new();
        std::io::stdin().read_to_string(&mut t).map_err(|e| e.to_string())?;
        Some(serde_json::from_str(t.trim_start_matches('\u{feff}')).map_err(|e| format!("the piped text is not JSON: {e}"))?)
    } else {
        body(what, rest)?
    };
    if crate::server::already_running(port) && open_on(port, &app.paths.data)? {
        return over_http(port, what, d.as_ref());
    }
    crate::server::answer(app, what, d.as_ref())
}

/// The Game Night on this port works on this data folder. With another folder it is left alone.
fn open_on(port: u16, data: &std::path::Path) -> Result<bool, String> {
    let theirs = over_http(port, "bootstrap", None)?["settings"]["dataDir"].as_str().map(std::path::PathBuf::from);
    let theirs = theirs.ok_or("an older Game Night is open; close it first")?;
    let full = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or(p.into());
    Ok(full(&theirs) == full(data))
}

/// The open Game Night has the shelf in memory, so a change goes through it.
fn over_http(port: u16, what: &str, d: Option<&Value>) -> Result<Json, String> {
    let get = d.is_none() || crate::server::reads_with_words(what);
    let (code, text) = if get {
        let q: Vec<String> = d.and_then(Value::as_object).into_iter().flatten().map(|(k, v)| format!("{k}={v}")).collect();
        send(port, &format!("GET /api/{what}?{} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\n\r\n", q.join("&")))?
    } else {
        (404, String::new())
    };
    let (code, text) = if code == 404 && !(get && d.is_some()) {
        let (_, page) = send(port, &format!("GET / HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\n\r\n"))?;
        let token =
            page.split_once("name=\"gn-token\" content=\"").and_then(|(_, r)| r.split('"').next()).ok_or("the open Game Night did not answer as expected")?;
        let b = d.unwrap_or(&json!({})).to_string();
        send(port, &format!("POST /api/{what} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nX-GameNight-Token: {token}\r\nContent-Length: {}\r\n\r\n{b}", b.len()))?
    } else {
        (code, text)
    };
    let v: Value = serde_json::from_str(&text).map_err(|_| format!("the open Game Night answered with code {code}"))?;
    match v.get("error").and_then(Value::as_str) {
        Some(e) if code != 200 => Err(e.into()),
        _ => Ok(v),
    }
}

fn send(port: u16, req: &str) -> Result<(u16, String), String> {
    let e = |e: std::io::Error| format!("the open Game Night did not answer: {e}");
    let mut c = TcpStream::connect(("127.0.0.1", port)).map_err(e)?;
    c.set_read_timeout(Some(Duration::from_secs(120))).map_err(e)?;
    c.write_all(req.as_bytes()).map_err(e)?;
    let mut b = vec![];
    c.read_to_end(&mut b).map_err(e)?;
    let t = String::from_utf8_lossy(&b);
    let (head, body) = t.split_once("\r\n\r\n").ok_or("the open Game Night sent half an answer")?;
    Ok((head.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0), body.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn w(t: &str) -> Vec<String> {
        t.split('|').map(String::from).collect()
    }

    #[test]
    fn it_answers_the_same_open_or_not() {
        let d = std::env::temp_dir().join(format!("gn-ask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let app = Arc::new(App::new(d.clone()));
        let run = crate::server::start(app.clone(), 0).unwrap();
        // Port 1: nothing runs there.
        for port in [1, run.port] {
            let ask = |t: &str| super::run(&w(t), &app, port);
            assert_eq!(ask("sample").err(), None, "{port}");
            let games = ask("bootstrap").unwrap()["games"].as_array().unwrap().len();
            assert!(games > 1);
            let won = ask("pick|where=couch|n=2").unwrap();
            let title = won["winner"].as_str().unwrap().to_string();
            assert!(ask(&format!("veto|title={title}")).unwrap()["vetoes"].as_array().unwrap().iter().any(|v| *v == json!(title)));
            assert_eq!(ask("clear-vetoes").unwrap()["vetoes"], json!([]));
            assert!(ask(&format!("launch|title={title}|dry=true")).unwrap()["started"] == json!(false));
            assert!(ask("recap|days=30").is_ok() && ask("year|y=2027").is_ok() && ask("taste").is_ok());
            assert!(ask("veto|title=No such game").is_err());
            assert_eq!(ask("nothing").unwrap_err(), "not found");
            assert!(ask("pick|couch").unwrap_err().contains("NAME=VALUE"));
        }
        // Another data folder: the open one is not asked and not changed.
        let other = App::new(d.join("other"));
        let games = |a: &App, port| super::run(&w("bootstrap"), a, port).unwrap()["games"].as_array().unwrap().len();
        assert_eq!((games(&other, run.port), games(&app, run.port) > 1), (0, true));
        run.server.unblock();
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn words_become_what_the_page_sends() {
        assert_eq!(body("pick", &w("A=silly, cozy|n=3")).unwrap().unwrap(), json!({"filters": {"A": ["silly", "cozy"], "n": 3}, "seen": []}));
        assert_eq!(body("veto", &w("title=2048")).unwrap().unwrap(), json!({"title": "2048"}));
        assert_eq!(words(&w("--port|1|now|--data-dir|x")), ["now"]);
    }
}
