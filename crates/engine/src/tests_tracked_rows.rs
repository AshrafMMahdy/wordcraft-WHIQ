//! WHIQ item 66: a table row inserted or deleted with Track Changes on is a tracked change of its own, as in Word — the row is
//! marked (`w:trPr/w:ins`, `w:trPr/w:del`), shown, listed, accepted or rejected per row, and kept through a .docx save.

use serde_json::{Value, json};
use wordcraft_doc::{Path, Pos, StoryRef, Table};

use crate::{Selection, Session};

fn run(s: &mut Session, id: &str, v: Value) -> Value {
    s.run(id, &v).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn table(s: &Session) -> &Table {
    s.doc.body.iter().find_map(|b| b.as_table()).expect("a table")
}

/// Each row's text (deleted text included), and its own marks: `+` inserted, `-` deleted.
fn rows(s: &Session) -> Vec<String> {
    table(s)
        .rows
        .iter()
        .map(|r| {
            let text: Vec<String> = r.cells.iter().map(|c| c.blocks.iter().filter_map(|b| b.as_para()).map(|p| p.plain_text()).collect()).collect();
            format!("{}{}{}", if r.props.ins.is_some() { "+" } else { "" }, if r.props.del.is_some() { "-" } else { "" }, text.join("|"))
        })
        .collect()
}

fn caret_in(s: &mut Session, r: u32, c: u32) {
    s.sel = Selection::caret(Pos { story: StoryRef::Body, path: Path(vec![0, r, c, 0]), off: 0 });
}

/// A 3×2 table A1 B1 / A2 B2 / A3 B3 by "Writer", then Track Changes on for "Reviewer".
fn tracked() -> Session {
    let mut s = Session::new(wordcraft_doc::Document::new());
    s.author = "Writer".into();
    run(&mut s, "insert.table", json!({"rows": 3, "cols": 2}));
    for (i, t) in ["A1", "B1", "A2", "B2", "A3", "B3"].iter().enumerate() {
        if i > 0 {
            run(&mut s, "text.tab", json!({}));
        }
        run(&mut s, "text.insert", json!({"text": t}));
    }
    s.author = "Reviewer".into();
    run(&mut s, "review.trackChanges", json!({"value": true}));
    s
}

fn report(s: &mut Session) -> Vec<Value> {
    run(s, "review.changeReport", json!({}))["changes"].as_array().cloned().unwrap_or_default()
}

#[test]
fn a_row_inserted_with_track_changes_on_is_a_tracked_insertion() {
    for (cmd, at) in [("table.insertRowBelow", 1usize), ("table.insertRowAbove", 0)] {
        let mut s = tracked();
        caret_in(&mut s, 0, 0);
        run(&mut s, cmd, json!({}));
        let r = rows(&s);
        assert_eq!(r.len(), 4, "{cmd}: {r:?}");
        assert_eq!(r[at], "+|", "{cmd}: the new row is marked inserted: {r:?}");
        assert!(r.iter().enumerate().all(|(i, x)| i == at || !x.starts_with('+')), "{cmd}: {r:?}");
        // Listed as a row insertion, by the reviewer
        let ch = report(&mut s);
        let row: Vec<&Value> = ch.iter().filter(|c| c["row"] == json!(true)).collect();
        assert!(row.len() == 1 && row[0]["kind"] == "insert" && row[0]["author"] == "Reviewer", "{cmd}: {ch:?}");
        // Rejected by its id, the row goes; accepted, it stays and stops being a change
        let id = row[0]["id"].clone();
        let mut rejected = Session::new(s.doc.clone());
        run(&mut rejected, "review.resolve", json!({"accept": false, "ids": [id.clone()]}));
        assert_eq!(rows(&rejected), ["A1|B1", "A2|B2", "A3|B3"], "{cmd}");
        let mut accepted = Session::new(s.doc.clone());
        let r = run(&mut accepted, "review.resolve", json!({"accept": true, "ids": [id]}));
        assert_eq!(r["remaining"], 0, "{cmd}: {r}");
        assert!(rows(&accepted).iter().all(|x| !x.starts_with('+')) && rows(&accepted).len() == 4, "{cmd}");
    }
}

#[test]
fn tab_in_the_last_cell_adds_a_tracked_row_and_typing_in_it_is_tracked_too() {
    let mut s = tracked();
    caret_in(&mut s, 2, 1);
    run(&mut s, "text.tab", json!({}));
    run(&mut s, "text.insert", json!({"text": "A4"}));
    assert_eq!(rows(&s), ["A1|B1", "A2|B2", "A3|B3", "+A4|"]);
    // Reject All takes the row away with its text; Accept All keeps both
    let mut accepted = Session::new(s.doc.clone());
    run(&mut accepted, "review.acceptAll", json!({}));
    assert_eq!(rows(&accepted), ["A1|B1", "A2|B2", "A3|B3", "A4|"]);
    run(&mut s, "review.rejectAll", json!({}));
    assert_eq!(rows(&s), ["A1|B1", "A2|B2", "A3|B3"]);
    assert!(s.doc.revisions.is_empty());
}

#[test]
fn a_row_deleted_with_track_changes_on_stays_marked_until_accepted() {
    let mut s = tracked();
    caret_in(&mut s, 1, 0);
    run(&mut s, "table.deleteRow", json!({}));
    assert_eq!(rows(&s), ["A1|B1", "-A2|B2", "A3|B3"], "the row stays, marked deleted");
    assert!(!s.doc.final_text(StoryRef::Body).contains("A2"), "its text is deleted text: {}", s.doc.final_text(StoryRef::Body));
    let ch = report(&mut s);
    // One change: the row, its text with it (not listed again)
    assert!(ch.len() == 1 && ch[0]["row"] == json!(true) && ch[0]["kind"] == "delete" && ch[0]["author"] == "Reviewer", "{ch:?}");
    // Deleting it again is refused in words
    caret_in(&mut s, 1, 0);
    let e = s.run("table.deleteRow", &json!({})).unwrap_err().to_string();
    assert!(e.contains("already marked deleted"), "{e}");
    let mut accepted = Session::new(s.doc.clone());
    run(&mut accepted, "review.acceptAll", json!({}));
    assert_eq!(rows(&accepted), ["A1|B1", "A3|B3"]);
    run(&mut s, "review.rejectAll", json!({}));
    assert_eq!(rows(&s), ["A1|B1", "A2|B2", "A3|B3"]);
    assert!(s.doc.revisions.is_empty());
}

#[test]
fn the_caret_in_a_tracked_row_accepts_or_rejects_that_row() {
    let mut s = tracked();
    caret_in(&mut s, 1, 1);
    run(&mut s, "table.deleteRow", json!({}));
    // The caret in the row's text: the text was deleted with the row, so it is the row's change — one Reject restores both
    let mut a = Session::new(s.doc.clone());
    caret_in(&mut a, 1, 1);
    run(&mut a, "review.reject", json!({}));
    assert_eq!(rows(&a), ["A1|B1", "A2|B2", "A3|B3"], "{:?}", rows(&a));
    assert!(a.doc.final_text(StoryRef::Body).contains("A2") && report(&mut a).is_empty(), "{}", a.doc.final_text(StoryRef::Body));
    // Accepted the same way, the row goes
    let mut g = Session::new(s.doc.clone());
    caret_in(&mut g, 1, 0);
    run(&mut g, "review.accept", json!({}));
    assert_eq!(rows(&g), ["A1|B1", "A3|B3"]);
    // A selection over the row accepts the text and the row together
    let mut b = Session::new(s.doc.clone());
    b.sel = Selection {
        anchor: Pos { story: StoryRef::Body, path: Path(vec![0, 1, 0, 0]), off: 0 },
        focus: Pos { story: StoryRef::Body, path: Path(vec![0, 1, 1, 0]), off: 2 },
    };
    run(&mut b, "review.accept", json!({}));
    assert_eq!(rows(&b), ["A1|B1", "A3|B3"]);
}

#[test]
fn deleting_a_row_you_inserted_takes_it_away_and_every_row_deleted_takes_the_table() {
    let mut s = tracked();
    caret_in(&mut s, 0, 0);
    run(&mut s, "table.insertRowBelow", json!({}));
    assert_eq!(rows(&s)[1], "+|");
    caret_in(&mut s, 1, 0);
    run(&mut s, "table.deleteRow", json!({}));
    assert_eq!(rows(&s), ["A1|B1", "A2|B2", "A3|B3"], "own inserted row: gone, nothing left to review");
    // Another author's inserted row is marked deleted (inserted, then deleted), as their text would be
    s.author = "Other".into();
    caret_in(&mut s, 0, 0);
    run(&mut s, "table.insertRowBelow", json!({}));
    s.author = "Reviewer".into();
    caret_in(&mut s, 1, 0);
    run(&mut s, "table.deleteRow", json!({}));
    assert_eq!(rows(&s)[1], "+-|");
    // The whole table: every row marked, the table stays until accepted
    run(&mut s, "table.deleteTable", json!({}));
    assert!(rows(&s).iter().all(|r| r.contains('-')), "{:?}", rows(&s));
    run(&mut s, "review.acceptAll", json!({}));
    assert!(s.doc.body.iter().all(|b| b.as_table().is_none()), "accepted, the table is gone");
}

#[test]
fn a_tracked_paste_of_a_table_inserts_its_rows() {
    let mut s = tracked();
    // a fragment holding a whole table (as a copy of a table, or a table pasted from another document)
    let copied = wordcraft_doc::edit::Fragment { blocks: vec![wordcraft_doc::Block::Table(table(&s).clone())], parts: Default::default() };
    let end = s.doc.end_of(StoryRef::Body);
    s.sel = Selection::caret(end);
    crate::cmd::paste::insert(&mut s, copied).unwrap();
    let pasted = s.doc.body.iter().filter_map(|b| b.as_table()).nth(1).expect("the pasted table");
    assert!(
        pasted.rows.iter().all(|r| r.props.ins.is_some() && r.props.del.is_none()),
        "{:?}",
        pasted.rows.iter().map(|r| (r.props.ins, r.props.del)).collect::<Vec<_>>()
    );
}

#[test]
fn row_marks_go_through_a_docx_save_and_open() {
    let mut s = tracked();
    caret_in(&mut s, 0, 0);
    run(&mut s, "table.insertRowBelow", json!({}));
    caret_in(&mut s, 3, 0);
    run(&mut s, "table.deleteRow", json!({}));
    let bytes = wordcraft_docx::write(&s.doc).unwrap();
    let xml = {
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes.clone())).unwrap();
        let mut f = z.by_name("word/document.xml").unwrap();
        let mut x = String::new();
        std::io::Read::read_to_string(&mut f, &mut x).unwrap();
        x
    };
    assert!(
        xml.contains("<w:trPr><w:ins ") && xml.contains("<w:trPr><w:del ") && xml.contains("w:author=\"Reviewer\""),
        "{}",
        &xml[..xml.len().min(3000)]
    );
    let back = wordcraft_docx::read(&bytes).unwrap();
    let mut b = Session::new(back);
    assert_eq!(rows(&b), ["A1|B1", "+|", "A2|B2", "-A3|B3"]);
    let who = |s: &Session, i: Option<u32>| i.and_then(|i| s.doc.revisions.get(i as usize)).map(|r| r.author.clone());
    let t = table(&b);
    assert_eq!((who(&b, t.rows[1].props.ins), who(&b, t.rows[3].props.del)), (Some("Reviewer".into()), Some("Reviewer".into())));
    // nothing kept twice: the marks are the model's, not kept markup
    assert!(t.rows.iter().all(|r| r.props.ext_xml.as_deref().is_none_or(|x| !x.contains("w:ins") && !x.contains("w:del"))));
    run(&mut b, "review.rejectAll", json!({}));
    assert_eq!(rows(&b), ["A1|B1", "A2|B2", "A3|B3"]);
}

