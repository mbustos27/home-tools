//! Appointments. When a visit is (date, time, length) is stored plain so lists sort without the key; what, where and notes are sealed.
//! Many health plans offer no appointments API, so visits are entered by hand and leave as an .ics file that Windows Calendar, Outlook or Google
//! Calendar can open.
pub mod ics;
pub mod parse;
pub mod paste;

use jiff::civil::DateTime;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::Path;

const SCHEMA: i64 = 1;
const CHECK: &[u8] = b"hs-appts key check";

/// Seals and opens the sealed columns. On Windows this is the same data key hs-meds uses (one recovery code for both).
pub trait Sealer {
    fn seal(&self, plain: &[u8], aad: &str) -> Result<Vec<u8>, String>;
    fn open(&self, sealed: &[u8], aad: &str) -> Result<Vec<u8>, String>;
}

#[derive(Debug, thiserror::Error)]
pub enum ApptError {
    #[error("The appointments file could not be used: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("Encryption failed: {0}")]
    Seal(String),
    #[error("The appointments file was locked with a different key. Open it on the PC that made it, or restore hs-meds with its recovery code.")]
    WrongKey,
    #[error("This appointments file was made by a newer version (schema {0}).")]
    Newer(i64),
    #[error("No appointment with number {0}.")]
    NotFound(i64),
}

/// The sealed part of an appointment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Details {
    pub what: String,
    pub place: String,
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Appt {
    pub id: i64,
    /// Local wall-clock time, as the plan prints it.
    pub start: DateTime,
    pub minutes: u32,
    pub details: Details,
}

pub struct ApptStore<S: Sealer> {
    conn: Connection,
    sealer: S,
}

fn stamp(dt: DateTime) -> String {
    dt.strftime("%Y-%m-%dT%H:%M").to_string()
}

impl<S: Sealer> ApptStore<S> {
    pub fn open(path: &Path, sealer: S) -> Result<Self, ApptError> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        Self::init(Connection::open(path)?, sealer)
    }

    pub fn open_in_memory(sealer: S) -> Result<Self, ApptError> {
        Self::init(Connection::open_in_memory()?, sealer)
    }

    fn init(conn: Connection, sealer: S) -> Result<Self, ApptError> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS appt (id INTEGER PRIMARY KEY, start TEXT NOT NULL, minutes INTEGER NOT NULL, payload BLOB NOT NULL,
                 removed INTEGER NOT NULL DEFAULT 0);
             CREATE INDEX IF NOT EXISTS appt_start ON appt(start);",
        )?;
        let v: Option<i64> = conn.query_row("SELECT value FROM meta WHERE key='schema'", [], |r| r.get(0)).optional()?;
        match v {
            Some(v) if v > SCHEMA => return Err(ApptError::Newer(v)),
            Some(_) => {}
            None => {
                conn.execute("INSERT INTO meta(key, value) VALUES ('schema', ?1)", [SCHEMA])?;
            }
        }
        let check: Option<Vec<u8>> = conn.query_row("SELECT value FROM meta WHERE key='key_check'", [], |r| r.get(0)).optional()?;
        match check {
            None => {
                let sealed = sealer.seal(CHECK, "check").map_err(ApptError::Seal)?;
                conn.execute("INSERT INTO meta(key, value) VALUES ('key_check', ?1)", params![sealed])?;
            }
            Some(c) => {
                if sealer.open(&c, "check").ok().as_deref() != Some(CHECK) {
                    return Err(ApptError::WrongKey);
                }
            }
        }
        Ok(ApptStore { conn, sealer })
    }

    pub fn add(&self, start: DateTime, minutes: u32, details: &Details) -> Result<i64, ApptError> {
        let payload = self.sealer.seal(&serde_json::to_vec(details).expect("details serialize"), "appt").map_err(ApptError::Seal)?;
        self.conn.execute("INSERT INTO appt(start, minutes, payload) VALUES (?1, ?2, ?3)", params![stamp(start), minutes, payload])?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Replaces a visit's time, length and details.
    pub fn update(&self, id: i64, start: DateTime, minutes: u32, details: &Details) -> Result<(), ApptError> {
        let payload = self.sealer.seal(&serde_json::to_vec(details).expect("details serialize"), "appt").map_err(ApptError::Seal)?;
        let n = self.conn.execute("UPDATE appt SET start=?2, minutes=?3, payload=?4 WHERE id=?1 AND removed=0", params![id, stamp(start), minutes, payload])?;
        if n == 0 { Err(ApptError::NotFound(id)) } else { Ok(()) }
    }

    /// Marks an appointment removed. Returns what was removed, for the confirmation line.
    pub fn remove(&self, id: i64) -> Result<Appt, ApptError> {
        let a = self.get(id)?.ok_or(ApptError::NotFound(id))?;
        self.conn.execute("UPDATE appt SET removed=1 WHERE id=?1", [id])?;
        Ok(a)
    }

    pub fn get(&self, id: i64) -> Result<Option<Appt>, ApptError> {
        Ok(self.query("WHERE id=?1 AND removed=0", params![id])?.into_iter().next())
    }

    /// Visits that have not ended yet, soonest first.
    pub fn upcoming(&self, now: DateTime) -> Result<Vec<Appt>, ApptError> {
        Ok(self.all()?.into_iter().filter(|a| end(a) > now).collect())
    }

    /// Every visit, oldest first.
    pub fn all(&self) -> Result<Vec<Appt>, ApptError> {
        self.query("WHERE removed=0", [])
    }

    fn query(&self, filter: &str, p: impl rusqlite::Params) -> Result<Vec<Appt>, ApptError> {
        let mut st = self.conn.prepare(&format!("SELECT id, start, minutes, payload FROM appt {filter} ORDER BY start, id"))?;
        let rows = st.query_map(p, |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, u32>(2)?, r.get::<_, Vec<u8>>(3)?)))?;
        let mut out = Vec::new();
        for row in rows {
            let (id, start, minutes, payload) = row?;
            let start: DateTime = start.parse().map_err(|e| ApptError::Seal(format!("stored time {start}: {e}")))?;
            let plain = self.sealer.open(&payload, "appt").map_err(ApptError::Seal)?;
            let details = serde_json::from_slice(&plain).map_err(|e| ApptError::Seal(e.to_string()))?;
            out.push(Appt { id, start, minutes, details });
        }
        Ok(out)
    }
}

pub fn end(a: &Appt) -> DateTime {
    a.start.checked_add(jiff::SignedDuration::from_mins(a.minutes as i64)).unwrap_or(a.start)
}

/// `Sun Dec 20, 3:30 PM`.
pub fn fmt_when(dt: DateTime) -> String {
    format!("{}, {}", dt.strftime("%a %b %-d"), parse::fmt_time(dt.time()))
}

#[cfg(test)]
mod tests;
