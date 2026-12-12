//! How a Word shape (`wps:wsp`) looks: its preset geometry, and the fill and outline it gets from its own properties (`wps:spPr`) or, failing those, from the theme through its
//! style references (`wps:style`: `a:fillRef`, `a:lnRef`, ECMA-376 Part 1 §20.1.4.2).

use wordcraft_doc::para::{DrawingKeep, ShapeKind};
use wordcraft_doc::props::Rgb;

use super::drawing_color::{color, fill_colour};
use crate::units::{int, measure};
use crate::xml::El;

/// Outline widths of the theme's three line styles (`a:lnStyleLst`), points: what Word's
/// default themes give (6 350, 12 700 and 19 050 EMU).
const THEME_LINE_WIDTHS: [f32; 3] = [0.5, 1.0, 1.5];

/// The shape kind drawn for DrawingML preset geometry `prst` (ECMA-376 Part 1 §20.1.10.56).
/// Presets WordCraft has no shape for are drawn as the nearest one it has: callouts as the box,
/// round or cloud they point from, flowchart boxes as rectangles.
/// The preset geometry WordCraft writes for a shape of `kind` (`a:prstGeom/@prst`).
pub(crate) fn preset_name(kind: ShapeKind) -> &'static str {
    match kind {
        ShapeKind::Rectangle | ShapeKind::TextBox | ShapeKind::Freeform => "rect",
        ShapeKind::RoundedRectangle => "roundRect",
        ShapeKind::Ellipse => "ellipse",
        ShapeKind::FlowchartOr => "flowChartOr",
        ShapeKind::Triangle => "triangle",
        ShapeKind::RightTriangle => "rtTriangle",
        ShapeKind::Diamond => "diamond",
        ShapeKind::Line => "line",
        ShapeKind::StraightConnector => "straightConnector1",
        ShapeKind::ElbowConnector => "bentConnector3",
        ShapeKind::CurvedConnector => "curvedConnector3",
        ShapeKind::Arrow => "rightArrow",
        ShapeKind::Star => "star5",
        ShapeKind::Heart => "heart",
    }
}

