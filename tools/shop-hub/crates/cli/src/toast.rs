//! Windows toasts for new alerts, ported from inbox-ledger's toast channel.
//!
//! Nothing is shown until `shop toasts register` writes one per-user registry value (no admin):
//! `HKCU\Software\Classes\AppUserModelId\ShopHub.Shop`, `DisplayName = "shop-hub"`. Windows needs
//! it before an unpackaged program's toasts appear. `shop toasts unregister` removes exactly that
//! value, and the key only when nothing else is left in it. Without registration, `shop check`
//! prints the alerts instead.
//!
//! Test hook: with `SHOP_HUB_TOAST_FILE` set, nothing touches Windows or the registry. A toast is
//! appended to that file as one line of JSON, and "registered" is the existence of
//! `<file>.registered`.

use std::io::Write;
use std::path::{Path, PathBuf};

use shop_core::model::Alert;
use shop_core::valid::shorten;

pub const APP_ID: &str = "ShopHub.Shop";
pub const DISPLAY_NAME: &str = "shop-hub";
pub const HOOK_FILE: &str = "SHOP_HUB_TOAST_FILE";
/// Longest line shown in a toast.
const MAX_LINE: usize = 160;

/// One toast: a title and up to two lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub title: String,
    pub lines: Vec<String>,
}

/// What happened to a toast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Delivery {
    Sent(String),
    NotSetUp,
    Failed(String),
}

/// Where toasts go. [`System`] is Windows (or the test hook); tests may pass their own.
pub trait Notifier {
    fn registered(&self) -> Result<bool, String>;
    fn show(&self, t: &Toast) -> Delivery;
}

/// The registry key's path under HKCU.
pub fn key_path() -> String {
    format!(r"Software\Classes\AppUserModelId\{APP_ID}")
}

/// The toast for a batch of new alerts: one alert shows its own title and text; several show
/// how many, the first two titles, and where to see the rest.
pub fn for_alerts(alerts: &[Alert]) -> Option<Toast> {
    match alerts {
        [] => None,
        [one] => Some(Toast { title: shorten(&one.title, MAX_LINE), lines: vec![shorten(&one.body, MAX_LINE)] }),
        many => {
            let mut lines: Vec<String> = many.iter().take(2).map(|a| shorten(&a.title, MAX_LINE)).collect();
            if many.len() > 2 {
                if let Some(last) = lines.last_mut() {
                    *last = shorten(&format!("{last} (and {} more: shop alerts)", many.len() - 2), MAX_LINE);
                }
            }
            Some(Toast { title: format!("shop-hub: {} new alerts", many.len()), lines })
        }
    }
}

fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            c if c.is_control() => o.push(' '),
            c => o.push(c),
        }
    }
    o
}

/// The toast as Windows' XML. Every piece of text is escaped: alert text comes from stores.
pub fn xml(t: &Toast) -> String {
    let mut o = String::from("<toast><visual><binding template=\"ToastGeneric\">");
    o.push_str(&format!("<text>{}</text>", escape(&t.title)));
    for l in t.lines.iter().take(2) {
        o.push_str(&format!("<text>{}</text>", escape(l)));
    }
    o.push_str("</binding></visual></toast>");
    o
}

