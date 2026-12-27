//! Search and item links for the browser. Built as text; tok-dupe never fetches these sites.

use url::form_urlencoded::byte_serialize;

fn enc(q: &str) -> String {
    byte_serialize(q.trim().as_bytes()).collect()
}

/// AliExpress search results for `q`.
pub fn aliexpress(q: &str) -> String {
    format!("https://www.aliexpress.com/wholesale?SearchText={}", enc(q))
}

/// Temu search results for `q`.
pub fn temu(q: &str) -> String {
    format!("https://www.temu.com/search_result.html?search_key={}", enc(q))
}

/// One AliExpress item page.
pub fn aliexpress_item(id: &str) -> String {
    format!("https://www.aliexpress.com/item/{id}.html")
}

#[cfg(test)]
mod tests {
    #[test]
    fn queries_are_encoded() {
        assert_eq!(super::aliexpress("mini blender 380ml"), "https://www.aliexpress.com/wholesale?SearchText=mini+blender+380ml");
        assert_eq!(super::temu("3 in 1 & co"), "https://www.temu.com/search_result.html?search_key=3+in+1+%26+co");
    }
}
