//! FedEx Track API.
//!
//! **Built from FedEx's developer documentation** (OAuth client-credentials token, Track by
//! Tracking Number, the track status codes) and published client structs and sandbox samples
//! of its answers. **Never run against the live API.**
//!
//! Token: `POST https://apis.fedex.com/oauth/token`, form `grant_type=client_credentials`,
//! `client_id`, `client_secret`; the answer's `expires_in` (about an hour) decides how long it is
//! kept. FedEx blocks an IP for 10 minutes when tokens are asked for too often, so it is cached.
//! Track: `POST https://apis.fedex.com/track/v1/trackingnumbers` with
//! `{"includeDetailedScans": true, "trackingInfo": [{"trackingNumberInfo": {"trackingNumber": …}}]}`.
//! A tracking number FedEx does not know comes back as HTTP 200 with
//! `trackResults[0].error.code` = `TRACKING.TRACKINGNUMBER.NOTFOUND`.

use serde_json::Value;
use shop_core::model::{Carrier, ShipStatus, TrackingEvent};

use crate::http::{Request, Response, HOUSE_GAP_MS};
use crate::keys::ClientCreds;
use crate::links::encode;
use crate::oauth::{token, TokenCache};
use crate::time::parse_iso;
use crate::{check_number, clean, finish, join_place, json, lookup, newest_first, status_error, text, Deps, Service, TrackError, TrackResult, Tracker};

pub const HOST: &str = "apis.fedex.com";
const TOKEN_URL: &str = "https://apis.fedex.com/oauth/token";
const TRACK_URL: &str = "https://apis.fedex.com/track/v1/trackingnumbers";

/// FedEx status codes (`latestStatusDetail.derivedCode`/`code`, `scanEvents[].derivedStatusCode`/
/// `eventType`) to shop-hub's status. Unlisted codes are `Unknown`.
pub const CODES: &[(&str, ShipStatus)] = &[
    ("OC", ShipStatus::LabelCreated), // Shipment information sent to FedEx
    ("IN", ShipStatus::LabelCreated), // Initiated
    ("PU", ShipStatus::InTransit),    // Picked up
    ("PX", ShipStatus::InTransit),
    ("IT", ShipStatus::InTransit),
    ("IX", ShipStatus::InTransit),
    ("AR", ShipStatus::InTransit), // Arrived at
    ("DP", ShipStatus::InTransit), // Departed
    ("AF", ShipStatus::InTransit),
    ("FD", ShipStatus::InTransit),
    ("OF", ShipStatus::InTransit),
    ("SF", ShipStatus::InTransit),
    ("LO", ShipStatus::InTransit),
    ("PL", ShipStatus::InTransit),
    ("PF", ShipStatus::InTransit),
    ("AA", ShipStatus::InTransit),
    ("AC", ShipStatus::InTransit),
    ("AP", ShipStatus::InTransit),
    ("AX", ShipStatus::InTransit),
    ("OX", ShipStatus::InTransit),
    ("CC", ShipStatus::InTransit), // Cleared customs
    ("CP", ShipStatus::InTransit), // Clearance in progress
    ("EA", ShipStatus::InTransit),
    ("ED", ShipStatus::InTransit),
    ("EO", ShipStatus::InTransit),
    ("EP", ShipStatus::InTransit),
    ("TR", ShipStatus::InTransit),
    ("CH", ShipStatus::InTransit),
    ("SP", ShipStatus::InTransit),
    ("PM", ShipStatus::InTransit),
    ("DS", ShipStatus::InTransit),
    ("DR", ShipStatus::InTransit),
    ("RR", ShipStatus::InTransit),
    ("RM", ShipStatus::InTransit),
    ("RC", ShipStatus::InTransit),
    ("OD", ShipStatus::OutForDelivery),
    ("AD", ShipStatus::OutForDelivery), // At delivery
    ("DL", ShipStatus::Delivered),
    ("DE", ShipStatus::Exception), // Delivery exception
    ("SE", ShipStatus::Exception), // Shipment exception
    ("DY", ShipStatus::Exception), // Delay
    ("DD", ShipStatus::Exception), // Delivery delay
    ("CD", ShipStatus::Exception), // Clearance delay
    ("PD", ShipStatus::Exception), // Pickup delay
    ("CA", ShipStatus::Exception), // Cancelled
    ("HL", ShipStatus::Exception), // Held at a location for pickup: the user has to act
    ("RS", ShipStatus::ReturnToSender),
];

