//! WHIQ (item 78): a file that sets no font is read in Word's, Times New Roman (and, with no styles at all, Word's 10 pt with no
//! spacing): it was laid out in our new documents' Aptos, a sans, where Word and LibreOffice show a serif. Synthetic markup.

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
    assert_eq!(d.styles.default_chr.font.as_deref(), Some("Times New Roman"));
    assert_eq!(d.styles.default_chr.size, Some(11.0));
    // no styles part at all: Word's defaults
    let d = read(&package(None)).unwrap();
    assert_eq!(d.styles.default_chr.font.as_deref(), Some("Times New Roman"));
    assert_eq!(d.styles.default_chr.size, Some(10.0));
    assert!(d.styles.get("Normal").is_some(), "the default paragraph style is there");
    // a font the file names is kept
    let d = read(&package(Some(
        r#"<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/></w:rPr></w:rPrDefault></w:docDefaults>"#,
    )))
    .unwrap();
    assert_eq!(d.styles.default_chr.font.as_deref(), Some("Arial"));
}