/// WHIQ (item 74): what a picture's (`kind` `None`) or shape's properties `sppr` hold beyond the model, as Word wrote them (see
/// [`DrawingKeep`]). `fill`, the outline (`stroke`, `stroke_width`, `arrows`) and `effects` are what the model read from them.
/// Only what goes beyond what WordCraft writes for the model is kept: a drawing WordCraft wrote keeps nothing.
pub(crate) struct ModelPaint<'a> {
    /// The fill the model writes (none for a line or ink).
    pub fill: Option<Rgb>,
    /// A freeform's line opacity, and whether it is ink.
    pub alpha: f32,
    pub ink: bool,
    pub extra: Option<&'a wordcraft_doc::connector::ShapeExtra>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn drawing_keep(
    sppr: Option<&El>,
    kind: Option<ShapeKind>,
    fill: Option<Rgb>,
    stroke: Option<Rgb>,
    stroke_width: f32,
    arrows: (bool, bool),
    effects: Option<&wordcraft_doc::effects::ShapeEffects>,
    paint: ModelPaint,
) -> Option<std::sync::Arc<DrawingKeep>> {
    use crate::write::story::{effect_list, model_fill, model_line, model_pic_line, same_as_model};
    let sppr = sppr?;
    let mut k = DrawingKeep::default();
    // A part that points at another part of the package (a picture fill's `r:embed`) is not kept: its relationship is not
    // carried, and the model's form of it is written (as before).
    fn rels(e: &El) -> bool {
        e.attrs.iter().any(|(n, _)| n.starts_with("r:")) || e.els().any(rels)
    }
    let keepable = |e: &&El| !rels(e);
    let adjusted = |g: &El| g.child("a:avLst").is_some_and(|l| l.els().next().is_some());
    match (kind, sppr.child("a:prstGeom"), sppr.child("a:custGeom")) {
        // A picture: any shape but a plain rectangle (Word's rounded, oval and other picture styles).
        (None, _, Some(g)) if keepable(&g) => k.geom = Some(g.to_xml_ext()),
        (None, Some(g), None) if g.attr("prst") != Some("rect") || adjusted(g) => k.geom = Some(g.to_xml_ext()),
        // A shape: a preset the model draws as another (a cloud as an ellipse, a star of 10 points as one of 5), or
        // adjustments it does not hold (a rounded rectangle's corner it does).
        (Some(kind), Some(g), _) => {
            let prst = g.attr("prst").unwrap_or("rect");
            let corner_only = kind == ShapeKind::RoundedRectangle && prst == "roundRect";
            if prst != preset_name(kind) || (adjusted(g) && !corner_only) {
                k.geom = Some(g.to_xml_ext());
                k.geom_kind = Some(kind);
            }
        }
        _ => {}
    }
    let fill_el =
        sppr.els().find(|e| matches!(e.name.as_str(), "a:noFill" | "a:solidFill" | "a:gradFill" | "a:blipFill" | "a:pattFill" | "a:grpFill"));
    // A picture's fill is not modelled: any is kept.
    if let Some(f) = fill_el.filter(keepable).filter(|f| kind.is_none() || !same_as_model(f, |w| model_fill(w, paint.fill))) {
        k.fill = Some(f.to_xml_ext());
        k.fill_read = fill;
    }
    let plain_line = |ln: &El| match (kind, paint.extra) {
        (None, _) => same_as_model(ln, |w| model_pic_line(w, stroke, stroke_width)),
        (Some(_), Some(extra)) => same_as_model(ln, |w| model_line(w, stroke, stroke_width, paint.alpha, paint.ink, extra)),
        (Some(_), None) => false,
    };
    if let Some(ln) = sppr.child("a:ln").filter(keepable).filter(|ln| !plain_line(ln)) {
        k.ln = Some(ln.to_xml_ext());
        k.ln_read = Some(DrawingKeep::outline(stroke, stroke_width, arrows));
    }
    let plain_effects = |e: &El| kind.is_some() && effects.is_some_and(|fx| same_as_model(e, |w| effect_list(w, fx)));
    if let Some(e) = sppr.child("a:effectLst").or_else(|| sppr.child("a:effectDag")).filter(keepable).filter(|e| !plain_effects(e)) {
        k.effects = Some(e.to_xml_ext());
        k.effects_read = effects.cloned();
    }
    for n in ["a:scene3d", "a:sp3d"] {
        if let Some(e) = sppr.child(n).filter(keepable) {
            k.three_d.push_str(&e.to_xml_ext());
        }
    }
    (!k.is_empty()).then(|| std::sync::Arc::new(k))
}

pub(crate) fn preset_kind(prst: &str) -> ShapeKind {
    match prst {
        "roundRect"
        | "round1Rect"
        | "round2SameRect"
        | "round2DiagRect"
        | "snipRoundRect"
        | "wedgeRoundRectCallout"
        | "flowChartAlternateProcess"
        | "flowChartTerminator"
        | "plaque" => ShapeKind::RoundedRectangle,
        "ellipse" | "wedgeEllipseCallout" | "cloudCallout" | "cloud" | "flowChartConnector" | "donut" | "flowChartOnlineStorage" => {
            ShapeKind::Ellipse
        }
        "flowChartOr" => ShapeKind::FlowchartOr,
        "triangle" | "flowChartExtract" | "flowChartMerge" => ShapeKind::Triangle,
        "rtTriangle" => ShapeKind::RightTriangle,
        "diamond" | "flowChartDecision" => ShapeKind::Diamond,
        "line" | "lineInv" => ShapeKind::Line,
        "straightConnector1" => ShapeKind::StraightConnector,
        "bentConnector2" | "bentConnector3" | "bentConnector4" | "bentConnector5" => ShapeKind::ElbowConnector,
        "curvedConnector2" | "curvedConnector3" | "curvedConnector4" | "curvedConnector5" => ShapeKind::CurvedConnector,
        "rightArrow" | "leftArrow" | "upArrow" | "downArrow" | "leftRightArrow" | "upDownArrow" | "notchedRightArrow" | "stripedRightArrow" => {
            ShapeKind::Arrow
        }
        "star4" | "star5" | "star6" | "star7" | "star8" | "star10" | "star12" | "star16" | "star24" | "star32" => ShapeKind::Star,
        "heart" => ShapeKind::Heart,
        _ => ShapeKind::Rectangle,
    }
}