fn hook_file() -> Option<PathBuf> {
    std::env::var_os(HOOK_FILE).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn marker(f: &Path) -> PathBuf {
    let mut s = f.as_os_str().to_os_string();
    s.push(".registered");
    PathBuf::from(s)
}

/// Windows toasts, or the test hook when `SHOP_HUB_TOAST_FILE` is set.
#[derive(Debug, Clone, Copy, Default)]
pub struct System;

impl Notifier for System {
    fn registered(&self) -> Result<bool, String> {
        registered()
    }

    fn show(&self, t: &Toast) -> Delivery {
        match registered() {
            Ok(true) => {}
            Ok(false) => return Delivery::NotSetUp,
            Err(e) => return Delivery::Failed(e),
        }
        if let Some(f) = hook_file() {
            let line = serde_json::json!({ "title": t.title, "lines": t.lines }).to_string();
            return match std::fs::OpenOptions::new().create(true).append(true).open(&f).and_then(|mut h| writeln!(h, "{line}")) {
                Ok(()) => Delivery::Sent("test hook".into()),
                Err(e) => Delivery::Failed(e.to_string()),
            };
        }
        sys::show(&xml(t))
    }
}

/// Whether the registry value is there (toasts can be shown).
pub fn registered() -> Result<bool, String> {
    if let Some(f) = hook_file() {
        return Ok(marker(&f).exists());
    }
    sys::registered()
}

/// Writes `HKCU\Software\Classes\AppUserModelId\ShopHub.Shop` `DisplayName`. Only on the user's
/// own command.
pub fn register() -> Result<String, String> {
    if let Some(f) = hook_file() {
        std::fs::write(marker(&f), b"registered").map_err(|e| e.to_string())?;
        return Ok("test hook: registered".into());
    }
    sys::register()
}

/// Removes the `DisplayName` value `register` wrote, and the key when it is then empty.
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

#[cfg(windows)]
mod sys {
    use std::sync::mpsc;
    use std::time::Duration;

    use windows::core::{HSTRING, PCWSTR};
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager};
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegDeleteValueW, RegOpenKeyExW, RegQueryInfoKeyW, RegQueryValueExW,
        RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
    };
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

    use super::{key_path, Delivery, APP_ID, DISPLAY_NAME};

    const LIMIT: Duration = Duration::from_secs(20);
    const VALUE: &str = "DisplayName";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Opens the key, or `None` when it does not exist.
    fn open(access: windows::Win32::System::Registry::REG_SAM_FLAGS) -> Result<Option<HKEY>, String> {
        let path = wide(&key_path());
        let mut key = HKEY::default();
        let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()), None, access, &mut key) };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if rc != ERROR_SUCCESS {
            return Err(format!("the registry key could not be opened: error {}", rc.0));
        }
        Ok(Some(key))
    }

    pub fn registered() -> Result<bool, String> {
        let Some(key) = open(KEY_READ)? else { return Ok(false) };
        let name = wide(VALUE);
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
        let name = wide(VALUE);
        let bytes: Vec<u8> = wide(DISPLAY_NAME).iter().flat_map(|c| c.to_le_bytes()).collect();
        let rc = unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(&bytes)) };
        let _ = unsafe { RegCloseKey(key) };
        if rc != ERROR_SUCCESS {
            return Err(format!("the {VALUE} value could not be written: error {}", rc.0));
        }
        Ok(format!("wrote HKCU\\{} {VALUE} = \"{DISPLAY_NAME}\"", key_path()))
    }

    pub fn unregister() -> Result<String, String> {
        let Some(key) = open(KEY_READ | KEY_WRITE)? else { return Ok("it was not registered".into()) };
        let name = wide(VALUE);
        let rc = unsafe { RegDeleteValueW(key, PCWSTR(name.as_ptr())) };
        if rc != ERROR_SUCCESS && rc != ERROR_FILE_NOT_FOUND {
            let _ = unsafe { RegCloseKey(key) };
            return Err(format!("the {VALUE} value could not be removed: error {}", rc.0));
        }
        let (mut subkeys, mut values) = (0u32, 0u32);
        let info = unsafe {
            RegQueryInfoKeyW(key, None, None, None, Some(&mut subkeys), None, None, Some(&mut values), None, None, None, None)
        };
        let _ = unsafe { RegCloseKey(key) };
        let removed_value = format!(r"removed {VALUE} from HKCU\{}", key_path());
        if info != ERROR_SUCCESS || subkeys > 0 || values > 0 {
            return Ok(format!("{removed_value}; the key itself holds other entries, so it was left"));
        }
        let path = wide(&key_path());
        let rc = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr())) };
        if rc != ERROR_SUCCESS && rc != ERROR_FILE_NOT_FOUND {
            return Err(format!("{removed_value}, but the empty key could not be removed: error {}", rc.0));
        }
        Ok(format!(r"removed HKCU\{} (it held only what register wrote)", key_path()))
    }

    fn show_now(xml: &str) -> Result<String, String> {
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))
            .map_err(|e| format!("Windows would not give a notifier: {e}"))?;
        if let Ok(s) = notifier.Setting() {
            if s != NotificationSetting::Enabled {
                return Err("Windows has notifications switched off for shop-hub (Settings > System > Notifications)".into());
            }
        }
        let doc = XmlDocument::new().map_err(|e| e.to_string())?;
        doc.LoadXml(&HSTRING::from(xml)).map_err(|e| format!("the toast text was refused: {e}"))?;
        let note = ToastNotification::CreateToastNotification(&doc).map_err(|e| e.to_string())?;
        // A tag per run, so a second toast on the same day does not replace the first one.
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        note.SetTag(&HSTRING::from(format!("alerts-{secs}"))).map_err(|e| e.to_string())?;
        note.SetGroup(&HSTRING::from("alerts")).map_err(|e| e.to_string())?;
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
        use crate::toast::Toast;

        /// Windows' own parser accepts the XML, hostile text included. Parsing shows nothing.
        #[test]
        fn windows_accepts_the_toast_xml() {
            let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
            let t = Toast { title: "</text><b a='1'>&\"".into(), lines: vec!["five < six & \u{7}\u{1f600}".into(), "x".into()] };
            let doc = XmlDocument::new().unwrap();
            doc.LoadXml(&HSTRING::from(crate::toast::xml(&t))).unwrap();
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

#[cfg(test)]
mod tests {
    use super::*;
    use shop_core::model::AlertKind;

    fn alert(title: &str) -> Alert {
        Alert { id: 1, kind: AlertKind::PriceDrop, at: 0, title: title.into(), body: "body text".into(), key: title.into(), url: None, seen: false }
    }

    #[test]
    fn one_alert_shows_itself_many_show_a_count() {
        assert_eq!(for_alerts(&[]), None);
        let one = for_alerts(&[alert("A dropped to $40.00")]).unwrap();
        assert_eq!(one, Toast { title: "A dropped to $40.00".into(), lines: vec!["body text".into()] });
        let many = for_alerts(&[alert("A"), alert("B"), alert("C"), alert("D")]).unwrap();
        assert_eq!(many.title, "shop-hub: 4 new alerts");
        assert_eq!(many.lines, vec!["A".to_string(), "B (and 2 more: shop alerts)".to_string()]);
    }

    #[test]
    fn xml_escapes_store_text() {
        let x = xml(&Toast { title: "<script>&".into(), lines: vec!["a\u{7}'b\"".into()] });
        assert_eq!(x, "<toast><visual><binding template=\"ToastGeneric\"><text>&lt;script&gt;&amp;</text><text>a &apos;b&quot;</text></binding></visual></toast>");
    }

    #[test]
    fn key_path_is_the_app_user_model_id() {
        assert_eq!(key_path(), r"Software\Classes\AppUserModelId\ShopHub.Shop");
    }
}
