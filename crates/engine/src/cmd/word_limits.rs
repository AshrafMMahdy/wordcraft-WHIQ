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

// AGREED LIMIT (owner, 2026-11-28): 0.05 to 1584 pt — a document grid's line pitch, and −163.8 to 1584 pt its character pitch over
// the Normal font ([MS-DOC] sprmSDyaLinePitch, sprmSDxtCharSpace) — why: item 26 rule 6 — necessary (Word's own limit).
pub const GRID_PITCH_MIN: f32 = 0.05;
pub const CHAR_SPACE_MIN: i64 = -670_925;
pub const CHAR_SPACE_MAX: i64 = 6_488_064;

use serde_json::Value;

use crate::{CmdError, p};

/// A line border's width (`key`, points): Word's ¼ to 6 pt, `default` when not given; outside, refused in words.
pub fn border_width(v: &Value, key: &str, default: f32) -> Result<f32, CmdError> {
    Ok(p::f32_in(v, key, BORDER_MIN, BORDER_MAX, " pt")?.unwrap_or(default))
}

/// A colour (`key`, RRGGBB): `None` when not given; one that is not RRGGBB is refused in words (it was read as no colour).
pub fn color(v: &Value, key: &str) -> Result<Option<wordcraft_doc::props::Rgb>, CmdError> {
    match p::str(v, key) {
        None => Ok(None),
        Some(c) => wordcraft_doc::props::Rgb::parse(c)
            .map(Some)
            .ok_or_else(|| CmdError::Params(format!("`{key}` is a colour as RRGGBB (hex, e.g. 1F4E79); it was sent as \"{c}\""))),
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
    Err(CmdError::Params(format!("outside the range Word takes: {}", out.join("; "))))
}

fn numbers_moved(a: &Value, b: &Value, at: &str, out: &mut Vec<String>) {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) if x != y => out.push(format!("`{at}` was sent as {x}; Word keeps {y}")),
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
