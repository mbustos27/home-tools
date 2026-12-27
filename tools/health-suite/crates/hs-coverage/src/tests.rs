use super::*;

fn sample() -> CoverStore {
    let mut s = CoverStore::open_in_memory().unwrap();
    let pages = vec![
        "Evidence of Coverage. Table of contents.".to_string(),
        "Physical therapy: covered for up to 20 visits per year with a $25 copay.".to_string(),
        String::new(),
        "Cosmetic services are not covered. Physical exams are covered.".to_string(),
    ];
    assert_eq!(s.add_pages("2026 EOC", &pages).unwrap(), 3);
    s
}

#[test]
fn a_search_returns_the_page_number_and_the_passage() {
    let hits = sample().search("physical therapy", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].doc, "2026 EOC");
    assert_eq!(hits[0].page, 2);
    assert!(hits[0].snippet.contains("[Physical] [therapy]: covered"), "{}", hits[0].snippet);
}

#[test]
fn word_order_and_word_forms_do_not_matter() {
    let s = sample();
    assert_eq!(s.search("therapy physical", 10).unwrap()[0].page, 2);
    assert_eq!(s.search("therapies", 10).unwrap()[0].page, 2);
    assert_eq!(s.search("COSMETIC", 10).unwrap()[0].page, 4);
}

#[test]
fn typed_punctuation_and_search_operators_are_plain_text() {
    let s = sample();
    assert!(s.search("\"", 10).unwrap().is_empty());
    assert!(s.search("NOT OR AND", 10).unwrap().is_empty());
    assert_eq!(s.search("$25 copay", 10).unwrap()[0].page, 2);
    assert!(s.search("acupuncture", 10).unwrap().is_empty());
}

#[test]
fn adding_the_same_name_replaces_it_and_remove_takes_it_out() {
    let mut s = sample();
    s.add_pages("2026 EOC", &["Acupuncture is covered.".to_string()]).unwrap();
    assert_eq!(s.docs().unwrap(), vec![Doc { name: "2026 EOC".into(), pages: 1 }]);
    assert!(s.search("physical", 10).unwrap().is_empty());
    assert_eq!(s.search("acupuncture", 10).unwrap()[0].page, 1);
    s.remove("2026 EOC").unwrap();
    assert!(s.docs().unwrap().is_empty());
    assert_eq!(s.remove("2026 EOC").unwrap_err().to_string(), "No document named \"2026 EOC\". `hs cover list` shows the names.");
}

#[test]
fn a_pdf_with_no_text_says_it_needs_ocr() {
    let mut s = CoverStore::open_in_memory().unwrap();
    assert_eq!(s.add_pages("scan", &[String::new(), " ".into()]).unwrap_err().to_string(), "scan has no text to search. A scanned PDF needs OCR first.");
}

/// A two-page PDF written by hand, so the test needs no fixture file.
pub fn tiny_pdf(pages: &[&str]) -> Vec<u8> {
    let n = pages.len();
    let mut objs: Vec<String> = Vec::new();
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 4 + i * 2)).collect();
    objs.push("<< /Type /Catalog /Pages 2 0 R >>".into());
    objs.push(format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" ")));
    objs.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into());
    for (i, text) in pages.iter().enumerate() {
        let content = format!("BT /F1 12 Tf 72 720 Td ({text}) Tj ET");
        objs.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>", 5 + i * 2));
        objs.push(format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()));
    }
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).bytes());
    for off in offsets {
        out.extend(format!("{off:010} 00000 n \n").bytes());
    }
    out.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).bytes());
    out
}

#[test]
fn a_real_pdf_is_read_page_by_page() {
    let dir = std::env::temp_dir().join(format!("hs-cover-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("eoc.pdf");
    std::fs::write(&path, tiny_pdf(&["Welcome to your plan", "Hearing aids are covered every 36 months"])).unwrap();
    let mut s = CoverStore::open_in_memory().unwrap();
    assert_eq!(s.add_pdf(&path, "EOC").unwrap(), 2);
    let hits = s.search("hearing aids", 5).unwrap();
    assert_eq!((hits[0].doc.as_str(), hits[0].page), ("EOC", 2));
    std::fs::write(&path, b"not a pdf").unwrap();
    assert!(matches!(s.add_pdf(&path, "bad"), Err(CoverError::Pdf(..))));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_page_reads_back_whole_and_out_of_range_pages_say_the_range() {
    let s = sample();
    assert_eq!(s.page("2026 EOC", 2).unwrap().unwrap(), "Physical therapy: covered for up to 20 visits per year with a $25 copay.");
    assert_eq!(s.page("2026 EOC", 3).unwrap(), None);
    assert_eq!(s.page("2026 EOC", 9).unwrap_err().to_string(), "2026 EOC has pages 1 to 4; there is no page 9.");
    assert_eq!(s.page("2026 EOC", 0).unwrap_err().to_string(), "2026 EOC has pages 1 to 4; there is no page 0.");
    assert!(matches!(s.page("other", 1), Err(CoverError::NotFound(_))));
}