#[test]
fn no_markup_leaves_a_deleted_row_out_and_the_markup_highlights_both() {
    let mut s = tracked();
    caret_in(&mut s, 0, 0);
    run(&mut s, "table.insertRowBelow", json!({}));
    caret_in(&mut s, 3, 0);
    run(&mut s, "table.deleteRow", json!({}));
    let shown_rows = |s: &mut Session| {
        let mut r: Vec<usize> = s.layout().pages[0]
            .items
            .iter()
            .filter_map(|i| if let crate::layout::Placed::Cell { row, .. } = i { Some(*row) } else { None })
            .collect();
        r.dedup();
        r
    };
    let fills = |s: &mut Session, c: wordcraft_doc::props::Rgb| {
        s.layout().pages[0].items.iter().filter(|i| matches!(i, crate::layout::Placed::Fill { color, .. } if *color == c)).count()
    };
    assert_eq!(shown_rows(&mut s), [0, 1, 2, 3]);
    assert_eq!(fills(&mut s, wordcraft_layout::INSERTED_CELLS), 2, "the inserted row's two cells");
    assert_eq!(fills(&mut s, wordcraft_layout::DELETED_CELLS), 2, "the deleted row's two cells");
    run(&mut s, "review.markup", json!({"value": "noMarkup"}));
    assert_eq!(shown_rows(&mut s), [0, 1, 2], "the deleted row (3) is left out, the others keep their own row numbers");
    assert_eq!(fills(&mut s, wordcraft_layout::INSERTED_CELLS) + fills(&mut s, wordcraft_layout::DELETED_CELLS), 0);
}

