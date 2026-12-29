//! Every `shop` command except `ui` (which needs owned, thread-safe clients; see `lib.rs`).
//! Output is plain and factual; money is shown from cents; list commands take `--json`.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;
use shop_core::alerts::carrier_name;
use shop_core::deadlines;
use shop_core::ingest;
use shop_core::jitter::SplitMix64;
use shop_core::model::{Alert, Deadline, DeadlineKind, Ms, Order, ShipStatus, Shipment, WatchItem};
use shop_core::rank;
use shop_core::db::copies;
use shop_core::{date, paths, Db};
use shop_track::{Keys, Service};

use crate::adapters::{DbHostState, TrackDetect};
use crate::cli::{AlertsCmd, Cli, Cmd, DeadlinesCmd, KeysCmd, OffersCmd, OrdersCmd, ToastsCmd, TrackCmd, WatchCmd};
use crate::runner::{self, ItemCheck, ItemOutcome, Net, ShipmentCheck, TrackOutcome, TrackRun, WatchRun};
use crate::toast::{self, Delivery, Notifier};
use crate::{config, mail, ops, show};

/// The keys the user has, read once per run. Only whether each is set is ever shown.
pub struct KeyInfo {
    pub keys: Keys,
    /// Why keys.toml could not be used (never its contents).
    pub error: Option<String>,
    pub keys_file: PathBuf,
    /// Where the eBay keys were found ("environment variables" or buy-check's file), or why not.
    pub ebay: Result<Option<String>, String>,
}

impl KeyInfo {
    /// Reads `<data dir>\keys.toml` and the environment (the environment wins field by field).
    pub fn load(data_dir: &Path, env: impl Fn(&str) -> Option<String>) -> KeyInfo {
        let keys_file = data_dir.join(paths::KEYS_FILE);
        let text = match std::fs::read_to_string(&keys_file) {
            Ok(t) => Ok(Some(t)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("could not read {}: {}", keys_file.display(), e.kind())),
        };
        let (keys, error) = match text {
            Ok(t) => match Keys::from_sources(t.as_deref(), &env) {
                Ok(k) => (k, None),
                Err(e) => (Keys::from_sources(None, &env).unwrap_or_default(), Some(e.to_string())),
            },
            Err(e) => (Keys::from_sources(None, &env).unwrap_or_default(), Some(e)),
        };
        let ebay = shop_sources::ebay::keys_status().map_err(|s| s.to_string());
        KeyInfo { keys, error, keys_file, ebay }
    }

    /// No keys at all (tests).
    pub fn none(data_dir: &Path) -> KeyInfo {
        KeyInfo { keys: Keys::default(), error: None, keys_file: data_dir.join(paths::KEYS_FILE), ebay: Ok(None) }
    }
}

/// What a command runs against. `main` builds the live one; tests inject fakes.
pub struct Env<'a> {
    pub data_dir: PathBuf,
    pub net: Net<'a>,
    pub keys: &'a KeyInfo,
    pub notifier: &'a dyn Notifier,
    /// Seed for schedule jitter.
    pub seed: u64,
}

impl Env<'_> {
    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join(paths::DB_FILE)
    }

    /// Opens the database, creating the data folder when needed.
    pub fn db(&self) -> Result<Db, String> {
        std::fs::create_dir_all(&self.data_dir).map_err(|e| format!("cannot create {}: {e}", self.data_dir.display()))?;
        let path = self.db_path();
        let db = Db::open(&path).map_err(|e| match copies::list(&path).is_empty() {
            true => e.to_string(),
            false => format!("{e}\nIf the file is damaged: shop restore lists the daily copies"),
        })?;
        if let Err(e) = db.keep_day_copy(&path) {
            eprintln!("shop: today's copy was not made: {e}");
        }
        Ok(db)
    }
}

type Out<'o> = &'o mut dyn Write;

fn w(out: Out, s: impl AsRef<str>) -> Result<(), String> {
    writeln!(out, "{}", s.as_ref()).map_err(|e| format!("could not write the output: {e}"))
}

fn json(out: Out, v: &impl Serialize) -> Result<(), String> {
    let s = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    w(out, s)
}

fn e2s(e: shop_core::Error) -> String {
    e.to_string()
}

