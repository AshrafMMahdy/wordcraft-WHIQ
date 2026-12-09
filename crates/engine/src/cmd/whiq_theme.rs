//! WHIQ: `styles.applyTheme` applies a theme to a document as one style batch: body and heading
//! fonts, the body size, text, heading and accent colours, table header colours, and a logo in the
//! header.

use std::sync::Arc;

use serde_json::{Value, json};
use wordcraft_doc::props::{Align, Rgb, TextColor};
use wordcraft_doc::{Block, Paragraph, PartKind, Pos, StoryRef, para_block};

use crate::{CmdError, CommandSpec, Selection, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("styles.applyTheme", "Apply Theme", "Agents", |s, v| {
            check_theme(v.get("theme").unwrap_or(v))?;
            let theme = Theme::from_json(v.get("theme").unwrap_or(v));
            let applied = apply_theme(s, &theme)?;
            Ok(json!({"applied": applied}))
        })
        .params(r#"{"theme": {"fonts"?: {"body"?, "heading"?}, "colors"?: {"text"?, "primary"?, "accent"?, "tableHeader"?, "tableHeaderText"?}, "logo"?: path, "size"?: pt}} → {applied: [what changed]}"#),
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

/// A theme's text size outside 4–96 pt is refused, naming it (item 26: it was dropped without a word).
// AGREED LIMIT (owner, 2026-11-28): 4 to 96 pt — a theme's body text size — why: item 26 rule 1, "Wrong input - Agreed" — arbitrary by agreement (a body size outside it is no document's).
fn check_theme(v: &Value) -> Result<(), CmdError> {
    match v.get("size").or_else(|| v.get("font_size")) {
        Some(x) if !x.as_f64().is_some_and(|n| (4.0..=96.0).contains(&n)) => Err(CmdError::Params(format!("theme size is from 4 to 96 pt (got {x})"))),
        _ => Ok(()),
    }
}

impl Theme {
    /// From `{"fonts": {"body", "heading"}, "colors": {…}, "logo", "size"}`, with flat and
    /// snake/camel spellings accepted.
    pub fn from_json(v: &Value) -> Theme {
        let get = |paths: &[&[&str]]| -> Option<String> {
            paths.iter().find_map(|path| {
                let mut cur = v;
                for k in *path {
                    cur = cur.get(*k)?;
                }
                cur.as_str().map(str::to_string)
            })
        };
        let color = |paths: &[&[&str]]| get(paths).and_then(|c| Rgb::parse(c.trim().trim_start_matches('#')));
        Theme {
            body_font: get(&[&["fonts", "body"], &["font"], &["body_font"], &["bodyFont"]]),
            heading_font: get(&[&["fonts", "heading"], &["fonts", "headings"], &["heading_font"], &["headingFont"]]),
            size: v.get("size").or_else(|| v.get("font_size")).and_then(Value::as_f64).map(|x| x as f32).filter(|x| (4.0..=96.0).contains(x)),
            text: color(&[&["colors", "text"], &["text_color"], &["textColor"]]),
            primary: color(&[&["colors", "primary"], &["primary_color"], &["primaryColor"], &["primary"]]),
            accent: color(&[&["colors", "accent"], &["accent_color"], &["accentColor"], &["accent"]]),
            table_header: color(&[&["colors", "tableHeader"], &["colors", "table_header"], &["table_header"]]),
            table_header_text: color(&[&["colors", "tableHeaderText"], &["colors", "table_header_text"], &["table_header_text"]]),
            logo: get(&[&["logo"], &["logo_path"], &["logoPath"]]),
        }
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
pub fn apply_theme(s: &mut Session, t: &Theme) -> Result<Vec<String>, CmdError> {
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
    // Table header rows already in the document follow the theme too.
    if t.table_header.is_some() || t.primary.is_some() {
        let fill = t.header_fill();
        let ink = t.header_text();
        for b in s.doc.body.iter_mut() {
            if let Block::Table(tb) = Arc::make_mut(b)
                && let Some(row) = tb.rows.first_mut().filter(|r| r.props.header)
            {
                for cell in row.cells.iter_mut() {
                    cell.props.shading = Some(fill);
                    for cb in cell.blocks.iter_mut() {
                        if let (Block::Para(p), Some(i)) = (Arc::make_mut(cb), ink) {
                            let len = p.len();
                            let _ = p.format(0, len, &|c| c.color = Some(TextColor::Rgb(i)));
                        }
                    }
                }
            }
        }
        applied.push("table header colours".into());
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
    Ok(applied)
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wordcraft_doc::Document;
    use wordcraft_doc::props::{Rgb, TextColor};

    use crate::Session;

    #[test]
    fn a_theme_sets_the_fonts_and_colours_as_one_style_batch() {
        let mut s = Session::new(Document::from_text("Body text"));
        let r = s
            .run("styles.applyTheme", &json!({"theme": {"fonts": {"body": "Noto Sans", "heading": "Noto Serif"}, "colors": {"primary": "#1F3864", "accent": "2E75B6"}}}))
            .unwrap();
        assert!(!r["applied"].as_array().unwrap().is_empty(), "{r}");
        assert_eq!(s.doc.styles.get("Normal").unwrap().chr.font.as_deref(), Some("Noto Sans"));
        assert_eq!(s.doc.styles.get("Heading1").unwrap().chr.color, Some(TextColor::Rgb(Rgb(0x1F, 0x38, 0x64))));
        let e = s.run("styles.applyTheme", &json!({"theme": {"size": 200}})).unwrap_err();
        assert!(e.to_string().contains("from 4 to 96 pt"), "{e}");
    }
}