#[test]
fn the_preview_marks_the_rows_with_markup_and_leaves_the_deleted_one_out_without() {
    let mut s = tracked();
    caret_in(&mut s, 0, 0);
    run(&mut s, "table.insertRowBelow", json!({}));
    caret_in(&mut s, 3, 0);
    run(&mut s, "table.deleteRow", json!({}));
    use wordcraft_formats::whiq_preview::{Options, Window, render_html, render_markdown};
    let with = Options { markup: true, ..Options::default() };
    let without = Options { markup: false, ..Options::default() };
    let md = render_markdown(&s.doc, &with, Window::Part(1)).unwrap().text;
    assert!(md.contains("_Tracked rows: R2 inserted by Reviewer") && md.contains("R4 deleted by Reviewer"), "{md}");
    let md = render_markdown(&s.doc, &without, Window::Part(1)).unwrap().text;
    assert!(!md.contains("A3") && !md.contains("Tracked rows"), "{md}");
    let html = render_html(&s.doc, &with, Window::Part(1)).unwrap().text;
    assert!(html.contains("class=\"rv-row-ins\"") && html.contains("class=\"rv-row-del\""), "the rows marked");
    let html = render_html(&s.doc, &without, Window::Part(1)).unwrap().text;
    assert!(!html.contains("A3") && !html.contains("class=\"rv-row-"), "no markup: the deleted row is not drawn");
}

#[test]
fn a_table_inserted_with_track_changes_on_is_inserted_rows() {
    let mut s = Session::new(wordcraft_doc::Document::new());
    s.author = "Reviewer".into();
    run(&mut s, "review.trackChanges", json!({"value": true}));
    run(&mut s, "insert.table", json!({"rows": 2, "cols": 2}));
    assert_eq!(rows(&s), ["+|", "+|"]);
    let ch = report(&mut s);
    assert_eq!(ch.iter().filter(|c| c["row"] == json!(true) && c["kind"] == "insert").count(), 2, "{ch:?}");
    let mut rejected = Session::new(s.doc.clone());
    run(&mut rejected, "review.rejectAll", json!({}));
    assert!(rejected.doc.body.iter().all(|b| b.as_table().is_none()), "rejected, the table is gone");
    run(&mut s, "review.acceptAll", json!({}));
    assert_eq!(rows(&s), ["|", "|"]);
}

