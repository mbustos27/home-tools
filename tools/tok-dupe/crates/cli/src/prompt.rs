//! The question after a lookup: open a search, change one, or finish.

use std::io::{BufRead, Write};
use tok_core::{Craft, Rung};

pub const HELP: &str = "1-3 opens that search on AliExpress and Temu · e1-e3 changes its words · Enter or q finishes";

/// Runs until Enter, q, or the end of input. `open` gets each link to open.
pub fn ask(c: &mut Craft, input: &mut impl BufRead, out: &mut impl Write, open: &mut dyn FnMut(&str)) {
    let n = c.ladder.len();
    if !c.items.is_empty() {
        let _ = writeln!(out, "i opens the linked AliExpress item.");
    }
    loop {
        let _ = write!(out, "\n{HELP}\n> ");
        let _ = out.flush();
        let mut line = String::new();
        if input.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let cmd = line.trim().to_ascii_lowercase();
        match cmd.as_str() {
            "" | "q" | "quit" | "exit" => return,
            "i" if !c.items.is_empty() => {
                for item in &c.items {
                    open(item);
                }
                let _ = writeln!(out, "Opened the AliExpress item.");
            }
            _ => {
                if let Some(k) = cmd.parse::<usize>().ok().filter(|k| (1..=n).contains(k)) {
                    let r = &c.ladder[k - 1];
                    open(&r.aliexpress);
                    open(&r.temu);
                    let _ = writeln!(out, "Opened \"{}\" on AliExpress and Temu.", r.query);
                } else if let Some(k) = cmd.strip_prefix('e').and_then(|s| s.trim().parse::<usize>().ok()).filter(|k| (1..=n).contains(k)) {
                    let _ = write!(out, "New words for {} (Enter keeps \"{}\"): ", c.ladder[k - 1].name, c.ladder[k - 1].query);
                    let _ = out.flush();
                    let mut words = String::new();
                    if input.read_line(&mut words).unwrap_or(0) == 0 {
                        return;
                    }
                    let words = words.trim();
                    if !words.is_empty() {
                        let name = c.ladder[k - 1].name;
                        c.ladder[k - 1] = Rung::new(name, words);
                        let _ = writeln!(out, "{k}. {name} is now \"{words}\".");
                    }
                } else {
                    let _ = writeln!(out, "\"{}\" is not one of the choices.", line.trim());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tok_core::{craft, Extra, Input};

    fn sample() -> Craft {
        craft(&Input { pasted: "portable blender usb rechargeable 380ml".into(), ..Default::default() }, &Extra::default())
    }

    fn drive(keys: &str) -> (Craft, String, Vec<String>) {
        let mut c = sample();
        let mut out = Vec::new();
        let mut opened = Vec::new();
        ask(&mut c, &mut std::io::Cursor::new(keys.to_string()), &mut out, &mut |u| opened.push(u.to_string()));
        (c, String::from_utf8(out).unwrap(), opened)
    }

    #[test]
    fn enter_q_and_end_of_input_all_finish() {
        for keys in ["\n", "q\n", ""] {
            let (_, out, opened) = drive(keys);
            assert!(opened.is_empty());
            assert_eq!(out.matches(HELP).count(), 1, "{keys:?}");
        }
    }

    #[test]
    fn a_number_opens_that_search_on_both_sites() {
        let (c, out, opened) = drive("1\n\n");
        assert_eq!(opened, [c.ladder[0].aliexpress.clone(), c.ladder[0].temu.clone()]);
        assert!(out.contains("Opened \"portable blender usb rechargeable 380ml\" on AliExpress and Temu."), "{out}");
    }

    #[test]
    fn editing_changes_the_search_and_its_links_then_open_uses_it() {
        let (c, out, opened) = drive("e2\nmini blender cup\n2\nq\n");
        assert_eq!(c.ladder[1].query, "mini blender cup");
        assert!(out.contains("2. Trait is now \"mini blender cup\"."), "{out}");
        assert_eq!(opened[0], "https://www.aliexpress.com/wholesale?SearchText=mini+blender+cup");
    }

    #[test]
    fn edit_with_enter_keeps_the_words_and_bad_input_is_named() {
        let (c, out, _) = drive("e1\n\n9\nzz\n\n");
        assert_eq!(c.ladder[0].query, "portable blender usb rechargeable 380ml");
        assert!(out.contains("\"9\" is not one of the choices."));
        assert!(out.contains("\"zz\" is not one of the choices."));
    }
}
