//! The one SQLite file. Medication details are sealed with the data key; when a dose was logged is plain (a number), so the reminder rules
//! never need the key to read the clock. The key is locked to the Windows account (DPAPI); the recovery code opens it anywhere.
pub mod copies;
pub mod crypto;

use crate::domain::{Event, Kind, Med, MedInfo};
use crypto::{Cipher, CryptoError, KEY_LEN, KeyLock};
use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::Path;

const SCHEMA: i64 = 1;
const CHECK: &[u8] = b"hs-meds key check";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("The data file could not be used: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("{0}")]
    Crypto(#[from] CryptoError),
    #[error("A stored record could not be read: {0}")]
    Corrupt(String),
    #[error("The recovery code does not open this data.")]
    WrongCode,
    #[error("The data file is missing or empty.")]
    Missing,
    #[error("The file could not be written: {0}")]
    File(String),
    #[error("This data file was made by a newer version (schema {0}).")]
    Newer(i64),
}

impl StoreError {
    /// The file itself is broken, so an earlier copy is the way back. False for a busy file or one from a newer version.
    pub fn damaged(&self) -> bool {
        use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
        match self {
            StoreError::Db(e) => matches!(e.sqlite_error_code(), Some(DatabaseCorrupt | NotADatabase)),
            StoreError::Corrupt(_) | StoreError::Missing => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Minutes between repeats of an unanswered reminder.
    pub repeat_minutes: u32,
    /// How many times a reminder repeats after the first (0 = once only).
    pub max_repeats: u32,
    pub snooze_minutes: u32,
    /// The person confirmed the recovery code is saved somewhere.
    pub recovery_saved: bool,
}

impl Settings {
    /// What each number may be, in the window and on the command line.
    pub const REPEAT_MINUTES: std::ops::RangeInclusive<u32> = 1..=120;
    pub const MAX_REPEATS: std::ops::RangeInclusive<u32> = 0..=30;
    pub const SNOOZE_MINUTES: std::ops::RangeInclusive<u32> = 1..=240;
}

impl Default for Settings {
    fn default() -> Self {
        Settings { repeat_minutes: 10, max_repeats: 6, snooze_minutes: 10, recovery_saved: false }
    }
}

pub struct Store {
    conn: Connection,
    cipher: Cipher,
    key: [u8; KEY_LEN],
}

/// A data file whose key this Windows account cannot unlock (new PC, reinstalled Windows): it opens with the recovery code.
pub struct Locked {
    conn: Connection,
}

pub enum Opened {
    /// `new_code` is set only when the file was just created: show it once.
    Ready {
        store: Store,
        new_code: Option<String>,
    },
    Locked(Locked),
}

fn ts(secs: i64) -> Timestamp {
    Timestamp::from_second(secs).unwrap_or(Timestamp::UNIX_EPOCH)
}

fn migrate(conn: &Connection) -> Result<(), StoreError> {
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value BLOB NOT NULL);
         CREATE TABLE IF NOT EXISTS med (id INTEGER PRIMARY KEY, created INTEGER NOT NULL, archived INTEGER, payload BLOB NOT NULL);
         CREATE TABLE IF NOT EXISTS event (seq INTEGER PRIMARY KEY AUTOINCREMENT, med_id INTEGER NOT NULL REFERENCES med(id), kind TEXT NOT NULL,
             at INTEGER NOT NULL, slot INTEGER, recorded INTEGER NOT NULL, voided INTEGER);
         CREATE INDEX IF NOT EXISTS event_med ON event(med_id, at);
         CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    )?;
    let v: Option<i64> = conn.query_row("SELECT value FROM meta WHERE key='schema'", [], |r| r.get(0)).optional()?;
    match v {
        None => {
            conn.execute("INSERT INTO meta(key, value) VALUES ('schema', ?1)", [SCHEMA])?;
        }
        Some(v) if v > SCHEMA => return Err(StoreError::Newer(v)),
        Some(_) => {}
    }
    Ok(())
}

fn blob(conn: &Connection, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
    Ok(conn.query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0)).optional()?)
}