#[test]
fn a_row_format_change_on_a_tracked_row_leaves_the_row_mark_alone() {
    // Row 2 deleted by Reviewer, and its height changed by Editor (as a file brings it: a w:trPrChange)
    let mut s = tracked();
    caret_in(&mut s, 1, 0);
    run(&mut s, "table.deleteRow", json!({}));
    s.doc.revisions.push(wordcraft_doc::Revision::new(wordcraft_doc::RevisionKind::Format, "Editor", "2026-12-11T00:00:00Z"));
    let rev = (s.doc.revisions.len() - 1) as u32;
    let wordcraft_doc::Block::Table(t) = std::sync::Arc::make_mut(&mut s.doc.body[0]) else { panic!("a table") };
    let row = &mut t.rows[1].props;
    let old = wordcraft_doc::props::RowProps { ins: None, del: None, fmt_change: None, ..row.clone() };
    row.height = Some(30.0);
    row.fmt_change = Some(Box::new(wordcraft_doc::props::PropChange { rev, old }));
    let ch = report(&mut s);
    let fmt = ch.iter().find(|c| c["kind"] == "format" && c["author"] == "Editor").unwrap_or_else(|| panic!("{ch:?}"));
    let props: Vec<String> =
        crate::cmd::fmt_revisions::row_diff(&table(&s).rows[1].props).iter().filter_map(|p| p["prop"].as_str().map(String::from)).collect();
    assert_eq!(props, ["height"], "the row's deletion is not a formatting property");
    // Rejecting the format change keeps the row's deletion
    run(&mut s, "review.resolve", json!({"accept": false, "ids": [fmt["id"].clone()]}));
    assert_eq!(rows(&s), ["A1|B1", "-A2|B2", "A3|B3"]);
    assert_eq!(table(&s).rows[1].props.height, None);
}

#[test]
fn rejecting_a_deleted_row_by_id_keeps_another_authors_insertion_in_it() {
    let mut s = tracked();
    s.author = "Other".into();
    s.sel = Selection::caret(Pos { story: StoryRef::Body, path: Path(vec![0, 1, 0, 0]), off: 2 });
    run(&mut s, "text.insert", json!({"text": "x"}));
    s.author = "Reviewer".into();
    caret_in(&mut s, 1, 0);
    run(&mut s, "table.deleteRow", json!({}));
    let ch = report(&mut s);
    let kinds: Vec<(String, String, bool)> =
        ch.iter().map(|c| (c["kind"].as_str().unwrap().into(), c["author"].as_str().unwrap().into(), c["row"] == json!(true))).collect();
    assert_eq!(kinds, [("delete".into(), "Reviewer".into(), true), ("insert".into(), "Other".into(), false)], "{ch:?}");
    let row = ch.iter().find(|c| c["row"] == json!(true)).unwrap()["id"].clone();
    run(&mut s, "review.resolve", json!({"accept": false, "ids": [row]}));
    assert_eq!(rows(&s), ["A1|B1", "A2x|B2", "A3|B3"]);
    let left = report(&mut s);
    assert!(left.len() == 1 && left[0]["kind"] == "insert" && left[0]["author"] == "Other" && left[0]["text"] == "x", "{left:?}");
    assert!(s.doc.final_text(StoryRef::Body).contains("A2x"));
}

#[test]
fn a_table_drawn_with_track_changes_on_is_an_inserted_row_and_the_eraser_does_not_merge_untracked() {
    let mut s = Session::new(wordcraft_doc::Document::new());
    run(&mut s, "text.insert", json!({"text": "Above"}));
    run(&mut s, "review.trackChanges", json!({"value": true}));
    let body = s.layout().pages[0].body;
    run(&mut s, "table.draw", json!({"page": 0, "x0": body.x, "y0": body.y + 40.0, "x1": body.x + 200.0, "y1": body.y + 100.0}));
    assert_eq!(rows(&s), ["+"], "the drawn table's row is inserted");
    run(&mut s, "review.rejectAll", json!({}));
    assert!(s.doc.body.iter().all(|b| b.as_table().is_none()), "rejected: the drawn table goes");
    // The eraser merging two cells is refused with tracking on
    let mut t = tracked();
    let l = t.layout();
    let rect = |r: usize, c: usize| {
        l.pages[0]
            .items
            .iter()
            .find_map(|it| match it {
                wordcraft_layout::Placed::Cell { rect, row, cell, .. } if *row == r && *cell == c => Some(*rect),
                _ => None,
            })
            .unwrap()
    };
    let (a, b) = (rect(0, 0), rect(0, 1));
    let before = t.doc.clone();
    let e = t.run("table.eraser", &json!({"page": 0, "x": a.right() + (b.x - a.right()) / 2.0, "y": a.y + a.h / 2.0})).unwrap_err().to_string();
    assert!(e.contains("Merging cells is not tracked in Word"), "{e}");
    assert_eq!(t.doc, before);
}

