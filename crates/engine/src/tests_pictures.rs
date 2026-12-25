//! WHIQ (item 72): Picture Border and Compress Pictures as Word does them.

use serde_json::{Value, json};
use wordcraft_doc::para::InlineObject;
use wordcraft_doc::props::Rgb;

use crate::Session;

fn png(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 7 % 256) as u8, (y * 5 % 256) as u8, ((x ^ y) % 256) as u8]));
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(img).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

/// A document holding one picture of `w` × `h` pixels shown `width` points wide, selected.
fn with_picture(w: u32, h: u32, width: f32) -> Session {
    let mut s = Session::new(wordcraft_doc::Document::from_text("Hello"));
    s.run("insert.picture", &json!({"data": crate::cmd::insert::base64_encode(&png(w, h)), "width": width})).unwrap();
    s
}

fn picture(s: &Session) -> InlineObject {
    crate::cmd::objects::selected(s).expect("the picture").1
}

fn refused(s: &mut Session, id: &str, v: Value) -> String {
    let before = s.doc.clone();
    let e = s.run(id, &v).expect_err(id).to_string();
    assert_eq!(s.doc, before, "{id} {v}: refused, nothing changed");
    e
}

#[test]
fn a_picture_border_is_the_pictures_outline_not_its_pixels() {
    let mut s = with_picture(40, 20, 100.0);
    let InlineObject::Image { media: before, .. } = picture(&s) else { panic!() };
    // A colour on a picture with no outline: Word's default weight, said in the answer.
    let r = s.run("picture.border", &json!({"color": "C00000"})).unwrap();
    assert!(r["note"].as_str().unwrap().contains("0.75 pt"), "{r}");
    let InlineObject::Image { media, stroke, stroke_width, float, .. } = picture(&s) else { panic!() };
    assert_eq!((media, stroke, stroke_width), (before.clone(), Some(Rgb(0xC0, 0, 0)), 0.75), "the pixels are not touched");
    assert_eq!(float.effect, [0.375; 4], "room for the outline's outer half, as Word keeps it");
    // The weight alone keeps the colour; the room follows it.
    s.run("picture.border", &json!({"width": 6})).unwrap();
    let InlineObject::Image { stroke, stroke_width, float, .. } = picture(&s) else { panic!() };
    assert_eq!((stroke, stroke_width, float.effect), (Some(Rgb(0xC0, 0, 0)), 6.0, [3.0; 4]));
    // Through .docx: Word's a:ln on the picture, read back.
    let docx = wordcraft_docx::write(&s.doc).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&docx)).unwrap();
    let mut xml = String::new();
    std::io::Read::read_to_string(&mut zip.by_name("word/document.xml").unwrap(), &mut xml).unwrap();
    assert!(xml.contains(r#"<a:ln w="76200"><a:solidFill><a:srgbClr val="C00000"/></a:solidFill></a:ln></pic:spPr>"#), "{xml}");
    let back = wordcraft_docx::read(&docx).unwrap();
    let json = serde_json::to_string(&back.body).unwrap();
    // (ledger point 124) the name the save gave it is read back too
    assert!(
        json.contains(r#""effect":[3.0,3.0,3.0,3.0],"name":"Picture 1"},"crop":[0.0,0.0,0.0,0.0],"stroke":[192,0,0],"stroke_width":6.0"#),
        "{json}"
    );
    // No Outline: the line and its room go.
    s.run("picture.border", &json!({"color": null})).unwrap();
    let InlineObject::Image { stroke, stroke_width, float, .. } = picture(&s) else { panic!() };
    assert_eq!((stroke, stroke_width, float.effect), (None, 0.0, [0.0; 4]));
    // Refused in words: a weight with no outline, nothing sent, Word's range, a colour that is not one.
    let e = refused(&mut s, "picture.border", json!({"width": 2}));
    assert!(e.contains("has no outline") && e.contains("send `color` with `width`"), "{e}");
    let e = refused(&mut s, "picture.border", json!({}));
    assert!(e.contains("send `color`"), "{e}");
    let e = refused(&mut s, "picture.border", json!({"color": "C00000", "width": 2000}));
    assert!(e.contains("`width` is from 0 pt to 1584 pt"), "{e}");
    let e = refused(&mut s, "picture.border", json!({"color": 12}));
    assert!(e.contains("or null for No Outline"), "{e}");
    // Reset Picture discards the border, as Word's does.
    s.run("picture.border", &json!({"color": "0070C0", "width": 3})).unwrap();
    s.run("picture.reset", &json!({})).unwrap();
    let InlineObject::Image { stroke, float, .. } = picture(&s) else { panic!() };
    assert_eq!((stroke, float.effect), (None, [0.0; 4]));
}

#[test]
fn a_shapes_weight_alone_keeps_its_colour() {
    let mut s = Session::new(wordcraft_doc::Document::from_text("Hello"));
    s.run("insert.shape", &json!({"shape": "rect"})).unwrap();
    s.run("shape.outline", &json!({"color": "00B050", "width": 1})).unwrap();
    s.run("shape.outline", &json!({"width": 4})).unwrap();
    let Some((_, InlineObject::Shape { stroke, stroke_width, .. })) = crate::cmd::objects::selected(&s) else { panic!() };
    assert_eq!((stroke, stroke_width), (Some(Rgb(0, 0xB0, 0x50)), 4.0), "it removed the outline before");
    s.run("shape.outline", &json!({"color": null})).unwrap();
    let e = refused(&mut s, "shape.outline", json!({"width": 2}));
    assert!(e.contains("the shape has no outline"), "{e}");
}

#[test]
fn compress_pictures_takes_words_resolutions_for_the_size_shown() {
    // 1440 × 720 px shown 144 pt (2 in) wide: 150 ppi needs 300 × 150.
    let mut s = with_picture(1440, 720, 144.0);
    let r = s.run("picture.compress", &json!({"ppi": 150})).unwrap();
    assert_eq!((r["pictures"].as_u64(), r["resolution"].as_str()), (Some(1), Some("Web, 150 ppi")), "{r}");
    let InlineObject::Image { media, .. } = picture(&s) else { panic!() };
    let img = image::load_from_memory(&s.doc.media.get(&media).unwrap()).unwrap();
    assert_eq!((img.width(), img.height()), (300, 150));
    // At or under the resolution: left as it was, with the reason; never enlarged.
    let r = s.run("picture.compress", &json!({"ppi": 220})).unwrap();
    assert_eq!(r["pictures"], 0, "{r}");
    assert!(r["leftAsTheyWere"][0]["why"].as_str().unwrap().contains("already at or under"), "{r}");
    // No ppi: the document's default resolution, else Word's 220, named in the answer.
    let mut s = with_picture(1440, 720, 144.0);
    let r = s.run("picture.compress", &json!({})).unwrap();
    assert!(r["resolution"].as_str().unwrap().contains("Word's default resolution, 220 ppi"), "{r}");
    let InlineObject::Image { media, .. } = picture(&s) else { panic!() };
    assert_eq!(image::load_from_memory(&s.doc.media.get(&media).unwrap()).unwrap().width(), 440);
    let mut s = with_picture(1440, 720, 144.0);
    s.doc.settings.default_image_dpi = Some(96);
    let r = s.run("picture.compress", &json!({})).unwrap();
    assert!(r["resolution"].as_str().unwrap().contains("the document's default resolution, 96 ppi"), "{r}");
    // A resolution Word does not offer is refused, naming Word's.
    let e = refused(&mut s, "picture.compress", json!({"ppi": 200}));
    assert!(e.contains("330 (HD), 220 (Print), 150 (Web), 96 (E-mail)") && e.contains("highFidelity"), "{e}");
}

#[test]
fn compress_pictures_deletes_cropped_areas_and_reaches_every_picture() {
    let mut s = with_picture(400, 400, 100.0);
    s.run("picture.crop", &json!({"left": 0.5})).unwrap();
    // High fidelity: every pixel kept, only the cropped half deleted.
    let r = s.run("picture.compress", &json!({"ppi": "highFidelity"})).unwrap();
    assert_eq!(r["pictures"], 1, "{r}");
    let InlineObject::Image { media, crop, .. } = picture(&s) else { panic!() };
    assert_eq!(crop, [0.0; 4]);
    let img = image::load_from_memory(&s.doc.media.get(&media).unwrap()).unwrap();
    assert_eq!((img.width(), img.height()), (200, 400));
    // all: every picture in the document, the selected one or not.
    let mut s = with_picture(1000, 1000, 72.0);
    s.run("caret.docEnd", &json!({})).unwrap();
    s.run("insert.picture", &json!({"data": crate::cmd::insert::base64_encode(&png(800, 800)), "width": 72})).unwrap();
    s.run("caret.docStart", &json!({})).unwrap();
    let r = s.run("picture.compress", &json!({"ppi": 96, "all": true})).unwrap();
    assert_eq!(r["pictures"], 2, "{r}");
    let mut sizes = Vec::new();
    s.doc.objects_mut(&|o| matches!(o, InlineObject::Image { .. }), &mut |o| {
        if let InlineObject::Image { media, .. } = o {
            sizes.push(media.clone());
        }
    });
    for m in sizes {
        assert_eq!(image::load_from_memory(&s.doc.media.get(&m).unwrap()).unwrap().width(), 96);
    }
}

/// Item 74: what a drawing keeps of Word's formatting for the save is not in a command's answer (nothing the agent reads or sends).
#[test]
fn a_commands_answer_leaves_out_the_kept_word_xml() {
    let mut s = with_picture(40, 20, 100.0);
    let Some((pos, _)) = crate::cmd::objects::selected(&s) else { panic!() };
    let para = s.doc.para_mut(pos.story, &pos.path).unwrap();
    if let Some(InlineObject::Image { float, .. }) = para.object_at_mut(pos.off) {
        float.kept =
            Some(std::sync::Arc::new(wordcraft_doc::para::DrawingKeep { three_d: "<a:sp3d><a:bevelT/></a:sp3d>".into(), ..Default::default() }));
    }
    let r = s.run("picture.border", &json!({"color": "C00000"})).unwrap();
    assert!(!r.to_string().contains("kept") && !r.to_string().contains("bevelT"), "{r}");
    let InlineObject::Image { float, .. } = picture(&s) else { panic!() };
    assert!(float.kept.is_some(), "still kept for the save");
}

/// A document read from a .docx with a picture holding Word's picture style (an oval, a dashed theme-coloured line, a shadow, a
/// bevel) and a cloud shape with a theme fill, both selectable.
fn styled() -> Session {
    let png = png(4, 2);
    let pic = r#"<a:prstGeom prst="ellipse"><a:avLst/></a:prstGeom><a:ln w="28575"><a:solidFill><a:schemeClr val="accent1"/></a:solidFill><a:prstDash val="dash"/></a:ln><a:effectLst><a:outerShdw blurRad="76200" dist="38100" dir="2700000" algn="tl" rotWithShape="0"><a:prstClr val="black"><a:alpha val="40000"/></a:prstClr></a:outerShdw></a:effectLst><a:sp3d><a:bevelT/></a:sp3d>"#;
    let mut s = with_picture(4, 2, 100.0);
    let docx = wordcraft_docx::write(&s.doc).unwrap();
    // Put Word's style on the picture WordCraft wrote, as Word would.
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&docx)).unwrap();
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        let mut b = Vec::new();
        std::io::Read::read_to_end(&mut f, &mut b).unwrap();
        if f.name() == "word/document.xml" {
            let x = String::from_utf8(b).unwrap();
            let x = x.replacen(r#"<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr>"#, &format!("{pic}</pic:spPr>"), 1);
            b = x.into_bytes();
        }
        out.start_file(f.name(), zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut out, &b).unwrap();
    }
    let bytes = out.finish().unwrap().into_inner();
    let _ = png;
    s.doc = wordcraft_docx::read(&bytes).unwrap();
    s.run("caret.docStart", &json!({})).unwrap();
    s.run("caret.right", &json!({"extend": true})).unwrap();
    s
}

