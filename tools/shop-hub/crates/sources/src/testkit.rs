//! A fake web for tests: canned answers per URL, every request recorded. Nothing here touches
//! the network.

use crate::http::Web;
use gift_check_fetch::{Response, Transport};
use std::cell::RefCell;

#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    pub method: &'static str,
    pub url: String,
    pub body: Option<String>,
}

/// Answers each "METHOD url" from its own queue; the last answer repeats. Unknown URLs get 404.
#[derive(Default)]
pub struct FakeWeb {
    routes: RefCell<Vec<(String, Vec<Response>)>>,
    pub seen: RefCell<Vec<Seen>>,
}

pub fn resp(status: u16, headers: &[(&str, &str)], body: &str) -> Response {
    Response { status, headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), body: body.to_string() }
}

pub fn ok(body: &str) -> Response {
    resp(200, &[], body)
}

pub const ROBOTS_DEFAULT: &str = "User-agent: *\nDisallow: /cart\nDisallow: /checkout\nDisallow: /account\n";

impl FakeWeb {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(self, url: &str, answers: Vec<Response>) -> Self {
        self.routes.borrow_mut().push((format!("GET {url}"), answers));
        self
    }

    pub fn post(self, url: &str, answers: Vec<Response>) -> Self {
        self.routes.borrow_mut().push((format!("POST {url}"), answers));
        self
    }

    /// The usual robots.txt for `origin` ("https://shop.test").
    pub fn robots(self, origin: &str) -> Self {
        self.get(&format!("{origin}/robots.txt"), vec![ok(ROBOTS_DEFAULT)])
    }

    pub fn urls(&self) -> Vec<String> {
        self.seen.borrow().iter().map(|s| format!("{} {}", s.method, s.url)).collect()
    }

    fn answer(&self, key: String) -> Response {
        let mut routes = self.routes.borrow_mut();
        match routes.iter_mut().find(|(k, _)| *k == key) {
            Some((_, q)) if q.len() > 1 => q.remove(0),
            Some((_, q)) => q[0].clone(),
            None => resp(404, &[], "not found"),
        }
    }
}

impl Transport for FakeWeb {
    fn get(&self, url: &str) -> Result<Response, String> {
        self.seen.borrow_mut().push(Seen { method: "GET", url: url.to_string(), body: None });
        Ok(self.answer(format!("GET {url}")))
    }
}

impl Web for FakeWeb {
    fn post_json(&self, url: &str, body: &str) -> Result<Response, String> {
        self.seen.borrow_mut().push(Seen { method: "POST", url: url.to_string(), body: Some(body.to_string()) });
        Ok(self.answer(format!("POST {url}")))
    }
}
