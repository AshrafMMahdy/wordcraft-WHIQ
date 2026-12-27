//! WHIQ (point 158): an OLE object's preview picture is one part under its own name, and saving the
//! saved file again names it the same — Word's own files hold `w:object` with a VML `v:imagedata`
//! picture and an `o:OLEObject` (ECMA-376 Part 4 §9.2, Part 1 §17.3.3.19). Synthetic markup.

use std::io::Write;

use wordcraft_docx::{read, write};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

fn package() -> Vec<u8> {
    let doc = format!(
        r##"<w:document xmlns:w="{W}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office"><w:body><w:p><w:r><w:t>Before</w:t></w:r></w:p><w:p><w:r><w:object w:dxaOrig="1440" w:dyaOrig="1440"><v:shape id="_x0000_i1025" type="#_x0000_t75" style="width:72pt;height:72pt" o:ole=""><v:imagedata r:id="rId4" o:title=""/></v:shape><o:OLEObject Type="Embed" ProgID="Package" ShapeID="_x0000_i1025" DrawAspect="Icon" ObjectID="_1700000001" r:id="rId5"/></w:object></w:r></w:p></w:body></w:document>"##
    );
    let ct = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="emf" ContentType="image/x-emf"/><Default Extension="bin" ContentType="application/vnd.openxmlformats-officedocument.oleObject"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    let drels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.emf"/><Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject" Target="embeddings/oleObject1.bin"/></Relationships>"#;
    let mut emf = vec![1u8, 0, 0, 0, 108, 0, 0, 0];
    emf.extend([0u8; 32]);
    emf.extend(b" EMF");
    emf.extend([0u8; 64]);
    let mut ole = vec![0xd0u8, 0xcf, 0x11, 0xe0];
    ole.extend([0u8; 508]);
    let mut zw = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in [
        ("[Content_Types].xml", ct.as_bytes().to_vec()),
        ("_rels/.rels", rels.as_bytes().to_vec()),
        ("word/document.xml", doc.into_bytes()),
        ("word/_rels/document.xml.rels", drels.as_bytes().to_vec()),
        ("word/media/image1.emf", emf),
        ("word/embeddings/oleObject1.bin", ole),
    ] {
        zw.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zw.write_all(&bytes).unwrap();
    }
    zw.finish().unwrap().into_inner()
}

fn names(docx: &[u8]) -> Vec<String> {
    let z = zip::ZipArchive::new(std::io::Cursor::new(docx)).unwrap();
    let mut n: Vec<String> = z.file_names().map(str::to_string).collect();
    n.sort();
    n
}

#[test]
fn an_ole_objects_preview_keeps_its_name_through_every_save() {
    let once = write(&read(&package()).unwrap()).unwrap();
    let twice = write(&read(&once).unwrap()).unwrap();
    let n = names(&once);
    assert!(n.contains(&"word/media/image1.emf".to_string()), "{n:?}");
    assert_eq!(n.iter().filter(|x| x.starts_with("word/media/")).count(), 1, "one picture part: {n:?}");
    assert_eq!(names(&twice), n, "saving the saved file again names every part the same");
}
