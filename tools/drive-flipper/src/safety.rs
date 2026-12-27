//! The wipe's hard rules, as pure functions. Every rule is a refusal that cannot be overridden by a flag; the program gathers the facts and calls these.
//!
//! 1. Never the system or boot disk.
//! 2. Never a disk with a BitLocker volume Windows can see (encrypted, encrypting or decrypting). If BitLocker could not be checked, refuse.
//! 3. Never a drive on the protect list (by SMART serial, or by model for drives whose serial was never read).
//! 4. Never a disk whose identity is unclear: no SMART serial, the same serial on two disks (a bridge passing fake SMART), or Windows' partition facts missing.
//! 5. Never the disk this tool runs from or keeps its records on.
//! 6. Preview unless `--apply`; with `--apply`, only after the exact serial is typed back.
use crate::protect::{ProtectList, norm_serial};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DiskFacts {
    pub number: u32,
    pub is_system: bool,
    pub is_boot: bool,
    /// Windows keeps the disk offline (often a clone whose signature collides) or read-only: its volumes, and so BitLocker, cannot be seen.
    pub is_offline: bool,
    pub is_read_only: bool,
    /// Drive letters of the volumes on this disk, upper case.
    pub letters: Vec<char>,
    /// Every access path Windows lists for the partitions (letters and `\\?\Volume{...}\`).
    pub access_paths: Vec<String>,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BitLockerVolume {
    pub mount_point: String,
    /// `FullyDecrypted`, `FullyEncrypted`, `EncryptionInProgress`... Anything but `FullyDecrypted` counts as BitLocker.
    pub volume_status: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    SystemDisk,
    OfflineOrReadOnly,
    BootDisk,
    BitLocker(String),
    BitLockerUnknown(String),
    Protected(String),
    ProtectListUnavailable(String),
    NoSerial,
    SerialOnSeveralDisks(usize),
    DiskFactsUnavailable(String),
    HoldsThisTool(char),
    SerialMismatch { asked: String, found: String },
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::SystemDisk => write!(f, "it is the Windows system disk"),
            Refusal::OfflineOrReadOnly => write!(
                f,
                "Windows has this disk offline or read-only (often a clone whose disk signature collides), so its volumes and BitLocker cannot be checked; bring it online in Disk Management first"
            ),
            Refusal::BootDisk => write!(f, "it is the boot disk"),
            Refusal::BitLocker(v) => write!(f, "it holds a BitLocker volume ({v})"),
            Refusal::BitLockerUnknown(e) => write!(f, "BitLocker could not be checked ({e}); run from an admin terminal"),
            Refusal::Protected(why) => write!(f, "{why}"),
            Refusal::ProtectListUnavailable(e) => write!(f, "the protect list could not be read ({e})"),
            Refusal::NoSerial => write!(f, "the drive reported no serial through SMART, so it cannot be identified"),
            Refusal::SerialOnSeveralDisks(n) => write!(f, "{n} attached disks report this serial, so the target is ambiguous"),
            Refusal::DiskFactsUnavailable(e) => write!(f, "Windows' facts about the disk could not be read ({e})"),
            Refusal::HoldsThisTool(l) => write!(f, "drive {l}: on this disk holds Drive Flipper or its records"),
            Refusal::SerialMismatch { asked, found } => write!(f, "you asked for serial {asked} but this disk now reports {found}"),
        }
    }
}

fn norm_path(p: &str) -> String {
    p.trim().trim_end_matches('\\').to_ascii_lowercase()
}

/// Does this BitLocker volume live on this disk? Matched by drive letter or by volume path.
fn on_disk(v: &BitLockerVolume, d: &DiskFacts) -> bool {
    let mp = v.mount_point.trim();
    let mut ch = mp.chars();
    if let (Some(l), Some(':')) = (ch.next(), ch.next())
        && ch.all(|c| c == '\\')
        && d.letters.contains(&l.to_ascii_uppercase())
    {
        return true;
    }
    let want = norm_path(mp);
    d.access_paths.iter().any(|a| norm_path(a) == want)
}

