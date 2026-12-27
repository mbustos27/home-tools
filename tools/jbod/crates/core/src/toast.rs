//! What a toast says, and the XML Windows is given for it. Pure: choosing words and escaping them. Delivering is `jbod_sys::toast`.
//!
//! One toast per run at most. A tier 1 toast wins the run; a digest that is due waits for the next run (it is not marked as told, so the planner offers it again).
//! The words lead with the drive's name, then the fact as the finding states it (it carries its own numbers), then the command a person would type next.
use crate::notify::Issue;

/// The name Windows files this program's toasts under. It is registered by `jbod notify --register`; until then nothing is sent.
pub const APP_ID: &str = "JbodSuite.Watch";
pub const DISPLAY_NAME: &str = "JBOD suite";
/// How long a digest toast stays in the Action Center, so an old digest does not sit there for days.
pub const DIGEST_EXPIRES_MINUTES: u32 = 12 * 60;
/// A toast shows a title and two lines of body.
const BODY_LINES: usize = 2;
const MAX_LINE: usize = 160;

#[derive(Debug, Clone, PartialEq)]
pub struct Toast {
    pub title: String,
    pub lines: Vec<String>,
    /// A repeat replaces the earlier toast with the same tag and group instead of stacking.
    pub tag: String,
    pub group: String,
    /// Tier 1: stays on screen until it is dismissed.
    pub reminder: bool,
    pub expires_minutes: Option<u32>,
    /// Every finding this toast covers: marked as told when it is delivered, and only then.
    pub keys: Vec<String>,
    pub digest: bool,
}

fn clip(text: &str) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= MAX_LINE {
        return flat;
    }
    let cut: String = flat.chars().take(MAX_LINE - 1).collect();
    format!("{}…", cut.trim_end())
}

fn drive_names(issues: &[Issue]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for i in issues {
        let n = if i.drive.is_empty() { DISPLAY_NAME.to_string() } else { i.drive.clone() };
        if !names.contains(&n) {
            names.push(n);
        }
    }
    names
}

fn title_for(issues: &[Issue]) -> String {
    let names = drive_names(issues);
    match names.len() {
        1 => names[0].clone(),
        2 => format!("{} and {}", names[0], names[1]),
        n => format!("{}, {} and {} more", names[0], names[1], n - 2),
    }
}

fn line_for(issue: &Issue, with_name: bool) -> String {
    if with_name && !issue.drive.is_empty() { clip(&format!("{}: {}", issue.drive, issue.text)) } else { clip(&issue.text) }
}

/// The one command that follows. A single finding that can be acknowledged names its id; anything else points at `status`.
fn action_line(issues: &[Issue]) -> String {
    match issues {
        [one] if one.can_be_acknowledged() => format!("jbod ack {} stops reminders; jbod status shows all", one.id),
        _ => "jbod status shows everything".to_string(),
    }
}

/// The toast for this run, or `None` when nothing is to be told. `to_toast` are the tier 1 findings the planner says are due, `digest` the tier 2 ones.
pub fn compose(to_toast: &[Issue], digest: &[Issue]) -> Option<Toast> {
    if !to_toast.is_empty() {
        let single = to_toast.len() == 1;
        let mut lines = vec![if single { line_for(&to_toast[0], false) } else { line_for(&to_toast[0], true) }];
        if single {
            lines.push(action_line(to_toast));
        } else {
            lines.push(format!("+{} more. {}", to_toast.len() - 1, action_line(to_toast)));
        }
        debug_assert!(lines.len() <= BODY_LINES);
        return Some(Toast {
            title: title_for(to_toast),
            lines,
            tag: "needs-attention".to_string(),
            group: "jbod".to_string(),
            reminder: true,
            expires_minutes: None,
            keys: to_toast.iter().map(|i| i.key.clone()).collect(),
            digest: false,
        });
    }
    if !digest.is_empty() {
        let lines = if digest.len() == 1 {
            vec![line_for(&digest[0], false), action_line(digest)]
        } else {
            vec![
                format!("{} / {}", line_for(&digest[0], true), line_for(&digest[1], true)).chars().take(MAX_LINE).collect::<String>(),
                if digest.len() > 2 { format!("+{} more. {}", digest.len() - 2, action_line(digest)) } else { action_line(digest) },
            ]
        };
        return Some(Toast {
            title: format!("{} to look at: {}", digest.len(), title_for(digest)),
            lines,
            tag: "digest".to_string(),
            group: "jbod".to_string(),
            reminder: false,
            expires_minutes: Some(DIGEST_EXPIRES_MINUTES),
            keys: digest.iter().map(|i| i.key.clone()).collect(),
            digest: true,
        });
    }
    None
}

