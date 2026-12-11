//! WHIQ item 67: a number the caller sends is taken as sent or refused in words — a value of another type, or one outside the
//! range Word itself accepts, was read as absent or moved into range without a word (design rules 1 and 2).

use serde_json::{Value, json};

use crate::Session;

fn s() -> Session {
    Session::new(wordcraft_doc::Document::from_text("Hello"))
}

fn refused(s: &mut Session, id: &str, v: Value) -> String {
    let before = s.doc.clone();
    let e = s.run(id, &v).expect_err(id).to_string();
    assert_eq!(s.doc, before, "{id} {v}: refused, nothing changed");
    e
}

#[test]
fn a_parameter_of_another_type_is_refused_in_words() {
    let mut s = s();
    let e = refused(&mut s, "insert.table", json!({"rows": "5", "cols": 2}));
    assert!(e.contains("`rows` takes a whole number (0 or more)") && e.contains("text (\"5\")"), "{e}");
    let e = refused(&mut s, "format.bold", json!({"value": "on"}));
    assert!(e.contains("`value` takes true or false"), "{e}");
    let e = refused(&mut s, "insert.table", json!({"rows": 2.5, "cols": 2}));
    assert!(e.contains("whole number"), "{e}");
    // null is "not given"
    s.run("insert.table", &json!({"rows": null, "cols": 2})).unwrap();
}

#[test]
fn insert_table_takes_words_range_and_says_the_size() {
    let mut s = s();
    let e = refused(&mut s, "insert.table", json!({"rows": 40000, "cols": 2}));
    assert!(e.contains("`rows` is from 1 to 32767"), "{e}");
    let e = refused(&mut s, "insert.table", json!({"rows": 2, "cols": 64}));
    assert!(e.contains("`cols` is from 1 to 63"), "{e}");
    let r = s.run("insert.table", &json!({"rows": 1500})).unwrap();
    assert_eq!((r["rows"].as_u64(), r["cols"].as_u64()), (Some(1500), Some(2)), "more than 1,000 rows, as Word; the default columns said");
}

#[test]
fn insert_spreadsheet_takes_the_callers_rows_only() {
    let mut s = s();
    let e = refused(&mut s, "insert.spreadsheet", json!({}));
    assert!(e.contains("`csv`") && e.contains("required"), "{e}");
    let wide = (0..64).map(|i| i.to_string()).collect::<Vec<_>>().join(",");
    let e = refused(&mut s, "insert.spreadsheet", json!({"csv": wide}));
    assert!(e.contains("64 columns") && e.contains("63 columns"), "{e}");
    s.run("insert.spreadsheet", &json!({"csv": "a,b\n1,2"})).unwrap();
    let t = s.doc.body.iter().find_map(|b| b.as_table()).unwrap();
    assert_eq!((t.rows.len(), t.rows[0].cells.len()), (2, 2));
}

/// A file from another producer holds none of Word's built-in table styles: the first use adds
/// the one used (with its base), as Word does, instead of refusing it.
#[test]
fn a_built_in_table_style_the_file_lacks_is_added_on_first_use() {
    use wordcraft_doc::StyleKind;
    let mut s = s();
    s.doc.styles.styles.retain(|x| x.kind != StyleKind::Table);
    s.run("insert.spreadsheet", &json!({"csv": "a,b\n1,2"})).unwrap();
    let t = s.doc.body.iter().find_map(|b| b.as_table()).unwrap();
    assert_eq!(t.props.style.as_deref(), Some("GridTable1Light"));
    assert!(s.doc.styles.get("GridTable1Light").is_some_and(|x| x.kind == StyleKind::Table), "the style is in the file now");
    for b in s.doc.styles.chain("GridTable1Light") {
        assert!(s.doc.styles.get(&b.id).is_some(), "its base {} too", b.id);
    }
    s.run("table.style", &json!({"style": "Grid Table 4 – Blue"})).unwrap();
    assert!(s.doc.styles.get("GridTable4AccentBlue").is_some());
    // A paragraph style is not a table style
    let e = refused(&mut s, "insert.table", json!({"style": "Normal"}));
    assert!(e.contains("no table style `Normal`"), "{e}");
    // A name that is neither the file's nor Word's is still refused
    let e = refused(&mut s, "table.style", json!({"style": "No Such Style"}));
    assert!(e.contains("no table style"), "{e}");
    // New Table Style based on a built-in the file lacks
    s.doc.styles.styles.retain(|x| x.id != "ListTable3AccentBlue");
    s.run("table.newStyle", &json!({"name": "Mine", "basedOn": "List Table 3 – Blue", "apply": false})).unwrap();
    assert!(s.doc.styles.get("ListTable3AccentBlue").is_some());
}
