//! WHIQ (item 26): what a reader left out of a file at one of its limits (a story past the 50,000th, a picture past the page's
//! budget) is said to the caller: the reader notes it here, on the thread that reads, and the MCP call that opened the file
//! takes the notes into its answer's warnings. Each note once.

use std::cell::RefCell;

thread_local! {
    static NOTES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Note what was left out (said once however often it is noted).
pub fn note(m: impl Into<String>) {
    let m = m.into();
    NOTES.with(|n| {
        let mut n = n.borrow_mut();
        if !n.contains(&m) {
            n.push(m);
        }
    });
}

/// The notes since the last take, cleared.
pub fn take() -> Vec<String> {
    NOTES.with(|n| std::mem::take(&mut *n.borrow_mut()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_note_is_said_once_and_taken_once() {
        super::note("a");
        super::note("a");
        super::note("b");
        assert_eq!(super::take(), vec!["a".to_string(), "b".to_string()]);
        assert!(super::take().is_empty());
    }
}
