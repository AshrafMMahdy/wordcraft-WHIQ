//! Paste Special: paste the clipboard in a chosen format (formatted, RTF, HTML, picture,
//! unformatted), and the formatted content Paste and Merge Formatting take from other programs.
//!
//! The clipboard can hold several representations of the same content. WordCraft's own copy keeps
//! a rich fragment; the system clipboard gives text, and callers (agents, the CLI, a front end
//! with a richer clipboard) may pass `html`, `rtf` or a `picture` too. Text that is itself RTF or
//! HTML source can also be pasted as that format. Paste keeps the source formatting of another
//! program's HTML or RTF; Merge Formatting keeps only its emphasis (#687).

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Value, json};
use wordcraft_doc::edit::Fragment;
use wordcraft_doc::{Block, Document, Paragraph};

use super::{delete_selection, sel_result};
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};

/// Largest clipboard payload (text, HTML, RTF, or a picture as base64) the paste commands read: the
/// process's memory budget, as for a file read whole (item 26 rule 5). WHIQ (item 68): this was a
/// fixed 16 MB (96 MB for a picture), which no one agreed.
pub fn max_paste_bytes() -> usize {
    usize::try_from(wordcraft_doc::memory::budget()).unwrap_or(usize::MAX)
}

/// Why a clipboard payload is not read: it is over [`max_paste_bytes`].
fn too_large(what: &str) -> String {
    format!("the clipboard's {what} is larger than this process's {} MB memory budget (--max-memory-mb)", max_paste_bytes() >> 20)
}
/// Nesting depth we follow when adjusting pasted tables: the document's own.
const MAX_DEPTH: usize = wordcraft_doc::MAX_TABLE_DEPTH;

/// The formats, in the order the dialog lists them: (id, label).
pub const FORMATS: [(&str, &str); 5] = [
    ("formatted", "Formatted Text"),
    ("rtf", "Rich Text Format (RTF)"),
    ("html", "HTML Format"),
    ("picture", "Picture"),
    ("text", "Unformatted Text"),
];

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("edit.pasteSpecial", "Paste Special", "Home › Clipboard › Paste", paste_special)
            .key("Mod+Alt+V")
            .params(r#"{"as"?: "formatted"|"rtf"|"html"|"picture"|"text", "text"?: string, "html"?: string, "rtf"?: string, "picture"?: base64}"#),
    ]
}

/// Clipboard text from the params (system clipboard), else WordCraft's own copy.
fn clip_text(s: &Session, v: &Value) -> Option<String> {
    match p::str(v, "text") {
        Some(t) => Some(t.replace("\r\n", "\n")),
        None => s.clipboard.as_ref().map(Fragment::plain_text),
    }
}

fn looks_like_rtf(t: &str) -> bool {
    t.trim_start().starts_with("{\\rtf")
}

fn looks_like_html(t: &str) -> bool {
    let t = t.trim_start();
    t.starts_with('<') && (t.contains("</") || t.contains("/>"))
}

/// The source for a format, if the clipboard has it.
fn source(s: &Session, v: &Value, fmt: &str) -> Option<String> {
    let non_empty = |t: String| if t.is_empty() { None } else { Some(t) };
    match fmt {
        "formatted" => {
            let f = s.clipboard.as_ref()?;
            // System clipboard text that isn't our own copy means someone else copied since.
            match p::str(v, "text") {
                Some(t) if f.clipboard_text() != t.replace("\r\n", "\n") => None,
                _ => Some(String::new()),
            }
        }
        "rtf" => p::str(v, "rtf").map(str::to_string).or_else(|| clip_text(s, v).filter(|t| looks_like_rtf(t))).and_then(non_empty),
        "html" => p::str(v, "html").map(str::to_string).or_else(|| clip_text(s, v).filter(|t| looks_like_html(t))).and_then(non_empty),
        "picture" => p::str(v, "picture").map(str::to_string).and_then(non_empty),
        "text" => clip_text(s, v).and_then(non_empty),
        _ => None,
    }
}

