//! UPS Tracking API.
//!
//! **Built from UPS's published OpenAPI files** (`UPS-API/api-documentation` on GitHub:
//! `Tracking.yaml`, `OAuthClientCredentials.yaml`, read 2026-11-17). The activity status `type`
//! letters come from UPS's tracking appendix as quoted by integrators (UPS's own appendix page
//! refused automated reading). **Never run against the live API.**
//!
//! Token: `POST https://onlinetools.ups.com/security/v1/oauth/token`, Basic authorization with
//! the client id and secret, form `grant_type=client_credentials`; `expires_in` is a string of
//! seconds. Track: `GET https://onlinetools.ups.com/api/track/v1/details/{number}` with
//! `transId` (unique per request, up to 32 characters) and `transactionSrc` headers. Covers 1Z
//! numbers, waybills and Mail Innovations. A number UPS does not know comes back as 404, or as 200
//! with warning `TW0001` ("Tracking Information Not Found").

use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use shop_core::model::{Carrier, ShipStatus, TrackingEvent};

use crate::http::{Request, Response, HOUSE_GAP_MS};
use crate::keys::ClientCreds;
use crate::links::encode;
use crate::oauth::{base64, token, TokenCache};
use crate::time::parse_compact;
use crate::{check_number, clean, finish, join_place, json, lookup, newest_first, status_error, text, Deps, Service, TrackError, TrackResult, Tracker};

pub const HOST: &str = "onlinetools.ups.com";
const TOKEN_URL: &str = "https://onlinetools.ups.com/security/v1/oauth/token";
const TRACK_URL: &str = "https://onlinetools.ups.com/api/track/v1/details/";
const QUERY: &str = "?locale=en_US&returnSignature=false&returnMilestones=false&returnPOD=false";
const SOURCE: &str = "shop-hub";

/// UPS activity status `type` to shop-hub's status.
pub const TYPES: &[(&str, ShipStatus)] = &[
    ("M", ShipStatus::LabelCreated), // Billing information received (label created)
    ("MV", ShipStatus::Unknown),     // Billing information voided
    ("P", ShipStatus::InTransit),    // Pickup
    ("I", ShipStatus::InTransit),
    ("W", ShipStatus::InTransit),  // Warehousing
    ("DO", ShipStatus::InTransit), // Delivered to origin CFS (freight)
    ("DD", ShipStatus::InTransit), // Delivered to destination CFS (freight), not to the buyer
    ("O", ShipStatus::OutForDelivery),
    ("D", ShipStatus::Delivered),
    ("X", ShipStatus::Exception),
    ("RS", ShipStatus::ReturnToSender),
    ("NA", ShipStatus::Unknown),
];

/// UPS reports "Out For Delivery Today" as an in-transit (`I`) activity; its words say more.
pub const WORDS: &[(&str, ShipStatus)] = &[("out for delivery", ShipStatus::OutForDelivery), ("returned to sender", ShipStatus::ReturnToSender), ("returning to sender", ShipStatus::ReturnToSender)];

pub fn map_status(kind: Option<&str>, words: Option<&str>) -> ShipStatus {
    let base = lookup(TYPES, kind).unwrap_or(ShipStatus::Unknown);
    if matches!(base, ShipStatus::InTransit | ShipStatus::Unknown) {
        let said = words.unwrap_or_default().to_ascii_lowercase();
        if let Some((_, s)) = WORDS.iter().find(|(w, _)| said.contains(w)) {
            return *s;
        }
    }
    base
}

pub struct Ups {
    creds: ClientCreds,
    deps: Deps,
    cache: TokenCache,
    seq: AtomicU64,
}

impl Ups {
    pub fn new(creds: ClientCreds, deps: Deps) -> Ups {
        Ups { creds, deps, cache: TokenCache::default(), seq: AtomicU64::new(0) }
    }

    fn token_request(&self) -> Request {
        let basic = base64(format!("{}:{}", self.creds.client_id.expose(), self.creds.client_secret.expose()).as_bytes());
        Request::post(TOKEN_URL, "application/x-www-form-urlencoded", "grant_type=client_credentials").header("Authorization", format!("Basic {basic}")).header("Accept", "application/json")
    }

    /// `shophub` + milliseconds + a counter: unique per request, at most 32 characters.
    fn trans_id(&self) -> String {
        let n = self.seq.fetch_add(1, Ordering::Relaxed) % 1_000_000;
        format!("shophub{}{n}", self.deps.clock.now_ms().rem_euclid(10_000_000_000_000))
    }
}

