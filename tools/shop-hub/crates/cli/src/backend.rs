//! The window's [`Backend`] over the real database, the polite fetcher and the tracking clients.
//!
//! Reads and quick writes share one connection behind a lock. A "check now" opens its own
//! connection and runs one at a time, so a slow store never holds up the rest of the window and
//! two checks never race past a store's 5-second spacing.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use inbox_ledger::model::{money, Basis, Item, Status};
use inbox_ledger::report::{self, Urgency};
use inbox_ledger::store;
use shop_core::jitter::SplitMix64;
use shop_core::model::{Alert, Deadline, Order, PricePoint, RankedOffer, WatchItem};
use shop_core::{deadlines, rank, Db};
use shop_sources::ucp::{CatalogProduct, Ucp};
use shop_sources::{Clock, Polite, Web};
use shop_track::Trackers;
use shop_ui::{Backend, CatalogHit, CheckOutcome, FindHit, KeyStatus, MailChange, MailRow, MailRows, NewWatch, OfferGroup, ShipmentView, TrackingAdded, WatchRow};

use crate::adapters::DbHostState;
use crate::config::Config;
use crate::mail;
use crate::ops;
use crate::runner::{self, ItemOutcome, Net};
use crate::show;

pub struct LiveBackend {
    db_path: PathBuf,
    db: Mutex<Db>,
    web: Arc<dyn Web + Send + Sync>,
    clock: Arc<dyn Clock + Send + Sync>,
    trackers: Arc<Trackers>,
    keys: Vec<KeyStatus>,
    config: Config,
    /// One live check at a time.
    checking: Mutex<()>,
    /// The catalog client keeps its 10-minute cache between searches.
    ucp: Mutex<Option<Ucp>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn e2s(e: shop_core::Error) -> String {
    e.message().to_string()
}

impl LiveBackend {
    pub fn new(
        db_path: PathBuf,
        web: Arc<dyn Web + Send + Sync>,
        clock: Arc<dyn Clock + Send + Sync>,
        trackers: Arc<Trackers>,
        keys: Vec<KeyStatus>,
        config: Config,
    ) -> Result<LiveBackend, String> {
        let db = Db::open(&db_path).map_err(|e| e.to_string())?;
        Ok(LiveBackend { db_path, db: Mutex::new(db), web, clock, trackers, keys, config, checking: Mutex::new(()), ucp: Mutex::new(None) })
    }

    fn now(&self) -> i64 {
        i64::try_from(self.clock.now_ms()).unwrap_or(i64::MAX)
    }

    fn net(&self) -> Net<'_> {
        Net { web: &*self.web, clock: &*self.clock, trackers: &self.trackers }
    }
}