pub fn map_status(code: Option<&str>) -> ShipStatus {
    lookup(CODES, code).unwrap_or(ShipStatus::Unknown)
}

pub struct Fedex {
    creds: ClientCreds,
    deps: Deps,
    cache: TokenCache,
}

impl Fedex {
    pub fn new(creds: ClientCreds, deps: Deps) -> Fedex {
        Fedex { creds, deps, cache: TokenCache::default() }
    }

    fn token_request(&self) -> Request {
        let form = format!("grant_type=client_credentials&client_id={}&client_secret={}", encode(self.creds.client_id.expose()), encode(self.creds.client_secret.expose()));
        Request::post(TOKEN_URL, "application/x-www-form-urlencoded", form).header("Accept", "application/json")
    }
}

impl Tracker for Fedex {
    fn name(&self) -> &'static str {
        "FedEx"
    }

    fn supports(&self, carrier: &Carrier) -> bool {
        matches!(carrier, Carrier::Fedex)
    }

    fn track(&self, carrier: &Carrier, number: &str) -> Result<TrackResult, TrackError> {
        let service = Service::Fedex;
        if !self.supports(carrier) {
            return Err(TrackError::Unsupported { service });
        }
        let n = check_number(number)?;
        let body = serde_json::json!({ "includeDetailedScans": true, "trackingInfo": [{ "trackingNumberInfo": { "trackingNumber": n } }] }).to_string();
        let mut resp: Option<Response> = None;
        for _ in 0..2 {
            let held = self.cache.value().unwrap_or_default();
            let secrets = [self.creds.client_id.expose(), self.creds.client_secret.expose(), held.as_str()];
            let tok = token(&self.cache, &self.deps, HOST, service, || self.token_request(), &secrets)?;
            let req = Request::post(TRACK_URL, "application/json", body.clone())
                .header("Authorization", format!("Bearer {}", tok.expose()))
                .header("X-locale", "en_US")
                .header("Accept", "application/json");
            let r = self.deps.send(&req, HOST, HOUSE_GAP_MS, service, &[secrets[0], secrets[1], tok.expose()])?;
            let refused = r.status == 401;
            resp = Some(r);
            if !refused {
                break;
            }
            // The token was refused before its time: drop it and try once with a new one.
            self.cache.clear();
        }
        let resp = resp.ok_or(TrackError::Auth { service })?;
        let held = self.cache.value().unwrap_or_default();
        let secrets = [self.creds.client_id.expose(), self.creds.client_secret.expose(), held.as_str()];
        if resp.status == 200 {
            return match parse(&resp.body) {
                Ok(Some(r)) => Ok(r),
                Ok(None) => Err(TrackError::NotFound { service }),
                Err(d) => Err(TrackError::BadResponse { service, detail: clean(&d, &secrets) }),
            };
        }
        let v = json(&resp.body).unwrap_or(Value::Null);
        let code = text(&v, "/errors/0/code");
        if code.is_some_and(|c| c.contains("NOTFOUND")) {
            return Err(TrackError::NotFound { service });
        }
        let detail = [code, text(&v, "/errors/0/message")].into_iter().flatten().collect::<Vec<_>>().join(": ");
        Err(status_error(service, &resp, clean(&detail, &secrets)))
    }
}