/// Formats the clipboard can be pasted as, best first.
pub fn available(s: &Session, v: &Value) -> Vec<&'static str> {
    FORMATS.iter().map(|(id, _)| *id).filter(|id| source(s, v, id).is_some()).collect()
}

fn formats_json(ids: &[&str]) -> Value {
    json!(ids.iter().map(|id| json!({"id": id, "label": FORMATS.iter().find(|(f, _)| f == id).map(|(_, l)| *l).unwrap_or(*id)})).collect::<Vec<_>>())
}

fn paste_special(s: &mut Session, v: &Value) -> CmdResult {
    for k in ["text", "html", "rtf", "picture"] {
        if p::str(v, k).is_some_and(|t| t.len() > max_paste_bytes()) {
            return Err(CmdError::Params(format!("{}: paste less at a time, or raise the engine's memory limit", too_large(&format!("`{k}`")))));
        }
    }
    let ids = available(s, v);
    let Some(fmt) = p::str(v, "as") else {
        // No format chosen: list them and ask a front end (if any) to show the dialog.
        let mut req = json!({"open": "pasteSpecial", "formats": ids});
        for k in ["text", "html", "rtf", "picture"] {
            if let Some(t) = p::str(v, k) {
                req[k] = json!(t);
            }
        }
        s.ui_requests.push(req);
        return Ok(json!({"formats": formats_json(&ids)}));
    };
    let fmt = match fmt.to_ascii_lowercase().as_str() {
        "formatted" | "keep" | "wordcraft" => "formatted",
        "rtf" => "rtf",
        "html" => "html",
        "picture" | "png" | "image" => "picture",
        "text" | "unformatted" | "plain" => "text",
        other => return Err(CmdError::Params(format!("unknown format `{other}` (formatted, rtf, html, picture or text)"))),
    };
    let Some(src) = source(s, v, fmt) else {
        return Err(CmdError::Failed(if ids.is_empty() {
            "the clipboard is empty".into()
        } else {
            format!("the clipboard has no {fmt} content (available: {})", ids.join(", "))
        }));
    };
    let frag = match fmt {
        "text" => {
            super::paste_text(s, &src.replace("\r\n", "\r").replace('\n', "\r"))?;
            let mut r = sel_result(s)?;
            r["pastedAs"] = json!(fmt);
            return Ok(r);
        }
        "picture" => {
            let mut r = super::insert::picture(s, &json!({"data": src}))?;
            r["pastedAs"] = json!(fmt);
            return Ok(r);
        }
        "formatted" => s.clipboard.clone().ok_or_else(|| CmdError::Failed("the clipboard is empty".into()))?,
        "html" => {
            let mut doc = wordcraft_formats::html::import(html_fragment(&src));
            crate::io::fit_automatic_tables(&mut doc, Some(super::page::sect(s).text_width()));
            adopt(s, doc, true)
        }
        _ => adopt(s, wordcraft_formats::rtf::import(src.as_bytes()).map_err(|e| CmdError::Failed(format!("bad RTF: {e}")))?, true),
    };
    insert(s, frag)?;
    let mut r = sel_result(s)?;
    r["pastedAs"] = json!(fmt);
    Ok(r)
}

/// The HTML itself from a Windows "HTML Format" (CF_HTML) clipboard payload — a `Version:` header
/// giving byte offsets — or the text unchanged. The whole page (`StartHTML`..`EndHTML`) is read
/// where the header gives it: the fragment alone drops the page's stylesheet and, for a copy of
/// cells, the `<table>` tag that carries the table's formatting (WHIQ item 68). Hostile offsets
/// fall back to the fragment, then to the text after the header.
pub fn html_fragment(html: &str) -> &str {
    if !html.starts_with("Version:") {
        return html;
    }
    let offset = |key: &str| -> Option<usize> {
        let at = html.find(key)?.checked_add(key.len())?;
        let digits: &str = html.get(at..)?.split(['\r', '\n']).next()?;
        digits.trim().parse().ok()
    };
    for (start, end) in [("StartHTML:", "EndHTML:"), ("StartFragment:", "EndFragment:")] {
        if let (Some(a), Some(b)) = (offset(start), offset(end))
            && let Some(part) = html.get(a..b)
            && part.contains('<')
        {
            return part;
        }
    }
    html.find('<').and_then(|i| html.get(i..)).unwrap_or("")
}

