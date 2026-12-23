//! WHIQ (item 78): a file whose styles set no font keeps none, and is laid out in Word's, Times New Roman; it was laid out in our
//! new documents' Aptos, a sans, where Word and LibreOffice show a serif. Nothing is written into the file for it (review of item
//! 78: an unedited file stays as it was). A file with no styles part at all opens as today's Word shows it, with Word's own Normal
//! template — Aptos 12 pt, 8 pt after (ledger point 128 (a), the owner 2026-12-21). Synthetic markup.

use std::io::Write;

use wordcraft_docx::read;

const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
const ROOT_RELS: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
const DOC_RELS: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#;

fn package(styles: Option<&str>) -> Vec<u8> {
    let doc = format!(r#"<w:document {NS}><w:body><w:p><w:r><w:t>Bill of quantities</w:t></w:r></w:p></w:body></w:document>"#);
    let mut parts: Vec<(&str, String)> = vec![("_rels/.rels", ROOT_RELS.into()), ("word/document.xml", doc)];
    if let Some(s) = styles {
        parts.push(("word/_rels/document.xml.rels", DOC_RELS.into()));
        parts.push(("word/styles.xml", format!(r#"<w:styles {NS}>{s}</w:styles>"#)));
    }
    let mut zw = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in parts {
        zw.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zw.write_all(bytes.as_bytes()).unwrap();
    }
    zw.finish().unwrap().into_inner()
}

#[test]
fn a_file_with_no_font_is_in_times_new_roman() {
    // styles, none naming a font
    let d = read(&package(Some(r#"<w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>"#))).unwrap();
    assert_eq!(d.styles.default_chr.font, None);
    assert_eq!(d.styles.default_chr.size, Some(11.0));
    let back = wordcraft_docx::write(&d).unwrap();
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(back)).unwrap();
    let mut styles = String::new();
    std::io::Read::read_to_string(&mut z.by_name("word/styles.xml").unwrap(), &mut styles).unwrap();
    assert!(!styles.contains("Times New Roman"), "no font written in: {styles}");
    // no styles part at all: today's Word's Normal template (ledger point 128 (a))
    let d = read(&package(None)).unwrap();
    assert_eq!(d.styles.default_chr.font.as_deref(), Some("Aptos"));
    assert_eq!(d.styles.default_chr.size, Some(12.0));
    assert_eq!(d.styles.default_para.space_after, Some(8.0));
    assert!(matches!(d.styles.default_para.line_spacing, Some(wordcraft_doc::props::LineSpacing::Multiple(m)) if m > 1.0), "multiple line spacing");
    assert_eq!(wordcraft_doc::styles::FALLBACK_FONT, "Times New Roman");
    assert!(d.styles.get("Normal").is_some(), "the default paragraph style is there");
    // a font the file names is kept
    let d = read(&package(Some(
        r#"<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/></w:rPr></w:rPrDefault></w:docDefaults>"#,
    )))
    .unwrap();
    assert_eq!(d.styles.default_chr.font.as_deref(), Some("Arial"));
}

/// Ledger point 123's sibling: a Word 2003 XML document with Track Changes on (`w:docPr/w:trackRevisions`) keeps it on.
#[test]
fn word_2003_xml_keeps_track_changes_on() {
    let xml = |pr: &str| {
        format!(
            r#"<?xml version="1.0"?><w:wordDocument xmlns:w="http://schemas.microsoft.com/office/word/2003/wordml"><w:docPr>{pr}</w:docPr><w:body><w:p><w:r><w:t>Text</w:t></w:r></w:p></w:body></w:wordDocument>"#
        )
    };
    assert!(wordcraft_docx::read_xml(xml("<w:trackRevisions/>").as_bytes()).unwrap().settings.track_changes);
    assert!(!wordcraft_docx::read_xml(xml("").as_bytes()).unwrap().settings.track_changes);
}
