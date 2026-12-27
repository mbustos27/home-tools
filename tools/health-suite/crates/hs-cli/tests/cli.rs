//! Drives `hs` the way it is typed, and checks the lines it prints.
use clap::Parser;
use hs_appts::Sealer;
use hs_cli::{Cli, Ctx, run};
use jiff::civil::date;
use std::path::Path;

struct Fake;
impl Sealer for Fake {
    fn seal(&self, p: &[u8], _: &str) -> Result<Vec<u8>, String> {
        Ok(p.iter().map(|b| b ^ 0x5a).collect())
    }
    fn open(&self, s: &[u8], _: &str) -> Result<Vec<u8>, String> {
        Ok(s.iter().map(|b| b ^ 0x5a).collect())
    }
}

/// Runs one command at Wed Dec 16, 2026 5:57 PM.
fn hs(dir: &Path, args: &[&str]) -> Result<String, String> {
    hs_in(dir, args, None)
}

fn hs_in(dir: &Path, args: &[&str], stdin: Option<&str>) -> Result<String, String> {
    let cli = Cli::try_parse_from(std::iter::once("hs").chain(args.iter().copied())).map_err(|e| e.to_string())?;
    let ctx = Ctx {
        stdin: stdin.map(String::from),
        clipboard: || Ok(MAIL.replace("Ana Lee", "José Núñez").replace('\n', "\r\n")),
        data: dir.to_path_buf(),
        now: date(2026, 12, 16).at(17, 57, 0, 0),
        now_utc: "20261217T015700Z".into(),
        sealer: || Ok(Fake),
    };
    run(cli.cmd, ctx)
}

#[test]
fn an_added_visit_shows_in_the_list_with_a_12_hour_time() {
    let d = tempfile::tempdir().unwrap();
    assert_eq!(hs(d.path(), &["appt", "list"]).unwrap(), "No upcoming appointments.");
    let out = hs(d.path(), &["appt", "add", "--date", "12/20", "--time", "330p", "--what", "Dermatology", "--where", "Bldg B"]).unwrap();
    assert_eq!(out, "Added:\n  1  Sun Dec 20, 3:30 PM  (30 min)  Dermatology · Bldg B");
    assert_eq!(hs(d.path(), &["appt", "list"]).unwrap(), "  1  Sun Dec 20, 3:30 PM  (30 min)  Dermatology · Bldg B");
}

#[test]
fn flags_in_either_order_give_the_same_visit() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let one = hs(a.path(), &["appt", "add", "--date", "1/5", "--time", "9am", "--what", "Lab work", "--minutes", "15"]).unwrap();
    let two = hs(b.path(), &["appt", "add", "--minutes", "15", "--what", "Lab work", "--time", "9am", "--date", "1/5"]).unwrap();
    assert_eq!(one, two);
    assert_eq!(one, "Added:\n  1  Tue Jan 5, 9:00 AM  (15 min)  Lab work");
    // the global --data flag also works before or after the subcommand
    let c = tempfile::tempdir().unwrap();
    let cp = c.path().to_str().unwrap();
    let before = Cli::try_parse_from(["hs", "--data", cp, "appt", "list"]).unwrap();
    let after = Cli::try_parse_from(["hs", "appt", "list", "--data", cp]).unwrap();
    assert_eq!(before.data, after.data);
}

#[test]
fn bad_input_says_what_to_type() {
    let d = tempfile::tempdir().unwrap();
    let e = hs(d.path(), &["appt", "add", "--date", "12/20", "--time", "3:30", "--what", "X"]).unwrap_err();
    assert_eq!(e, "\"3:30\" has no AM or PM. Add AM or PM.");
    let e = hs(d.path(), &["appt", "add", "--date", "13/40", "--time", "3pm", "--what", "X"]).unwrap_err();
    assert_eq!(e, "\"13/40\" is not a date. Enter a date like 12/20 or 2026-12-20.");
    let e = hs(d.path(), &["appt", "add", "--date", "12/20", "--time", "3pm", "--what", "  "]).unwrap_err();
    assert_eq!(e, "--what is empty. Say what the visit is.");
    assert_eq!(hs(d.path(), &["appt", "rm", "9"]).unwrap_err(), "No appointment with number 9.");
    assert_eq!(hs(d.path(), &["appt", "export"]).unwrap_err(), "No appointments to export.");
}

