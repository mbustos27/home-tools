use super::*;
use jiff::civil::{date, time};

/// A stand-in for the Windows cipher: XOR with a key byte plus a check byte, enough to prove the plain text never reaches the file.
pub struct Fake(pub u8);

impl Sealer for Fake {
    fn seal(&self, plain: &[u8], aad: &str) -> Result<Vec<u8>, String> {
        let mut v = vec![self.0 ^ aad.len() as u8];
        v.extend(plain.iter().map(|b| b ^ self.0));
        Ok(v)
    }
    fn open(&self, sealed: &[u8], aad: &str) -> Result<Vec<u8>, String> {
        match sealed.split_first() {
            Some((&k, rest)) if k == self.0 ^ aad.len() as u8 => Ok(rest.iter().map(|b| b ^ self.0).collect()),
            _ => Err("bad key".into()),
        }
    }
}

fn det(what: &str, place: &str) -> Details {
    Details { what: what.into(), place: place.into(), notes: String::new() }
}

#[test]
fn appointments_list_soonest_first_and_past_ones_drop_off_upcoming() {
    let s = ApptStore::open_in_memory(Fake(7)).unwrap();
    s.add(date(2026, 12, 22).at(9, 0, 0, 0), 30, &det("Lab work", "")).unwrap();
    s.add(date(2026, 12, 20).at(15, 30, 0, 0), 30, &det("Dermatology", "Building B")).unwrap();
    s.add(date(2026, 12, 1).at(10, 0, 0, 0), 30, &det("Old visit", "")).unwrap();
    let now = date(2026, 12, 16).at(17, 57, 0, 0);
    let up: Vec<_> = s.upcoming(now).unwrap().into_iter().map(|a| a.details.what).collect();
    assert_eq!(up, ["Dermatology", "Lab work"]);
    assert_eq!(s.all().unwrap().len(), 3);
    // a visit in progress still counts as upcoming until it ends
    let during = date(2026, 12, 20).at(15, 45, 0, 0);
    assert_eq!(s.upcoming(during).unwrap()[0].details.what, "Dermatology");
}

#[test]
fn removing_hides_it_and_an_unknown_number_says_so() {
    let s = ApptStore::open_in_memory(Fake(7)).unwrap();
    let id = s.add(date(2026, 12, 20).at(15, 30, 0, 0), 30, &det("Dermatology", "")).unwrap();
    assert_eq!(s.remove(id).unwrap().details.what, "Dermatology");
    assert!(s.all().unwrap().is_empty());
    assert_eq!(s.remove(id).unwrap_err().to_string(), format!("No appointment with number {id}."));
}

