//! The toast channel: the one place that shows a Windows toast or touches the registry key that lets this program's toasts appear.
//!
//! Nothing here runs by itself. `register` and `unregister` are run only by `jbod notify --register` / `--unregister` (the person), `deliver` only by the scheduled check and `notify --test`.
//! Until the key exists nothing is sent (`NotSetUp`): the suite never writes the key as a side effect. The key is per user (HKCU), needs no admin, and `unregister` removes it again.
//!
//! Test hook: with `JBOD_TOAST_FILE` set, nothing touches Windows. A toast is appended to that file as one line of JSON, and "registered" is the existence of `<file>.registered`;
//! `JBOD_TOAST_FAIL` makes a delivery fail. A test can therefore never show a real toast or write the real key.
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use jbod_core::toast::{self, Toast};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::{DateTime, IReference, PropertyValue};
use windows::UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::{HSTRING, PCWSTR};

pub const HOOK_FILE: &str = "JBOD_TOAST_FILE";
pub const HOOK_FAIL: &str = "JBOD_TOAST_FAIL";
/// How long a toast may take to be handed to Windows before it is given up on.
const SHOW_LIMIT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq)]
pub enum Delivery {
    /// Handed to Windows (or to the test file). This is "shown", not "seen": Focus Assist can still hold it back, which is why every finding is also in attention.md and the window.
    Sent(String),
    /// The app id is not registered, so nothing was sent.
    NotSetUp,
    Failed(String),
}

fn hook_file() -> Option<PathBuf> {
    std::env::var_os(HOOK_FILE).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn marker(file: &std::path::Path) -> PathBuf {
    let mut s = file.as_os_str().to_os_string();
    s.push(".registered");
    PathBuf::from(s)
}

/// The key `register` writes, for the person to read before agreeing: HKCU is the current user's own part of the registry.
pub fn key_path() -> String {
    format!(r"Software\Classes\AppUserModelId\{}", toast::APP_ID)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Is the app id registered? `Err` when the registry could not be read at all: that is not "no".
pub fn registered() -> Result<bool, String> {
    if let Some(f) = hook_file() {
        return Ok(marker(&f).exists());
    }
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

/// Write `HKCU\Software\Classes\AppUserModelId\JbodSuite.Watch\DisplayName = "JBOD suite"`. Returns what it did.
pub fn register() -> Result<String, String> {
    if let Some(f) = hook_file() {
        std::fs::write(marker(&f), b"registered").map_err(|e| e.to_string())?;
        return Ok(format!("test hook: wrote {}", marker(&f).display()));
    }
    let path = wide(&key_path());
    let mut key = HKEY::default();
    let rc =
        unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None) };
    if rc != ERROR_SUCCESS {
        return Err(format!("the registry key could not be created: error {}", rc.0));
    }
    let name = wide("DisplayName");
    let value = wide(toast::DISPLAY_NAME);
    let bytes: Vec<u8> = value.iter().flat_map(|c| c.to_le_bytes()).collect();
    let rc = unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(&bytes)) };
    let _ = unsafe { RegCloseKey(key) };
    if rc != ERROR_SUCCESS {
        return Err(format!("the DisplayName value could not be written: error {}", rc.0));
    }
    Ok(format!("wrote HKCU\\{} DisplayName = \"{}\"", key_path(), toast::DISPLAY_NAME))
}

/// Remove the key again. Removing a key that is not there is not an error.
pub fn unregister() -> Result<String, String> {
    if let Some(f) = hook_file() {
        return match std::fs::remove_file(marker(&f)) {
            Ok(()) => Ok("test hook: removed the marker".to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok("it was not registered".to_string()),
            Err(e) => Err(e.to_string()),
        };
    }
    let path = wide(&key_path());
    let rc = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr())) };
    if rc == ERROR_FILE_NOT_FOUND {
        return Ok("it was not registered".to_string());
    }
    if rc != ERROR_SUCCESS {
        return Err(format!("the registry key could not be removed: error {}", rc.0));
    }
    Ok(format!(r"removed HKCU\{}", key_path()))
}

fn windows_ticks(epoch_secs: i64) -> i64 {
    // 100 ns units since 1601-01-01
    epoch_secs * 10_000_000 + 116_444_736_000_000_000
}