#[test]
fn past_visits_leave_the_list_but_stay_in_all_and_removal_confirms() {
    let d = tempfile::tempdir().unwrap();
    let out = hs(d.path(), &["appt", "add", "--date", "2026-12-01", "--time", "10am", "--what", "Old visit"]).unwrap();
    assert!(out.ends_with("This time has already passed; it shows in `hs appt list --all`."), "{out}");
    hs(d.path(), &["appt", "add", "--date", "tomorrow", "--time", "noon", "--what", "Video visit", "--where", "Video"]).unwrap();
    assert_eq!(hs(d.path(), &["appt", "list"]).unwrap(), "  2  Thu Dec 17, 12:00 PM  (30 min)  Video visit · Video");
    assert_eq!(hs(d.path(), &["appt", "list", "--all"]).unwrap().lines().count(), 2);
    assert_eq!(hs(d.path(), &["appt", "rm", "2"]).unwrap(), "Removed:\n  2  Thu Dec 17, 12:00 PM  (30 min)  Video visit · Video");
    assert_eq!(hs(d.path(), &["appt", "list"]).unwrap(), "No upcoming appointments.");
}

#[test]
fn export_writes_a_calendar_file_with_the_local_time() {
    let d = tempfile::tempdir().unwrap();
    hs(d.path(), &["appt", "add", "--date", "12/20", "--time", "3:30 PM", "--what", "Dermatology"]).unwrap();
    let file = d.path().join("visits.ics");
    let out = hs(d.path(), &["appt", "export", "--out", file.to_str().unwrap()]).unwrap();
    assert!(out.starts_with("Wrote 1 appointment(s) to "), "{out}");
    let ics = std::fs::read_to_string(&file).unwrap();
    assert!(ics.contains("DTSTART:20261220T153000\r\n") && ics.contains("SUMMARY:Dermatology\r\n"));
}

#[test]
fn coverage_search_names_the_document_and_page() {
    let d = tempfile::tempdir().unwrap();
    assert_eq!(hs(d.path(), &["cover", "search", "therapy"]).unwrap(), "No documents loaded. Load one with `hs cover add <pdf>`.");
    let pdf = d.path().join("2026-eoc.pdf");
    std::fs::write(&pdf, pdf_bytes()).unwrap();
    assert_eq!(hs(d.path(), &["cover", "add", pdf.to_str().unwrap()]).unwrap(), "Loaded \"2026-eoc\": 2 page(s) with text.");
    assert_eq!(hs(d.path(), &["cover", "search", "physical", "therapy"]).unwrap(), "2026-eoc, page 2\n    [Physical] [therapy] is covered with a copay");
    assert_eq!(hs(d.path(), &["cover", "search", "therapy", "physical"]).unwrap(), hs(d.path(), &["cover", "search", "physical", "therapy"]).unwrap());
    assert_eq!(hs(d.path(), &["cover", "search", "acupuncture"]).unwrap(), "No page mentions all of those words.");
    assert_eq!(hs(d.path(), &["cover", "list"]).unwrap(), "2026-eoc  (2 pages)");
    assert_eq!(hs(d.path(), &["cover", "rm", "2026-eoc"]).unwrap(), "Removed \"2026-eoc\".");
    assert_eq!(hs(d.path(), &["cover", "list"]).unwrap(), "No documents loaded.");
}

#[test]
fn coverage_commands_never_open_the_health_data_key() {
    let d = tempfile::tempdir().unwrap();
    let cli = Cli::try_parse_from(["hs", "cover", "list"]).unwrap();
    let ctx = Ctx::<Fake, _> {
        stdin: None,
        clipboard: || Err("clipboard read".into()),
        data: d.path().into(),
        now: date(2026, 12, 16).at(17, 57, 0, 0),
        now_utc: String::new(),
        sealer: || Err("key opened".into()),
    };
    assert_eq!(run(cli.cmd, ctx).unwrap(), "No documents loaded.");
}

