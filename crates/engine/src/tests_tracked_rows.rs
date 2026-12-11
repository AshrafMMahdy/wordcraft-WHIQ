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
    b.sel = Selection { anchor: Pos { story: StoryRef::Body, path: Path(vec![0, 1, 0, 0]), off: 0 }, focus: Pos { story: StoryRef::Body, path: Path(vec![0, 1, 1, 0]), off: 2 } };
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
    assert!(pasted.rows.iter().all(|r| r.props.ins.is_some() && r.props.del.is_none()), "{:?}", pasted.rows.iter().map(|r| (r.props.ins, r.props.del)).collect::<Vec<_>>());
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
    assert!(xml.contains("<w:trPr><w:ins ") && xml.contains("<w:trPr><w:del ") && xml.contains("w:author=\"Reviewer\""), "{}", &xml[..xml.len().min(3000)]);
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
        let mut r: Vec<usize> =
            s.layout().pages[0].items.iter().filter_map(|i| if let crate::layout::Placed::Cell { row, .. } = i { Some(*row) } else { None }).collect();
        r.dedup();
        r
    };
    let fills = |s: &mut Session, c: wordcraft_doc::props::Rgb| s.layout().pages[0].items.iter().filter(|i| matches!(i, crate::layout::Placed::Fill { color, .. } if *color == c)).count();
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
