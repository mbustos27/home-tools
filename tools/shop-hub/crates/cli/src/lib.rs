//! shop-hub's `shop` command: wires the crates together.
//!
//! - [`cli`]: the command line (clap).
//! - [`commands`]: every command, writing plain text (or `--json`) to any writer, over an
//!   injectable [`commands::Env`] (web, clock, tracking clients, toasts, jitter seed).
//! - [`runner`]: `watch check`, `track refresh` and `check`, testable with fake stores and clocks.
//! - [`adapters`]: the crates' traits backed by the database (host manners, quota counters) and
//!   carrier detection for `orders ingest`.
//! - [`backend`]: the window's backend over the real database and clients.
//! - [`toast`]: Windows toasts (registration is the user's own command).
//! - [`mail`]: an order's return deadline and the email row about it, kept as one.
//! - [`more`]: Buy Check, Gift Check and Resale Search as commands and windows of shop-hub.
//! - [`config`], [`ops`], [`show`]: config.toml, shared operations, text helpers.

pub mod adapters;
pub mod backend;
pub mod cli;
pub mod commands;
pub mod config;
pub mod mail;
pub mod more;
pub mod ops;
pub mod runner;
pub mod show;
pub mod toast;

use std::sync::Arc;

use clap::Parser;
use shop_core::jitter::{Rng, SplitMix64};
use shop_core::paths;
use shop_sources::{Http, SystemClock};
use shop_track::{Deps, Trackers, UreqHttp};

use crate::cli::{Cli, Cmd};
use crate::commands::{Env, KeyInfo};
use crate::runner::Net;

/// The window's key list: whether each service has a key. Never the values.
pub fn key_statuses(k: &KeyInfo) -> Vec<shop_ui::KeyStatus> {
    let mut v: Vec<shop_ui::KeyStatus> =
        k.keys.status().into_iter().map(|(s, on)| shop_ui::KeyStatus { service: s.id().to_string(), configured: on }).collect();
    v.push(shop_ui::KeyStatus { service: "ebay".into(), configured: matches!(k.ebay, Ok(Some(_))) });
    v
}

/// The `shop` program with live clients. Returns the process exit code.
pub fn main_entry() -> i32 {
    let cli = Cli::parse();
    match &cli.cmd {
        Cmd::Inbox { args } => return i32::from(inbox_ledger::cli::main_entry(args, "shop inbox")),
        Cmd::Gear { args } => return more::gear(args),
        Cmd::Gift { args } => return more::gift(args),
        Cmd::Resale { args } => return more::resale(args),
        _ => {}
    }
    match run_live(cli) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("shop: {e}");
            1
        }
    }
}

fn run_live(cli: Cli) -> Result<(), String> {
    let data_dir = paths::data_dir().map_err(|e| e.message().to_string())?;
    let keys = KeyInfo::load(&data_dir, |name| std::env::var(name).ok());
    let db_path = data_dir.join(paths::DB_FILE);
    let ledger = Arc::new(adapters::DbLedger::new(&db_path));
    let trackers = Arc::new(Trackers::new(&keys.keys, Deps::new(Arc::new(UreqHttp::new()), Arc::new(shop_track::SystemClock), ledger)));

    if let Cmd::Ui(ui) = &cli.cmd {
        std::fs::create_dir_all(&data_dir).map_err(|e| format!("cannot create {}: {e}", data_dir.display()))?;
        let config = config::load(&data_dir)?;
        let backend = backend::LiveBackend::new(db_path, Arc::new(Http::new()), Arc::new(SystemClock), trackers, key_statuses(&keys), config)?;
        return shop_ui::serve(ui.port, Arc::new(backend), !ui.no_open);
    }

    let http = Http::new();
    let clock = SystemClock;
    let env = Env {
        data_dir,
        net: Net { web: &http, clock: &clock, trackers: &trackers },
        keys: &keys,
        notifier: &toast::System,
        seed: SplitMix64::from_clock().next_u64(),
    };
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    commands::run(cli, &env, &mut out)
}

/// A fresh, empty folder for one test under the system temp folder.
#[cfg(test)]
pub(crate) fn testdir(name: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "shop-hub-cli-{name}-{}-{}-{}",
        std::process::id(),
        shop_core::date::now_ms(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