/// The toast `jbod notify --test` shows: it says what it is and that it covers no finding.
pub fn test_toast() -> Toast {
    Toast {
        title: DISPLAY_NAME.to_string(),
        lines: vec!["Test toast from jbod notify --test.".to_string(), "It covers no finding and nothing was recorded.".to_string()],
        tag: "test".to_string(),
        group: "jbod".to_string(),
        reminder: false,
        expires_minutes: Some(10),
        keys: Vec::new(),
        digest: false,
    }
}

fn escape(text: &str) -> String {
    let mut o = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            // XML 1.0 cannot carry most control characters at all
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => o.push(c),
        }
    }
    o
}

/// The toast as the XML `ToastNotification` takes. A reminder gets one button that dismisses it by itself (a system action: nothing calls back into this program).
pub fn xml(t: &Toast) -> String {
    let mut o = String::new();
    o.push_str(if t.reminder { "<toast scenario=\"reminder\">" } else { "<toast>" });
    o.push_str("<visual><binding template=\"ToastGeneric\">");
    o.push_str(&format!("<text>{}</text>", escape(&t.title)));
    for l in t.lines.iter().take(BODY_LINES) {
        o.push_str(&format!("<text>{}</text>", escape(l)));
    }
    o.push_str("</binding></visual>");
    if t.digest {
        o.push_str("<audio silent=\"true\"/>");
    }
    if t.reminder {
        o.push_str("<actions><action content=\"Dismiss\" arguments=\"dismiss\" activationType=\"system\"/></actions>");
    }
    o.push_str("</toast>");
    o
}

