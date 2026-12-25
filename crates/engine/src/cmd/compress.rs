//! WHIQ (item 72): Picture Format › Adjust › Compress Pictures, as Word does it. A picture is resampled to a resolution in
//! pixels per inch for the size it is shown at (Word's HD 330, Print 220, Web 150 and E-mail 96 ppi, High fidelity, or the
//! document's default resolution), never enlarged, and its cropped-away areas can be deleted. It replaced a command that shrank
//! the longest side to a pixel count.

use std::collections::HashMap;

use serde_json::{Value, json};
use wordcraft_doc::para::InlineObject;

use super::objects::{MAX_EDIT_PIXELS, selected};
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

/// Word's Compress Pictures resolutions, ppi, with the names its dialog gives them.
const RESOLUTIONS: [(u32, &str); 4] = [(330, "HD"), (220, "Print"), (150, "Web"), (96, "E-mail")];

/// Word's default resolution for a document that names none (File › Options › Advanced › Image Size and Quality).
const WORD_DEFAULT_PPI: u32 = 220;

/// The default resolution Word writes for High fidelity (`w14:defaultImageDpi w14:val="32767"`).
const HIGH_FIDELITY_DPI: u32 = 32_767;

// AGREED LIMIT (owner, 2026-12-12): JPEG quality 92 — a photo Compress Pictures re-saves is a JPEG at this quality — why: Word
// does not publish its own; the same 92 as DeckCraft's agreed JPEG exports (item 26, B4), one JPEG quality across the engines
// (item 72.4) — arbitrary by agreement.
const JPEG_QUALITY: u8 = 92;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("picture.compress", "Compress Pictures", "Picture Format › Adjust", compress)
            .params(
                r#"{"ppi"?: 330|220|150|96|"highFidelity", "deleteCropped"?: bool, "all"?: bool}  (Word's Compress Pictures: each picture resampled to that resolution for the size it is shown at, never enlarged; no ppi: the document's default resolution (Word's 220 ppi when it names none); highFidelity: the pixels kept. deleteCropped (default true): cropped-away areas removed for good. all: every picture in the document, not only the selected one)"#,
            )
            .when(any_picture),
    ]
}

fn any_picture(s: &Session) -> Option<&'static str> {
    let mut any = false;
    for_each_picture(&s.doc, &mut |_, _, _| any = true);
    if any { None } else { Some("the document has no pictures") }
}

/// Every picture in the document (every story, group members too) with the size it is shown at, points.
fn for_each_picture(doc: &wordcraft_doc::Document, f: &mut dyn FnMut(&InlineObject, f32, f32)) {
    fn see(o: &InlineObject, kx: f32, ky: f32, f: &mut dyn FnMut(&InlineObject, f32, f32)) {
        match o {
            InlineObject::Image { w, h, .. } => f(o, w * kx, h * ky),
            InlineObject::Group { w, h, ch_w, ch_h, children, .. } => {
                let (sx, sy) = (if *ch_w > 0.0 { w / ch_w } else { 1.0 }, if *ch_h > 0.0 { h / ch_h } else { 1.0 });
                for c in children {
                    see(&c.obj, kx * sx, ky * sy, f);
                }
            }
            _ => {}
        }
    }
    for blocks in std::iter::once(&doc.body).chain(doc.parts.values().map(|p| &p.blocks)) {
        for b in blocks {
            wordcraft_doc::edit::each_para(b, 0, &mut |p| p.objects.iter().for_each(|o| see(o, 1.0, 1.0, f)));
        }
    }
}