/// The shape kind drawn for a legacy VML preset shape type `spt` (`o:spt`, the MSOSPT numbers of
/// [MS-ODRAW] §2.4.24): that of the DrawingML preset of the same shape, through [`preset_kind`],
/// so a preset WordCraft has no shape for is drawn as the nearest one; None for shapes with no
/// preset geometry (freeforms, WordArt text, picture frames) and numbers MSOSPT doesn't define.
pub(crate) fn vml_preset_kind(spt: u32) -> Option<ShapeKind> {
    let prst = match spt {
        // A text box's shapetype: a text box even without text, as DrawingML's `txBox`.
        202 => return Some(ShapeKind::TextBox),
        // Not primitive (freeform), WordArt text shapes, picture frame, host control.
        0 | 24..=31 | 75 | 136..=175 | 201 => return None,
        // Line and straight connector: corner to corner of the shape's box.
        20 | 32 => "line",
        2 => "roundRect",
        3 => "ellipse",
        4 => "diamond",
        5 => "triangle",
        6 => "rtTriangle",
        12 => "star5",
        13 => "rightArrow",
        21 => "plaque",
        23 => "donut",
        33 => "bentConnector2",
        34 => "bentConnector3",
        35 => "bentConnector4",
        36 => "bentConnector5",
        37 => "curvedConnector2",
        38 => "curvedConnector3",
        39 => "curvedConnector4",
        40 => "curvedConnector5",
        58 => "star8",
        59 => "star16",
        60 => "star32",
        62 => "wedgeRoundRectCallout",
        63 => "wedgeEllipseCallout",
        66 => "leftArrow",
        67 => "downArrow",
        68 => "upArrow",
        69 => "leftRightArrow",
        70 => "upDownArrow",
        74 => "heart",
        92 => "star24",
        93 => "stripedRightArrow",
        94 => "notchedRightArrow",
        106 => "cloudCallout",
        110 => "flowChartDecision",
        116 => "flowChartTerminator",
        120 => "flowChartConnector",
        127 => "flowChartExtract",
        128 => "flowChartMerge",
        130 => "flowChartOnlineStorage",
        176 => "flowChartAlternateProcess",
        187 => "star4",
        // Every other preset is drawn as its box, as `preset_kind` does.
        1..=201 => "rect",
        _ => return None,
    };
    Some(preset_kind(prst))
}

/// A shape's fill and outline.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct ShapePaint {
    pub fill: Option<Rgb>,
    pub stroke: Option<Rgb>,
    /// Points.
    pub stroke_width: f32,
}

/// The paint of a shape from its properties `sppr`, falling back on its style `style` (theme
/// colours `theme`) for what they leave out: an explicit `a:noFill` is no fill or outline, an
/// explicit colour wins, and a style reference with index 0 is none.
pub(crate) fn shape_paint(sppr: Option<&El>, style: Option<&El>, theme: &[Rgb]) -> ShapePaint {
    let style_ref = |name: &str| -> Option<(i64, &El)> {
        let r = style?.child(name)?;
        Some((r.attr("idx").and_then(int).unwrap_or(0), r))
    };
    let fill = match sppr {
        Some(s) if s.child("a:noFill").is_some() || s.child("a:blipFill").is_some() => None,
        Some(s) if s.els().any(|c| matches!(c.name.as_str(), "a:solidFill" | "a:gradFill" | "a:pattFill")) => fill_colour(s, theme),
        _ => style_ref("a:fillRef").filter(|(idx, _)| *idx > 0).and_then(|(_, r)| color(r, theme)),
    };
    let ln = sppr.and_then(|s| s.child("a:ln"));
    let line_ref = style_ref("a:lnRef").filter(|(idx, _)| *idx > 0);
    let stroke = match ln {
        Some(l) if l.child("a:noFill").is_some() => None,
        Some(l) if l.els().any(|c| matches!(c.name.as_str(), "a:solidFill" | "a:gradFill" | "a:pattFill")) => fill_colour(l, theme),
        _ => line_ref.and_then(|(_, r)| color(r, theme)),
    };
    let themed_width = line_ref.and_then(|(idx, _)| THEME_LINE_WIDTHS.get(usize::try_from(idx.clamp(1, 3) - 1).unwrap_or(0)).copied());
    let stroke_width = ln
        .and_then(|l| l.attr("w"))
        .and_then(|v| measure(v, 12_700.0))
        .or(themed_width)
        // Word's default outline when the file names none (no outline: no width).
        .unwrap_or(if stroke.is_some() { 0.75 } else { 0.0 })
        .clamp(0.0, wordcraft_doc::MAX_LINE_WIDTH);
    ShapePaint { fill, stroke, stroke_width }
}