/// Runs one command (not `ui`).
pub fn run(cli: Cli, env: &Env, out: Out) -> Result<(), String> {
    match cli.cmd {
        Cmd::Watch(c) => watch(c, env, out),
        Cmd::Offers(c) => offers(c, env, out),
        Cmd::Find(a) => find(&a.query.join(" "), a.limit, env, out),
        Cmd::Orders(c) => orders(c, env, out),
        Cmd::Track(c) => track(c, env, out),
        Cmd::Deadlines(a) => match a.cmd {
            Some(DeadlinesCmd::Done { id }) => deadline_done(id, env, out),
            None => deadlines_list(a.days, a.json, env, out),
        },
        Cmd::Today { json } => today(json, env, out),
        Cmd::Check(a) => check(a.verbose, a.json, env, out),
        Cmd::Alerts(a) => match a.cmd {
            Some(AlertsCmd::Seen { id }) => alerts_seen(&id, env, out),
            None => alerts_list(a.all, a.json, env, out),
        },
        Cmd::Restore { copy, yes } => w(out, copies::command(&env.db_path(), "watch_items", copy.as_deref(), yes, "shop")?),
        Cmd::Keys(KeysCmd::Status { json }) => keys_status(json, env, out),
        Cmd::Toasts(c) => toasts(c, env, out),
        Cmd::Inbox { .. } | Cmd::Gear { .. } | Cmd::Gift { .. } | Cmd::Resale { .. } => Err("this command is run by the shop binary itself".into()),
        Cmd::Ui(_) => Err("the window is started by the shop binary itself".into()),
    }
}

// ---------------------------------------------------------------------------------------------
// watch
// ---------------------------------------------------------------------------------------------

fn item_label(i: &WatchItem) -> String {
    match &i.variant {
        Some(v) => format!("[{}] {} ({v})", i.id, i.title),
        None => format!("[{}] {}", i.id, i.title),
    }
}

fn watch(c: WatchCmd, env: &Env, out: Out) -> Result<(), String> {
    match c {
        WatchCmd::Add { url, variant, target, every } => {
            let cfg = config::load(&env.data_dir)?;
            let target_cents = match target.as_deref() {
                Some(t) => shop_ui::parse_money(t)?,
                None => None,
            };
            let every = every.unwrap_or_else(|| cfg.check_hours());
            let item = ops::new_watch_item(&url, variant.as_deref(), target_cents, every, env.net.now())?;
            let db = env.db()?;
            let id = db.add_watch_item(&item).map_err(e2s)?;
            w(out, format!("Watching item {id}: {}", item.title))?;
            w(out, format!("  store: {} (read as {})", item.store_host, show::kind(item.kind)))?;
            w(out, format!("  link: {}", item.url))?;
            w(out, match &item.variant {
                Some(v) => format!("  variant: {v}"),
                None => "  variant: not named (the link's own, or the first in stock)".into(),
            })?;
            w(out, match item.target_cents {
                Some(t) => format!("  target: {} (alert at or below it)", show::target(t, None)),
                None => "  target: none (alerts on real drops and restocks)".into(),
            })?;
            w(out, format!("  checks: one product read every {every} h (with a little jitter)"))?;
            w(out, format!("Nothing was read yet. The first read happens on the next `shop check`, or now with `shop watch check --id {id}`."))
        }
        WatchCmd::List { all, json: as_json } => {
            let db = env.db()?;
            let now = env.net.now();
            let items = db.list_watch_items(!all).map_err(e2s)?;
            #[derive(Serialize)]
            struct Row {
                item: WatchItem,
                latest: Option<shop_core::model::PricePoint>,
                stopped: Option<String>,
            }
            let mut rows = Vec::new();
            for item in items {
                let latest = db.latest_price_point(item.id).map_err(e2s)?;
                let stopped = ops::stopped_note(&db, &item, now);
                rows.push(Row { item, latest, stopped });
            }
            if as_json {
                return json(out, &rows);
            }
            if rows.is_empty() {
                return w(out, "Nothing is watched. Add a product page with: shop watch add <url> [--variant \"...\"] [--target 45.00]");
            }
            for r in &rows {
                let i = &r.item;
                w(out, format!("{}{}", item_label(i), if i.active { "" } else { "  (not watched any more)" }))?;
                let price = match &r.latest {
                    Some(p) => format!("{}, {}, read {}", show::money(p.price_cents, &p.currency), show::stock(p.in_stock), show::local_time(p.at)),
                    None => "not read yet".into(),
                };
                let currency = r.latest.as_ref().map(|p| p.currency.as_str());
                let target = i.target_cents.map(|t| format!(", target {}", show::target(t, currency))).unwrap_or_default();
                w(out, format!("    {}: {price}{target}", i.store_host))?;
                let next = match i.next_check_at {
                    Some(t) if i.active => format!("next check {}", show::local_time(t)),
                    None if i.active => "next check: due now".into(),
                    _ => "no automatic checks".into(),
                };
                w(out, format!("    every {} h, {next}", i.check_every_hours))?;
                if let Some(s) = &r.stopped {
                    w(out, format!("    paused: {s}"))?;
                }
                w(out, format!("    {}", i.url))?;
            }
            Ok(())
        }
        WatchCmd::Check { id, due, verbose, json: as_json } => {
            let db = env.db()?;
            let items = match id {
                Some(id) => vec![db.watch_item(id).map_err(e2s)?],
                None if due => db.due_watch_items(env.net.now()).map_err(e2s)?,
                None => db.list_watch_items(true).map_err(e2s)?,
            };
            if items.is_empty() {
                return if as_json { json(out, &WatchRun::default()) } else { w(out, if due { "Nothing is due." } else { "Nothing is watched." }) };
            }
            let mut rng = SplitMix64::new(env.seed);
            let run = runner::check_items(&db, &env.net, &items, &mut rng)?;
            if as_json {
                return json(out, &run);
            }
            for c in &run.checks {
                print_item_check(out, c)?;
            }
            w(out, format!("Requests: {} (robots.txt included).", run.requests))?;
            if verbose {
                for l in &run.log {
                    w(out, format!("  {l}"))?;
                }
            }
            Ok(())
        }
        WatchCmd::Rm { id, purge } => {
            let db = env.db()?;
            let item = db.watch_item(id).map_err(e2s)?;
            if purge {
                db.remove_watch_item(id).map_err(e2s)?;
                w(out, format!("Deleted item {id} ({}) and its price history.", item.title))
            } else {
                db.set_watch_active(id, false).map_err(e2s)?;
                w(out, format!("Stopped watching item {id} ({}). Its price history is kept; --purge deletes it.", item.title))
            }
        }
    }
}