pub struct Facts<'a> {
    /// The serial typed on the command line.
    pub asked_serial: &'a str,
    pub smart_model: &'a str,
    pub smart_serial: &'a str,
    /// How many attached disks report this SMART serial (1 is the only safe answer).
    pub disks_with_serial: usize,
    pub disk: Result<&'a DiskFacts, String>,
    /// Every disk Windows lists, to place each BitLocker volume on one. A BitLocker volume that sits on no known disk blocks every wipe.
    pub all_disks: &'a [DiskFacts],
    pub bitlocker: Result<&'a [BitLockerVolume], String>,
    pub protect: Result<&'a ProtectList, String>,
    /// Drive letters holding this program and its records.
    pub tool_letters: &'a [char],
}

/// Every reason to refuse; empty means the wipe may be previewed for real and, after the typed confirmation, run.
pub fn refusals(f: &Facts) -> Vec<Refusal> {
    let mut out = Vec::new();
    if f.smart_serial.trim().is_empty() {
        out.push(Refusal::NoSerial);
    } else if norm_serial(f.asked_serial) != norm_serial(f.smart_serial) {
        out.push(Refusal::SerialMismatch { asked: f.asked_serial.to_string(), found: f.smart_serial.to_string() });
    }
    if f.disks_with_serial != 1 {
        out.push(Refusal::SerialOnSeveralDisks(f.disks_with_serial));
    }
    match &f.protect {
        Ok(p) => {
            if let Some(why) = p.reason(f.smart_model, f.smart_serial) {
                out.push(Refusal::Protected(why));
            }
        }
        Err(e) => out.push(Refusal::ProtectListUnavailable(e.clone())),
    }
    match &f.disk {
        Err(e) => out.push(Refusal::DiskFactsUnavailable(e.clone())),
        Ok(d) => {
            if d.is_system {
                out.push(Refusal::SystemDisk);
            }
            if d.is_boot {
                out.push(Refusal::BootDisk);
            }
            if d.is_offline || d.is_read_only {
                out.push(Refusal::OfflineOrReadOnly);
            }
            for l in f.tool_letters {
                if d.letters.contains(&l.to_ascii_uppercase()) {
                    out.push(Refusal::HoldsThisTool(l.to_ascii_uppercase()));
                }
            }
            match &f.bitlocker {
                Err(e) => out.push(Refusal::BitLockerUnknown(e.clone())),
                Ok(vols) => {
                    for v in vols.iter().filter(|v| !v.volume_status.trim().eq_ignore_ascii_case("FullyDecrypted")) {
                        if on_disk(v, d) {
                            out.push(Refusal::BitLocker(format!("{} is {}", v.mount_point.trim(), v.volume_status.trim())));
                        } else if !f.all_disks.iter().any(|other| on_disk(v, other)) {
                            out.push(Refusal::BitLockerUnknown(format!("BitLocker volume {} could not be placed on any disk", v.mount_point.trim())));
                        }
                    }
                }
            }
        }
    }
    out
}

#[derive(Debug, PartialEq, Eq)]
pub enum Gate {
    /// No `--apply`: show what would happen, change nothing.
    Preview,
    /// `--apply` and the typed serial matched exactly.
    Go,
    /// `--apply` but the typed text was not the serial: stop.
    Mismatch,
}