fn saved(s: &Session) -> String {
    let docx = wordcraft_docx::write(&s.doc).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&docx)).unwrap();
    let mut xml = String::new();
    std::io::Read::read_to_string(&mut zip.by_name("word/document.xml").unwrap(), &mut xml).unwrap();
    xml
}

#[test]
fn word_picture_style_through_commands() {
    let s = styled();
    let InlineObject::Image { float, .. } = picture(&s) else { panic!() };
    assert!(float.kept.is_some(), "the picture style is kept on read");
    // A colour picked is that solid colour, even the one read, with the dashes kept.
    let mut s = styled();
    let InlineObject::Image { stroke, .. } = picture(&s) else { panic!() };
    s.run("picture.border", &json!({"color": stroke.unwrap().hex()})).unwrap();
    let out = saved(&s);
    assert!(out.contains(&format!(r#"<a:srgbClr val="{}"/></a:solidFill><a:prstDash val="dash"/>"#, stroke.unwrap().hex())), "{out}");
    assert!(out.contains(r#"prst="ellipse""#) && out.contains("<a:bevelT/>"), "{out}");
    // Reset Picture discards Word's picture style.
    let mut s = styled();
    s.run("picture.reset", &json!({})).unwrap();
    let out = saved(&s);
    assert!(!out.contains(r#"prst="ellipse""#) && !out.contains("bevelT") && !out.contains("outerShdw"), "{out}");
    // Through the .wordcraft JSON and back: the same document, still written with Word's style.
    let s = styled();
    let json = serde_json::to_string(&s.doc).unwrap();
    let back: wordcraft_doc::Document = serde_json::from_str(&json).unwrap();
    assert_eq!(serde_json::to_string(&back).unwrap(), json);
    let InlineObject::Image { float: f1, .. } = picture(&s) else { panic!() };
    let mut s2 = Session::new(back);
    s2.run("caret.docStart", &json!({})).unwrap();
    s2.run("caret.right", &json!({"extend": true})).unwrap();
    let InlineObject::Image { float: f2, .. } = picture(&s2) else { panic!() };
    assert_eq!(f1.kept, f2.kept, "kept the same through JSON");
}

#[test]
fn group_ungroup_and_change_shape_keep_each_members_own() {
    let mut s = styled();
    // Floating, with a second, plain floating picture; both grouped.
    s.run("arrange.wrap", &json!({"wrap": "square"})).unwrap();
    s.run("caret.docEnd", &json!({})).unwrap();
    s.run("insert.picture", &json!({"data": crate::cmd::insert::base64_encode(&png(4, 2)), "width": 60})).unwrap();
    s.run("arrange.wrap", &json!({"wrap": "square"})).unwrap();
    s.run("caret.docEnd", &json!({})).unwrap();
    s.run("select.addObject", &json!({"index": 0})).unwrap();
    s.run("select.addObject", &json!({"index": 1})).unwrap();
    s.run("arrange.group", &json!({})).unwrap();
    let out = saved(&s);
    assert!(out.contains(r#"prst="ellipse""#) && out.contains("<a:bevelT/>"), "a member keeps its picture style in the group\n{out}");
    assert_eq!(out.matches("<a:bevelT/>").count(), 1, "only that member\n{out}");
    s.run("arrange.ungroup", &json!({})).unwrap();
    let out = saved(&s);
    assert_eq!((out.matches(r#"prst="ellipse""#).count(), out.matches("<a:bevelT/>").count()), (1, 1), "each member its own\n{out}");
    // Change Shape takes the new kind's geometry.
    let mut s = Session::new(wordcraft_doc::Document::from_text("Hello"));
    s.run("insert.shape", &json!({"kind": "ellipse"})).unwrap();
    if let Some((pos, _)) = crate::cmd::objects::selected(&s) {
        let para = s.doc.para_mut(pos.story, &pos.path).unwrap();
        if let Some(o) = para.object_at_mut(pos.off)
            && let Some(f) = o.float_mut()
        {
            f.kept = Some(std::sync::Arc::new(wordcraft_doc::para::DrawingKeep {
                geom: Some(r#"<a:prstGeom prst="cloud"><a:avLst/></a:prstGeom>"#.into()),
                geom_kind: Some(wordcraft_doc::para::ShapeKind::Ellipse),
                ..Default::default()
            }));
        }
    }
    assert!(saved(&s).contains(r#"prst="cloud""#));
    s.run("shape.change", &json!({"kind": "ellipse"})).unwrap();
    assert!(saved(&s).contains(r#"prst="ellipse""#) && !saved(&s).contains("cloud"));
}
