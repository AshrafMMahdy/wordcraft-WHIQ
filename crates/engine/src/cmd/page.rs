//! Layout tab: page setup (margins, orientation, size, columns), breaks, line numbers, hyphenation.

use serde_json::{Value, json};
use wordcraft_doc::props::{Border, Borders};
use wordcraft_doc::section::{Columns, DocGrid, DocGridType, LineNumbering, MAX_GRID_PITCH, MIN_GRID_PITCH, SectionProps, SectionStart};
use wordcraft_doc::{Block, Pos, StoryRef};

use super::sel_result;
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("layout.margins", "Margins", "Layout › Page Setup", margins).params(
            r#"{"preset"?: "normal|narrow|moderate|wide|mirrored|office2003", "top"?: pt, "bottom"?: pt, "left"?: pt, "right"?: pt, "gutter"?: pt, "mirror"?: bool}"#,
        ),
        CommandSpec::new("layout.orientation", "Orientation", "Layout › Page Setup", |s, v| {
            let land = match p::str(v, "value") {
                Some("landscape") => true,
                Some("portrait") => false,
                None => !sect(s).landscape,
                // WHIQ (item 67): refused in words (it turned the page the other way without a word)
                Some(x) => {
                    return Err(CmdError::Params(format!("`value` is portrait or landscape; it was sent as \"{x}\", so nothing was done")));
                }
            };
            let dropped = std::cell::Cell::new(false);
            let mut out = with_sect(s, |x| dropped.set(x.set_landscape(land) || dropped.get()))?;
            if dropped.get() {
                out["note"] = json!("The exact top or bottom margin is now an ordinary side margin (a side margin is never exact).");
            }
            Ok(out)
        })
        .params(r#"{"value": "portrait|landscape"}"#),
        CommandSpec::new("layout.size", "Size", "Layout › Page Setup", size).params(r#"{"name"?: "Letter|Legal|A4|…", "width"?: pt, "height"?: pt} (each side 7.2–1584 pt, 0.1–22 in, Word's range; the section keeps its orientation)"#),
        CommandSpec::new("layout.columns", "Columns", "Layout › Page Setup", columns)
            .params(
                r#"{"count": n (as many as fit the text width at 0.5 in each), "space"?: pt, "separator"?: bool, "preset"?: "left|right", "widths"?: [[width pt, space after pt], …] (unequal columns; sets the count), "apply"?: "section|document|forward"}"#,
            ),
        CommandSpec::new("layout.break", "Breaks", "Layout › Page Setup", breaks)
            .params(r#"{"kind": "page|column|textWrapping|nextPage|continuous|evenPage|oddPage"}"#),
        CommandSpec::new("layout.lineNumbers", "Line Numbers", "Layout › Page Setup", line_numbers).params(
            r#"{"value"?: "none|continuous|restartPage|restartSection", "start"?: 1-32767, "countBy"?: 1-100, "distance"?: pt (0 = auto)}"#,
        ),
        CommandSpec::new("layout.hyphenation", "Hyphenation", "Layout › Page Setup", hyphenation)
            .params(r#"{"value"?: bool (automatic; toggles when nothing is given), "zone"?: pt, "caps"?: bool (hyphenate words in capitals), "limit"?: n (consecutive hyphens, 0 = no limit)}"#),
        CommandSpec::new("layout.manualHyphenation", "Manual Hyphenation", "Layout › Page Setup › Hyphenation", manual_hyphenation)
            .params(r#"{"from"?: Pos (default: the caret)} → the next word at a line end that could be hyphenated: {"word", "pos", "points": [char index], "suggest": char index} or {"done": true}"#)
            .pure(),
        CommandSpec::new("layout.pageSetup", "Page Setup", "Layout › Page Setup", |s, v| {
            if let Some(props) = v.get("section") {
                let mut new: SectionProps = serde_json::from_value(props.clone()).map_err(|e| CmdError::Params(e.to_string()))?;
                validate_section(&mut new)?;
                return with_sect(s, |x| *x = new.clone());
            }
            s.ui_requests.push(json!({"open": "pageSetup"}));
            Ok(serde_json::to_value(sect(s)).unwrap_or(Value::Null))
        })
        .params(r#"{"section"?: SectionProps} (replaces the whole section, headers and footers included; checked like Size, Margins, Columns, Line Numbers, Footnotes and Page Borders, Word's ranges, each value outside refused in words: page sides 7.2–1584 pt, margins 0–1584 pt (a negative top or bottom one is an exact margin), header/footer/gutter 0–1584 pt, as many columns as fit at 0.5 in with 0–1584 pt gaps, page border width 0.25–6 pt and distance 0–31 pt, note start 1–16383, line numbers start 1–32767, countBy 1–100, distance 0–1584 pt; margins that leave no room for text are refused too)"#),
        CommandSpec::new("layout.verticalAlign", "Vertical Alignment", "Layout › Page Setup › Layout", |s, v| {
            let va = wordcraft_doc::section::PageVAlign::parse(p::str(v, "value").unwrap_or_default());
            with_sect(s, |x| x.valign = va)
        })
        .params(r#"{"value": "top|center|justify|bottom"} (also both|justified; anything else is top). Justified shares each page's spare room between its paragraphs and tables"#),
        CommandSpec::new("layout.sectionRtl", "Right-to-Left Section", "Layout › Page Setup", |s, v| {
            let on = p::bool(v, "value").unwrap_or(!sect(s).rtl);
            with_sect(s, |x| x.rtl = on)
        })
        .params(r#"{"value"?: bool} (true: the section's columns run right to left; without a value it toggles)"#),
        CommandSpec::new("layout.textDirection", "Text Direction", "Layout › Page Setup", text_direction).params(
            r#"{"value"?: "horizontal|down|up"} (also lrTb|tbRl|btLr; down: rotate all text 90°, lines top to bottom stacking right to left; up: 270°; default: the next after the current). In a table cell it turns the selected cells, in a text box the box; anywhere else the section(s) of the selection"#,
        ),
        CommandSpec::new("layout.differentFirstPage", "Different First Page", "Header & Footer › Options", |s, v| {
            let on = p::bool(v, "value").unwrap_or(!sect(s).title_page);
            with_sect(s, |x| x.title_page = on)
        })
            .params(r#"{"value"?: bool}"#),
        CommandSpec::new("layout.differentOddEven", "Different Odd & Even Pages", "Header & Footer › Options", |s, v| {
            s.doc.settings.even_odd_headers = p::bool(v, "value").unwrap_or(!s.doc.settings.even_odd_headers);
            sel_result(s)
        })
            .params(r#"{"value"?: bool}"#),
        CommandSpec::new("layout.pageNumberFormat", "Format Page Numbers", "Insert › Header & Footer › Page Number", |s, v| {
            // WHIQ (item 67): an unknown format is refused in words (it was read as decimal), and the start is any whole number
            // the file holds (it was cut at 100,000 without a word)
            let fmt = super::word_limits::num_format(v, "format")?;
            let start = p::u64_in(v, "start", 0, u64::from(u32::MAX))?.map(|x| x as u32);
            with_sect(s, |x| {
                if let Some(f) = fmt {
                    x.page_num_format = f;
                }
                x.page_num_start = start;
            })
        })
        .params(r#"{"format"?: "decimal|lowerRoman|upperRoman|lowerLetter|upperLetter", "start"?: n}"#),
        CommandSpec::new("layout.documentGrid", "Document Grid", "Layout › Page Setup › Document Grid", document_grid).params(
            r#"{"type"?: "none|lines|linesAndChars|snapToChars", "linesPerPage"?: n (sets the line pitch from the text height), "charsPerLine"?: n (sets the character pitch from the text width), "linePitch"?: pt, "charSpace"?: n (4096ths of a point added to the default font size: the character pitch)} — left out stays as it is; returns the grid with its lines per page and characters per line"#,
        ),
        CommandSpec::new("layout.section", "Section Properties", "Layout › Page Setup", |s, _| {
            Ok(serde_json::to_value(sect(s)).unwrap_or(Value::Null))
        })
        .pure(),
    ]
}

/// Line Numbers: on with a restart mode (`value`), or off (`none`). `start`, `countBy` and
/// `distance` change the numbering's options and turn it on (keeping its restart mode).
fn line_numbers(s: &mut Session, v: &Value) -> CmdResult {
    use wordcraft_doc::section::LineNumberRestart as R;
    let mode = p::str(v, "value");
    if mode == Some("none") {
        return with_sect(s, |x| x.line_numbers = None);
    }
    let restart = match mode {
        Some("restartPage") => Some(R::Page),
        Some("restartSection") => Some(R::Section),
        Some("continuous") => Some(R::Continuous),
        Some(x) => return Err(CmdError::Params(format!("unknown value `{x}`"))),
        None => None,
    };
    // WHIQ (item 67): Word's ranges, refused in words outside them (they were moved into range without a word)
    let start = p::u64_in(v, "start", 1, super::word_limits::SHORT)?.map(|n| n as u32);
    // AGREED LIMIT (owner, 2026-11-28): 1 to 100 — line numbers' Count by (Word's Line Numbers dialog) — why: item 26 rule 6 —
    // necessary (Word's own limit).
    let count_by = p::u64_in(v, "countBy", 1, 100)?.map(|n| n as u32);
    let distance = p::f32_in(v, "distance", 0.0, super::word_limits::MEASURE, " pt")?;
    let options = start.is_some() || count_by.is_some() || distance.is_some();
    with_sect(s, |x| {
        // Options alone keep the current numbering's other settings; a new mode alone starts over.
        let mut l = match (&x.line_numbers, options) {
            (Some(cur), true) => cur.clone(),
            (None, true) => LineNumbering { restart: R::Continuous, ..Default::default() },
            _ => LineNumbering::default(),
        };
        if let Some(r) = restart.or(if options { None } else { Some(R::Continuous) }) {
            l.restart = r;
        }
        if let Some(n) = start {
            l.start = n;
        }
        if let Some(n) = count_by {
            l.count_by = n;
        }
        if let Some(d) = distance {
            l.distance = d;
        }
        x.line_numbers = Some(l);
    })
}

/// Hyphenation: automatic on or off, and its options (Hyphenation Options).
fn hyphenation(s: &mut Session, v: &Value) -> CmdResult {
    let st = &mut s.doc.settings;
    let options = ["zone", "caps", "limit"].iter().any(|k| v.get(*k).is_some_and(|x| !x.is_null()));
    match p::bool(v, "value") {
        Some(on) => st.auto_hyphenation = on,
        None if !options => st.auto_hyphenation = !st.auto_hyphenation,
        None => {}
    }
    // WHIQ (item 67): Word's ranges, refused in words outside them (they were moved into range without a word)
    let zone = p::f32_in(v, "zone", 0.0, super::word_limits::MEASURE, " pt")?;
    let limit = p::u64_in(v, "limit", 0, super::word_limits::SHORT)?;
    let st = &mut s.doc.settings;
    if let Some(z) = zone {
        st.hyphenation_zone = z;
    }
    if let Some(c) = p::bool(v, "caps") {
        st.hyphenate_caps = c;
    }
    if let Some(n) = limit {
        st.consecutive_hyphen_limit = n as u32;
    }
    Ok(json!({"value": st.auto_hyphenation, "zone": st.hyphenation_zone, "caps": st.hyphenate_caps, "limit": st.consecutive_hyphen_limit}))
}

/// Manual hyphenation: the next word after `from` that starts a line after a line wrapped at a
/// space, and could end the line before it if hyphenated. `points` are where a hyphen may go
/// (char indices into `word`); `suggest` is the last one whose first part fits on that line.
/// Accepting is `caret.set` to `pos` plus the chosen point, then `text.optionalHyphen`.
fn manual_hyphenation(s: &mut Session, v: &Value) -> CmdResult {
    let from = match v.get("from") {
        Some(f) if !f.is_null() => super::parse_pos(f).ok_or_else(|| CmdError::Params("bad `from`".into()))?,
        _ => s.sel.ordered().0,
    };
    let lim = wordcraft_proof::hyphen::Limits::default();
    let caps = s.doc.settings.hyphenate_caps;
    let layout = s.layout();
    let mut best: Option<(Pos, Value)> = None;
    for page in &layout.pages {
        for it in &page.items {
            let wordcraft_layout::Placed::Lines { story, path, para, l0, l1, .. } = it else { continue };
            if *story != StoryRef::Body {
                continue;
            }
            let Some(text) = s.doc.para_at(&Pos { story: *story, path: path.clone(), off: 0 }).map(|p| p.text.clone()) else { continue };
            for li in (*l0).max(1)..*l1 {
                let (Some(prev), Some(line)) = (para.lines.get(li - 1), para.lines.get(li)) else { continue };
                if prev.end != wordcraft_layout::LineEnd::Wrap || prev.hyphen.is_some() {
                    continue;
                }
                let at = Pos { story: *story, path: path.clone(), off: line.start };
                if at < from || best.as_ref().is_some_and(|(b, _)| *b <= at) {
                    continue;
                }
                let Some(rest) = text.get(line.start..) else { continue };
                let len = rest.char_indices().find(|(_, c)| !(c.is_alphabetic() || *c == '\'' || *c == '\u{2019}')).map_or(rest.len(), |(i, _)| i);
                let Some(word) = rest.get(..len) else { continue };
                // A word with an optional hyphen already breaks where its author said.
                if rest.get(len..).is_some_and(|r| r.starts_with('\u{ad}'))
                    || word.chars().count() < lim.min_word
                    || (!caps && word.chars().all(char::is_uppercase))
                {
                    continue;
                }
                let points = wordcraft_proof::hyphen::hyphen_points(word, &lim);
                // The room left at the end of the line above, and the width of each first part.
                let room = prev.right - prev.end_x();
                let hyphen_w = para
                    .x_of(li, line.start)
                    .zip(para.x_of(li, line.start + word.chars().next().map_or(0, char::len_utf8)))
                    .map_or(6.0, |(a, b)| (b - a) * 0.6);
                let fits = |pt: usize| {
                    let bytes = word.char_indices().nth(pt).map_or(word.len(), |(i, _)| i);
                    match (para.x_of(li, line.start), para.x_of(li, line.start + bytes)) {
                        (Some(a), Some(b)) => (b - a) + hyphen_w <= room,
                        _ => false,
                    }
                };
                let Some(suggest) = points.iter().copied().filter(|pt| fits(*pt)).max() else { continue };
                best = Some((at.clone(), json!({"word": word, "pos": super::pos_json(&at), "points": points, "suggest": suggest})));
            }
        }
    }
    Ok(best.map(|(_, v)| v).unwrap_or_else(|| json!({"done": true})))
}

fn block_of(s: &Session) -> usize {
    s.sel.focus.path.0.first().copied().unwrap_or(0) as usize
}

pub fn sect(s: &Session) -> SectionProps {
    let i = s.doc.section_index_of(block_of(s));
    s.doc.sections().get(i).map(|(_, x)| (*x).clone()).unwrap_or_default()
}

/// The last block of each section of the selection.
fn selected_section_ends(s: &Session) -> Vec<usize> {
    let (a, b) = s.sel.ordered();
    let (i0, i1) = (a.path.0.first().copied().unwrap_or(0) as usize, b.path.0.first().copied().unwrap_or(0) as usize);
    let ends: Vec<usize> = s.doc.sections().iter().map(|(e, _)| *e).collect();
    let first = ends.iter().position(|e| i0 <= *e).unwrap_or(0);
    let last = ends.iter().position(|e| i1 <= *e).unwrap_or(first);
    (first..=last).map(|k| ends.get(k).copied().unwrap_or(0)).collect()
}

/// Apply to the section(s) of the selection.
pub(crate) fn with_sect(s: &mut Session, f: impl Fn(&mut SectionProps)) -> CmdResult {
    try_with_sect(s, |x| {
        f(x);
        Ok(())
    })
}

/// [`with_sect`] with a change that can be refused for a section (the command is then undone, every section as it was).
pub(crate) fn try_with_sect(s: &mut Session, f: impl Fn(&mut SectionProps) -> Result<(), CmdError>) -> CmdResult {
    for block in selected_section_ends(s) {
        f(s.doc.section_mut(block))?;
    }
    Ok(serde_json::to_value(sect(s)).unwrap_or(Value::Null))
}

/// The text direction Layout › Text Direction would change: the caret cell's, the text box's,
/// or the section's.
pub fn text_direction_at(s: &Session) -> wordcraft_doc::props::TextDirection {
    if let Some((tp, r, c)) = s.sel.focus.path.cell() {
        return s.doc.table(s.sel.focus.story, &tp).and_then(|t| t.rows.get(r)?.cells.get(c).map(|cl| cl.props.text_direction)).unwrap_or_default();
    }
    if let Some((_, id)) = super::objects::text_box_target(s) {
        return s.doc.parts.get(&id).map(|p| p.body.vert.turn()).unwrap_or_default();
    }
    sect(s).text_direction
}

/// Layout › Text Direction: like Word's button it works on what the caret is in — the selected
/// table cells, the text box, or else the section.
fn text_direction(s: &mut Session, v: &Value) -> CmdResult {
    use wordcraft_doc::props::{TextDirection, TextVert};
    let dir = match p::str(v, "value") {
        Some("horizontal" | "lrTb" | "horz") => Some(TextDirection::Horizontal),
        Some("down" | "tbRl" | "vert" | "rotate90") => Some(TextDirection::Down),
        Some("up" | "btLr" | "vert270" | "rotate270") => Some(TextDirection::Up),
        Some(x) => return Err(CmdError::Params(format!("unknown text direction `{x}`"))),
        None => None,
    };
    let dir = dir.unwrap_or(text_direction_at(s).next());
    if s.sel.focus.path.cell().is_some() {
        return super::table::text_direction(s, &json!({"value": dir.ooxml()}));
    }
    if super::objects::text_box_target(s).is_some() {
        let vert = match dir {
            TextDirection::Horizontal => TextVert::Horz,
            TextDirection::Down => TextVert::Vert,
            TextDirection::Up => TextVert::Vert270,
        };
        return super::objects::set_text_body(s, |b| b.vert = vert);
    }
    with_sect(s, |x| x.text_direction = dir)
}

/// The default font size (Normal style), which the character pitch is based on.
fn grid_font_size(s: &Session) -> f32 {
    let size = s.doc.styles.resolve_char(Some("Normal"), &wordcraft_doc::CharProps::default()).size;
    if size.is_finite() { size.clamp(1.0, 1584.0) } else { 10.5 }
}

fn grid_result(x: &SectionProps, font_size: f32) -> Value {
    let g = x.doc_grid.unwrap_or_default();
    json!({
        "type": if g.kind == DocGridType::Default { "none" } else { g.kind.ooxml() },
        "linePitch": g.line_pitch(),
        "charSpace": g.char_space,
        "charPitch": g.char_pitch(font_size),
        "linesPerPage": x.grid_lines_per_page(),
        "charsPerLine": x.grid_chars_per_line(font_size),
    })
}

/// Layout › Page Setup › Document Grid: the grid type, lines per page and characters per line.
fn document_grid(s: &mut Session, v: &Value) -> CmdResult {
    let kind = match p::str(v, "type") {
        None => None,
        Some("none" | "default") => Some(DocGridType::Default),
        Some(t) => Some(DocGridType::from_ooxml(t).ok_or_else(|| CmdError::Params(format!("unknown grid type `{t}`")))?),
    };
    // WHIQ (item 67): a count, pitch or spacing outside the range is refused in words (it was moved into range without a word).
    // Lines per page and characters per line have no fixed range in Word: the pitch they give must be one the grid takes.
    let lines = p::u64_in(v, "linesPerPage", 1, u64::MAX)?.map(|n| n as f32);
    let chars = p::u64_in(v, "charsPerLine", 1, u64::MAX)?.map(|n| n as f32);
    // (each refused below when the pitch it gives is outside the grid's range)
    let line_pitch = p::f32_in(v, "linePitch", MIN_GRID_PITCH, MAX_GRID_PITCH, " pt")?;
    let char_space = match v.get("charSpace").filter(|x| !x.is_null()) {
        None => None,
        Some(x) => {
            let n = x.as_f64().filter(|f| f.is_finite() && f.fract() == 0.0).ok_or_else(|| {
                CmdError::Params(format!("`charSpace` takes a whole number (4096ths of a point); it was sent as {x}, so nothing was done"))
            })?;
            let (lo, hi) = (super::word_limits::CHAR_SPACE_MIN, super::word_limits::CHAR_SPACE_MAX);
            if !(lo as f64..=hi as f64).contains(&n) {
                return Err(CmdError::Params(format!(
                    "`charSpace` is from {lo} to {hi} (4096ths of a point, Word's range); it was sent as {n}, so nothing was done"
                )));
            }
            Some(n as i32)
        }
    };
    let size = grid_font_size(s);
    if kind.is_none() && lines.is_none() && chars.is_none() && line_pitch.is_none() && char_space.is_none() {
        return Ok(grid_result(&sect(s), size));
    }
    // Each section changed: the pitch its lines or characters a page give must be one the grid takes.
    try_with_sect(s, |x| {
        let mut g = x.doc_grid.unwrap_or_default();
        if let Some(k) = kind {
            g.kind = k;
        }
        if let Some(n) = lines {
            let (h, pitch) = (x.text_height(), x.text_height() / n);
            if !(MIN_GRID_PITCH..=MAX_GRID_PITCH).contains(&pitch) {
                return Err(CmdError::Params(format!(
                    "{n} lines a page make lines {pitch} pt apart; the grid takes {MIN_GRID_PITCH} to {MAX_GRID_PITCH} pt (at most {} lines on a page of this section), so nothing was done",
                    (h / MIN_GRID_PITCH).floor()
                )));
            }
            g.line_pitch = pitch;
        }
        if let Some(pt) = line_pitch {
            g.line_pitch = pt;
        }
        if let Some(n) = chars {
            let (w, pitch) = (x.text_width(), x.text_width() / n);
            let space = ((pitch - size) * 4096.0).round();
            let (lo, hi) = (super::word_limits::CHAR_SPACE_MIN as f32, super::word_limits::CHAR_SPACE_MAX as f32);
            if !(MIN_GRID_PITCH..=MAX_GRID_PITCH).contains(&pitch) || !(lo..=hi).contains(&space) {
                return Err(CmdError::Params(format!(
                    "{n} characters a line make characters {pitch} pt apart; the grid takes {:.2} to {:.2} pt over a {size} pt font (at most {} characters on a line of this section), so nothing was done",
                    (size + lo / 4096.0).max(MIN_GRID_PITCH),
                    (size + hi / 4096.0).min(MAX_GRID_PITCH),
                    (w / (size + lo / 4096.0).max(MIN_GRID_PITCH)).floor()
                )));
            }
            g.char_space = DocGrid::char_space_for(pitch, size);
        }
        if let Some(cs) = char_space {
            g.char_space = cs;
        }
        x.doc_grid = Some(g);
        Ok(())
    })?;
    Ok(grid_result(&sect(s), size))
}

/// Layout › Margins presets: id and top, bottom, left, right in points.
pub const MARGIN_PRESETS: [(&str, [f32; 4]); 6] = [
    ("normal", [72.0, 72.0, 72.0, 72.0]),
    ("narrow", [36.0, 36.0, 36.0, 36.0]),
    ("moderate", [72.0, 72.0, 54.0, 54.0]),
    ("wide", [72.0, 72.0, 144.0, 144.0]),
    ("mirrored", [72.0, 72.0, 90.0, 72.0]),
    ("office2003", [72.0, 72.0, 90.0, 90.0]),
];

/// The Margins preset the caret's section is set to, if any (Mirrored only with mirror margins
/// on, the others only with it off), so the menu can mark it.
pub fn margins_preset_at(s: &Session) -> Option<&'static str> {
    let x = sect(s);
    if x.top_exact || x.bottom_exact {
        return None;
    }
    let m = [x.margin_top, x.margin_bottom, x.margin_left, x.margin_right];
    MARGIN_PRESETS
        .iter()
        .find(|(id, p)| (*id == "mirrored") == s.doc.settings.mirror_margins && p.iter().zip(m).all(|(a, b)| (a - b).abs() < 0.5))
        .map(|(id, _)| *id)
}

/// The Columns preset the caret's section matches: `one`, `two`, `three` (equal columns), or
/// `left` / `right` (two columns, the narrower one on that side).
pub fn columns_preset_at(s: &Session) -> Option<&'static str> {
    let c = sect(s).columns;
    let first = c.widths.first().map(|w| w.0);
    let equal = c.widths.iter().all(|w| first.is_some_and(|f| (w.0 - f).abs() < 0.5));
    match (c.count, c.widths.as_slice()) {
        (1, _) => Some("one"),
        (2, [a, b]) if a.0 < b.0 - 0.5 => Some("left"),
        (2, [a, b]) if a.0 > b.0 + 0.5 => Some("right"),
        (2, _) if equal => Some("two"),
        (3, _) if equal => Some("three"),
        _ => None,
    }
}

/// Checks a whole section handed to `layout.pageSetup` by the rules of Size, Margins, Columns,
/// Line Numbers, Footnotes and Page Borders: a non-finite number or margins that leave no room
/// for text is an error; the rest is clamped to the ranges those commands use.
fn validate_section(x: &mut SectionProps) -> Result<(), CmdError> {
    let bad = |what: &str| CmdError::Params(format!("section: {what} must be a finite number"));
    let finite = [x.page_w, x.page_h, x.margin_top, x.margin_bottom, x.margin_left, x.margin_right, x.header, x.footer, x.gutter, x.columns.space];
    if finite.iter().any(|n| !n.is_finite()) {
        return Err(bad("sizes, margins, distances and column gaps"));
    }
    if x.columns.widths.iter().any(|(w, sp)| !w.is_finite() || !sp.is_finite()) {
        return Err(bad("column widths"));
    }
    if x.line_numbers.as_ref().is_some_and(|l| !l.distance.is_finite()) {
        return Err(bad("the line number distance"));
    }
    if x.doc_grid.as_ref().is_some_and(|g| !g.line_pitch.is_finite()) {
        return Err(bad("the grid pitch"));
    }
    if x.page_borders.as_ref().is_some_and(|b| border_sides(b).any(|d| !d.width.is_finite() || !d.space.is_finite())) {
        return Err(bad("page border widths and distances"));
    }
    // WHIQ (item 67): every value inside Word's range or refused in words, naming it (each was moved into range, or cut, without a
    // word)
    let range = |k: &str, x: f32, lo: f32, hi: f32| -> Result<(), CmdError> {
        if (lo..=hi).contains(&x) {
            Ok(())
        } else {
            Err(CmdError::Params(format!("section: `{k}` is from {lo} to {hi} (Word's range); it was sent as {x}, so nothing was done")))
        }
    };
    let m = super::word_limits::MEASURE;
    range("pageW", x.page_w, MIN_PAGE_SIDE, MAX_PAGE_SIDE)?;
    range("pageH", x.page_h, MIN_PAGE_SIDE, MAX_PAGE_SIDE)?;
    // Like Size, the orientation follows the sides.
    if x.page_w != x.page_h {
        x.landscape = x.page_w > x.page_h;
    }
    for (k, v) in [
        ("marginTop", x.margin_top),
        ("marginBottom", x.margin_bottom),
        ("marginLeft", x.margin_left),
        ("marginRight", x.margin_right),
        ("header", x.header),
        ("footer", x.footer),
        ("gutter", x.gutter),
    ] {
        margin_in_range(k, v)?;
    }
    // A negative top or bottom margin is Word's exact one, as in the file and in Page Setup.
    if x.margin_top < 0.0 {
        (x.margin_top, x.top_exact) = (-x.margin_top, true);
    }
    if x.margin_bottom < 0.0 {
        (x.margin_bottom, x.bottom_exact) = (-x.margin_bottom, true);
    }
    // A page narrower than the usual text room (the smallest is 0.1") needs only margins that
    // leave the whole of it: zero margins, gutter included.
    let room = |side: f32| MIN_TEXT_ROOM.min(side);
    if x.margin_left + x.margin_right + x.gutter > x.page_w - room(x.page_w) || x.margin_top + x.margin_bottom > x.page_h - room(x.page_h) {
        return Err(CmdError::Params("margins leave no room for text".into()));
    }
    range("columns.space", x.columns.space, 0.0, m)?;
    for (w, sp) in &x.columns.widths {
        range("columns.widths width", *w, super::word_limits::COLUMN_MIN, m)?;
        range("columns.widths space", *sp, 0.0, m)?;
    }
    // As in Columns: custom widths set the count; a single width is no custom layout.
    if x.columns.widths.len() > 1 {
        x.columns.count = x.columns.widths.len() as u32;
    } else {
        x.columns.widths.clear();
        let tw = x.text_width();
        let fit = ((tw + x.columns.space) / (super::word_limits::COLUMN_MIN + x.columns.space)).floor().max(1.0) as u32;
        if x.columns.count < 1 || x.columns.count > fit {
            return Err(CmdError::Params(format!(
                "section: {} columns do not fit the text width ({tw:.0} pt): at most {fit} of at least 0.5 in",
                x.columns.count
            )));
        }
    }
    if let Some(l) = &x.line_numbers {
        range("lineNumbers.start", l.start as f32, 1.0, super::word_limits::SHORT as f32)?;
        range("lineNumbers.countBy", l.count_by as f32, 1.0, 100.0)?;
        range("lineNumbers.distance", l.distance, 0.0, m)?;
    }
    if let Some(g) = &x.doc_grid {
        range("docGrid.linePitch", g.line_pitch, MIN_GRID_PITCH, MAX_GRID_PITCH)?;
        let (lo, hi) = (super::word_limits::CHAR_SPACE_MIN, super::word_limits::CHAR_SPACE_MAX);
        if !(lo..=hi).contains(&(g.char_space as i64)) {
            return Err(CmdError::Params(format!(
                "section: `docGrid.charSpace` is from {lo} to {hi} (Word's range); it was sent as {}, so nothing was done",
                g.char_space
            )));
        }
    }
    for (k, n) in [("footnotePr.numStart", x.footnote_pr.num_start), ("endnotePr.numStart", x.endnote_pr.num_start)] {
        if let Some(v) = n {
            range(k, v as f32, 1.0, super::word_limits::NOTE_START_MAX as f32)?;
        }
    }
    // Page Borders: width 0.25–6 pt, distance from the text 0–31 pt.
    if let Some(b) = &x.page_borders {
        for d in border_sides(b) {
            range("pageBorders width", d.width, super::word_limits::BORDER_MIN, super::word_limits::BORDER_MAX)?;
            range("pageBorders space", d.space, 0.0, super::word_limits::PAGE_BORDER_SPACE)?;
        }
    }
    Ok(())
}

fn border_sides(b: &Borders) -> impl Iterator<Item = &Border> {
    [&b.top, &b.left, &b.bottom, &b.right, &b.between, &b.inside_v].into_iter().flatten()
}

fn margins(s: &mut Session, v: &Value) -> CmdResult {
    let preset = p::str(v, "preset");
    let (t, b, l, r) = match preset {
        Some(x) => match MARGIN_PRESETS.iter().find(|(id, _)| *id == x) {
            Some((_, [t, b, l, r])) => (*t, *b, *l, *r),
            None => return Err(CmdError::Params(format!("unknown preset `{x}`"))),
        },
        None => {
            let c = sect(s);
            (
                p::f32(v, "top").unwrap_or(c.margin_top),
                p::f32(v, "bottom").unwrap_or(c.margin_bottom),
                p::f32(v, "left").unwrap_or(c.margin_left),
                p::f32(v, "right").unwrap_or(c.margin_right),
            )
        }
    };
    let gutter = p::f32(v, "gutter");
    // WHIQ (item 67): within 22 in, refused in words outside it (a negative one was raised to 0 without a word). A negative top
    // or bottom margin is Word's exact one (the header or footer never moves the text); one not sent keeps the section's.
    for (k, x) in [("top", t), ("bottom", b), ("left", l), ("right", r), ("gutter", gutter.unwrap_or(0.0))] {
        margin_in_range(k, x)?;
    }
    let c = sect(s);
    let exact = |k: &str, cur: bool| if preset.is_some() { false } else { p::f32(v, k).map_or(cur, |x| x < 0.0) };
    let (top_exact, bottom_exact) = (exact("top", c.top_exact), exact("bottom", c.bottom_exact));
    let (t, b) = (t.abs(), b.abs());
    let cur = sect(s);
    if !margins_fit((cur.page_w, cur.page_h), (t, b, l, r), gutter.unwrap_or(cur.gutter)) {
        return Err(CmdError::Params("margins leave no room for text".into()));
    }
    // A preset picks mirrored or not, as does `mirror` (Page Setup's Multiple pages); plain numbers
    // alone (a ruler drag, an agent) keep the setting.
    if let Some(on) = p::bool(v, "mirror").or(preset.map(|k| k == "mirrored")) {
        s.doc.settings.mirror_margins = on;
    }
    with_sect(s, |x| {
        x.margin_top = t;
        x.margin_bottom = b;
        x.top_exact = top_exact;
        x.bottom_exact = bottom_exact;
        x.margin_left = l;
        x.margin_right = r;
        if let Some(g) = gutter {
            x.gutter = g;
        }
    })
}

/// WHIQ (item 67): a margin, gutter, header or footer distance from 0 to 22 in (a top or bottom margin from −22 in: a negative one
/// is Word's exact margin); outside it, refused in words.
fn margin_in_range(k: &str, x: f32) -> Result<(), CmdError> {
    let m = super::word_limits::MEASURE;
    if matches!(k, "top" | "bottom" | "marginTop" | "marginBottom") {
        if (-m..=m).contains(&x) {
            return Ok(());
        }
        return Err(CmdError::Params(format!(
            "`{k}` is from -1584 to 1584 pt (22 inches, Word's range; a negative one is an exact margin, which the header or footer never moves); it was sent as {x} pt, so nothing was done"
        )));
    }
    if (0.0..=m).contains(&x) {
        return Ok(());
    }
    Err(CmdError::Params(format!("`{k}` is from 0 to 1584 pt (22 inches, Word's range); it was sent as {x} pt, so nothing was done")))
}

/// Why `layout.size` refuses a page its margins don't fit.
pub const MARGINS_DONT_FIT: &str = "The margins don't fit on a page this size; make the margins smaller first.";

/// Text room the margins must leave on a page, each way, points: Word's narrowest column, 718 twips (it was 36, a number of no one's).
pub const MIN_TEXT_ROOM: f32 = super::word_limits::COLUMN_MIN;

/// Whether margins (top, bottom, left, right) and a gutter leave text room on a page (width,
/// height), all in points: the rule `layout.margins` and `layout.size` both apply, and Page
/// Setup checks before it runs either.
pub fn margins_fit(page: (f32, f32), (t, b, l, r): (f32, f32, f32, f32), gutter: f32) -> bool {
    l + r + gutter <= page.0 - MIN_TEXT_ROOM && t.abs() + b.abs() <= page.1 - MIN_TEXT_ROOM
}

/// The smallest and largest page side, points (0.1" and 22", as Word allows).
pub const MIN_PAGE_SIDE: f32 = 7.2;
pub const MAX_PAGE_SIDE: f32 = 1584.0;

fn size(s: &mut Session, v: &Value) -> CmdResult {
    let (w, h) = if let Some(n) = p::str(v, "name") {
        let (_, w, h) = wordcraft_geom::PAPER_SIZES
            .iter()
            .find(|(name, _, _)| name.eq_ignore_ascii_case(n))
            .ok_or_else(|| CmdError::Params(format!("unknown paper `{n}`")))?;
        (*w, *h)
    } else {
        (p::req_f32(v, "width")?, p::req_f32(v, "height")?)
    };
    // Word's range per side is 0.1"–22" (#1433), refused in words outside it (WHIQ item 67: it was moved into range)
    for (k, x) in [("width", w), ("height", h)] {
        if !(MIN_PAGE_SIDE..=MAX_PAGE_SIDE).contains(&x) {
            return Err(CmdError::Params(format!(
                "`{k}` is from {MIN_PAGE_SIDE} pt to {MAX_PAGE_SIDE} pt (0.1 to 22 inches, Word's range); it was sent as {x} pt, so nothing was done"
            )));
        }
    }
    // Each section keeps its orientation: the long side across in landscape, down in portrait.
    let oriented = |x: &SectionProps| if x.landscape { (w.max(h), w.min(h)) } else { (w.min(h), w.max(h)) };
    let sections = s.doc.sections();
    let fits = |block: usize| {
        sections
            .iter()
            .find(|(e, _)| *e == block)
            .is_none_or(|(_, x)| margins_fit(oriented(x), (x.margin_top, x.margin_bottom, x.margin_left, x.margin_right), x.gutter))
    };
    if !selected_section_ends(s).into_iter().all(fits) {
        return Err(CmdError::Params(MARGINS_DONT_FIT.into()));
    }
    with_sect(s, |x| (x.page_w, x.page_h) = oriented(x))
}

fn columns(s: &mut Session, v: &Value) -> CmdResult {
    let preset = p::str(v, "preset");
    // WHIQ (item 67): Word's 0 to 22 in, refused in words outside it (it was moved into 0–300 pt without a word)
    let space = p::f32_in(v, "space", 0.0, super::word_limits::MEASURE, " pt")?.unwrap_or(36.0);
    let sep = p::bool(v, "separator").unwrap_or(false);
    let tw = sect(s).text_width();
    // Unequal columns: (width, space after) each, as the Columns dialog sends them.
    let custom = match v.get("widths").filter(|w| !w.is_null()) {
        Some(w) => Some(column_widths(w, tw)?),
        None => None,
    };
    let count = match &custom {
        Some(c) => c.len() as u64,
        None => p::u64(v, "count").unwrap_or(match preset {
            Some("left") | Some("right") => 2,
            _ => 1,
        }),
    };
    // As Word: as many columns as fit the text width at Word's narrowest column (0.5 in); the count was capped at 12
    let fit = ((tw + space) / (super::word_limits::COLUMN_MIN + space)).floor().max(1.0) as u64;
    if count < 1 || (custom.is_none() && count > fit) {
        return Err(CmdError::Params(format!(
            "{count} columns do not fit: the text is {tw:.0} pt wide, which holds at most {fit} columns of at least 0.5 in with {space} pt between them"
        )));
    }
    let widths = match (custom, preset) {
        (Some(c), _) if c.len() > 1 => c,
        (Some(_), _) => Vec::new(),
        (None, Some("left")) => vec![((tw - space) / 3.0, space), ((tw - space) * 2.0 / 3.0, 0.0)],
        (None, Some("right")) => vec![((tw - space) * 2.0 / 3.0, space), ((tw - space) / 3.0, 0.0)],
        _ => Vec::new(),
    };
    // Equal columns keep one spacing; unequal ones remember the first gap for a later switch back.
    let space = widths.first().map(|w| w.1).unwrap_or(space);
    let cols = Columns { count: count as u32, space, separator: sep, widths };
    // Each section the columns go to must hold them (its text width may differ from the caret's section's).
    let set = |x: &mut SectionProps| -> Result<(), CmdError> {
        let tw = x.text_width();
        let used: f32 = cols.widths.iter().map(|(w, sp)| w + sp).sum::<f32>() - cols.widths.last().map_or(0.0, |w| w.1);
        let fit = ((tw + cols.space) / (super::word_limits::COLUMN_MIN + cols.space)).floor().max(1.0) as u32;
        if cols.widths.len() > 1 && used > tw + 0.5 {
            return Err(CmdError::Params(format!("the columns take {used:.0} pt, wider than a section's text ({tw:.0} pt), so nothing was done")));
        }
        if cols.widths.len() <= 1 && cols.count > fit {
            return Err(CmdError::Params(format!(
                "{} columns do not fit a section whose text is {tw:.0} pt wide: it holds at most {fit} columns of at least 0.5 in with {} pt between them, so nothing was done",
                cols.count, cols.space
            )));
        }
        x.columns = cols.clone();
        Ok(())
    };
    match p::str(v, "apply").unwrap_or("section") {
        "section" => try_with_sect(s, set),
        "document" => {
            let ends: Vec<usize> = s.doc.sections().iter().map(|(e, _)| *e).collect();
            for e in ends {
                set(s.doc.section_mut(e))?;
            }
            Ok(serde_json::to_value(sect(s)).unwrap_or(Value::Null))
        }
        // From the caret on: a continuous section break first, then the new section's columns.
        "forward" => {
            let start = s.sel.ordered().0;
            s.sel = Selection::caret(start);
            breaks(s, &json!({"kind": "continuous"}))?;
            try_with_sect(s, set)
        }
        x => Err(CmdError::Params(format!("unknown apply `{x}` (section, document or forward)"))),
    }
}

/// `[[width, space after], …]` in points: columns of at least Word's 0.5", that fit the text width (`tw`).
fn column_widths(v: &Value, tw: f32) -> Result<Vec<(f32, f32)>, CmdError> {
    let bad = || CmdError::Params("widths: [[width, space after], …] in points, one pair a column".into());
    let a = v.as_array().filter(|a| !a.is_empty()).ok_or_else(bad)?;
    let mut out = Vec::with_capacity(a.len());
    for (i, c) in a.iter().enumerate() {
        let num = |k: usize| c.get(k).and_then(Value::as_f64).map(|x| x as f32).filter(|x| x.is_finite());
        let w = num(0).ok_or_else(bad)?;
        // The last column has no space after it.
        let sp = if i + 1 == a.len() { 0.0 } else { num(1).unwrap_or(0.0) };
        if w < super::word_limits::COLUMN_MIN || !(0.0..=super::word_limits::MEASURE).contains(&sp) {
            return Err(CmdError::Params(format!(
                "column {}: each column is at least {} pt (0.5 in, Word's) wide, with 0 to 1584 pt after it; it was sent as {w} pt with {sp} pt after, so nothing was done",
                i + 1,
                super::word_limits::COLUMN_MIN
            )));
        }
        out.push((w, sp));
    }
    let total: f32 = out.iter().map(|(w, sp)| w + sp).sum();
    if total > tw + 1.0 {
        return Err(CmdError::Params(format!("the columns ({total:.0} pt) are wider than the text ({tw:.0} pt)")));
    }
    Ok(out)
}

fn breaks(s: &mut Session, v: &Value) -> CmdResult {
    let kind = p::str(v, "kind").unwrap_or("page");
    let start = match kind {
        "page" => return super::text::specs().iter().find(|c| c.id == "text.pageBreak").map(|c| (c.run)(s, v)).unwrap_or_else(|| sel_result(s)),
        "column" => return super::text::specs().iter().find(|c| c.id == "text.columnBreak").map(|c| (c.run)(s, v)).unwrap_or_else(|| sel_result(s)),
        "textWrapping" => {
            return super::text::specs().iter().find(|c| c.id == "text.lineBreak").map(|c| (c.run)(s, v)).unwrap_or_else(|| sel_result(s));
        }
        "nextPage" => SectionStart::NextPage,
        "continuous" => SectionStart::Continuous,
        "evenPage" => SectionStart::EvenPage,
        "oddPage" => SectionStart::OddPage,
        x => return Err(CmdError::Params(format!("unknown break `{x}`"))),
    };
    // A section break goes just before the selection and never replaces it, as in Word (#852:
    // selected text was deleted, so the first section lost its text).
    let old = s.sel.clone();
    let (at, end) = old.ordered();
    if at.story != wordcraft_doc::StoryRef::Body || at.path.depth() > 0 {
        return Err(CmdError::Failed("section breaks go in the main text".into()));
    }
    // Section break: the paragraph before the caret ends a section with the current props; the
    // new section (after) takes them too and starts as requested.
    s.sel = Selection::caret(at.clone());
    let cur = sect(s);
    let new = match s.doc.split_paragraph(&at) {
        Ok(p) => p,
        Err(e) => {
            s.sel = old;
            return Err(e.into());
        }
    };
    let ended = at.path.clone();
    let para = s.doc.para_mut(at.story, &ended)?;
    let mut props = cur;
    // The start type belongs to the section that begins after the break.
    let next_block = new.path.last();
    para.section = Some(Box::new(props.clone()));
    props.start = start;
    *s.doc.section_mut(next_block) = props;
    // The selection keeps its text, which now starts the new section.
    let first = Pos { off: 0, ..new };
    let last = shifted_by_split(&end, &at, &first);
    s.sel = if old.anchor <= old.focus { Selection { anchor: first, focus: last } } else { Selection { anchor: last, focus: first } };
    let _ = Block::Para;
    sel_result(s)
}

/// Where `p` lands after the top-level body paragraph at `at` was split there, the second half
/// starting at `new`: later text in that paragraph moves into the new one, later blocks move down.
fn shifted_by_split(p: &Pos, at: &Pos, new: &Pos) -> Pos {
    if p.story != at.story {
        return p.clone();
    }
    if p.path == at.path {
        return if p.off >= at.off { Pos { off: p.off.saturating_sub(at.off), ..new.clone() } } else { p.clone() };
    }
    let mut q = p.clone();
    if let (Some(first), Some(i)) = (q.path.0.first_mut(), at.path.0.first())
        && *first > *i
    {
        *first = first.saturating_add(1);
    }
    q
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> Session {
        Session::new(wordcraft_doc::Document::from_text("one\ntwo\nthree"))
    }

    fn with_section(f: impl Fn(&mut Value)) -> Value {
        let mut v = serde_json::to_value(SectionProps::default()).unwrap();
        f(&mut v);
        json!({"section": v})
    }

    /// `layout.pageSetup {section}` checks the values like the dedicated commands do.
    #[test]
    fn page_setup_section_is_validated() {
        let mut s = doc();
        let before = sect(&s);
        // Refused with an error, nothing changes: non-finite (overflowing), margins that leave no text room.
        for (what, p) in [
            ("inf width", with_section(|v| v["pageW"] = json!(1e300))),
            ("inf margin", with_section(|v| v["marginTop"] = json!(1e300))),
            ("inf header", with_section(|v| v["header"] = json!(1e300))),
            ("inf column space", with_section(|v| v["columns"]["space"] = json!(1e300))),
            ("inf column width", with_section(|v| v["columns"]["widths"] = json!([[1e300, 0.0], [100.0, 0.0]]))),
            ("inf line number distance", with_section(|v| v["lineNumbers"] = json!({"distance": 1e300}))),
            ("inf grid pitch", with_section(|v| v["docGrid"] = json!({"type": "lines", "linePitch": 1e300, "charSpace": 0}))),
            ("inf border space", with_section(|v| v["pageBorders"] = json!({"top": {"style": "single", "width": 1.0, "space": 1e300}}))),
            ("inf border width", with_section(|v| v["pageBorders"] = json!({"top": {"style": "single", "width": 1e300, "space": 1.0}}))),
            ("margins > page", with_section(|v| v["marginLeft"] = json!(5000.0))),
            ("margins eat the height", with_section(|v| v["marginTop"] = json!(700.0))),
            ("gutter eats the width", with_section(|v| v["gutter"] = json!(600.0))),
            ("negative page", with_section(|v| v["pageW"] = json!(-5.0))),
            ("zero page height", with_section(|v| v["pageH"] = json!(0.0))),
        ] {
            assert!(s.run("layout.pageSetup", &p).is_err(), "{what}");
            assert_eq!(sect(&s), before, "{what}");
        }
        // WHIQ (item 67): each value outside Word's range is refused in words, naming it (each was clamped without a word)
        type Edit = fn(&mut Value);
        let cases: [(&str, Edit); 14] = [
            ("pageW", |v| v["pageW"] = json!(1e5)),
            ("marginTop", |v| v["marginTop"] = json!(-2000.0)),
            ("header", |v| v["header"] = json!(-3.0)),
            ("footer", |v| v["footer"] = json!(1e6)),
            ("columns do not fit", |v| v["columns"]["count"] = json!(1000)),
            ("columns.space", |v| v["columns"]["space"] = json!(-4.0)),
            ("lineNumbers.countBy", |v| v["lineNumbers"] = json!({"countBy": 0, "start": 1, "distance": 0.0, "restart": "page"})),
            ("lineNumbers.distance", |v| v["lineNumbers"] = json!({"countBy": 1, "start": 1, "distance": 1e6, "restart": "page"})),
            ("docGrid.linePitch", |v| v["docGrid"] = json!({"type": "lines", "linePitch": 1e9, "charSpace": 0})),
            ("docGrid.charSpace", |v| v["docGrid"] = json!({"type": "lines", "linePitch": 18.0, "charSpace": 2_000_000_000})),
            ("footnotePr.numStart", |v| v["footnotePr"] = json!({"numStart": 16_384})),
            ("endnotePr.numStart", |v| v["endnotePr"] = json!({"numStart": 0})),
            ("pageBorders width", |v| v["pageBorders"] = json!({"top": {"style": "single", "width": 1e6, "space": 4.0}})),
            ("pageBorders space", |v| v["pageBorders"] = json!({"left": {"style": "single", "width": 1.0, "space": 32.0}})),
        ];
        for (what, edit) in cases {
            let before = sect(&s);
            let e = s.run("layout.pageSetup", &with_section(edit)).unwrap_err().to_string();
            assert!(e.contains(what), "{what}: {e}");
            assert_eq!(sect(&s), before, "{what}: nothing changed");
        }
        // Word's page number start is any whole number (it was cut at 100,000)
        s.run("layout.pageSetup", &with_section(|v| v["pageNumStart"] = json!(4_000_000_000u64))).unwrap();
        assert_eq!(sect(&s).page_num_start, Some(4_000_000_000));
        // A 22" page holds as many 0.5" columns as fit (they were cut at 12); orientation follows the sides.
        let mut s = doc();
        s.run(
            "layout.pageSetup",
            &with_section(|v| {
                v["pageW"] = json!(1584.0);
                v["pageH"] = json!(792.0);
                v["landscape"] = json!(false);
                v["columns"]["count"] = json!(3);
                v["columns"]["widths"] = json!(vec![json!([36.0, 0.0]); 30]);
            }),
        )
        .unwrap();
        let x = sect(&s);
        assert_eq!(x.page_w, 1584.0);
        assert!(x.landscape, "wider than tall is landscape");
        assert_eq!(x.columns.count, 30, "the count follows the widths");
        // One width is no custom layout: equal columns.
        s.run("layout.pageSetup", &with_section(|v| v["columns"]["widths"] = json!([[200.0, 0.0]]))).unwrap();
        assert!(sect(&s).columns.widths.is_empty());
    }

    /// A valid section still applies as given.
    #[test]
    fn page_setup_section_applies_a_valid_one() {
        let mut s = doc();
        s.run(
            "layout.pageSetup",
            &with_section(|v| {
                v["pageW"] = json!(595.0);
                v["pageH"] = json!(842.0);
                v["marginLeft"] = json!(50.0);
                v["columns"]["count"] = json!(2);
            }),
        )
        .unwrap();
        let x = sect(&s);
        assert_eq!((x.page_w, x.page_h, x.margin_left, x.columns.count), (595.0, 842.0, 50.0, 2));
    }

    /// A page smaller than the usual 36 pt of text room is fine with no margins; any margin or
    /// gutter on it is refused.
    #[test]
    fn page_setup_section_allows_a_tiny_page_without_margins() {
        let tiny = |m: f32, g: f32| {
            with_section(|v| {
                v["pageW"] = json!(7.2);
                v["pageH"] = json!(20.0);
                for k in ["marginTop", "marginBottom", "marginLeft", "marginRight"] {
                    v[k] = json!(m);
                }
                v["gutter"] = json!(g);
            })
        };
        let mut s = doc();
        let before = sect(&s);
        assert!(s.run("layout.pageSetup", &tiny(1.0, 0.0)).is_err(), "a margin on a tiny page");
        assert!(s.run("layout.pageSetup", &tiny(0.0, 1.0)).is_err(), "a gutter on a tiny page");
        assert_eq!(sect(&s), before);
        s.run("layout.pageSetup", &tiny(0.0, 0.0)).unwrap();
        assert_eq!((sect(&s).page_w, sect(&s).page_h), (7.2, 20.0));
    }

    /// Layout › Text Direction turns the section, or the table cell the caret is in; one undo step.
    #[test]
    fn text_direction_turns_the_section_or_the_cell() {
        use wordcraft_doc::props::TextDirection;
        let mut s = doc();
        s.run("layout.textDirection", &json!({"value": "down"})).unwrap();
        assert_eq!(sect(&s).text_direction, TextDirection::Down);
        assert_eq!(text_direction_at(&s), TextDirection::Down);
        // Without a value: the next one, like Word's button.
        s.run("layout.textDirection", &json!({})).unwrap();
        assert_eq!(sect(&s).text_direction, TextDirection::Up);
        s.run("edit.undo", &json!({})).unwrap();
        assert_eq!(sect(&s).text_direction, TextDirection::Down);
        assert!(s.run("layout.textDirection", &json!({"value": "diagonal"})).is_err());
        assert_eq!(sect(&s).text_direction, TextDirection::Down);
        // In a table cell it turns the cell, not the section.
        s.run("insert.table", &json!({"rows": 1, "cols": 2})).unwrap();
        assert!(s.sel.focus.path.cell().is_some());
        s.run("layout.textDirection", &json!({"value": "btLr"})).unwrap();
        assert_eq!(text_direction_at(&s), TextDirection::Up);
        assert_eq!(sect(&s).text_direction, TextDirection::Down);
    }

    /// #1206: each Margins and Columns preset is recognised after it's applied (Mirrored and
    /// Office 2003 share three margins; mirror margins tell them apart), and a value no preset
    /// gives is none of them.
    #[test]
    fn page_setup_presets_are_recognised() {
        let mut s = doc();
        for (id, _) in MARGIN_PRESETS {
            s.run("layout.margins", &json!({"preset": id})).unwrap();
            assert_eq!(margins_preset_at(&s), Some(id));
        }
        s.run("layout.margins", &json!({"left": 80.0})).unwrap();
        assert_eq!(margins_preset_at(&s), None);
        for (params, id) in [
            (json!({"count": 2}), "two"),
            (json!({"preset": "left"}), "left"),
            (json!({"count": 3}), "three"),
            (json!({"preset": "right"}), "right"),
            (json!({"count": 1}), "one"),
        ] {
            s.run("layout.columns", &params).unwrap();
            assert_eq!(columns_preset_at(&s), Some(id), "{params}");
        }
        s.run("layout.columns", &json!({"count": 4})).unwrap();
        assert_eq!(columns_preset_at(&s), None);
    }

    /// #852: a continuous section break with text selected goes before the selection and keeps
    /// it, as in Word; it used to delete the text, so the first section came out empty. Saved and
    /// opened again, both sections' text lays out on page 1, the second below the first.
    #[test]
    fn section_break_keeps_the_selected_text() {
        let mut s = Session::new(wordcraft_doc::Document::from_text("one\ntwo"));
        s.run("select.text", &json!({"text": "one"})).unwrap();
        s.run("layout.break", &json!({"kind": "continuous"})).unwrap();
        assert_eq!(s.selected_text(), "one");
        assert_eq!(s.doc.sections().len(), 2);
        let texts = |d: &wordcraft_doc::Document| -> Vec<String> {
            d.body.iter().filter_map(|b| if let Block::Para(p) = &**b { Some(p.plain_text().to_string()) } else { None }).collect()
        };
        assert_eq!(texts(&s.doc), ["", "one", "two"]);
        // A backward selection in the middle of a paragraph keeps its text and direction too.
        let mut s = Session::new(wordcraft_doc::Document::from_text("alpha beta\ngamma"));
        let p = |off| Pos { story: StoryRef::Body, path: wordcraft_doc::Path::top(0), off };
        s.sel = Selection { anchor: p(10), focus: p(6) };
        s.run("layout.break", &json!({"kind": "continuous"})).unwrap();
        assert_eq!(s.selected_text(), "beta");
        assert!(s.sel.anchor > s.sel.focus);
        assert_eq!(texts(&s.doc), ["alpha ", "beta", "gamma"]);

        // The issue's document: "one", a continuous break, "two" — both on page 1 after a round trip.
        let mut s = Session::new(wordcraft_doc::Document::from_text("one\ntwo"));
        s.run("select.text", &json!({"text": "one"})).unwrap();
        s.run("caret.end", &json!({})).unwrap();
        s.run("layout.break", &json!({"kind": "continuous"})).unwrap();
        let back = wordcraft_docx::read(&wordcraft_docx::write(&s.doc).unwrap()).unwrap();
        assert_eq!(back.sections().len(), 2);
        assert_eq!(back.last_section.start, SectionStart::Continuous);
        let mut s = Session::new(back);
        let l = s.layout();
        assert_eq!(l.pages.len(), 1);
        let mut lines: Vec<(String, f32)> = l.pages[0]
            .items
            .iter()
            .filter_map(|it| match it {
                crate::layout::Placed::Lines { path, y, .. } => {
                    let Some(Block::Para(p)) = s.doc.body.get(path.last()).map(|b| &**b) else { return None };
                    (!p.plain_text().is_empty()).then(|| (p.plain_text().to_string(), *y))
                }
                _ => None,
            })
            .collect();
        lines.sort_by(|a, b| a.1.total_cmp(&b.1));
        let order: Vec<&str> = lines.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(order, ["one", "two"]);
    }

    /// More Columns: unequal widths with a line between, as one undo step.
    #[test]
    fn unequal_columns_with_a_line_between() {
        let mut s = doc();
        let tw = sect(&s).text_width();
        s.run("layout.columns", &json!({"widths": [[150.0, 24.0], [tw - 174.0, 0.0]], "separator": true})).unwrap();
        let c = sect(&s).columns;
        assert_eq!((c.count, c.separator, c.widths.len()), (2, true, 2));
        assert_eq!(c.widths.first(), Some(&(150.0, 24.0)));
        s.run("edit.undo", &json!({})).unwrap();
        assert_eq!(sect(&s).columns, Columns::default());
        // Too wide, too narrow, too many, or nonsense: refused.
        for bad in [json!([[tw, 36.0], [100.0, 0.0]]), json!([[5.0, 0.0], [100.0, 0.0]]), json!(vec![[40.0, 0.0]; 13]), json!("x")] {
            assert!(s.run("layout.columns", &json!({"widths": bad})).is_err(), "{bad}");
        }
    }

    /// Apply to: the whole document, or from the caret on (a continuous section break first).
    #[test]
    fn columns_apply_to_the_document_or_from_the_caret_on() {
        let mut s = doc();
        s.run("layout.break", &json!({"kind": "nextPage"})).unwrap();
        s.run("layout.columns", &json!({"count": 3, "apply": "document"})).unwrap();
        assert!(s.doc.sections().iter().all(|(_, x)| x.columns.count == 3));
        let mut s = doc();
        s.run("caret.docEnd", &json!({})).unwrap();
        s.run("layout.columns", &json!({"count": 2, "apply": "forward"})).unwrap();
        let counts: Vec<u32> = s.doc.sections().iter().map(|(_, x)| x.columns.count).collect();
        assert_eq!(counts, vec![1, 2]);
        assert_eq!(s.doc.last_section.start, SectionStart::Continuous);
        assert!(s.run("layout.columns", &json!({"count": 2, "apply": "elsewhere"})).is_err());
    }

    /// #407 Line Numbers options: start, count by, distance and restart; options alone keep the
    /// restart mode, `none` turns numbering off.
    #[test]
    fn line_numbering_options() {
        use wordcraft_doc::section::LineNumberRestart;
        let mut s = Session::new(wordcraft_doc::Document::from_text("One\nTwo"));
        s.run("layout.lineNumbers", &json!({"value": "restartSection", "start": 5, "countBy": 2, "distance": 18})).unwrap();
        let l = s.doc.last_section.line_numbers.clone().unwrap();
        assert_eq!((l.start, l.count_by, l.distance, l.restart), (5, 2, 18.0, LineNumberRestart::Section));
        // WHIQ (item 67, rule A): a number below 0 is refused in words
        assert!(s.run("layout.lineNumbers", &json!({"start": -3})).unwrap_err().to_string().contains("`start` takes a whole number"));
        // WHIQ (item 67): outside Word's 1 to 100, refused in words (it was clamped)
        assert!(s.run("layout.lineNumbers", &json!({"countBy": 1e9})).unwrap_err().to_string().contains("`countBy` is from 1 to 100"));
        let l = s.doc.last_section.line_numbers.clone().unwrap();
        assert_eq!((l.start, l.count_by, l.restart), (5, 2, LineNumberRestart::Section), "refused: nothing changed");
        s.run("layout.lineNumbers", &json!({"value": "none"})).unwrap();
        assert!(s.doc.last_section.line_numbers.is_none());
        assert!(s.run("layout.lineNumbers", &json!({"value": "sometimes"})).is_err());
    }

    /// #407 Hyphenation Options: options don't toggle automatic hyphenation; Manual finds a
    /// word at a line start that would fit hyphenated on the line above, and an optional hyphen
    /// there breaks the word.
    #[test]
    fn hyphenation_options_and_manual_hyphenation() {
        let mut s = Session::new(wordcraft_doc::Document::from_text(
            &"a extraordinarily be uncharacteristic of responsibilities the considerations ".repeat(12),
        ));
        let r = s.run("layout.hyphenation", &json!({"zone": 36, "caps": false, "limit": 3})).unwrap();
        assert_eq!(r, json!({"value": false, "zone": 36.0, "caps": false, "limit": 3}));
        s.run("layout.hyphenation", &json!({})).unwrap();
        assert!(s.doc.settings.auto_hyphenation, "nothing given toggles");
        s.run("layout.hyphenation", &json!({"value": false})).unwrap();
        // Accept every candidate (which words they are depends on the fonts).
        let mut found = 0;
        let mut from = json!(null);
        while found < 5 {
            let c = s.run("layout.manualHyphenation", &json!({"from": from})).unwrap();
            if c["done"] == true {
                break;
            }
            let word = c["word"].as_str().unwrap().to_string();
            let pts = c["points"].as_array().unwrap();
            assert!(!pts.is_empty() && pts.contains(&c["suggest"]), "{c}");
            let at = c["suggest"].as_u64().unwrap() as usize;
            let mut pos = c["pos"].clone();
            let off = pos["off"].as_u64().unwrap() as usize + word.char_indices().nth(at).unwrap().0;
            pos["off"] = json!(off);
            s.run("caret.set", &json!({"pos": pos})).unwrap();
            s.run("text.optionalHyphen", &json!({})).unwrap();
            pos["off"] = json!(off + word.len());
            from = pos;
            found += 1;
        }
        // Some line of thirty or so starts with a long word that fits hyphenated above, whatever the font.
        assert!(found > 0, "no candidates");
        assert_eq!(s.doc.plain_text(wordcraft_doc::StoryRef::Body).matches('\u{ad}').count(), found);
        assert!(s.run("layout.manualHyphenation", &json!({"from": {"block": 999, "off": 0}})).unwrap()["done"] == true);
    }
}
