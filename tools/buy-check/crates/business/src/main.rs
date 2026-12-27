use buy_check_core::{cli, Edition};

const EDITION: Edition = Edition::Business;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // eBay and detection live in their own crates so the core stays free of
    // network and process code.
    let code = match args.first().map(String::as_str) {
        Some("ebay") => buy_check_ebay::cli::main(EDITION, &args[1..]),
        Some("ui") => buy_check_ui::main(EDITION, &args[1..]),
        Some("autostart") => match buy_check_ui::autostart::cli(&args[1..]) {
            Ok(text) => {
                println!("{}", text.trim_end());
                0
            }
            Err(e) => {
                eprintln!("{} autostart: {e}", EDITION.program());
                2
            }
        },
        Some("detect") => match buy_check_detect::cli(EDITION, &args[1..]) {
            Ok(text) => {
                print!("{text}");
                0
            }
            Err(e) => {
                eprintln!("{} detect: {e}", EDITION.program());
                2
            }
        },
        _ => cli::main(EDITION),
    };
    std::process::exit(code);
}