impl Tracker for Ups {
    fn name(&self) -> &'static str {
        "UPS"
    }

    fn supports(&self, carrier: &Carrier) -> bool {
        matches!(carrier, Carrier::Ups)
    }

    fn track(&self, carrier: &Carrier, number: &str) -> Result<TrackResult, TrackError> {
        let service = Service::Ups;
        if !self.supports(carrier) {
            return Err(TrackError::Unsupported { service });
        }
        let n = check_number(number)?;
        let basic = base64(format!("{}:{}", self.creds.client_id.expose(), self.creds.client_secret.expose()).as_bytes());
        let url = format!("{TRACK_URL}{}{QUERY}", encode(&n));
        let mut resp: Option<Response> = None;
        for _ in 0..2 {
            let held = self.cache.value().unwrap_or_default();
            let secrets = [self.creds.client_id.expose(), self.creds.client_secret.expose(), basic.as_str(), held.as_str()];
            let tok = token(&self.cache, &self.deps, HOST, service, || self.token_request(), &secrets)?;
            let req = Request::get(url.clone())
                .header("Authorization", format!("Bearer {}", tok.expose()))
                .header("transId", self.trans_id())
                .header("transactionSrc", SOURCE)
                .header("Accept", "application/json");
            let r = self.deps.send(&req, HOST, HOUSE_GAP_MS, service, &[secrets[0], secrets[1], secrets[2], tok.expose()])?;
            let refused = r.status == 401;
            resp = Some(r);
            if !refused {
                break;
            }
            self.cache.clear();
        }
        let resp = resp.ok_or(TrackError::Auth { service })?;
        let held = self.cache.value().unwrap_or_default();
        let secrets = [self.creds.client_id.expose(), self.creds.client_secret.expose(), basic.as_str(), held.as_str()];
        if resp.status == 200 {
            return match parse(&resp.body) {
                Ok(Some(r)) => Ok(r),
                Ok(None) => Err(TrackError::NotFound { service }),
                Err(d) => Err(TrackError::BadResponse { service, detail: clean(&d, &secrets) }),
            };
        }
        let v = json(&resp.body).unwrap_or(Value::Null);
        let code = text(&v, "/response/errors/0/code");
        if code == Some("TW0001") {
            return Err(TrackError::NotFound { service });
        }
        let detail = [code, text(&v, "/response/errors/0/message")].into_iter().flatten().collect::<Vec<_>>().join(": ");
        Err(status_error(service, &resp, clean(&detail, &secrets)))
    }
}