/// Each row's marks as authors: `+Author` inserted, `-Author` deleted.
fn marks(s: &Session) -> Vec<String> {
    let who = |i: Option<u32>| i.and_then(|i| s.doc.revisions.get(i as usize)).map(|r| r.author.clone()).unwrap_or_default();
    table(s)
        .rows
        .iter()
        .map(|r| {
            let mut m = String::new();
            if r.props.ins.is_some() {
                m += &format!("+{}", who(r.props.ins));
            }
            if r.props.del.is_some() {
                m += &format!("-{}", who(r.props.del));
            }
            m
        })
        .collect()
}

#[test]
fn resolving_another_authors_text_in_an_inserted_row_leaves_the_row_alone() {
    // Alice inserts a row; Bob types in it later: rejecting Bob's text (by author, or selecting it) keeps Alice's row
    let setup = || {
        let mut s = tracked();
        s.author = "Alice".into();
        caret_in(&mut s, 0, 0);
        run(&mut s, "table.insertRowBelow", json!({}));
        s.author = "Bob".into();
        caret_in(&mut s, 1, 0);
        run(&mut s, "text.insert", json!({"text": "foo"}));
        s
    };
    for accept in [false, true] {
        let mut s = setup();
        run(&mut s, "review.resolve", json!({"accept": accept, "author": "Bob"}));
        assert_eq!(marks(&s), ["", "+Alice", "", ""], "accept {accept}");
        assert_eq!(rows(&s)[1], if accept { "+foo|" } else { "+|" });
        let left = report(&mut s);
        assert!(left.len() == 1 && left[0]["row"] == json!(true) && left[0]["author"] == "Alice", "{left:?}");
    }
    let mut s = setup();
    s.sel = Selection {
        anchor: Pos { story: StoryRef::Body, path: Path(vec![0, 1, 0, 0]), off: 0 },
        focus: Pos { story: StoryRef::Body, path: Path(vec![0, 1, 0, 0]), off: 3 },
    };
    run(&mut s, "review.reject", json!({}));
    assert_eq!(marks(&s), ["", "+Alice", "", ""], "the editor's Reject on Bob's word keeps Alice's row");
    // A selection over the whole row takes the row too
    s.sel = Selection {
        anchor: Pos { story: StoryRef::Body, path: Path(vec![0, 1, 0, 0]), off: 0 },
        focus: Pos { story: StoryRef::Body, path: Path(vec![0, 1, 1, 0]), off: 0 },
    };
    run(&mut s, "review.reject", json!({}));
    assert_eq!(rows(&s), ["A1|B1", "A2|B2", "A3|B3"]);
}

#[test]
fn a_row_inserted_by_one_author_and_deleted_by_another_is_two_changes() {
    let setup = || {
        let mut s = tracked();
        s.author = "Other".into();
        caret_in(&mut s, 0, 0);
        run(&mut s, "table.insertRowBelow", json!({}));
        caret_in(&mut s, 1, 0);
        run(&mut s, "text.insert", json!({"text": "new"}));
        s.author = "Reviewer".into();
        caret_in(&mut s, 1, 0);
        run(&mut s, "table.deleteRow", json!({}));
        s
    };
    let mut s = setup();
    assert_eq!(marks(&s), ["", "+Other-Reviewer", "", ""]);
    let ch = report(&mut s);
    let row: Vec<(&str, &str)> =
        ch.iter().filter(|c| c["row"] == json!(true)).map(|c| (c["kind"].as_str().unwrap(), c["author"].as_str().unwrap())).collect();
    assert_eq!(row, [("insert", "Other"), ("delete", "Reviewer")], "{ch:?}");
    // Rejecting the deletion keeps the row, still Other's insertion (its text too)
    let del = ch.iter().find(|c| c["kind"] == "delete").unwrap()["id"].clone();
    run(&mut s, "review.resolve", json!({"accept": false, "ids": [del]}));
    assert_eq!(marks(&s), ["", "+Other", "", ""]);
    assert!(s.doc.final_text(StoryRef::Body).contains("new"));
    // Accepting Other's insertion keeps the row, still deleted by Reviewer
    let mut s = setup();
    run(&mut s, "review.resolve", json!({"accept": true, "author": "Other"}));
    assert_eq!(marks(&s), ["", "-Reviewer", "", ""]);
    assert!(!s.doc.final_text(StoryRef::Body).contains("new"));
    // Rejecting every deletion: the same as the first
    let mut s = setup();
    run(&mut s, "review.resolve", json!({"accept": false, "kind": "delete"}));
    assert_eq!(marks(&s), ["", "+Other", "", ""]);
    // Accepting the deletion, or rejecting the insertion: the row goes
    for (accept, kind) in [(true, "delete"), (false, "insert")] {
        let mut s = setup();
        run(&mut s, "review.resolve", json!({"accept": accept, "kind": kind}));
        assert_eq!(rows(&s), ["A1|B1", "A2|B2", "A3|B3"], "{accept} {kind}");
    }
}

