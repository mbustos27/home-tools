//! The read-only window: one page on 127.0.0.1 showing the plan and the biggest folders.
//! Same rules as the other local windows: only 127.0.0.1/localhost on its own port, a strict
//! Content-Security-Policy, nothing from the drive parsed as markup, the page runs no command.
//! It stops on the page's Stop button (same origin only) or Ctrl+C in the terminal.

use crate::fmt::{date, gb, gb2, html};
use crate::kinds::Ctx;
use crate::plan::age;
use crate::report::{self, DriveScan};
use std::borrow::Cow;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

const CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; script-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// The look shared by the local windows (space-hunter and the tools built on it).
pub const CSS: &str = r#"
:root{color-scheme:light dark;--bg:light-dark(#e8effa, #040915);--ink:light-dark(#101c34, #eff2f7);--mute:light-dark(#3e4d69, #bcc5d3);--line:light-dark(#cdd6e8, #2a374e);--panel:light-dark(#fbfcfe, #10192a);--acc:light-dark(#1251cc, #7caafe);--over:#c40d52;--track:light-dark(#dae3f3, #1f2a3f)}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--ink);font:1rem/1.5 system-ui,sans-serif}
main{max-width:75rem;margin:0 auto;padding:1.5rem 1.25rem}
header{display:flex;justify-content:space-between;align-items:center;gap:1rem;flex-wrap:wrap}
nav{display:flex;gap:.25rem 1.25rem;flex-wrap:wrap;margin:.5rem 0} nav a{color:var(--acc);padding:.6rem 0}
h1{margin:0;font-size:1.75rem} h2{margin:0 0 .5rem} .mute{color:var(--mute);font-size:.9rem;margin:.25rem 0}
.drives{display:grid;grid-template-columns:repeat(auto-fit,minmax(20rem,1fr));gap:1rem;margin:1.25rem 0}
.drive{border:1px solid var(--line);border-radius:.6rem;padding:1rem}
.bar{position:relative;height:1.1rem;background:var(--track);border-radius:.25rem;margin-bottom:.5rem}
.fill{height:100%;background:var(--acc);border-radius:.25rem} .fill.over{background:var(--over)}
.lim{position:absolute;top:-.25rem;bottom:-.25rem;width:3px;background:var(--ink)}
table{width:100%;border-collapse:collapse;margin:.5rem 0 1.5rem} th,td{text-align:left;padding:.5rem;border-bottom:1px solid var(--line);vertical-align:top}
.num{text-align:right;font-variant-numeric:tabular-nums;white-space:nowrap} .path{word-break:break-all}
code{background:var(--panel);padding:.1rem .4rem;border-radius:.25rem;font-size:.9rem;word-break:break-all}
button{font:inherit;min-height:44px;padding:0 1rem;border-radius:.5rem;border:1px solid var(--line);background:var(--panel);color:var(--ink);cursor:pointer}
button:focus-visible{outline:3px solid var(--acc);outline-offset:2px} .cmd{margin-top:.4rem;display:flex;gap:.5rem;align-items:center;flex-wrap:wrap}
@media (forced-colors:active){.fill,.lim{forced-color-adjust:none}}
@media (prefers-reduced-motion:reduce){*{transition:none!important}}
@media print{button{display:none}body{background:#fff;color:#000}}
"#;

/// Copy buttons (`button[data-c]` names the element to copy) and the Stop button (`#stop`, `#state`).
pub const APP_JS: &str = r#"document.querySelectorAll('button[data-c]').forEach(b => b.addEventListener('click', async () => {
  const text = document.getElementById(b.dataset.c).textContent;
  try { await navigator.clipboard.writeText(text); b.textContent = 'Copied'; }
  catch (e) { b.textContent = 'Copy failed: select the text'; }
}));
const stop = document.getElementById('stop');
stop.addEventListener('click', async () => {
  stop.disabled = true;
  try { await fetch('/stop', { method: 'POST' }); } catch (_) {}
  document.getElementById('state').textContent = 'The window has stopped. This tab can be closed.';
});
"#;

/// `move_sections` is what could move and the moves so far, from `caches::page`.
pub fn page(scans: &[DriveScan], ctx: &Ctx, min_bytes: u64, sense: Option<&crate::drives::StorageSense>, move_sections: &str) -> String {
    let (items, small) = report::plan_items(scans, ctx, min_bytes);
    let mut drives = String::new();
    for ds in scans {
        let found: u64 = items.iter().filter(|i| i.drive == ds.target.label).map(|i| i.bytes).sum();
        let bar = match (ds.used_pct(), ds.limit) {
            (Some(p), Some(l)) => format!(
                "<div class=bar aria-hidden=true><div class=\"fill{}\" style=\"width:{p:.1}%\"></div><div class=lim style=\"left:{l}%\"></div></div>",
                if p > l as f64 { " over" } else { "" }
            ),
            (Some(p), None) => format!("<div class=bar aria-hidden=true><div class=fill style=\"width:{p:.1}%\"></div></div>"),
            _ => String::new(),
        };
        drives.push_str(&format!(
            "<section class=drive><h2>{}</h2>{bar}<p>{}</p><p class=mute>{}</p>{}{}</section>",
            html(&ds.target.label),
            html(&report::drive_line(ds, found)),
            html(&report::coverage_line(ds)),
            report::skipped_line(&ds.scan)
                .map(|u| format!("<p class=mute>{}</p>", html(&u)))
                .unwrap_or_default(),
            report::unreadable_line(&ds.scan)
                .map(|u| format!("<p class=mute>{}</p>", html(&u)))
                .unwrap_or_default()
        ));
    }
    let mut plan = String::new();
    for (n, i) in items.iter().enumerate() {
        plan.push_str(&format!(
            "<tr><td class=num>{}</td><td>{}</td><td>{}</td><td>{}</td><td><div class=path>{}</div><div class=cmd><code id=c{n}>{}</code><button type=button data-c=c{n}>Copy</button></div>{}</td></tr>",
            gb2(i.bytes),
            html(&i.drive),
            html(i.kind.label()),
            html(&age(i.newest, ctx.now)),
            html(&i.path.display().to_string()),
            html(&i.command),
            if i.note.is_empty() {
                String::new()
            } else {
                format!("<div class=mute>{}</div>", html(&i.note))
            }
        ));
    }
    let total: u64 = items.iter().map(|i| i.bytes).sum();
    let not_listed = if small.is_empty() {
        String::new()
    } else {
        format!(
            "<p class=mute>Not listed: {} items under {} MB, {} GB in all.</p>",
            small.len(),
            min_bytes / 1_048_576,
            gb(small.iter().map(|i| i.bytes).sum())
        )
    };
    let mut tops = String::new();
    for ds in scans {
        tops.push_str(&format!(
            "<h3>{}</h3><table><thead><tr><th class=num>GB</th><th>Last changed</th><th>Kind</th><th>Folder</th></tr></thead><tbody>",
            html(&ds.target.label)
        ));
        for d in report::top_folders(&ds.scan.root, ctx, 25) {
            tops.push_str(&format!(
                "<tr><td class=num>{}</td><td>{}</td><td>{}</td><td class=path>{}</td></tr>",
                gb2(d.total_bytes),
                date(d.newest),
                html(report::kind_label(d, ctx)),
                html(&d.path.display().to_string())
            ));
        }
        tops.push_str("</tbody></table>");
    }
    let mut changed = String::new();
    for ds in scans {
        let Some(cs) = &ds.changes else { continue };
        changed.push_str(&format!(
            "<h3>{}</h3><p>{}</p>",
            html(&ds.target.label),
            html(&crate::changes::summary(cs, ctx.now))
        ));
        if cs.rows.is_empty() {
            changed.push_str(&format!(
                "<p class=mute>No folder grew or shrank by {} or more.</p>",
                crate::changes::min_label(cs.min_bytes)
            ));
            continue;
        }
        changed.push_str("<table><thead><tr><th class=num>Change GB</th><th class=num>Then</th><th class=num>Now</th><th>Folder</th></tr></thead><tbody>");
        for c in &cs.rows {
            let note = if c.note.is_empty() {
                String::new()
            } else {
                format!(" <span class=mute>({})</span>", c.note)
            };
            changed.push_str(&format!(
                "<tr><td class=num>{}</td><td class=num>{}</td><td class=num>{}</td><td class=path>{}{note}</td></tr>",
                crate::changes::signed_gb(c.delta()),
                gb2(c.before),
                gb2(c.after),
                html(&c.path)
            ));
        }
        changed.push_str(&format!(
            "</tbody></table><p class=mute>Folders that changed by {} or more.</p>",
            crate::changes::min_label(cs.min_bytes)
        ));
    }
    if !changed.is_empty() {
        changed = format!("<h2 id=changed>Changed since the last read</h2>{changed}");
    }
    let changed_link = if changed.is_empty() { "" } else { "<a href=#changed>Changes</a> " };
    let sense = sense
        .map(|s| format!("<p class=mute>{}</p>", html(&report::sense_line(s))))
        .unwrap_or_default();
    let stamp = html(&crate::fmt::local_stamp());
    format!(
        r#"<!DOCTYPE html><html lang=en><head><meta charset=utf-8><meta name=viewport content="width=device-width,initial-scale=1"><title>Space Hunter</title>
<style>{css}</style></head><body><main>
<header><h1>Space Hunter</h1><button type=button id=stop>Stop window</button></header>
<p id=state role=status class=mute>Read {stamp}. This page does not refresh: run the command again for a new read. space-hunter ran none of the commands below.</p>
<noscript><p class=mute>Copy and Stop need JavaScript. Select a command to copy it; press Ctrl+C in the terminal to stop.</p></noscript>
<nav aria-label="On this page"><a href=#plan>Reclaim plan</a> <a href=#move>Could move</a> <a href=#moves>Moved</a> {changed_link}<a href=#folders>Folders</a></nav>
{sense}<div class=drives>{drives}</div>
<h2 id=plan>Reclaim plan: {total_gb} GB in {count} items</h2>
<table><thead><tr><th class=num>GB</th><th>Drive</th><th>Kind</th><th>Changed</th><th>Path and command</th></tr></thead><tbody>{plan}</tbody></table>{not_listed}
{move_sections}
{changed}<h2 id=folders>Where the space sits</h2>{tops}
</main><script src="/app.js"></script></body></html>"#,
        css = CSS,
        total_gb = gb(total),
        count = items.len(),
    )
}

/// Serves `page` until Stop is pressed. Returns an error sentence if the port is taken.
pub fn serve(page: &str, port: u16, open: Option<&dyn Fn(&str)>) -> Result<(), String> {
    serve_as(page, port, "space-hunter ui <drives>", open)
}

/// Serves `page` until Stop is pressed; `cmd` is the command named when the port is in use.
/// `open` gets the page's address once the port is listening (`Some(&open_url)`, or None for --no-open).
pub fn serve_as(page: &str, port: u16, cmd: &str, open: Option<&dyn Fn(&str)>) -> Result<(), String> {
    let url = format!("http://127.0.0.1:{port}/");
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|_| {
        format!(
            "Port {port} is in use. If the window is already running, it is at {url}\nAnother port: {cmd} --port {}",
            port.wrapping_add(1)
        )
    })?;
    println!("Window: {url}  (Stop button on the page, or Ctrl+C here, ends it)");
    if let Some(open) = open {
        open(&url);
    }
    for stream in listener.incoming().flatten() {
        if handle(stream, page, port) {
            println!("Window stopped.");
            break;
        }
    }
    Ok(())
}