/// Whether an imported document has anything to paste: text, a table, or a picture it carries.
fn has_content(d: &Document) -> bool {
    d.body.iter().any(|b| match &**b {
        Block::Para(p) => !p.text.trim().is_empty() || (!p.objects.is_empty() && !d.media.is_empty()),
        Block::Table(_) => true,
    })
}

/// The formatted copies (HTML, RTF) on the clipboard too large to read, by name.
fn oversized(v: &Value) -> Vec<&'static str> {
    [("html", "HTML"), ("rtf", "RTF")]
        .into_iter()
        .filter(|(k, _)| p::str(v, k).is_some_and(|t| t.len() > max_paste_bytes()))
        .map(|(_, w)| w)
        .collect()
}

/// Another program's formatted copy, from the system clipboard's HTML, else its RTF (#687), as a
/// fragment of this document. `None` when neither is given, either is larger than
/// [`max_paste_bytes`], or it holds nothing to paste (the caller pastes the text then).
pub fn rich_fragment(s: &mut Session, v: &Value) -> Option<Fragment> {
    let fits = |k: &str| p::str(v, k).filter(|t| !t.trim().is_empty() && t.len() <= max_paste_bytes());
    let doc = fits("html").map(|html| wordcraft_formats::html::import(html_fragment(html)));
    let doc = match doc.filter(has_content) {
        Some(mut d) => {
            crate::io::fit_automatic_tables(&mut d, Some(super::page::sect(s).text_width()));
            d
        }
        None => {
            let rtf = fits("rtf").filter(|t| looks_like_rtf(t))?;
            let doc = wordcraft_formats::rtf::import(rtf.as_bytes()).ok().filter(has_content)?;
            if oversized(v).contains(&"HTML") {
                wordcraft_doc::notes::note(format!("{}, so it was not read; its RTF was pasted", too_large("HTML")));
            }
            doc
        }
    };
    Some(adopt(s, doc, true))
}

/// What Paste inserts: WordCraft's own copy while the system clipboard still holds it, else
/// another program's formatted copy (HTML, RTF), else the system clipboard's text.
pub fn paste_fragment(s: &mut Session, v: &Value) -> Result<Fragment, CmdError> {
    let text = p::str(v, "text").map(|t| t.replace("\r\n", "\n"));
    if let Some(f) = &s.clipboard
        && text.as_ref().is_none_or(|t| f.clipboard_text() == *t)
        && (text.is_some() || (p::str(v, "html").is_none() && p::str(v, "rtf").is_none()))
    {
        return Ok(f.clone());
    }
    if let Some(f) = rich_fragment(s, v) {
        return Ok(f);
    }
    // WHIQ (item 68): a formatted copy too large to read is said, never left out without a word
    let big = oversized(v);
    match text {
        Some(t) if !t.is_empty() => {
            for what in big {
                wordcraft_doc::notes::note(format!("{}, so it was not read; its text was pasted", too_large(what)));
            }
            Ok(Fragment::from_text(&t))
        }
        _ => Err(CmdError::Failed(match big.first() {
            Some(what) => format!(
                "{} and the clipboard has no text, so nothing was pasted: copy less at a time, or raise the engine's memory limit",
                too_large(what)
            ),
            None => "the clipboard is empty".into(),
        })),
    }
}

