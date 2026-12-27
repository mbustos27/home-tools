//! DHL Shipment Tracking – Unified (all DHL divisions behind one API).
//!
//! **Built from DHL's developer portal and support articles** (endpoint, `DHL-API-Key` header,
//! the five status codes, RFC 7807 problem answers) and a published sandbox's sample answers.
//! **Never run against the live API.**
//!
//! `GET https://api-eu.dhl.com/track/shipments?trackingNumber=…` with header `DHL-API-Key`. The
//! free key allows 250 calls a day and at most one call every 5 s; both are enforced here (the day
//! is counted in UTC in the [`QuotaLedger`](crate::QuotaLedger), and a call counts even when it
//! fails).

use serde_json::Value;
use shop_core::model::{Carrier, ShipStatus, TrackingEvent};

use crate::http::Request;
use crate::links::encode;
use crate::time::{parse_iso, utc_date};
use crate::{check_number, clean, finish, json, lookup, newest_first, status_error, text, Deps, Secret, Service, TrackError, TrackResult, Tracker};

pub const HOST: &str = "api-eu.dhl.com";
const URL: &str = "https://api-eu.dhl.com/track/shipments?trackingNumber=";
/// Calls a day on DHL's initial (free) key.
pub const DAILY_CALLS: u32 = 250;
/// DHL's own rule: at most one call every 5 s.
pub const MIN_GAP_MS: i64 = 5_000;
const LEDGER: &str = "dhl";

/// DHL `statusCode` to shop-hub's status.
pub const CODES: &[(&str, ShipStatus)] = &[
    ("pre-transit", ShipStatus::LabelCreated),
    ("transit", ShipStatus::InTransit),
    ("delivered", ShipStatus::Delivered),
    ("failure", ShipStatus::Exception),
    ("unknown", ShipStatus::Unknown),
];

/// DHL has no out-for-delivery or returned code; its words say so. Checked only when the code is
/// `transit`, `unknown` or `failure`.
pub const WORDS: &[(&str, ShipStatus)] = &[
    ("out for delivery", ShipStatus::OutForDelivery),
    ("with delivery courier", ShipStatus::OutForDelivery),
    ("returned to shipper", ShipStatus::ReturnToSender),
    ("returned to sender", ShipStatus::ReturnToSender),
    ("return to sender", ShipStatus::ReturnToSender),
];

pub fn map_status(code: Option<&str>, words: &[Option<&str>]) -> ShipStatus {
    let base = lookup(CODES, code).unwrap_or(ShipStatus::Unknown);
    if matches!(base, ShipStatus::InTransit | ShipStatus::Unknown | ShipStatus::Exception) {
        let said = words.iter().flatten().map(|w| w.to_ascii_lowercase()).collect::<Vec<_>>().join(" ");
        if let Some((_, s)) = WORDS.iter().find(|(w, _)| said.contains(w)) {
            return *s;
        }
    }
    base
}

pub struct Dhl {
    key: Secret,
    pub(crate) deps: Deps,
}

impl Dhl {
    pub fn new(key: Secret, deps: Deps) -> Dhl {
        Dhl { key, deps }
    }
}

impl Tracker for Dhl {
    fn name(&self) -> &'static str {
        "DHL"
    }

    fn supports(&self, carrier: &Carrier) -> bool {
        matches!(carrier, Carrier::Dhl)
    }

    fn track(&self, carrier: &Carrier, number: &str) -> Result<TrackResult, TrackError> {
        let service = Service::Dhl;
        if !self.supports(carrier) {
            return Err(TrackError::Unsupported { service });
        }
        let n = check_number(number)?;
        let secrets = [self.key.expose()];
        let day = utc_date(self.deps.clock.now_ms());
        if self.deps.ledger.used(LEDGER, &day) >= DAILY_CALLS {
            return Err(TrackError::Quota { service, detail: format!("the key's {DAILY_CALLS} calls for {day} (UTC) are used; try again tomorrow or use the DHL link") });
        }
        self.deps.ledger.record(LEDGER, &day, &n);
        let req = Request::get(format!("{URL}{}", encode(&n))).header("DHL-API-Key", self.key.expose()).header("Accept", "application/json");
        let resp = self.deps.send(&req, HOST, MIN_GAP_MS, service, &secrets)?;
        if resp.status == 200 {
            return match parse(&resp.body) {
                Ok(Some(r)) => Ok(r),
                Ok(None) => Err(TrackError::NotFound { service }),
                Err(d) => Err(TrackError::BadResponse { service, detail: clean(&d, &secrets) }),
            };
        }
        let v = json(&resp.body).unwrap_or(Value::Null);
        let detail = [text(&v, "/title"), text(&v, "/detail")].into_iter().flatten().collect::<Vec<_>>().join(": ");
        Err(status_error(service, &resp, clean(&detail, &secrets)))
    }
}