/// Opens a local window's address in the default browser.
pub fn open_url(url: &str) {
    if !url.starts_with("http://127.0.0.1:") {
        return;
    }
    #[cfg(windows)]
    let r = std::process::Command::new("explorer").arg(url).spawn();
    #[cfg(not(windows))]
    let r = std::process::Command::new("xdg-open").arg(url).spawn();
    if r.is_err() {
        println!("Open {url} in your browser.");
    }
}

/// Answers one request. Returns true when the window should stop.
fn handle(mut s: TcpStream, page: &str, port: u16) -> bool {
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    while buf.len() < 16 * 1024 && !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        match s.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    let req = String::from_utf8_lossy(&buf);
    let r = route(&req, page, port);
    let head_only = req.starts_with("HEAD ");
    let _ = write!(
        s,
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nContent-Security-Policy: {CSP}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
        r.status,
        reason(r.status),
        r.ctype,
        r.body.len()
    );
    if !head_only {
        let _ = s.write_all(r.body.as_bytes());
    }
    let _ = s.flush();
    r.stop
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        403 => "Forbidden",
        404 => "Not Found",
        _ => "Method Not Allowed",
    }
}

pub struct Reply<'a> {
    pub status: u16,
    pub ctype: &'static str,
    pub body: Cow<'a, str>,
    pub stop: bool,
}

