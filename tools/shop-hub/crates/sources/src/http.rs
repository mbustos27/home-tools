//! shop-hub's own HTTPS client: one honest identity (`shop_core::USER_AGENT`), Windows' TLS and
//! certificate store, no automatic redirects, a body cap. It implements gift-check's `Transport`
//! (GET) plus [`Web::post_json`] for the Shopify UCP endpoints, and buy-check's eBay transport so
//! eBay calls carry the same identity.

use gift_check_fetch::{Response, Transport};
use std::time::Duration;

/// The largest body read. A product page or one API answer is far smaller; anything bigger is
/// refused rather than read.
pub const MAX_BODY: u64 = 8 * 1024 * 1024;

/// GET (gift-check's `Transport`) plus a JSON POST, which the UCP JSON-RPC endpoints need.
pub trait Web: Transport {
    /// POST a JSON body. `Err` means no HTTP answer at all; any status is `Ok`.
    fn post_json(&self, url: &str, body: &str) -> Result<Response, String>;
}

/// HTTPS through Windows' own TLS and certificate store. No browser headers, no fingerprint
/// tricks, no proxies, no cookies kept. Redirects are never followed here: the polite fetcher
/// decides, hop by hop, whether a redirect stays on the same site.
pub struct Http {
    agent: ureq::Agent,
}

impl Http {
    pub fn new() -> Http {
        Http::build(true)
    }

    /// Plain http allowed, for tests against a server on 127.0.0.1.
    pub fn for_local_tests() -> Http {
        Http::build(false)
    }

    fn build(https_only: bool) -> Http {
        let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
        let agent = ureq::Agent::config_builder()
            .user_agent(shop_core::USER_AGENT)
            .timeout_global(Some(Duration::from_secs(45)))
            .http_status_as_error(false)
            .max_redirects(0)
            .https_only(https_only)
            .tls_config(tls)
            .build()
            .into();
        Http { agent }
    }
}

impl Default for Http {
    fn default() -> Self {
        Http::new()
    }
}

fn finish(mut resp: ureq::http::Response<ureq::Body>) -> Result<Response, String> {
    let status = resp.status().as_u16();
    let headers = resp.headers().iter().map(|(k, v)| (k.as_str().to_owned(), v.to_str().unwrap_or("").to_owned())).collect();
    let body = resp
        .body_mut()
        .with_config()
        .limit(MAX_BODY)
        .lossy_utf8(true)
        .read_to_string()
        .map_err(|e| format!("couldn't read the answer (bodies over {} MB are refused): {e}", MAX_BODY / 1024 / 1024))?;
    Ok(Response { status, headers, body })
}

impl Transport for Http {
    fn get(&self, url: &str) -> Result<Response, String> {
        let resp = self.agent.get(url).header("Accept", "application/json, text/html;q=0.9, */*;q=0.5").call().map_err(|e| e.to_string())?;
        finish(resp)
    }
}

impl Web for Http {
    fn post_json(&self, url: &str, body: &str) -> Result<Response, String> {
        let resp = self
            .agent
            .post(url)
            .header("Content-Type", "application/json")
            // MCP's streamable HTTP transport may answer as JSON or as an event stream.
            .header("Accept", "application/json, text/event-stream")
            .send(body)
            .map_err(|e| e.to_string())?;
        finish(resp)
    }
}

/// eBay's Browse API through the same client and identity. Headers carry the app token; they are
/// never logged.
impl buy_check_ebay::Transport for Http {
    fn post_form(&self, url: &str, headers: &[(&str, String)], body: &str) -> Result<(u16, String), String> {
        let mut req = self.agent.post(url);
        for (k, v) in headers {
            req = req.header(*k, v.as_str());
        }
        let r = finish(req.send(body).map_err(|e| format!("network error: {e}"))?)?;
        Ok((r.status, r.body))
    }

    fn get(&self, url: &str, headers: &[(&str, String)]) -> Result<(u16, String), String> {
        let mut req = self.agent.get(url);
        for (k, v) in headers {
            req = req.header(*k, v.as_str());
        }
        let r = finish(req.call().map_err(|e| format!("network error: {e}"))?)?;
        Ok((r.status, r.body))
    }
}
