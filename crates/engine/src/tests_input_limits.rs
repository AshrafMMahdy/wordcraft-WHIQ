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
    s.run("table.style", &json!({"style": "Grid Table 4 Accent 1"})).unwrap();
    assert!(s.doc.styles.get("GridTable4-Accent1").is_some());
    // A paragraph style is not a table style
    let e = refused(&mut s, "insert.table", json!({"style": "Normal"}));
    assert!(e.contains("no table style `Normal`"), "{e}");
    // A name that is neither the file's nor Word's is still refused
    let e = refused(&mut s, "table.style", json!({"style": "No Such Style"}));
    assert!(e.contains("no table style") && e.contains("the table styles are:") && e.contains("Grid Table 1 Light"), "{e}");
    // New Table Style based on a built-in the file lacks
    s.doc.styles.styles.retain(|x| x.id != "ListTable3-Accent1");
    s.run("table.newStyle", &json!({"name": "Mine", "basedOn": "List Table 3 Accent 1", "apply": false})).unwrap();
    assert!(s.doc.styles.get("ListTable3-Accent1").is_some());
}

/// Word's exact top / bottom margin (negative in the file and in Page Setup): kept through
/// .docx, laid out with the body at the margin however tall the header is, set by a negative
/// margin.
#[test]
fn an_exact_margin_is_kept_and_laid_out() {
    let mut s = s();
    let tall = (0..12).map(|i| format!("Header line {i}")).collect::<Vec<_>>().join("\n");
    s.run("insert.header", &json!({"text": tall})).unwrap();
    s.run("layout.margins", &json!({"top": 36})).unwrap();
    let pushed = s.layout().pages[0].body.y;
    assert!(pushed > 100.0, "a tall header pushes a normal margin's body down: {pushed}");
    s.run("layout.margins", &json!({"top": -36})).unwrap();
    let sp = crate::cmd::page::sect(&s);
    assert_eq!((sp.margin_top, sp.top_exact), (36.0, true));
    assert_eq!(s.layout().pages[0].body.y, 36.0, "the exact margin: the body starts at it");
    // a margin not sent keeps its exactness; a positive one ends it
    s.run("layout.margins", &json!({"left": 80})).unwrap();
    assert!(crate::cmd::page::sect(&s).top_exact);
    let xml = wordcraft_docx::write(&s.doc).unwrap();
    let back = wordcraft_docx::read(&xml).unwrap();
    let bs = back.sections().last().map(|(_, sp)| (*sp).clone()).unwrap();
    assert_eq!((bs.margin_top, bs.top_exact, bs.bottom_exact), (36.0, true, false), "kept through .docx");
    s.run("layout.margins", &json!({"top": 36})).unwrap();
    assert!(!crate::cmd::page::sect(&s).top_exact);
    let e = refused(&mut s, "layout.margins", json!({"top": -2000}));
    assert!(e.contains("`top` is from -1584 to 1584 pt"), "{e}");
    let e = refused(&mut s, "layout.margins", json!({"left": -5}));
    assert!(e.contains("`left` is from 0 to 1584 pt"), "{e}");
}

/// Word's crop outward (a negative side, space around the picture): taken, kept through .docx;
/// a crop that leaves nothing of the picture is refused.
#[test]
fn a_picture_cropped_outward_is_kept() {
    use wordcraft_doc::para::InlineObject;
    let mut s = s();
    let img = image::RgbaImage::from_pixel(20, 10, image::Rgba([200, 0, 0, 255]));
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    s.run("insert.picture", &json!({"data": crate::cmd::insert::base64_encode(&png), "width": 100})).unwrap();
    s.run("picture.crop", &json!({"left": -0.25, "width": 125})).unwrap();
    let Some((_, InlineObject::Image { crop, w, .. })) = crate::cmd::objects::selected(&s) else { panic!("the picture") };
    assert_eq!((crop, w), ([-0.25, 0.0, 0.0, 0.0], 125.0));
    let docx = wordcraft_docx::write(&s.doc).unwrap();
    let back = wordcraft_docx::read(&docx).unwrap();
    let json = serde_json::to_string(&back.body).unwrap();
    assert!(json.contains("\"crop\":[-0.25,0.0,0.0,0.0]"), "kept through .docx");
    let e = refused(&mut s, "picture.crop", json!({"left": 0.6, "right": 0.5}));
    assert!(e.contains("leaves nothing of the picture"), "{e}");
    // cropped in on one side and out on the other: some of the picture shows
    s.run("picture.crop", &json!({"left": 0.9, "right": -2})).unwrap();
}

