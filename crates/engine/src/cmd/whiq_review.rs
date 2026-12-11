//! WHIQ: review helpers for agents.
//!
//! - `review.changeReport`: every tracked change with a stable id, kind, author, date, text and
//!   location (and the comments) — the Reviewing Pane as a list.
//! - `review.resolve`: accept or reject changes by id, by author, by kind, or all.
//! - [`select_near`]: `select.text`'s near match (item 64: the anchor matching of the removed
//!   `review.edit` / `review.find`, now part of selecting the text) — exactly, then ignoring case,
//!   then ignoring quote / dash / space differences, then the closest phrase, read as the document
//!   reads (tracked deletions left out).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use wordcraft_doc::para::OBJ;
use wordcraft_doc::{Path, Pos, StoryRef};

use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("review.changeReport", "Change Report", "Agents", report)
            .params(r#"{"author"?: string, "kind"?: "insert|delete|format|moveFrom|moveTo"} → {changes: [{id, kind, author, date, text, in ("main text", "header", "footer", "footnote 2", "endnote 1", "comment", "text box"), paragraph (in its story), location, context, row?: true (a table row inserted or deleted as a whole)}], comments: [{id, author, date, text, anchor, paragraph}], authors, counts}"#)
            .pure(),
        CommandSpec::new("review.resolve", "Accept or Reject Changes", "Agents", resolve).params(
            r#"{"accept": bool, "ids"?: [change id from review.changeReport], "author"?: string, "kind"?: "insert|delete|format|moveFrom|moveTo", "all"?: bool} → {resolved: [ids], notFound: [ids], remaining}"#,
        ),
    ]
}

/// A paragraph's text as a reader sees it (tracked deletions and objects left out), and where
/// each of its characters is.
struct Vis {
    story: StoryRef,
    path: Path,
    chars: std::sync::Arc<Vec<char>>,
    /// Byte offset and length in the paragraph's text of each visible character.
    at: std::sync::Arc<Vec<(usize, usize)>>,
    len: usize,
}

type VisData = (std::sync::Arc<Vec<char>>, std::sync::Arc<Vec<(usize, usize)>>);

fn vis_data(p: &wordcraft_doc::Paragraph) -> VisData {
    let mut chars = Vec::with_capacity(p.text.len());
    let mut at = Vec::with_capacity(p.text.len());
    for (range, props) in p.run_ranges() {
        if props.del.is_some() {
            continue;
        }
        let Some(text) = p.text.get(range.clone()) else { continue };
        for (i, c) in text.char_indices() {
            if c == OBJ {
                continue;
            }
            chars.push(c);
            at.push((range.start + i, c.len_utf8()));
        }
    }
    (std::sync::Arc::new(chars), std::sync::Arc::new(at))
}

fn visible(s: &Session) -> Vec<Vis> {
    visible_in(s, StoryRef::Body)
}

fn visible_in(s: &Session, story: StoryRef) -> Vec<Vis> {
    let mut out = Vec::new();
    for path in s.doc.para_paths(story) {
        let Some(p) = s.doc.para(story, &path) else { continue };
        let (chars, at) = vis_data(p);
        out.push(Vis { story, path, chars, at, len: p.len() });
    }
    out
}

/// The text of a paragraph from byte `from` to `to` as a reader sees it: tracked deletions and objects left out (item 64).
pub(crate) fn visible_text(p: &wordcraft_doc::Paragraph, from: usize, to: usize) -> String {
    let (chars, at) = vis_data(p);
    chars.iter().zip(at.iter()).filter(|(_, (off, _))| *off >= from && *off < to).map(|(c, _)| *c).collect()
}

/// WHIQ (item 64): `select.text`'s exact match, in `stories` in turn, read as a reader reads (tracked deletions and objects left
/// out, as Word's Find reads them): the range of the `occurrence`-th match, or how many there are.
pub(crate) fn exact_range(s: &Session, stories: &[StoryRef], needle: &str, occurrence: usize) -> Result<(Pos, Pos), usize> {
    let needle: Vec<char> = needle.chars().collect();
    let mut count = 0;
    for story in stories {
        let vis = visible_in(s, *story);
        let hits = exact_hits(&vis, &needle, false);
        if let Some(h) = hits.get(occurrence.saturating_sub(1 + count)).filter(|_| count < occurrence)
            && let Some(r) = h.range(&vis)
        {
            return Ok(r);
        }
        count += hits.len();
    }
    Err(count)
}

/// A located anchor: paragraph (index in `visible`), visible character range, how it matched.
#[derive(Clone, Debug)]
struct Hit {
    para: usize,
    start: usize,
    end: usize,
    kind: &'static str,
    score: f64,
}