/// The answer to a raw request. Pure, so tests can call it.
pub fn route<'a>(req: &str, page: &'a str, port: u16) -> Reply<'a> {
    const TEXT: &str = "text/plain; charset=utf-8";
    let deny = |status: u16, msg: &'static str| Reply {
        status,
        ctype: TEXT,
        body: msg.into(),
        stop: false,
    };
    let first = req.lines().next().unwrap_or_default();
    let mut parts = first.split_whitespace();
    let (method, path) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    let header = |name: &str| -> Option<String> {
        req.lines().skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_string())
        })
    };
    let hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !header("host").is_some_and(|h| hosts.iter().any(|ok| h.eq_ignore_ascii_case(ok))) {
        return deny(403, "This window answers only http://127.0.0.1 on its own port.");
    }
    let origin_ok = header("origin").is_none_or(|o| hosts.iter().any(|h| o.eq_ignore_ascii_case(&format!("http://{h}"))));
    let site_ok = header("sec-fetch-site").is_none_or(|s| s == "same-origin" || s == "none");
    if !origin_ok || !site_ok {
        return deny(403, "Requests from other sites are refused.");
    }
    match (method, path) {
        ("GET" | "HEAD", "/") => Reply {
            status: 200,
            ctype: "text/html; charset=utf-8",
            body: page.into(),
            stop: false,
        },
        ("GET" | "HEAD", "/app.js") => Reply {
            status: 200,
            ctype: "text/javascript; charset=utf-8",
            body: APP_JS.into(),
            stop: false,
        },
        // Stop needs a same-origin fetch: browsers send Origin on every POST.
        ("POST", "/stop") if header("origin").is_some() => Reply {
            status: 200,
            ctype: TEXT,
            body: "stopped".into(),
            stop: true,
        },
        ("POST", "/stop") => deny(403, "Stop works only from the window's own page."),
        ("GET" | "HEAD", _) => deny(404, "Not found."),
        _ => deny(405, "Read-only window."),
    }
}