/// A wrong type stops the command where it is read, before it acts — also a command that does not
/// edit the document — and the refusal names the parameter by its path.
#[test]
fn a_wrong_type_stops_the_command_before_it_acts() {
    let mut s = s();
    s.run("text.insert", &json!({"text": "Hello"})).unwrap();
    let before = s.sel.clone();
    let e = s.run("caret.left", &json!({"extend": "yes"})).unwrap_err().to_string();
    assert!(e.contains("`extend` takes true or false"), "{e}");
    assert_eq!(s.sel, before, "the caret did not move");
    let dir = std::env::temp_dir().join(format!("wc67-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("out.docx");
    let e = s.run("file.saveAs", &json!({"path": out.to_string_lossy(), "markup": "yes"})).unwrap_err().to_string();
    assert!(e.contains("`markup` takes true or false"), "{e}");
    assert!(!out.exists(), "no file was written");
    let _ = std::fs::remove_dir_all(&dir);
    // the same key read right in one object and wrong in another: refused, named by its path
    s.run("insert.shape", &json!({"shape": "rect"})).unwrap();
    let e = s.run("shape.effects", &json!({"shadow": {"transparency": "x"}, "glow": {"transparency": 50}})).unwrap_err().to_string();
    assert!(e.contains("`shadow.transparency` takes a number"), "{e}");
}

/// The blind review's cases (item 67): each value outside Word's range refused in words, each one
/// inside taken, nothing cut or read as a default without a word.
#[test]
fn the_review_cases_are_refused_in_words_or_taken() {
    let mut s = s();
    s.run("text.insert", &json!({"text": "Héllo world"})).unwrap();
    // whole formatting objects: Word's ranges
    let e = refused(&mut s, "format.set", json!({"props": {"size": 5000}}));
    assert!(e.contains("`props.size` is from 1 pt to 1638 pt"), "{e}");
    s.run("format.set", &json!({"props": {"spacing": 500}})).unwrap();
    let e = refused(&mut s, "para.set", json!({"props": {"indentLeft": 5000}}));
    assert!(e.contains("`props.indentLeft`"), "{e}");
    let e = refused(&mut s, "para.set", json!({"props": {"spaceBefore": -50}}));
    assert!(e.contains("`props.spaceBefore` is from 0 pt"), "{e}");
    // the grid: Word's 0.05 pt pitch; characters a line checked
    s.run("layout.documentGrid", &json!({"type": "lines", "linePitch": 0.5})).unwrap();
    let e = refused(&mut s, "layout.documentGrid", json!({"type": "linesAndChars", "charsPerLine": 10000}));
    assert!(e.contains("10000 characters a line"), "{e}");
    // page numbers: any start, a format Word has
    s.run("layout.pageNumberFormat", &json!({"start": 200000})).unwrap();
    assert_eq!(crate::cmd::page::sect(&s).page_num_start, Some(200000));
    let e = refused(&mut s, "layout.pageNumberFormat", json!({"format": "roman"}));
    assert!(e.contains("`format` is one of") && e.contains("upperRoman"), "{e}");
    // colours that are not RRGGBB
    let e = refused(&mut s, "para.shading", json!({"color": "yellow"}));
    assert!(e.contains("`color` is a colour as RRGGBB"), "{e}");
    // an offset inside a character (é is two bytes: 1..3)
    let e = refused(&mut s, "caret.set", json!({"pos": {"block": 0, "off": 2}}));
    assert!(e.contains("inside a character") && e.contains("off 1"), "{e}");
    // position past Word's 22 in
    s.run("insert.shape", &json!({"shape": "rect"})).unwrap();
    let e = refused(&mut s, "arrange.position", json!({"x": 100000}));
    assert!(e.contains("`x` is from -1584 pt to 1584 pt"), "{e}");
    let e = refused(&mut s, "arrange.position", json!({"preset": "centre"}));
    assert!(e.contains("`preset` is one of"), "{e}");
}

#[test]
fn tables_past_63_columns_and_without_table_grid() {
    use wordcraft_doc::StyleKind;
    let mut s = s();
    // a file without Table Grid: a new table brings it in
    s.doc.styles.styles.retain(|x| x.kind != StyleKind::Table);
    s.run("insert.table", &json!({"rows": 1, "cols": 63})).unwrap();
    assert!(s.doc.styles.get("TableGrid").is_some(), "Table Grid added on first use");
    let e = refused(&mut s, "table.insertColumnRight", json!({}));
    assert!(e.contains("Word's most"), "{e}");
    let e = refused(&mut s, "table.split", json!({"columns": 5}));
    assert!(e.contains("past Word's 63 columns"), "{e}");
}

#[test]
fn a_picture_too_tall_at_the_width_asked_is_refused() {
    let mut s = s();
    let img = image::RgbaImage::from_pixel(10, 1000, image::Rgba([0, 0, 0, 255]));
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let data = crate::cmd::insert::base64_encode(&png);
    let e = refused(&mut s, "insert.picture", json!({"data": data, "width": 100}));
    assert!(e.contains("would be 10000.0 pt tall"), "{e}");
    // no width: fitted into the text area, as Word inserts it
    let r = s.run("insert.picture", &json!({"data": data})).unwrap();
    let h = r["height"].as_f64().unwrap() as f32;
    assert!(h <= crate::cmd::page::sect(&s).text_height() + 0.01, "{r}");
}

/// The second review's cases (item 67).
#[test]
fn the_second_review_cases() {
    use wordcraft_doc::smart_art::MAX_LEVEL;
    let mut s = s();
    // a wrong type leaves Find's options as they were (they are set as they are read)
    s.run("edit.find", &json!({"text": "Hello"})).unwrap();
    let e = s.run("edit.find", &json!({"text": "gamma", "wholeWord": "yes"})).unwrap_err().to_string();
    assert!(e.contains("`wholeWord` takes true or false"), "{e}");
    assert_eq!(s.find.query, "Hello", "the query is as it was");
    // an offset that is not a whole number is no position
    let e = refused(&mut s, "caret.set", json!({"pos": {"block": 0, "off": "5"}}));
    assert!(e.contains("`pos` is a position"), "{e}");
    // a guide's offset may be slightly negative (one from Word reads so); a raise below the baseline is refused
    s.run("select.all", &json!({})).unwrap();
    s.run("format.phonetic", &json!({"ruby": "ha", "offset": -0.4})).unwrap();
    let e = refused(&mut s, "format.phonetic", json!({"ruby": "ha", "offset": -500}));
    assert!(e.contains("below the text's baseline"), "{e}");
    // turning the page says when an exact margin becomes an ordinary one
    s.run("layout.margins", &json!({"top": -50})).unwrap();
    let r = s.run("layout.orientation", &json!({"value": "landscape"})).unwrap();
    assert!(r["note"].as_str().is_some_and(|n| n.contains("exact top or bottom margin")), "{r}");
    assert!(!crate::cmd::page::sect(&s).top_exact);
    let e = refused(&mut s, "layout.orientation", json!({"value": "sideways"}));
    assert!(e.contains("portrait or landscape"), "{e}");
    // a SmartArt sub-item under the deepest level
    let items: Vec<Value> = (0..=MAX_LEVEL).map(|l| json!({"text": format!("L{l}"), "level": l})).collect();
    s.run("insert.smartArt", &json!({"layout": "hierarchy", "items": items})).unwrap();
    let e = refused(&mut s, "smartArt.addShape", json!({"after": MAX_LEVEL, "below": true, "text": "x"}));
    assert!(e.contains("deepest level"), "{e}");
    // whole paragraph objects: the rest of their fields
    s.run("caret.set", &json!({"pos": {"block": 0, "off": 0}})).unwrap();
    for (props, what) in [
        (json!({"dropCap": 200}), "`props.dropCap`"),
        (json!({"outlineLevel": 200}), "`props.outlineLevel`"),
        (json!({"borders": {"top": {"style": "single", "width": 1000, "space": 1}}}), "`props.borders.top.width`"),
        (json!({"tabs": [{"pos": 99999}]}), "`props.tabs[0].pos`"),
        (json!({"indentLeftChars": 1e9}), "`props.indentLeftChars`"),
    ] {
        let e = refused(&mut s, "para.set", json!({"props": props}));
        assert!(e.contains(what), "{what}: {e}");
    }
    let e = refused(&mut s, "format.set", json!({"props": {"border": {"style": "single", "width": 100, "space": 0}}}));
    assert!(e.contains("`props.border.width`"), "{e}");
}

#[test]
fn a_crop_outward_past_what_the_file_holds_is_refused() {
    let mut s = s();
    let img = image::RgbaImage::from_pixel(20, 10, image::Rgba([200, 0, 0, 255]));
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    s.run("insert.picture", &json!({"data": crate::cmd::insert::base64_encode(&png)})).unwrap();
    let e = refused(&mut s, "picture.crop", json!({"left": -1e30}));
    assert!(e.contains("is at least -21474"), "{e}");
    s.run("picture.crop", &json!({"left": 0.97})).unwrap();
}

/// WHIQ (item 70): a paragraph mark's own change, resolved by its id, is that mark (it took the tracked text before it, so the
/// mark stayed tracked while reported resolved), here before a table; every story's changes are listed and resolved.
#[test]
fn a_paragraph_marks_change_resolves_itself() {
    use wordcraft_doc::{Revision, RevisionKind};
    let mut s = s();
    s.run("caret.set", &json!({"pos": {"block": 0, "off": 5}})).unwrap();
    s.run("insert.table", &json!({"rows": 1, "cols": 2})).unwrap();
    s.doc.revisions =
        vec![Revision::new(RevisionKind::Insert, "Ann", "2026-12-11T09:00:00Z"), Revision::new(RevisionKind::Insert, "Ann", "2026-12-11T09:01:00Z")];
    let p = s.doc.para_mut(wordcraft_doc::StoryRef::Body, &wordcraft_doc::Path::top(0)).unwrap();
    for r in &mut p.runs {
        r.props.ins = Some(0);
    }
    p.mark.ins = Some(1);
    let rep = s.run("review.changeReport", &json!({})).unwrap();
    let mark = rep["changes"].as_array().unwrap().iter().find(|c| c["text"] == "").expect("the mark's change")["id"].clone();
    s.run("review.resolve", &json!({"accept": true, "ids": [mark]})).unwrap();
    let p = s.doc.para(wordcraft_doc::StoryRef::Body, &wordcraft_doc::Path::top(0)).unwrap();
    assert!(p.mark.ins.is_none(), "the mark is accepted");
    assert!(p.runs.iter().all(|r| r.props.ins == Some(0)), "the text's own change is not");
    let r = s.run("review.resolve", &json!({"accept": true, "all": true})).unwrap();
    assert_eq!(r["remaining"], 0);
    let p = s.doc.para(wordcraft_doc::StoryRef::Body, &wordcraft_doc::Path::top(0)).unwrap();
    assert!(p.runs.iter().all(|r| r.props.ins.is_none()));
}

#[test]
fn changes_in_a_footnote_are_listed_and_resolved() {
    use wordcraft_doc::{Revision, RevisionKind};
    let mut s = s();
    s.run("caret.set", &json!({"pos": {"block": 0, "off": 5}})).unwrap();
    s.run("references.footnote", &json!({"text": "A note"})).unwrap();
    s.doc.revisions = vec![Revision::new(RevisionKind::Delete, "Bob", "2026-12-11T10:00:00Z")];
    let (&id, part) = s.doc.parts.iter_mut().find(|(_, p)| p.kind == wordcraft_doc::PartKind::Footnote).expect("the footnote");
    let p = std::sync::Arc::make_mut(part.blocks.first_mut().unwrap());
    let wordcraft_doc::Block::Para(p) = p else { panic!("a paragraph") };
    for r in &mut p.runs {
        r.props.del = Some(0);
    }
    let rep = s.run("review.changeReport", &json!({})).unwrap();
    let ch = &rep["changes"][0];
    assert_eq!((ch["in"].as_str(), ch["kind"].as_str(), ch["author"].as_str()), (Some("footnote 1"), Some("delete"), Some("Bob")), "{rep}");
    assert_eq!(ch["location"]["start"]["story"], json!({"part": id}));
    let r = s.run("review.resolve", &json!({"accept": true, "all": true})).unwrap();
    let listed = rep["changes"].as_array().map(Vec::len);
    assert_eq!((r["resolved"].as_array().map(Vec::len), r["remaining"].as_u64()), (listed, Some(0)), "{r}");
    assert!(!s.doc.plain_text(wordcraft_doc::StoryRef::Part(id)).contains("A note"), "the deletion accepted");
}

/// WHIQ (item 70): Reject All with several identical changes (empty paragraphs inserted by one author at one time): each is
/// resolved, though their ids renumber as others go (one was left as "tried").
#[test]
fn identical_changes_are_all_resolved() {
    use wordcraft_doc::{Revision, RevisionKind};
    for accept in [false, true] {
        let mut s = Session::new(wordcraft_doc::Document::from_text("A\n\n\n\n\nB\n\n\nC"));
        s.doc.revisions = vec![Revision::new(RevisionKind::Insert, "Ann", "2026-12-11T09:00:00Z")];
        for i in [1usize, 2, 3, 4, 6, 7] {
            s.doc.para_mut(wordcraft_doc::StoryRef::Body, &wordcraft_doc::Path::top(i)).unwrap().mark.ins = Some(0);
        }
        let n = s.run("review.changeReport", &json!({})).unwrap()["changes"].as_array().unwrap().len();
        let r = s.run("review.resolve", &json!({"accept": accept, "all": true})).unwrap();
        assert_eq!(r["remaining"], 0, "accept {accept}: {r}");
        assert_eq!(r["resolved"].as_array().map(Vec::len), Some(n), "accept {accept}: every change listed once: {r}");
        // asked by id: only that one
        let mut s = Session::new(wordcraft_doc::Document::from_text("A\n\n\nB"));
        s.doc.revisions = vec![Revision::new(RevisionKind::Insert, "Ann", "2026-12-11T09:00:00Z")];
        for i in [1usize, 2] {
            s.doc.para_mut(wordcraft_doc::StoryRef::Body, &wordcraft_doc::Path::top(i)).unwrap().mark.ins = Some(0);
        }
        let rep = s.run("review.changeReport", &json!({})).unwrap();
        let first = rep["changes"][0]["id"].clone();
        let r = s.run("review.resolve", &json!({"accept": accept, "ids": [first]})).unwrap();
        assert_eq!(r["remaining"], 1, "accept {accept}: only the change asked for: {r}");
    }
}

/// Item 70 review: a document of paragraphs, with Ann's (0) and Bob's (1) revisions.
fn two_authors(text: &str) -> Session {
    use wordcraft_doc::{Revision, RevisionKind};
    let mut s = Session::new(wordcraft_doc::Document::from_text(text));
    s.doc.revisions =
        vec![Revision::new(RevisionKind::Insert, "Ann", "2026-12-11T09:00:00Z"), Revision::new(RevisionKind::Delete, "Bob", "2026-12-11T10:00:00Z")];
    s
}

fn para(s: &mut Session, i: usize) -> &mut wordcraft_doc::Paragraph {
    s.doc.para_mut(wordcraft_doc::StoryRef::Body, &wordcraft_doc::Path::top(i)).unwrap()
}

fn ids(rep: &Value, f: impl Fn(&Value) -> bool) -> Vec<Value> {
    rep["changes"].as_array().unwrap().iter().filter(|c| f(c)).map(|c| c["id"].clone()).collect()
}

#[test]
fn text_inserted_by_one_and_deleted_by_another_is_two_changes() {
    // Ann inserted "NEW", Bob deleted it: Ann's insertion and Bob's deletion, each resolved on its own (it was Ann's alone, and
    // accepting it applied Bob's deletion)
    let mut s = two_authors("Keep NEW end");
    para(&mut s, 0).format(5, 8, &|c| (c.ins, c.del) = (Some(0), Some(1))).unwrap();
    let rep = s.run("review.changeReport", &json!({})).unwrap();
    assert_eq!(rep["authors"], json!(["Ann", "Bob"]), "{rep}");
    let ann = ids(&rep, |c| c["author"] == "Ann" && c["kind"] == "insert");
    assert_eq!(ann.len(), 1, "{rep}");
    assert_eq!(ids(&rep, |c| c["author"] == "Bob" && c["kind"] == "delete").len(), 1, "{rep}");
    let r = s.run("review.resolve", &json!({"accept": true, "ids": ann})).unwrap();
    assert_eq!((r["resolved"].as_array().map(Vec::len), r["remaining"].as_u64()), (Some(1), Some(1)), "{r}");
    assert_eq!(para(&mut s, 0).text, "Keep NEW end", "the text stays, Bob's deletion still to decide");
    assert!(para(&mut s, 0).runs.iter().any(|x| x.props.del == Some(1) && x.props.ins.is_none()));
    s.run("review.resolve", &json!({"accept": false, "author": "Bob"})).unwrap();
    assert_eq!(para(&mut s, 0).text, "Keep NEW end");
    assert!(para(&mut s, 0).runs.iter().all(|x| x.props.ins.is_none() && x.props.del.is_none()));
    // Accepting Bob's deletion takes the text, and with it Ann's insertion, which the answer says
    let mut s = two_authors("Keep NEW end");
    para(&mut s, 0).format(5, 8, &|c| (c.ins, c.del) = (Some(0), Some(1))).unwrap();
    let r = s.run("review.resolve", &json!({"accept": true, "author": "Bob"})).unwrap();
    assert_eq!((r["resolved"].as_array().map(Vec::len), r["remaining"].as_u64()), (Some(1), Some(0)), "{r}");
    assert_eq!(para(&mut s, 0).text, "Keep  end");
}

#[test]
fn resolving_an_insertion_leaves_a_formatting_change_on_it() {
    use wordcraft_doc::{Revision, RevisionKind};
    let mut s = two_authors("Plain NEW tail");
    s.doc.revisions.push(Revision::new(RevisionKind::Format, "Bob", "2026-12-11T10:00:00Z"));
    let p = para(&mut s, 0);
    p.format(6, 9, &|c| {
        c.ins = Some(0);
        c.bold = Some(true);
        c.fmt_change = wordcraft_doc::props::PropChange::boxed(2, Default::default());
    })
    .unwrap();
    let rep = s.run("review.changeReport", &json!({})).unwrap();
    let ins = ids(&rep, |c| c["kind"] == "insert");
    let r = s.run("review.resolve", &json!({"accept": true, "ids": ins})).unwrap();
    assert_eq!(r["remaining"], 1, "Bob's formatting stays: {r}");
    // Rejecting Bob's formatting alone keeps Ann's inserted text
    let mut s = two_authors("Plain NEW tail");
    s.doc.revisions.push(Revision::new(RevisionKind::Format, "Bob", "2026-12-11T10:00:00Z"));
    para(&mut s, 0)
        .format(6, 9, &|c| {
            c.ins = Some(0);
            c.bold = Some(true);
            c.fmt_change = wordcraft_doc::props::PropChange::boxed(2, Default::default());
        })
        .unwrap();
    let r = s.run("review.resolve", &json!({"accept": false, "kind": "format"})).unwrap();
    assert_eq!(r["remaining"], 1, "{r}");
    assert_eq!(para(&mut s, 0).text, "Plain NEW tail");
    assert!(para(&mut s, 0).runs.iter().any(|x| x.props.ins == Some(0) && x.props.bold.is_none()));
}

#[test]
fn a_paragraph_deleted_whole_goes_whole_by_id_too() {
    // "Bravo" and its mark deleted, then a numbered list: resolving the changes one by one gives what Accept All gives (the mark
    // was resolved before its text, so "Charlie" took Bravo's formatting and lost its number)
    let text = "Alpha\nBravo\nCharlie\nDelta";
    let build = || {
        let mut s = two_authors(text);
        s.sel = crate::Selection {
            anchor: wordcraft_doc::Pos { story: wordcraft_doc::StoryRef::Body, path: wordcraft_doc::Path::top(2), off: 0 },
            focus: wordcraft_doc::Pos { story: wordcraft_doc::StoryRef::Body, path: wordcraft_doc::Path::top(3), off: 5 },
        };
        s.run("para.numbering", &json!({})).unwrap();
        let p = para(&mut s, 1);
        p.format(0, 5, &|c| c.del = Some(1)).unwrap();
        p.mark.del = Some(1);
        s
    };
    for accept in [true, false] {
        let mut by_id = build();
        let rep = by_id.run("review.changeReport", &json!({})).unwrap();
        for id in ids(&rep, |_| true) {
            by_id.run("review.resolve", &json!({"accept": accept, "ids": [id]})).unwrap();
        }
        let mut all = build();
        all.run(if accept { "review.acceptAll" } else { "review.rejectAll" }, &json!({})).unwrap();
        let md = |s: &mut Session| s.run("document.markdown", &json!({})).unwrap()["markdown"].as_str().unwrap().to_string();
        assert_eq!(md(&mut by_id), md(&mut all), "accept {accept}");
    }
}

#[test]
fn the_view_without_markup_is_the_accepted_text() {
    // A deleted mark with its text kept joins the next paragraph; a deleted mark on a tab-only paragraph too: both views show what
    // Accept All gives (one showed the paragraphs apart, the other dropped one, and they disagreed on the numbers)
    let text = "Alpha\nBravo\n\t\nCharlie\nDelta";
    let mut s = two_authors(text);
    s.sel = crate::Selection {
        anchor: wordcraft_doc::Pos { story: wordcraft_doc::StoryRef::Body, path: wordcraft_doc::Path::top(0), off: 0 },
        focus: wordcraft_doc::Pos { story: wordcraft_doc::StoryRef::Body, path: wordcraft_doc::Path::top(4), off: 5 },
    };
    s.run("para.numbering", &json!({})).unwrap();
    para(&mut s, 1).mark.del = Some(1);
    para(&mut s, 2).mark.del = Some(1);
    let md = s.run("document.markdown", &json!({"markup": false})).unwrap()["markdown"].as_str().unwrap().to_string();
    let html = s.run("document.preview", &json!({"markup": false})).unwrap()["html"].as_str().unwrap().to_string();
    let mut accepted = Session::new(s.doc.clone());
    accepted.run("review.acceptAll", &json!({})).unwrap();
    let want = accepted.run("document.markdown", &json!({})).unwrap()["markdown"].as_str().unwrap().to_string();
    assert_eq!(md, want);
    assert!(md.contains("BravoCharlie") || md.contains("Bravo\tCharlie") || md.contains("Bravo Charlie"), "{md}");
    assert!(html.contains("Bravo") && !html.contains("<del"), "{html}");
    assert!(s.doc.para(wordcraft_doc::StoryRef::Body, &wordcraft_doc::Path::top(1)).unwrap().mark.del.is_some(), "the document itself is unchanged");
}

/// Item 70 review: mark every run of the first paragraph of part `id` inserted by revision 0.
fn mark_part(s: &mut Session, id: u32) {
    let part = s.doc.parts.get_mut(&id).unwrap();
    for b in part.blocks.iter_mut() {
        if let wordcraft_doc::Block::Para(p) = std::sync::Arc::make_mut(b) {
            for r in &mut p.runs {
                r.props.ins = Some(0);
            }
        }
    }
}

#[test]
fn next_change_reaches_every_story_and_notes_are_named_by_reference() {
    use wordcraft_doc::PartKind;
    // Two footnotes referred to in the opposite order to their ids, a text box, and a header with a higher id than the text box
    let mut s = two_authors("Body text here");
    s.run("caret.set", &json!({"pos": {"block": 0, "off": 14}})).unwrap();
    s.run("references.footnote", &json!({"text": "second"})).unwrap();
    s.run("caret.set", &json!({"pos": {"block": 0, "off": 0}})).unwrap();
    s.run("references.footnote", &json!({"text": "first"})).unwrap();
    // (made after the edits, which take away a part nothing refers to)
    let tb = s.doc.add_part(PartKind::TextBox, vec![wordcraft_doc::para_block(wordcraft_doc::Paragraph::with_text("TB", Default::default()))]);
    let hd = s.doc.add_part(PartKind::Header, vec![wordcraft_doc::para_block(wordcraft_doc::Paragraph::with_text("HD", Default::default()))]);
    s.doc.last_section.headers.default = Some(hd);
    let notes: Vec<u32> = s.doc.parts.iter().filter(|(_, p)| p.kind == PartKind::Footnote).map(|(id, _)| *id).collect();
    for id in [tb, hd].into_iter().chain(notes) {
        mark_part(&mut s, id);
    }
    let rep = s.run("review.changeReport", &json!({})).unwrap();
    let list: Vec<(String, String)> = rep["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["in"].as_str().unwrap().to_string(), c["text"].as_str().unwrap().trim().to_string()))
        .collect();
    assert_eq!(
        list,
        [("Header -Section 1-", "HD"), ("text box 1", "TB"), ("footnote 1", "first"), ("footnote 2", "second")]
            .map(|(a, b)| (a.to_string(), b.to_string())),
        "{rep}"
    );
    // Next Change goes through them in that order and comes round; Previous the other way
    s.run("caret.set", &json!({"pos": {"block": 0, "off": 0}})).unwrap();
    let mut seen = Vec::new();
    for _ in 0..5 {
        s.run("review.nextChange", &json!({})).unwrap();
        seen.push(s.sel.anchor.story);
    }
    let order: Vec<wordcraft_doc::StoryRef> =
        rep["changes"].as_array().unwrap().iter().map(|c| serde_json::from_value(c["location"]["start"]["story"].clone()).unwrap()).collect();
    assert_eq!(seen[..4], order[..], "Next");
    assert_eq!(seen[4], order[0], "round again");
    let mut back = Vec::new();
    for _ in 0..4 {
        s.run("review.previousChange", &json!({})).unwrap();
        back.push(s.sel.anchor.story);
    }
    assert_eq!(back, [order[3], order[2], order[1], order[0]], "Previous");
}

#[test]
fn a_row_change_in_a_header_ends_in_the_header() {
    use wordcraft_doc::PartKind;
    // The body has a longer cell at the same path: the row's end was read from the body
    let mut s = two_authors("Body");
    s.run("caret.set", &json!({"pos": {"block": 0, "off": 4}})).unwrap();
    s.run("insert.table", &json!({"rows": 1, "cols": 2})).unwrap();
    let table = s.doc.body.iter().find(|b| b.as_table().is_some()).unwrap().clone();
    let tp = s.doc.body.iter().position(|b| b.as_table().is_some()).unwrap();
    let mut t = table.as_table().unwrap().clone();
    t.rows[0].props.ins = Some(0);
    for (i, cell) in t.rows[0].cells.iter_mut().enumerate() {
        cell.blocks = vec![wordcraft_doc::para_block(wordcraft_doc::Paragraph::with_text(if i == 0 { "ab" } else { "cd" }, Default::default()))];
    }
    let hd = s.doc.add_part(
        PartKind::Header,
        vec![wordcraft_doc::para_block(wordcraft_doc::Paragraph::new()), std::sync::Arc::new(wordcraft_doc::Block::Table(t))],
    );
    s.doc.last_section.headers.default = Some(hd);
    // A long text in the body's last cell at the same path
    let body_cell = wordcraft_doc::Path(vec![tp as u32, 0, 1, 0]);
    s.doc.para_mut(wordcraft_doc::StoryRef::Body, &body_cell).unwrap().insert_text(0, "a much longer cell text", &Default::default()).unwrap();
    let rep = s.run("review.changeReport", &json!({})).unwrap();
    let ch = &rep["changes"][0];
    assert_eq!((ch["text"].as_str(), ch["row"].as_bool()), (Some("ab\ncd"), Some(true)), "{rep}");
    assert_eq!(ch["location"]["end"]["off"], 2, "{rep}");
    let r = s.run("review.resolve", &json!({"accept": false, "all": true})).unwrap();
    assert_eq!(r["remaining"], 0, "{r}");
    assert!(s.doc.parts[&hd].blocks.iter().all(|b| b.as_table().is_none()), "the rejected row took its table");
}

#[test]
fn a_comment_in_a_footnote_is_found_there() {
    let mut s = two_authors("Body");
    s.run("caret.set", &json!({"pos": {"block": 0, "off": 4}})).unwrap();
    s.run("references.footnote", &json!({"text": "Note text"})).unwrap();
    let id = *s.doc.parts.iter().find(|(_, p)| p.kind == wordcraft_doc::PartKind::Footnote).unwrap().0;
    s.sel = crate::Selection {
        anchor: wordcraft_doc::Pos { story: wordcraft_doc::StoryRef::Part(id), path: wordcraft_doc::Path::top(0), off: 0 },
        focus: wordcraft_doc::Pos { story: wordcraft_doc::StoryRef::Part(id), path: wordcraft_doc::Path::top(0), off: 4 },
    };
    s.run("review.newComment", &json!({"text": "on the note"})).unwrap();
    let rep = s.run("review.changeReport", &json!({})).unwrap();
    let c = &rep["comments"][0];
    assert_eq!(c["in"], "footnote 1", "{rep}");
    assert_eq!(c["location"]["story"], json!({"part": id}), "{rep}");
}

#[test]
fn one_call_reads_every_range_before_it_changes_anything() {
    // Ann inserted "0123456789" and later "ABC" (one revision), Bob deleted "345" inside the first: accepting Ann's first insertion
    // and Bob's deletion together moved "ABC" under the first insertion's old range, and accepted it too
    let mut s = two_authors("0123456789 ABC end");
    let p = para(&mut s, 0);
    p.format(0, 10, &|c| c.ins = Some(0)).unwrap();
    p.format(11, 14, &|c| c.ins = Some(0)).unwrap();
    p.format(3, 6, &|c| c.del = Some(1)).unwrap();
    let rep = s.run("review.changeReport", &json!({})).unwrap();
    let first = ids(&rep, |c| c["text"] == "0123456789");
    let bob = ids(&rep, |c| c["author"] == "Bob");
    let r = s.run("review.resolve", &json!({"accept": true, "ids": [first[0].clone(), bob[0].clone()]})).unwrap();
    assert_eq!((r["resolved"].as_array().map(Vec::len), r["remaining"].as_u64()), (Some(2), Some(1)), "{r}");
    assert_eq!(para(&mut s, 0).text, "0126789 ABC end");
    let rep = s.run("review.changeReport", &json!({})).unwrap();
    assert_eq!(rep["changes"][0]["text"], "ABC", "Ann's other insertion is still to decide: {rep}");
    // Rejecting both at the same start: only those two
    let mut s = two_authors("Keep ABCDEFGHIJ XYZ end");
    let p = para(&mut s, 0);
    p.format(5, 15, &|c| c.ins = Some(0)).unwrap();
    p.format(5, 8, &|c| c.del = Some(1)).unwrap();
    p.format(16, 19, &|c| c.del = Some(1)).unwrap();
    let rep = s.run("review.changeReport", &json!({})).unwrap();
    let pick = ids(&rep, |c| c["text"] == "ABCDEFGHIJ" || c["text"] == "ABC");
    let r = s.run("review.resolve", &json!({"accept": false, "ids": pick})).unwrap();
    assert_eq!(r["resolved"].as_array().map(Vec::len), Some(2), "{r}");
    assert_eq!(para(&mut s, 0).text, "Keep  XYZ end");
    assert!(para(&mut s, 0).runs.iter().any(|x| x.props.del == Some(1)), "Bob's deletion of XYZ stays");
}

#[test]
fn a_mark_inserted_and_deleted_resolves_alone() {
    // Paragraph 0's mark: inserted by Ann, deleted by Bob; paragraph 1's mark deleted by Bob too. Rejecting Ann's insertion joins
    // the paragraphs; Bob's deletion of the second mark, not asked for, stays
    let mut s = two_authors("One\nTwo\nThree");
    para(&mut s, 0).mark.ins = Some(0);
    para(&mut s, 0).mark.del = Some(1);
    para(&mut s, 1).mark.del = Some(1);
    let rep = s.run("review.changeReport", &json!({})).unwrap();
    assert_eq!(rep["changes"].as_array().map(Vec::len), Some(3), "{rep}");
    let first: Vec<Value> = rep["changes"].as_array().unwrap().iter().filter(|c| c["paragraph"] == 0).map(|c| c["id"].clone()).collect();
    let r = s.run("review.resolve", &json!({"accept": false, "ids": first})).unwrap();
    assert_eq!((r["resolved"].as_array().map(Vec::len), r["remaining"].as_u64()), (Some(2), Some(1)), "{r}");
    assert_eq!(para(&mut s, 0).text, "OneTwo");
    assert_eq!(para(&mut s, 0).mark.del, Some(1), "the second mark's deletion came with it, still to decide");
}

#[test]
fn resolving_a_move_by_id_gives_what_accept_all_gives() {
    // A moved paragraph's source left empty goes whole, so the paragraph after it keeps its own style (it joined, and took the
    // moved paragraph's)
    let build = || {
        let mut s = Session::new(wordcraft_doc::Document::new());
        s.run("document.setText", &json!({"text": "Intro\nMoved\nNext"})).unwrap();
        s.run("caret.set", &json!({"pos": {"block": 0, "off": 0}})).unwrap();
        s.run("para.style", &json!({"style": "Heading2"})).unwrap();
        s.run("caret.set", &json!({"pos": {"block": 1, "off": 0}})).unwrap();
        s.run("para.style", &json!({"style": "Heading1"})).unwrap();
        s.run("caret.set", &json!({"pos": {"block": 2, "off": 0}})).unwrap();
        s.run("para.style", &json!({"style": "Heading3"})).unwrap();
        s.run("review.trackChanges", &json!({"value": true})).unwrap();
        s.run("select.range", &json!({"anchor": {"block": 1, "off": 0}, "focus": {"block": 2, "off": 0}})).unwrap();
        s.run("edit.cut", &json!({})).unwrap();
        s.run("caret.set", &json!({"pos": {"block": 0, "off": 0}})).unwrap();
        s.run("edit.paste", &json!({})).unwrap();
        s
    };
    let md = |s: &mut Session| s.run("document.markdown", &json!({})).unwrap()["markdown"].as_str().unwrap().to_string();
    for accept in [true, false] {
        let mut one = build();
        one.run("review.resolve", &json!({"accept": accept, "all": true})).unwrap();
        let mut all = build();
        all.run(if accept { "review.acceptAll" } else { "review.rejectAll" }, &json!({})).unwrap();
        assert_eq!(md(&mut one), md(&mut all), "accept {accept}");
    }
}

#[test]
fn next_change_reaches_changes_inside_others_and_at_one_place() {
    // A paragraph whose formatting changed holds an insertion and a deletion; its mark's formatting and its deletion sit at its
    // end: Next goes through every place in the list, and round
    use wordcraft_doc::{Revision, RevisionKind};
    let mut s = two_authors("Bold text here\nAfter");
    s.doc.revisions.push(Revision::new(RevisionKind::Format, "Cy", "2026-12-11T11:00:00Z"));
    let p = para(&mut s, 0);
    p.props.fmt_change = wordcraft_doc::props::PropChange::boxed(2, Default::default());
    p.format(4, 9, &|c| c.ins = Some(0)).unwrap();
    p.format(9, 14, &|c| c.del = Some(1)).unwrap();
    p.mark.fmt_change = wordcraft_doc::props::PropChange::boxed(2, Default::default());
    p.mark.del = Some(1);
    let rep = s.run("review.changeReport", &json!({})).unwrap();
    let places: std::collections::BTreeSet<String> = rep["changes"].as_array().unwrap().iter().map(|c| c["location"].to_string()).collect();
    s.run("caret.set", &json!({"pos": {"block": 1, "off": 5}})).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..places.len() * 2 {
        let r = s.run("review.nextChange", &json!({})).unwrap();
        seen.insert(json!({"end": r["focus"], "start": r["anchor"]}).to_string());
    }
    assert_eq!(seen, places, "{rep}");
    // No change at all: said, the selection kept
    let mut s = two_authors("Plain");
    let r = s.run("review.nextChange", &json!({})).unwrap();
    assert!(r["note"].as_str().is_some_and(|n| n.contains("no tracked changes")), "{r}");
}

#[test]
fn ids_asked_for_and_left_out_and_identical_changes_renumbered_are_said() {
    // Three identical comma insertions by Ann: resolving the first renumbers the others, which the answer says; an id left out by
    // `author` is reported not found
    let mut s = two_authors("one, two\nthree, four\nfive, six");
    for i in 0..3 {
        let p = para(&mut s, i);
        let at = p.text.find(',').unwrap();
        p.format(at, at + 1, &|c| c.ins = Some(0)).unwrap();
    }
    let rep = s.run("review.changeReport", &json!({})).unwrap();
    let all = ids(&rep, |_| true);
    let r = s.run("review.resolve", &json!({"accept": true, "ids": [all[0].clone()], "author": "Bob"})).unwrap();
    assert_eq!((r["resolved"].as_array().map(Vec::len), r["notFound"].as_array().map(Vec::len)), (Some(0), Some(1)), "{r}");
    let r = s.run("review.resolve", &json!({"accept": true, "ids": [all[0].clone()]})).unwrap();
    assert!(r["note"].as_str().is_some_and(|n| n.contains("renumbered")), "{r}");
    let r = s.run("review.resolve", &json!({"accept": true, "ids": [all[2].clone()]})).unwrap();
    assert!(r["note"].is_null(), "the last of them renumbers nothing: {r}");
}

#[test]
fn a_numbering_change_alone_is_listed() {
    let mut s = two_authors("Item");
    para(&mut s, 0).props.num_change = Some(Box::new(wordcraft_doc::props::NumChange { rev: 0, original: "1.".into() }));
    let rep = s.run("review.changeReport", &json!({})).unwrap();
    assert_eq!((rep["changes"][0]["kind"].as_str(), rep["changes"][0]["author"].as_str()), (Some("format"), Some("Ann")), "{rep}");
    let r = s.run("review.resolve", &json!({"accept": true, "all": true})).unwrap();
    assert_eq!(r["remaining"], 0, "{r}");
    assert!(para(&mut s, 0).props.num_change.is_none());
}
