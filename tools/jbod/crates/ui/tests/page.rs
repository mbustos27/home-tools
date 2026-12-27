//! The page's own logic (what the top line says in every state, and where the controller moves focus) runs under Node, from `page_logic.js`. Node is a development tool here, not part of the program.
use std::path::PathBuf;
use std::process::Command;

#[test]
fn the_pages_decision_logic_holds_top_line_and_controller() {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("page_logic.js");
    let out = match Command::new("node").arg(&script).output() {
        Ok(o) => o,
        Err(e) => panic!("these tests need Node on the PATH ({e}): the page's logic is tested there, and a gate that skips them would pass without them"),
    };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
    assert!(text.contains("all passed"), "{text}");
}
