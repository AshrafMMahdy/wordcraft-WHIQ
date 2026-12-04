//! Item 29.8: what a save writes otherwise and loses nothing by is not reported as lost by the round-trip check (`open`'s
//! `would_drop`); next to each rule, what is lost still is. All markup is synthetic.

use std::io::Write;

use wordcraft_docx::roundtrip;

const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn zip(parts: &[(&str, String)]) -> Vec<u8> {
    let mut zw = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, text) in parts {
        zw.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        zw.write_all(text.as_bytes()).unwrap();
    }
    zw.finish().unwrap().into_inner()
}

fn rels(list: &[(&str, &str)]) -> String {
    let body: String =
        list.iter().enumerate().map(|(i, (t, x))| format!(r#"<Relationship Id="rId{}" Type="{REL}/{t}" Target="{x}"/>"#, i + 1)).collect();
    format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{body}</Relationships>"#)
}

/// A package: the body, the notes (separator notes always, a real footnote when `note`), the comments part's body, and whether the
/// empty custom properties and the empty relationship parts are there.
fn package(body: &str, sep_marks: bool, note: Option<bool>, comments: Option<&str>, empty_parts: bool) -> Vec<u8> {
    let mark = if sep_marks { "<w:r><w:footnoteRef/></w:r>" } else { "" };
    let real = match note {
        Some(with_mark) => format!(
            r#"<w:footnote w:id="1"><w:p>{}<w:r><w:t>See clause 4.</w:t></w:r></w:p></w:footnote>"#,
            if with_mark { "<w:r><w:footnoteRef/></w:r>" } else { "" }
        ),
        None => String::new(),
    };
    let footnotes = format!(
        r#"<w:footnotes {W}><w:footnote w:type="separator" w:id="-1"><w:p>{mark}<w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p>{mark}<w:r><w:continuationSeparator/></w:r></w:p></w:footnote>{real}</w:footnotes>"#
    );
    let mut doc_rels = vec![("footnotes", "footnotes.xml")];
    let mut root_rels = vec![("officeDocument", "word/document.xml")];
    let mut parts =
        vec![("word/document.xml", format!(r#"<w:document {W}><w:body>{body}</w:body></w:document>"#)), ("word/footnotes.xml", footnotes)];
    if let Some(c) = comments {
        doc_rels.push(("comments", "comments.xml"));
        parts.push(("word/comments.xml", format!(r#"<w:comments {W}>{c}</w:comments>"#)));
    }
    if empty_parts {
        root_rels.push(("custom-properties", "docProps/custom.xml"));
        parts.push((
            "docProps/custom.xml",
            r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"/>"#.to_string(),
        ));
        parts.push(("word/_rels/footnotes.xml.rels", rels(&[])));
    }
    parts.push(("word/_rels/document.xml.rels", rels(&doc_rels)));
    parts.push(("_rels/.rels", rels(&root_rels)));
    zip(&parts)
}

fn row(header: &str, text: &str) -> String {
    format!(r#"<w:tr>{header}<w:tc><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc></w:tr>"#)
}

#[test]
fn what_a_save_writes_otherwise_is_not_a_loss() {
    let off = r#"<w:trPr><w:tblHeader w:val="false"/></w:trPr>"#;
    let on = "<w:trPr><w:tblHeader/></w:trPr>";
    let body = format!("<w:p><w:r><w:t xml:space=\"preserve\">one\ntwo</w:t></w:r></w:p><w:tbl>{}{}</w:tbl>", row(on, "Head"), row(off, "Body"));
    let before = package(&body, true, Some(true), Some(""), true);
    // the line feed written as a space, the row that is no header row written without its mark, the separator lines without a note
    // mark, the empty comments, custom properties and relationships left out
    let body2 = format!("<w:p><w:r><w:t xml:space=\"preserve\">one two</w:t></w:r></w:p><w:tbl>{}{}</w:tbl>", row(on, "Head"), row("", "Body"));
    let after = package(&body2, false, Some(true), None, false);
    let r = roundtrip::compare(&before, &after).unwrap();
    assert!(r.lossless(), "{:#?}", r.summary());
    let json = r.to_json();
    for said in ["word/comments.xml: a part with nothing in it", "docProps/custom.xml: a part with nothing in it", "of the separator lines left out"]
    {
        assert!(json.contains(said), "{said} in {json}");
    }

    // next to each rule, a loss still is one: a real note's mark, a header row's mark, comments that hold a comment
    let comment = r#"<w:comment w:id="0" w:author="A"><w:p><w:r><w:t>Check</w:t></w:r></w:p></w:comment>"#;
    let before = package(&body, true, Some(true), Some(comment), false);
    let body3 = format!("<w:p><w:r><w:t xml:space=\"preserve\">one two</w:t></w:r></w:p><w:tbl>{}{}</w:tbl>", row("", "Head"), row("", "Body"));
    let after = package(&body3, false, Some(false), None, false);
    let r = roundtrip::compare(&before, &after).unwrap();
    let p = r.summary().join("\n");
    for lost in ["missing part word/comments.xml", "lost w:footnoteRef (3 -> 0)", "lost w:tblHeader (1 -> 0)"] {
        assert!(p.contains(lost), "{lost} in {p}");
    }
}

/// WHIQ item 30: a legacy VML shape (`w:pict`) is written back as DrawingML; its VML elements and attributes are rewritten, not
/// lost, and the check says so instead of listing them.
fn vml_check(pict: &str) -> roundtrip::Report {
    let v = r#"xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office""#;
    let body = format!(
        r##"<w:document {W} {v}><w:body><w:p><w:r><w:t>Old box:</w:t></w:r><w:r><w:pict>{pict}</w:pict></w:r></w:p><w:sectPr/></w:body></w:document>"##
    );
    let ct = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let bytes = zip(&[
        ("[Content_Types].xml", ct.to_string()),
        ("_rels/.rels", rels(&[("officeDocument", "word/document.xml")])),
        ("word/document.xml", body),
    ]);
    roundtrip::check(&bytes, "box.docx").unwrap().0
}

#[test]
fn a_legacy_vml_shape_written_as_drawingml_is_not_a_loss() {
    let report = vml_check(
        r##"<v:shapetype id="_x0000_t202" coordsize="21600,21600" o:spt="202" path="m,l,21600r21600,l21600,xe"><v:stroke joinstyle="miter"/><v:path gradientshapeok="t" o:connecttype="rect"/></v:shapetype><v:rect id="r1" o:spid="_x0000_s1026" style="width:50pt;height:20pt" fillcolor="#336699" strokecolor="black"/>"##,
    );
    let summary = report.summary();
    assert!(!summary.iter().any(|l| l.contains("v:") || l.contains("o:") || l.contains("w:pict")), "{summary:?}");
    assert!(
        report.stories.iter().flat_map(|s| &s.benign).any(|b| b.contains("1 legacy VML picture(s) written as DrawingML")),
        "{:?}",
        report.stories
    );
}

#[test]
fn what_drawingml_does_not_take_from_a_vml_shape_is_still_a_loss() {
    // A shadow and a half-transparent fill: the rectangle is drawn, these are not (WHIQ item 30).
    let report = vml_check(r##"<v:rect style="width:50pt;height:20pt" fillcolor="#336699"><v:fill opacity=".5"/><v:shadow on="t"/></v:rect>"##);
    let lost: Vec<&str> = report.stories.iter().flat_map(|s| s.losses.iter().chain(&s.attr_losses)).map(|(k, ..)| k.as_str()).collect();
    assert!(lost.contains(&"v:shadow") && lost.contains(&"v:fill@opacity") && lost.contains(&"v:shadow@on"), "{lost:?}");
    assert!(!lost.iter().any(|k| k.starts_with("v:rect") || *k == "w:pict"), "{lost:?}");
}