/// A VML colour (`strokecolor`, `fillcolor`): `#rrggbb` or `#rgb` (Word follows it with the
/// theme slot, as in `#4472c4 [3204]`), or a colour name.
pub(crate) fn vml_color(v: &str) -> Option<Rgb> {
    let v = v.split_whitespace().next()?;
    if let Some(hex) = v.strip_prefix('#') {
        if hex.len() == 3 && hex.is_ascii() {
            let long: String = hex.chars().flat_map(|c| [c, c]).collect();
            return Rgb::parse(&long);
        }
        return Rgb::parse(hex);
    }
    super::drawing_color::preset_color(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wordcraft_doc::THEME_COLORS;

    fn el(xml: &str) -> El {
        let ns = r#"xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#;
        crate::xml::parse(xml.replace(r#"xmlns:wps="w" xmlns:a="a""#, ns).as_bytes()).unwrap()
    }

    #[test]
    fn theme_styled_connector_gets_its_line_from_the_style() {
        // A connector with no colour of its own (what Word writes for Insert › Shapes › Line):
        // its outline comes from `a:lnRef`, its width from the theme's first line style.
        let sp = el(r#"<wps:spPr xmlns:wps="w" xmlns:a="a"><a:prstGeom prst="line"/><a:ln><a:tailEnd type="triangle"/></a:ln></wps:spPr>"#);
        let st = el(
            r#"<wps:style xmlns:wps="w" xmlns:a="a"><a:lnRef idx="1"><a:schemeClr val="accent4"/></a:lnRef><a:fillRef idx="0"><a:schemeClr val="accent4"/></a:fillRef></wps:style>"#,
        );
        let p = shape_paint(Some(&sp), Some(&st), &THEME_COLORS);
        assert_eq!(p.stroke, Some(THEME_COLORS[7]));
        assert_eq!(p.stroke_width, 0.5);
        assert_eq!(p.fill, None);
    }

    #[test]
    fn flowchart_or_keeps_its_spokes() {
        assert_eq!(preset_kind("flowChartOr"), ShapeKind::FlowchartOr);
    }

    #[test]
    fn explicit_paint_wins_over_the_style() {
        let sp = el(r#"<wps:spPr xmlns:wps="w" xmlns:a="a"><a:noFill/><a:ln><a:solidFill><a:srgbClr val="EE0000"/></a:solidFill></a:ln></wps:spPr>"#);
        let st = el(
            r#"<wps:style xmlns:wps="w" xmlns:a="a"><a:lnRef idx="2"><a:schemeClr val="accent1"><a:shade val="15000"/></a:schemeClr></a:lnRef><a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef></wps:style>"#,
        );
        let p = shape_paint(Some(&sp), Some(&st), &THEME_COLORS);
        assert_eq!((p.fill, p.stroke, p.stroke_width), (None, Some(Rgb(0xEE, 0, 0)), 1.0));
        // Preset and scheme colours as the box's own fill and outline.
        let sp = el(
            r#"<wps:spPr xmlns:wps="w" xmlns:a="a"><a:solidFill><a:schemeClr val="lt1"/></a:solidFill><a:ln w="6350"><a:solidFill><a:prstClr val="black"/></a:solidFill></a:ln></wps:spPr>"#,
        );
        let p = shape_paint(Some(&sp), None, &THEME_COLORS);
        assert_eq!((p.fill, p.stroke, p.stroke_width), (Some(THEME_COLORS[1]), Some(Rgb(0, 0, 0)), 0.5));
        // A style fill with index 0 is none; an outline set to no fill is none.
        let sp = el(r#"<wps:spPr xmlns:wps="w" xmlns:a="a"><a:ln><a:noFill/></a:ln></wps:spPr>"#);
        let st = el(
            r#"<wps:style xmlns:wps="w" xmlns:a="a"><a:lnRef idx="2"><a:schemeClr val="accent1"/></a:lnRef><a:fillRef idx="0"><a:schemeClr val="accent1"/></a:fillRef></wps:style>"#,
        );
        let p = shape_paint(Some(&sp), Some(&st), &THEME_COLORS);
        assert_eq!((p.fill, p.stroke), (None, None));
    }

    #[test]
    fn hostile_style_references_do_not_panic() {
        let st = el(
            r#"<wps:style xmlns:wps="w" xmlns:a="a"><a:lnRef idx="-99999999999"><a:schemeClr val="nope"/></a:lnRef><a:fillRef idx="99999999999"/></wps:style>"#,
        );
        let p = shape_paint(None, Some(&st), &[]);
        assert_eq!((p.fill, p.stroke), (None, None));
        let st = el(r#"<wps:style xmlns:wps="w" xmlns:a="a"><a:lnRef idx="77"><a:srgbClr val="010203"/></a:lnRef></wps:style>"#);
        assert_eq!(shape_paint(None, Some(&st), &[]).stroke_width, 1.5);
    }

    #[test]
    fn presets_map_to_the_nearest_shape() {
        assert_eq!(preset_kind("straightConnector1"), ShapeKind::StraightConnector);
        assert_eq!(preset_kind("bentConnector3"), ShapeKind::ElbowConnector);
        assert_eq!(preset_kind("wedgeRoundRectCallout"), ShapeKind::RoundedRectangle);
        assert_eq!(preset_kind("wedgeEllipseCallout"), ShapeKind::Ellipse);
        assert_eq!(preset_kind("wedgeRectCallout"), ShapeKind::Rectangle);
        assert_eq!(preset_kind("flowChartDecision"), ShapeKind::Diamond);
    }

    #[test]
    fn vml_presets_map_like_drawingml_presets() {
        assert_eq!(vml_preset_kind(13), Some(ShapeKind::Arrow));
        assert_eq!(vml_preset_kind(12), Some(ShapeKind::Star));
        assert_eq!(vml_preset_kind(32), Some(ShapeKind::Line));
        assert_eq!(vml_preset_kind(202), Some(ShapeKind::TextBox));
        // The nearest shape, as `preset_kind` gives it: left arrow, right triangle, four-point
        // star, rounded callout, elbow connector, a bevel (its box).
        assert_eq!(vml_preset_kind(66), Some(ShapeKind::Arrow));
        assert_eq!(vml_preset_kind(6), Some(ShapeKind::RightTriangle));
        assert_eq!(vml_preset_kind(187), Some(ShapeKind::Star));
        assert_eq!(vml_preset_kind(62), Some(ShapeKind::RoundedRectangle));
        assert_eq!(vml_preset_kind(34), Some(ShapeKind::ElbowConnector));
        assert_eq!(vml_preset_kind(84), Some(ShapeKind::Rectangle));
        // No preset geometry: freeform, WordArt text, picture frame, host control, out of range.
        for spt in [0, 24, 31, 136, 175, 75, 201, 203, u32::MAX] {
            assert_eq!(vml_preset_kind(spt), None, "{spt}");
        }
    }

    #[test]
    fn vml_colours() {
        assert_eq!(vml_color("#ffc000 [3207]"), Some(Rgb(0xFF, 0xC0, 0)));
        assert_eq!(vml_color("#f00"), Some(Rgb(0xFF, 0, 0)));
        assert_eq!(vml_color("black"), Some(Rgb(0, 0, 0)));
        assert_eq!(vml_color("#é"), None);
        assert_eq!(vml_color(""), None);
    }
}
