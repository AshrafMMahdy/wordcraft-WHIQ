//! WHIQ: `styles.applyTheme` applies a theme to a document as one style batch: body and heading
//! fonts, the body size, text, heading and accent colours, table header colours, and a logo in the
//! header.

use std::sync::Arc;

use serde_json::{Map, Value, json};
use wordcraft_doc::props::{Align, Rgb, TextColor};
use wordcraft_doc::{Block, Paragraph, PartKind, Pos, StoryRef, para_block};
use wordcraft_doc::para::InlineObject;

use crate::{CmdError, CommandSpec, Selection, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("styles.applyTheme", "Apply Theme", "Agents", |s, v| {
            // (item 64, rule A: the theme is `theme`, by its own names; a theme at the top level and the flat, snake and camel
            // spellings were import_markdown's and went with it)
            let t = v.get("theme").ok_or_else(|| CmdError::Params(r#"`theme` is required: {"fonts"?: {"body"?, "heading"?}, "colors"?: {…}, "logo"?, "size"?}"#.into()))?;
            let theme = Theme::from_json(t)?;
            let (applied, notes) = apply_theme(s, &theme)?;
            let mut out = json!({"applied": applied});
            if !notes.is_empty() {
                out["notes"] = json!(notes);
            }
            Ok(out)
        })
        .params(r#"{"theme": {"fonts"?: {"body"?, "heading"?}, "colors"?: {"text"?, "primary"?, "accent"?, "tableHeader"?, "tableHeaderText"?}, "logo"?: path, "size"?: pt}} → {applied: [what changed], notes?: [what was not]}; the tables already in the document take the header colours, and the document's own theme (Design › Colors and Fonts) takes the fonts (body, heading) and colours (text → Dark 1, primary → Accent 1, accent → Accent 2)"#),
    ]
}

/// The theme: fonts, colours and a logo.
#[derive(Clone, Debug, Default)]
pub struct Theme {
    pub body_font: Option<String>,
    pub heading_font: Option<String>,
    pub size: Option<f32>,
    pub text: Option<Rgb>,
    pub primary: Option<Rgb>,
    pub accent: Option<Rgb>,
    pub table_header: Option<Rgb>,
    pub table_header_text: Option<Rgb>,
    pub logo: Option<String>,
}

impl Theme {
    /// From `{"fonts": {"body", "heading"}, "colors": {"text", "primary", "accent", "tableHeader", "tableHeaderText"}, "logo", "size"}`.
    /// A name the theme does not have, or a value it cannot read, is refused naming it (item 64, rule A: it was dropped without a word).
    pub fn from_json(v: &Value) -> Result<Theme, CmdError> {
        let bad = |m: String| CmdError::Params(m);
        let obj = |x: &Value, path: &str, keys: &[&str]| -> Result<Option<Map<String, Value>>, CmdError> {
            match x {
                Value::Null => Ok(None),
                Value::Object(m) => match m.keys().find(|k| !keys.contains(&k.as_str())) {
                    Some(k) => Err(bad(format!("{path} has no `{k}`; it takes {}", keys.join(", ")))),
                    None => Ok(Some(m.clone())),
                },
                _ => Err(bad(format!("{path} is an object: {{{}}}", keys.join(", ")))),
            }
        };
        let o = obj(v, "theme", &["fonts", "colors", "logo", "size"])?.unwrap_or_default();
        let fonts = obj(o.get("fonts").unwrap_or(&Value::Null), "theme.fonts", &["body", "heading"])?.unwrap_or_default();
        let colors = obj(o.get("colors").unwrap_or(&Value::Null), "theme.colors", &["text", "primary", "accent", "tableHeader", "tableHeaderText"])?
            .unwrap_or_default();
        let text = |m: &Map<String, Value>, k: &str, path: &str| -> Result<Option<String>, CmdError> {
            match m.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(t)) => Ok(Some(t.clone())),
                Some(x) => Err(bad(format!("{path}.{k} is a text (got {x})"))),
            }
        };
        let color = |k: &str| -> Result<Option<Rgb>, CmdError> {
            text(&colors, k, "theme.colors")?
                .map(|c| Rgb::parse(c.trim().trim_start_matches('#')).ok_or_else(|| bad(format!("theme.colors.{k} is RRGGBB (got {c})"))))
                .transpose()
        };
        // AGREED LIMIT (owner, 2026-11-28): 4 to 96 pt — a theme's body text size — why: item 26 rule 1, "Wrong input - Agreed" — arbitrary by agreement (a body size outside it is no document's).
        let size = match o.get("size") {
            None | Some(Value::Null) => None,
            Some(x) => match x.as_f64() {
                Some(n) if (4.0..=96.0).contains(&n) => Some(n as f32),
                _ => return Err(bad(format!("theme size is from 4 to 96 pt (got {x})"))),
            },
        };
        Ok(Theme {
            body_font: text(&fonts, "body", "theme.fonts")?,
            heading_font: text(&fonts, "heading", "theme.fonts")?,
            size,
            text: color("text")?,
            primary: color("primary")?,
            accent: color("accent")?,
            table_header: color("tableHeader")?,
            table_header_text: color("tableHeaderText")?,
            logo: text(&o, "logo", "theme")?,
        })
    }

    fn header_fill(&self) -> Rgb {
        self.table_header.or(self.primary).unwrap_or(Rgb(0xD9, 0xE2, 0xF3))
    }

    fn header_text(&self) -> Option<Rgb> {
        self.table_header_text.or_else(|| {
            let Rgb(r, g, b) = self.header_fill();
            let lum = 0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b);
            (lum < 140.0).then_some(Rgb(0xFF, 0xFF, 0xFF))
        })
    }
}

