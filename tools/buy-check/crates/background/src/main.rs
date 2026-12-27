// No console window: this runs at login from the Startup folder.
#![windows_subsystem = "windows"]

use buy_check_core::Edition;
use std::io::Write;

/// Errors go to buy-check.log in the data folder, since there's no window to show them.
fn log(line: &str) {
    if let Ok(base) = buy_check_core::edition::base_dir() {
        let _ = std::fs::create_dir_all(&base);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(base.join("buy-check.log")) {
            let _ = writeln!(f, "{} {line}", buy_check_core::date::today());
        }
    }
}

fn main() {
    // There's no window to show a crash, so it goes to the log.
    std::panic::set_hook(Box::new(|info| log(&format!("crashed: {info}"))));
    // Both editions, each on its own port and thread. While a port is taken (a
    // window you opened yourself, or Windows still starting up) it keeps trying,
    // and takes over once the port is free. Stop in the window ends the program.
    let threads: Vec<_> = [Edition::Personal, Edition::Business]
        .into_iter()
        .map(|edition| {
            std::thread::spawn(move || {
                let mut logged = false;
                loop {
                    match buy_check_ui::serve(edition, || {}) {
                        Ok(()) => std::process::exit(0),
                        Err(e) => {
                            if !logged {
                                log(&format!("{}: {e}; will keep trying", edition.slug()));
                                logged = true;
                            }
                            std::thread::sleep(std::time::Duration::from_secs(3));
                        }
                    }
                }
            })
        })
        .collect();
    for t in threads {
        let _ = t.join();
    }
}
