//! Why a read stopped, in words the user can act on. Every message says what happened and what
//! the user can do instead; none of them suggests a way around a store's "no".

use crate::money::show;
use shop_core::model::Cents;

/// Why a product read (or a catalog or eBay search) stopped.
#[derive(Debug, Clone, PartialEq)]
pub enum Stop {
    /// A bot check, CAPTCHA, challenge page or Shopify's 430. Never retried around.
    Challenge { url: String, why: String },
    /// A product read was refused outright (401, 403 or 451 without a bot check). Never asked
    /// again around it: the site is left alone for a day.
    Refused { url: String, status: u16 },
    /// An earlier read met a bot check or a refusal on this site (`host` is the site key); it is
    /// left alone until `until_ms`.
    CoolingDown { host: String, until_ms: u64, why: String },
    /// 429 Too Many Requests that could not be waited out (a second one, or too long a wait).
    RateLimited { url: String, why: String },
    /// The host asked (Retry-After) not to be asked again before `until_ms`.
    WaitAsked { host: String, until_ms: u64 },
    /// robots.txt does not allow this path for shop-hub.
    Disallowed { url: String },
    /// robots.txt could not be read (5xx, network, bad redirect): everything counts as disallowed.
    RobotsUnreachable { url: String, why: String },
    /// robots.txt asks for more than 60 s between requests.
    CrawlDelay { url: String, secs: f64 },
    /// The site's next free time slot is more than 60 s away: it asks for long spacing
    /// (`gap_ms`) and another shop-hub process (the window, a `shop check` run) holds the slots
    /// before it. Nothing was sent. Not the store saying no, so no `CheckStopped` alert: the
    /// next check reads it.
    SiteBusy { host: String, gap_ms: u64 },
    /// Any other unhelpful status (404, 403 without a challenge, 5xx, ...).
    Status { url: String, status: u16 },
    /// A redirect shop-hub will not follow (another site, https to http, too many hops).
    Redirect { url: String, location: String, why: String },
    Network { url: String, err: String },
    /// Amazon is never fetched.
    Amazon { url: String },
    /// eBay pages are not fetched; listings come from the eBay Browse API.
    EbayPage { url: String },
    BadUrl { url: String, why: String },
    /// The page has no schema.org Product data and no product price tags.
    NoProductData { url: String },
    /// Several different prices and nothing to choose between them: shop-hub won't guess.
    Ambiguous { url: String, candidates: Vec<String> },
    /// The variant asked for is not on the page.
    VariantNotFound { url: String, wanted: String, options: Vec<String> },
    /// The variant name fits several options.
    VariantUnclear { url: String, wanted: String, matches: Vec<String> },
    /// An API answered with something that isn't what it documents.
    BadData { url: String, why: String },
    /// Something the user has to set up first (UCP agent profile, eBay keys).
    NotConfigured { what: String, how: String },
    /// An API said no (JSON-RPC error, eBay error). The message never holds keys.
    Api { what: String, message: String },
    /// The host-state store (the database, later) failed.
    Storage(String),
}

impl Stop {
    /// True when a store (or its robots.txt) said no or slow down: the CLI records a
    /// `CheckStopped` alert for these.
    pub fn is_check_stopped(&self) -> bool {
        matches!(
            self,
            Stop::Challenge { .. }
                | Stop::Refused { .. }
                | Stop::CoolingDown { .. }
                | Stop::RateLimited { .. }
                | Stop::WaitAsked { .. }
                | Stop::Disallowed { .. }
                | Stop::RobotsUnreachable { .. }
                | Stop::CrawlDelay { .. }
        )
    }

    /// The page the user can open in their own browser instead, when there is one.
    pub fn open_instead(&self) -> Option<&str> {
        match self {
            Stop::Challenge { url, .. }
            | Stop::Refused { url, .. }
            | Stop::RateLimited { url, .. }
            | Stop::Disallowed { url }
            | Stop::RobotsUnreachable { url, .. }
            | Stop::CrawlDelay { url, .. }
            | Stop::Amazon { url }
            | Stop::EbayPage { url }
            | Stop::NoProductData { url }
            | Stop::Ambiguous { url, .. }
            | Stop::VariantNotFound { url, .. }
            | Stop::VariantUnclear { url, .. } => Some(url),
            _ => None,
        }
    }
}