/// The typed confirmation: the serial exactly as the drive reports it (case matters), surrounding spaces and the line ending ignored. Nothing typed = no.
pub fn gate(apply: bool, serial: &str, typed: Option<&str>) -> Gate {
    if !apply {
        return Gate::Preview;
    }
    match typed {
        Some(t) if !serial.trim().is_empty() && t.trim() == serial.trim() => Gate::Go,
        _ => Gate::Mismatch,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protect::parse_protect_file;

    fn disk() -> DiskFacts {
        DiskFacts {
            number: 5,
            letters: vec!['X'],
            access_paths: vec!["X:\\".into(), "\\\\?\\Volume{aaaa}\\".into()],
            size_bytes: 500_000_000_000,
            ..Default::default()
        }
    }

    fn check(d: &DiskFacts, bl: &[BitLockerVolume], p: &ProtectList, serial: &str, model: &str) -> Vec<Refusal> {
        refusals(&Facts {
            asked_serial: serial,
            smart_model: model,
            smart_serial: serial,
            disks_with_serial: 1,
            disk: Ok(d),
            all_disks: std::slice::from_ref(d),
            bitlocker: Ok(bl),
            protect: Ok(p),
            tool_letters: &['C'],
        })
    }

    fn plain() -> ProtectList {
        ProtectList::default()
    }

    #[test]
    fn a_bought_drive_with_nothing_wrong_passes_every_rule() {
        let bl = [BitLockerVolume { mount_point: "X:".into(), volume_status: "FullyDecrypted".into() }];
        assert_eq!(check(&disk(), &bl, &plain(), "NEW123", "Some SSD 500GB"), vec![]);
    }

    #[test]
    fn rule_1_the_system_and_boot_disk_are_refused() {
        let mut d = disk();
        d.is_system = true;
        d.is_boot = true;
        let r = check(&d, &[], &plain(), "NEW123", "m");
        assert!(r.contains(&Refusal::SystemDisk) && r.contains(&Refusal::BootDisk), "{r:?}");
    }

    #[test]
    fn rule_2_a_bitlocker_volume_is_refused_by_letter_or_by_volume_path_in_any_state() {
        for status in ["FullyEncrypted", "EncryptionInProgress", "DecryptionInProgress", "", "SomethingNew"] {
            let by_letter = [BitLockerVolume { mount_point: "X:".into(), volume_status: status.into() }];
            assert!(matches!(check(&disk(), &by_letter, &plain(), "N", "m")[..], [Refusal::BitLocker(_)]), "{status}");
        }
        let by_path = [BitLockerVolume { mount_point: "\\\\?\\VOLUME{AAAA}\\".into(), volume_status: "FullyEncrypted".into() }];
        assert!(matches!(check(&disk(), &by_path, &plain(), "N", "m")[..], [Refusal::BitLocker(_)]));
        let elsewhere = [BitLockerVolume { mount_point: "C:".into(), volume_status: "FullyEncrypted".into() }];
        let d = disk();
        let sys = DiskFacts { number: 0, letters: vec!['C'], ..Default::default() };
        let all = [d.clone(), sys];
        let r = refusals(&Facts {
            asked_serial: "N",
            smart_model: "m",
            smart_serial: "N",
            disks_with_serial: 1,
            disk: Ok(&d),
            all_disks: &all,
            bitlocker: Ok(&elsewhere),
            protect: Ok(&plain()),
            tool_letters: &[],
        });
        assert_eq!(r, vec![], "BitLocker on another disk does not block this one");
        let orphan = check(&disk(), &elsewhere, &plain(), "N", "m");
        assert!(matches!(orphan[..], [Refusal::BitLockerUnknown(_)]), "a BitLocker volume on no known disk blocks the wipe: {orphan:?}");
    }

    #[test]
    fn rule_2_bitlocker_that_could_not_be_checked_is_a_refusal() {
        let d = disk();
        let r = refusals(&Facts {
            asked_serial: "N",
            smart_model: "m",
            smart_serial: "N",
            disks_with_serial: 1,
            disk: Ok(&d),
            all_disks: &[],
            bitlocker: Err("Access denied".into()),
            protect: Ok(&plain()),
            tool_letters: &[],
        });
        assert!(matches!(r[..], [Refusal::BitLockerUnknown(_)]));
    }

    #[test]
    fn rule_3_protected_serials_and_models_are_refused() {
        let p = {
            let mut p = plain();
            p.merge(&parse_protect_file("serial S62TEST0000001D # Boot SSD\nmodel Example SSD 1TB # failing\n").unwrap());
            p
        };
        assert!(matches!(check(&disk(), &[], &p, "S62TEST0000001D", "Samsung SSD 850 EVO 500GB")[..], [Refusal::Protected(_)]));
        assert!(matches!(check(&disk(), &[], &p, "ANYTHING", "Example SSD 1TB")[..], [Refusal::Protected(_)]), "a failing drive by model");
    }

    #[test]
    fn rule_3_an_unreadable_protect_list_is_a_refusal() {
        let d = disk();
        let r = refusals(&Facts {
            asked_serial: "N",
            smart_model: "m",
            smart_serial: "N",
            disks_with_serial: 1,
            disk: Ok(&d),
            all_disks: &[],
            bitlocker: Ok(&[]),
            protect: Err("bad line".into()),
            tool_letters: &[],
        });
        assert!(matches!(r[..], [Refusal::ProtectListUnavailable(_)]));
    }

    #[test]
    fn rule_4_unclear_identity_is_refused() {
        let d = disk();
        let p = plain();
        let base = |serial: &'static str, asked: &'static str, count: usize, disk: Result<&DiskFacts, String>| {
            refusals(&Facts {
                asked_serial: asked,
                smart_model: "m",
                smart_serial: serial,
                disks_with_serial: count,
                disk,
                all_disks: &[],
                bitlocker: Ok(&[]),
                protect: Ok(&p),
                tool_letters: &[],
            })
        };
        assert!(base("", "", 1, Ok(&d)).contains(&Refusal::NoSerial));
        assert!(base("A1", "A1", 2, Ok(&d)).contains(&Refusal::SerialOnSeveralDisks(2)), "a dock passing one fake serial for every bay");
        assert!(base("A1", "A1", 0, Ok(&d)).contains(&Refusal::SerialOnSeveralDisks(0)));
        assert!(matches!(base("A1", "B2", 1, Ok(&d))[..], [Refusal::SerialMismatch { .. }]), "the disk number moved to another drive");
        assert!(matches!(base("A1", "A1", 1, Err("Get-Disk failed".into()))[..], [Refusal::DiskFactsUnavailable(_)]));
        assert_eq!(base("a1", "A1", 1, Ok(&d)), vec![], "case and spacing of the asked serial do not matter for finding the disk");
    }

    #[test]
    fn rule_2_an_offline_or_read_only_disk_is_refused_because_its_volumes_are_hidden() {
        let mut d = disk();
        d.is_offline = true;
        assert_eq!(check(&d, &[], &plain(), "N", "m"), vec![Refusal::OfflineOrReadOnly]);
        let mut d = disk();
        d.is_read_only = true;
        assert_eq!(check(&d, &[], &plain(), "N", "m"), vec![Refusal::OfflineOrReadOnly]);
    }

    #[test]
    fn rule_5_the_disk_holding_this_tool_is_refused() {
        let mut d = disk();
        d.letters = vec!['C', 'X'];
        assert!(check(&d, &[], &plain(), "N", "m").contains(&Refusal::HoldsThisTool('C')));
    }

    #[test]
    fn rule_6_preview_by_default_and_only_the_exact_serial_goes() {
        assert_eq!(gate(false, "S123", Some("S123")), Gate::Preview, "no --apply is always a preview, whatever is typed");
        assert_eq!(gate(true, "S123", Some("S123\r\n")), Gate::Go);
        assert_eq!(gate(true, "S123", Some("  S123 ")), Gate::Go);
        assert_eq!(gate(true, "S123", Some("s123")), Gate::Mismatch, "case matters when typing it back");
        assert_eq!(gate(true, "S123", Some("S12")), Gate::Mismatch);
        assert_eq!(gate(true, "S123", Some("yes")), Gate::Mismatch);
        assert_eq!(gate(true, "S123", Some("")), Gate::Mismatch);
        assert_eq!(gate(true, "S123", None), Gate::Mismatch, "no input (closed stdin) is a no");
        assert_eq!(gate(true, "", Some("")), Gate::Mismatch, "an empty serial can never be confirmed");
    }

    #[test]
    fn every_refusal_reads_as_a_sentence() {
        for r in [Refusal::SystemDisk, Refusal::BitLocker("X: is FullyEncrypted".into()), Refusal::SerialOnSeveralDisks(3), Refusal::HoldsThisTool('C')] {
            assert!(r.to_string().len() > 10);
        }
    }
}
