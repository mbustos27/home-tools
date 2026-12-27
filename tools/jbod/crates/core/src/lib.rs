//! Pure rules for the JBOD suite. Nothing in this crate reads the machine: no files, no processes, no environment, no Windows APIs.
//! Everything it knows arrives as plain data and everything it decides leaves as plain data, so every rule can be tested with a fixture.
//! `tests/boundary.rs` fails the build if that ever stops being true.

pub mod attention;
pub mod capacity;
pub mod clock;
pub mod crew;
pub mod doctor;
pub mod drops;
pub mod explain;
pub mod lenient;
pub mod messages;
pub mod model;
pub mod notify;
pub mod schedule;
pub mod steps;
pub mod summary;
pub mod toast;
pub mod types;
pub mod watch;

pub use types::*;
