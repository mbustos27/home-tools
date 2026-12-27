//! Where the records live: one folder per drive, named after its SMART serial, under `%LOCALAPPDATA%\drive-flipper\drives` (or `DRIVE_FLIPPER_HOME`).
//! Every write goes to a temporary file first and is then renamed into place, so a crash never leaves half a certificate.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::cert::{self, Certificate};
use crate::readpass::ReadResult;
use crate::smart::SmartReport;
use crate::wipe::WipeRecord;

pub const HOME_ENV: &str = "DRIVE_FLIPPER_HOME";

pub fn home() -> PathBuf {
    if let Some(h) = std::env::var_os(HOME_ENV).filter(|h| !h.is_empty()) {
        return PathBuf::from(h);
    }
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join("drive-flipper")
}

/// A folder name from a serial: letters, digits, `-` and `_` kept, anything else becomes `_`. A changed name gets the first 8 hex digits of the serial's
/// hash so two serials that differ only in odd characters never share a folder.
pub fn folder_name(serial: &str) -> String {
    let n = crate::protect::norm_serial(serial);
    let clean: String = n.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    if clean == n && !clean.is_empty() { clean } else { format!("{clean}_{}", &cert::sha256_hex(n.as_bytes())[..8]) }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSmart {
    pub read_utc: String,
    pub report: SmartReport,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Listed {
    pub folder: String,
    pub model: String,
    pub serial: String,
    pub capacity: String,
    pub grade: Option<String>,
    pub issued_utc: Option<String>,
    pub read_pass: Option<String>,
    pub wipe: Option<String>,
    pub hash: Option<String>,
}

pub struct Store {
    pub root: PathBuf,
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("{}.tmp", path.extension().and_then(|e| e.to_str()).unwrap_or("")));
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> io::Result<Option<T>> {
    match fs::read(path) {
        Ok(b) => serde_json::from_slice(&b).map(Some).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {e}", path.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn to_json<T: Serialize>(v: &T) -> Vec<u8> {
    let mut s = serde_json::to_string_pretty(v).expect("records always serialize");
    s.push('\n');
    s.into_bytes()
}

impl Store {
    pub fn open() -> Self {
        Store { root: home() }
    }
    pub fn drives(&self) -> PathBuf {
        self.root.join("drives")
    }
    pub fn drive_dir(&self, serial: &str) -> PathBuf {
        self.drives().join(folder_name(serial))
    }
    pub fn protect_path(&self) -> PathBuf {
        self.root.join("protect.txt")
    }

    pub fn save_smart(&self, raw: &str, s: &StoredSmart) -> io::Result<PathBuf> {
        let dir = self.drive_dir(&s.report.serial);
        write_atomic(&dir.join("smart-raw.json"), raw.as_bytes())?;
        write_atomic(&dir.join("smart.json"), &to_json(s))?;
        Ok(dir)
    }
    pub fn load_smart(&self, serial: &str) -> io::Result<Option<StoredSmart>> {
        read_json(&self.drive_dir(serial).join("smart.json"))
    }
    /// Every run is kept as its own file (`runs/readpass-<time>.json`), never overwritten: a later, smaller or cleaner run must not hide a worse one.
    fn save_run<T: Serialize>(&self, serial: &str, kind: &str, finished_utc: &str, v: &T) -> io::Result<PathBuf> {
        let dir = self.drive_dir(serial).join("runs");
        let stamp: String = finished_utc.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let mut n = 0u32;
        loop {
            let p = dir.join(if n == 0 { format!("{kind}-{stamp}.json") } else { format!("{kind}-{stamp}-{n}.json") });
            if !p.exists() {
                write_atomic(&p, &to_json(v))?;
                return Ok(p);
            }
            n += 1;
        }
    }
    fn load_runs<T: for<'de> Deserialize<'de>>(&self, serial: &str, kind: &str) -> io::Result<Vec<T>> {
        let dir = self.drive_dir(serial).join("runs");
        let prefix = format!("{kind}-");
        let mut names: Vec<PathBuf> = match fs::read_dir(&dir) {
            Ok(e) => e
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&prefix) && n.ends_with(".json")))
                .collect(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => vec![],
            Err(e) => return Err(e),
        };
        names.sort();
        let mut out = Vec::new();
        for p in names {
            // a damaged run is an error, not a run that never happened
            match read_json(&p)? {
                Some(v) => out.push(v),
                None => return Err(io::Error::new(io::ErrorKind::NotFound, format!("{} vanished while reading", p.display()))),
            }
        }
        Ok(out)
    }
    pub fn save_read(&self, r: &ReadResult) -> io::Result<PathBuf> {
        self.save_run(&r.serial, "readpass", &r.finished_utc, r)
    }
    pub fn load_reads(&self, serial: &str) -> io::Result<Vec<ReadResult>> {
        self.load_runs(serial, "readpass")
    }
    pub fn save_wipe(&self, w: &WipeRecord) -> io::Result<PathBuf> {
        self.save_run(&w.serial, "wipe", &w.finished_utc, w)
    }
    pub fn load_wipes(&self, serial: &str) -> io::Result<Vec<WipeRecord>> {
        self.load_runs(serial, "wipe")
    }

    /// Write certificate.json, certificate.sha256 and certificate.html; returns the folder and the hash.
    pub fn write_cert(&self, c: &Certificate) -> io::Result<(PathBuf, String)> {
        let dir = self.drive_dir(&c.drive.serial);
        let bytes = cert::json_bytes(c);
        let hash = cert::sha256_hex(&bytes);
        write_atomic(&dir.join("certificate.json"), &bytes)?;
        write_atomic(&dir.join("certificate.sha256"), cert::sha256_file(&hash).as_bytes())?;
        write_atomic(&dir.join("certificate.html"), cert::html(c, &hash).as_bytes())?;
        Ok((dir, hash))
    }

    /// Every drive folder, certified or not, newest certificate first.
    pub fn list(&self) -> io::Result<Vec<Listed>> {
        let mut out = Vec::new();
        let entries = match fs::read_dir(self.drives()) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(e),
        };
        for e in entries.flatten() {
            if !e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let folder = e.file_name().to_string_lossy().into_owned();
            let dir = e.path();
            let c: Option<Certificate> = read_json(&dir.join("certificate.json")).ok().flatten();
            let s: Option<StoredSmart> = read_json(&dir.join("smart.json")).ok().flatten();
            let hash = fs::read(dir.join("certificate.json")).ok().map(|b| cert::sha256_hex(&b));
            let listed = match (&c, &s) {
                (Some(c), _) => Listed {
                    folder,
                    model: c.drive.model.clone(),
                    serial: c.drive.serial.clone(),
                    capacity: c.drive.capacity.clone(),
                    grade: Some(c.grade.letter.clone()),
                    issued_utc: Some(c.issued_utc.clone()),
                    read_pass: Some(c.read_pass.result.clone()),
                    wipe: Some(c.wipe.result.clone()),
                    hash,
                },
                (None, Some(s)) => Listed {
                    folder,
                    model: s.report.model.clone(),
                    serial: s.report.serial.clone(),
                    capacity: s.report.capacity_bytes.map(cert::capacity_label).unwrap_or_default(),
                    grade: None,
                    issued_utc: None,
                    read_pass: None,
                    wipe: None,
                    hash: None,
                },
                (None, None) => continue,
            };
            out.push(listed);
        }
        out.sort_by(|a, b| b.issued_utc.cmp(&a.issued_utc).then_with(|| a.model.cmp(&b.model)));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn smart() -> SmartReport {
        crate::smart::parse(&fs::read_to_string(format!("{}/tests/fixtures/nvme-healthy.json", env!("CARGO_MANIFEST_DIR"))).unwrap()).unwrap()
    }

    #[test]
    fn folder_names_are_safe_and_distinct() {
        assert_eq!(folder_name("S62TEST0000001D"), "S62TEST0000001D");
        assert_eq!(folder_name(" s62test0000001d "), "S62TEST0000001D", "the same drive whatever the padding and case");
        let odd = folder_name("..\\..\\x");
        assert!(!odd.contains('\\') && !odd.contains('.') && odd.len() > 8, "{odd}");
        assert_ne!(folder_name("A/B"), folder_name("A:B"));
        assert!(!folder_name("").is_empty());
    }

    #[test]
    fn records_round_trip_and_a_certificate_lists_with_its_hash() {
        let dir = tempfile::tempdir().unwrap();
        let st = Store { root: dir.path().to_path_buf() };
        assert!(st.list().unwrap().is_empty(), "no folder yet is an empty list, not an error");
        let s = smart();
        st.save_smart("{raw}", &StoredSmart { read_utc: "2026-11-06T01:00:00Z".into(), report: s.clone() }).unwrap();
        assert_eq!(st.load_smart(&s.serial).unwrap().unwrap().report, s);
        assert_eq!(st.list().unwrap()[0].grade, None, "SMART only: listed, not graded");
        let c = cert::build(&s, "2026-11-06T01:00:00Z", None, None, "2026-11-06T02:00:00Z", "0.1.0").unwrap();
        let (folder, hash) = st.write_cert(&c).unwrap();
        let l = st.list().unwrap();
        assert_eq!((l.len(), l[0].grade.as_deref(), l[0].hash.as_deref()), (1, Some("B"), Some(hash.as_str())));
        let checked = cert::check(
            &fs::read(folder.join("certificate.json")).unwrap(),
            Some(&fs::read_to_string(folder.join("certificate.sha256")).unwrap()),
            Some(&fs::read_to_string(folder.join("certificate.html")).unwrap()),
        );
        assert!(checked.ok(), "{checked:?}");
        assert!(!folder.join("certificate.json.tmp").exists());
    }

    #[test]
    fn every_run_is_kept_even_with_the_same_finish_time() {
        let dir = tempfile::tempdir().unwrap();
        let st = Store { root: dir.path().to_path_buf() };
        let mut t = crate::readpass::Tally::default();
        t.ok(512, 1, false);
        let r = t.finish(crate::readpass::End {
            finished: "2026-11-06T01:00:00Z".into(),
            ..crate::readpass::End::new("X1", crate::readpass::PassStatus::Complete, 512, 512)
        });
        let a = st.save_read(&r).unwrap();
        let b = st.save_read(&r).unwrap();
        assert_ne!(a, b);
        assert_eq!(st.load_reads("X1").unwrap().len(), 2);
    }

    #[test]
    fn a_damaged_record_is_an_error_not_missing() {
        let dir = tempfile::tempdir().unwrap();
        let st = Store { root: dir.path().to_path_buf() };
        let d = st.drive_dir("X1");
        fs::create_dir_all(&d).unwrap();
        fs::create_dir_all(d.join("runs")).unwrap();
        fs::write(d.join("runs").join("readpass-2026.json"), "{not json").unwrap();
        assert!(st.load_reads("X1").is_err());
        assert!(st.load_wipes("X1").unwrap().is_empty());
    }
}
