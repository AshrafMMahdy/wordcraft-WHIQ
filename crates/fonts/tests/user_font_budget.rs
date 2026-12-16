//! Added fonts are bounded by the process's memory budget, not by a size or a count (item 76).
//! Its own test binary: the budget is process-wide.

use std::path::Path;

use wordcraft_fonts::{FontDb, UserFontError};

/// Source Sans 3 Regular with its family renamed to `family` (same length), so it is a new font.
fn renamed(family: &str) -> Vec<u8> {
    assert_eq!(family.len(), "Source Sans 3".len());
    let mut data = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/SourceSans3-Regular.ttf")).unwrap();
    let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
    for (from, to) in [(utf16("Source Sans 3"), utf16(family)), (b"Source Sans 3".to_vec(), family.as_bytes().to_vec())] {
        let mut i = 0;
        while let Some(at) = data[i..].windows(from.len()).position(|w| w == from) {
            data[i + at..i + at + to.len()].copy_from_slice(&to);
            i += at + to.len();
        }
    }
    data
}

#[test]
fn added_fonts_are_bounded_by_the_memory_budget_and_refused_in_words() {
    let a = renamed("Aource Sans 3");
    let b = renamed("Bource Sans 3");
    let db = FontDb::with_font_dirs(vec![]);
    // Room for one of them, not two.
    let budget = a.len() + a.len() / 2;
    wordcraft_doc::memory::set_budget(budget as u64);

    let mut big = a.clone();
    big.resize(budget + 1, 0);
    let e = db.install_font("big.ttf", &big).unwrap_err();
    assert!(matches!(e, UserFontError::TooLarge { unwrapped: false, .. }), "{e:?}");
    assert!(e.to_string().contains("memory budget"), "{e}");

    db.install_font("a.ttf", &a).unwrap();
    let e = db.install_font("b.ttf", &b).unwrap_err();
    assert!(matches!(e, UserFontError::NoRoom { .. }), "{e:?}");
    let said = e.to_string();
    assert!(said.contains("memory budget") && said.contains("remove an added font"), "{said}");

    // Removing the first makes room for the second.
    db.remove_user_font("Aource Sans 3").unwrap();
    db.install_font("b.ttf", &b).unwrap();
    wordcraft_doc::memory::set_budget(0);
}