#[cfg(test)]
mod tests {
    use super::{route, serve_as};
    use std::cell::RefCell;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn the_browser_is_sent_to_the_page_once_it_answers_and_not_when_the_port_is_taken() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let seen = RefCell::new(Vec::new());
        let client = RefCell::new(None);
        // The stand-in browser asks the page to stop, from the page's own address.
        let browser = |url: &str| {
            seen.borrow_mut().push(url.to_string());
            let mut s = TcpStream::connect(("127.0.0.1", port)).expect("the port listens before the browser opens");
            write!(
                s,
                "POST /stop HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\n\r\n"
            )
            .unwrap();
            *client.borrow_mut() = Some(s);
        };
        serve_as("page", port, "tool ui", Some(&browser)).unwrap();
        let mut answer = String::new();
        client.borrow_mut().take().unwrap().read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert_eq!(*seen.borrow(), [format!("http://127.0.0.1:{port}/")]);

        let taken = TcpListener::bind("127.0.0.1:0").unwrap();
        let p = taken.local_addr().unwrap().port();
        let e = serve_as("page", p, "tool ui", Some(&browser)).unwrap_err();
        assert!(
            e.contains(&format!("Port {p} is in use")) && e.contains(&format!("it is at http://127.0.0.1:{p}/")),
            "{e}"
        );
        assert_eq!(seen.borrow().len(), 1, "no browser when the port is taken");
    }

    #[test]
    fn host_origin_and_method_rules() {
        let ok = "GET / HTTP/1.1\r\nHost: 127.0.0.1:8787\r\n\r\n";
        assert_eq!(route(ok, "<!DOCTYPE html>", 8787).status, 200);
        assert_eq!(route("GET /app.js HTTP/1.1\r\nHost: localhost:8787\r\n\r\n", "", 8787).status, 200);
        assert_eq!(route("GET / HTTP/1.1\r\nHost: evil.example:8787\r\n\r\n", "", 8787).status, 403);
        assert_eq!(route("GET / HTTP/1.1\r\n\r\n", "", 8787).status, 403);
        let cross_get = "GET / HTTP/1.1\r\nHost: 127.0.0.1:8787\r\nSec-Fetch-Site: cross-site\r\n\r\n";
        assert_eq!(route(cross_get, "", 8787).status, 403);
        assert_eq!(route("POST /stop HTTP/1.1\r\nHost: 127.0.0.1:8787\r\n\r\n", "", 8787).status, 403);
        let cross = "POST /stop HTTP/1.1\r\nHost: 127.0.0.1:8787\r\nOrigin: http://evil.example\r\n\r\n";
        assert!(!route(cross, "", 8787).stop);
        let same = "POST /stop HTTP/1.1\r\nHost: localhost:8787\r\nOrigin: http://localhost:8787\r\nSec-Fetch-Site: same-origin\r\n\r\n";
        assert!(route(same, "", 8787).stop);
        assert_eq!(route("DELETE / HTTP/1.1\r\nHost: 127.0.0.1:8787\r\n\r\n", "", 8787).status, 405);
    }
}