/// Two pages: a cover page and a page about physical therapy.
fn pdf_bytes() -> Vec<u8> {
    let pages = ["Evidence of Coverage", "Physical therapy is covered with a copay"];
    let mut objs = vec!["<< /Type /Catalog /Pages 2 0 R >>".to_string(), "<< /Type /Pages /Kids [4 0 R 6 0 R] /Count 2 >>".into()];
    objs.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into());
    for (i, t) in pages.iter().enumerate() {
        let c = format!("BT /F1 12 Tf 72 720 Td ({t}) Tj ET");
        objs.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>", 5 + i * 2));
        objs.push(format!("<< /Length {} >>\nstream\n{c}\nendstream", c.len()));
    }
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offs = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offs.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
    }
    let x = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).bytes());
    for o in offs {
        out.extend(format!("{o:010} 00000 n \n").bytes());
    }
    out.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n", objs.len() + 1).bytes());
    out
}

const MAIL: &str = "Your appointment is confirmed\nFriday, January 9, 2027 at 3:30 PM\nDepartment: Dermatology\nProvider: Dr. Ana Lee\nLocation: Building B\n";

#[test]
fn paste_shows_what_it_found_and_saves_only_with_save() {
    let d = tempfile::tempdir().unwrap();
    let out = hs_in(d.path(), &["appt", "paste"], Some(MAIL)).unwrap();
    assert_eq!(
        out,
        "Found:\n  Date:   Sat Jan 9, 2027\n  Time:   3:30 PM\n  Length: 30 min (not in the text)\n  What:   Dermatology with Dr. Ana Lee\n  Where:  Building B\nNothing saved yet. Run the same command with --save to add it."
    );
    assert_eq!(hs(d.path(), &["appt", "list"]).unwrap(), "No upcoming appointments.");
    let out = hs_in(d.path(), &["appt", "paste", "--save", "--minutes", "45"], Some(MAIL)).unwrap();
    assert_eq!(out, "Added:\n  1  Sat Jan 9, 3:30 PM  (45 min)  Dermatology with Dr. Ana Lee · Building B");
}

#[test]
fn paste_reads_a_file_and_flags_fill_what_the_text_lacks() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("sms.txt");
    std::fs::write(&f, "Clinic: your lab appointment is 12/22").unwrap();
    let err = hs(d.path(), &["appt", "paste", "--file", f.to_str().unwrap()]).unwrap_err();
    assert!(err.ends_with("Missing: time (--time 3:30pm). Add it to the same command."), "{err}");
    assert!(err.contains("  Date:   Tue Dec 22, 2026"), "{err}");
    let out = hs(d.path(), &["appt", "paste", "--time", "8am", "--file", f.to_str().unwrap(), "--what", "Lab work", "--save"]).unwrap();
    assert_eq!(out, "Added:\n  1  Tue Dec 22, 8:00 AM  (30 min)  Lab work");
    assert_eq!(hs_in(d.path(), &["appt", "paste"], Some("  \n")).unwrap_err(), "No text to read. Copy the email, then run: hs appt paste --clipboard");
}

#[test]
fn edit_changes_only_the_flags_given_and_shows_before_and_after() {
    let d = tempfile::tempdir().unwrap();
    hs(d.path(), &["appt", "add", "--date", "12/20", "--time", "3:30pm", "--what", "Dermatology", "--where", "Bldg B"]).unwrap();
    let out = hs(d.path(), &["appt", "edit", "1", "--time", "4pm"]).unwrap();
    assert_eq!(out, "Was: 1  Sun Dec 20, 3:30 PM  (30 min)  Dermatology · Bldg B\nNow: 1  Sun Dec 20, 4:00 PM  (30 min)  Dermatology · Bldg B");
    // flags in the other order give the same result
    let a = hs(d.path(), &["appt", "edit", "1", "--where", "Video", "--minutes", "20"]).unwrap();
    let b = hs(d.path(), &["appt", "edit", "--minutes", "20", "--where", "Video", "1"]).unwrap();
    assert!(a.ends_with("4:00 PM  (20 min)  Dermatology · Video") && b.ends_with("4:00 PM  (20 min)  Dermatology · Video"), "{a}\n{b}");
    assert_eq!(hs(d.path(), &["appt", "edit", "1"]).unwrap_err(), "Nothing to change. Give one or more of --date --time --what --where --minutes --notes.");
    assert_eq!(hs(d.path(), &["appt", "edit", "7", "--time", "4pm"]).unwrap_err(), "No appointment with number 7.");
    assert_eq!(hs(d.path(), &["appt", "edit", "1", "--time", "4"]).unwrap_err(), "\"4\" has no AM or PM. Add AM or PM.");
}

