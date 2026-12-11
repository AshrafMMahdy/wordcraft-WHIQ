//! WHIQ (item 67): the ranges Word itself takes for the numbers the commands read. A number outside is refused in words naming
//! the range (`p::f32_in`, `p::u64_in`); before, it was moved into a range of our own without a word. Sources: Word's dialogs
//! ("The measurement must be between …"), its object model on Microsoft Learn, and [MS-DOC] / [MS-OI29500] where they bound a field.

// AGREED LIMIT (owner, 2026-11-28): 1584 pt (22 inches) — the largest measurement Word's dialogs take: page size, margins, header
// and footer distance, indents, spacing, tab stops, positions, the size of a shape, picture, chart, canvas or text box, table
// widths and row heights — why: item 26 rule 6, "Necessary limits - agreed" — necessary (Word's own limit).
pub const MEASURE: f32 = 1584.0;

// AGREED LIMIT (owner, 2026-11-28): 7.2 pt (0.1 inch) — the smallest page side Word's Page Setup takes — why: item 26 rule 6 —
// necessary (Word's own limit).
pub const PAGE_MIN: f32 = 7.2;

// AGREED LIMIT (owner, 2026-11-28): 0.75 pt (15 twips) — the smallest side of a picture (Word, [MS-DOC] PICMID) — why: item 26
// rule 6 — necessary (Word's own limit).
pub const PICTURE_MIN: f32 = 0.75;

// AGREED LIMIT (owner, 2026-11-28): 1 to 1638 pt — a font size (Word's Font dialog) — why: item 26 rule 6 — necessary (Word's own
// limit).
pub const FONT_MIN: f32 = 1.0;
pub const FONT_MAX: f32 = 1638.0;

// AGREED LIMIT (owner, 2026-11-28): 0.25 to 6 pt — a line border's width (Word's Borders and Shading, wdLineWidth) — why: item 26
// rule 6 — necessary (Word's own limit).
pub const BORDER_MIN: f32 = 0.25;
pub const BORDER_MAX: f32 = 6.0;

// AGREED LIMIT (owner, 2026-11-28): 31 pt — a page border's distance from the text or page edge (Word's Border and Shading Options)
// — why: item 26 rule 6 — necessary (Word's own limit).
pub const PAGE_BORDER_SPACE: f32 = 31.0;

// AGREED LIMIT (owner, 2026-11-28): 32767 — a numbering start (line numbers, a list level, Set Numbering Value) and a count Word
// keeps in 16 bits (consecutive hyphens) — why: item 26 rule 6 — necessary (Word's own limit, [MS-DOC] 0x7FFF).
pub const SHORT: u64 = 32_767;

// AGREED LIMIT (owner, 2026-11-28): 1 to 16383 — where footnote and endnote numbering starts (Word: "Start At must be between 1 and
// 16383") — why: item 26 rule 6 — necessary (Word's own limit).
pub const NOTE_START_MAX: u64 = 16_383;

// AGREED LIMIT (owner, 2026-11-28): 600 % — the largest character scale and table width in percent (Word's Font ▸ Scale, Table
// Properties ▸ Preferred width) — why: item 26 rule 6 — necessary (Word's own limit).
pub const PERCENT_MAX: f32 = 600.0;

// AGREED LIMIT (owner, 2026-11-28): 35.9 pt (718 twips) — the narrowest text column Word keeps ([MS-DOC] "MUST be at least 718") —
// why: item 26 rule 6 — necessary (Word's own limit).
pub const COLUMN_MIN: f32 = 35.9;

// AGREED LIMIT (owner, 2026-11-28): −163.8 to 1584 pt — a document grid's character spacing over the Normal font ([MS-DOC]
// sprmSDxtCharSpace; the line pitch is wordcraft_doc's MIN_GRID_PITCH / MAX_GRID_PITCH) — why: item 26 rule 6 — necessary (Word's
// own limit).
pub const CHAR_SPACE_MIN: i64 = -670_925;
pub const CHAR_SPACE_MAX: i64 = 6_488_064;

// AGREED LIMIT (owner, 2026-11-28): 21,474 — the most a picture can be cropped outward on a side, as a fraction of it: the file keeps
// a crop as a 32-bit count of 1/100,000ths (a:srcRect, ST_Percentage) — why: item 26 rule 6 — necessary because the file format's
// field holds no more.
pub const CROP_OUT_MAX: f32 = 21_474.0;

use serde_json::Value;

use crate::{CmdError, p};

