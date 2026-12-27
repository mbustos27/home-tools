//! Ship24, an aggregator that tracks most carriers (per-shipment Tracking API plan).
//!
//! **Built from Ship24's OpenAPI description** (`docs.ship24.com/assets/openapi/
//! ship24-tracking-api.yaml`, its status and error pages, read 2026-11-17). **Never run against the
//! live API.**
//!
//! One call: `POST https://api.ship24.com/public/v1/trackers/track` with
//! `Authorization: Bearer <key>` and `{"trackingNumber": "…"}` creates a tracker when there is
//! none and returns its results. It is idempotent for an identical payload, so the body is always
//! just the number: courier hints would make Ship24 open a second tracker (and spend a second
//! shipment). Each new tracker spends one shipment of the plan, after which Ship24 follows it until
//! delivery. The free plan has 10 shipments a month and then stops until the next period; this
//! client counts new numbers per calendar month in the [`QuotaLedger`](crate::QuotaLedger) and
//! refuses an eleventh before Ship24 has to.

use serde_json::Value;
use shop_core::model::{Carrier, ShipStatus, TrackingEvent};

use crate::http::{Request, Response, HOUSE_GAP_MS};
use crate::time::{parse_iso, utc_month};
use crate::{check_number, clean, finish, json, lookup, newest_first, status_error, text, Deps, Secret, Service, TrackError, TrackResult, Tracker};

pub const HOST: &str = "api.ship24.com";
const URL: &str = "https://api.ship24.com/public/v1/trackers/track";
/// New shipments a month on Ship24's free API plan.
pub const FREE_SHIPMENTS_PER_MONTH: u32 = 10;
const LEDGER: &str = "ship24";

/// Ship24 `statusMilestone` (shipment and event level) to shop-hub's status.
pub const MILESTONES: &[(&str, ShipStatus)] = &[
    ("pending", ShipStatus::Unknown),
    ("info_received", ShipStatus::LabelCreated),
    ("in_transit", ShipStatus::InTransit),
    ("out_for_delivery", ShipStatus::OutForDelivery),
    ("failed_attempt", ShipStatus::Exception),
    // Waiting at a pickup point: the user has to go and get it.
    ("available_for_pickup", ShipStatus::Exception),
    ("delivered", ShipStatus::Delivered),
    ("exception", ShipStatus::Exception),
];

/// Ship24 `statusCode`s that say more than their milestone.
pub const CODES: &[(&str, ShipStatus)] = &[("exception_return", ShipStatus::ReturnToSender), ("data_order_cancelled", ShipStatus::Exception)];

pub fn map_status(milestone: Option<&str>, code: Option<&str>) -> ShipStatus {
    lookup(CODES, code).or_else(|| lookup(MILESTONES, milestone)).unwrap_or(ShipStatus::Unknown)
}

pub struct Ship24 {
    key: Secret,
    monthly: u32,
    pub(crate) deps: Deps,
}

impl Ship24 {
    pub fn new(key: Secret, monthly_shipments: u32, deps: Deps) -> Ship24 {
        Ship24 { key, monthly: monthly_shipments, deps }
    }
}

impl Tracker for Ship24 {
    fn name(&self) -> &'static str {
        "Ship24"
    }

    fn supports(&self, carrier: &Carrier) -> bool {
        !matches!(carrier, Carrier::AmazonLogistics)
    }

    fn track(&self, carrier: &Carrier, number: &str) -> Result<TrackResult, TrackError> {
        let service = Service::Ship24;
        if !self.supports(carrier) {
            return Err(TrackError::Unsupported { service });
        }
        let n = check_number(number)?;
        let secrets = [self.key.expose()];
        let month = utc_month(self.deps.clock.now_ms());
        let known = self.deps.ledger.seen(LEDGER, &n);
        if !known {
            let used = self.deps.ledger.used(LEDGER, &month);
            if used >= self.monthly {
                return Err(TrackError::Quota {
                    service,
                    detail: format!(
                        "this number would start a new shipment, and the plan's {} for {month} are used (Ship24's free plan has {FREE_SHIPMENTS_PER_MONTH} a month). Use the carrier's link until next month.",
                        self.monthly
                    ),
                });
            }
        }
        let body = serde_json::json!({ "trackingNumber": n }).to_string();
        let req = Request::post(URL, "application/json; charset=utf-8", body).header("Authorization", format!("Bearer {}", self.key.expose())).header("Accept", "application/json");
        let resp = self.deps.send(&req, HOST, HOUSE_GAP_MS, service, &secrets)?;
        if !(200..300).contains(&resp.status) {
            return Err(error(&resp, &secrets));
        }
        if !known {
            self.deps.ledger.record(LEDGER, &month, &n);
        }
        parse(&resp.body).map_err(|d| TrackError::BadResponse { service, detail: clean(&d, &secrets) })
    }
}