#[test]
fn details_are_not_in_the_file_as_plain_text_and_another_key_is_refused() {
    let dir = std::env::temp_dir().join(format!("hs-appts-{}", std::process::id()));
    let path = dir.join("appts.db");
    let _ = std::fs::remove_file(&path);
    {
        let s = ApptStore::open(&path, Fake(7)).unwrap();
        s.add(date(2026, 12, 20).at(15, 30, 0, 0), 30, &det("Dermatology", "Building B")).unwrap();
    }
    let bytes = std::fs::read(&path).unwrap();
    assert!(!bytes.windows(11).any(|w| w == b"Dermatology"));
    assert!(matches!(ApptStore::open(&path, Fake(9)), Err(ApptError::WrongKey)));
    assert_eq!(ApptStore::open(&path, Fake(7)).unwrap().all().unwrap()[0].details.place, "Building B");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_time_forms_people_type_land_on_the_same_time() {
    for s in ["3:30 pm", "3:30PM", "330p", "3:30 P.M.", "15:30"] {
        assert_eq!(parse::parse_time(s), Ok(time(15, 30, 0, 0)), "{s}");
    }
    assert_eq!(parse::parse_time("noon"), Ok(time(12, 0, 0, 0)));
    assert_eq!(parse::parse_time("12:15am"), Ok(time(0, 15, 0, 0)));
    assert_eq!(parse::parse_time("3:30").unwrap_err().to_string(), "\"3:30\" has no AM or PM. Add AM or PM.");
    assert_eq!(parse::parse_time("13pm").unwrap_err().to_string(), "\"13pm\" is not a time. Enter a time like 3:30 PM.");
    assert_eq!(parse::fmt_time(time(0, 5, 0, 0)), "12:05 AM");
}

#[test]
fn a_date_without_a_year_means_the_next_one() {
    let today = date(2026, 12, 16);
    assert_eq!(parse::parse_date("12/20", today), Ok(date(2026, 12, 20)));
    assert_eq!(parse::parse_date("1/5", today), Ok(date(2027, 1, 5)));
    assert_eq!(parse::parse_date("12/16", today), Ok(today));
    assert_eq!(parse::parse_date("2027-02-03", today), Ok(date(2027, 2, 3)));
    assert_eq!(parse::parse_date("2/3/27", today), Ok(date(2027, 2, 3)));
    assert_eq!(parse::parse_date("Tomorrow", today), Ok(date(2026, 12, 17)));
    assert_eq!(parse::parse_date("2/30", today).unwrap_err().to_string(), "\"2/30\" is not a date. Enter a date like 12/20 or 2026-12-20.");
}

#[test]
fn the_ics_file_has_local_times_an_alarm_and_escaped_text() {
    let a = Appt {
        id: 4,
        start: date(2026, 12, 20).at(15, 30, 0, 0),
        minutes: 45,
        details: Details { what: "Dermatology, follow-up".into(), place: "Bldg B; 2nd floor".into(), notes: "Bring list\nof meds".into() },
    };
    let ics = ics::export(&[a], "20261217T015700Z");
    assert!(ics.contains("DTSTART:20261220T153000\r\n"), "{ics}");
    assert!(ics.contains("DTEND:20261220T161500\r\n"));
    assert!(ics.contains("SUMMARY:Dermatology\\, follow-up\r\n"));
    assert!(ics.contains("LOCATION:Bldg B\\; 2nd floor\r\n"));
    assert!(ics.contains("DESCRIPTION:Bring list\\nof meds\r\n"));
    assert!(ics.contains("TRIGGER:-PT1H\r\n"));
    assert!(ics.starts_with("BEGIN:VCALENDAR\r\n") && ics.ends_with("END:VCALENDAR\r\n"));
    // no zone suffix on local times
    assert!(!ics.contains("153000Z"));
}

#[test]
fn long_lines_fold_at_75_bytes_without_splitting_a_character() {
    let a = Appt { id: 1, start: date(2026, 12, 20).at(9, 0, 0, 0), minutes: 30, details: det(&"é".repeat(60), "") };
    let ics = ics::export(&[a], "20261217T015700Z");
    for line in ics.split("\r\n") {
        assert!(line.len() <= 75, "{line}");
    }
    let unfolded = ics.replace("\r\n ", "");
    assert!(unfolded.contains(&format!("SUMMARY:{}", "é".repeat(60))));
}

mod paste_tests {
    use crate::paste::{Found, read};
    use jiff::civil::{date, time};

    const TODAY: jiff::civil::Date = date(2026, 12, 16);

    #[test]
    fn a_labelled_confirmation_email_gives_every_field() {
        let mail = "Your appointment is confirmed\n\nFriday, January 9, 2027 at 3:30 PM (30 minutes)\n\nDepartment: Dermatology\nProvider: Dr. Ana Lee\nLocation:\n  Main Medical Offices, Building B, 2nd floor\n";
        assert_eq!(
            read(mail, TODAY),
            Found {
                date: Some(date(2027, 1, 9)),
                time: Some(time(15, 30, 0, 0)),
                minutes: Some(30),
                what: Some("Dermatology with Dr. Ana Lee".into()),
                place: Some("Main Medical Offices, Building B, 2nd floor".into()),
                candidates: vec![],
            }
        );
    }

    #[test]
    fn a_short_text_message_with_numbers_and_a_video_visit() {
        let sms = "Clinic reminder: video visit with Dr. Patel on 12/20 at 9:15am. Reply C to confirm.";
        let f = read(sms, TODAY);
        assert_eq!((f.date, f.time), (Some(date(2026, 12, 20)), Some(time(9, 15, 0, 0))));
        assert_eq!(f.what.as_deref(), Some("Video visit with Dr. Patel"));
        assert_eq!(f.place.as_deref(), Some("Video"));
        assert_eq!(f.minutes, None);
    }

    #[test]
    fn a_month_day_in_the_past_means_next_year_and_iso_dates_work() {
        assert_eq!(read("Lab: Dec. 1 at 8 AM", TODAY).date, Some(date(2027, 12, 1)));
        assert_eq!(read("2027-02-03 10:00 a.m.", TODAY).time, Some(time(10, 0, 0, 0)));
        assert_eq!(read("2027-02-03 10:00 a.m.", TODAY).date, Some(date(2027, 2, 3)));
        assert_eq!(read("noon-ish at 12 PM", TODAY).time, Some(time(12, 0, 0, 0)));
    }

    #[test]
    fn text_with_no_appointment_finds_nothing() {
        assert_eq!(read("Thanks for being a member. Visit myplan.example for more.", TODAY), Found::default());
        // a clock time with no AM/PM is not guessed
        assert_eq!(read("See you 12/20 at 3:30", TODAY).time, None);
    }

    const VISIT: &str = "Your appointment is confirmed\nSaturday, January 9, 2027 at 3:30 PM\nDepartment: Dermatology\n";
    const HEADERS: &str = "From: Clinic <noreply@example.com>\nSent: Friday, December 18, 2026 8:00 AM\nTo: Someone\nSubject: Appointment confirmed\n";

    fn when(text: &str) -> (Option<jiff::civil::Date>, Option<jiff::civil::Time>, usize) {
        let f = read(text, TODAY);
        (f.date, f.time, f.candidates.len())
    }

    #[test]
    fn dates_in_email_headers_are_not_the_visit() {
        let visit = (Some(date(2027, 1, 9)), Some(time(15, 30, 0, 0)), 0);
        let quoted: String = format!("{HEADERS}\n{VISIT}").lines().map(|l| format!("> {l}\n")).collect();
        let apple = "Begin forwarded message:\n\nFrom: Clinic\nSubject: Appointment\nDate: December 18, 2026 at 8:00 AM PST\nTo: Someone\n\n";
        for text in [
            format!("{HEADERS}\n{VISIT}"),
            format!("{VISIT}\n-----Original Message-----\n{HEADERS}\nThanks"),
            format!("See below\n\n---------- Forwarded message ---------\n{apple}{VISIT}"),
            quoted,
            format!("On Fri, Dec 18, 2026 at 8:00 AM Clinic <noreply@example.com> wrote:\n{VISIT}"),
            format!("{VISIT}\n> On Fri, Dec 18, 2026 at 8:00 AM Clinic\n> <noreply@example.com>\n> wrote:\n> Hello"),
            format!("Clinic <noreply@example.com>  Fri, Dec 18, 2026 at 8:00 AM\nTo: Someone\n{VISIT}"),
            // every header a paragraph of its own, or its value on the next line
            format!("From: Clinic\n\nDate: December 18, 2026 8:00 AM\n\nTo: Someone\n\n{VISIT}"),
            format!("From:\nClinic\nSent:\nDecember 18, 2026 8:00 AM\n\n{VISIT}"),
        ] {
            assert_eq!(when(&text), visit, "{text}");
        }
        assert_eq!(when(&format!("{HEADERS}\nThanks for being a member.")), (None, None, 0), "a header date alone is no visit");
    }

    #[test]
    fn a_visit_pages_own_date_and_time_labels_are_read() {
        let visit = (Some(date(2027, 1, 9)), Some(time(15, 30, 0, 0)), 0);
        let page = "Date: January 9, 2027\nTime: 3:30 PM\nDepartment: Dermatology\n";
        assert_eq!(when(page), visit);
        assert_eq!(when("Time: 3:30 PM\nDate: January 9, 2027\n"), visit);
        assert_eq!(when("Date: January 9, 2027\nFrom: 3:30 PM\nTo: 4:00 PM\n"), visit);
        assert_eq!(when(&format!("{HEADERS}\n{page}")), visit);
        assert_eq!(when(&format!("{HEADERS}{page}")), visit, "no blank line after the headers");
        assert_eq!(when(&format!("{page}\n{HEADERS}")), visit);
    }

    #[test]
    fn a_subject_date_counts_only_when_the_body_has_none() {
        let mail = |subject: &str, body: &str| format!("From: Clinic\nSent: December 18, 2026 8:00 AM\nSubject: {subject}\n\n{body}");
        let nine = Some(date(2027, 1, 9));
        assert_eq!(when(&mail("Appointment on 1/9 at 3:30 PM", "See you soon.")), (nine, Some(time(15, 30, 0, 0)), 0));
        assert_eq!(when(&mail("Appointment on 1/9", "Time: 3:30 PM")), (nine, Some(time(15, 30, 0, 0)), 0));
        assert_eq!(when(&mail("Reminder for 1/12 at 9 AM", VISIT)), (nine, Some(time(15, 30, 0, 0)), 0));
        // the subject's time is for the subject's date
        assert_eq!(when(&mail("Reminder for 1/12 at 9 AM", "Moved to January 9, 2027")), (nine, None, 0));
    }

    #[test]
    fn two_possible_visits_are_listed_each_with_its_own_time() {
        let c = |d: i8, h: i8, m: i8| crate::paste::Candidate { date: date(2027, 1, d), time: Some(time(h, m, 0, 0)), minutes: None };
        for text in [
            "Lab: January 9, 2027 at 3:30 PM\nFollow-up: January 12, 2027 at 9:00 AM",
            "Come at 3:30 PM on 1/9 and 9:00 AM on 1/12",
            "Date: 1/9\nTime: 3:30 PM\nDepartment: Lab\n\nDate: 1/12\nTime: 9:00 AM\nDepartment: Dermatology",
            "Time: 3:30 PM\nDate: 1/9\nTime: 9:00 AM\nDate: 1/12",
        ] {
            let f = read(text, TODAY);
            assert_eq!((f.date, f.time, f.what), (None, None, None), "{text}");
            assert_eq!(f.candidates, [c(9, 15, 30), c(12, 9, 0)], "{text}");
        }
        let f = read("Lab: 1/9 at 3:30 PM\nX-ray: 1/9 at 4:15 PM", TODAY);
        assert_eq!((f.date, f.time), (Some(date(2027, 1, 9)), None), "one day, two times");
        assert_eq!(f.candidates, [c(9, 15, 30), c(9, 16, 15)]);
        // a past date, or the same date again, is no second visit; a past visit keeps its own time
        assert_eq!(when("Last visit: November 3, 2026 at 2:00 PM\nNext visit: January 9, 2027"), (Some(date(2027, 1, 9)), None, 0));
        assert_eq!(when("January 9, 2027 at 3:30 PM\nSee you on January 9!"), (Some(date(2027, 1, 9)), Some(time(15, 30, 0, 0)), 0));
    }

    fn start_and_length(text: &str) -> (Option<jiff::civil::Time>, Option<u32>) {
        let f = read(text, TODAY);
        assert_eq!((f.date, f.candidates.len()), (Some(date(2027, 1, 9)), 0), "{text}");
        (f.time, f.minutes)
    }

    #[test]
    fn a_time_range_gives_the_start_and_the_length() {
        for (range, h, m, len) in [
            ("3:30 - 4:00 PM", 15, 30, 30),
            ("3:30 PM - 4:00 PM", 15, 30, 30),
            ("3:30-4 PM", 15, 30, 30),
            ("3-4pm", 15, 0, 60),
            ("from 11:30 to 12:15 PM", 11, 30, 45),
            ("11:30 AM \u{2013} 12:15 PM", 11, 30, 45),
            ("9:00 to 9:20 a.m.", 9, 0, 20),
            ("12:30 - 1:00 PM", 12, 30, 30),
        ] {
            let want = (Some(time(h, m, 0, 0)), Some(len));
            for text in [
                format!("January 9, 2027, {range}"),
                format!("{range}, January 9, 2027"),
                format!("1/9 {range}"),
                format!("Date: January 9, 2027\nTime: {range}\n"),
                format!("Time: {range}\nDate: January 9, 2027\n"),
            ] {
                assert_eq!(start_and_length(&text), want, "{text}");
            }
        }
        assert_eq!(start_and_length("January 9, 2027, 3:30 - 5:00 PM (45 minutes)").1, Some(45), "a stated length wins");
        // no start that makes sense: not found, and not the end time
        assert_eq!(start_and_length("January 9, 2027, 5 - 4 PM"), (None, None));
        // a day or a room before the dash is no hour
        for text in ["1/9 - 3:30 PM", "January 9 - 3:30 PM", "January 9 in Room 2 - 3:30 PM"] {
            assert_eq!(start_and_length(text), (Some(time(15, 30, 0, 0)), None), "{text}");
        }
    }

    #[test]
    fn minutes_to_arrive_early_are_not_the_length() {
        let visit = "January 9, 2027 at 3:30 PM";
        for early in [
            "Please arrive 15 minutes early.",
            "Arrive 15 minutes before your visit.",
            "Check in 15 minutes before.",
            "Be there 15 minutes prior to your appointment.",
            "Call 15 minutes ahead.",
            "There is a 15-minute grace period.",
            "Please arrive at least 10 to 15 min. early",
            "Please arrive\n15 minutes\nearly.",
        ] {
            assert_eq!(start_and_length(&format!("{visit}\n{early}")).1, None, "{early}");
            for length in ["30-minute visit", "(30 minutes)", "Length: 30 min", "Duration: 30 minutes", "Please arrive for your 30-minute appointment"] {
                for text in [format!("{visit}\n{early}\n{length}"), format!("{visit}\n{length}\n{early}")] {
                    assert_eq!(start_and_length(&text), (Some(time(15, 30, 0, 0)), Some(30)), "{text}");
                }
            }
        }
    }

    #[test]
    fn an_arrival_time_does_not_replace_the_visit_time() {
        let at = |h, m| Some(time(h, m, 0, 0));
        for text in [
            "January 9, 2027: check in at 3:15 PM for your 3:30 PM visit",
            "January 9, 2027 at 3:30 PM. Please arrive by 3:15 PM.",
            "Please arrive by 3:15 PM.\nJanuary 9, 2027 at 3:30 PM",
            "Check in January 9, 2027 at 3:15 PM\nVisit starts: 3:30 PM",
            "Date: January 9, 2027\nArrival time: 3:15 PM\nAppointment time: 3:30 PM",
            "Appointment time: 3:30 PM\nArrival time: 3:15 PM\nDate: January 9, 2027",
            "January 9, 2027\nStart time: 3:30 PM\nEnd time: 4:00 PM",
            "Subject: Appointment on 1/9 at 3:30 PM\n\nJanuary 9: check in at 3:15 PM",
        ] {
            assert_eq!(start_and_length(text).0, at(15, 30), "{text}");
        }
        // another date's arrival time is not this visit's
        assert_eq!(start_and_length("Last visit: November 3, 2026, check in at 2:00 PM\nNext visit: January 9, 2027").0, None);
        // the only time there is
        assert_eq!(start_and_length("January 9, 2027, check in at 3:15 PM").0, at(15, 15));
        // nothing says which of the two is the visit
        let f = read("January 9, 2027: registration 3:15 PM, dermatology 3:30 PM", TODAY);
        assert_eq!((f.time, f.candidates.iter().map(|c| c.time).collect::<Vec<_>>()), (None, vec![at(15, 15), at(15, 30)]));
    }
}