/// Merge Formatting (#687): the pasted text takes the formatting where it lands — the paragraph's
/// and the caret's — keeping only its emphasis (bold, italic, underline, strikethrough).
pub fn merge_formatting(s: &Session, frag: &mut Fragment) {
    let mut base = s.typing_props();
    base.ins = None;
    base.del = None;
    base.fmt_change = None;
    let (start, _) = s.sel.ordered();
    let para = s.doc.para_at(&start).map(|p| p.props.clone()).unwrap_or_default();
    for b in &mut frag.blocks {
        each_para(b, 0, &mut |p| {
            p.props = para.clone();
            for run in &mut p.runs {
                let src = std::mem::replace(&mut run.props, base.clone());
                if src.bold == Some(true) {
                    run.props.bold = Some(true);
                }
                if src.italic == Some(true) {
                    run.props.italic = Some(true);
                }
                if src.underline.is_some_and(|u| u != wordcraft_doc::props::Underline::None) {
                    run.props.underline = src.underline;
                }
                if src.strike == Some(true) {
                    run.props.strike = Some(true);
                }
                run.props.link = src.link;
                // Tracked changes are not formatting: text deleted in the source stays deleted.
                run.props.ins = src.ins;
                run.props.del = src.del;
            }
            p.touch();
        });
    }
}

/// Replace the selection with `frag`, marking it as an insertion under Track Changes.
pub fn insert(s: &mut Session, mut frag: Fragment) -> Result<(), CmdError> {
    super::controls::prepare_edit(s)?;
    let at = delete_selection(s)?;
    let track = s.doc.settings.track_changes;
    let mut rid = None;
    if track {
        // What the last command cut, pasted again: the two ends of a move.
        let r = match super::moves::take_paste(s, &frag) {
            Some(r) => r,
            None => super::new_revision(s, wordcraft_doc::RevisionKind::Insert),
        };
        rid = Some(r);
        // WHIQ (item 66): a table's rows are inserted rows of their own revision, also when the text comes as one end of a move
        // (Word tracks moves of text, not of rows)
        let row_rev = if s.doc.revisions.get(r as usize).is_some_and(|x| x.move_name.is_some()) {
            super::new_revision(s, wordcraft_doc::RevisionKind::Insert)
        } else {
            r
        };
        for b in &mut frag.blocks {
            each_para(b, 0, &mut |p| {
                for run in &mut p.runs {
                    // Text deleted in the source stays deleted: inserted, then deleted.
                    run.props.ins = Some(r);
                    run.props.fmt_change = None;
                }
                p.mark.ins = None;
                p.mark.del = None;
            });
            // WHIQ (item 66): a pasted table's rows are inserted rows, as Word marks them (the table's top level; a nested
            // table's rows go in with the row that holds them)
            if let wordcraft_doc::Block::Table(t) = b {
                for row in &mut t.rows {
                    (row.props.ins, row.props.del) = (Some(row_rev), None);
                }
            }
        }
    }
    let end = s.doc.insert_fragment(&at, &frag)?;
    // The paragraph marks the paste added are inserted too, so rejecting it joins the
    // paragraphs again. The last paragraph ends with the original mark and keeps it.
    if let Some(r) = rid
        && at.story == end.story
        && at.path.parent() == end.path.parent()
    {
        for i in at.path.last()..end.path.last() {
            if let Ok(p) = s.doc.para_mut(at.story, &at.path.with_last(i)) {
                p.mark.ins = Some(r);
                p.mark.del = None;
                p.touch();
            }
        }
    }
    s.sel = Selection::caret(end);
    Ok(())
}

/// Every paragraph in a block, tables included (bounded depth).
pub(crate) fn each_para(b: &mut Block, depth: usize, f: &mut dyn FnMut(&mut Paragraph)) {
    if depth > MAX_DEPTH {
        return;
    }
    match b {
        Block::Para(p) => f(p),
        Block::Table(t) => {
            for row in &mut t.rows {
                for cell in &mut row.cells {
                    for cb in &mut cell.blocks {
                        each_para(Arc::make_mut(cb), depth + 1, f);
                    }
                }
            }
        }
    }
}

