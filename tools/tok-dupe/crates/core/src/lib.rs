//! tok-dupe's core: reads clues from links, share text, captions and on-screen text, and
//! builds AliExpress and Temu searches. No network code lives here.

pub mod craft;
pub mod links;
pub mod offers;
pub mod report;
pub mod search;
pub mod words;

pub use craft::{craft, Craft, Input, Rung, Source};
pub use words::Extra;

/// Sent as the User-Agent on the one request tok-dupe makes (TikTok's oEmbed endpoint).
pub const USER_AGENT: &str = concat!("tok-dupe/", env!("CARGO_PKG_VERSION"));

#[cfg(test)]
mod no_network {
    /// The core stays offline: a network crate added to its manifest fails this test.
    #[test]
    fn core_manifest_has_no_network_crates() {
        let manifest = include_str!("../Cargo.toml");
        for banned in ["ureq", "reqwest", "hyper", "tiny_http", "curl", "isahc", "attohttpc", "native-tls", "rustls"] {
            assert!(!manifest.contains(banned), "tok_core must not depend on {banned}");
        }
    }
}