/// What one picture (its bytes, crop and shown size) compresses to, or why it is left as it is.
enum Packed {
    Done { bytes: Vec<u8>, ext: &'static str, crop: [f32; 4] },
    Left(&'static str),
}

/// The key a picture compresses by: the same picture at the same size and crop compresses once.
type Key = (String, [u32; 4], u32, u32);

fn key(media: &str, crop: [f32; 4], w: f32, h: f32) -> Key {
    (media.to_string(), crop.map(f32::to_bits), w.to_bits(), h.to_bits())
}

/// Compress `data`, a picture cropped by `crop` (left, top, right, bottom fractions; negative: Word's crop outward) and shown
/// `w` × `h` points, to `ppi` (`None`: High fidelity, the pixels kept), deleting the cropped-away areas when `delete_cropped`.
fn pack(data: &[u8], crop: [f32; 4], w: f32, h: f32, ppi: Option<u32>, delete_cropped: bool) -> Packed {
    use image::ImageFormat as F;
    let Ok(format) = image::guess_format(data) else { return Packed::Left("not a picture format that is compressed (a metafile or vector picture)") };
    if !matches!(format, F::Png | F::Jpeg | F::Bmp | F::Tiff | F::WebP) {
        return Packed::Left("not a picture format that is compressed (a metafile, vector or GIF picture)");
    }
    let reader = || image::ImageReader::with_format(std::io::Cursor::new(data), format);
    let Ok((iw, ih)) = reader().into_dimensions() else { return Packed::Left("its picture data could not be read") };
    if iw == 0 || ih == 0 {
        return Packed::Left("its picture data could not be read");
    }
    if u64::from(iw) * u64::from(ih) > MAX_EDIT_PIXELS {
        return Packed::Left("larger than 80 million pixels, which is more than a picture is decoded at");
    }
    let Ok(mut img) = reader().decode() else { return Packed::Left("its picture data could not be read") };
    let c = crop.map(|v| if v.is_finite() { v } else { 0.0 });
    // The parts cut away (positive sides); a side cropped outward stays, as space around the picture.
    let cut = c.map(|v| v.clamp(0.0, 1.0));
    let deleting = delete_cropped && cut.iter().any(|v| *v > 0.0) && cut[0] + cut[2] < 1.0 && cut[1] + cut[3] < 1.0;
    let mut new_crop = c;
    if deleting {
        let (fw, fh) = (1.0 - cut[0] - cut[2], 1.0 - cut[1] - cut[3]);
        let x = ((cut[0] * iw as f32).floor() as u32).min(iw - 1);
        let y = ((cut[1] * ih as f32).floor() as u32).min(ih - 1);
        let cw = ((fw * iw as f32).round() as u32).clamp(1, iw - x);
        let ch = ((fh * ih as f32).round() as u32).clamp(1, ih - y);
        img = img.crop_imm(x, y, cw, ch);
        // An outward side is a share of the picture's size, which is now the kept part.
        new_crop = [c[0].min(0.0) / fw, c[1].min(0.0) / fh, c[2].min(0.0) / fw, c[3].min(0.0) / fh];
    }
    let mut resized = false;
    if let Some(ppi) = ppi {
        // The share of the (kept) picture that is shown across and down; the whole picture needs its pixels for that.
        let fx = 1.0 - new_crop[0] - new_crop[2];
        let fy = 1.0 - new_crop[1] - new_crop[3];
        if fx <= 0.0 || fy <= 0.0 {
            return Packed::Left("its crop leaves nothing of it shown");
        }
        let need_w = (w.abs() / 72.0 * ppi as f32 / fx).ceil().max(1.0);
        let need_h = (h.abs() / 72.0 * ppi as f32 / fy).ceil().max(1.0);
        let k = (need_w / img.width() as f32).max(need_h / img.height() as f32);
        if k < 1.0 {
            let nw = ((img.width() as f32 * k).round() as u32).max(1);
            let nh = ((img.height() as f32 * k).round() as u32).max(1);
            img = img.resize_exact(nw, nh, image::imageops::FilterType::Lanczos3);
            resized = true;
        }
    }
    if !resized && !deleting {
        let cropped = cut.iter().any(|v| *v > 0.0);
        return Packed::Left(match (ppi.is_some(), cropped && !delete_cropped) {
            (true, _) => "already at or under that resolution for the size it is shown at",
            (false, true) => "nothing to do at High fidelity with deleteCropped false",
            (false, false) => "nothing to do at High fidelity: nothing is cropped away",
        });
    }
    let alpha = img.color().has_alpha() && img.to_rgba8().pixels().any(|p| p.0[3] < 255);
    let mut out = std::io::Cursor::new(Vec::new());
    let ext = if format == F::Jpeg && !alpha {
        let rgb = img.to_rgb8();
        if image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY).encode_image(&rgb).is_err() {
            return Packed::Left("it could not be saved again");
        }
        "jpeg"
    } else {
        if img.write_to(&mut out, F::Png).is_err() {
            return Packed::Left("it could not be saved again");
        }
        "png"
    };
    let bytes = out.into_inner();
    // Resampling that makes a picture bigger is not done; deleting a cropped area is, as asked.
    if bytes.len() >= data.len() && !deleting {
        return Packed::Left("it would not get smaller");
    }
    Packed::Done { bytes, ext, crop: new_crop }
}

fn compress(s: &mut Session, v: &Value) -> CmdResult {
    let (ppi, named) = match v.get("ppi") {
        None => match s.doc.settings.default_image_dpi {
            Some(HIGH_FIDELITY_DPI) => (None, "the document's default resolution, High fidelity".to_string()),
            Some(d) => (Some(d), format!("the document's default resolution, {d} ppi")),
            None => (Some(WORD_DEFAULT_PPI), format!("Word's default resolution, {WORD_DEFAULT_PPI} ppi (the document names none)")),
        },
        Some(Value::String(t)) if t == "highFidelity" => (None, "High fidelity".to_string()),
        Some(x) => match x.as_u64().and_then(|n| RESOLUTIONS.iter().find(|(r, _)| u64::from(*r) == n)) {
            Some((r, name)) => (Some(*r), format!("{name}, {r} ppi")),
            None => {
                let list: Vec<String> = RESOLUTIONS.iter().map(|(r, n)| format!("{r} ({n})")).collect();
                return Err(CmdError::Params(format!(
                    "`ppi` is one of Word's resolutions, {}, or \"highFidelity\" (or left out for the document's default); it was sent as {x}, so nothing was done",
                    list.join(", ")
                )));
            }
        },
    };
    let delete_cropped = p::bool(v, "deleteCropped").unwrap_or(true);
    let all = p::bool(v, "all").unwrap_or(false);
    // The pictures to compress, with the size each is shown at.
    let mut wanted: Vec<(String, [f32; 4], f32, f32, bool)> = Vec::new();
    if all {
        for_each_picture(&s.doc, &mut |o, w, h| {
            if let InlineObject::Image { media, crop, ole, .. } = o {
                wanted.push((media.clone(), *crop, w, h, ole.is_some()));
            }
        });
    } else {
        match selected(s) {
            Some((_, InlineObject::Image { media, crop, w, h, ole, .. })) => wanted.push((media, crop, w, h, ole.is_some())),
            _ => return Err(CmdError::Disabled("select a picture, or send all: true for every picture in the document".into())),
        }
    }
    let mut done: HashMap<Key, (String, [f32; 4])> = HashMap::new();
    let mut seen: HashMap<Key, ()> = HashMap::new();
    let mut left: Vec<Value> = Vec::new();
    let (mut before, mut after) = (0u64, 0u64);
    for (media, crop, w, h, ole) in &wanted {
        let k = key(media, *crop, *w, *h);
        if seen.insert(k.clone(), ()).is_some() {
            continue;
        }
        if *ole {
            left.push(json!({"picture": media, "why": "the picture of an embedded object, which is kept with its object"}));
            continue;
        }
        let Some(data) = s.doc.media.get(media) else {
            left.push(json!({"picture": media, "why": "its picture data is missing"}));
            continue;
        };
        match pack(&data, *crop, *w, *h, ppi, delete_cropped) {
            Packed::Done { bytes, ext, crop } => {
                before += data.len() as u64;
                after += bytes.len() as u64;
                let new = s.doc.add_media(bytes, ext);
                done.insert(k, (new, crop));
            }
            Packed::Left(why) => left.push(json!({"picture": media, "why": why})),
        }
    }
    let count = wanted.iter().filter(|(m, c, w, h, _)| done.contains_key(&key(m, *c, *w, *h))).count();
    if !done.is_empty() {
        apply(s, all, &done);
    }
    let mut out = json!({
        "pictures": count,
        "resolution": named,
        "deleteCropped": delete_cropped,
        "bytesBefore": before,
        "bytesAfter": after,
    });
    if !left.is_empty() {
        out["leftAsTheyWere"] = Value::Array(left);
    }
    if after > before {
        out["note"] =
            json!("the compressed pictures take more room than before: deleting a cropped area saved a picture again, at more bytes than it had");
    }
    Ok(out)
}

/// Put each compressed picture in place of its original (the selected one, or every picture).
fn apply(s: &mut Session, all: bool, done: &HashMap<Key, (String, [f32; 4])>) {
    fn swap(o: &mut InlineObject, kx: f32, ky: f32, done: &HashMap<Key, (String, [f32; 4])>) {
        match o {
            InlineObject::Image { media, crop, w, h, .. } => {
                if let Some((new, c)) = done.get(&key(media, *crop, *w * kx, *h * ky)) {
                    *media = new.clone();
                    *crop = *c;
                }
            }
            InlineObject::Group { w, h, ch_w, ch_h, children, .. } => {
                let (sx, sy) = (if *ch_w > 0.0 { *w / *ch_w } else { 1.0 }, if *ch_h > 0.0 { *h / *ch_h } else { 1.0 });
                for c in children.iter_mut() {
                    swap(&mut c.obj, kx * sx, ky * sy, done);
                }
            }
            _ => {}
        }
    }
    if all {
        s.doc.objects_mut(&|o| matches!(o, InlineObject::Image { .. } | InlineObject::Group { .. }), &mut |o| swap(o, 1.0, 1.0, done));
    } else if let Some((pos, _)) = selected(s)
        && let Ok(para) = s.doc.para_mut(pos.story, &pos.path)
        && let Some(o) = para.object_at_mut(pos.off)
    {
        swap(o, 1.0, 1.0, done);
        para.touch();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 7 % 256) as u8, (y * 5 % 256) as u8, ((x ^ y) % 256) as u8]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn size(bytes: &[u8]) -> (u32, u32) {
        let i = image::load_from_memory(bytes).unwrap();
        (i.width(), i.height())
    }