fn print_item_check(out: Out, c: &ItemCheck) -> Result<(), String> {
    match &c.outcome {
        ItemOutcome::Read { snapshot: s, notes } => {
            let was = s.compare_at_cents.map(|c| format!(" (store's \"was\" price {})", show::money(Some(c), &s.currency))).unwrap_or_default();
            w(out, format!("[{}] {}: {}{was}, {}", c.item_id, c.name, show::money(s.price_cents, &s.currency), show::stock(s.in_stock)))?;
            w(out, format!("    read {} from {}", show::local_time(s.read_at), s.url))?;
            for n in notes {
                w(out, format!("    note: {n}"))?;
            }
        }
        ItemOutcome::Stopped { message } => w(out, format!("[{}] {}: stopped. {message}", c.item_id, c.name))?,
        ItemOutcome::Failed { message } => w(out, format!("[{}] {}: not read. {message}", c.item_id, c.name))?,
    }
    if let Some(a) = &c.alert {
        w(out, format!("    alert [{}]: {}", a.id, a.title))?;
    }
    if let Some(t) = c.next_check_at {
        w(out, format!("    next check {}", show::local_time(t)))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// offers and find
// ---------------------------------------------------------------------------------------------

fn offers(c: OffersCmd, env: &Env, out: Out) -> Result<(), String> {
    let db = env.db()?;
    match c {
        OffersCmd::Import { file } => {
            let r = ingest::ingest_offers_file(&db, &file, env.net.now()).map_err(e2s)?;
            w(out, format!("Imported {}: {} added, {} updated, {} unchanged, {} older than what is stored.", file.display(), r.added, r.updated, r.unchanged, r.older))?;
            for g in &r.groups {
                w(out, format!("  group {g}: shop offers show {g}"))?;
            }
            Ok(())
        }
        OffersCmd::Show { group, json: as_json } => {
            let ranked = rank::rank_group(&db, group.trim()).map_err(e2s)?;
            if as_json {
                return json(out, &ranked);
            }
            if ranked.is_empty() {
                return Err(format!("no offers in group {group:?}; `shop offers groups` lists the groups"));
            }
            w(out, format!("{group}: {} offers, best real total first", ranked.len()))?;
            for (n, r) in ranked.iter().enumerate() {
                let o = &r.offer;
                let total = format!("{}{}", show::money(Some(r.total_cents), &o.currency), if r.plus_shipping { " + shipping" } else { "" });
                let code = match (&o.code, o.code_pct_off) {
                    (Some(code), Some(p)) => format!(", code {code} {p}% off"),
                    (Some(code), None) => format!(", code {code}"),
                    _ => String::new(),
                };
                w(out, format!("{:>2}. {}  {total}  (list {}{code})", n + 1, o.store_name, show::money(Some(o.price_cents), &o.currency)))?;
                let returns = match o.return_days {
                    Some(0) => "final sale".to_string(),
                    Some(d) => format!("{d}-day returns{}", if o.return_from_delivery { " from delivery" } else { "" }),
                    None => "returns not stated".to_string(),
                };
                w(out, format!("    {returns}, {}, {}", show::authorized(o.authorized), show::stock(o.in_stock)))?;
                for reason in &r.reasons {
                    w(out, format!("    - {reason}"))?;
                }
                w(out, format!("    {}", o.url))?;
            }
            Ok(())
        }
        OffersCmd::Groups { json: as_json } => {
            let groups = db.offer_groups().map_err(e2s)?;
            if as_json {
                return json(out, &groups);
            }
            if groups.is_empty() {
                return w(out, "No offers yet. Import some with: shop offers import <offers.json>");
            }
            for g in groups {
                w(out, format!("{}  ({} offers)", g.group, g.offers))?;
            }
            Ok(())
        }
    }
}

fn find(query: &str, limit: u32, env: &Env, out: Out) -> Result<(), String> {
    let cfg = config::load(&env.data_dir)?;
    let mut ucp = shop_sources::ucp::Ucp::new(cfg.ucp_agent_profile_url.as_deref()).map_err(|s| s.to_string())?;
    let db = env.db()?;
    let hosts = DbHostState::new(&db);
    let mut polite = shop_sources::Polite::new(env.net.web, env.net.clock, &hosts);
    let hits = ucp.find(&mut polite, query, limit.clamp(1, 50)).map_err(|s| s.to_string())?;
    w(out, format!("Shopify Global Catalog, live: {} results for {query:?}. Shown now, never stored.", hits.len()))?;
    for (n, p) in hits.iter().enumerate() {
        let price = show::price_range(p.price_min_cents, p.price_max_cents, p.currency.as_deref());
        w(out, format!("{:>2}. {}  {price}, {}", n + 1, p.title, show::stock(p.available)))?;
        if let Some(shop) = &p.shop {
            w(out, format!("    {shop}"))?;
        }
        if let Some(u) = &p.url {
            w(out, format!("    {u}"))?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// orders, track, deadlines
// ---------------------------------------------------------------------------------------------

fn orders(c: OrdersCmd, env: &Env, out: Out) -> Result<(), String> {
    let db = env.db()?;
    match c {
        OrdersCmd::Ingest { file } => {
            let r = ingest::ingest_orders_file(&db, &file, &TrackDetect).map_err(e2s)?;
            w(out, format!(
                "Ingested {}: orders {} added, {} updated, {} unchanged; packages {} added, {} updated; {} added or moved.",
                file.display(),
                r.orders_added,
                r.orders_updated,
                r.orders_unchanged,
                r.shipments_added,
                r.shipments_updated,
                show::count(r.deadlines_changed, "deadline")
            ))?;
            for n in &r.notes {
                w(out, format!("  note: {n}"))?;
            }
            w(out, "See them with: shop orders list")
        }
        OrdersCmd::List { json: as_json } => {
            #[derive(Serialize)]
            struct Row {
                order: Order,
                shipments: Vec<Shipment>,
                deadlines: Vec<Deadline>,
            }
            let mut rows = Vec::new();
            for order in db.list_orders().map_err(e2s)? {
                let shipments = db.shipments_for_order(&order.key).map_err(e2s)?;
                let deadlines = db.deadlines_for_order(&order.key).map_err(e2s)?;
                rows.push(Row { order, shipments, deadlines });
            }
            rows.sort_by(|a, b| b.order.ordered_on.cmp(&a.order.ordered_on).then(b.order.id.cmp(&a.order.id)));
            if as_json {
                return json(out, &rows);
            }
            if rows.is_empty() {
                return w(out, "No orders yet. Claude writes orders.json from your receipt emails (docs/SCAN.md); then: shop orders ingest <file>");
            }
            let today = show::local_day(env.net.now());
            for r in &rows {
                let o = &r.order;
                let no = o.order_no.as_deref().map(|n| format!(" #{n}")).unwrap_or_default();
                let on = o.ordered_on.as_deref().map(date::pretty).unwrap_or_else(|| "date unknown".into());
                w(out, format!("{}{no}, {on}, {}", o.merchant, show::money(o.total_cents, &o.currency)))?;
                w(out, format!("    {}", deadlines::items_summary(o)))?;
                for s in &r.shipments {
                    print_shipment_line(out, s)?;
                }
                for d in &r.deadlines {
                    print_deadline_line(out, d, &today)?;
                }
                w(out, format!("    key {}", o.key))?;
            }
            Ok(())
        }
    }
}

fn print_shipment_line(out: Out, s: &Shipment) -> Result<(), String> {
    let mut line = format!("    package {} {}: {}", carrier_name(&s.carrier), s.tracking_no, show::status(s.status));
    if let Some(d) = &s.delivered_on {
        line.push_str(&format!(" on {}", date::pretty(d)));
    } else if let Some(e) = &s.eta {
        line.push_str(&format!(", expected {}", date::pretty(e)));
    }
    w(out, line)?;
    if let Some(e) = &s.last_event {
        w(out, format!("      last: {e}"))?;
    }
    if !s.link.is_empty() {
        w(out, format!("      {}", s.link))?;
    }
    Ok(())
}

fn deadline_kind(k: DeadlineKind) -> &'static str {
    match k {
        DeadlineKind::Return => "return by",
        DeadlineKind::Warranty => "warranty ends",
        DeadlineKind::PriceAdjust => "price adjustment until",
        DeadlineKind::Custom => "due",
    }
}

fn print_deadline_line(out: Out, d: &Deadline, today: &str) -> Result<(), String> {
    let left = deadlines::days_left(d, today).map(show::days_left).unwrap_or_default();
    let state = if d.done { ", done" } else { "" };
    let est = if d.estimated { " (estimated from the order date or the store's holiday return dates)" } else { "" };
    w(out, format!("    [{}] {} {} ({left}{state}){est}", d.id, deadline_kind(d.kind), date::pretty(&d.due_on)))
}

fn track(c: TrackCmd, env: &Env, out: Out) -> Result<(), String> {
    let db = env.db()?;
    match c {
        TrackCmd::Add { number, order, carrier } => {
            let saved = ops::add_tracking(&db, &number, order.as_deref(), carrier.as_deref())?;
            let s = &saved.shipment;
            w(out, format!("{} {}: {}", if saved.new { "Added" } else { "Updated" }, s.tracking_no, carrier_name(&s.carrier)))?;
            if let Some(f) = &saved.format {
                w(out, format!("  format: {f}{}", saved.confidence.map(|c| format!(" (confidence: {c:?})").to_lowercase()).unwrap_or_default()))?;
            }
            if let Some(k) = &s.order_key {
                w(out, format!("  order: {k}"))?;
            }
            if !s.link.is_empty() {
                w(out, format!("  track it: {}", s.link))?;
            }
            let from = shop_track::CarrierFrom::stored(&s.carrier, &s.tracking_no);
            w(out, match env.net.trackers.pick(&s.carrier, &s.tracking_no, from) {
                Some(t) => format!("  status: looked up with your {} key on `shop check` or `shop track refresh`", t.name()),
                None => format!("  status: link only. {}", env.net.trackers.link_only_reason(&s.carrier, &s.tracking_no, from)),
            })?;
            for n in &saved.notes {
                w(out, format!("  note: {n}"))?;
            }
            Ok(())
        }
        TrackCmd::List { json: as_json } => {
            let list = db.list_shipments().map_err(e2s)?;
            if as_json {
                return json(out, &list);
            }
            if list.is_empty() {
                return w(out, "No packages yet. Add one with: shop track add <number> [--order KEY]");
            }
            for s in &list {
                w(out, format!("{} {}: {}{}", carrier_name(&s.carrier), s.tracking_no, show::status(s.status), s.order_key.as_deref().map(|k| format!("  ({k})")).unwrap_or_default()))?;
                if let Some(d) = &s.delivered_on {
                    w(out, format!("    delivered {}", date::pretty(d)))?;
                } else if let Some(e) = &s.eta {
                    w(out, format!("    expected {}", date::pretty(e)))?;
                }
                if let Some(e) = &s.last_event {
                    w(out, format!("    last: {e}"))?;
                }
                if let Some(t) = s.last_checked_at {
                    w(out, format!("    looked up {}", show::local_time(t)))?;
                }
                if !s.link.is_empty() {
                    w(out, format!("    {}", s.link))?;
                }
            }
            Ok(())
        }
        TrackCmd::Refresh { number } => {
            let run = runner::refresh_shipments(&db, env.net.trackers, env.net.now(), true, number.as_deref())?;
            print_track_run(out, &run, true)
        }
    }
}

fn print_track_run(out: Out, run: &TrackRun, detail: bool) -> Result<(), String> {
    let looked = run.checks.iter().filter(|c| matches!(c.outcome, TrackOutcome::Updated { .. })).count();
    let link_only = run.checks.iter().filter(|c| matches!(c.outcome, TrackOutcome::LinkOnly { .. })).count();
    let failed = run.checks.iter().filter(|c| matches!(c.outcome, TrackOutcome::Failed { .. } | TrackOutcome::Skipped { .. })).count();
    w(out, format!(
        "Packages: {looked} looked up, {link_only} link only (no key), {failed} not looked up, {} delivered or returned, {} looked up in the last {} h.",
        run.finished, run.recent, runner::REFRESH_HOURS
    ))?;
    for c in &run.checks {
        let show_it = detail || !matches!(c.outcome, TrackOutcome::LinkOnly { .. });
        if show_it {
            print_shipment_check(out, c)?;
        }
    }
    Ok(())
}

fn print_shipment_check(out: Out, c: &ShipmentCheck) -> Result<(), String> {
    let line = match &c.outcome {
        TrackOutcome::Updated { status, carrier_says, events_added } => {
            format!("  {} {}: {}. {carrier_says} ({events_added} new events)", c.carrier, c.tracking_no, show::status(*status))
        }
        TrackOutcome::LinkOnly { link, reason } => format!("  {} {}: link only. {reason} {link}", c.carrier, c.tracking_no),
        TrackOutcome::Skipped { why } => format!("  {} {}: not looked up: {why}", c.carrier, c.tracking_no),
        TrackOutcome::Failed { message } => format!("  {} {}: {message}", c.carrier, c.tracking_no),
    };
    w(out, line.trim_end())
}

fn deadlines_list(days: u32, as_json: bool, env: &Env, out: Out) -> Result<(), String> {
    let db = env.db()?;
    let today = show::local_day(env.net.now());
    let upcoming = deadlines::upcoming(&db, &today, days).map_err(e2s)?;
    let overdue = deadlines::overdue(&db, &today).map_err(e2s)?;
    if as_json {
        #[derive(Serialize)]
        struct Lists<'a> {
            today: &'a str,
            days: u32,
            upcoming: &'a [Deadline],
            passed: &'a [Deadline],
        }
        return json(out, &Lists { today: &today, days, upcoming: &upcoming, passed: &overdue });
    }
    if upcoming.is_empty() && overdue.is_empty() {
        return w(out, format!("No open deadlines in the next {days} days (today is {}).", date::pretty(&today)));
    }
    let line = |d: &Deadline| -> String {
        let left = deadlines::days_left(d, &today).map(show::days_left).unwrap_or_default();
        let est = if d.estimated { "  (estimated from the order date or the store's holiday return dates)" } else { "" };
        format!("[{}] {} ({left})  {}{est}", d.id, date::pretty(&d.due_on), d.what)
    };
    if !upcoming.is_empty() {
        w(out, format!("Due in the next {days} days (today is {}):", date::pretty(&today)))?;
        for d in &upcoming {
            w(out, format!("  {}", line(d)))?;
        }
    }
    if !overdue.is_empty() {
        w(out, "Passed and not marked done:")?;
        for d in &overdue {
            w(out, format!("  {}", line(d)))?;
        }
    }
    w(out, "Mark one done with: shop deadlines done <id>")
}

/// A status older than this says nothing about today.
const FRESH_MS: i64 = 36 * 3_600_000;

/// The day a package needs a look, and what to say about it. None: nothing by tomorrow.
fn package_today(s: &Shipment, items: &str, today: &str, now: Ms) -> Option<(String, String)> {
    let fresh = s.last_checked_at.is_some_and(|t| now - t <= FRESH_MS);
    let arrives = || format!("Arriving: {items}");
    match s.status {
        ShipStatus::Delivered | ShipStatus::ReturnToSender => None,
        ShipStatus::Exception if fresh => Some((today.into(), format!("Delivery problem: {items}"))),
        ShipStatus::OutForDelivery if fresh => Some((today.into(), arrives())),
        _ => {
            let eta = s.eta.as_deref()?;
            (0..=1).contains(&date::days_between(today, eta).ok()?).then(|| (eta.to_string(), arrives()))
        }
    }
}

fn today(as_json: bool, env: &Env, out: Out) -> Result<(), String> {
    let db = env.db()?;
    let now = env.net.now();
    let today = show::local_day(now);
    let mut rows: Vec<(String, String)> = mail::not_in_mail(&db, deadlines::upcoming(&db, &today, 7).map_err(e2s)?)?.into_iter().map(|d| (d.due_on, d.what)).collect();
    for s in db.list_shipments().map_err(e2s)? {
        let order = match &s.order_key {
            Some(k) => db.order_by_key(k).map_err(e2s)?,
            None => None,
        };
        let items = order.map(|o| deadlines::items_summary(&o)).unwrap_or_else(|| format!("{} package", carrier_name(&s.carrier)));
        rows.extend(package_today(&s, &items, &today, now));
    }
    rows.sort();
    rows.truncate(3);
    if as_json {
        let rows: Vec<_> = rows.iter().map(|(due, text)| serde_json::json!({ "text": text, "due": due })).collect();
        return json(out, &rows);
    }
    if rows.is_empty() {
        return w(out, "No package by tomorrow, and no deadline in the next 7 days.");
    }
    rows.iter().try_for_each(|(due, text)| w(out, format!("{}  {text}", date::pretty(due))))
}

fn deadline_done(id: i64, env: &Env, out: Out) -> Result<(), String> {
    let db = env.db()?;
    let d = db.deadline(id).map_err(e2s)?;
    mail::mark_done(&db, id)?;
    w(out, format!("Deadline {id} marked done: {} ({}).", d.what, date::pretty(&d.due_on)))
}

// ---------------------------------------------------------------------------------------------
// alerts and check
// ---------------------------------------------------------------------------------------------

fn kind_word(a: &Alert) -> String {
    serde_json::to_value(a.kind).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

fn print_alert(out: Out, a: &Alert) -> Result<(), String> {
    w(out, format!("[{}] {}  {}: {}", a.id, show::local_time(a.at), kind_word(a), a.title))?;
    if !a.body.is_empty() {
        w(out, format!("    {}", a.body))?;
    }
    if let Some(u) = &a.url {
        w(out, format!("    {u}"))?;
    }
    Ok(())
}

fn alerts_list(all: bool, as_json: bool, env: &Env, out: Out) -> Result<(), String> {
    let db = env.db()?;
    let list = db.list_alerts(!all).map_err(e2s)?;
    if as_json {
        return json(out, &list);
    }
    if list.is_empty() {
        return w(out, if all { "No alerts yet." } else { "No unseen alerts." });
    }
    for a in &list {
        print_alert(out, a)?;
    }
    w(out, "Mark them seen with: shop alerts seen <id|all>")
}

fn alerts_seen(id: &str, env: &Env, out: Out) -> Result<(), String> {
    let db = env.db()?;
    if id.eq_ignore_ascii_case("all") {
        let n = db.mark_all_alerts_seen().map_err(e2s)?;
        return w(out, format!("{n} alerts marked seen."));
    }
    let id: i64 = id.parse().map_err(|_| format!("{id:?} is not an alert id (a number, or all)"))?;
    db.mark_alert_seen(id).map_err(e2s)?;
    w(out, format!("Alert {id} marked seen."))
}

/// What `shop check --json` prints.
#[derive(Serialize)]
struct CheckJson<'a> {
    report: &'a runner::CheckReport,
    toast: String,
}

fn check(verbose: bool, as_json: bool, env: &Env, out: Out) -> Result<(), String> {
    let db = env.db()?;
    // An email list that cannot be read stops no package or price check; its own commands and the window say what is wrong.
    let _ = mail::follow_mail(&db);
    let mut rng = SplitMix64::new(env.seed);
    let report = runner::run_check(&db, &env.net, &mut rng)?;
    let registered = env.notifier.registered();
    let delivery = match (&registered, toast::for_alerts(&report.new_alerts)) {
        (_, None) => None,
        (Ok(true), Some(t)) => Some(env.notifier.show(&t)),
        (Ok(false), Some(_)) => Some(Delivery::NotSetUp),
        (Err(e), Some(_)) => Some(Delivery::Failed(e.clone())),
    };
    let toast_line = match &delivery {
        None => "No new alerts, so no toast.".to_string(),
        Some(Delivery::Sent(_)) => format!("Toast shown for {} new alert{}.", report.new_alerts.len(), if report.new_alerts.len() == 1 { "" } else { "s" }),
        Some(Delivery::NotSetUp) => "Toasts are not set up, so the new alerts are listed above. `shop toasts register` turns them on.".into(),
        Some(Delivery::Failed(e)) => format!("The toast could not be shown ({e}); the new alerts are listed above."),
    };
    if as_json {
        return json(out, &CheckJson { report: &report, toast: toast_line });
    }
    let now: Ms = env.net.now();
    w(out, format!("shop check, {}", show::local_time(now)))?;
    let reads = report.watch.checks.iter().filter(|c| matches!(c.outcome, ItemOutcome::Read { .. })).count();
    let stops = report.watch.checks.iter().filter(|c| matches!(c.outcome, ItemOutcome::Stopped { .. })).count();
    let fails = report.watch.checks.len() - reads - stops;
    w(out, format!(
        "Watched items due: {} ({reads} read, {stops} stopped by the store, {fails} not read); {} requests.",
        report.watch.checks.len(),
        report.watch.requests
    ))?;
    for c in &report.watch.checks {
        print_item_check(out, c)?;
    }
    if verbose {
        for l in &report.watch.log {
            w(out, format!("  {l}"))?;
        }
    }
    print_track_run(out, &report.tracking, false)?;
    w(out, format!("Deadline reminders: {} new.", report.reminders.len()))?;
    if report.new_alerts.is_empty() {
        w(out, "New alerts: none.")?;
    } else {
        w(out, format!("New alerts: {}", report.new_alerts.len()))?;
        let show_them = !matches!(delivery, Some(Delivery::Sent(_)));
        for a in &report.new_alerts {
            if show_them {
                print_alert(out, a)?;
            } else {
                w(out, format!("[{}] {}", a.id, a.title))?;
            }
        }
    }
    w(out, toast_line)
}

// ---------------------------------------------------------------------------------------------
// keys and toasts
// ---------------------------------------------------------------------------------------------

#[derive(Serialize)]
struct KeyRow {
    service: &'static str,
    configured: bool,
    used_for: &'static str,
}

fn key_rows(k: &KeyInfo) -> Vec<KeyRow> {
    let used_for = |s: Service| match s {
        Service::Ups => "UPS package status",
        Service::Fedex => "FedEx package status",
        Service::Dhl => "DHL package status",
        Service::Ship24 => "package status for most carriers (USPS, OnTrac, ...), 10 new packages a month on the free plan",
    };
    let mut rows: Vec<KeyRow> = k.keys.status().into_iter().map(|(s, on)| KeyRow { service: s.id(), configured: on, used_for: used_for(s) }).collect();
    rows.push(KeyRow { service: "ebay", configured: matches!(k.ebay, Ok(Some(_))), used_for: "eBay offers through eBay's Browse API" });
    rows
}

fn keys_status(as_json: bool, env: &Env, out: Out) -> Result<(), String> {
    let k = env.keys;
    let rows = key_rows(k);
    let cfg = config::load(&env.data_dir);
    let profile_set = cfg.as_ref().map(|c| c.ucp_agent_profile_url.as_deref().is_some_and(|u| !u.trim().is_empty())).unwrap_or(false);
    if as_json {
        #[derive(Serialize)]
        struct Status<'a> {
            keys: &'a [KeyRow],
            keys_file: String,
            keys_file_exists: bool,
            keys_file_problem: Option<&'a str>,
            ucp_agent_profile_set: bool,
        }
        return json(out, &Status {
            keys: &rows,
            keys_file: k.keys_file.display().to_string(),
            keys_file_exists: k.keys_file.exists(),
            keys_file_problem: k.error.as_deref(),
            ucp_agent_profile_set: profile_set,
        });
    }
    w(out, "Keys (whether each is set; values are never shown):")?;
    for r in &rows {
        w(out, format!("  {:<7} {:<8} {}", r.service, if r.configured { "set" } else { "not set" }, r.used_for))?;
    }
    w(out, format!("Keys file: {} ({})", k.keys_file.display(), if k.keys_file.exists() { "exists" } else { "not created" }))?;
    if let Some(e) = &k.error {
        w(out, format!("  problem: {e}"))?;
    }
    w(out, "  Environment variables override it: SHOP_HUB_SHIP24_KEY, SHOP_HUB_DHL_KEY, SHOP_HUB_FEDEX_CLIENT_ID / _SECRET, SHOP_HUB_UPS_CLIENT_ID / _SECRET.")?;
    match &k.ebay {
        Ok(Some(from)) => w(out, format!("eBay keys read from: {from}"))?,
        Ok(None) => w(out, "eBay keys: EBAY_CLIENT_ID and EBAY_CLIENT_SECRET, or buy-check's ebay-keys.toml.")?,
        Err(e) => w(out, format!("eBay keys: {e}"))?,
    }
    match cfg {
        Ok(_) => w(out, format!(
            "Shopify catalog search (shop find): agent profile {} in {}",
            if profile_set { "set" } else { "not set" },
            config::path(&env.data_dir).display()
        )),
        Err(e) => w(out, format!("config.toml: {e}")),
    }
}

fn toasts(c: ToastsCmd, _env: &Env, out: Out) -> Result<(), String> {
    match c {
        ToastsCmd::Register => {
            let done = toast::register()?;
            w(out, format!("Toasts on: {done}. `shop toasts unregister` removes it."))
        }
        ToastsCmd::Unregister => {
            let done = toast::unregister()?;
            w(out, format!("Toasts off: {done}."))
        }
        ToastsCmd::Status => {
            let on = toast::registered()?;
            w(out, if on {
                format!("Toasts are on (HKCU\\{} is set). `shop check` shows a toast for new alerts.", toast::key_path())
            } else {
                "Toasts are off. `shop check` prints new alerts instead. `shop toasts register` writes one per-user registry value to turn them on.".to_string()
            })
        }
    }
}
