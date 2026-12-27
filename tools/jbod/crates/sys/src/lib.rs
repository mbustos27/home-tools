//! Everything that touches the machine. The core decides; this crate reads and writes. Every read returns a typed value or a typed failure: "could not read" is never turned into
//! "nothing found". Test hooks (environment variables that point a source at a fixture file) keep the Python suite's names so one set of fixtures drives both.
pub mod localtime;
pub mod native;
pub mod proc;
pub mod sources;
pub mod store;
pub mod toast;

/// Environment variables that replace a real source with a file (tests) or move the state folder.
pub mod hooks {
    pub const HOME: &str = "JBOD_HOME";
    pub const INVENTORY: &str = "JBOD_INVENTORY";
    pub const LIVE_FILE: &str = "JBOD_LIVE_FILE";
    pub const EVENTS_FILE: &str = "JBOD_EVENTS_FILE";
    pub const GUARD_FILE: &str = "JBOD_GUARD_FILE";
    pub const GUARD: &str = "JBOD_GUARD";
    /// A fixed "now" for tests and for comparing against the Python suite: "YYYY-MM-DD HH:MM[:SS]" in local time.
    pub const NOW: &str = "JBOD_NOW";
    /// A file holding the answer of `schtasks /query ... /fo LIST /v` (tests); a missing file reads as "not scheduled".
    pub const SCHTASKS_FILE: &str = "JBOD_SCHTASKS_FILE";
    /// The path of smartctl (tests); empty or a missing file reads as "not installed".
    pub const SMARTCTL: &str = "JBOD_SMARTCTL";
    /// A file of events (`Chan`, `Rid`, `Provider`, `Id`, `Time` local, optional `Epoch`, `Data`) that the drop capture reads instead of the Windows logs (tests).
    pub const DROPS_FILE: &str = "JBOD_DROPS_FILE";
    /// The start of the log as the capture reports it ("YYYY-MM-DD HH:MM[:SS]", on the same scale as `JBOD_NOW`); default: the oldest event in `JBOD_DROPS_FILE`.
    pub const LOG_OLDEST: &str = "JBOD_LOG_OLDEST";
    /// A channel name the capture reports as unreadable (tests).
    pub const DROPS_BLIND: &str = "JBOD_DROPS_BLIND";
    /// The path `doctor` reports as the running program (tests: a debug build under `target` would read as one).
    pub const PROGRAM: &str = "JBOD_PROGRAM";
}