pub(crate) fn when(ms: u64) -> String {
    let s = gift_check_core::time::format_utc((ms / 1000) as i64);
    format!("{} UTC", s.replace('T', " ").trim_end_matches('Z'))
}

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Stop::Challenge { url, why } => write!(
                f,
                "This store showed a bot check ({why}). shop-hub stops here and never tries to get around it. \
                 Open {url} in your own browser, and add the price by hand if you want it tracked."
            ),
            Stop::Refused { url, status: 401 } => write!(
                f,
                "{url} asks for a sign-in (401 Unauthorized), and shop-hub never signs in to a store. It leaves the site alone for a day; \
                 open the page in your own browser and add the price by hand."
            ),
            Stop::Refused { url, status: 451 } => write!(
                f,
                "{url} isn't available to shop-hub (451 Unavailable For Legal Reasons). It leaves the site alone for a day; \
                 open the page in your own browser."
            ),
            Stop::Refused { url, status } => write!(
                f,
                "{url} refused shop-hub ({}). shop-hub doesn't ask again around a refusal and leaves the site alone for a day; \
                 open it in your own browser and add the price by hand.",
                crate::polite::refusal_words(*status)
            ),
            Stop::CoolingDown { host, until_ms, why } => write!(
                f,
                "{host} stopped shop-hub earlier ({why}), so shop-hub leaves it alone until {}. \
                 Open the page in your own browser meanwhile.",
                when(*until_ms)
            ),
            Stop::RateLimited { url, why } => write!(
                f,
                "The store asked shop-hub to slow down ({why}). Stopped without retrying; the next scheduled check will try again. \
                 Open {url} in your own browser if you need the price now."
            ),
            Stop::WaitAsked { host, until_ms } => write!(
                f,
                "{host} asked shop-hub not to come back before {}. Nothing was requested; it will be checked after that.",
                when(*until_ms)
            ),
            Stop::Disallowed { url } => write!(
                f,
                "The store's robots.txt asks tools like shop-hub not to read {url}, so it wasn't read. \
                 Open it in your own browser and add the price by hand."
            ),
            Stop::RobotsUnreachable { url, why } => write!(
                f,
                "The store's robots.txt ({url}) couldn't be read ({why}). Without it every page counts as off-limits, \
                 so nothing else was requested. The next check will try again."
            ),
            Stop::CrawlDelay { url, secs } => write!(
                f,
                "{url} asks for {secs} s between requests, more than the 60 s shop-hub is willing to wait. \
                 Nothing was read; open the page in your own browser instead."
            ),
            Stop::SiteBusy { host, gap_ms } => write!(
                f,
                "{host} asks for {} s between requests and another shop-hub process (the window or a shop check run) is reading it now, \
                 so this read would have to wait more than 60 s for its turn. Nothing was requested; the next check will read it.",
                *gap_ms as f64 / 1000.0
            ),
            Stop::Status { url, status: 404 } => write!(
                f,
                "{url} wasn't found (404). The product may have been removed or its link changed; open the store and re-add the new link."
            ),
            Stop::Status { url, status: 403 } => write!(
                f,
                "{url} refused shop-hub (403). shop-hub doesn't try again around a refusal; open it in your own browser."
            ),
            Stop::Status { url, status } if *status >= 500 => {
                write!(f, "{url} had a server problem ({status}). Nothing was retried; the next check will try again.")
            }
            Stop::Status { url, status } => write!(f, "{url} answered {status}, which shop-hub can't use. Open it in your own browser."),
            Stop::Redirect { url, location, why } => write!(
                f,
                "{url} sent shop-hub to {location} ({why}), which it doesn't follow. If that is the product's new home, re-add it with that link."
            ),
            Stop::Network { url, err } => write!(f, "Couldn't reach {url}: {err}. Check the connection; the next check will try again."),
            Stop::Amazon { url } => write!(
                f,
                "shop-hub never reads Amazon pages ({url}). Type the price in yourself, or read it with buy-check's browser extension."
            ),
            Stop::EbayPage { url } => write!(
                f,
                "shop-hub doesn't read eBay pages ({url}). Search eBay through its official API instead (shop offers with eBay keys set)."
            ),
            Stop::BadUrl { url, why } => write!(f, "{url:?} isn't a product link shop-hub can read: {why}."),
            Stop::NoProductData { url } => write!(
                f,
                "{url} doesn't publish its price in a form shop-hub can read (no schema.org Product data or product price tags). \
                 Add the price by hand instead."
            ),
            Stop::Ambiguous { url, candidates } => write!(
                f,
                "{url} shows several different prices and shop-hub won't guess which one you mean: {}. \
                 Add it again naming one option (--variant \"...\").",
                candidates.join("; ")
            ),
            Stop::VariantNotFound { url, wanted, options } if options.is_empty() => {
                write!(f, "{url} has no option called {wanted:?}. Check the name on the page and add it again.")
            }
            Stop::VariantNotFound { url, wanted, options } => write!(
                f,
                "{url} has no option called {wanted:?}. The options are: {}. Add it again with one of those names.",
                options.join(", ")
            ),
            Stop::VariantUnclear { url, wanted, matches } => write!(
                f,
                "On {url}, {wanted:?} fits several options: {}. Add it again with the full option name.",
                matches.join(", ")
            ),
            Stop::BadData { url, why } => write!(f, "{url} answered with data shop-hub couldn't read ({why}). Nothing was saved."),
            Stop::NotConfigured { what, how } => write!(f, "{what} isn't set up yet. {how}"),
            Stop::Api { what, message } => write!(f, "{what} said: {message}"),
            Stop::Storage(e) => write!(f, "shop-hub couldn't save what it needs to stay polite ({e}), so it stopped before asking the store."),
        }
    }
}

impl std::error::Error for Stop {}

/// One line describing a price candidate, for `Stop::Ambiguous`.
pub(crate) fn candidate_line(label: &str, cents: Option<Cents>, range: Option<(Cents, Cents)>, currency: &str, in_stock: Option<bool>) -> String {
    let price = match (cents, range) {
        (_, Some((lo, hi))) if lo != hi => format!("{} to {} {currency}", show(lo), show(hi)),
        (Some(c), _) => format!("{} {currency}", show(c)),
        (None, Some((lo, _))) => format!("{} {currency}", show(lo)),
        (None, None) => "no price".into(),
    };
    let stock = match in_stock {
        Some(true) => ", in stock",
        Some(false) => ", out of stock",
        None => "",
    };
    format!("{label}: {price}{stock}")
}