#[test]
fn a_tracked_row_whose_first_cell_starts_with_a_nested_table_is_listed_and_resolved() {
    let mut s = Session::new(wordcraft_doc::Document::new());
    run(&mut s, "insert.table", json!({"rows": 2, "cols": 2}));
    caret_in(&mut s, 1, 0);
    run(&mut s, "insert.table", json!({"rows": 1, "cols": 1}));
    let t = table(&s);
    assert!(t.rows[1].cells[0].blocks[0].as_table().is_some(), "the nested table comes first in A2");
    run(&mut s, "review.trackChanges", json!({"value": true}));
    s.sel = Selection::caret(Pos { story: StoryRef::Body, path: Path(vec![0, 1, 1, 0]), off: 0 });
    run(&mut s, "table.deleteRow", json!({}));
    let ch = report(&mut s);
    assert!(ch.iter().any(|c| c["row"] == json!(true) && c["kind"] == "delete"), "{ch:?}");
    run(&mut s, "review.resolve", json!({"accept": true, "all": true}));
    assert_eq!(table(&s).rows.len(), 1);
    assert!(report(&mut s).is_empty());
}

#[test]
fn a_selection_from_text_before_the_table_into_a_deleted_row_rejects_both() {
    // A tracked paragraph typed above the table, then the table's first row deleted: one Reject over both
    let mut s2 = Session::new(wordcraft_doc::Document::from_text("Top"));
    s2.author = "Writer".into();
    s2.sel = Selection::caret(Pos { story: StoryRef::Body, path: Path(vec![0]), off: 3 });
    run(&mut s2, "text.newParagraph", json!({}));
    run(&mut s2, "insert.table", json!({"rows": 2, "cols": 1}));
    run(&mut s2, "text.insert", json!({"text": "R1"}));
    s2.author = "Reviewer".into();
    run(&mut s2, "review.trackChanges", json!({"value": true}));
    s2.sel = Selection::caret(Pos { story: StoryRef::Body, path: Path(vec![0]), off: 0 });
    run(&mut s2, "text.insert", json!({"text": "NEW"}));
    run(&mut s2, "text.newParagraph", json!({}));
    let tp = s2.doc.body.iter().position(|b| b.as_table().is_some()).unwrap() as u32;
    s2.sel = Selection::caret(Pos { story: StoryRef::Body, path: Path(vec![tp, 0, 0, 0]), off: 0 });
    run(&mut s2, "table.deleteRow", json!({}));
    s2.sel = Selection { anchor: s2.doc.start_of(StoryRef::Body), focus: Pos { story: StoryRef::Body, path: Path(vec![tp, 0, 0, 0]), off: 2 } };
    run(&mut s2, "review.reject", json!({}));
    assert!(report(&mut s2).is_empty(), "{:?}", report(&mut s2));
    assert!(
        s2.doc.final_text(StoryRef::Body).starts_with("Top") && s2.doc.final_text(StoryRef::Body).contains("R1"),
        "{}",
        s2.doc.final_text(StoryRef::Body)
    );
}

#[test]
fn deleting_a_selection_over_a_whole_table_marks_its_rows_as_without_tracking_it_goes() {
    let mk = || {
        let mut s = Session::new(wordcraft_doc::Document::from_text("Before\nAfter"));
        s.author = "Writer".into();
        s.sel = Selection::caret(Pos { story: StoryRef::Body, path: Path(vec![1]), off: 0 });
        run(&mut s, "insert.table", json!({"rows": 2, "cols": 2}));
        run(&mut s, "text.insert", json!({"text": "X"}));
        s.author = "Reviewer".into();
        run(&mut s, "review.trackChanges", json!({"value": true}));
        s.sel = Selection {
            anchor: Pos { story: StoryRef::Body, path: Path(vec![0]), off: 3 },
            focus: Pos { story: StoryRef::Body, path: Path(vec![2]), off: 2 },
        };
        s
    };
    let mut s = mk();
    run(&mut s, "text.delete", json!({}));
    let t = s.doc.body.iter().find_map(|b| b.as_table()).expect("kept until accepted");
    assert!(t.rows.iter().all(|r| r.props.del.is_some()), "every row marked deleted");
    let ch = report(&mut s);
    assert_eq!(ch.iter().filter(|c| c["row"] == json!(true)).count(), 2, "{ch:?}");
    let mut a = Session::new(s.doc.clone());
    run(&mut a, "review.acceptAll", json!({}));
    assert!(a.doc.body.iter().all(|b| b.as_table().is_none()), "accepted: the table goes, as without tracking");
    assert_eq!(a.doc.plain_text(StoryRef::Body), "Befter");
    run(&mut s, "review.rejectAll", json!({}));
    assert!(s.doc.body.iter().any(|b| b.as_table().is_some_and(|t| t.rows.iter().all(|r| r.props.del.is_none()))));
    // A cut (one end of a move): the rows are a plain deletion, pasted rows a plain insertion
    let mut s = mk();
    run(&mut s, "edit.cut", json!({}));
    let del_rev = s.doc.body.iter().find_map(|b| b.as_table()).and_then(|t| t.rows[0].props.del).unwrap();
    assert!(s.doc.revisions[del_rev as usize].move_name.is_none());
    let end = s.doc.end_of(StoryRef::Body);
    s.sel = Selection::caret(end);
    run(&mut s, "edit.paste", json!({}));
    let pasted = s.doc.body.iter().filter_map(|b| b.as_table()).next_back().unwrap();
    let ins_rev = pasted.rows[0].props.ins.unwrap();
    assert!(s.doc.revisions[ins_rev as usize].move_name.is_none());
    let kinds: Vec<String> = report(&mut s).iter().filter(|c| c["row"] == json!(true)).map(|c| c["kind"].as_str().unwrap().to_string()).collect();
    assert_eq!(kinds, ["delete", "delete", "insert", "insert"]);
}

