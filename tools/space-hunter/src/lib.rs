//! space-hunter: finds what is using space on a drive and prints a reclaim plan.
//! Scanning and planning are read-only toward every scanned drive. `move --yes` and `back --yes` (see `caches`)
//! are the only commands that change one. The only other place it writes is its own home folder
//! (%SPACE_HUNTER_HOME%, else %USERPROFILE%\.space-hunter).

pub mod caches;
pub mod changes;
pub mod config;
pub mod drives;
pub mod filegraph;
pub mod fmt;
pub mod kinds;
pub mod plan;
pub mod report;
pub mod room;
pub mod scan;
pub mod steam;
pub mod ui;