/// A line border's width (`key`, points): Word's ¼ to 6 pt, `default` when not given; outside, refused in words.
pub fn border_width(v: &Value, key: &str, default: f32) -> Result<f32, CmdError> {
    Ok(p::f32_in(v, key, BORDER_MIN, BORDER_MAX, " pt")?.unwrap_or(default))
}

/// A colour (`key`, RRGGBB): `None` when not given (or null); one that is not RRGGBB is refused in words (it was read as no colour or
/// a default).
pub fn color(v: &Value, key: &str) -> Result<Option<wordcraft_doc::props::Rgb>, CmdError> {
    color_named(v, key, key)
}

/// [`color`], the refusal naming the parameter `name` (its path, `shadow.color`).
pub fn color_named(v: &Value, key: &str, name: &str) -> Result<Option<wordcraft_doc::props::Rgb>, CmdError> {
    match p::str(v, key) {
        None => Ok(None),
        Some(c) => wordcraft_doc::props::Rgb::parse(c).map(Some).ok_or_else(|| {
            CmdError::Params(format!("`{name}` is a colour as RRGGBB (hex, e.g. 1F4E79); it was sent as \"{c}\", so nothing was done"))
        }),
    }
}

/// WHIQ (item 67): `sent` (built from the caller's params) against what the model keeps of it (`kept`, after its own sanitize, which
/// moves each number into Word's range): the same, or refused in words naming each number that would move (it moved without a word).
pub fn as_kept<T: serde::Serialize>(what: &str, sent: &T, kept: &T) -> Result<(), CmdError> {
    let (a, b) = (serde_json::to_value(sent).unwrap_or(Value::Null), serde_json::to_value(kept).unwrap_or(Value::Null));
    let mut out = Vec::new();
    numbers_moved(&a, &b, what, &mut out);
    if out.is_empty() {
        return Ok(());
    }
    Err(CmdError::Params(format!("outside the range Word takes: {}, so nothing was done", out.join("; "))))
}

fn numbers_moved(a: &Value, b: &Value, at: &str, out: &mut Vec<String>) {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) if x != y => out.push(format!("`{at}` was sent as {x}, and the nearest Word takes is {y}")),
        (Value::Object(x), Value::Object(y)) => {
            for (k, v) in x {
                if let Some(w) = y.get(k) {
                    numbers_moved(v, w, &format!("{at}.{k}"), out);
                }
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            for (i, (v, w)) in x.iter().zip(y).enumerate() {
                numbers_moved(v, w, &format!("{at}[{i}]"), out);
            }
        }
        _ => {}
    }
}

/// WHIQ (item 67): a character formatting object (`format.set`, a style's `chr`): each number in Word's range (Font dialog), refused
/// in words otherwise (it was taken as sent, and drawn moved into a narrower range of our own, without a word). `at` names the object.
pub fn check_char(c: &wordcraft_doc::props::CharProps, at: &str) -> Result<(), CmdError> {
    let checks = [
        ("size", c.size, FONT_MIN, FONT_MAX, " pt"),
        ("sizeCs", c.size_cs, FONT_MIN, FONT_MAX, " pt"),
        ("spacing", c.spacing, -MEASURE, MEASURE, " pt"),
        ("position", c.position, -MEASURE, MEASURE, " pt"),
        ("scale", c.scale, 1.0, PERCENT_MAX, " %"),
        ("kern", c.kern, 0.0, FONT_MAX, " pt"),
    ];
    in_ranges(&checks, at)?;
    if let Some(b) = &c.border {
        check_border(b, &format!("{at}.border"))?;
    }
    if let Some(te) = &c.text_effects {
        as_kept(&format!("{at}.textEffects"), te.as_ref(), &te.sanitized())?;
    }
    Ok(())
}

// AGREED LIMIT (owner, 2026-11-28): 31 pt — a paragraph or character border's distance from the text (Word's Borders and Shading ▸
// Options) — why: item 26 rule 6 — necessary (Word's own limit).
const BORDER_SPACE_MAX: f32 = 31.0;

/// A border line: Word's width (¼ to 6 pt) and distance from the text (0 to 31 pt); a line set to none is not judged.
fn check_border(b: &wordcraft_doc::props::Border, at: &str) -> Result<(), CmdError> {
    if !b.is_visible() {
        return Ok(());
    }
    in_ranges(&[("width", Some(b.width), BORDER_MIN, BORDER_MAX, " pt"), ("space", Some(b.space), 0.0, BORDER_SPACE_MAX, " pt")], at)
}