/// A catalog result as the window's view type. Display only: a [`CatalogHit`] is not a
/// snapshot, so it can't be passed to the database (Shopify's catalog terms); it goes to the page
/// and is dropped.
fn catalog_hit(p: &CatalogProduct) -> Option<FindHit> {
    let url = p.url.clone()?;
    Some(FindHit {
        store_name: p.shop.clone().unwrap_or_else(|| url::Url::parse(&url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default()),
        product: CatalogHit {
            title: p.title.clone(),
            variant: None,
            price_cents: p.price_min_cents,
            currency: p.currency.clone(),
            in_stock: p.available,
            url,
            live_until_ms: i64::try_from(p.live_until_ms).unwrap_or(i64::MAX),
        },
    })
}

impl Backend for LiveBackend {
    fn watchlist(&self) -> Result<Vec<WatchRow>, String> {
        let db = lock(&self.db);
        let now = self.now();
        let mut rows = Vec::new();
        for item in db.list_watch_items(true).map_err(e2s)? {
            let latest = db.latest_price_point(item.id).map_err(e2s)?;
            let stopped = ops::stopped_note(&db, &item, now);
            rows.push(WatchRow { item, latest, stopped });
        }
        rows.reverse();
        Ok(rows)
    }

    fn price_history(&self, item_id: i64) -> Result<Vec<PricePoint>, String> {
        let db = lock(&self.db);
        db.watch_item(item_id).map_err(|_| format!("No watched item has id {item_id}."))?;
        db.price_history(item_id).map_err(e2s)
    }

    fn add_watch(&self, w: &NewWatch) -> Result<WatchItem, String> {
        let item = ops::new_watch_item(&w.url, w.variant.as_deref(), w.target_cents, w.every_hours, self.now())?;
        let db = lock(&self.db);
        let id = db.add_watch_item(&item).map_err(e2s)?;
        db.watch_item(id).map_err(e2s)
    }

    fn deactivate_watch(&self, item_id: i64) -> Result<(), String> {
        lock(&self.db).set_watch_active(item_id, false).map_err(|_| format!("No watched item has id {item_id}."))
    }

    fn check_now(&self, item_id: i64) -> Result<CheckOutcome, String> {
        let _one = lock(&self.checking);
        let db = Db::open(&self.db_path).map_err(|e| e.to_string())?;
        let item = db.watch_item(item_id).map_err(|_| format!("No watched item has id {item_id}."))?;
        let mut rng = SplitMix64::from_clock();
        let run = runner::check_items(&db, &self.net(), &[item], &mut rng)?;
        match run.checks.into_iter().next().map(|c| c.outcome) {
            Some(ItemOutcome::Read { snapshot, .. }) => Ok(CheckOutcome::Snapshot { snapshot }),
            Some(ItemOutcome::Stopped { message }) => Ok(CheckOutcome::Stopped { message }),
            Some(ItemOutcome::Failed { message }) => Err(message),
            None => Err("Nothing was checked.".into()),
        }
    }

    fn offer_groups(&self) -> Result<Vec<OfferGroup>, String> {
        let db = lock(&self.db);
        let mut out = Vec::new();
        for g in db.offer_groups().map_err(e2s)? {
            let title = db
                .offers_in_group(&g.group)
                .map_err(e2s)?
                .into_iter()
                .map(|o| o.listing)
                .find(|l| !l.trim().is_empty())
                .unwrap_or_else(|| g.group.clone());
            out.push(OfferGroup { group: g.group, title, offers: g.offers });
        }
        Ok(out)
    }

    fn ranked_offers(&self, group: &str) -> Result<Vec<RankedOffer>, String> {
        let ranked = rank::rank_group(&lock(&self.db), group).map_err(e2s)?;
        if ranked.is_empty() {
            return Err(format!("No comparison group is called {group:?}."));
        }
        Ok(ranked)
    }

    fn orders(&self) -> Result<Vec<Order>, String> {
        let mut list = lock(&self.db).list_orders().map_err(e2s)?;
        list.sort_by(|a, b| b.ordered_on.cmp(&a.ordered_on).then(b.id.cmp(&a.id)));
        Ok(list)
    }

    fn shipments(&self) -> Result<Vec<ShipmentView>, String> {
        let db = lock(&self.db);
        let mut out = Vec::new();
        for shipment in db.list_shipments().map_err(e2s)? {
            let events = db.tracking_events(shipment.id).map_err(e2s)?;
            out.push(ShipmentView { shipment, events });
        }
        Ok(out)
    }

    fn add_tracking(&self, number: &str, order_key: Option<&str>) -> Result<TrackingAdded, String> {
        // The number as typed (trimmed), never tidied here: detection reads its layout, as in
        // `shop track add`, so a phone number is refused; `ops::add_tracking` stores the
        // carrier's own form of a real one.
        let saved = ops::add_tracking(&lock(&self.db), number.trim(), order_key, None)?;
        let s = saved.shipment;
        Ok(TrackingAdded { tracking_no: s.tracking_no, carrier: s.carrier, link: s.link, order_key: s.order_key })
    }

    fn deadlines(&self, days: u32) -> Result<Vec<Deadline>, String> {
        let today = show::local_day(self.now());
        let db = lock(&self.db);
        mail::not_in_mail(&db, deadlines::upcoming(&db, &today, days).map_err(e2s)?)
    }

    fn mark_deadline_done(&self, id: i64) -> Result<(), String> {
        mail::mark_done(&lock(&self.db), id).map_err(|_| format!("No deadline has id {id}."))
    }

    fn mail_rows(&self) -> Result<MailRows, String> {
        let today = inbox_ledger::ingest::parse_date(&show::local_day(self.now()))?;
        let ledger = mail::ledger()?;
        let row = |it: &Item, away: Option<String>| MailRow {
            id: it.id,
            group: match report::urgency(it, today) {
                Urgency::Now if !report::this_week(it, today) => "Older, still open",
                Urgency::Now | Urgency::Today | Urgency::Tomorrow => "Now",
                Urgency::Week => "This week",
                Urgency::Month => "This month",
                Urgency::Unknown => "Return window not known",
                Urgency::Later => "Later",
                Urgency::Passed => "Date passed",
                Urgency::Record => "Kept for the record",
            }
            .into(),
            text: match it.amount_cents {
                Some(c) => format!("{} · {}", report::short(it), money(c)),
                None => report::short(it),
            },
            note: it.note.clone(),
            link: it.link.clone(),
            deadline: it.deadline.clone(),
            event_date: it.event_date.clone(),
            estimated: it.basis == Basis::Policy,
            soon: away.is_none() && report::this_week(it, today),
            away,
            reopen: true,
        };
        // A row with no date and nothing wrong asks for nothing, so it is not in the open list.
        let (record, open): (Vec<_>, Vec<_>) = report::visible(&ledger, today).into_iter().partition(|it| report::urgency(it, today) == Urgency::Record);
        let open = open.into_iter().map(|it| row(it, None)).collect();
        let away = ledger.items.iter().rev().filter_map(|it| {
            let how = match it.status {
                Status::Done => "done".into(),
                Status::Dismissed => "dismissed".into(),
                Status::Open => match report::closed(&ledger, it, today) {
                    Some(why) => format!("closed by itself: {why}"),
                    None if report::hidden(it, today) => format!("hidden until {}", it.snoozed_until.as_deref().unwrap_or("")),
                    None => return None,
                },
            };
            Some(row(it, Some(how)))
        });
        let record = record.into_iter().map(|it| MailRow { reopen: false, ..row(it, Some("kept for the record: nothing is due".into())) });
        Ok(MailRows { open, away: away.chain(record).collect() })
    }

    fn mail_change(&self, id: u32, change: &MailChange) -> Result<(), String> {
        let home = store::home()?;
        let today = inbox_ledger::ingest::parse_date(&show::local_day(self.now()))?;
        let status = match change {
            MailChange::Done => Status::Done,
            MailChange::Dismiss => Status::Dismissed,
            MailChange::Reopen => Status::Open,
            MailChange::Snooze { until } => {
                let until = inbox_ledger::ingest::parse_date(until)?;
                // The refusal ends with the command line's flag, which the window has no button for.
                return store::snooze(&home, id, until, false).map(|_| ()).map_err(|e| e.split("; add --").next().unwrap_or_default().to_string());
            }
        };
        store::set_status(&home, &[id], status, today)?;
        mail::follow_mail(&lock(&self.db))
    }

    fn alerts(&self, unseen_only: bool) -> Result<Vec<Alert>, String> {
        lock(&self.db).list_alerts(unseen_only).map_err(e2s)
    }

    fn mark_alert_seen(&self, id: i64) -> Result<(), String> {
        lock(&self.db).mark_alert_seen(id).map_err(|_| format!("No alert has id {id}."))
    }

    fn open_tool(&self, tool: &str) -> Result<String, String> {
        crate::more::open(tool)
    }

    fn find(&self, query: &str) -> Result<Vec<FindHit>, String> {
        let mut slot = lock(&self.ucp);
        if slot.is_none() {
            *slot = Some(Ucp::new(self.config.ucp_agent_profile_url.as_deref()).map_err(|s| s.to_string())?);
        }
        let ucp = slot.as_mut().ok_or("The catalog client is not set up.")?;
        let db = Db::open(&self.db_path).map_err(|e| e.to_string())?;
        let hosts = DbHostState::new(&db);
        let mut polite = Polite::new(&*self.web, &*self.clock, &hosts);
        let hits = ucp.find(&mut polite, query, 20).map_err(|s| s.to_string())?;
        Ok(hits.iter().filter_map(catalog_hit).collect())
    }

    fn keys_status(&self) -> Result<Vec<KeyStatus>, String> {
        Ok(self.keys.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn product(currency: Option<&str>, url: Option<&str>) -> CatalogProduct {
        CatalogProduct {
            id: "gid://shopify/p/1".into(),
            title: "Kestrel Lamp".into(),
            url: url.map(str::to_string),
            shop: None,
            price_min_cents: Some(5999),
            price_max_cents: Some(6499),
            currency: currency.map(str::to_string),
            available: Some(true),
            variants: vec![],
            live_until_ms: 1_794_917_400_000,
        }
    }

    #[test]
    fn catalog_hits_are_views_that_keep_the_expiry_and_never_guess_a_currency() {
        let hit = catalog_hit(&product(Some("CAD"), Some("https://www.quill.test/products/kestrel"))).unwrap();
        assert_eq!(hit.store_name, "www.quill.test");
        assert_eq!((hit.product.price_cents, hit.product.currency.as_deref()), (Some(5999), Some("CAD")));
        assert_eq!(hit.product.live_until_ms, 1_794_917_400_000);
        assert_eq!(catalog_hit(&product(None, Some("https://quill.test/products/kestrel"))).unwrap().product.currency, None);
        assert!(catalog_hit(&product(None, None)).is_none(), "nothing to open, nothing to show");
    }
}