    #[test]
    fn a_picture_is_resampled_for_the_size_it_is_shown_at() {
        // 2000 × 1000 px shown 1 × 0.5 inch: 150 ppi needs 150 × 75.
        let Packed::Done { bytes, ext, crop } = pack(&png(2000, 1000), [0.0; 4], 72.0, 36.0, Some(150), true) else { panic!() };
        assert_eq!((size(&bytes), ext, crop), ((150, 75), "png", [0.0; 4]));
        // Already small enough, and High fidelity with nothing cropped: left, with the reason.
        assert!(matches!(pack(&png(100, 50), [0.0; 4], 72.0, 36.0, Some(150), true), Packed::Left(w) if w.starts_with("already")));
        assert!(matches!(pack(&png(2000, 1000), [0.0; 4], 72.0, 36.0, None, true), Packed::Left(_)));
        assert!(matches!(pack(b"<svg xmlns='http://www.w3.org/2000/svg'/>", [0.0; 4], 72.0, 72.0, Some(96), true), Packed::Left(_)));
    }

    #[test]
    fn cropped_areas_are_deleted_or_kept() {
        let src = png(400, 400);
        // The left half cropped away, the right half shown 2 inches wide at 100 ppi: 200 px of the kept half.
        let Packed::Done { bytes, crop, .. } = pack(&src, [0.5, 0.0, 0.0, 0.0], 144.0, 288.0, Some(100), true) else { panic!() };
        assert_eq!((size(&bytes), crop), ((200, 400), [0.0; 4]));
        // Kept: the whole picture, scaled so the shown half has its pixels.
        let Packed::Done { bytes, crop, .. } = pack(&src, [0.5, 0.0, 0.0, 0.0], 72.0, 72.0, Some(100), false) else { panic!() };
        assert_eq!((size(&bytes).0, crop), (200, [0.5, 0.0, 0.0, 0.0]));
        // High fidelity deletes the cropped area and keeps every pixel of the rest.
        let Packed::Done { bytes, .. } = pack(&src, [0.25, 0.0, 0.25, 0.0], 72.0, 72.0, None, true) else { panic!() };
        assert_eq!(size(&bytes), (200, 400));
        // A side cropped outward (space round the picture) stays, as a share of the kept part.
        let Packed::Done { bytes, crop, .. } = pack(&src, [0.5, -0.1, 0.0, 0.0], 72.0, 72.0, None, true) else { panic!() };
        assert_eq!(size(&bytes), (200, 400));
        assert!((crop[1] + 0.1).abs() < 1e-6 && crop[0] == 0.0, "{crop:?}");
    }
}
