//! Real Windows toasts, adapted from the toast channel in jbod-suite-rs. Toasts use the Reminder scenario (they stay on screen until answered)
//! and carry Taken / Snooze / Skip buttons whose arguments come back through `Activated` while the app runs.
use crate::engine::{GROUP, Notifier, Toast};
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{NotificationSetting, ToastActivatedEventArgs, ToastNotification, ToastNotificationManager, ToastNotifier};
use windows::Win32::Foundation::{ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegSetValueExW};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::{HSTRING, IInspectable, Interface, PCWSTR};

pub const APP_ID: &str = "HealthSuite.Meds";
pub const DISPLAY_NAME: &str = "Medications";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn set_sz(key: HKEY, name: &str, value: &str) -> WIN32_ERROR {
    let n = wide(name);
    let bytes: Vec<u8> = wide(value).iter().flat_map(|c| c.to_le_bytes()).collect();
    unsafe { RegSetValueExW(key, PCWSTR(n.as_ptr()), None, REG_SZ, Some(&bytes)) }
}

/// Names the app for Windows: `HKCU\Software\Classes\AppUserModelId\HealthSuite.Meds`, DisplayName "Medications". Per user, no admin.
/// Without it Windows shows no toast for an app that is not installed from the Store.
pub fn register() -> Result<(), String> {
    let path = wide(&format!(r"Software\Classes\AppUserModelId\{APP_ID}"));
    let mut key = HKEY::default();
    let rc =
        unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None) };
    if rc != ERROR_SUCCESS {
        return Err(format!("the app name for notifications could not be registered: error {}", rc.0));
    }
    let rc = set_sz(key, "DisplayName", DISPLAY_NAME);
    let _ = unsafe { RegCloseKey(key) };
    if rc != ERROR_SUCCESS {
        return Err(format!("the app name for notifications could not be written: error {}", rc.0));
    }
    Ok(())
}

fn esc(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .map(|c| match c {
            '&' => "&amp;".to_string(),
            '<' => "&lt;".to_string(),
            '>' => "&gt;".to_string(),
            '"' => "&quot;".to_string(),
            '\'' => "&apos;".to_string(),
            c => c.to_string(),
        })
        .collect()
}

/// The toast XML. Reminder scenario: Windows keeps it on screen until a button or the close box is used.
pub fn xml(t: &Toast) -> String {
    let mut s = format!("<toast scenario=\"reminder\" launch=\"{}\"><visual><binding template=\"ToastGeneric\"><text>{}</text>", esc(&t.launch), esc(&t.title));
    // Windows shows at most three text lines; the rest joins the last one
    let mut lines = t.lines.clone();
    if lines.len() > 2 {
        let rest = lines.split_off(1).join("\n");
        lines.push(rest);
    }
    for l in &lines {
        s.push_str(&format!("<text>{}</text>", esc(l)));
    }
    s.push_str("</binding></visual><actions>");
    for (label, arg) in t.buttons.iter().take(5) {
        s.push_str(&format!("<action content=\"{}\" arguments=\"{}\" activationType=\"foreground\"/>", esc(label), esc(arg)));
    }
    s.push_str("</actions></toast>");
    s
}

/// Sets up the Windows Runtime on the calling thread (multithreaded). Harmless if it already is.
pub fn init_thread() {
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
}

pub struct WinToasts {
    /// Set once the app name is registered. The notifier itself is made fresh on each call: one made on the window's thread
    /// cannot be used from the reminder thread ("interface marshalled for a different thread").
    ready: bool,
    activations: Sender<String>,
    live: HashMap<String, ToastNotification>,
    pub problem: Option<String>,
}

// Only per-call WinRT objects and finished toasts are held here; no notifier is kept across threads.
unsafe impl Send for WinToasts {}

fn notifier() -> windows::core::Result<ToastNotifier> {
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))
}

impl WinToasts {
    /// Leaves COM alone: the window's thread must stay free for the window's own (single-threaded) setup.
    pub fn new(activations: Sender<String>) -> WinToasts {
        let mut w = WinToasts { ready: false, activations, live: HashMap::new(), problem: None };
        match register() {
            Ok(()) => w.ready = true,
            Err(e) => w.problem = Some(e),
        }
        w
    }

    fn why_blocked(&self) -> Option<String> {
        if let Some(p) = &self.problem {
            return Some(format!("Reminders cannot appear as Windows notifications: {p}"));
        }
        if !self.ready {
            return None;
        }
        match notifier().and_then(|n| n.Setting()) {
            Ok(NotificationSetting::Enabled) | Err(_) => None,
            Ok(NotificationSetting::DisabledForApplication) => {
                Some("Windows notifications are off for Medications. Reminders show only in this window.".into())
            }
            Ok(_) => Some("Windows notifications are off. Reminders show only in this window.".into()),
        }
    }
}

impl Notifier for WinToasts {
    fn show(&mut self, t: &Toast) {
        if !self.ready {
            return;
        }
        let built = (|| -> windows::core::Result<ToastNotification> {
            let doc = XmlDocument::new()?;
            doc.LoadXml(&HSTRING::from(xml(t)))?;
            let note = ToastNotification::CreateToastNotification(&doc)?;
            note.SetTag(&HSTRING::from(t.tag.as_str()))?;
            note.SetGroup(&HSTRING::from(GROUP))?;
            let tx = self.activations.clone();
            note.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(move |_, args| {
                if let Some(a) = args.as_ref().and_then(|a| a.cast::<ToastActivatedEventArgs>().ok()) {
                    let _ = tx.send(a.Arguments().map(|s| s.to_string()).unwrap_or_default());
                }
                Ok(())
            }))?;
            notifier()?.Show(&note)?;
            Ok(note)
        })();
        match built {
            Ok(note) => {
                self.live.insert(t.tag.clone(), note);
                self.problem = None;
            }
            Err(e) => self.problem = Some(e.message()),
        }
    }

    fn blocked(&self) -> Option<String> {
        self.why_blocked()
    }

    fn remove(&mut self, tag: &str) {
        self.live.remove(tag);
        if let Ok(h) = ToastNotificationManager::History() {
            let _ = h.RemoveGroupedTagWithId(&HSTRING::from(tag), &HSTRING::from(GROUP), &HSTRING::from(APP_ID));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows' own XML parser accepts every toast, hostile names included. Parsing shows nothing.
    #[test]
    fn windows_accepts_the_toast_xml_even_with_odd_names() {
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        let t = Toast {
            tag: "m1".into(),
            title: "</text><b a='1'>& \"Med\" \u{7}".into(),
            lines: vec!["5 < 6 & 7".into(), "note one".into(), "note two".into()],
            buttons: vec![("Taken".into(), "taken:1:2".into()), ("Snooze 10 min".into(), "snooze:1".into()), ("Skip".into(), "skip:1:2".into())],
            launch: "open".into(),
        };
        let doc = XmlDocument::new().unwrap();
        doc.LoadXml(&HSTRING::from(xml(&t))).unwrap_or_else(|e| panic!("{e}: {}", xml(&t)));
        assert_eq!(doc.GetElementsByTagName(&HSTRING::from("text")).unwrap().Length().unwrap(), 3);
        assert_eq!(doc.GetElementsByTagName(&HSTRING::from("action")).unwrap().Length().unwrap(), 3);
        assert!(xml(&t).starts_with("<toast scenario=\"reminder\""));
    }
}