/// One line of JSON for the test hook (`JBOD_TOAST_FILE`): what would have been shown.
pub fn describe(t: &Toast) -> serde_json::Value {
    serde_json::json!({
        "title": t.title,
        "lines": t.lines,
        "tag": t.tag,
        "group": t.group,
        "reminder": t.reminder,
        "expiresMinutes": t.expires_minutes,
        "keys": t.keys,
        "digest": t.digest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Code;

    fn issue(code: Code, level: &str, drive: &str, text: &str) -> Issue {
        Issue::new(code, level, "x", drive, &format!("id-{drive}"), text, None)
    }

    #[test]
    fn a_tier_two_finding_is_not_a_toast_and_nothing_is_nothing() {
        assert!(compose(&[], &[]).is_none());
    }

    #[test]
    fn one_finding_leads_with_the_drive_then_the_fact_then_the_command() {
        let i = issue(Code::CounterRose, "warn", "Media (E:)", "reallocated sectors rose from 8 to 12");
        let t = compose(std::slice::from_ref(&i), &[]).unwrap();
        assert_eq!(t.title, "Media (E:)");
        assert_eq!(t.lines[0], "reallocated sectors rose from 8 to 12");
        assert!(t.lines[1].contains(&format!("jbod ack {}", i.id)), "{:?}", t.lines);
        assert!(t.reminder && !t.digest && t.expires_minutes.is_none());
        assert_eq!(t.keys, vec![i.key]);
    }

    #[test]
    fn a_failure_cannot_be_acknowledged_so_its_toast_does_not_offer_it() {
        let i = issue(Code::StorageTrouble, "fail", "Media (E:)", "the disk reported a bad block");
        let t = compose(&[i], &[]).unwrap();
        assert!(!t.lines[1].contains("jbod ack"), "{:?}", t.lines);
        assert!(t.lines[1].contains("jbod status"));
    }

    #[test]
    fn several_findings_are_one_toast_that_counts_the_rest_and_covers_them_all() {
        let a = issue(Code::CounterRose, "warn", "A", "a rose");
        let b = issue(Code::CounterRose, "warn", "B", "b rose");
        let c = issue(Code::CounterRose, "warn", "C", "c rose");
        let t = compose(&[a.clone(), b.clone(), c.clone()], &[]).unwrap();
        assert_eq!(t.title, "A, B and 1 more");
        assert_eq!(t.lines[0], "A: a rose");
        assert!(t.lines[1].starts_with("+2 more."), "{:?}", t.lines);
        assert_eq!(t.keys.len(), 3, "a finding counted as 'more' is still told");
    }

    #[test]
    fn a_tier_one_toast_takes_the_run_and_the_digest_waits() {
        let a = issue(Code::CounterRose, "warn", "A", "a rose");
        let d = issue(Code::SmartStale, "warn", "B", "reading is old");
        let t = compose(std::slice::from_ref(&a), std::slice::from_ref(&d)).unwrap();
        assert!(!t.digest);
        assert!(!t.keys.contains(&d.key), "the digest finding is not marked as told");
    }

    #[test]
    fn a_digest_is_quiet_expires_and_says_how_many() {
        let a = issue(Code::SmartStale, "warn", "A", "reading is old");
        let b = issue(Code::SmartStale, "warn", "B", "reading is old");
        let c = issue(Code::SmartStale, "warn", "C", "reading is old");
        let t = compose(&[], &[a, b, c]).unwrap();
        assert!(t.digest && !t.reminder);
        assert_eq!(t.expires_minutes, Some(DIGEST_EXPIRES_MINUTES));
        assert!(t.title.starts_with("3 to look at"), "{}", t.title);
        assert!(t.lines[1].starts_with("+1 more."), "{:?}", t.lines);
        let x = xml(&t);
        assert!(x.contains("<audio silent=\"true\"/>") && !x.contains("scenario"), "{x}");
    }

    #[test]
    fn text_is_escaped_so_a_drive_name_cannot_become_markup() {
        let i = issue(Code::CounterRose, "warn", "</text><x a=\"1\">&", "five < six & \"seven\"\u{7}");
        let x = xml(&compose(&[i], &[]).unwrap());
        assert!(!x.contains("<x a"), "{x}");
        assert!(x.contains("&lt;/text&gt;&lt;x a=&quot;1&quot;&gt;&amp;"), "{x}");
        assert!(x.contains("five &lt; six &amp; &quot;seven&quot;"), "{x}");
        assert!(!x.contains('\u{7}'));
        assert_eq!(x.matches("<text>").count(), 3, "a title and two lines");
    }

    #[test]
    fn a_reminder_has_its_own_dismiss_button_and_no_callback() {
        let i = issue(Code::CounterRose, "warn", "A", "a rose");
        let x = xml(&compose(&[i], &[]).unwrap());
        assert!(x.starts_with("<toast scenario=\"reminder\">"), "{x}");
        assert!(x.contains("activationType=\"system\""), "{x}");
        assert!(!x.contains("protocol") && !x.contains("foreground") && !x.contains("background"));
    }

    #[test]
    fn a_long_finding_is_cut_to_one_line_with_an_ellipsis() {
        let long = "word ".repeat(100);
        let i = issue(Code::CounterRose, "warn", "A", &long);
        let t = compose(&[i], &[]).unwrap();
        assert!(t.lines[0].chars().count() <= MAX_LINE && t.lines[0].ends_with('…'), "{}", t.lines[0]);
    }

    #[test]
    fn the_test_toast_covers_nothing() {
        let t = test_toast();
        assert!(t.keys.is_empty() && !t.reminder);
    }

    #[test]
    fn the_app_id_is_short_enough_for_windows() {
        assert!(APP_ID.len() <= 129 && !APP_ID.contains(' '));
    }
}