#[test]
fn cover_page_prints_the_whole_page() {
    let d = tempfile::tempdir().unwrap();
    let pdf = d.path().join("eoc.pdf");
    std::fs::write(&pdf, pdf_bytes()).unwrap();
    hs(d.path(), &["cover", "add", pdf.to_str().unwrap()]).unwrap();
    assert_eq!(hs(d.path(), &["cover", "page", "eoc", "2"]).unwrap(), "eoc, page 2\n\nPhysical therapy is covered with a copay");
    assert_eq!(hs(d.path(), &["cover", "page", "eoc", "5"]).unwrap_err(), "eoc has pages 1 to 2; there is no page 5.");
}

#[test]
fn paste_reads_the_clipboard_with_accents_and_only_when_asked() {
    let d = tempfile::tempdir().unwrap();
    let out = hs_in(d.path(), &["appt", "paste", "--clipboard", "--save"], Some("piped text is not read")).unwrap();
    assert_eq!(out, "Added:\n  1  Sat Jan 9, 3:30 PM  (30 min)  Dermatology with Dr. José Núñez · Building B");
    let piped = hs_in(d.path(), &["appt", "paste"], Some(MAIL)).unwrap();
    assert!(piped.contains("Dr. Ana Lee"), "{piped}");
    for args in [["--clipboard", "--file", "x.txt"], ["--file", "x.txt", "--clipboard"]] {
        let e = hs(d.path(), &[&["appt", "paste"], args.as_slice()].concat()).unwrap_err();
        assert!(e.contains("cannot be used with"), "{e}");
    }
}

#[test]
fn a_file_keeps_its_accents_in_each_text_encoding() {
    let d = tempfile::tempdir().unwrap();
    let mail = MAIL.replace("Ana Lee", "José Núñez");
    let f = d.path().join("mail.txt");
    let read = |bytes: Vec<u8>| {
        std::fs::write(&f, bytes).unwrap();
        hs(d.path(), &["appt", "paste", "--file", f.to_str().unwrap()])
    };
    let utf16: Vec<u8> = [0xff, 0xfe].into_iter().chain(mail.encode_utf16().flat_map(u16::to_le_bytes)).collect();
    for (name, bytes) in [("UTF-8", mail.clone().into_bytes()), ("UTF-8 with BOM", [b"\xef\xbb\xbf", mail.as_bytes()].concat()), ("UTF-16LE with BOM", utf16)] {
        let out = read(bytes).unwrap();
        assert!(out.contains("What:   Dermatology with Dr. José Núñez\n"), "{name}: {out}");
    }
    let e = read(b"Jos\xe9 1/9 at 3 PM".to_vec()).unwrap_err();
    assert!(e.ends_with("mail.txt could not be read: it is not UTF-8 or UTF-16 text."), "{e}");
}

#[test]
fn save_never_stores_a_header_date() {
    let d = tempfile::tempdir().unwrap();
    let head = "From: Clinic <noreply@example.com>\nSent: Friday, December 18, 2026 8:00 AM\nTo: Someone\nSubject: Appointment confirmed\n\n";
    let e = hs_in(d.path(), &["appt", "paste", "--save"], Some(&format!("{head}Thanks for being a member."))).unwrap_err();
    assert!(e.ends_with("Missing: date (--date 12/20), time (--time 3:30pm). Add it to the same command."), "{e}");
    assert_eq!(hs(d.path(), &["appt", "list", "--all"]).unwrap(), "No appointments.");
    let out = hs_in(d.path(), &["appt", "paste", "--save"], Some(&format!("{head}{MAIL}"))).unwrap();
    assert_eq!(out, "Added:\n  1  Sat Jan 9, 3:30 PM  (30 min)  Dermatology with Dr. Ana Lee · Building B");
}