#[test]
fn deleting_a_selection_over_a_table_you_inserted_takes_it_away() {
    let mut s = Session::new(wordcraft_doc::Document::from_text("Before\nAfter"));
    run(&mut s, "review.trackChanges", json!({"value": true}));
    s.sel = Selection::caret(Pos { story: StoryRef::Body, path: Path(vec![1]), off: 0 });
    run(&mut s, "insert.table", json!({"rows": 2, "cols": 2}));
    s.sel = Selection {
        anchor: Pos { story: StoryRef::Body, path: Path(vec![0]), off: 6 },
        focus: Pos { story: StoryRef::Body, path: Path(vec![2]), off: 0 },
    };
    run(&mut s, "text.delete", json!({}));
    assert!(s.doc.body.iter().all(|b| b.as_table().is_none()), "the author's own inserted table just goes");
}

#[test]
fn insert_row_at_words_row_limit_is_refused_in_words() {
    let mut s = Session::new(wordcraft_doc::Document::new());
    run(&mut s, "insert.table", json!({"rows": 2, "cols": 1}));
    run(&mut s, "review.trackChanges", json!({"value": true}));
    let wordcraft_doc::Block::Table(t) = std::sync::Arc::make_mut(&mut s.doc.body[0]) else { panic!() };
    let row = t.rows[0].clone();
    t.rows.resize(wordcraft_doc::table::MAX_ROWS, row);
    caret_in(&mut s, 4, 0);
    let e = s.run("table.insertRowBelow", &json!({})).unwrap_err().to_string();
    assert!(e.contains("at most 32767") && e.contains("Word's limit"), "{e}");
    assert!(table(&s).rows.iter().all(|r| r.props.ins.is_none()), "no existing row marked");
    caret_in(&mut s, (wordcraft_doc::table::MAX_ROWS - 1) as u32, 0);
    let e = s.run("text.tab", &json!({})).unwrap_err().to_string();
    assert!(e.contains("Word's limit"), "{e}");
}

fn cell_rows(l: &wordcraft_layout::DocLayout, page: usize) -> Vec<usize> {
    let mut v: Vec<usize> = l.pages[page]
        .items
        .iter()
        .filter_map(|it| match it {
            wordcraft_layout::Placed::Cell { row, table, .. } if table.0.len() == 1 => Some(*row),
            _ => None,
        })
        .collect();
    v.dedup();
    v
}

#[test]
fn no_markup_reads_each_rows_own_properties_after_a_hidden_row() {
    // A header row tracked as deleted: with No Markup, the rows after it are not repeated as header rows on page 2
    let mut s = Session::new(wordcraft_doc::Document::new());
    run(&mut s, "insert.table", json!({"rows": 80, "cols": 2}));
    let wordcraft_doc::Block::Table(t) = std::sync::Arc::make_mut(&mut s.doc.body[0]) else { panic!() };
    t.rows[0].props.header = true;
    run(&mut s, "review.trackChanges", json!({"value": true}));
    caret_in(&mut s, 0, 0);
    run(&mut s, "table.deleteRow", json!({}));
    let l = wordcraft_layout::layout(
        &s.doc,
        &mut wordcraft_layout::LayoutCache::new(),
        &wordcraft_layout::LayoutOptions { hide_deleted: true, ..Default::default() },
    );
    assert!(l.pages.len() > 1, "the table runs onto page 2");
    let p2 = cell_rows(&l, 1);
    assert!(!p2.contains(&1) && !p2.contains(&0), "no row repeated as a header on page 2: {p2:?}");
    // With the markup the header row is there and repeats
    let l = wordcraft_layout::layout(&s.doc, &mut wordcraft_layout::LayoutCache::new(), &wordcraft_layout::LayoutOptions::default());
    assert_eq!(cell_rows(&l, 1).first(), Some(&0), "the header row repeats with the markup");
}

#[test]
fn a_vertical_merge_that_starts_in_a_deleted_row_starts_at_the_next_row_in_the_final_text() {
    let mut s = Session::new(wordcraft_doc::Document::new());
    run(&mut s, "insert.table", json!({"rows": 3, "cols": 2}));
    for (r, c, t) in [(0, 1, "B1"), (1, 1, "B2"), (2, 0, "A3"), (2, 1, "B3")] {
        caret_in(&mut s, r, c);
        run(&mut s, "text.insert", json!({"text": t}));
    }
    s.sel = Selection {
        anchor: Pos { story: StoryRef::Body, path: Path(vec![0, 0, 0, 0]), off: 0 },
        focus: Pos { story: StoryRef::Body, path: Path(vec![0, 1, 0, 0]), off: 0 },
    };
    run(&mut s, "table.merge", json!({}));
    caret_in(&mut s, 0, 0);
    run(&mut s, "text.insert", json!({"text": "AM"}));
    run(&mut s, "review.trackChanges", json!({"value": true}));
    caret_in(&mut s, 0, 1);
    run(&mut s, "table.deleteRow", json!({}));
    let html = String::from_utf8(wordcraft_formats::export_with("html", &s.doc, &Default::default()).unwrap().unwrap()).unwrap();
    let row_of = |text: &str| html.split("<tr").find(|r| r.contains(text)).unwrap_or_default().to_string();
    let r = row_of("B2");
    assert_eq!(r.matches("<td").count() + r.matches("<th").count(), 2, "B2 stays in column 2: {html}");
    assert!(!html.contains("B1") && !html.contains("AM"), "{html}");
    // The final-text layout draws a start for the merge (a cell that is not covered) in row 2
    let l = wordcraft_layout::layout(
        &s.doc,
        &mut wordcraft_layout::LayoutCache::new(),
        &wordcraft_layout::LayoutOptions { hide_deleted: true, ..Default::default() },
    );
    let first = l.pages[0].items.iter().find_map(|it| match it {
        wordcraft_layout::Placed::Cell { row: 1, cell: 0, covered, .. } => Some(*covered),
        _ => None,
    });
    assert_eq!(first, Some(false), "row 2's first cell starts the merge");
}

