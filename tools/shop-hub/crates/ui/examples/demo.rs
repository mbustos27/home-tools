//! Serves the window over invented data, so the page can be tried before the real backend exists.
//!
//! ```text
//! cargo run -p shop_ui --features demo --example demo -- 8790 [--open]
//! ```
//!
//! Nothing is read from or written to the database, and nothing goes to the network: "Check now",
//! "Find" and "Add" change only the invented data held in memory until the demo stops.

use std::sync::Arc;

fn main() {
    let mut port = 8790;
    let mut open = false;
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "--open" => open = true,
            p => match p.parse::<u16>() {
                Ok(n) if n >= 1024 => port = n,
                _ => {
                    eprintln!("demo: unknown argument {p:?}. Use: demo [PORT 1024-65535] [--open]");
                    std::process::exit(2);
                }
            },
        }
    }
    println!("shop-hub window demo: invented data, nothing stored.");
    if let Err(e) = shop_ui::serve(port, Arc::new(shop_ui::fake::FakeBackend::new()), open) {
        eprintln!("demo: {e}");
        std::process::exit(1);
    }
}
