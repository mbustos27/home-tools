//! OAuth client-credentials tokens (FedEx, UPS): fetched once, kept until shortly before they
//! expire, dropped and fetched again once if the API refuses them.

use std::sync::Mutex;

use crate::http::{lock, Request, Response, HOUSE_GAP_MS};
use crate::{clean, json, status_error, text, Deps, Secret, Service, TrackError};

/// Renew this long before the stated expiry.
const MARGIN_MS: i64 = 60_000;

#[derive(Default)]
pub(crate) struct TokenCache {
    token: Mutex<Option<(Secret, i64)>>,
}

impl TokenCache {
    pub(crate) fn current(&self, now_ms: i64) -> Option<Secret> {
        lock(&self.token).as_ref().filter(|(_, until)| now_ms < *until).map(|(t, _)| t.clone())
    }

    pub(crate) fn store(&self, token: Secret, until_ms: i64) {
        *lock(&self.token) = Some((token, until_ms));
    }

    pub(crate) fn clear(&self) {
        *lock(&self.token) = None;
    }

    /// The token value, for scrubbing error details.
    pub(crate) fn value(&self) -> Option<String> {
        lock(&self.token).as_ref().map(|(t, _)| t.expose().to_string())
    }
}

/// The longest a token is kept, whatever the answer says (FedEx's last an hour, UPS's four).
const MAX_LIFETIME_SECS: i64 = 86_400;

/// A token answer: `access_token` and `expires_in` (seconds, a number for FedEx, a string for UPS),
/// held to 0 ..= [`MAX_LIFETIME_SECS`]. Out-of-range numbers saturate rather than fail.
pub(crate) fn parse_token(resp: &Response) -> Option<(Secret, i64)> {
    let v = json(&resp.body).ok()?;
    let token = Secret::new(text(&v, "/access_token")?)?;
    // `f64 as i64` saturates (NaN gives 0), so no value can overflow.
    let from_float = |f: f64| f as i64;
    let secs = match v.get("expires_in") {
        Some(serde_json::Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(from_float))?,
        Some(serde_json::Value::String(s)) => s.trim().parse::<i64>().ok().or_else(|| s.trim().parse::<f64>().ok().map(from_float))?,
        _ => 3_600,
    };
    Some((token, secs.clamp(0, MAX_LIFETIME_SECS)))
}

/// The cached token, or a new one from `request`.
pub(crate) fn token(cache: &TokenCache, deps: &Deps, host: &str, service: Service, request: impl FnOnce() -> Request, secrets: &[&str]) -> Result<Secret, TrackError> {
    let now = deps.clock.now_ms();
    if let Some(t) = cache.current(now) {
        return Ok(t);
    }
    let resp = deps.send(&request(), host, HOUSE_GAP_MS, service, secrets)?;
    if resp.status != 200 {
        return Err(match resp.status {
            400 | 401 | 403 => TrackError::Auth { service },
            _ => status_error(service, &resp, String::new()),
        });
    }
    let (tok, secs) = parse_token(&resp).ok_or_else(|| TrackError::BadResponse { service, detail: clean("the token answer had no access_token", secrets) })?;
    let kept_ms = secs.saturating_mul(1000).saturating_sub(MARGIN_MS).max(0);
    cache.store(tok.clone(), deps.clock.now_ms().saturating_add(kept_ms));
    Ok(tok)
}

/// Standard base64 with padding (for UPS's Basic authorization header).
pub(crate) fn base64(input: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(A[(n >> 18) as usize & 63] as char);
        out.push(A[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { A[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { A[n as usize & 63] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_vectors() {
        for (plain, coded) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")] {
            assert_eq!(base64(plain.as_bytes()), coded);
        }
    }

    #[test]
    fn token_answers_with_number_or_string_expiry() {
        let r = |body: &str| Response { status: 200, headers: vec![], body: body.as_bytes().to_vec() };
        let (t, s) = parse_token(&r(r#"{"access_token":"tok-1","token_type":"bearer","expires_in":3599,"scope":"CXS"}"#)).unwrap();
        assert_eq!((t.expose(), s), ("tok-1", 3599));
        let (_, s) = parse_token(&r(r#"{"token_type":"Bearer","access_token":"tok-2","expires_in":"14399","status":"approved"}"#)).unwrap();
        assert_eq!(s, 14399);
        assert!(parse_token(&r(r#"{"expires_in":10}"#)).is_none());
        assert!(parse_token(&r("<html>")).is_none());
    }

    #[test]
    fn huge_or_odd_expiry_never_overflows() {
        use crate::testkit::{kit, T0};
        const DAY_MS: i64 = 86_400_000;
        for (answer, kept_ms) in [
            (r#"{"access_token":"t","expires_in":9223372036854775807}"#, DAY_MS - MARGIN_MS),
            (r#"{"access_token":"t","expires_in":18446744073709551615}"#, DAY_MS - MARGIN_MS),
            (r#"{"access_token":"t","expires_in":"99999999999999999999"}"#, DAY_MS - MARGIN_MS),
            (r#"{"access_token":"t","expires_in":1e300}"#, DAY_MS - MARGIN_MS),
            (r#"{"access_token":"t","expires_in":3599.9}"#, 3_599_000 - MARGIN_MS),
            (r#"{"access_token":"t","expires_in":-9223372036854775808}"#, 0),
            (r#"{"access_token":"t","expires_in":"30"}"#, 0),
        ] {
            let k = kit();
            k.http.push(200, answer);
            let cache = TokenCache::default();
            let request = || Request::post("https://auth.example.com/token", "application/x-www-form-urlencoded", "grant_type=client_credentials");
            let tok = token(&cache, &k.deps, "auth.example.com", Service::Ups, request, &[]).unwrap_or_else(|e| panic!("{answer}: {e:?}"));
            assert_eq!(tok.expose(), "t");
            let until = lock(&cache.token).as_ref().map(|(_, u)| *u);
            assert_eq!(until, Some(T0 + kept_ms), "{answer}");
        }
    }

    #[test]
    fn cache_expires() {
        let c = TokenCache::default();
        c.store(Secret::new("t").unwrap(), 1_000);
        assert!(c.current(999).is_some());
        assert!(c.current(1_000).is_none());
        c.clear();
        assert!(c.value().is_none());
    }
}