/// Point a tracked formatting change at its renumbered revision (dropped when it has none).
fn remap_change<T>(c: &mut Option<Box<wordcraft_doc::props::PropChange<T>>>, rev: &dyn Fn(&mut Option<u32>)) {
    let mut r = c.as_ref().map(|c| c.rev);
    rev(&mut r);
    match (r, c.as_mut()) {
        (Some(v), Some(x)) => x.rev = v,
        _ => *c = None,
    }
}

/// [`remap_change`] for the table, row and cell formatting changes in `b` (bounded depth).
fn remap_table_changes(b: &mut Block, depth: usize, rev: &dyn Fn(&mut Option<u32>)) {
    if depth > MAX_DEPTH {
        return;
    }
    if let Block::Table(t) = b {
        remap_change(&mut t.props.fmt_change, rev);
        for row in &mut t.rows {
            remap_change(&mut row.props.fmt_change, rev);
            // WHIQ (item 66): a row's own insertion or deletion too
            rev(&mut row.props.ins);
            rev(&mut row.props.del);
            for cell in &mut row.cells {
                remap_change(&mut cell.props.fmt_change, rev);
                for cb in &mut cell.blocks {
                    remap_table_changes(Arc::make_mut(cb), depth + 1, rev);
                }
            }
        }
    }
}

/// Section breaks brought in from another document keep their page, but their header and
/// footer ids are that document's: clear them (and the different first page that went with
/// them) so the sections link to the previous section's headers and footers, as in Word.
pub(crate) fn unlink_sections(blocks: &mut [Block]) {
    for b in blocks {
        each_para(b, 0, &mut |p| {
            if let Some(sec) = p.section.as_deref_mut() {
                sec.headers = Default::default();
                sec.footers = Default::default();
                sec.title_page = false;
            }
        });
    }
}

/// An object's references renamed to ours (a picture's media key, a group's members, a drawing's pictures, the parts a
/// kept object — a chart, a diagram, an OLE object — refers to).
fn remap_media(o: &mut wordcraft_doc::InlineObject, media: &BTreeMap<String, String>, parts: &BTreeMap<String, String>) {
    use wordcraft_doc::InlineObject;
    let refs = |rs: &mut Vec<wordcraft_doc::graphic::EmbeddedRef>| {
        for r in rs.iter_mut().filter(|r| !r.external) {
            if let Some(t) = parts.get(&r.target) {
                r.target = t.clone();
            }
        }
    };
    match o {
        InlineObject::Image { media: key, ole, .. } => {
            if let Some(k) = media.get(key.as_str()) {
                *key = k.clone();
            }
            if let Some(e) = ole.as_mut() {
                refs(&mut Arc::make_mut(e).refs);
            }
        }
        InlineObject::Group { children, .. } => {
            for c in children {
                remap_media(&mut c.obj, media, parts);
            }
        }
        InlineObject::Graphic { graphic, .. } => {
            let g = Arc::make_mut(graphic);
            for i in &mut g.items {
                if let wordcraft_doc::graphic::GraphicItem::Image { media: m, .. } = i
                    && let Some(k) = media.get(m.as_str())
                {
                    *m = k.clone();
                }
            }
            if let Some(e) = g.source.as_mut() {
                refs(&mut Arc::make_mut(e).refs);
            }
        }
        InlineObject::Opaque { refs: rs, .. } => refs(rs),
        _ => {}
    }
}