#[test]
fn two_visits_in_the_text_are_shown_and_saved_only_once_one_is_picked() {
    let d = tempfile::tempdir().unwrap();
    let two = Some("Lab: January 9, 2027 at 3:30 PM\nX-ray: January 12, 2027 at 9:00 AM\n");
    let e = hs_in(d.path(), &["appt", "paste", "--save"], two).unwrap_err();
    assert_eq!(
        e,
        "Found:\n  Date:   (more than one)\n  Time:   (more than one)\n  Length: 30 min (not clear from the text)\n  What:   Appointment (not found)\n  Where:  (not found)\nPossible visits:\n  Sat Jan 9, 2027  3:30 PM\n  Tue Jan 12, 2027  9:00 AM\nNothing saved. Pick one: add --date 2027-01-09 to the same command."
    );
    // a time alone does not pick the date
    hs_in(d.path(), &["appt", "paste", "--save", "--time", "9am"], two).unwrap_err();
    assert_eq!(hs(d.path(), &["appt", "list"]).unwrap(), "No upcoming appointments.");
    for args in [["--date", "1/12", "--what", "X-ray", "--save"], ["--save", "--what", "X-ray", "--date", "1/12"]] {
        let out = hs_in(d.path(), &[&["appt", "paste"], args.as_slice()].concat(), two).unwrap();
        assert!(out.ends_with("Tue Jan 12, 9:00 AM  (30 min)  X-ray"), "{out}");
    }
    // a date that is not in the text gets no time from it
    let e = hs_in(d.path(), &["appt", "paste", "--save", "--date", "1/20"], two).unwrap_err();
    assert!(e.ends_with("Missing: time (--time 3:30pm). Add it to the same command."), "{e}");

    let same_day = Some("Lab: 1/9 at 3:30 PM\nX-ray: 1/9 at 4:15 PM\n");
    let e = hs_in(d.path(), &["appt", "paste", "--save", "--date", "1/9"], same_day).unwrap_err();
    assert!(e.ends_with("  Sat Jan 9, 2027  3:30 PM\n  Sat Jan 9, 2027  4:15 PM\nNothing saved. Pick one: add --time to the same command."), "{e}");
    let out = hs_in(d.path(), &["appt", "paste", "--save", "--time", "4:15pm"], same_day).unwrap();
    assert!(out.contains("Sat Jan 9, 4:15 PM"), "{out}");
}

#[test]
fn a_range_and_an_arrive_early_line_save_the_right_start_and_length() {
    let d = tempfile::tempdir().unwrap();
    let range = Some("Saturday, January 9, 2027, 11:30 to 12:15 PM\nPlease arrive 15 minutes early.\n");
    let out = hs_in(d.path(), &["appt", "paste", "--save", "--what", "Lab"], range).unwrap();
    assert_eq!(out, "Added:\n  1  Sat Jan 9, 11:30 AM  (45 min)  Lab");
    let two = Some("Lab: 1/9, 3:30 - 4:15 PM\nX-ray: 1/12, 9 - 9:20 AM\n");
    for (date, end) in [("1/9", "Sat Jan 9, 3:30 PM  (45 min)  V"), ("1/12", "Tue Jan 12, 9:00 AM  (20 min)  V")] {
        let out = hs_in(d.path(), &["appt", "paste", "--save", "--what", "V", "--date", date], two).unwrap();
        assert!(out.ends_with(end), "{out}");
    }
    let one_day = Some("Lab: 1/9, 3:30 - 4:15 PM\nX-ray: 1/9, 5 - 5:20 PM\n");
    let out = hs_in(d.path(), &["appt", "paste", "--save", "--what", "V", "--time", "5pm"], one_day).unwrap();
    assert!(out.ends_with("Sat Jan 9, 5:00 PM  (20 min)  V"), "{out}");
}
