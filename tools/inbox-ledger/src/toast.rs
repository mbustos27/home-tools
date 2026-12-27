//! The one place that shows a Windows toast or touches the registry key that lets this program's toasts appear.
//! Adapted from the JBOD suite's toast channel.
//!
//! Nothing is sent until `deadlines notify --register` writes the per-user key (HKCU, no admin); `--unregister` removes it.
//! Test hook: with `INBOX_LEDGER_TOAST_FILE` set, nothing touches Windows. A toast is appended to that file as one line of JSON
//! and "registered" is the existence of `<file>.registered`.
use std::io::Write;
use std::path::PathBuf;

use crate::report::{self, Toast};

pub const APP_ID: &str = "InboxLedger.Deadlines";
pub const DISPLAY_NAME: &str = "Inbox deadlines";
pub const HOOK_FILE: &str = "INBOX_LEDGER_TOAST_FILE";

#[derive(Debug, Clone, PartialEq)]
pub enum Delivery {
    Sent(String),
    NotSetUp,
    Failed(String),
}

fn hook_file() -> Option<PathBuf> {
    std::env::var_os(HOOK_FILE).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn marker(f: &std::path::Path) -> PathBuf {
    let mut s = f.as_os_str().to_os_string();
    s.push(".registered");
    PathBuf::from(s)
}

pub fn key_path() -> String {
    format!(r"Software\Classes\AppUserModelId\{APP_ID}")
}

pub fn registered() -> Result<bool, String> {
    if let Some(f) = hook_file() {
        return Ok(marker(&f).exists());
    }
    sys::registered()
}

pub fn register() -> Result<String, String> {
    if let Some(f) = hook_file() {
        std::fs::write(marker(&f), b"registered").map_err(|e| e.to_string())?;
        return Ok("test hook: registered".into());
    }
    sys::register()
}

pub fn unregister() -> Result<String, String> {
    if let Some(f) = hook_file() {
        return match std::fs::remove_file(marker(&f)) {
            Ok(()) => Ok("test hook: removed".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok("it was not registered".into()),
            Err(e) => Err(e.to_string()),
        };
    }
    sys::unregister()
}

pub fn deliver(t: &Toast) -> Delivery {
    match registered() {
        Ok(true) => {}
        Ok(false) => return Delivery::NotSetUp,
        Err(e) => return Delivery::Failed(e),
    }
    if let Some(f) = hook_file() {
        let line = serde_json::json!({ "title": t.title, "lines": t.lines, "reminder": t.reminder, "ids": t.ids }).to_string();
        return match std::fs::OpenOptions::new().create(true).append(true).open(&f).and_then(|mut h| writeln!(h, "{line}")) {
            Ok(()) => Delivery::Sent("test hook".into()),
            Err(e) => Delivery::Failed(e.to_string()),
        };
    }
    sys::show(&report::xml(t))
}

#[cfg(windows)]
mod sys {
    use std::sync::mpsc;
    use std::time::Duration;

    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager};
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegOpenKeyExW,
        RegQueryValueExW, RegSetValueExW,
    };
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
    use windows::core::{HSTRING, PCWSTR};

    use super::{APP_ID, DISPLAY_NAME, Delivery, key_path};

    const LIMIT: Duration = Duration::from_secs(20);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn registered() -> Result<bool, String> {
        let path = wide(&key_path());
        let mut key = HKEY::default();
        let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()), None, KEY_READ, &mut key) };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        if rc != ERROR_SUCCESS {
            return Err(format!("the registry key could not be opened: error {}", rc.0));
        }
        let name = wide("DisplayName");
        let mut size: u32 = 0;
        let rc = unsafe { RegQueryValueExW(key, PCWSTR(name.as_ptr()), None, None, None, Some(&mut size)) };
        let _ = unsafe { RegCloseKey(key) };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        if rc != ERROR_SUCCESS {
            return Err(format!("the registry value could not be read: error {}", rc.0));
        }
        Ok(size > 2)
    }

    pub fn register() -> Result<String, String> {
        let path = wide(&key_path());
        let mut key = HKEY::default();
        let rc = unsafe {
            RegCreateKeyExW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None)
        };
        if rc != ERROR_SUCCESS {
            return Err(format!("the registry key could not be created: error {}", rc.0));
        }
        let name = wide("DisplayName");
        let bytes: Vec<u8> = wide(DISPLAY_NAME).iter().flat_map(|c| c.to_le_bytes()).collect();
        let rc = unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(&bytes)) };
        let _ = unsafe { RegCloseKey(key) };
        if rc != ERROR_SUCCESS {
            return Err(format!("the DisplayName value could not be written: error {}", rc.0));
        }
        Ok(format!("wrote HKCU\\{} DisplayName = \"{DISPLAY_NAME}\"", key_path()))
    }

    pub fn unregister() -> Result<String, String> {
        let path = wide(&key_path());
        let rc = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr())) };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok("it was not registered".into());
        }
        if rc != ERROR_SUCCESS {
            return Err(format!("the registry key could not be removed: error {}", rc.0));
        }
        Ok(format!(r"removed HKCU\{}", key_path()))
    }

    fn show_now(xml: &str) -> Result<String, String> {
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        let notifier =
            ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID)).map_err(|e| format!("Windows would not give a notifier: {e}"))?;
        if let Ok(s) = notifier.Setting()
            && s != NotificationSetting::Enabled
        {
            return Err("Windows has notifications switched off for this app (Settings > System > Notifications)".into());
        }
        let doc = XmlDocument::new().map_err(|e| e.to_string())?;
        doc.LoadXml(&HSTRING::from(xml)).map_err(|e| format!("the toast text was refused: {e}"))?;
        let note = ToastNotification::CreateToastNotification(&doc).map_err(|e| e.to_string())?;
        // A tag per run, so a second toast on the same day does not replace the first one in Action Center.
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        note.SetTag(&HSTRING::from(format!("due-{secs}"))).map_err(|e| e.to_string())?;
        note.SetGroup(&HSTRING::from("deadlines")).map_err(|e| e.to_string())?;
        notifier.Show(&note).map_err(|e| format!("Windows refused the toast: {e}"))?;
        Ok("handed to Windows".into())
    }

    pub fn show(xml: &str) -> Delivery {
        let (tx, rx) = mpsc::channel();
        let owned = xml.to_string();
        std::thread::spawn(move || {
            let _ = tx.send(show_now(&owned));
        });
        match rx.recv_timeout(LIMIT) {
            Ok(Ok(how)) => Delivery::Sent(how),
            Ok(Err(e)) => Delivery::Failed(e),
            Err(_) => Delivery::Failed("Windows did not take the toast in time".into()),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::report::Toast;

        /// Windows' own parser must accept the XML, hostile text included. Parsing shows nothing.
        #[test]
        fn windows_accepts_the_toast_xml() {
            let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
            let t = Toast { title: "</text><b a='1'>&\"".into(), lines: vec!["five < six & \u{7}\u{1f600}".into(), "x".into()], reminder: true, ids: vec![1] };
            let doc = XmlDocument::new().unwrap();
            doc.LoadXml(&HSTRING::from(crate::report::xml(&t))).unwrap();
            assert_eq!(doc.GetElementsByTagName(&HSTRING::from("text")).unwrap().Length().unwrap(), 3);
        }
    }
}

#[cfg(not(windows))]
mod sys {
    use super::Delivery;
    pub fn registered() -> Result<bool, String> {
        Ok(false)
    }
    pub fn register() -> Result<String, String> {
        Err("toasts are Windows only".into())
    }
    pub fn unregister() -> Result<String, String> {
        Ok("it was not registered".into())
    }
    pub fn show(_: &str) -> Delivery {
        Delivery::NotSetUp
    }
}