/// WHIQ (item 67): a paragraph formatting object (`para.set`, a style's `para`): each indent, spacing and line spacing in Word's
/// range (Paragraph dialog), refused in words otherwise (it was taken as sent, or a negative spacing read as 0, without a word).
pub fn check_para(x: &wordcraft_doc::props::ParaProps, at: &str) -> Result<(), CmdError> {
    use wordcraft_doc::props::LineSpacing;
    let checks = [
        ("indentLeft", x.indent_left, -MEASURE, MEASURE, " pt"),
        ("indentRight", x.indent_right, -MEASURE, MEASURE, " pt"),
        ("indentFirst", x.indent_first, -MEASURE, MEASURE, " pt"),
        ("spaceBefore", x.space_before, 0.0, MEASURE, " pt"),
        ("spaceAfter", x.space_after, 0.0, MEASURE, " pt"),
        // in characters: what the file keeps (1/100ths of a character, written within 1584 characters)
        ("indentLeftChars", x.indent_left_chars, -MEASURE, MEASURE, " characters"),
        ("indentRightChars", x.indent_right_chars, -MEASURE, MEASURE, " characters"),
        ("indentFirstChars", x.indent_first_chars, -MEASURE, MEASURE, " characters"),
        // Word's Drop Cap (1 to 10 lines; 0 none) and outline levels (1 to 9, and body text)
        ("dropCap", x.drop_cap.map(f32::from), 0.0, 10.0, " lines"),
        ("outlineLevel", x.outline_level.map(f32::from), 0.0, 9.0, ""),
    ];
    in_ranges(&checks, at)?;
    if let Some(b) = &x.borders {
        for (k, side) in
            [("top", &b.top), ("left", &b.left), ("bottom", &b.bottom), ("right", &b.right), ("between", &b.between), ("insideV", &b.inside_v)]
        {
            if let Some(side) = side {
                check_border(side, &format!("{at}.borders.{k}"))?;
            }
        }
    }
    for (i, t) in x.tabs.iter().flatten().enumerate() {
        in_ranges(&[("pos", Some(t.pos), -MEASURE, MEASURE, " pt")], &format!("{at}.tabs[{i}]"))?;
    }
    if let Some(f) = &x.frame {
        let frame = [
            ("w", f.w, 0.0, MEASURE, " pt"),
            ("h", f.h, 0.0, MEASURE, " pt"),
            ("x", Some(f.x), -MEASURE, MEASURE, " pt"),
            ("y", Some(f.y), -MEASURE, MEASURE, " pt"),
        ];
        in_ranges(&frame, &format!("{at}.frame"))?;
    }
    // AGREED LIMIT (owner, 2026-11-28): see para.lineSpacing — Word's Paragraph dialog.
    let ls = match x.line_spacing {
        Some(LineSpacing::AtLeast(v)) => Some(("lineSpacing.atLeast", v, 0.0, MEASURE, " pt")),
        Some(LineSpacing::Exactly(v)) => Some(("lineSpacing.exactly", v, 0.7, MEASURE, " pt")),
        Some(LineSpacing::Multiple(v)) => Some(("lineSpacing.multiple", v, 0.06, 132.0, " lines")),
        None => None,
    };
    match ls {
        Some((k, v, lo, hi, unit)) => in_ranges(&[(k, Some(v), lo, hi, unit)], at),
        None => Ok(()),
    }
}

fn in_ranges(checks: &[(&str, Option<f32>, f32, f32, &str)], at: &str) -> Result<(), CmdError> {
    for &(k, v, lo, hi, unit) in checks {
        if let Some(v) = v
            && !(lo..=hi).contains(&v)
        {
            return Err(CmdError::Params(format!("`{at}.{k}` is from {lo}{unit} to {hi}{unit}; it was sent as {v}{unit}, so nothing was done")));
        }
    }
    Ok(())
}

/// WHIQ (item 67): a number format (`key`, Word's name such as `decimal`, `upperRoman`): `None` when not given; one Word does not
/// have is refused in words naming them (it was read as decimal without a word).
pub fn num_format(v: &Value, key: &str) -> Result<Option<wordcraft_doc::section::NumFormat>, CmdError> {
    use wordcraft_doc::section::NumFormat;
    match p::str(v, key) {
        None => Ok(None),
        Some(f) => NumFormat::ALL.into_iter().find(|n| n.ooxml() == f).map(Some).ok_or_else(|| {
            let all: Vec<&str> = NumFormat::ALL.iter().map(|n| n.ooxml()).collect();
            CmdError::Params(format!("`{key}` is one of {}; it was sent as \"{f}\", so nothing was done", all.join(", ")))
        }),
    }
}