fn error(resp: &Response, secrets: &[&str]) -> TrackError {
    let service = Service::Ship24;
    let v = json(&resp.body).unwrap_or(Value::Null);
    let code = text(&v, "/errors/0/code");
    match code {
        Some("quota_limit_reached") => TrackError::Quota {
            service,
            detail: format!("the plan's shipments for this period are used (the free plan has {FREE_SHIPMENTS_PER_MONTH} a month, then tracking stops until the next period)"),
        },
        Some("no_active_subscription") => TrackError::Quota { service, detail: "this key has no active Ship24 API plan (the per-shipment Tracking API plan has a free tier of 10 shipments a month)".into() },
        Some("parcel_not_found" | "tracker_not_found") => TrackError::NotFound { service },
        _ => {
            let detail = [code, text(&v, "/errors/0/message")].into_iter().flatten().collect::<Vec<_>>().join(": ");
            status_error(service, resp, clean(&detail, secrets))
        }
    }
}

/// Reads a `/trackers/track` answer.
pub(crate) fn parse(body: &[u8]) -> Result<TrackResult, String> {
    let v = json(body)?;
    let Some(t) = v.pointer("/data/trackings/0") else {
        if v.pointer("/data/trackings").is_some_and(Value::is_array) {
            return Ok(finish(TrackResult { status: ShipStatus::Unknown, eta: None, delivered_on: None, events: Vec::new(), carrier_says: "Ship24 has no results yet; it keeps looking".into() }));
        }
        return Err("no data.trackings in the answer".into());
    };
    let milestone = text(t, "/shipment/statusMilestone");
    let status = map_status(milestone, text(t, "/shipment/statusCode"));
    let mut events = Vec::new();
    for e in t.pointer("/events").and_then(Value::as_array).into_iter().flatten() {
        let Some(stamp) = text(e, "/occurrenceDatetime").or_else(|| text(e, "/datetime")).and_then(parse_iso) else {
            continue;
        };
        events.push(TrackingEvent {
            at: stamp.ms,
            status: map_status(text(e, "/statusMilestone"), text(e, "/statusCode")),
            location: text(e, "/location").map(str::to_string),
            description: text(e, "/status").unwrap_or_default().to_string(),
        });
    }
    newest_first(&mut events);
    let eta = ["/shipment/delivery/estimatedDeliveryDate", "/shipment/delivery/courierEstimatedDeliveryDate/to", "/shipment/delivery/courierEstimatedDeliveryDate/from"]
        .iter()
        .find_map(|p| text(t, p).and_then(parse_iso))
        .map(|s| s.date);
    let delivered_on = if status == ShipStatus::Delivered { text(t, "/statistics/timestamps/deliveredDatetime").and_then(parse_iso).map(|s| s.date) } else { None };
    let carrier_says = match events.first().map(|e| e.description.as_str()).filter(|d| !d.is_empty()) {
        Some(d) => d.to_string(),
        None if milestone == Some("pending") || milestone.is_none() => "No tracking events yet; Ship24 keeps looking".to_string(),
        None => milestone.unwrap_or_default().replace('_', " "),
    };
    Ok(finish(TrackResult { status, eta, delivered_on, events, carrier_says }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{assert_no_leak, assert_requests_stay_on, assert_storable, kit, long};
    use crate::QuotaLedger;

    const KEY: &str = "s24-TEST-KEY-7f3a9c";

    const DELIVERED: &str = r#"{"data":{"trackings":[{
        "tracker":{"trackerId":"t-1","trackingNumber":"9400111206206406260787","isSubscribed":true,"isTracked":true,"createdAt":"2026-11-10T05:13:00.000Z"},
        "shipment":{"shipmentId":"s-1","statusCode":"delivery_delivered","statusCategory":"delivery","statusMilestone":"delivered",
            "originCountryCode":"US","destinationCountryCode":"US",
            "delivery":{"estimatedDeliveryDate":"2026-11-14T18:00:00","courierEstimatedDeliveryDate":{"from":null,"to":null},"service":null},
            "trackingNumbers":[{"tn":"9400111206206406260787"}]},
        "events":[
            {"eventId":"e-3","trackingNumber":"9400111206206406260787","status":"Delivered, In/At Mailbox","occurrenceDatetime":"2026-11-13T14:02:11","order":3,"location":"SPRINGFIELD, IL 62701","courierCode":"us-post","statusCode":"delivery_delivered","statusCategory":"delivery","statusMilestone":"delivered"},
            {"eventId":"e-1","trackingNumber":"9400111206206406260787","status":"Shipping Label Created","occurrenceDatetime":"2026-11-10T09:00:00","order":1,"location":"DENVER, CO","statusCode":"data_order_created","statusCategory":"data","statusMilestone":"info_received"},
            {"eventId":"e-2","trackingNumber":"9400111206206406260787","status":"Out for Delivery","occurrenceDatetime":"2026-11-13T07:15:00","order":2,"location":"SPRINGFIELD, IL 62701","statusCode":"delivery_out_for_delivery","statusCategory":"delivery","statusMilestone":"out_for_delivery"}
        ],
        "statistics":{"timestamps":{"infoReceivedDatetime":"2026-11-10T09:00:00","deliveredDatetime":"2026-11-13T14:02:11"}}}]}}"#;

    const IN_TRANSIT: &str = r#"{"data":{"trackings":[{"tracker":{"trackerId":"t-2"},
        "shipment":{"statusCode":null,"statusCategory":null,"statusMilestone":"in_transit","delivery":{"estimatedDeliveryDate":null,"courierEstimatedDeliveryDate":{"from":"2026-11-19T08:00:00","to":"2026-11-20T20:00:00"}}},
        "events":[{"eventId":"e-1","status":"Departed USPS Regional Facility","occurrenceDatetime":"2026-11-16T22:10:00-06:00","location":"KANSAS CITY MO DISTRIBUTION CENTER","statusCode":null,"statusCategory":"transit","statusMilestone":"in_transit"}],
        "statistics":{"timestamps":{"deliveredDatetime":null}}}]}}"#;

    const RETURNED: &str = r#"{"data":{"trackings":[{"shipment":{"statusCode":"exception_return","statusCategory":"exception","statusMilestone":"exception","delivery":{}},
        "events":[{"status":"Return to Sender Processed","occurrenceDatetime":"2026-11-15","statusCode":"exception_return","statusMilestone":"exception"}],"statistics":{"timestamps":{}}}]}}"#;

    const PENDING: &str = r#"{"data":{"trackings":[{"tracker":{"trackerId":"t-3"},"shipment":{"statusMilestone":"pending","delivery":{}},"events":[],"statistics":{"timestamps":{}}}]}}"#;

    fn client(k: &crate::testkit::Kit, monthly: u32) -> Ship24 {
        Ship24::new(Secret::new(KEY).unwrap(), monthly, k.deps.clone())
    }

    #[test]
    fn status_table() {
        assert_eq!(map_status(Some("delivered"), Some("delivery_delivered")), ShipStatus::Delivered);
        assert_eq!(map_status(Some("info_received"), None), ShipStatus::LabelCreated);
        assert_eq!(map_status(Some("in_transit"), None), ShipStatus::InTransit);
        assert_eq!(map_status(Some("OUT_FOR_DELIVERY"), None), ShipStatus::OutForDelivery);
        assert_eq!(map_status(Some("failed_attempt"), Some("delivery_attempted")), ShipStatus::Exception);
        assert_eq!(map_status(Some("available_for_pickup"), None), ShipStatus::Exception);
        assert_eq!(map_status(Some("exception"), Some("exception_lost")), ShipStatus::Exception);
        assert_eq!(map_status(Some("exception"), Some("exception_return")), ShipStatus::ReturnToSender);
        assert_eq!(map_status(Some("pending"), None), ShipStatus::Unknown);
        assert_eq!(map_status(Some("teleported"), None), ShipStatus::Unknown);
        assert_eq!(map_status(None, None), ShipStatus::Unknown);
    }

    #[test]
    fn delivered() {
        let k = kit();
        k.http.push(200, DELIVERED);
        let r = client(&k, 10).track(&Carrier::Usps, "9400 1112 0620 6406 2607 87").unwrap();
        assert_eq!(r.status, ShipStatus::Delivered);
        assert_eq!(r.delivered_on.as_deref(), Some("2026-11-13"));
        assert_eq!(r.eta.as_deref(), Some("2026-11-14"));
        assert_eq!(r.carrier_says, "Delivered, In/At Mailbox");
        assert_eq!(r.events.len(), 3);
        assert_eq!(r.events[0].status, ShipStatus::Delivered);
        assert_eq!(r.events[1].status, ShipStatus::OutForDelivery);
        assert_eq!(r.events[2].status, ShipStatus::LabelCreated);
        assert_eq!(r.events[0].location.as_deref(), Some("SPRINGFIELD, IL 62701"));

        let req = &k.http.requests()[0];
        assert_eq!(req.url, "https://api.ship24.com/public/v1/trackers/track");
        assert_eq!(req.header_value("Authorization"), Some("Bearer s24-TEST-KEY-7f3a9c"));
        assert_eq!(String::from_utf8(req.body.clone().unwrap()).unwrap(), r#"{"trackingNumber":"9400111206206406260787"}"#);
        assert_requests_stay_on(&k.http, HOST, &[KEY]);
    }

    #[test]
    fn in_transit_with_courier_window() {
        let k = kit();
        k.http.push(200, IN_TRANSIT);
        let r = client(&k, 10).track(&Carrier::Usps, "9400111206206406260787").unwrap();
        assert_eq!(r.status, ShipStatus::InTransit);
        assert_eq!(r.eta.as_deref(), Some("2026-11-20"));
        assert_eq!(r.delivered_on, None);
        assert_eq!(r.events[0].at, crate::time::parse_iso("2026-11-17T04:10:00Z").unwrap().ms);
    }

    #[test]
    fn exception_return_and_pending() {
        let k = kit();
        k.http.push(200, RETURNED).push(200, PENDING).push(200, r#"{"data":{"trackings":[]}}"#);
        let c = client(&k, 10);
        assert_eq!(c.track(&Carrier::Ups, "1Z5R89390357567127").unwrap().status, ShipStatus::ReturnToSender);
        let p = c.track(&Carrier::Ups, "1Z879E930346834440").unwrap();
        assert_eq!((p.status, p.carrier_says.as_str()), (ShipStatus::Unknown, "No tracking events yet; Ship24 keeps looking"));
        assert_eq!(c.track(&Carrier::Ups, "1Z410E7W0392751591").unwrap().status, ShipStatus::Unknown);
    }

    #[test]
    fn odd_words_are_cleaned_and_every_event_has_some() {
        let (place, words) = (long('P', 250), long('w', 500));
        let answer = format!(
            r#"{{"data":{{"trackings":[{{"shipment":{{"statusMilestone":"in_transit","delivery":{{}}}},
            "events":[
                {{"status":"Arrived\r\nat\tfacility\u007f","occurrenceDatetime":"2026-11-16T10:00:00","location":"KANSAS CITY\nMO","statusMilestone":"in_transit"}},
                {{"status":"","occurrenceDatetime":"2026-11-15T10:00:00","statusMilestone":"in_transit"}},
                {{"status":"\u0007","occurrenceDatetime":"2026-11-14T10:00:00","statusMilestone":"info_received"}},
                {{"status":"{words}","occurrenceDatetime":"2026-11-13T10:00:00","location":"{place}","statusMilestone":"in_transit"}},
                {{"status":"Before the epoch","occurrenceDatetime":"1970-01-01T00:00:00+01:00","statusMilestone":"in_transit"}}
            ],"statistics":{{"timestamps":{{}}}}}}]}}}}"#
        );
        let k = kit();
        k.http.push(200, &answer);
        let r = client(&k, 10).track(&Carrier::Usps, "9400111206206406260787").unwrap();
        assert_storable(&r);
        assert_eq!(r.events.len(), 4, "the event before 1970 is dropped: the database refuses it");
        assert_eq!((r.events[0].description.as_str(), r.events[0].location.as_deref()), ("Arrived at facility", Some("KANSAS CITY MO")));
        assert_eq!(r.events[1].description, "In transit", "no words: the status label");
        assert_eq!(r.events[2].description, "Label created");
        assert_eq!(r.events[3].description.chars().count(), 300);
        assert_eq!(r.carrier_says, "Arrived at facility");
    }

    #[test]
    fn errors_map_and_never_leak_the_key() {
        let k = kit();
        let echo = format!(r#"{{"errors":[{{"code":"validation_error","message":"bad header Bearer {KEY}"}}],"data":null}}"#);
        k.http
            .push(401, r#"{"errors":[{"code":"unauthorized","message":"No valid API key provided."}],"data":null}"#)
            .push_with_headers(429, &[("Retry-After", "20")], "{}")
            .push(404, r#"{"errors":[{"code":"parcel_not_found","message":"Shipment not found yet."}],"data":null}"#)
            .push(402, r#"{"errors":[{"code":"quota_limit_reached","message":"Quota reached."}],"data":null}"#)
            .push(403, r#"{"errors":[{"code":"no_active_subscription","message":"No plan."}],"data":null}"#)
            .push(422, &echo)
            .push(200, "<html>not json</html>")
            .push_error(&format!("connection reset while sending {KEY}"));
        let c = client(&k, 100);
        let n = "9400111206206406260787";
        let errs: Vec<TrackError> = (0..8).map(|_| c.track(&Carrier::Usps, n).unwrap_err()).collect();
        assert_eq!(errs[0], TrackError::Auth { service: Service::Ship24 });
        assert_eq!(errs[1], TrackError::RateLimited { service: Service::Ship24, retry_after_secs: Some(20) });
        assert_eq!(errs[2], TrackError::NotFound { service: Service::Ship24 });
        assert!(matches!(&errs[3], TrackError::Quota { detail, .. } if detail.contains("10 a month")), "{:?}", errs[3]);
        assert!(matches!(&errs[4], TrackError::Quota { .. }));
        assert!(matches!(&errs[5], TrackError::Http { status: 422, detail, .. } if detail.contains("validation_error")));
        assert!(matches!(&errs[6], TrackError::BadResponse { .. }));
        assert!(matches!(&errs[7], TrackError::Network { .. }));
        for e in &errs {
            assert_no_leak(e, &[KEY]);
        }
    }

    #[test]
    fn monthly_shipments_are_counted_and_repeats_are_free() {
        let k = kit();
        for _ in 0..4 {
            k.http.push(200, PENDING);
        }
        let c = client(&k, 2);
        c.track(&Carrier::Ups, "1Z5R89390357567127").unwrap();
        c.track(&Carrier::Ups, "1Z879E930346834440").unwrap();
        // The same number again does not start a new shipment.
        c.track(&Carrier::Ups, "1Z5R89390357567127").unwrap();
        let err = c.track(&Carrier::Ups, "1Z410E7W0392751591").unwrap_err();
        assert!(matches!(&err, TrackError::Quota { detail, .. } if detail.contains("2026-11")), "{err:?}");
        assert_eq!(k.http.requests().len(), 3, "the over-quota number was never sent");
        // Next month the count starts again.
        k.clock.advance(20 * 86_400_000);
        c.track(&Carrier::Ups, "1Z410E7W0392751591").unwrap();
        assert_eq!(k.ledger.used("ship24", "2026-12"), 1);
    }

    #[test]
    fn amazon_and_bad_numbers_are_not_sent() {
        let k = kit();
        let c = client(&k, 10);
        assert_eq!(c.track(&Carrier::AmazonLogistics, "TBA000000000000").unwrap_err(), TrackError::Unsupported { service: Service::Ship24 });
        assert_eq!(c.track(&Carrier::Ups, "1Z/../../x").unwrap_err(), TrackError::BadNumber);
        assert!(k.http.requests().is_empty());
    }
}