/// Apply `theme` as one style batch; what was applied.
pub fn apply_theme(s: &mut Session, t: &Theme) -> Result<(Vec<String>, Vec<String>), CmdError> {
    let mut applied = Vec::new();
    let st = &mut s.doc.styles;
    if let Some(n) = st.get_mut("Normal") {
        if let Some(f) = &t.body_font {
            n.chr.font = Some(f.clone());
            n.chr.font_cs = Some(f.clone());
        }
        if let Some(c) = t.text {
            n.chr.color = Some(TextColor::Rgb(c));
        }
        if let Some(sz) = t.size {
            n.chr.size = Some(sz);
            n.chr.size_cs = Some(sz);
        }
    }
    if t.body_font.is_some() {
        st.default_chr.font = t.body_font.clone();
        applied.push("body font".into());
    }
    if t.text.is_some() {
        applied.push("text colour".into());
    }
    for id in ["Heading1", "Heading2", "Heading3", "Heading4", "Heading5", "Heading6", "Title", "Subtitle", "TOCHeading"] {
        if let Some(h) = st.get_mut(id) {
            if let Some(f) = &t.heading_font {
                h.chr.font = Some(f.clone());
                h.chr.font_cs = Some(f.clone());
            }
            let color = if id == "Subtitle" || id == "Heading3" || id == "Heading4" { t.accent.or(t.primary) } else { t.primary };
            if let Some(c) = color {
                h.chr.color = Some(TextColor::Rgb(c));
            }
        }
    }
    if t.heading_font.is_some() {
        applied.push("heading font".into());
    }
    if t.primary.is_some() {
        applied.push("heading colour".into());
    }
    if let Some(c) = t.accent.or(t.primary)
        && let Some(h) = st.get_mut("Hyperlink")
    {
        h.chr.color = Some(TextColor::Rgb(c));
        applied.push("link colour".into());
    }
    // Table header rows already in the document follow the theme too: the rows repeated as header rows, else the first row of a
    // table whose style shows a header row (Word's Table Design › Header Row on a style that formats it), nested tables included.
    // WHIQ (item 78): said only when a header row was coloured — "table header colours" was answered whenever a colour was given,
    // and only rows repeated as header rows were coloured, so it changed nothing; a header text colour alone colours the text only
    // (it was dropped); a table whose style shows no header row (a layout table) is left alone (review of item 78)
    let mut notes: Vec<String> = Vec::new();
    if t.table_header.is_some() || t.primary.is_some() || t.table_header_text.is_some() {
        let fill = (t.table_header.is_some() || t.primary.is_some()).then(|| t.header_fill());
        let styles = s.doc.styles.clone();
        let n = colour_header_rows(&mut s.doc.body, &styles, fill, t.header_text());
        if n > 0 {
            applied.push(format!("table header colours ({n} table{})", if n == 1 { "" } else { "s" }));
        } else if t.table_header.is_some() || t.table_header_text.is_some() {
            notes.push(
                "table header colours: no table in the document shows a header row (a table style that formats one, with Table Design › Header Row on, or a row repeated as a header row), so none was coloured; the theme colours only the tables already in the document".into(),
            );
        }
    }
    // Ledger point 128 (b), the owner's decision 2026-12-21: the document's own theme follows too (Design › Colors and Fonts), so
    // Word's theme fonts and colours, and whatever takes them from the theme, are the house theme's: body font → the theme's body
    // (minor) font, heading font → its heading (major) font, text → Text/Background Dark 1, primary → Accent 1, accent → Accent 2.
    let mut theme_changed = Vec::new();
    {
        let set = &mut s.doc.settings;
        if let Some(f) = &t.body_font {
            set.minor_font = f.clone();
            theme_changed.push("body font");
        }
        if let Some(f) = &t.heading_font {
            set.major_font = f.clone();
            theme_changed.push("heading font");
        }
        let before = set.theme_colors.clone();
        let mut colours: Vec<Rgb> =
            (0..wordcraft_doc::THEME_COLORS.len()).map(|i| before.get(i).or_else(|| wordcraft_doc::THEME_COLORS.get(i)).copied().unwrap_or_default()).collect();
        for (slot, c, what) in [(0, t.text, "Dark 1"), (4, t.primary, "Accent 1"), (5, t.accent, "Accent 2")] {
            if let Some(c) = c {
                colours[slot] = c;
                theme_changed.push(what);
            }
        }
        if colours != before && (t.text.is_some() || t.primary.is_some() || t.accent.is_some()) {
            // shapes that take their colours from the theme through their style follow it, as in Word
            let (old, new) = (before.clone(), colours.clone());
            s.doc.objects_mut(&|o| matches!(o, InlineObject::Shape { .. } | InlineObject::Group { .. }), &mut |o| restyle(o, &old, &new));
            s.doc.settings.theme_colors = colours;
        }
    }
    if !theme_changed.is_empty() {
        applied.push(format!("the document's theme ({})", theme_changed.join(", ")));
    }
    s.touch();
    if let Some(logo) = &t.logo {
        // The logo, top right of the header (a header is made when there is none).
        let id = match s.doc.last_section.headers.default {
            Some(id) => id,
            None => {
                let mut p = Paragraph::new();
                p.props.align = Some(Align::Right);
                let id = s.doc.try_add_part(PartKind::Header, vec![para_block(p)])?;
                s.doc.last_section.headers.default = Some(id);
                id
            }
        };
        s.sel = Selection::caret(Pos { story: StoryRef::Part(id), path: wordcraft_doc::Path::top(0), off: 0 });
        s.join_next_undo();
        s.run("insert.picture", &json!({"path": logo, "width": 90})).map_err(|e| CmdError::Failed(format!("logo {logo}: {e}")))?;
        if let Ok(p) = s.doc.para_mut(StoryRef::Part(id), &wordcraft_doc::Path::top(0)) {
            p.props.align = Some(Align::Right);
            p.touch();
        }
        s.sel = Selection::caret(s.doc.start_of(StoryRef::Body));
        applied.push("logo".into());
    }
    Ok((applied, notes))
}