impl Hit {
    fn found(&self, vis: &[Vis]) -> String {
        vis.get(self.para).map(|v| v.chars.get(self.start..self.end).unwrap_or(&[]).iter().collect()).unwrap_or_default()
    }
    /// The byte positions of the match.
    fn range(&self, vis: &[Vis]) -> Option<(Pos, Pos)> {
        let v = vis.get(self.para)?;
        let a = if self.start >= v.at.len() { v.len } else { v.at.get(self.start)?.0 };
        let b = match self.end.checked_sub(1).and_then(|i| v.at.get(i)) {
            Some((off, l)) if self.end > self.start => off + l,
            _ => a,
        };
        let pos = |off| Pos { story: v.story, path: v.path.clone(), off };
        Some((pos(a), pos(b)))
    }
    fn json(&self, vis: &[Vis]) -> Value {
        let path = vis.get(self.para).map(|v| v.path.0.clone()).unwrap_or_default();
        json!({"kind": self.kind, "score": (self.score * 1000.0).round() / 1000.0, "found": self.found(vis), "paragraph": self.para, "path": path, "start": self.start, "end": self.end})
    }
}

/// Typographic variants read as their plain forms, for the `normalized` match.
fn plain_char(c: char) -> char {
    match c {
        '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' | '\u{2032}' => '\'',
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' | '\u{2033}' => '"',
        '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
        '\u{00A0}' | '\u{2000}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\t' | '\n' => ' ',
        c => c,
    }
}

/// `chars` normalised (plain quotes and dashes, one space for any run of white space, lower
/// case), with the original index of each normalised character.
fn normalise(chars: &[char]) -> (Vec<char>, Vec<usize>) {
    let mut out = Vec::with_capacity(chars.len());
    let mut origin = Vec::with_capacity(chars.len());
    for (i, c) in chars.iter().enumerate() {
        let c = plain_char(*c);
        if c == ' ' && out.last() == Some(&' ') {
            continue;
        }
        for l in c.to_lowercase() {
            out.push(l);
            origin.push(i);
        }
    }
    (out, origin)
}

fn exact_hits(vis: &[Vis], needle: &[char], fold: bool) -> Vec<Hit> {
    let mut hits = Vec::new();
    if needle.is_empty() {
        return hits;
    }
    let eq = |a: char, b: char| if fold { a.to_lowercase().eq(b.to_lowercase()) } else { a == b };
    for (pi, v) in vis.iter().enumerate() {
        if v.chars.len() < needle.len() {
            continue;
        }
        let mut i = 0;
        while i + needle.len() <= v.chars.len() {
            if v.chars.get(i..i + needle.len()).is_some_and(|w| w.iter().zip(needle).all(|(a, b)| eq(*a, *b))) {
                hits.push(Hit { para: pi, start: i, end: i + needle.len(), kind: if fold { "case" } else { "exact" }, score: 1.0 });
                i += needle.len();
            } else {
                i += 1;
            }
        }
    }
    hits
}

fn normalized_hits(vis: &[Vis], needle: &[char]) -> Vec<Hit> {
    let (n, _) = normalise(needle);
    let n: Vec<char> = {
        let s: String = n.iter().collect();
        s.trim().chars().collect()
    };
    let mut hits = Vec::new();
    if n.is_empty() {
        return hits;
    }
    for (pi, v) in vis.iter().enumerate() {
        let (h, origin) = normalise(&v.chars);
        let mut i = 0;
        while i + n.len() <= h.len() {
            if h.get(i..i + n.len()).is_some_and(|w| w == n.as_slice()) {
                let start = origin.get(i).copied().unwrap_or(0);
                let end = origin.get(i + n.len() - 1).map_or(start, |e| e + 1);
                hits.push(Hit { para: pi, start, end, kind: "normalized", score: 1.0 });
                i += n.len();
            } else {
                i += 1;
            }
        }
    }
    hits
}

