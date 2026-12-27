//! Drive Flipper: certify a used SSD or HDD so it can be resold with proof.
//!
//! Pure logic (no OS calls, tested with fixtures): `smart`, `grade`, `readpass`, `wipe`, `safety`, `protect`, `cert`, `clock`, and the page rendering and
//! request checks in `ui`. Everything that touches Windows or a disk is in `sys`, and the order of operations is in the program (`main.rs`).
pub mod cert;
pub mod clock;
pub mod grade;
pub mod protect;
pub mod readpass;
pub mod runner;
pub mod safety;
pub mod smart;
pub mod store;
pub mod sys;
pub mod ui;
pub mod wipe;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
