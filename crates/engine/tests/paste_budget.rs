//! WHIQ (item 68): what a paste reads from the clipboard is bounded by the process's memory budget,
//! never a fixed size; a payload over it is refused or noted in words, never left out without one.
//! A process of its own: the test sets a small budget, which the other tests must not see.
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used)]

use serde_json::json;
use wordcraft_engine::Session;
use wordcraft_engine::doc::{Document, StoryRef, memory, notes};

#[test]
fn a_clipboard_payload_over_the_memory_budget_is_said() {
    memory::set_budget(1 << 20);
    let huge = format!("<b>{}</b>", "a".repeat(2 << 20));
    let mut s = Session::new(Document::new());

    // With text beside it: the text is pasted, and the note says why the HTML was not read.
    let _ = notes::take();
    s.run("edit.paste", &json!({"text": "plain", "html": huge})).unwrap();
    assert_eq!(s.doc.plain_text(StoryRef::Body), "plain");
    let said = notes::take();
    assert!(
        said.iter().any(|n| n.contains("the clipboard's HTML is larger than this process's 1 MB memory budget") && n.contains("its text was pasted")),
        "{said:?}"
    );

    // With RTF beside it: the RTF is pasted, and that is said.
    s.run("document.setText", &json!({"text": ""})).unwrap();
    s.run("edit.paste", &json!({"text": "bold", "html": huge, "rtf": r"{\rtf1\ansi {\b bold}}"})).unwrap();
    assert_eq!(s.doc.plain_text(StoryRef::Body), "bold");
    assert!(notes::take().iter().any(|n| n.contains("its RTF was pasted")));

    // With nothing else: refused in words, not "the clipboard is empty".
    let e = s.run("edit.paste", &json!({"html": huge})).unwrap_err().to_string();
    assert!(e.contains("larger than this process's 1 MB memory budget") && e.contains("nothing was pasted"), "{e}");

    // Paste Special refuses a payload over the budget, naming it.
    for k in ["text", "html", "picture"] {
        let e = s.run("edit.pasteSpecial", &json!({"as": "text", k: huge})).unwrap_err().to_string();
        assert!(e.contains(&format!("`{k}`")) && e.contains("memory budget"), "{e}");
    }
    memory::set_budget(0);
}