/// Reads a `/track/shipments` answer; `None` when it lists no shipment.
pub(crate) fn parse(body: &[u8]) -> Result<Option<TrackResult>, String> {
    let v = json(body)?;
    let Some(s) = v.pointer("/shipments/0") else {
        return if v.get("shipments").is_some() { Ok(None) } else { Err("no shipments in the answer".into()) };
    };
    let place = |e: &Value| text(e, "/location/address/addressLocality").map(str::to_string);
    let current = s.pointer("/status").unwrap_or(&Value::Null);
    let status = map_status(text(current, "/statusCode"), &[text(current, "/status"), text(current, "/description")]);
    let mut events = Vec::new();
    for e in s.pointer("/events").and_then(Value::as_array).into_iter().flatten() {
        let Some(stamp) = text(e, "/timestamp").and_then(parse_iso) else {
            continue;
        };
        let words = [text(e, "/status"), text(e, "/description")];
        events.push(TrackingEvent {
            at: stamp.ms,
            status: map_status(text(e, "/statusCode"), &words),
            location: place(e),
            description: text(e, "/description").or(words[0]).unwrap_or_default().to_string(),
        });
    }
    newest_first(&mut events);
    let eta = ["/estimatedTimeOfDelivery", "/estimatedDeliveryTimeFrame/estimatedThrough", "/estimatedDeliveryTimeFrame/estimatedFrom"]
        .iter()
        .find_map(|p| text(s, p).and_then(parse_iso))
        .map(|st| st.date);
    let delivered_on = if status == ShipStatus::Delivered { text(current, "/timestamp").and_then(parse_iso).map(|st| st.date) } else { None };
    let says = text(current, "/description").or_else(|| text(current, "/status")).unwrap_or("No status yet");
    let carrier_says = match place(current) {
        Some(p) => format!("{says} ({p})"),
        None => says.to_string(),
    };
    Ok(Some(finish(TrackResult { status, eta, delivered_on, events, carrier_says })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{assert_no_leak, assert_requests_stay_on, assert_storable, kit, long, Kit};
    use crate::QuotaLedger;

    const KEY: &str = "dhl-TEST-KEY-41c0de";

    const DELIVERED: &str = r#"{"shipments":[{"id":"3318810025","service":"express",
        "origin":{"address":{"countryCode":"DE","addressLocality":"LEIPZIG - GERMANY"}},
        "destination":{"address":{"countryCode":"US","addressLocality":"CHICAGO, IL - USA"}},
        "status":{"timestamp":"2026-11-12T11:41:00","location":{"address":{"addressLocality":"CHICAGO, IL - USA"}},"statusCode":"delivered","status":"DELIVERED","description":"Delivered - Signed for by: J"},
        "estimatedTimeOfDelivery":"2026-11-12T23:59:00Z",
        "details":{"product":{"productName":"EXPRESS WORLDWIDE"}},
        "events":[
            {"timestamp":"2026-11-12T11:41:00","location":{"address":{"addressLocality":"CHICAGO, IL - USA"}},"statusCode":"delivered","status":"DELIVERED","description":"Delivered - Signed for by: J"},
            {"timestamp":"2026-11-12T08:02:00","location":{"address":{"addressLocality":"CHICAGO, IL - USA"}},"statusCode":"transit","description":"With delivery courier"},
            {"timestamp":"2026-11-10T19:30:00+01:00","location":{"address":{"addressLocality":"LEIPZIG - GERMANY"}},"statusCode":"pre-transit","description":"Shipment information received"}
        ]}],"possibleAdditionalShipmentsUrl":[]}"#;

    const IN_TRANSIT: &str = r#"{"shipments":[{"id":"GM2951173225174494","service":"ecommerce",
        "status":{"timestamp":"2026-11-16T16:02:00","location":{"address":{"countryCode":"US","addressLocality":"ATLANTA"}},"statusCode":"transit","status":"ARRIVED AT DHL ECOMMERCE FACILITY"},
        "estimatedDeliveryTimeFrame":{"estimatedFrom":"2026-11-19T00:00:00Z","estimatedThrough":"2026-11-21T00:00:00Z"},
        "events":[{"timestamp":"2026-11-16T16:02:00","statusCode":"transit","status":"ARRIVED AT DHL ECOMMERCE FACILITY","location":{"address":{"addressLocality":"ATLANTA"}}}]}]}"#;

    const FAILURE: &str = r#"{"shipments":[{"id":"3318810036","service":"express",
        "status":{"timestamp":"2026-11-16T10:00:00","statusCode":"failure","status":"FAILURE","description":"Delivery attempted; recipient not home"},
        "events":[]}]}"#;

    const NOT_FOUND: &str = r#"{"title":"No result found","status":404,"detail":"No shipment with given tracking number found."}"#;

    fn client(k: &Kit) -> Dhl {
        Dhl::new(Secret::new(KEY).unwrap(), k.deps.clone())
    }

    #[test]
    fn status_table() {
        assert_eq!(map_status(Some("pre-transit"), &[]), ShipStatus::LabelCreated);
        assert_eq!(map_status(Some("transit"), &[Some("Processed at LEIPZIG")]), ShipStatus::InTransit);
        assert_eq!(map_status(Some("transit"), &[None, Some("With delivery courier")]), ShipStatus::OutForDelivery);
        assert_eq!(map_status(Some("transit"), &[Some("OUT FOR DELIVERY")]), ShipStatus::OutForDelivery);
        assert_eq!(map_status(Some("delivered"), &[Some("out for delivery earlier")]), ShipStatus::Delivered);
        assert_eq!(map_status(Some("failure"), &[Some("Address problem")]), ShipStatus::Exception);
        assert_eq!(map_status(Some("failure"), &[Some("Returned to shipper")]), ShipStatus::ReturnToSender);
        assert_eq!(map_status(Some("unknown"), &[]), ShipStatus::Unknown);
        assert_eq!(map_status(None, &[]), ShipStatus::Unknown);
    }

    #[test]
    fn delivered() {
        let k = kit();
        k.http.push(200, DELIVERED);
        let r = client(&k).track(&Carrier::Dhl, "3318810025").unwrap();
        assert_eq!(r.status, ShipStatus::Delivered);
        assert_eq!(r.delivered_on.as_deref(), Some("2026-11-12"));
        assert_eq!(r.eta.as_deref(), Some("2026-11-12"));
        assert_eq!(r.carrier_says, "Delivered - Signed for by: J (CHICAGO, IL - USA)");
        assert_eq!(r.events.iter().map(|e| e.status).collect::<Vec<_>>(), vec![ShipStatus::Delivered, ShipStatus::OutForDelivery, ShipStatus::LabelCreated]);
        let req = &k.http.requests()[0];
        assert_eq!(req.url, "https://api-eu.dhl.com/track/shipments?trackingNumber=3318810025");
        assert_eq!(req.header_value("DHL-API-Key"), Some(KEY));
        assert_requests_stay_on(&k.http, HOST, &[KEY]);
    }

    #[test]
    fn in_transit_and_exception() {
        let k = kit();
        k.http.push(200, IN_TRANSIT).push(200, FAILURE);
        let c = client(&k);
        let r = c.track(&Carrier::Dhl, "GM2951173225174494").unwrap();
        assert_eq!((r.status, r.eta.as_deref(), r.delivered_on.as_deref()), (ShipStatus::InTransit, Some("2026-11-21"), None));
        assert_eq!(r.carrier_says, "ARRIVED AT DHL ECOMMERCE FACILITY (ATLANTA)");
        let r = c.track(&Carrier::Dhl, "3318810036").unwrap();
        assert_eq!(r.status, ShipStatus::Exception);
        assert!(r.events.is_empty());
    }

    #[test]
    fn odd_words_are_cleaned_and_every_event_has_some() {
        let (town, words) = (long('T', 250), long('w', 500));
        let answer = format!(
            r#"{{"shipments":[{{"id":"3318810025","service":"express",
            "status":{{"timestamp":"2026-11-16T10:00:00","location":{{"address":{{"addressLocality":"{town}"}}}},"statusCode":"transit","description":"Processed\r\nat\tLEIPZIG\u0007 HUB {words}"}},
            "events":[
                {{"timestamp":"2026-11-16T10:00:00","statusCode":"transit","location":{{"address":{{"addressLocality":"LEIPZIG\nHUB"}}}},"description":"Processed\r\nat\tLEIPZIG\u0007 HUB"}},
                {{"timestamp":"2026-11-15T10:00:00","statusCode":"pre-transit"}},
                {{"timestamp":"2026-11-14T10:00:00","statusCode":"transit","description":"\u0007\u0008","location":{{"address":{{"addressLocality":"\n"}}}}}},
                {{"timestamp":"2026-11-13T10:00:00","statusCode":"transit","description":"{words}","location":{{"address":{{"addressLocality":"{town}"}}}}}}
            ]}}]}}"#
        );
        let k = kit();
        k.http.push(200, &answer);
        let r = client(&k).track(&Carrier::Dhl, "3318810025").unwrap();
        assert_storable(&r);
        assert_eq!(r.events.len(), 4);
        assert_eq!((r.events[0].description.as_str(), r.events[0].location.as_deref()), ("Processed at LEIPZIG HUB", Some("LEIPZIG HUB")));
        assert_eq!(r.events[1].description, "Label created", "no words: the status label");
        assert_eq!((r.events[2].description.as_str(), r.events[2].location.as_deref()), ("In transit", None));
        assert_eq!(r.events[3].description.chars().count(), 300);
        assert!(r.events[3].description.ends_with('…'));
        assert!(r.carrier_says.starts_with("Processed at LEIPZIG HUB www"), "{}", r.carrier_says);
    }

    #[test]
    fn errors_map_and_never_leak_the_key() {
        let k = kit();
        k.http
            .push(404, NOT_FOUND)
            .push(200, r#"{"shipments":[]}"#)
            .push(401, r#"{"status":401,"title":"Unauthorized","detail":"Unauthorized for given resource."}"#)
            .push_with_headers(429, &[("Retry-After", "60")], r#"{"status":429,"title":"Too many requests"}"#)
            .push(500, &format!(r#"{{"status":500,"title":"Server error","detail":"key {KEY} failed"}}"#))
            .push(200, "garbage");
        let c = client(&k);
        let errs: Vec<TrackError> = (0..6).map(|_| c.track(&Carrier::Dhl, "3318810025").unwrap_err()).collect();
        assert_eq!(errs[0], TrackError::NotFound { service: Service::Dhl });
        assert_eq!(errs[1], TrackError::NotFound { service: Service::Dhl });
        assert_eq!(errs[2], TrackError::Auth { service: Service::Dhl });
        assert_eq!(errs[3], TrackError::RateLimited { service: Service::Dhl, retry_after_secs: Some(60) });
        assert!(matches!(&errs[4], TrackError::Http { status: 500, detail, .. } if detail.contains("<redacted>")), "{:?}", errs[4]);
        assert!(matches!(&errs[5], TrackError::BadResponse { .. }));
        for e in &errs {
            assert_no_leak(e, &[KEY]);
        }
    }

    #[test]
    fn one_call_every_five_seconds() {
        let k = kit();
        k.http.push(200, FAILURE).push(200, FAILURE).push(200, FAILURE);
        let c = client(&k);
        c.track(&Carrier::Dhl, "3318810036").unwrap();
        c.track(&Carrier::Dhl, "3318810036").unwrap();
        k.clock.advance(2_000);
        c.track(&Carrier::Dhl, "3318810036").unwrap();
        assert_eq!(k.clock.sleeps(), vec![5_000, 3_000]);
    }

    #[test]
    fn stops_at_250_calls_a_day() {
        let k = kit();
        for _ in 0..DAILY_CALLS {
            k.ledger.record("dhl", "2026-11-17", "x");
        }
        let err = client(&k).track(&Carrier::Dhl, "3318810025").unwrap_err();
        assert!(matches!(&err, TrackError::Quota { detail, .. } if detail.contains("250")), "{err:?}");
        assert!(k.http.requests().is_empty());
        k.clock.advance(12 * 3_600_000);
        k.http.push(200, FAILURE);
        client(&k).track(&Carrier::Dhl, "3318810025").unwrap();
    }

    #[test]
    fn only_dhl_numbers() {
        let k = kit();
        assert_eq!(client(&k).track(&Carrier::Ups, "1Z5R89390357567127").unwrap_err(), TrackError::Unsupported { service: Service::Dhl });
        assert!(k.http.requests().is_empty());
    }
}
