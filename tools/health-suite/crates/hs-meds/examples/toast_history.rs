//! Lists this app's toasts in the notification center (tag and first text). `cargo run --example toast_history [clear]`
use windows::UI::Notifications::ToastNotificationManager;
use windows::core::HSTRING;

fn main() {
    if std::env::args().nth(1).as_deref() == Some("clear") {
        ToastNotificationManager::History().unwrap().ClearWithId(&HSTRING::from(hs_meds::shell::toast::APP_ID)).unwrap();
    }
    let list = ToastNotificationManager::History().unwrap().GetHistoryWithId(&HSTRING::from(hs_meds::shell::toast::APP_ID)).unwrap();
    println!("{} toast(s)", list.Size().unwrap());
    for t in list {
        let text = t.Content().ok().and_then(|d| d.GetXml().ok()).map(|x| x.to_string()).unwrap_or_default();
        println!("tag={} {}", t.Tag().unwrap_or_default(), text.chars().take(400).collect::<String>());
    }
}