/// Reads a Track by Tracking Number answer; `None` when FedEx does not know the number.
pub(crate) fn parse(body: &[u8]) -> Result<Option<TrackResult>, String> {
    let v = json(body)?;
    let Some(t) = v.pointer("/output/completeTrackResults/0/trackResults/0") else {
        return Err("no output.completeTrackResults[0].trackResults[0] in the answer".into());
    };
    let latest = t.pointer("/latestStatusDetail");
    if let Some(code) = text(t, "/error/code") {
        if latest.is_none() || code.contains("NOTFOUND") {
            return if code.contains("NOTFOUND") { Ok(None) } else { Err(format!("FedEx error {code}")) };
        }
    }
    let latest = latest.unwrap_or(&Value::Null);
    let status = map_status(text(latest, "/derivedCode").or_else(|| text(latest, "/code")));
    let place = |v: &Value, base: &str| join_place(&[text(v, &format!("{base}/city")), text(v, &format!("{base}/stateOrProvinceCode")), text(v, &format!("{base}/countryCode"))]);
    let mut events = Vec::new();
    for e in t.pointer("/scanEvents").and_then(Value::as_array).into_iter().flatten() {
        let Some(stamp) = text(e, "/date").and_then(parse_iso) else {
            continue;
        };
        events.push(TrackingEvent {
            at: stamp.ms,
            status: map_status(text(e, "/derivedStatusCode").or_else(|| text(e, "/eventType"))),
            location: place(e, "/scanLocation"),
            description: text(e, "/eventDescription").or_else(|| text(e, "/derivedStatus")).unwrap_or_default().to_string(),
        });
    }
    newest_first(&mut events);
    let date_of = |kind: &str| {
        t.pointer("/dateAndTimes").and_then(Value::as_array).into_iter().flatten().find(|d| text(d, "/type") == Some(kind)).and_then(|d| text(d, "/dateTime")).and_then(parse_iso).map(|s| s.date)
    };
    let eta = date_of("ESTIMATED_DELIVERY")
        .or_else(|| ["/estimatedDeliveryTimeWindow/window/ends", "/estimatedDeliveryTimeWindow/window/begins"].iter().find_map(|p| text(t, p).and_then(parse_iso)).map(|s| s.date));
    let delivered_on = if status == ShipStatus::Delivered { date_of("ACTUAL_DELIVERY") } else { None };
    let says = text(latest, "/statusByLocale").or_else(|| text(latest, "/description")).unwrap_or("No status yet");
    let carrier_says = match place(latest, "/scanLocation") {
        Some(p) => format!("{says} ({p})"),
        None => says.to_string(),
    };
    Ok(Some(finish(TrackResult { status, eta, delivered_on, events, carrier_says })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{assert_no_leak, assert_requests_stay_on, assert_storable, kit, long, Kit};
    use crate::Secret;

    const ID: &str = "fx-TEST-ID-l7a2b9";
    const SECRET: &str = "fx-TEST-SECRET-90cd1e";
    const TOKEN: &str = r#"{"access_token":"fx-TOKEN-aa11","token_type":"bearer","expires_in":3599,"scope":"CXS"}"#;
    const TOKEN2: &str = r#"{"access_token":"fx-TOKEN-bb22","token_type":"bearer","expires_in":3599,"scope":"CXS"}"#;

    const DELIVERED: &str = r#"{"transactionId":"tx-1","output":{"completeTrackResults":[{"trackingNumber":"986578788855","trackResults":[{
        "trackingNumberInfo":{"trackingNumber":"986578788855","carrierCode":"FDXE"},
        "latestStatusDetail":{"code":"DL","derivedCode":"DL","statusByLocale":"Delivered","description":"Delivered","scanLocation":{"city":"PORTLAND","stateOrProvinceCode":"OR","countryCode":"US"}},
        "dateAndTimes":[{"type":"ACTUAL_DELIVERY","dateTime":"2026-11-13T10:42:00-08:00"},{"type":"ACTUAL_PICKUP","dateTime":"2026-11-11T16:00:00-05:00"},{"type":"SHIP","dateTime":"2026-11-11T00:00:00-06:00"}],
        "scanEvents":[
            {"date":"2026-11-13T10:42:00-08:00","eventType":"DL","eventDescription":"Delivered","scanLocation":{"city":"PORTLAND","stateOrProvinceCode":"OR","countryCode":"US"},"derivedStatusCode":"DL","derivedStatus":"Delivered"},
            {"date":"2026-11-13T07:58:00-08:00","eventType":"OD","eventDescription":"On FedEx vehicle for delivery","scanLocation":{"city":"PORTLAND","stateOrProvinceCode":"OR"},"derivedStatusCode":"IT","derivedStatus":"In transit"},
            {"date":"2026-11-11T16:00:00-05:00","eventType":"PU","eventDescription":"Picked up","scanLocation":{"city":"MEMPHIS","stateOrProvinceCode":"TN"},"derivedStatusCode":"PU","derivedStatus":"Picked up"}
        ]}]}]}}"#;

    const IN_TRANSIT: &str = r#"{"output":{"completeTrackResults":[{"trackingNumber":"041441760228964","trackResults":[{
        "latestStatusDetail":{"code":"IT","derivedCode":"IT","statusByLocale":"In transit","description":"Departed FedEx location"},
        "dateAndTimes":[{"type":"ESTIMATED_DELIVERY","dateTime":"2026-11-19T00:00:00-06:00"}],
        "estimatedDeliveryTimeWindow":{"window":{"ends":"2026-11-20T20:00:00-06:00"}},
        "scanEvents":[{"date":"2026-11-17T03:10:00-06:00","eventType":"DP","eventDescription":"Departed FedEx location","scanLocation":{"city":"MEMPHIS","stateOrProvinceCode":"TN"},"derivedStatusCode":"IT"}]}]}]}}"#;

    const EXCEPTION: &str = r#"{"output":{"completeTrackResults":[{"trackingNumber":"5682 8361 0012 734","trackResults":[{
        "latestStatusDetail":{"code":"DE","derivedCode":"DE","statusByLocale":"Delivery exception","description":"Customer not available or business closed"},
        "estimatedDeliveryTimeWindow":{"window":{"begins":"2026-11-18T08:00:00-06:00","ends":"2026-11-18T20:00:00-06:00"}},
        "scanEvents":[]}]}]}}"#;

    const NOT_FOUND: &str = r#"{"output":{"completeTrackResults":[{"trackingNumber":"123456789012","trackResults":[{
        "trackingNumberInfo":{"trackingNumber":"123456789012"},
        "error":{"code":"TRACKING.TRACKINGNUMBER.NOTFOUND","message":"Tracking number cannot be found. Please correct the tracking number and try again."}}]}]}}"#;

    fn client(k: &Kit) -> Fedex {
        Fedex::new(ClientCreds { client_id: Secret::new(ID).unwrap(), client_secret: Secret::new(SECRET).unwrap() }, k.deps.clone())
    }

    #[test]
    fn status_table() {
        for (code, want) in [
            ("OC", ShipStatus::LabelCreated),
            ("PU", ShipStatus::InTransit),
            ("IT", ShipStatus::InTransit),
            ("AR", ShipStatus::InTransit),
            ("OD", ShipStatus::OutForDelivery),
            ("DL", ShipStatus::Delivered),
            ("DE", ShipStatus::Exception),
            ("SE", ShipStatus::Exception),
            ("HL", ShipStatus::Exception),
            ("RS", ShipStatus::ReturnToSender),
            ("ZZ", ShipStatus::Unknown),
        ] {
            assert_eq!(map_status(Some(code)), want, "{code}");
        }
        assert_eq!(map_status(Some("dl")), ShipStatus::Delivered);
        assert_eq!(map_status(None), ShipStatus::Unknown);
        let codes: std::collections::HashSet<_> = CODES.iter().map(|(c, _)| *c).collect();
        assert_eq!(codes.len(), CODES.len(), "no code listed twice");
    }

    #[test]
    fn delivered_with_token_then_cached() {
        let k = kit();
        k.http.push(200, TOKEN).push(200, DELIVERED).push(200, IN_TRANSIT);
        let c = client(&k);
        let r = c.track(&Carrier::Fedex, "986578788855").unwrap();
        assert_eq!(r.status, ShipStatus::Delivered);
        assert_eq!(r.delivered_on.as_deref(), Some("2026-11-13"));
        assert_eq!(r.carrier_says, "Delivered (PORTLAND, OR, US)");
        assert_eq!(r.events.len(), 3);
        assert_eq!(r.events[0].status, ShipStatus::Delivered);
        assert_eq!(r.events[2].location.as_deref(), Some("MEMPHIS, TN"));
        // A second lookup reuses the token.
        c.track(&Carrier::Fedex, "041441760228964").unwrap();
        let reqs = k.http.requests();
        assert_eq!(reqs.len(), 3);
        assert_eq!(reqs[0].url, TOKEN_URL);
        let form = String::from_utf8(reqs[0].body.clone().unwrap()).unwrap();
        assert_eq!(form, format!("grant_type=client_credentials&client_id={ID}&client_secret={SECRET}"));
        assert_eq!(reqs[1].url, TRACK_URL);
        assert_eq!(reqs[1].header_value("Authorization"), Some("Bearer fx-TOKEN-aa11"));
        assert_eq!(reqs[2].header_value("Authorization"), Some("Bearer fx-TOKEN-aa11"));
        let sent: Value = serde_json::from_slice(reqs[1].body.as_ref().unwrap()).unwrap();
        assert_eq!(sent.pointer("/trackingInfo/0/trackingNumberInfo/trackingNumber").and_then(Value::as_str), Some("986578788855"));
        assert_requests_stay_on(&k.http, HOST, &[ID, SECRET, "fx-TOKEN-aa11"]);
    }

    #[test]
    fn in_transit_and_exception() {
        let k = kit();
        k.http.push(200, TOKEN).push(200, IN_TRANSIT).push(200, EXCEPTION);
        let c = client(&k);
        let r = c.track(&Carrier::Fedex, "041441760228964").unwrap();
        assert_eq!((r.status, r.eta.as_deref()), (ShipStatus::InTransit, Some("2026-11-19")));
        let r = c.track(&Carrier::Fedex, "568283610012734").unwrap();
        assert_eq!((r.status, r.eta.as_deref()), (ShipStatus::Exception, Some("2026-11-18")));
        assert_eq!(r.carrier_says, "Delivery exception");
    }

    #[test]
    fn odd_words_are_cleaned_and_every_event_has_some() {
        let (city, words) = (long('C', 250), long('w', 500));
        let answer = format!(
            r#"{{"output":{{"completeTrackResults":[{{"trackingNumber":"986578788855","trackResults":[{{
            "latestStatusDetail":{{"code":"IT","derivedCode":"IT","statusByLocale":"In transit\n{words}","scanLocation":{{"city":"{city}"}}}},
            "scanEvents":[
                {{"date":"2026-11-17T03:10:00-06:00","derivedStatusCode":"IT","eventDescription":"Departed\r\nFedEx\u001blocation","scanLocation":{{"city":"MEMPHIS\t","stateOrProvinceCode":"TN"}}}},
                {{"date":"2026-11-16T03:10:00-06:00","derivedStatusCode":"PU"}},
                {{"date":"2026-11-15T03:10:00-06:00","eventType":"OC","eventDescription":"\u0000"}},
                {{"date":"2026-11-14T03:10:00-06:00","derivedStatusCode":"IT","eventDescription":"{words}","scanLocation":{{"city":"{city}"}}}}
            ]}}]}}]}}}}"#
        );
        let k = kit();
        k.http.push(200, TOKEN).push(200, &answer);
        let r = client(&k).track(&Carrier::Fedex, "986578788855").unwrap();
        assert_storable(&r);
        assert_eq!(r.events.len(), 4);
        assert_eq!((r.events[0].description.as_str(), r.events[0].location.as_deref()), ("Departed FedEx location", Some("MEMPHIS, TN")));
        assert_eq!(r.events[1].description, "In transit", "no words: the status label");
        assert_eq!(r.events[2].description, "Label created");
        assert_eq!(r.events[3].description.chars().count(), 300);
        assert!(r.events[3].location.as_ref().is_some_and(|l| l.chars().count() <= 300));
        assert!(r.carrier_says.starts_with("In transit www"), "{}", r.carrier_says);
    }

    #[test]
    fn expired_token_is_renewed() {
        let k = kit();
        k.http.push(200, TOKEN).push(200, IN_TRANSIT).push(200, TOKEN2).push(200, IN_TRANSIT);
        let c = client(&k);
        c.track(&Carrier::Fedex, "041441760228964").unwrap();
        k.clock.advance(3_600_000);
        c.track(&Carrier::Fedex, "041441760228964").unwrap();
        let reqs = k.http.requests();
        assert_eq!(reqs[2].url, TOKEN_URL);
        assert_eq!(reqs[3].header_value("Authorization"), Some("Bearer fx-TOKEN-bb22"));
    }

    #[test]
    fn a_refused_token_is_replaced_once() {
        let k = kit();
        let unauthorized = r#"{"transactionId":"tx","errors":[{"code":"NOT.AUTHORIZED.ERROR","message":"Access token expired. Please modify your request and try again."}]}"#;
        k.http.push(200, TOKEN).push(401, unauthorized).push(200, TOKEN2).push(200, IN_TRANSIT);
        assert_eq!(client(&k).track(&Carrier::Fedex, "041441760228964").unwrap().status, ShipStatus::InTransit);
        let k = kit();
        k.http.push(200, TOKEN).push(401, unauthorized).push(200, TOKEN2).push(401, unauthorized);
        assert_eq!(client(&k).track(&Carrier::Fedex, "041441760228964").unwrap_err(), TrackError::Auth { service: Service::Fedex });
        assert_eq!(k.http.unanswered(), 0);
    }

    #[test]
    fn errors_map_and_never_leak() {
        let k = kit();
        let echo = format!(r#"{{"errors":[{{"code":"BAD.REQUEST.ERROR","message":"client {ID} secret {SECRET} token fx-TOKEN-aa11"}}]}}"#);
        k.http
            .push(401, r#"{"errors":[{"code":"NOT.AUTHORIZED.ERROR","message":"The given client credentials were not valid."}]}"#)
            .push(200, TOKEN)
            .push(200, NOT_FOUND)
            .push_with_headers(429, &[("Retry-After", "10")], r#"{"errors":[{"code":"TOO.MANY.REQUESTS","message":"We have received too many requests"}]}"#)
            .push(400, &echo)
            .push(200, r#"{"output":{}}"#);
        let c = client(&k);
        let errs: Vec<TrackError> = (0..5).map(|_| c.track(&Carrier::Fedex, "986578788855").unwrap_err()).collect();
        assert_eq!(errs[0], TrackError::Auth { service: Service::Fedex });
        assert_eq!(errs[1], TrackError::NotFound { service: Service::Fedex });
        assert_eq!(errs[2], TrackError::RateLimited { service: Service::Fedex, retry_after_secs: Some(10) });
        assert!(matches!(&errs[3], TrackError::Http { status: 400, detail, .. } if detail.contains("BAD.REQUEST.ERROR")), "{:?}", errs[3]);
        assert!(matches!(&errs[4], TrackError::BadResponse { .. }));
        for e in &errs {
            assert_no_leak(e, &[ID, SECRET, "fx-TOKEN-aa11"]);
        }
    }

    #[test]
    fn only_fedex_numbers() {
        let k = kit();
        assert_eq!(client(&k).track(&Carrier::Usps, "9400111206206406260787").unwrap_err(), TrackError::Unsupported { service: Service::Fedex });
        assert!(k.http.requests().is_empty());
    }
}