/// The header rows of the tables in `blocks` (nested ones too) take `fill` and `ink` when given; the number of tables coloured.
/// A table's header rows are those it repeats as header rows, else its first row when its style options show a header row and its
/// style formats one (Word shows nothing for the option on a style with no first-row formatting, as a layout table's).
fn colour_header_rows(blocks: &mut wordcraft_doc::Blocks, styles: &wordcraft_doc::styles::StyleSheet, fill: Option<Rgb>, ink: Option<Rgb>) -> usize {
    let mut n = 0;
    for b in blocks.iter_mut() {
        if !matches!(**b, Block::Table(_)) {
            continue;
        }
        let Block::Table(tb) = Arc::make_mut(b) else { continue };
        let styled = tb.props.look.header_row
            && tb.props.style.as_deref().and_then(|id| styles.table_style(id)).is_some_and(|st| {
                st.parts.header_fill.is_some()
                    || st.parts.header_borders.is_some()
                    || st.parts.header_chr != wordcraft_doc::props::CharProps::default()
            });
        let repeated = tb.rows.iter().take_while(|r| r.props.header).count();
        let count = if repeated > 0 { repeated } else { usize::from(styled) };
        for row in tb.rows.iter_mut().take(count) {
            for cell in row.cells.iter_mut() {
                if let Some(f) = fill {
                    cell.props.shading = Some(f);
                }
                for cb in cell.blocks.iter_mut() {
                    if let (Block::Para(p), Some(i)) = (Arc::make_mut(cb), ink) {
                        let len = p.len();
                        let _ = p.format(0, len, &|c| c.color = Some(TextColor::Rgb(i)));
                    }
                }
            }
        }
        n += usize::from(count > 0);
        for row in tb.rows.iter_mut() {
            for cell in row.cells.iter_mut() {
                n += colour_header_rows(&mut cell.blocks, styles, fill, ink);
            }
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wordcraft_doc::Document;
    use wordcraft_doc::props::{Rgb, TextColor};

    use crate::Session;

    /// Ledger point 128 (b): the document's theme part follows the house theme — Word's Design tab then shows its fonts and colours.
    #[test]
    fn a_theme_rewrites_the_documents_own_theme() {
        let mut s = Session::new(Document::from_text("Body text"));
        let r = s
            .run(
                "styles.applyTheme",
                &json!({"theme": {"fonts": {"body": "Noto Sans", "heading": "Noto Serif"}, "colors": {"text": "222222", "primary": "#1F3864", "accent": "2E75B6"}}}),
            )
            .unwrap();
        assert!(r["applied"].as_array().unwrap().iter().any(|a| a.as_str().is_some_and(|a| a.starts_with("the document's theme"))), "{r}");
        assert_eq!((s.doc.settings.minor_font.as_str(), s.doc.settings.major_font.as_str()), ("Noto Sans", "Noto Serif"));
        assert_eq!(&s.doc.settings.theme_colors[..6], &[Rgb(0x22, 0x22, 0x22), s.doc.settings.theme_colors[1], s.doc.settings.theme_colors[2], s.doc.settings.theme_colors[3], Rgb(0x1F, 0x38, 0x64), Rgb(0x2E, 0x75, 0xB6)]);
        let bytes = wordcraft_docx::write(&s.doc).unwrap();
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut theme = String::new();
        std::io::Read::read_to_string(&mut z.by_name("word/theme/theme1.xml").unwrap(), &mut theme).unwrap();
        assert!(theme.contains(r#"<a:minorFont><a:latin typeface="Noto Sans"/>"#) && theme.contains(r#"<a:majorFont><a:latin typeface="Noto Serif"/>"#), "{theme}");
        assert!(theme.contains(r#"<a:accent1><a:srgbClr val="1F3864"/>"#) && theme.contains(r#"<a:accent2><a:srgbClr val="2E75B6"/>"#) && theme.contains(r#"<a:dk1><a:srgbClr val="222222"/>"#), "{theme}");
    }

    #[test]
    fn a_theme_sets_the_fonts_and_colours_as_one_style_batch() {
        let mut s = Session::new(Document::from_text("Body text"));
        let r = s
            .run(
                "styles.applyTheme",
                &json!({"theme": {"fonts": {"body": "Noto Sans", "heading": "Noto Serif"}, "colors": {"primary": "#1F3864", "accent": "2E75B6"}}}),
            )
            .unwrap();
        assert!(!r["applied"].as_array().unwrap().is_empty(), "{r}");
        assert_eq!(s.doc.styles.get("Normal").unwrap().chr.font.as_deref(), Some("Noto Sans"));
        assert_eq!(s.doc.styles.get("Heading1").unwrap().chr.color, Some(TextColor::Rgb(Rgb(0x1F, 0x38, 0x64))));
        let e = s.run("styles.applyTheme", &json!({"theme": {"size": 200}})).unwrap_err();
        assert!(e.to_string().contains("from 4 to 96 pt"), "{e}");
        // (item 64, rule A) a name the theme does not have, a colour it cannot read and a theme outside `theme` are refused, named
        let e = s.run("styles.applyTheme", &json!({"theme": {"fonts": {"bdy": "Arial"}}})).unwrap_err().to_string();
        assert!(e.contains("theme.fonts has no `bdy`; it takes body, heading"), "{e}");
        let e = s.run("styles.applyTheme", &json!({"theme": {"colors": {"accent": "teal"}}})).unwrap_err().to_string();
        assert!(e.contains("theme.colors.accent is RRGGBB (got teal)"), "{e}");
        let e = s.run("styles.applyTheme", &json!({"fonts": {"body": "Arial"}})).unwrap_err().to_string();
        assert!(e.contains("`theme` is required"), "{e}");
    }

    // WHIQ (item 78, and its review): the header rows Word shows take the header colours — the rows repeated as header rows, or the
    // first row of a table whose style formats one — and the answer counts them; a table whose style shows none (Table Grid, a
    // layout table) is left alone, said when no table was coloured; a header text colour alone colours the text only
    #[test]
    fn table_header_colours_are_said_only_when_applied() {
        let first =
            |s: &Session| s.doc.body.iter().find_map(|b| if let wordcraft_doc::Block::Table(t) = &**b { Some(t.clone()) } else { None }).unwrap();
        let mut s = Session::new(Document::from_text("Body text"));
        let r = s.run("styles.applyTheme", &json!({"theme": {"colors": {"tableHeader": "#1F3864"}}})).unwrap();
        assert!(r["applied"].as_array().unwrap().is_empty(), "{r}");
        assert!(r["notes"][0].as_str().is_some_and(|n| n.contains("no table in the document shows a header row")), "{r}");
        // Table Grid: no header row shown, so none coloured
        s.run("insert.table", &json!({"rows": 3, "cols": 2})).unwrap();
        let r = s.run("styles.applyTheme", &json!({"theme": {"colors": {"tableHeader": "#1F3864"}}})).unwrap();
        assert!(r["notes"][0].is_string(), "{r}");
        assert_eq!(first(&s).rows[0].cells[0].props.shading, None);
        // a row repeated as a header row is one
        s.run("table.repeatHeader", &json!({"value": true})).unwrap();
        let r = s.run("styles.applyTheme", &json!({"theme": {"colors": {"tableHeader": "#1F3864"}}})).unwrap();
        assert_eq!(r["applied"], json!(["table header colours (1 table)"]), "{r}");
        let tb = first(&s);
        assert_eq!(tb.rows[0].cells[0].props.shading, Some(Rgb(0x1F, 0x38, 0x64)));
        assert_eq!(tb.rows[1].cells[0].props.shading, None);
        // a header text colour alone colours the text and leaves the fill
        let r = s.run("styles.applyTheme", &json!({"theme": {"colors": {"tableHeaderText": "#FF0000"}}})).unwrap();
        assert_eq!(r["applied"], json!(["table header colours (1 table)"]), "{r}");
        assert_eq!(first(&s).rows[0].cells[0].props.shading, Some(Rgb(0x1F, 0x38, 0x64)));
    }
}

/// A shape whose fill or outline comes from its kept style (`wps:style`) and is still the one the old theme gave takes the new
/// theme's; a colour set on the shape itself stays. Group members too.
fn restyle(o: &mut InlineObject, old: &[Rgb], new: &[Rgb]) {
    match o {
        InlineObject::Shape { fill, stroke, stroke_width, float, extra, .. } => {
            let Some(k) = float.kept.as_deref() else { return };
            let Some(style) = k.style.as_deref() else { return };
            let (Some(was), Some(now)) = (wordcraft_docx::style_paint(style, old), wordcraft_docx::style_paint(style, new)) else { return };
            let mut k = k.clone();
            if k.style_fill == Some(*fill) && *fill == was.0 {
                *fill = now.0;
                k.style_fill = Some(now.0);
            }
            let arrows = (extra.arrow_start, extra.arrow_end);
            if k.style_ln == Some(wordcraft_doc::para::DrawingKeep::outline(*stroke, *stroke_width, arrows)) && *stroke == was.1 {
                *stroke = now.1;
                k.style_ln = Some(wordcraft_doc::para::DrawingKeep::outline(*stroke, *stroke_width, arrows));
            }
            float.kept = Some(std::sync::Arc::new(k));
        }
        InlineObject::Group { children, .. } => children.iter_mut().for_each(|c| restyle(&mut c.obj, old, new)),
        _ => {}
    }
}