fn show_now(t: &Toast, now_epoch: i64) -> Result<String, String> {
    // already initialised on this thread is fine; a different model on this thread is not our business here
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    let notifier =
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(toast::APP_ID)).map_err(|e| format!("Windows would not give a notifier: {e}"))?;
    // Windows may not list a new app id in its settings yet (the setting then cannot be read): that is not a refusal, so the toast is tried and Windows' own answer to it decides.
    let setting = notifier.Setting();
    if let Ok(s) = &setting
        && *s != NotificationSetting::Enabled
    {
        return Err(format!("Windows has notifications switched off for this: {}", setting_word(*s)));
    }
    let doc = XmlDocument::new().map_err(|e| e.to_string())?;
    doc.LoadXml(&HSTRING::from(toast::xml(t))).map_err(|e| format!("the toast text was refused: {e}"))?;
    let note = ToastNotification::CreateToastNotification(&doc).map_err(|e| e.to_string())?;
    note.SetTag(&HSTRING::from(t.tag.as_str())).map_err(|e| e.to_string())?;
    note.SetGroup(&HSTRING::from(t.group.as_str())).map_err(|e| e.to_string())?;
    if let Some(minutes) = t.expires_minutes {
        let when = PropertyValue::CreateDateTime(DateTime { UniversalTime: windows_ticks(now_epoch + i64::from(minutes) * 60) })
            .and_then(|v| windows::core::Interface::cast::<IReference<DateTime>>(&v))
            .map_err(|e| e.to_string())?;
        note.SetExpirationTime(&when).map_err(|e| e.to_string())?;
    }
    notifier.Show(&note).map_err(|e| format!("Windows refused the toast: {e}"))?;
    Ok(match setting {
        Ok(_) => "handed to Windows".to_string(),
        Err(e) => format!("handed to Windows (its notification setting for this app could not be read yet: {e})"),
    })
}

fn setting_word(s: NotificationSetting) -> &'static str {
    match s {
        NotificationSetting::Enabled => "enabled",
        NotificationSetting::DisabledForApplication => "turned off for this app in Settings > System > Notifications",
        NotificationSetting::DisabledForUser => "turned off for your account",
        NotificationSetting::DisabledByGroupPolicy => "turned off by group policy",
        NotificationSetting::DisabledByManifest => "turned off by the app's manifest",
        _ => "not known",
    }
}

/// What Windows says about notifications for this app id, for `notify` to report. `Err` when it could not be asked.
pub fn setting() -> Result<String, String> {
    if hook_file().is_some() {
        return Ok("enabled (test hook)".to_string());
    }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        let r = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(toast::APP_ID))
            .and_then(|n| n.Setting())
            .map(|s| setting_word(s).to_string())
            .map_err(|e| e.to_string());
        let _ = tx.send(r);
    });
    rx.recv_timeout(SHOW_LIMIT).unwrap_or_else(|_| Err("Windows did not answer in time".to_string()))
}

/// Deliver one toast. Never shows anything when the app id is not registered.
pub fn deliver(t: &Toast, now_epoch: i64) -> Delivery {
    match registered() {
        Ok(true) => {}
        Ok(false) => return Delivery::NotSetUp,
        Err(e) => return Delivery::Failed(e),
    }
    if let Some(f) = hook_file() {
        if std::env::var_os(HOOK_FAIL).is_some() {
            return Delivery::Failed("test hook: delivery made to fail".to_string());
        }
        let line = toast::describe(t).to_string();
        return match std::fs::OpenOptions::new().create(true).append(true).open(&f).and_then(|mut h| writeln!(h, "{line}")) {
            Ok(()) => Delivery::Sent(format!("test hook: appended to {}", f.display())),
            Err(e) => Delivery::Failed(e.to_string()),
        };
    }
    let (tx, rx) = mpsc::channel();
    let owned = t.clone();
    std::thread::spawn(move || {
        let _ = tx.send(show_now(&owned, now_epoch));
    });
    match rx.recv_timeout(SHOW_LIMIT) {
        Ok(Ok(how)) => Delivery::Sent(how),
        Ok(Err(e)) => Delivery::Failed(e),
        Err(_) => Delivery::Failed("Windows did not take the toast in time".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jbod_core::notify::Issue;
    use jbod_core::types::Code;

    /// Windows' own XML parser must accept every toast the core composes, hostile text included. Parsing shows nothing and touches nothing.
    #[test]
    fn windows_accepts_the_xml_of_every_kind_of_toast() {
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        let hostile = Issue::new(Code::CounterRose, "warn", "x", "</text><b a='1'>&\"", "id", "five < six & \"seven\" 'eight' \u{7}\u{1f600}", None);
        let stale = Issue::new(Code::SmartStale, "warn", "x", "B", "idb", "reading is old", None);
        let cases = [
            toast::compose(std::slice::from_ref(&hostile), &[]),
            toast::compose(&[hostile.clone(), stale.clone()], &[]),
            toast::compose(&[], &[stale.clone(), hostile.clone(), stale]),
            Some(toast::test_toast()),
        ];
        for t in cases.into_iter().flatten() {
            let doc = XmlDocument::new().unwrap();
            doc.LoadXml(&HSTRING::from(toast::xml(&t))).unwrap_or_else(|e| panic!("{e}: {}", toast::xml(&t)));
            let texts = doc.GetElementsByTagName(&HSTRING::from("text")).unwrap().Length().unwrap();
            assert_eq!(texts as usize, 1 + t.lines.len(), "{}", toast::xml(&t));
        }
    }

    #[test]
    fn the_expiry_is_counted_from_the_unix_epoch_in_windows_ticks() {
        assert_eq!(windows_ticks(0), 116_444_736_000_000_000);
        assert_eq!(windows_ticks(1), 116_444_736_010_000_000);
    }
}