/// Turn an imported document into a fragment of the session's document: bring over the media,
/// lists and styles it refers to (renumbered so they can't collide with ours).
/// `fit`: pictures wider than our text fit it, as pasted pictures do (Insert › Text from File keeps the file's sizes, as
/// Word does).
pub(crate) fn adopt(s: &mut Session, src: Document, fit: bool) -> Fragment {
    let mut media = BTreeMap::new();
    for (key, data) in &src.media {
        let ext = key.rsplit_once('.').map(|(_, e)| e).unwrap_or("png");
        media.insert(key.clone(), s.doc.add_media(data.to_vec(), ext));
    }
    // the parts its kept objects (charts, diagrams, OLE objects) need, or they would be saved without them
    let parts_map = wordcraft_docx::adopt_embedded(&mut s.doc, &src);
    let next_abs = s.doc.numbering.abstracts.iter().map(|a| a.id.saturating_add(1)).max().unwrap_or(0);
    let mut abs_map = BTreeMap::new();
    for (i, a) in src.numbering.abstracts.iter().enumerate() {
        let id = next_abs.saturating_add(i as u32);
        abs_map.insert(a.id, id);
        s.doc.numbering.abstracts.push(wordcraft_doc::numbering::AbstractNum { id, ..a.clone() });
    }
    let next_num = s.doc.numbering.nums.iter().map(|n| n.id.saturating_add(1)).max().unwrap_or(1).max(1);
    let mut num_map = BTreeMap::new();
    for (i, n) in src.numbering.nums.iter().enumerate() {
        let id = next_num.saturating_add(i as u32);
        num_map.insert(n.id, id);
        let abstract_id = abs_map.get(&n.abstract_id).copied().unwrap_or(n.abstract_id);
        s.doc.numbering.nums.push(wordcraft_doc::numbering::Num { id, abstract_id, ..n.clone() });
    }
    for st in &src.styles.styles {
        if s.doc.styles.get(&st.id).is_none() {
            s.doc.styles.upsert(st.clone());
        }
    }
    // Tracked changes the source carries (RTF revisions) point at its own revisions: add them
    // after ours and renumber.
    let rev_base = u32::try_from(s.doc.revisions.len()).unwrap_or(u32::MAX);
    let src_revs = src.revisions.len();
    s.doc.revisions.extend(src.revisions.iter().cloned());
    let rev = |i: &mut Option<u32>| {
        *i = i.filter(|v| (*v as usize) < src_revs).and_then(|v| rev_base.checked_add(v));
    };
    let mut blocks: Vec<Block> = src.body.iter().map(|b| (**b).clone()).collect();
    // Pasted pictures fit our text width, like Insert › Pictures (layout keeps their size).
    if fit {
        let max_w = crate::io::text_width(&s.doc);
        for b in &mut blocks {
            crate::io::fit_block_pictures(b, max_w);
        }
    }
    for b in &mut blocks {
        each_para(b, 0, &mut |p| {
            if let Some(n) = p.props.numbering.as_mut()
                && n.num != 0
            {
                n.num = num_map.get(&n.num).copied().unwrap_or(0);
            }
            for r in &mut p.runs {
                rev(&mut r.props.ins);
                rev(&mut r.props.del);
                remap_change(&mut r.props.fmt_change, &rev);
            }
            rev(&mut p.mark.ins);
            rev(&mut p.mark.del);
            remap_change(&mut p.mark.fmt_change, &rev);
            remap_change(&mut p.props.fmt_change, &rev);
            let mut n = p.props.num_change.as_ref().map(|c| c.rev);
            rev(&mut n);
            match (n, p.props.num_change.as_mut()) {
                (Some(v), Some(c)) => c.rev = v,
                _ => p.props.num_change = None,
            }
            for o in &mut p.objects {
                remap_media(o, &media, &parts_map);
            }
        });
    }
    for b in &mut blocks {
        remap_table_changes(b, 0, &rev);
    }
    unlink_sections(&mut blocks);
    // Text box stories the imported shapes show; pasting gives each a new story of its own.
    // (their pictures renamed to ours, as the body's)
    let parts = src
        .parts
        .into_iter()
        .filter(|(_, p)| p.kind == wordcraft_doc::PartKind::TextBox)
        .map(|(id, mut part)| {
            for b in part.blocks.iter_mut() {
                each_para(Arc::make_mut(b), 0, &mut |p| {
                    for o in &mut p.objects {
                        remap_media(o, &media, &parts_map);
                    }
                });
            }
            (id, part)
        })
        .collect();
    Fragment { blocks, parts }
}