/// Reads a `/track/v1/details` answer; `None` when UPS does not know the number.
pub(crate) fn parse(body: &[u8]) -> Result<Option<TrackResult>, String> {
    let v = json(body)?;
    let Some(ship) = v.pointer("/trackResponse/shipment/0") else {
        return Err("no trackResponse.shipment[0] in the answer".into());
    };
    let Some(p) = ship.pointer("/package/0") else {
        return if ship.get("warnings").is_some() { Ok(None) } else { Err("no package in the answer".into()) };
    };
    let latest_activity = p.pointer("/activity/0/status").unwrap_or(&Value::Null);
    let current = p.pointer("/currentStatus").filter(|c| text(c, "/type").is_some() || text(c, "/description").is_some()).unwrap_or(latest_activity);
    let words = |s: &Value| text(s, "/description").or_else(|| text(s, "/simplifiedTextDescription")).map(str::to_string);
    let status = map_status(text(current, "/type"), words(current).as_deref());
    let place = |a: &Value| join_place(&[text(a, "/location/address/city"), text(a, "/location/address/stateProvince"), text(a, "/location/address/countryCode")]);
    let mut events = Vec::new();
    let mut newest_day: Option<(i64, String)> = None;
    for a in p.pointer("/activity").and_then(Value::as_array).into_iter().flatten() {
        let Some(stamp) = text(a, "/date").and_then(|d| parse_compact(d, text(a, "/time"), text(a, "/gmtOffset"))) else {
            continue;
        };
        let st = a.pointer("/status").unwrap_or(&Value::Null);
        let said = words(st).unwrap_or_default();
        if newest_day.as_ref().is_none_or(|(at, _)| stamp.ms > *at) {
            newest_day = Some((stamp.ms, stamp.date.clone()));
        }
        events.push(TrackingEvent { at: stamp.ms, status: map_status(text(st, "/type"), Some(&said)), location: place(a), description: said });
    }
    newest_first(&mut events);
    let date_of = |kind: &str| {
        p.pointer("/deliveryDate").and_then(Value::as_array).into_iter().flatten().find(|d| text(d, "/type") == Some(kind)).and_then(|d| text(d, "/date")).and_then(|d| parse_compact(d, None, None)).map(|s| s.date)
    };
    let eta = date_of("RDD").or_else(|| date_of("SDD"));
    let delivered_on = if status == ShipStatus::Delivered { date_of("DEL").or_else(|| newest_day.map(|(_, d)| d)) } else { None };
    let says = words(current).unwrap_or_else(|| "No status yet".into());
    let carrier_says = match text(p, "/deliveryInformation/location") {
        Some(spot) if status == ShipStatus::Delivered => format!("{says}, {spot}"),
        _ => says,
    };
    Ok(Some(finish(TrackResult { status, eta, delivered_on, events, carrier_says })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{assert_no_leak, assert_requests_stay_on, assert_storable, kit, long, Kit};
    use crate::Secret;

    const ID: &str = "ups-TEST-ID-3e8f01";
    const SECRET: &str = "ups-TEST-SECRET-b6d24a";
    const TOKEN: &str = r#"{"token_type":"Bearer","issued_at":"1794916800000","client_id":"ups-TEST-ID-3e8f01","access_token":"ups-TOKEN-cc33","expires_in":"14399","refresh_count":"0","status":"approved"}"#;

    const DELIVERED: &str = r#"{"trackResponse":{"shipment":[{"inquiryNumber":"1Z5R89390357567127","package":[{
        "trackingNumber":"1Z5R89390357567127",
        "deliveryDate":[{"type":"DEL","date":"20261113"}],
        "deliveryTime":{"type":"DEL","endTime":"141200"},
        "deliveryInformation":{"location":"Front Door","receivedBy":""},
        "currentStatus":{"description":"Delivered","code":"011","simplifiedTextDescription":"Delivered","statusCode":"011","type":"D"},
        "activity":[
            {"location":{"address":{"city":"Austin","stateProvince":"TX","countryCode":"US"}},"status":{"type":"D","description":"DELIVERED","code":"KB","statusCode":"011"},"date":"20261113","time":"141200","gmtDate":"20261113","gmtOffset":"-06:00","gmtTime":"20:12:00"},
            {"location":{"address":{"city":"Austin","stateProvince":"TX","countryCode":"US"}},"status":{"type":"I","description":"Out For Delivery Today","code":"OT","statusCode":"021"},"date":"20261113","time":"071000","gmtOffset":"-06:00"},
            {"location":{"address":{"city":"Louisville","stateProvince":"KY","countryCode":"US"}},"status":{"type":"I","description":"Departed from Facility","code":"DP","statusCode":"005"},"date":"20261112","time":"030500","gmtOffset":"-05:00"},
            {"location":{"address":{"countryCode":"US"}},"status":{"type":"M","description":"Shipper created a label, UPS has not received the package yet.","code":"MP","statusCode":"003"},"date":"20261110","time":"121500"}
        ],"packageCount":1}]}]}}"#;

    const IN_TRANSIT: &str = r#"{"trackResponse":{"shipment":[{"inquiryNumber":"1Z879E930346834440","package":[{
        "deliveryDate":[{"type":"SDD","date":"20261119"},{"type":"RDD","date":"20261120"}],
        "currentStatus":{"description":"On the Way","code":"005","type":"I"},
        "activity":[{"location":{"address":{"city":"Hodgkins","stateProvince":"IL","countryCode":"US"}},"status":{"type":"I","description":"Arrived at Facility"},"date":"20261116","time":"230000","gmtOffset":"-06:00"}]}]}]}}"#;

    const EXCEPTION: &str = r#"{"trackResponse":{"shipment":[{"package":[{
        "currentStatus":{"description":"The receiver was not available for delivery. We'll make a second attempt the next business day.","type":"X"},
        "deliveryDate":[{"type":"RDD","date":"20261118"}],
        "activity":[{"status":{"type":"X","description":"The receiver was not available for delivery."},"date":"20261117","time":"113000"}]}]}]}}"#;

    const NOT_FOUND_200: &str = r#"{"trackResponse":{"shipment":[{"inquiryNumber":"1Z410E7W0392751591","warnings":[{"code":"TW0001","message":"Tracking Information Not Found"}]}]}}"#;
    const NOT_FOUND_404: &str = r#"{"response":{"errors":[{"code":"TW0001","message":"Tracking Information Not Found"}]}}"#;

    fn client(k: &Kit) -> Ups {
        Ups::new(ClientCreds { client_id: Secret::new(ID).unwrap(), client_secret: Secret::new(SECRET).unwrap() }, k.deps.clone())
    }

    #[test]
    fn status_table() {
        assert_eq!(map_status(Some("M"), Some("Shipper created a label")), ShipStatus::LabelCreated);
        assert_eq!(map_status(Some("P"), Some("Pickup Scan")), ShipStatus::InTransit);
        assert_eq!(map_status(Some("I"), Some("Arrived at Facility")), ShipStatus::InTransit);
        assert_eq!(map_status(Some("I"), Some("Out For Delivery Today")), ShipStatus::OutForDelivery);
        assert_eq!(map_status(Some("O"), None), ShipStatus::OutForDelivery);
        assert_eq!(map_status(Some("D"), Some("DELIVERED")), ShipStatus::Delivered);
        assert_eq!(map_status(Some("X"), Some("Out for delivery attempt failed")), ShipStatus::Exception);
        assert_eq!(map_status(Some("RS"), None), ShipStatus::ReturnToSender);
        assert_eq!(map_status(Some("I"), Some("Returning to Sender: the address was wrong")), ShipStatus::ReturnToSender);
        assert_eq!(map_status(Some("MV"), None), ShipStatus::Unknown);
        assert_eq!(map_status(None, None), ShipStatus::Unknown);
    }

    #[test]
    fn delivered() {
        let k = kit();
        k.http.push(200, TOKEN).push(200, DELIVERED);
        let r = client(&k).track(&Carrier::Ups, "1Z5R89390357567127").unwrap();
        assert_eq!(r.status, ShipStatus::Delivered);
        assert_eq!(r.delivered_on.as_deref(), Some("2026-11-13"));
        assert_eq!(r.carrier_says, "Delivered, Front Door");
        let kinds: Vec<_> = r.events.iter().map(|e| e.status).collect();
        assert_eq!(kinds, vec![ShipStatus::Delivered, ShipStatus::OutForDelivery, ShipStatus::InTransit, ShipStatus::LabelCreated]);
        assert_eq!(r.events[0].at, crate::time::parse_iso("2026-11-13T20:12:00Z").unwrap().ms);
        assert_eq!(r.events[0].location.as_deref(), Some("Austin, TX, US"));

        let reqs = k.http.requests();
        assert_eq!(reqs[0].url, TOKEN_URL);
        assert_eq!(reqs[0].header_value("Authorization"), Some(format!("Basic {}", base64(format!("{ID}:{SECRET}").as_bytes())).as_str()));
        assert_eq!(String::from_utf8(reqs[0].body.clone().unwrap()).unwrap(), "grant_type=client_credentials");
        assert_eq!(reqs[1].url, "https://onlinetools.ups.com/api/track/v1/details/1Z5R89390357567127?locale=en_US&returnSignature=false&returnMilestones=false&returnPOD=false");
        assert_eq!(reqs[1].header_value("Authorization"), Some("Bearer ups-TOKEN-cc33"));
        assert_eq!(reqs[1].header_value("transactionSrc"), Some("shop-hub"));
        let trans = reqs[1].header_value("transId").unwrap();
        assert!(trans.len() <= 32 && trans.starts_with("shophub"), "{trans}");
        assert_requests_stay_on(&k.http, HOST, &[ID, SECRET, "ups-TOKEN-cc33"]);
    }

    #[test]
    fn in_transit_and_exception() {
        let k = kit();
        k.http.push(200, TOKEN).push(200, IN_TRANSIT).push(200, EXCEPTION);
        let c = client(&k);
        let r = c.track(&Carrier::Ups, "1Z879E930346834440").unwrap();
        assert_eq!((r.status, r.eta.as_deref(), r.carrier_says.as_str()), (ShipStatus::InTransit, Some("2026-11-20"), "On the Way"));
        let r = c.track(&Carrier::Ups, "1Z8V92A70367203024").unwrap();
        assert_eq!((r.status, r.eta.as_deref(), r.delivered_on.as_deref()), (ShipStatus::Exception, Some("2026-11-18"), None));
        // The token was fetched once; transaction ids differ per request.
        let reqs = k.http.requests();
        assert_eq!(reqs.len(), 3);
        assert_ne!(reqs[1].header_value("transId"), reqs[2].header_value("transId"));
    }

    #[test]
    fn odd_words_are_cleaned_and_every_event_has_some() {
        let (city, words) = (long('C', 250), long('w', 500));
        let answer = format!(
            r#"{{"trackResponse":{{"shipment":[{{"package":[{{
            "currentStatus":{{"description":"Delivered\r\n{words}","type":"D"}},
            "deliveryInformation":{{"location":"Front\nDoor"}},
            "activity":[
                {{"location":{{"address":{{"city":"Austin Downtown","stateProvince":"TX"}}}},"status":{{"type":"D","description":"DELIVERED\u0085here"}},"date":"20261113","time":"141200"}},
                {{"status":{{"type":"I"}},"date":"20261112","time":"030500"}},
                {{"status":{{"type":"M","description":"\u0007"}},"date":"20261111","time":"030500"}},
                {{"location":{{"address":{{"city":"{city}"}}}},"status":{{"type":"I","description":"{words}"}},"date":"20261110","time":"121500"}}
            ]}}]}}]}}}}"#
        );
        let k = kit();
        k.http.push(200, TOKEN).push(200, &answer);
        let r = client(&k).track(&Carrier::Ups, "1Z5R89390357567127").unwrap();
        assert_storable(&r);
        assert_eq!(r.events.len(), 4);
        assert_eq!((r.events[0].description.as_str(), r.events[0].location.as_deref()), ("DELIVERED here", Some("Austin Downtown, TX")));
        assert_eq!(r.events[1].description, "In transit", "no words: the status label");
        assert_eq!(r.events[2].description, "Label created");
        assert_eq!(r.events[3].description.chars().count(), 300);
        assert_eq!(r.status, ShipStatus::Delivered);
        assert!(r.carrier_says.starts_with("Delivered www"), "{}", r.carrier_says);
    }

    #[test]
    fn not_found_both_ways() {
        let k = kit();
        k.http.push(200, TOKEN).push(200, NOT_FOUND_200).push(404, NOT_FOUND_404);
        let c = client(&k);
        assert_eq!(c.track(&Carrier::Ups, "1Z410E7W0392751591").unwrap_err(), TrackError::NotFound { service: Service::Ups });
        assert_eq!(c.track(&Carrier::Ups, "1Z410E7W0392751591").unwrap_err(), TrackError::NotFound { service: Service::Ups });
    }

    #[test]
    fn errors_map_and_never_leak() {
        let k = kit();
        let basic = base64(format!("{ID}:{SECRET}").as_bytes());
        let echo = format!(r#"{{"response":{{"errors":[{{"code":"10001","message":"bad {basic} / {ID} / ups-TOKEN-cc33"}}]}}}}"#);
        k.http
            .push(401, r#"{"response":{"errors":[{"code":"10401","message":"ClientId is Invalid"}]}}"#)
            .push(200, TOKEN)
            .push_with_headers(429, &[("Retry-After", "1800")], r#"{"response":{"errors":[{"code":"10429","message":"Too Many Requests"}]}}"#)
            .push(400, &echo)
            .push(401, r#"{"response":{"errors":[{"code":"250002","message":"Invalid Authentication Information."}]}}"#)
            .push(200, TOKEN)
            .push(401, r#"{"response":{"errors":[{"code":"250002","message":"Invalid Authentication Information."}]}}"#)
            .push(200, TOKEN)
            .push(200, "{}");
        let c = client(&k);
        let errs: Vec<TrackError> = (0..5).map(|_| c.track(&Carrier::Ups, "1Z5R89390357567127").unwrap_err()).collect();
        assert_eq!(errs[0], TrackError::Auth { service: Service::Ups });
        assert_eq!(errs[1], TrackError::RateLimited { service: Service::Ups, retry_after_secs: Some(1800) });
        assert!(matches!(&errs[2], TrackError::Http { status: 400, detail, .. } if detail.contains("10001")), "{:?}", errs[2]);
        assert_eq!(errs[3], TrackError::Auth { service: Service::Ups });
        assert!(matches!(&errs[4], TrackError::BadResponse { .. }), "{:?}", errs[4]);
        for e in &errs {
            assert_no_leak(e, &[ID, SECRET, &basic, "ups-TOKEN-cc33"]);
        }
        assert_eq!(k.http.unanswered(), 0);
    }

    #[test]
    fn mail_innovations_numbers_are_sent_as_is() {
        let k = kit();
        k.http.push(200, TOKEN).push(200, IN_TRANSIT);
        client(&k).track(&Carrier::Ups, "MI012352ZS16187761").unwrap();
        assert!(k.http.requests()[1].url.contains("/details/MI012352ZS16187761?"));
    }
}
