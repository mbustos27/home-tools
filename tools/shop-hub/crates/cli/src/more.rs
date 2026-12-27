//! Buy Check, Gift Check and Resale Search inside shop-hub: their commands (`shop gear`, `shop gift`,
//! `shop resale`) and their windows, each still at its own address because Buy Check's browser
//! extension and Gift Check's capture scripts know theirs.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use buy_check_core::Edition;

/// Runs one of the three with its own arguments. Returns the exit code.
pub fn gear(args: &[String]) -> i32 {
    match args.split_first() {
        Some((first, rest)) if first == "--business" => buy_check_ui::command(Edition::Business, rest),
        _ => buy_check_ui::command(Edition::Personal, args),
    }
}

pub fn gift(args: &[String]) -> i32 {
    gift_check::main_entry(args.to_vec())
}

pub fn resale(args: &[String]) -> i32 {
    resale_search::main_entry(args.iter().map(Into::into), "shop resale")
}

struct Window {
    port: u16,
    /// The page's title, so another program on the port is not taken for it.
    title: &'static str,
    serve: fn(),
}

fn window(tool: &str) -> Option<Window> {
    Some(match tool {
        "gear" => Window {
            port: buy_check_ui::port(Edition::Personal),
            title: "<title>buy-check",
            serve: || {
                let _ = buy_check_ui::serve(Edition::Personal, || {});
            },
        },
        "gift" => Window {
            port: 8781,
            title: "<title>gift-check",
            serve: || {
                gift_check::main_entry(vec!["ui".into(), "--no-open".into()]);
            },
        },
        "resale" => Window {
            port: resale_search::ui::PORT,
            title: "<title>resale-search",
            serve: || {
                let _ = resale_search::ui::serve(resale_search::ui::PORT, false, resale_search::store::data_dir());
            },
        },
        _ => return None,
    })
}

/// What answers on a port of this computer: None when nothing does.
fn page(port: u16) -> Option<String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(300)).ok()?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let mut text = Vec::new();
    if write!(s, "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").is_ok() {
        let _ = s.take(64 * 1024).read_to_end(&mut text);
    }
    Some(String::from_utf8_lossy(&text).into_owned())
}

/// The address of a window, started in this process unless it is already open.
pub fn open(tool: &str) -> Result<String, String> {
    let w = window(tool).ok_or("There is no such window.")?;
    let url = format!("http://127.0.0.1:{}/", w.port);
    let ours = |p: String| if p.contains(w.title) { Ok(url.clone()) } else { Err(format!("Another program is using {url}.")) };
    if let Some(p) = page(w.port) {
        return ours(p);
    }
    std::thread::spawn(w.serve);
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
        if let Some(p) = page(w.port) {
            return ours(p);
        }
    }
    Err(format!("{url} did not start. The window running shop-hub shows why."))
}