#[test]
fn a_table_whose_every_row_is_deleted_is_not_in_the_final_text() {
    let mut s = tracked();
    run(&mut s, "table.deleteTable", json!({}));
    let html = String::from_utf8(wordcraft_formats::export_with("html", &s.doc, &Default::default()).unwrap().unwrap()).unwrap();
    assert!(!html.contains("<table"), "{html}");
    let tex = String::from_utf8(wordcraft_formats::export_with("tex", &s.doc, &Default::default()).unwrap().unwrap()).unwrap();
    assert!(!tex.contains("tabular"), "{tex}");
    use wordcraft_formats::whiq_preview::{Options, Window, render_html, render_markdown};
    let without = Options { markup: false, ..Options::default() };
    let html = render_html(&s.doc, &without, Window::Part(1)).unwrap().text;
    assert!(!html.contains("<table"), "{html}");
    let md = render_markdown(&s.doc, &without, Window::Part(1)).unwrap().text;
    assert!(!md.contains('|'), "{md}");
}

#[test]
fn printing_without_markup_leaves_the_deleted_row_out() {
    let mut s = tracked();
    caret_in(&mut s, 1, 0);
    run(&mut s, "table.deleteRow", json!({}));
    assert_eq!(cell_rows(&s.export_layout_with(false), 0), [0, 2], "printed without markup: the final text");
    assert_eq!(cell_rows(&s.export_layout_with(true), 0), [0, 1, 2], "with Print Markup: the row, marked");
}

#[test]
fn the_inspector_the_document_inspect_the_reviewing_pane_and_compare_know_the_rows() {
    let mut s = tracked();
    caret_in(&mut s, 0, 0);
    run(&mut s, "table.insertRowBelow", json!({}));
    caret_in(&mut s, 3, 0);
    run(&mut s, "table.deleteRow", json!({}));
    // Document Inspector: the empty inserted row and the deleted row are revisions
    let r = run(&mut s, "file.inspect", json!({}));
    assert_eq!(r["found"]["revisions"], 2, "the two rows, each one change with its text: {r}");
    // document.inspect lists the rows' marks
    let r = run(&mut s, "document.inspect", json!({}));
    let tr = &r["blocks"][0]["trackedRows"];
    assert_eq!(tr, &json!([{"row": 1, "kind": "insert", "author": "Reviewer"}, {"row": 3, "kind": "delete", "author": "Reviewer"}]), "{r}");
    // The Reviewing Pane flags the row changes
    let list = run(&mut s, "review.changes", json!({}));
    assert_eq!(list.as_array().unwrap().iter().filter(|c| c["row"] == json!(true)).count(), 2, "{list}");
    // Compare: a table only in the revised document is inserted rows
    let mut c = Session::new(wordcraft_doc::Document::from_text("Intro"));
    let dir = std::env::temp_dir().join(format!("wc-rows-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("revised.docx");
    let mut rev = Session::new(wordcraft_doc::Document::from_text("Intro"));
    rev.sel = Selection::caret(rev.doc.end_of(StoryRef::Body));
    run(&mut rev, "text.newParagraph", json!({}));
    run(&mut rev, "insert.table", json!({"rows": 2, "cols": 1}));
    run(&mut rev, "text.insert", json!({"text": "New"}));
    std::fs::write(&path, crate::io::save_bytes("revised.docx", &rev.doc).unwrap()).unwrap();
    run(&mut c, "review.compare", json!({"path": path.to_str().unwrap()}));
    assert!(table(&c).rows.iter().all(|r| r.props.ins.is_some()), "compared: the new table's rows inserted");
    run(&mut c, "review.rejectAll", json!({}));
    assert!(c.doc.body.iter().all(|b| b.as_table().is_none()), "rejected: the table goes");
    // Saving where a row has no mark says so
    for ext in ["rtf", "odt"] {
        let out = run(&mut s, "file.saveAs", json!({"path": dir.join(format!("rows.{ext}")).to_str().unwrap()}));
        assert!(out["notKept"].as_str().is_some_and(|n| n.contains("Save as .docx")), "{ext}: {out}");
    }
    let out = run(&mut s, "file.saveAs", json!({"path": dir.join("rows.docx").to_str().unwrap()}));
    assert!(out.get("notKept").is_none(), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}