fn put_blob(conn: &Connection, key: &str, v: &[u8]) -> Result<(), StoreError> {
    conn.execute("INSERT INTO meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![key, v])?;
    Ok(())
}

impl Store {
    pub fn open(path: &Path, lock: &dyn KeyLock) -> Result<Opened, StoreError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| StoreError::Corrupt(format!("{}: {e}", dir.display())))?;
        }
        // with copies beside it, a missing file was lost: a new empty one would hide that and replace the copies in a week
        if std::fs::metadata(path).map_or(0, |m| m.len()) == 0 && !copies::list(path).is_empty() {
            return Err(StoreError::Missing);
        }
        Self::open_conn(Connection::open(path)?, lock)
    }

    pub fn open_in_memory(lock: &dyn KeyLock) -> Result<Opened, StoreError> {
        Self::open_conn(Connection::open_in_memory()?, lock)
    }

    fn open_conn(conn: Connection, lock: &dyn KeyLock) -> Result<Opened, StoreError> {
        // the reminder process and the window share this file: wait for the other's write instead of failing
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        migrate(&conn)?;
        match blob(&conn, "key_dpapi")? {
            None => {
                let key: [u8; KEY_LEN] = crypto::random();
                let cipher = Cipher::new(&key)?;
                put_blob(&conn, "key_dpapi", &lock.lock(&key)?)?;
                put_blob(&conn, "key_check", &cipher.seal(CHECK, "check")?)?;
                Ok(Opened::Ready { store: Store { conn, cipher, key }, new_code: Some(crypto::recovery_code(&key)) })
            }
            Some(locked) => {
                let Ok(raw) = lock.unlock(&locked) else { return Ok(Opened::Locked(Locked { conn })) };
                let Ok(key) = <[u8; KEY_LEN]>::try_from(raw.as_slice()) else { return Ok(Opened::Locked(Locked { conn })) };
                match Self::checked(&conn, &key) {
                    Ok(cipher) => Ok(Opened::Ready { store: Store { conn, cipher, key }, new_code: None }),
                    Err(_) => Ok(Opened::Locked(Locked { conn })),
                }
            }
        }
    }

    fn checked(conn: &Connection, key: &[u8; KEY_LEN]) -> Result<Cipher, StoreError> {
        let cipher = Cipher::new(key)?;
        let check = blob(conn, "key_check")?.ok_or_else(|| StoreError::Corrupt("the key check is missing".into()))?;
        match cipher.open(&check, "check") {
            Ok(v) if v == CHECK => Ok(cipher),
            _ => Err(StoreError::WrongCode),
        }
    }

    /// The recovery code for this data (the person can show it again in Settings).
    pub fn recovery_code(&self) -> String {
        crypto::recovery_code(&self.key)
    }

    pub fn settings(&self) -> Settings {
        self.conn
            .query_row("SELECT value FROM settings WHERE key='app'", [], |r| r.get::<_, String>(0))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Changes when another connection (the other process) commits; same value after this connection's own writes.
    pub fn data_version(&self) -> i64 {
        self.conn.query_row("PRAGMA data_version", [], |r| r.get(0)).unwrap_or(0)
    }

    /// Your own ingredient limits. Sealed like medications, since they name ingredients.
    pub fn limits(&self) -> Vec<crate::domain::Limit> {
        blob(&self.conn, "limits")
            .ok()
            .flatten()
            .and_then(|b| self.cipher.open(&b, "limits").ok())
            .and_then(|v| serde_json::from_slice(&v).ok())
            .unwrap_or_default()
    }

    pub fn save_limits(&self, v: &[crate::domain::Limit]) -> Result<(), StoreError> {
        let sealed = self.cipher.seal(&serde_json::to_vec(v).expect("limits serialize"), "limits")?;
        put_blob(&self.conn, "limits", &sealed)
    }

    /// Snoozed doses: (medication, the due time it belongs to, snoozed until), all in seconds.
    pub fn snoozes(&self) -> Vec<(i64, i64, i64)> {
        self.conn
            .query_row("SELECT value FROM settings WHERE key='snooze'", [], |r| r.get::<_, String>(0))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save_snoozes(&self, v: &[(i64, i64, i64)]) -> Result<(), StoreError> {
        let v = serde_json::to_string(v).expect("snoozes serialize");
        self.conn.execute("INSERT INTO settings(key, value) VALUES ('snooze', ?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [v])?;
        Ok(())
    }

    pub fn save_settings(&self, s: &Settings) -> Result<(), StoreError> {
        let v = serde_json::to_string(s).expect("settings serialize");
        self.conn.execute("INSERT INTO settings(key, value) VALUES ('app', ?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [v])?;
        Ok(())
    }

    fn seal_info(&self, info: &MedInfo) -> Result<Vec<u8>, StoreError> {
        Ok(self.cipher.seal(&serde_json::to_vec(info).expect("med serializes"), "med")?)
    }

    pub fn add_med(&self, info: &MedInfo, now: Timestamp) -> Result<i64, StoreError> {
        self.conn.execute("INSERT INTO med(created, payload) VALUES (?1, ?2)", params![now.as_second(), self.seal_info(info)?])?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_med(&self, id: i64, info: &MedInfo) -> Result<(), StoreError> {
        self.conn.execute("UPDATE med SET payload=?2 WHERE id=?1", params![id, self.seal_info(info)?])?;
        Ok(())
    }

    /// Stops tracking: the med leaves the lists and reminders; its history stays.
    pub fn archive_med(&self, id: i64, now: Timestamp) -> Result<(), StoreError> {
        self.conn.execute("UPDATE med SET archived=?2 WHERE id=?1 AND archived IS NULL", params![id, now.as_second()])?;
        Ok(())
    }

    /// Meds being tracked, in the order they were added.
    pub fn meds(&self) -> Result<Vec<Med>, StoreError> {
        self.meds_where("archived IS NULL")
    }

    /// Every med, archived ones too (the history names them).
    pub fn all_meds(&self) -> Result<Vec<Med>, StoreError> {
        self.meds_where("1=1")
    }

    fn meds_where(&self, cond: &str) -> Result<Vec<Med>, StoreError> {
        let mut st = self.conn.prepare(&format!("SELECT id, created, payload FROM med WHERE {cond} ORDER BY id"))?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, Vec<u8>>(2)?)))?;
        let mut out = Vec::new();
        for row in rows {
            let (id, created, payload) = row?;
            let plain = self.cipher.open(&payload, "med")?;
            let info: MedInfo = serde_json::from_slice(&plain).map_err(|e| StoreError::Corrupt(format!("med {id}: {e}")))?;
            out.push(Med { id, created: ts(created), info });
        }
        Ok(out)
    }

    pub fn log(&self, med_id: i64, kind: Kind, at: Timestamp, slot: Option<Timestamp>, now: Timestamp) -> Result<i64, StoreError> {
        let k = match kind {
            Kind::Taken => "taken",
            Kind::Skipped => "skipped",
        };
        self.conn.execute(
            "INSERT INTO event(med_id, kind, at, slot, recorded) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![med_id, k, at.as_second(), slot.map(|s| s.as_second()), now.as_second()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Undo: the event stays in the file, marked void, and stops counting.
    pub fn void(&self, seq: i64, now: Timestamp) -> Result<bool, StoreError> {
        Ok(self.conn.execute("UPDATE event SET voided=?2 WHERE seq=?1 AND voided IS NULL", params![seq, now.as_second()])? == 1)
    }

    /// Live events, oldest first.
    pub fn events(&self) -> Result<Vec<Event>, StoreError> {
        let mut st = self.conn.prepare("SELECT seq, med_id, kind, at, slot FROM event WHERE voided IS NULL ORDER BY at, seq")?;
        let rows =
            st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, Option<i64>>(4)?)))?;
        let mut out = Vec::new();
        for row in rows {
            let (seq, med_id, kind, at, slot) = row?;
            let kind = match kind.as_str() {
                "taken" => Kind::Taken,
                "skipped" => Kind::Skipped,
                other => return Err(StoreError::Corrupt(format!("event {seq} has kind {other:?}"))),
            };
            out.push(Event { seq, med_id, kind, at: ts(at), slot: slot.map(ts) });
        }
        Ok(out)
    }

    /// A copy of the whole file at `dest` (which must not exist). Details stay sealed in the copy; it opens with the recovery code.
    pub fn backup(&self, dest: &Path) -> Result<(), StoreError> {
        self.conn.execute("VACUUM INTO ?1", [dest.to_string_lossy()])?;
        Ok(())
    }

    /// A copy in `dir` named for the day, never over an earlier one ("Medications backup 2026-12-16 (2).db"). Returns what to
    /// tell the person, saved or not.
    pub fn backup_into(&self, dir: &Path, day: jiff::civil::Date) -> Result<String, String> {
        let mut path = dir.join(format!("Medications backup {day}.db"));
        let mut n = 2;
        while path.exists() {
            path = dir.join(format!("Medications backup {day} ({n}).db"));
            n += 1;
        }
        std::fs::create_dir_all(dir)
            .map_err(|e| e.to_string())
            .and_then(|_| self.backup(&path).map_err(|e| e.to_string()))
            .map(|_| format!("Saved {}. It opens with your recovery code.", path.display()))
            .map_err(|e| format!("The backup was not saved: {e}"))
    }
}

impl Locked {
    /// Opens the data with the recovery code and locks the key to this Windows account, so the code is not needed next time.
    #[allow(clippy::result_large_err)] // the locked file comes back so the person can try another code
    pub fn unlock(self, code: &str, lock: &dyn KeyLock) -> Result<Store, (Locked, StoreError)> {
        let Some(key) = crypto::parse_recovery_code(code) else { return Err((self, StoreError::WrongCode)) };
        let cipher = match Store::checked(&self.conn, &key) {
            Ok(c) => c,
            Err(e) => return Err((self, e)),
        };
        let relocked = lock.lock(&key).map_err(StoreError::from).and_then(|b| put_blob(&self.conn, "key_dpapi", &b));
        if let Err(e) = relocked {
            return Err((self, e));
        }
        Ok(Store { conn: self.conn, cipher, key })
    }
}

#[cfg(test)]
pub mod tests;
