//! Inbox ledger: deadlines pulled from email, kept in one local file, told by a Windows toast.
//! The program never reads mail itself. Rows come in through `deadlines ingest` from the daily Gmail scan (see docs/SCAN.md).
pub mod cli;
pub mod holidays;
pub mod ingest;
pub mod model;
pub mod policy;
pub mod report;
pub mod store;
pub mod toast;

/// `INBOX_LEDGER_TODAY` (for tests and "what if"), else the local date.
pub fn today() -> Result<chrono::NaiveDate, String> {
    match std::env::var("INBOX_LEDGER_TODAY") {
        Ok(s) if !s.trim().is_empty() => ingest::parse_date(&s),
        _ => Ok(chrono::Local::now().date_naive()),
    }
}
