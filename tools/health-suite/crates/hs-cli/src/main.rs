//! `hs`: appointments and coverage search. On Windows, appointment details are sealed with the same data key as hs-meds, so one
//! recovery code opens both.
use clap::Parser;
use hs_cli::{Cli, Ctx, run};
use std::path::PathBuf;
use std::process::ExitCode;

#[cfg(windows)]
mod key {
    use hs_meds::store::crypto::{Cipher, Dpapi, parse_recovery_code};
    use hs_meds::store::{Opened, Store};
    use std::path::Path;

    pub struct MedsKey(Cipher);

    impl hs_appts::Sealer for MedsKey {
        fn seal(&self, plain: &[u8], aad: &str) -> Result<Vec<u8>, String> {
            self.0.seal(plain, aad).map_err(|e| e.to_string())
        }
        fn open(&self, sealed: &[u8], aad: &str) -> Result<Vec<u8>, String> {
            self.0.open(sealed, aad).map_err(|e| e.to_string())
        }
    }

    /// The hs-meds data key, unlocked by this Windows account.
    pub fn open(data: &Path) -> Result<MedsKey, String> {
        match Store::open(&data.join("meds.db"), &Dpapi).map_err(|e| e.to_string())? {
            Opened::Ready { store, new_code } => {
                if let Some(code) = new_code {
                    eprintln!("New health data key. Recovery code (opens this data on another PC or after a Windows reinstall):\n  {code}\n");
                }
                let key = parse_recovery_code(&store.recovery_code()).ok_or("The data key could not be read.")?;
                Ok(MedsKey(Cipher::new(&key).map_err(|e| e.to_string())?))
            }
            Opened::Locked(_) => Err("Your health data is locked on this PC. Open hs-meds, enter the recovery code, then run this again.".into()),
        }
    }

    /// The copied text, read as Unicode. Empty when what was copied is not text.
    pub fn clipboard() -> Result<String, String> {
        use windows::Win32::Foundation::HGLOBAL;
        use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard};
        use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
        const CF_UNICODETEXT: u32 = 13;
        // SAFETY: the clipboard stays open while its memory is locked and read, and at most the block's own size is read.
        unsafe {
            if IsClipboardFormatAvailable(CF_UNICODETEXT).is_err() {
                return Ok(String::new());
            }
            // another program may hold the clipboard for a moment
            let mut tries = 0;
            while let Err(e) = OpenClipboard(None) {
                tries += 1;
                if tries == 10 {
                    return Err(format!("The clipboard could not be opened: {}. Try again.", e.message()));
                }
                std::thread::sleep(std::time::Duration::from_millis(30));
            }
            let text = GetClipboardData(CF_UNICODETEXT).map_err(|e| format!("The clipboard could not be read: {}", e.message())).and_then(|h| {
                let block = HGLOBAL(h.0);
                let p = GlobalLock(block) as *const u16;
                if p.is_null() {
                    return Err("The clipboard could not be read. Copy the text again.".into());
                }
                let units = std::slice::from_raw_parts(p, GlobalSize(block) / 2);
                let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
                let text = String::from_utf16_lossy(&units[..end]);
                let _ = GlobalUnlock(block);
                Ok(text)
            });
            let _ = CloseClipboard();
            text
        }
    }

    pub fn now() -> jiff::civil::DateTime {
        hs_meds::shell::tz::local().to_datetime(jiff::Timestamp::now())
    }
}

#[cfg(not(windows))]
mod key {
    /// Development builds off Windows have no DPAPI: details are stored unsealed.
    pub struct Plain;
    impl hs_appts::Sealer for Plain {
        fn seal(&self, plain: &[u8], _: &str) -> Result<Vec<u8>, String> {
            Ok(plain.to_vec())
        }
        fn open(&self, sealed: &[u8], _: &str) -> Result<Vec<u8>, String> {
            Ok(sealed.to_vec())
        }
    }
    pub fn open(_: &std::path::Path) -> Result<Plain, String> {
        Ok(Plain)
    }
    pub fn clipboard() -> Result<String, String> {
        Err("--clipboard works on Windows only. Use --file, or pipe the text in.".into())
    }
    pub fn now() -> jiff::civil::DateTime {
        jiff::ZonedDateTime::now().datetime()
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let data = cli.data.clone().unwrap_or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default().join("health-suite"));
    let now_utc = jiff::Timestamp::now().strftime("%Y%m%dT%H%M%SZ").to_string();
    let d = data.clone();
    // `appt paste` without --file or --clipboard reads what was piped in; nothing is read when the input is a console
    let stdin = match &cli.cmd {
        hs_cli::Cmd::Appt(hs_cli::ApptCmd::Paste(p)) if p.file.is_none() && !p.clipboard && !std::io::IsTerminal::is_terminal(&std::io::stdin()) => {
            let mut bytes = Vec::new();
            let _ = std::io::Read::read_to_end(&mut std::io::stdin(), &mut bytes);
            Some(hs_cli::decode_text(&bytes).unwrap_or_default())
        }
        _ => None,
    };
    match run(cli.cmd, Ctx { stdin, clipboard: key::clipboard, data, now: key::now(), now_utc, sealer: move || key::open(&d) }) {
        Ok(out) => {
            println!("{out}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