/// Edit distance between two char slices (bounded by the callers' lengths).
fn distance(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        if let Some(c0) = cur.first_mut() {
            *c0 = i + 1;
        }
        for (j, cb) in b.iter().enumerate() {
            let sub = prev.get(j).copied().unwrap_or(0) + usize::from(ca != cb);
            let del = prev.get(j + 1).copied().unwrap_or(0) + 1;
            let ins = cur.get(j).copied().unwrap_or(0) + 1;
            if let Some(c) = cur.get_mut(j + 1) {
                *c = sub.min(del).min(ins);
            }
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev.get(b.len()).copied().unwrap_or(usize::MAX)
}

/// The best fuzzy matches of `needle` (windows starting and ending at word boundaries, of about
/// its length), best first.
fn fuzzy_hits(vis: &[Vis], needle: &[char], min_score: f64, limit: usize) -> Vec<Hit> {
    // AGREED LIMIT (owner, 2026-11-28): a fuzzy anchor compared on its first 400 characters, over at most 400,000 windows — why: item 26 rule 7, "Analysis thresholds - agreed as long as it is visible" — necessary because the search costs the length times the document (each match's score is in the answer).
    const MAX_NEEDLE: usize = 400;
    const MAX_WINDOWS: usize = 400_000;
    let (n, _) = normalise(needle.get(..needle.len().min(MAX_NEEDLE)).unwrap_or(&[]));
    if n.len() < 3 {
        return Vec::new();
    }
    let (lo, hi) = ((n.len() as f64 * 0.7).floor() as usize, (n.len() as f64 * 1.3).ceil() as usize + 1);
    let mut best: Vec<Hit> = Vec::new();
    let mut windows = 0usize;
    for (pi, v) in vis.iter().enumerate() {
        let (h, origin) = normalise(&v.chars);
        // Windows start at a word's first letter and end after a word's last one.
        let word = |i: usize| h.get(i).is_some_and(|c| c.is_alphanumeric());
        let starts: Vec<usize> = (0..h.len()).filter(|&i| word(i) && (i == 0 || !word(i - 1))).collect();
        for &st in &starts {
            for end in (st + lo.max(1))..=(st + hi).min(h.len()) {
                if !word(end - 1) || word(end) {
                    continue;
                }
                windows += 1;
                if windows > MAX_WINDOWS {
                    break;
                }
                let w = h.get(st..end).unwrap_or(&[]);
                let d = distance(w, &n);
                let score = 1.0 - d as f64 / n.len().max(w.len()) as f64;
                if score >= min_score {
                    let start = origin.get(st).copied().unwrap_or(0);
                    let e = origin.get(end - 1).map_or(start, |x| x + 1);
                    best.push(Hit { para: pi, start, end: e, kind: "fuzzy", score });
                }
            }
        }
    }
    best.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.para.cmp(&b.para)).then(a.start.cmp(&b.start)));
    // Overlapping windows of the same place: keep the best.
    let mut out: Vec<Hit> = Vec::new();
    for h in best {
        if !out.iter().any(|o| o.para == h.para && o.start < h.end && h.start < o.end) {
            out.push(h);
        }
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// Every match of `anchor`, in document order, of the best kind found (exact, then ignoring case
/// unless `match_case`, then normalized, then fuzzy when `fuzzy`).
fn locate(vis: &[Vis], anchor: &str, match_case: bool, fuzzy: bool, min_score: f64) -> Vec<Hit> {
    let needle: Vec<char> = anchor.chars().collect();
    let hits = exact_hits(vis, &needle, false);
    if !hits.is_empty() {
        return hits;
    }
    if !match_case {
        let hits = exact_hits(vis, &needle, true);
        if !hits.is_empty() {
            return hits;
        }
    }
    // (quote, dash and space differences are a near match too: a fuzzy find takes them before scoring phrases)
    if !match_case || fuzzy {
        let hits = normalized_hits(vis, &needle);
        if !hits.is_empty() {
            return hits;
        }
    }
    if fuzzy {
        let mut hits = fuzzy_hits(vis, &needle, min_score, 1);
        hits.truncate(1);
        return hits;
    }
    Vec::new()
}

/// Closest phrases for a failed anchor (fuzzy, low threshold), for the error.
fn closest(vis: &[Vis], anchor: &str) -> Vec<Value> {
    let needle: Vec<char> = anchor.chars().collect();
    fuzzy_hits(vis, &needle, 0.4, 5).iter().map(|h| h.json(vis)).collect()
}

/// WHIQ (item 64): `select.text` with `fuzzy: true` or `matchCase: false` — the text found as review_edit found its anchors
/// (exactly, then ignoring case, then ignoring quote, dash and space differences, then with `fuzzy` the closest phrase scoring at
/// least `minScore`), in the main text read as it reads (tracked deletions left out), is selected; the answer says how it matched
/// (`match`: kind exact | case | normalized | fuzzy, score, found). Not found: refused with the closest phrases.
pub(crate) fn select_near(s: &mut Session, needle: &str, occurrence: usize, match_case: bool, fuzzy: bool, min_score: f64) -> CmdResult {
    let vis = visible(s);
    let hits = locate(&vis, needle, match_case, fuzzy, min_score);
    let Some(h) = hits.get(occurrence.saturating_sub(1)) else {
        let near: Vec<String> =
            closest(&vis, needle).iter().map(|c| format!("\u{201C}{}\u{201D} ({})", c["found"].as_str().unwrap_or(""), c["score"])).collect();
        let found = if hits.is_empty() { String::new() } else { format!(" (found {} times, occurrence {occurrence} asked)", hits.len()) };
        let tail = if near.is_empty() { String::new() } else { format!("; closest: {}", near.join(", ")) };
        return Err(CmdError::Failed(format!("`{needle}` not found{found}{tail} — nothing was selected")));
    };
    let (a, b) = h.range(&vis).ok_or_else(|| CmdError::Failed(format!("`{needle}`: the match could not be placed")))?;
    let m = h.json(&vis);
    s.sel = Selection { anchor: a, focus: b };
    let mut r = super::sel_result(s)?;
    r["match"] = m;
    Ok(r)
}

/// A position as the commands take it (`caret.set`'s `pos`): its story too (WHIQ item 70: it always said "body").
fn loc(p: &Pos) -> Value {
    super::pos_json(p)
}

/// Where a change is, in words: the main text, a header, a footer, footnote n, endnote n, a comment or a text box.
fn story_label(s: &Session, story: StoryRef) -> String {
    use wordcraft_doc::PartKind;
    let StoryRef::Part(id) = story else { return "main text".into() };
    let Some(part) = s.doc.parts.get(&id) else { return "main text".into() };
    let nth = |k: PartKind| s.doc.parts.iter().filter(|(_, p)| p.kind == k).filter(|(i, _)| **i <= id).count();
    match part.kind {
        PartKind::Header => "header".into(),
        PartKind::Footer => "footer".into(),
        PartKind::Footnote => format!("footnote {}", nth(PartKind::Footnote)),
        PartKind::Endnote => format!("endnote {}", nth(PartKind::Endnote)),
        PartKind::Comment => "comment".into(),
        PartKind::TextBox => "text box".into(),
    }
}

/// One tracked change as the report gives it.
struct Entry {
    id: String,
    kind: &'static str,
    author: String,
    date: String,
    text: String,
    a: Pos,
    b: Pos,
    /// A style definition's change: the style (its id), resolved on its own.
    style: Option<String>,
    /// WHIQ (item 66): a table's, row's or cell's own change, resolved on its own.
    part: Option<super::review::Part>,
}

/// Every tracked change in every story (WHIQ item 70: the main text only before), with ids made of what the change is (kind, author, date,
/// text, the n-th such change): stable while other changes are accepted or rejected.
fn entries(s: &Session) -> Vec<Entry> {
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut out = Vec::new();
    for c in super::review::changes(s) {
        let rev = c.rev.and_then(|r| s.doc.revisions.get(r as usize));
        let author = rev.map(|r| r.author.clone()).unwrap_or_default();
        let date = rev.map(|r| r.date.clone()).unwrap_or_default();
        let text = range_text(s, &c.a, &c.b);
        let key = format!(
            "{}|{author}|{date}|{text}|{}|{}{}",
            c.kind,
            Value::Array(c.props.clone()),
            c.style.as_deref().unwrap_or(""),
            match &c.part {
                Some(super::review::Part::Row(..)) => "|row",
                Some(super::review::Part::TableFormat(_)) => "|table",
                Some(super::review::Part::RowFormat(..)) => "|rowformat",
                Some(super::review::Part::CellFormat(..)) => "|cell",
                None => "",
            }
        );
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in key.bytes() {
            h ^= u64::from(byte);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        let base = format!("chg-{:08x}", h as u32);
        let n = seen.entry(base.clone()).or_insert(0);
        *n += 1;
        let id = if *n == 1 { base } else { format!("{base}-{n}") };
        out.push(Entry { id, kind: c.kind, author, date, text, a: c.a, b: c.b, style: c.style, part: c.part });
    }
    out
}

/// The text between `a` and `b`, as `copy_range(a, b).plain_text()` gives it (objects as their
/// plain text), without building a document for a range inside one paragraph: a report of
/// thousands of changes reads each change's text this way.
fn range_text(s: &Session, a: &Pos, b: &Pos) -> String {
    if a.path != b.path || a.story != b.story {
        return s.doc.copy_range(a, b).plain_text();
    }
    let Some(p) = s.doc.para(a.story, &a.path) else { return String::new() };
    let (from, to) = (a.off.min(b.off), a.off.max(b.off));
    let mut out = String::new();
    let mut k = 0usize;
    for (i, c) in p.text.char_indices() {
        let inside = i >= from && i < to;
        if c == OBJ {
            if inside && let Some(o) = p.objects.get(k) {
                out.push_str(o.plain_text());
            }
            k += 1;
        } else if inside {
            out.push(c);
        }
        if i >= to {
            break;
        }
    }
    out
}

/// The paragraph's index in its story.
fn paragraph_index(s: &Session, story: StoryRef, path: &Path) -> Option<usize> {
    s.doc.para_paths(story).iter().position(|p| p == path)
}

/// Up to 40 characters around a change, for people and agents to see where it is.
fn context(s: &Session, a: &Pos, b: &Pos) -> String {
    let Some(p) = s.doc.para(a.story, &a.path) else { return String::new() };
    let text = &p.text;
    let start = (0..=a.off.min(text.len())).rev().filter(|i| text.is_char_boundary(*i)).nth(40).unwrap_or(0);
    let end_off = if b.path == a.path { b.off } else { text.len() };
    let end = (end_off.min(text.len())..=text.len()).filter(|i| text.is_char_boundary(*i)).nth(40).unwrap_or(text.len());
    text.get(start..end).unwrap_or("").chars().filter(|c| *c != OBJ).collect()
}

fn kind_matches(want: &str, kind: &str) -> bool {
    let w = want.to_ascii_lowercase().replace(['_', '-'], "");
    let k = kind.to_ascii_lowercase();
    w == k
        || (w == "insertion" && k == "insert")
        || (w == "deletion" && k == "delete")
        || (w == "move" && k.starts_with("move"))
        || (w == "formatting" && k == "format")
}

fn report(s: &mut Session, v: &Value) -> CmdResult {
    let author = p::str(v, "author");
    let kind = p::str(v, "kind");
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut authors: BTreeSet<String> = BTreeSet::new();
    let mut list = Vec::new();
    for e in entries(s) {
        authors.insert(e.author.clone());
        if author.is_some_and(|a| !a.eq_ignore_ascii_case(&e.author)) || kind.is_some_and(|k| !kind_matches(k, e.kind)) {
            continue;
        }
        *counts.entry(e.kind).or_default() += 1;
        let mut item = json!({
            "id": e.id, "kind": e.kind, "author": e.author, "date": e.date, "text": e.text,
            "in": story_label(s, e.a.story), "paragraph": paragraph_index(s, e.a.story, &e.a.path), "location": {"start": loc(&e.a), "end": loc(&e.b)},
            "context": context(s, &e.a, &e.b),
        });
        // WHIQ (item 66): a row inserted or deleted as a whole (its text is the row's, cell by cell)
        if matches!(e.part, Some(super::review::Part::Row(..))) {
            item["row"] = json!(true);
        }
        // A style definition's change: which style (it has no text or place of its own)
        if let Some(st) = e.style.as_deref().and_then(|id| s.doc.styles.styles.iter().find(|x| x.id == id)) {
            item["style"] = json!(if st.name.is_empty() { &st.id } else { &st.name });
        }
        list.push(item);
    }
    let comments: Vec<Value> = super::review::comment_list(s)
        .into_iter()
        .filter_map(|(id, at)| {
            let c = s.doc.comments.get(&id)?;
            let body = s.doc.parts.get(&c.part).map(|p| p.blocks.iter().filter_map(|b| b.as_para()).map(|p| p.plain_text()).collect::<Vec<_>>().join("\n")).unwrap_or_default();
            Some(json!({"id": id, "author": c.author, "date": c.date, "text": body, "resolved": c.resolved, "parent": c.parent, "paragraph": at.as_ref().and_then(|a| paragraph_index(s, a.story, &a.path)), "location": at.as_ref().map(loc)}))
        })
        .collect();
    Ok(json!({"changes": list, "comments": comments, "authors": authors, "counts": counts}))
}

fn resolve(s: &mut Session, v: &Value) -> CmdResult {
    let accept = p::bool(v, "accept").ok_or_else(|| CmdError::Params("`accept` is required: true accepts, false rejects".into()))?;
    let ids: Vec<String> = v
        .get("ids")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.trim().to_ascii_lowercase())).collect())
        .unwrap_or_default();
    let author = p::str(v, "author").map(str::trim).filter(|a| !a.is_empty());
    let kind = p::str(v, "kind");
    let all = p::bool(v, "all").unwrap_or(false);
    if ids.is_empty() && author.is_none() && kind.is_none() && !all {
        return Err(CmdError::Params("say which changes: `ids` (from review.changeReport), `author`, `kind`, or `all: true`".into()));
    }
    let wanted = |e: &Entry| {
        (ids.is_empty() || ids.contains(&e.id.to_ascii_lowercase()))
            && author.is_none_or(|a| a.eq_ignore_ascii_case(&e.author))
            && kind.is_none_or(|k| kind_matches(k, e.kind))
    };
    let mut done: Vec<String> = Vec::new();
    let mut tried: BTreeSet<String> = BTreeSet::new();
    // The change resolved last and how many changes there were then: an id counts as tried only when resolving it changed
    // nothing (WHIQ item 70: ids are made of what a change is, so after others go a different but identical change can take an
    // id already resolved, and was then left as "tried")
    let mut last: Option<(String, usize)> = None;
    // One change at a time, from the end of the document back, the list read again after each
    // (resolving one end of a move resolves the other).
    for _ in 0..100_000 {
        let list = entries(s);
        if let Some((id, before)) = last.take() {
            if list.len() >= before {
                tried.insert(id.clone());
                done.retain(|d| *d != id);
            }
        }
        let Some(e) = list.iter().rev().find(|e| wanted(e) && !tried.contains(&e.id)) else { break };
        // Ids asked for by name are each resolved once (an identical change renumbered to that id after is not the one asked for)
        if ids.is_empty() {
            last = Some((e.id.clone(), list.len()));
        } else {
            tried.insert(e.id.clone());
        }
        if let Some(id) = &e.style {
            if let Some(st) = s.doc.styles.styles.iter_mut().find(|x| &x.id == id) {
                super::fmt_revisions::resolve_style(st, accept);
            }
        } else if let Some(part) = &e.part {
            super::review::resolve_part(s, e.a.story, part, accept)?;
        } else if matches!(e.kind, "insert" | "delete")
            && e.a == e.b
            && s.doc.para(e.a.story, &e.a.path).is_some_and(|p| e.a.off == p.len() && (p.mark.ins.is_some() || p.mark.del.is_some()))
        {
            // WHIQ (item 70): a paragraph mark's own change, resolved itself (the caret at the paragraph's end took the tracked text
            // before it instead, so the mark stayed tracked while reported resolved)
            let len = e.a.off;
            super::review::resolve_para(s, e.a.story, &e.a.path.clone(), len, len, true, false, accept)?;
        } else {
            s.sel = Selection { anchor: e.a.clone(), focus: e.b.clone() };
            super::review::resolve_sel_with(s, accept, false)?;
        }
        done.push(e.id.clone());
    }
    // The last change resolved: whether it went
    if let Some((id, before)) = last.take()
        && entries(s).len() >= before
    {
        done.retain(|d| *d != id);
    }
    let mut seen = BTreeSet::new();
    done.retain(|d| seen.insert(d.clone()));
    let not_found: Vec<&String> = ids.iter().filter(|i| !done.iter().any(|d| d.eq_ignore_ascii_case(i))).collect();
    let remaining = entries(s).len();
    s.clamp_selection();
    Ok(json!({"accepted": accept, "resolved": done, "notFound": not_found, "remaining": remaining}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wordcraft_doc::Document;

    fn session(text: &str) -> Session {
        let mut s = Session::new(Document::from_text(text));
        s.author = "Reviewer".into();
        s
    }

    #[test]
    fn a_locked_content_control_still_refuses_a_replace_all() {
        // WHIQ: the controls hint skips the checks only for a body that has no controls (item 64: through Replace All, as in
        // Word; review.edit, which this checked first, was removed).
        let mut s = session("Fee: TEN dollars. Also TEN here.");
        s.run("select.text", &json!({"text": "TEN", "occurrence": 1})).unwrap();
        s.run("developer.plainText", &json!({"tag": "fee"})).unwrap();
        s.run("developer.properties", &json!({"control": "fee", "lockEdit": true})).unwrap();
        let before = s.doc.clone();
        assert!(s.run("edit.replaceAll", &json!({"text": "TEN", "with": "TWELVE"})).is_err());
        assert!(s.doc == before, "nothing changed");
        let mut s = session("Fee: TEN dollars. Also TEN here.");
        s.run("edit.replaceAll", &json!({"text": "TEN", "with": "TWELVE"})).unwrap();
        assert_eq!(s.doc.final_text(StoryRef::Body), "Fee: TWELVE dollars. Also TWELVE here.");
    }

    /// Item 64: a reviewer's edits as in Word — Track Changes on, the words selected, typed over, a paragraph added, a comment,
    /// a paragraph deleted — are tracked changes each of its own, reported, accepted or rejected (what review.edit did).
    #[test]
    fn a_reviewers_tracked_edits_the_word_way_are_reported_each_on_its_own() {
        let mut s = session("The quick brown fox.\nIt jumps over the lazy dog.\nThe end.");
        for (cmd, v) in [
            ("review.trackChanges", json!({"value": true})),
            ("select.text", json!({"text": "quick brown"})),
            ("text.insert", json!({"text": "slow red"})),
            ("select.text", json!({"text": "lazy dog."})),
            ("caret.end", json!({})),
            ("text.newParagraph", json!({})),
            ("text.insert", json!({"text": "A new paragraph."})),
            ("select.text", json!({"text": "The end"})),
            ("review.newComment", json!({"text": "Too short?"})),
            ("select.text", json!({"text": "It jumps"})),
            ("select.paragraph", json!({})),
            ("text.delete", json!({})),
        ] {
            s.run(cmd, &v).unwrap_or_else(|e| panic!("{cmd}: {e}"));
        }
        let rep = s.run("review.changeReport", &json!({})).unwrap();
        let changes = rep["changes"].as_array().unwrap();
        assert!(changes.len() >= 4 && changes.iter().all(|c| c["author"] == "Reviewer"), "{rep}");
        assert_eq!(rep["comments"][0]["text"], "Too short?");
        let mut accepted = Session::new(s.doc.clone());
        accepted.run("review.acceptAll", &json!({})).unwrap();
        assert_eq!(accepted.doc.plain_text(StoryRef::Body), "The slow red fox.\nA new paragraph.\nThe end.");
        s.run("review.resolve", &json!({"accept": false, "all": true})).unwrap();
        assert_eq!(s.doc.plain_text(StoryRef::Body), "The quick brown fox.\nIt jumps over the lazy dog.\nThe end.");
    }

    #[test]
    fn one_edit_can_be_accepted_apart_from_the_others() {
        let mut s = session("Alpha beta gamma.\nDelta epsilon.");
        for (cmd, v) in [
            ("review.trackChanges", json!({"value": true})),
            ("select.text", json!({"text": "beta"})),
            ("text.insert", json!({"text": "BETA"})),
            ("select.text", json!({"text": "epsilon"})),
            ("text.insert", json!({"text": "EPSILON"})),
        ] {
            s.run(cmd, &v).unwrap();
        }
        let rep = s.run("review.changeReport", &json!({})).unwrap();
        let first: Vec<Value> = rep["changes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| matches!(c["text"].as_str(), Some("BETA" | "beta")))
            .map(|c| c["id"].clone())
            .collect();
        assert_eq!(first.len(), 2, "a deletion and an insertion: {rep}");
        s.run("review.resolve", &json!({"accept": true, "ids": first})).unwrap();
        let rep = s.run("review.changeReport", &json!({})).unwrap();
        assert_eq!(rep["changes"].as_array().unwrap().len(), 2, "the second edit's changes are still there: {rep}");
        s.run("review.resolve", &json!({"accept": false, "author": "reviewer"})).unwrap();
        assert_eq!(s.doc.plain_text(StoryRef::Body), "Alpha BETA gamma.\nDelta epsilon.");
    }

    #[test]
    fn a_change_at_the_start_and_a_style_change_are_resolved_each_on_its_own() {
        // WHIQ item 30: accepting the first paragraph's change by its id accepted every style
        // definition's change too (they sit at the start of the document). Item 64: with Track
        // Changes on, as a reviewer works in Word, rejecting the style's change is not recorded
        // again as a new one.
        let mut s = session("Alpha beta.\nGamma.");
        for (cmd, v) in
            [("review.trackChanges", json!({"value": true})), ("select.text", json!({"text": "Alpha"})), ("text.insert", json!({"text": "ALPHA"}))]
        {
            s.run(cmd, &v).unwrap();
        }
        s.doc.revisions.push(wordcraft_doc::Revision { kind: wordcraft_doc::RevisionKind::Format, author: "Styler".into(), ..Default::default() });
        let rev = (s.doc.revisions.len() - 1) as u32;
        let st = s.doc.styles.styles.iter_mut().find(|x| x.id == "Heading1").unwrap();
        let mut old = st.clone();
        old.para.align = Some(wordcraft_doc::props::Align::Center);
        st.fmt_change = wordcraft_doc::props::PropChange::boxed(rev, old);
        let rep = s.run("review.changeReport", &json!({})).unwrap();
        let list = rep["changes"].as_array().unwrap();
        let style = list.iter().find(|c| c["author"] == "Styler").unwrap();
        let name = s.doc.styles.styles.iter().find(|x| x.id == "Heading1").map(|x| x.name.clone()).unwrap();
        assert_eq!(style["style"], json!(name), "the style is named: {style}");
        let text: Vec<String> = list.iter().filter(|c| c["author"] != "Styler").map(|c| c["id"].as_str().unwrap().to_string()).collect();
        s.run("review.resolve", &json!({"accept": true, "ids": text})).unwrap();
        assert!(s.doc.styles.styles.iter().any(|x| x.fmt_change.is_some()), "the style's change is still there");
        let rep = s.run("review.changeReport", &json!({})).unwrap();
        assert_eq!(rep["changes"].as_array().unwrap().len(), 1, "{rep}");
        s.run("review.resolve", &json!({"accept": false, "ids": [style["id"].clone()]})).unwrap();
        let st = s.doc.styles.styles.iter().find(|x| x.id == "Heading1").unwrap();
        assert!(st.fmt_change.is_none() && st.para.align == Some(wordcraft_doc::props::Align::Center), "rejected: back as it was");
        assert_eq!(s.doc.plain_text(StoryRef::Body), "ALPHA beta.\nGamma.");
    }

    /// Item 64 (review.edit's delete_section_break, the Word way): a section break goes when the paragraphs either side of it are
    /// joined — Backspace at the start of the next section, as in Word; with Track Changes on the join is a tracked deletion of the
    /// paragraph mark, and accepting it removes the break.
    #[test]
    fn joining_across_a_section_break_deletes_the_break_tracked_or_not() {
        let breaks = |s: &Session| s.doc.body.iter().filter(|b| b.as_para().is_some_and(|p| p.section.is_some())).count();
        for tracked in [false, true] {
            let mut s = session("Intro.\nAppendix\nMore.");
            for (cmd, v) in [("select.text", json!({"text": "Appendix"})), ("caret.home", json!({})), ("layout.break", json!({"kind": "nextPage"}))] {
                s.run(cmd, &v).unwrap();
            }
            assert_eq!(breaks(&s), 1, "a break was put in");
            s.run("review.trackChanges", &json!({"value": tracked})).unwrap();
            for (cmd, v) in [("select.text", json!({"text": "Appendix"})), ("caret.home", json!({})), ("text.backspace", json!({}))] {
                s.run(cmd, &v).unwrap();
            }
            if tracked {
                s.run("review.acceptAll", &json!({})).unwrap();
            }
            assert_eq!(breaks(&s), 0, "tracked: {tracked}: the break is gone");
            assert!(s.doc.plain_text(StoryRef::Body).contains("Appendix"), "the text after it stays");
        }
    }

    /// Item 64: select.text's near match (review.find's, moved): case, typography, small differences; not there: refused with the
    /// closest phrases, nothing selected.
    #[test]
    fn select_text_matches_ignoring_case_typography_and_small_differences() {
        let mut s = session("He said \u{201C}wait\u{201D} \u{2014} then left the building quietly.");
        let f = s.run("select.text", &json!({"text": "HE SAID", "matchCase": false})).unwrap();
        assert_eq!(f["match"]["kind"], "case", "{f}");
        let f = s.run("select.text", &json!({"text": "said \"wait\" - then", "fuzzy": true})).unwrap();
        assert_eq!(f["match"]["kind"], "normalized", "{f}");
        let f = s.run("select.text", &json!({"text": "left the bilding quitely", "fuzzy": true})).unwrap();
        assert_eq!((f["match"]["kind"].as_str(), f["match"]["found"].as_str()), (Some("fuzzy"), Some("left the building quietly")), "{f}");
        s.run("text.insert", &json!({"text": "went home"})).unwrap();
        assert!(s.doc.plain_text(StoryRef::Body).ends_with("then went home."), "the near match is typed over");
        let e = s.run("select.text", &json!({"text": "zebra crossing", "fuzzy": true})).unwrap_err().to_string();
        assert!(e.contains("not found") && e.contains("nothing was selected"), "{e}");
        // the exact form stays as it was: case-sensitive, no near match
        assert!(s.run("select.text", &json!({"text": "HE SAID"})).is_err());
    }

    #[test]
    fn hostile_selects_are_errors_not_panics() {
        let mut s = session("Text.");
        for v in [
            json!({}),
            json!({"text": ""}),
            json!({"text": "Text", "fuzzy": true, "minScore": 7}),
            json!({"text": "Text", "fuzzy": true, "occurrence": 99}),
            json!({"text": "zzz", "fuzzy": true}),
        ] {
            assert!(s.run("select.text", &v).is_err(), "{v}");
        }
        assert!(s.run("review.resolve", &json!({"accept": true})).is_err());
        assert_eq!(s.doc.plain_text(StoryRef::Body), "Text.");
    }
}
