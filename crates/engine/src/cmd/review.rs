//! Review tab: comments, track changes, word count, spelling (via the proofing hook).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use wordcraft_doc::para::InlineObject;
use wordcraft_doc::{Comment, Paragraph, PartKind, Pos, StoryRef, para_block};

use super::{fmt_revisions, now_iso, pos_json, sel_result};
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("review.newComment", "New Comment", "Review › Comments", new_comment).key(super::mac_or("Mod+Alt+A / Mod+Alt+M", "Mod+Alt+M")).params(r#"{"text": string}"#),
        CommandSpec::new("review.reply", "Reply", "Review › Comments", reply).params(r#"{"id": n, "text": string}"#),
        CommandSpec::new("review.editComment", "Edit Comment", "Review › Comments", edit_comment).params(r#"{"id": n, "text": string}"#),
        CommandSpec::new("review.deleteComment", "Delete", "Review › Comments", delete_comment).params(r#"{"id"?: n, "all"?: bool}"#),
        CommandSpec::new("review.resolveComment", "Resolve", "Review › Comments", |s, v| {
            let id = p::u64(v, "id").map(|x| x as u32).or_else(|| comment_at_caret(s)).ok_or_else(|| CmdError::Params("`id` required".into()))?;
            let c = s.doc.comments.get_mut(&id).ok_or_else(|| CmdError::Params("no such comment".into()))?;
            c.resolved = p::bool(v, "value").unwrap_or(!c.resolved);
            sel_result(s)
        })
            .params(r#"{"id"?: n (default: the comment at the caret), "value"?: bool (default: switch)}"#),
        CommandSpec::new("review.nextComment", "Next", "Review › Comments", |s, _| nav_comment(s, 1)).pure(),
        CommandSpec::new("review.previousComment", "Previous", "Review › Comments", |s, _| nav_comment(s, -1)).pure(),
        CommandSpec::new("review.comments", "Show Comments", "Review › Comments", list_comments).pure(),
        CommandSpec::new("review.trackChanges", "Track Changes", "Review › Tracking", |s, v| {
            s.doc.settings.track_changes = p::bool(v, "value").unwrap_or(!s.doc.settings.track_changes);
            Ok(json!({"value": s.doc.settings.track_changes}))
        })
        .params(r#"{"value"?: bool (omit to toggle)}"#)
        .key("Mod+Shift+E"),
        CommandSpec::new("review.acceptAll", "Accept All Changes", "Review › Changes", |s, _| resolve_all(s, true)),
        CommandSpec::new("review.rejectAll", "Reject All Changes", "Review › Changes", |s, _| resolve_all(s, false)),
        CommandSpec::new("review.accept", "Accept", "Review › Changes", |s, _| resolve_sel(s, true)),
        CommandSpec::new("review.reject", "Reject", "Review › Changes", |s, _| resolve_sel(s, false)),
        CommandSpec::new("review.nextChange", "Next Change", "Review › Changes", |s, _| nav_change(s, 1)).pure(),
        CommandSpec::new("review.previousChange", "Previous Change", "Review › Changes", |s, _| nav_change(s, -1)).pure(),
        CommandSpec::new("review.markup", "Display for Review", "Review › Tracking", |s, v| {
            s.view.show_markup = p::str(v, "value").map(|m| m != "noMarkup" && m != "original").unwrap_or(!s.view.show_markup);
            // Without markup, deletions leave the layout.
            s.relayout();
            Ok(json!({"showMarkup": s.view.show_markup}))
        })
            .params(r#"{"value"?: "simple|all|noMarkup|original" (no value: switch the markup shown)}"#)
        .pure(),
        CommandSpec::new("review.trackingOptions", "Track Changes Options", "Review › Tracking", tracking_options)
            .params(
                r#"{"comments"?: bool, "ink"?: bool, "insertionsDeletions"?: bool, "formatting"?: bool, "balloons"?: "revisions|inline|commentsAndFormatting", "commentDisplay"?: "margin|selected", "insertMark"?: "underline|doubleUnderline|bold|italic|strikethrough|colorOnly|none", "insertColor"?: "byAuthor" | "RRGGBB", "deleteMark"?: "strikethrough|doubleStrikethrough|hidden|caret|hash|underline|colorOnly", "deleteColor"?: "byAuthor" | "RRGGBB", "changedLines"?: "outside|left|right|none", "changedLinesColor"?: "auto" | "RRGGBB", "trackFormatting"?: bool} → the options (omit all to read them)"#,
            )
            .pure(),
        CommandSpec::new("review.wordCount", "Word Count", "Review › Proofing", word_count)
            .params(r#"{"includeTextBoxes"?: bool}"#)
            // ⌘⇧G is Find Previous on macOS.
            .key(super::non_mac("Mod+Shift+G"))
            .pure(),
        CommandSpec::new("review.changes", "Reviewing Pane", "Review › Tracking", list_changes).pure(),
        CommandSpec::new("review.spelling", "Spelling & Grammar", "Review › Proofing", next_issue)
            .key(super::mac_or("F7 / Alt+F7 / Mod+Alt+L", "F7 / Alt+F7"))
            .pure(),
        CommandSpec::new("review.issues", "Proofing Issues", "Review › Proofing", all_issues).pure(),
        CommandSpec::new("review.suggestions", "Spelling Suggestions", "Review › Proofing", suggestions).params(r#"{"pos"?: Pos}"#).pure(),
        CommandSpec::new("review.addToDictionary", "Add to Dictionary", "Review › Proofing", |s, v| {
            let w = match p::str(v, "word") {
                Some(w) => w.to_string(),
                None => issue_at(s, &s.sel.focus.clone())
                    .map(|(a, b, _)| s.doc.para_at(&a).and_then(|p| p.text.get(a.off..b.off).map(str::to_string)).unwrap_or_default())
                    .unwrap_or_default(),
            };
            if w.is_empty() {
                return Err(CmdError::Params("no word".into()));
            }
            // The same rule as loading the dictionary file, so a word added is never dropped later.
            if wordcraft_proof::custom_word(&w).is_none() {
                let max = wordcraft_proof::MAX_CUSTOM_WORD_CHARS;
                return Err(CmdError::Params(format!("{w:?} isn't a single word of at most {max} characters")));
            }
            wordcraft_proof::add_word(w.trim());
            s.persist_user_dictionary(&[]);
            s.relayout();
            Ok(json!({"added": w}))
        })
        .params(r#"{"word"?: string}"#)
        .pure(),
        CommandSpec::new("review.ignoreAll", "Ignore All", "Review › Proofing", |s, v| {
            let w = match p::str(v, "word") {
                Some(w) => w.to_string(),
                None => issue_at(s, &s.sel.focus.clone())
                    .map(|(a, b, _)| s.doc.para_at(&a).and_then(|p| p.text.get(a.off..b.off).map(str::to_string)).unwrap_or_default())
                    .unwrap_or_default(),
            };
            // For this session only, as in Word: not added to (or saved with) the dictionary.
            if !w.trim().is_empty() {
                wordcraft_proof::ignore_word(w.trim());
            }
            s.relayout();
            Ok(json!({"ignored": w}))
        })
            .params(r#"{"word"?: string (default: the flagged word at the caret)}"#)
        .pure(),
        CommandSpec::new("review.applySuggestion", "Change", "Review › Proofing", |s, v| {
            let text = p::req_str(v, "text")?.to_string();
            let at = s.sel.focus.clone();
            if let Some((a, b, _)) = issue_at(s, &at) {
                s.sel = Selection { anchor: a, focus: b };
            }
            super::type_text(s, &text)?;
            sel_result(s)
        })
        .params(r#"{"text": string}"#),
        CommandSpec::new("review.proofing", "Check Spelling as You Type", "File › Options › Proofing", |s, v| {
            s.view.proofing = p::bool(v, "value").unwrap_or(!s.view.proofing);
            Ok(json!({"value": s.view.proofing}))
        })
            .params(r#"{"value"?: bool}"#)
        .pure(),
        CommandSpec::new("review.thesaurus", "Thesaurus", "Review › Proofing", thesaurus)
            .params(r#"{"word"?: string (default: the word at the caret)}"#).key("Shift+F7").pure(),
    ]
}

fn new_comment(s: &mut Session, v: &Value) -> CmdResult {
    let text = p::str(v, "text").unwrap_or("").to_string();
    let (a, b) = s.sel.ordered();
    let (a, b) = if a == b {
        // Comment on the word at the caret.
        match s.doc.para_at(&a) {
            Some(para) if !para.is_empty() => {
                let (x, y) = para.word_at(a.off);
                let y = para.text.get(x..y).map(|w| x + w.trim_end().len()).unwrap_or(y);
                (Pos { off: x, ..a.clone() }, Pos { off: y, ..a })
            }
            _ => (a.clone(), a),
        }
    } else {
        (a, b)
    };
    let part = s.doc.try_add_part(PartKind::Comment, vec![para_block(Paragraph::with_text(&text, Default::default()))])?;
    let id = comment_id(s)?;
    let initials = s.user_initials();
    s.doc
        .comments
        .insert(id, Comment { author: s.author.clone(), initials, date: now_iso(), parent: None, resolved: false, part, ..Default::default() });
    let props = Default::default();
    s.doc.insert_object(&b, InlineObject::CommentEnd { id }, &props)?;
    s.doc.insert_object(&a, InlineObject::CommentStart { id }, &props)?;
    s.view.comments_pane = true;
    Ok(json!({"id": id, "story": part}))
}

fn reply(s: &mut Session, v: &Value) -> CmdResult {
    let parent = p::u64(v, "id").map(|x| x as u32).ok_or_else(|| CmdError::Params("`id` required".into()))?;
    if !s.doc.comments.contains_key(&parent) {
        return Err(CmdError::Params("no such comment".into()));
    }
    let text = p::req_str(v, "text")?;
    let part = s.doc.try_add_part(PartKind::Comment, vec![para_block(Paragraph::with_text(text, Default::default()))])?;
    let id = comment_id(s)?;
    let initials = s.user_initials();
    s.doc.comments.insert(
        id,
        Comment { author: s.author.clone(), initials, date: now_iso(), parent: Some(parent), resolved: false, part, ..Default::default() },
    );
    Ok(json!({"id": id}))
}

/// An id no comment has: one past the largest, or the lowest free one once a file used `u32::MAX`.
fn comment_id(s: &Session) -> Result<u32, CmdError> {
    let ids = &s.doc.comments;
    wordcraft_doc::free_id(ids.keys().next_back().copied(), ids.keys().copied(), 0).ok_or_else(|| CmdError::Failed("no free comment id".into()))
}

/// Replace a comment's (or reply's) text; each line becomes a paragraph.
fn edit_comment(s: &mut Session, v: &Value) -> CmdResult {
    let id = p::u64(v, "id").and_then(|x| u32::try_from(x).ok()).ok_or_else(|| CmdError::Params("`id` required".into()))?;
    let text = p::req_str(v, "text")?;
    let part = s.doc.comments.get(&id).map(|c| c.part).ok_or_else(|| CmdError::Params("no such comment".into()))?;
    let blocks = text.split('\n').map(|l| para_block(Paragraph::with_text(l.trim_end_matches('\r'), Default::default()))).collect();
    s.doc.set_story(StoryRef::Part(part), blocks)?;
    Ok(json!({"id": id}))
}

/// The innermost comment whose range holds the caret.
pub fn comment_range_at_caret(s: &Session) -> Option<u32> {
    let f = &s.sel.focus;
    let p = s.doc.para_at(f)?;
    let mut open: Vec<u32> = Vec::new();
    for off in p.object_offsets() {
        if off > f.off {
            break;
        }
        match p.object_at(off) {
            Some(InlineObject::CommentStart { id }) => open.push(*id),
            Some(InlineObject::CommentEnd { id }) => open.retain(|x| x != id),
            _ => {}
        }
    }
    open.last().copied()
}

/// Comment anchored around the caret, else the first one in its paragraph.
fn comment_at_caret(s: &Session) -> Option<u32> {
    let f = &s.sel.focus;
    let p = s.doc.para_at(f)?;
    comment_range_at_caret(s).or_else(|| {
        p.object_offsets().into_iter().find_map(|o| match p.object_at(o) {
            Some(InlineObject::CommentStart { id }) | Some(InlineObject::CommentEnd { id }) => Some(*id),
            _ => None,
        })
    })
}

/// Removes the comments' anchors from every story: the body, headers, footers, notes and text
/// boxes (#1345).
fn remove_anchors(s: &mut Session, ids: &BTreeSet<u32>) -> Result<(), CmdError> {
    let stories: Vec<StoryRef> = std::iter::once(StoryRef::Body).chain(s.doc.parts.keys().map(|k| StoryRef::Part(*k))).collect();
    for story in stories {
        for path in s.doc.para_paths(story) {
            let offs: Vec<usize> = s
                .doc
                .para(story, &path)
                .map(|p| {
                    p.object_offsets()
                        .into_iter()
                        .filter(|o| matches!(p.object_at(*o), Some(InlineObject::CommentStart { id }) | Some(InlineObject::CommentEnd { id }) if ids.contains(id)))
                        .collect()
                })
                .unwrap_or_default();
            if offs.is_empty() {
                continue;
            }
            let para = s.doc.para_mut(story, &path)?;
            for o in offs.into_iter().rev() {
                para.delete(o, o + wordcraft_doc::para::OBJ.len_utf8())?;
            }
        }
    }
    Ok(())
}

/// The comment and every reply below it, replies to replies included (#1345). A parent cycle
/// from a hostile file ends the walk instead of looping.
fn thread_of(s: &Session, id: u32) -> Vec<u32> {
    let mut children: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (k, c) in &s.doc.comments {
        if let Some(parent) = c.parent {
            children.entry(parent).or_default().push(*k);
        }
    }
    let mut seen = BTreeSet::from([id]);
    let mut ids = vec![id];
    let mut i = 0;
    while let Some(&at) = ids.get(i) {
        for k in children.get(&at).into_iter().flatten() {
            if seen.insert(*k) {
                ids.push(*k);
            }
        }
        i += 1;
    }
    ids
}

fn delete_comment(s: &mut Session, v: &Value) -> CmdResult {
    let ids: Vec<u32> = if p::bool(v, "all").unwrap_or(false) {
        s.doc.comments.keys().copied().collect()
    } else {
        let id = p::u64(v, "id").map(|x| x as u32).or_else(|| comment_at_caret(s)).ok_or_else(|| CmdError::Params("no comment here".into()))?;
        thread_of(s, id)
    };
    remove_anchors(s, &ids.iter().copied().collect())?;
    for id in &ids {
        if let Some(c) = s.doc.comments.remove(id) {
            s.doc.parts.remove(&c.part);
        }
    }
    s.clamp_selection();
    Ok(json!({"deleted": ids}))
}

/// Comments in document order with their anchors.
pub fn comment_list(s: &Session) -> Vec<(u32, Option<Pos>)> {
    let mut found: Vec<(u32, Option<Pos>)> = Vec::new();
    // WHIQ (item 70): a comment anchored in a header, a note or a text box is found there too (only the main text was looked in)
    let stories =
        std::iter::once(StoryRef::Body).chain(s.doc.parts.iter().filter(|(_, p)| p.kind != PartKind::Comment).map(|(id, _)| StoryRef::Part(*id)));
    for story in stories {
        for path in s.doc.para_paths(story) {
            let Some(p) = s.doc.para(story, &path) else { continue };
            for o in p.object_offsets() {
                if let Some(InlineObject::CommentStart { id }) = p.object_at(o) {
                    found.push((*id, Some(Pos { story, path: path.clone(), off: o })));
                }
            }
        }
    }
    for id in s.doc.comments.keys() {
        if !found.iter().any(|(x, _)| x == id) {
            found.push((*id, None));
        }
    }
    found
}

fn list_comments(s: &mut Session, _: &Value) -> CmdResult {
    let list = comment_list(s);
    Ok(Value::Array(
        list.iter()
            .filter_map(|(id, pos)| {
                let c = s.doc.comments.get(id)?;
                Some(json!({
                    "id": id, "author": c.author, "date": c.date, "resolved": c.resolved, "parent": c.parent,
                    "text": s.doc.plain_text(StoryRef::Part(c.part)),
                    "anchor": pos.as_ref().map(pos_json),
                }))
            })
            .collect(),
    ))
}

fn nav_comment(s: &mut Session, dir: i32) -> CmdResult {
    let list: Vec<Pos> = comment_list(s).into_iter().filter_map(|(_, p)| p).collect();
    let caret = s.sel.focus.clone();
    let t = if dir > 0 { list.iter().find(|p| **p > caret).or(list.first()) } else { list.iter().rev().find(|p| **p < caret).or(list.last()) };
    if let Some(p) = t {
        s.sel = Selection::caret(p.clone());
    }
    sel_result(s)
}

/// Accept or reject a revision range in one paragraph; `mark` includes its paragraph mark (and
/// the section break on it), `props` the paragraph's own formatting change.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_para(
    s: &mut Session,
    story: StoryRef,
    path: &wordcraft_doc::Path,
    from: usize,
    to: usize,
    mark: bool,
    props: bool,
    accept: bool,
) -> Result<(), CmdError> {
    let para = s.doc.para_mut(story, path)?;
    if props && (para.props.fmt_change.is_some() || para.props.num_change.is_some()) {
        fmt_revisions::resolve_para(&mut para.props, accept);
        para.touch();
    }
    let ranges: Vec<(usize, usize, bool, bool, bool)> = para
        .run_ranges()
        .filter(|(r, _)| r.end > from && r.start < to)
        .map(|(r, c)| (r.start.max(from), r.end.min(to), c.ins.is_some(), c.del.is_some(), c.fmt_change.is_some()))
        .collect();
    for (a, b, ins, del, fmt) in ranges.into_iter().rev() {
        if (del && accept) || (ins && !accept) {
            para.delete(a, b)?;
        } else if ins || del || fmt {
            para.format(a, b, &|c| {
                c.ins = None;
                c.del = None;
                c.moved_from = None;
                fmt_revisions::resolve_char(c, accept);
            })?;
        }
    }
    if !mark {
        return Ok(());
    }
    if para.mark.fmt_change.is_some() || para.section.as_ref().is_some_and(|x| x.fmt_change.is_some()) {
        fmt_revisions::resolve_char(&mut para.mark, accept);
        if let Some(sec) = para.section.as_deref_mut() {
            fmt_revisions::resolve_section(sec, accept);
        }
        para.touch();
    }
    let (ins, del) = (para.mark.ins, para.mark.del);
    if ins.is_none() && del.is_none() {
        return Ok(());
    }
    // An inserted paragraph mark that is rejected, or a deleted one that is accepted, goes away:
    // the next paragraph joins this one (the split is undone). A paragraph left empty goes away
    // whole, so the next one keeps its own style and numbering, as in Word. The mark at the end
    // of a story or cell can't go, so it just stops being a revision.
    if ((del.is_some() && accept) || (ins.is_some() && !accept))
        && (super::remove_empty_para(s, story, path)? || super::join_next_para(s, story, path)?)
    {
        return Ok(());
    }
    let para = s.doc.para_mut(story, path)?;
    para.mark.ins = None;
    para.mark.del = None;
    para.touch();
    Ok(())
}

/// Accept or reject the changes of the table cell `path` is in: the table's, its row's and the
/// cell's own. Returns whether there were any.
fn resolve_cell(s: &mut Session, story: StoryRef, path: &wordcraft_doc::Path, accept: bool) -> Result<bool, CmdError> {
    let Some((tp, r, c)) = path.cell() else { return Ok(false) };
    let has = s.doc.table(story, &tp).is_some_and(|t| {
        let row = t.rows.get(r);
        t.props.fmt_change.is_some()
            || row.is_some_and(|x| x.props.fmt_change.is_some())
            || row.and_then(|x| x.cells.get(c)).is_some_and(|x| x.props.fmt_change.is_some())
    });
    if !has {
        return Ok(false);
    }
    let t = s.doc.table_mut(story, &tp)?;
    fmt_revisions::resolve_table(t, accept);
    if let Some(row) = t.rows.get_mut(r) {
        fmt_revisions::resolve_row(row, accept);
        if let Some(cell) = row.cells.get_mut(c) {
            fmt_revisions::resolve_cell(cell, accept);
        }
    }
    Ok(true)
}

/// WHIQ (item 66): whether a row with this insertion / deletion goes when its change is accepted (`accept`) or rejected: an
/// accepted deletion and a rejected insertion take the row away, with its content (Word's Accept / Reject on a tracked row).
fn row_goes(ins: Option<u32>, del: Option<u32>, accept: bool) -> bool {
    (del.is_some() && accept) || (ins.is_some() && !accept)
}

/// WHIQ (item 66): the paragraphs of `blocks` (at `prefix`) in document order, nested tables' included — the document's own
/// walk, for one table, row or cell instead of the whole story.
fn paras_in(blocks: &wordcraft_doc::Blocks, prefix: &mut Vec<u32>, out: &mut Vec<wordcraft_doc::Path>, depth: usize) {
    if depth > fmt_revisions::MAX_DEPTH {
        return;
    }
    for (i, b) in blocks.iter().enumerate() {
        prefix.push(i as u32);
        match &**b {
            wordcraft_doc::Block::Para(_) => out.push(wordcraft_doc::Path(prefix.clone())),
            wordcraft_doc::Block::Table(t) => {
                for (r, row) in t.rows.iter().enumerate() {
                    for (c, cell) in row.cells.iter().enumerate() {
                        prefix.extend([r as u32, c as u32]);
                        paras_in(&cell.blocks, prefix, out, depth + 1);
                        prefix.truncate(prefix.len() - 2);
                    }
                }
            }
        }
        prefix.pop();
    }
}

/// WHIQ (item 66): the first (`first`) or last paragraph of `blocks` at `prefix`, inside a nested table when one comes first (last).
fn edge_in(blocks: &wordcraft_doc::Blocks, prefix: &[u32], first: bool, depth: usize) -> Option<wordcraft_doc::Path> {
    if depth > fmt_revisions::MAX_DEPTH {
        return None;
    }
    let order: Box<dyn Iterator<Item = usize>> = if first { Box::new(0..blocks.len()) } else { Box::new((0..blocks.len()).rev()) };
    for i in order {
        let at: Vec<u32> = prefix.iter().copied().chain([i as u32]).collect();
        match &*blocks[i] {
            wordcraft_doc::Block::Para(_) => return Some(wordcraft_doc::Path(at)),
            wordcraft_doc::Block::Table(t) => {
                if let Some(p) = edge_of(t, &at, None, None, first, depth + 1) {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn edge_of(t: &wordcraft_doc::Table, tp: &[u32], row: Option<usize>, cell: Option<usize>, first: bool, depth: usize) -> Option<wordcraft_doc::Path> {
    let n = t.rows.len();
    let rows: Box<dyn Iterator<Item = usize>> = match row {
        Some(r) => Box::new(std::iter::once(r)),
        None if first => Box::new(0..n),
        None => Box::new((0..n).rev()),
    };
    for r in rows {
        let Some(x) = t.rows.get(r) else { continue };
        let m = x.cells.len();
        let cells: Box<dyn Iterator<Item = usize>> = match cell {
            Some(c) => Box::new(std::iter::once(c)),
            None if first => Box::new(0..m),
            None => Box::new((0..m).rev()),
        };
        for c in cells {
            let Some(y) = x.cells.get(c) else { continue };
            let prefix: Vec<u32> = tp.iter().copied().chain([r as u32, c as u32]).collect();
            if let Some(p) = edge_in(&y.blocks, &prefix, first, depth + 1) {
                return Some(p);
            }
        }
    }
    None
}

/// WHIQ (item 66): the first (`first`) or last paragraph of the table at `tp`, of its row `r` (`Some(r)`), or of one cell.
pub(crate) fn edge_para(
    t: &wordcraft_doc::Table,
    tp: &wordcraft_doc::Path,
    row: Option<usize>,
    cell: Option<usize>,
    first: bool,
) -> Option<wordcraft_doc::Path> {
    edge_of(t, &tp.0, row, cell, first, tp.0.len() / 3)
}

/// WHIQ (item 66): the paragraphs of the table at `tp`, of its row `r` only (`Some(r)`), or of one cell (`Some(r)`, `Some(c)`).
pub(crate) fn table_paras(t: &wordcraft_doc::Table, tp: &wordcraft_doc::Path, row: Option<usize>, cell: Option<usize>) -> Vec<wordcraft_doc::Path> {
    let mut out = Vec::new();
    let depth = tp.0.len() / 3;
    for (r, x) in t.rows.iter().enumerate().filter(|(r, _)| row.is_none_or(|w| w == *r)) {
        for (c, y) in x.cells.iter().enumerate().filter(|(c, _)| cell.is_none_or(|w| w == *c)) {
            let mut prefix: Vec<u32> = tp.0.iter().copied().chain([r as u32, c as u32]).collect();
            paras_in(&y.blocks, &mut prefix, &mut out, depth + 1);
        }
    }
    out
}

/// WHIQ (item 66): the row around `path` (the table's path and the row) whose own insertion or deletion is `rev`: text that
/// revision marks inside it was inserted or deleted with the row, and is the row's change, not one of its own.
pub(crate) fn row_of(
    doc: &wordcraft_doc::Document,
    story: StoryRef,
    path: &wordcraft_doc::Path,
    rev: Option<u32>,
) -> Option<(wordcraft_doc::Path, usize)> {
    let rev = rev?;
    let mut p = path.clone();
    // The outermost such row (a nested table's rows marked with it are part of its change too)
    let mut found = None;
    while let Some((tp, r, _)) = p.cell() {
        if doc.table(story, &tp).and_then(|t| t.rows.get(r)).is_some_and(|x| x.props.ins == Some(rev) || x.props.del == Some(rev)) {
            found = Some((tp.clone(), r));
        }
        p = tp;
    }
    found
}

/// WHIQ (item 66): a table's, row's or cell's own change accepted or rejected on its own (`review.resolve` by id).
pub(crate) fn resolve_part(s: &mut Session, story: StoryRef, part: &Part, accept: bool) -> Result<bool, CmdError> {
    let tp = match part {
        Part::Row(tp, r, mark) => return resolve_row(s, story, tp, *r, accept, Some(*mark)),
        Part::TableFormat(tp) | Part::RowFormat(tp, _) | Part::CellFormat(tp, _, _) => tp,
    };
    let t = s.doc.table_mut(story, tp)?;
    match part {
        Part::TableFormat(_) => fmt_revisions::resolve_table(t, accept),
        Part::RowFormat(_, r) => {
            if let Some(row) = t.rows.get_mut(*r) {
                fmt_revisions::resolve_row(row, accept);
            }
        }
        Part::CellFormat(_, r, c) => {
            if let Some(cell) = t.rows.get_mut(*r).and_then(|x| x.cells.get_mut(*c)) {
                fmt_revisions::resolve_cell(cell, accept);
            }
        }
        Part::Row(..) => {}
    }
    touch_table(s, story, tp);
    Ok(true)
}

/// Every paragraph of the table at `tp` laid out again (its rows or their properties changed).
fn touch_table(s: &mut Session, story: StoryRef, tp: &wordcraft_doc::Path) {
    let paths = s.doc.table(story, tp).map(|t| table_paras(t, tp, None, None)).unwrap_or_default();
    for p in paths {
        if let Ok(para) = s.doc.para_mut(story, &p) {
            para.touch();
        }
    }
}

/// WHIQ (item 66): every row's own insertion or deletion in `blocks` accepted or rejected (Accept All / Reject All); a table left
/// with no row goes, and a story left with no block keeps one empty paragraph.
fn resolve_rows_in(blocks: &mut wordcraft_doc::Blocks, accept: bool, depth: usize) {
    if depth > fmt_revisions::MAX_DEPTH {
        return;
    }
    let has = |b: &wordcraft_doc::Block| matches!(b, wordcraft_doc::Block::Table(_));
    for b in blocks.iter_mut().filter(|b| has(b)) {
        let wordcraft_doc::Block::Table(t) = std::sync::Arc::make_mut(b) else { continue };
        t.rows.retain(|r| !row_goes(r.props.ins, r.props.del, accept));
        for r in &mut t.rows {
            (r.props.ins, r.props.del) = (None, None);
            for c in &mut r.cells {
                resolve_rows_in(&mut c.blocks, accept, depth + 1);
            }
        }
    }
    blocks.retain(|b| !matches!(&**b, wordcraft_doc::Block::Table(t) if t.rows.is_empty()));
    if blocks.is_empty() {
        blocks.push(wordcraft_doc::para_block(Paragraph::new()));
    }
}

/// WHIQ (item 66): accept or reject the own insertion or deletion of row `r` of the table at `tp` — both (`only: None`: Accept
/// / Reject at the caret, over a selection, All) or one of the two (`Some`: that change by its id, author or kind) — returning
/// whether it had one. The row goes (an accepted deletion, a rejected insertion) or the change stops being one, with the text
/// that change marks in the row; a table left with no row goes.
pub(crate) fn resolve_row(
    s: &mut Session,
    story: StoryRef,
    tp: &wordcraft_doc::Path,
    r: usize,
    accept: bool,
    only: Option<RowMark>,
) -> Result<bool, CmdError> {
    let Some((ins, del)) = s.doc.table(story, tp).and_then(|t| t.rows.get(r)).map(|x| (x.props.ins, x.props.del)) else { return Ok(false) };
    let ins = ins.filter(|_| only != Some(RowMark::Del));
    let del = del.filter(|_| only != Some(RowMark::Ins));
    if ins.is_none() && del.is_none() {
        return Ok(false);
    }
    let goes = row_goes(ins, del, accept);
    if !goes {
        // The text that change marks in the row stays, plain
        let own = s.doc.table(story, tp).map(|t| table_paras(t, tp, Some(r), None)).unwrap_or_default();
        let clear = |c: &mut wordcraft_doc::CharProps| {
            if ins.is_some() && c.ins == ins {
                c.ins = None;
            }
            if del.is_some() && c.del == del {
                c.del = None;
            }
        };
        for p in &own {
            let para = s.doc.para_mut(story, p)?;
            let ranges: Vec<(usize, usize)> = para
                .run_ranges()
                .filter(|(_, c)| (ins.is_some() && c.ins == ins) || (del.is_some() && c.del == del))
                .map(|(x, _)| (x.start, x.end))
                .collect();
            for (a, b) in ranges.into_iter().rev() {
                para.format(a, b, &clear)?;
            }
            clear(&mut para.mark);
            para.touch();
        }
    }
    let t = s.doc.table_mut(story, tp)?;
    if !goes && let Some(row) = t.rows.get_mut(r) {
        // Rows of tables nested in it that the same change marks stay too
        for c in &mut row.cells {
            clear_nested_rows(&mut c.blocks, ins, del, 0);
        }
    }
    if goes {
        t.delete_row(r);
        if t.rows.is_empty() {
            s.doc.remove_block(story, tp)?;
            return Ok(true);
        }
    } else if let Some(row) = t.rows.get_mut(r) {
        if ins.is_some() {
            row.props.ins = None;
        }
        if del.is_some() {
            row.props.del = None;
        }
    }
    touch_table(s, story, tp);
    Ok(true)
}

/// The marks `ins` / `del` taken off the rows of the tables in `blocks` (a row's change kept: its nested rows marked with it stay).
fn clear_nested_rows(blocks: &mut wordcraft_doc::Blocks, ins: Option<u32>, del: Option<u32>, depth: usize) {
    if depth > fmt_revisions::MAX_DEPTH {
        return;
    }
    let marked = |t: &wordcraft_doc::Table| t.rows.iter().any(|r| (ins.is_some() && r.props.ins == ins) || (del.is_some() && r.props.del == del));
    let nested = |t: &wordcraft_doc::Table| t.rows.iter().any(|r| r.cells.iter().any(|c| c.blocks.iter().any(|b| b.as_table().is_some())));
    for b in blocks.iter_mut() {
        if !b.as_table().is_some_and(|t| marked(t) || nested(t)) {
            continue;
        }
        let wordcraft_doc::Block::Table(t) = std::sync::Arc::make_mut(b) else { continue };
        for r in &mut t.rows {
            if ins.is_some() && r.props.ins == ins {
                r.props.ins = None;
            }
            if del.is_some() && r.props.del == del {
                r.props.del = None;
            }
            for c in &mut r.cells {
                clear_nested_rows(&mut c.blocks, ins, del, depth + 1);
            }
        }
    }
}

/// Accept or reject the style-definition changes when the selection starts at the start of the
/// document (where they sit, as in Word). Returns whether there were any.
fn resolve_styles_sel(s: &mut Session, a: &Pos, accept: bool) -> Result<bool, CmdError> {
    if a != &s.doc.start_of(StoryRef::Body) {
        return Ok(false);
    }
    if !s.doc.styles.styles.iter().any(|st| st.fmt_change.is_some()) {
        return Ok(false);
    }
    for st in &mut s.doc.styles.styles {
        fmt_revisions::resolve_style(st, accept);
    }
    Ok(true)
}

/// A tracked change, for navigation and the Reviewing Pane: its range, kind (`insert`,
/// `delete`, `format`), revision, and for a formatting change the properties it set.
#[derive(Clone, Debug)]
pub(crate) struct Change {
    pub(crate) a: Pos,
    pub(crate) b: Pos,
    pub(crate) kind: &'static str,
    pub(crate) rev: Option<u32>,
    pub(crate) props: Vec<Value>,
    /// For a style definition's change: the style's id (WHIQ item 30: resolved on its own by id).
    pub(crate) style: Option<String>,
    /// WHIQ (item 66): a table's, row's or cell's own change, resolved on its own (not through the text where it sits).
    pub(crate) part: Option<Part>,
    /// WHIQ (item 70): what the change is on, so that resolving it by its id resolves that change alone.
    pub(crate) on: On,
}

/// WHIQ (item 70): what a change is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum On {
    /// Text: a run's insertion, deletion or formatting.
    Text,
    /// A paragraph's own formatting.
    Para,
    /// A paragraph mark: its insertion, deletion or formatting.
    Mark,
    /// The section break on a paragraph mark.
    Section,
    /// The document's last section.
    LastSection,
    /// A style definition (`style`), or a table's, row's or cell's own change (`part`).
    Other,
}

/// WHIQ (item 66): which of a row's two marks a change is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum RowMark {
    Ins,
    Del,
}

/// WHIQ (item 66): what a table's own change belongs to — the table's path, and the row and cell.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Part {
    /// The row's insertion or its deletion (a row inserted by one author and deleted by another has both, each its own change).
    Row(wordcraft_doc::Path, usize, RowMark),
    /// The table's formatting.
    TableFormat(wordcraft_doc::Path),
    /// The row's formatting.
    RowFormat(wordcraft_doc::Path, usize),
    /// The cell's formatting.
    CellFormat(wordcraft_doc::Path, usize, usize),
}

impl Change {
    fn format(a: Pos, b: Pos, rev: u32, props: Vec<Value>, on: On) -> Change {
        Change { a, b, kind: "format", rev: Some(rev), props, style: None, part: None, on }
    }
}

/// The tracked paragraph mark at the end of the paragraph at `path`, as change ranges: from the paragraph's end to the start of
/// the next paragraph (or the end itself when none follows) — its insertion and its deletion, each a change of its own (WHIQ item
/// 70: a mark inserted by one author and deleted by another was listed as the insertion alone).
fn mark_change(s: &Session, story: StoryRef, path: &wordcraft_doc::Path) -> Vec<Change> {
    let Some(p) = s.doc.para(story, path) else { return Vec::new() };
    let a = Pos { story, path: path.clone(), off: p.len() };
    let b = if super::has_next_para(s, story, path) { Pos { story, path: path.with_last(path.last().saturating_add(1)), off: 0 } } else { a.clone() };
    marks_of(&s.doc, p.mark.ins, p.mark.del)
        .map(|(kind, rev)| Change { a: a.clone(), b: b.clone(), kind, rev: Some(rev), props: Vec::new(), style: None, part: None, on: On::Mark })
        .collect()
}

/// The insertion / deletion changes of text (or a mark) with these marks, each with its kind — `insert`, `delete`, or for one end
/// of a move `moveTo` / `moveFrom` — and revision: none, one, or both (WHIQ item 70: text inserted by one author and deleted by
/// another is two changes, as in Word, where accepting the insertion leaves the deletion; it was listed as the insertion alone,
/// and resolving that resolved the deletion too).
fn marks_of(doc: &wordcraft_doc::Document, ins: Option<u32>, del: Option<u32>) -> impl Iterator<Item = (&'static str, u32)> {
    let ins = ins.map(|r| (if doc.move_name(Some(r)).is_some() { "moveTo" } else { "insert" }, r));
    let del = del.map(|r| (if doc.move_name(Some(r)).is_some() { "moveFrom" } else { "delete" }, r));
    ins.into_iter().chain(del)
}

/// The moves in the body, for balloons: where each end starts, its author, and whether it is
/// the source (`true`) or the destination.
pub fn move_changes(s: &Session) -> Vec<(Pos, String, bool)> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for c in changes(s).into_iter().filter(|c| c.a.story == StoryRef::Body) {
        let from = match c.kind {
            "moveFrom" => true,
            "moveTo" => false,
            _ => continue,
        };
        let rev = c.rev.and_then(|r| s.doc.revisions.get(r as usize));
        let name = rev.and_then(|r| r.move_name.clone()).unwrap_or_default();
        // One balloon per end (an end runs on across paragraphs).
        if seen.insert((name, from)) {
            out.push((c.a, rev.map(|r| r.author.clone()).unwrap_or_default(), from));
        }
    }
    out
}

pub(crate) fn resolve_all(s: &mut Session, accept: bool) -> CmdResult {
    // WHIQ (item 66): rows inserted or deleted first, kept or taken away (a table left with no row goes), so that a paragraph
    // mark deleted before a table that went joins the paragraph after it
    resolve_rows_in(&mut s.doc.body, accept, 0);
    for part in s.doc.parts.values_mut() {
        resolve_rows_in(&mut part.blocks, accept, 0);
    }
    let stories: Vec<StoryRef> = std::iter::once(StoryRef::Body).chain(s.doc.parts.keys().map(|k| StoryRef::Part(*k))).collect();
    for st in stories {
        for path in s.doc.para_paths(st).into_iter().rev() {
            let len = s.doc.para(st, &path).map(|p| p.len()).unwrap_or(0);
            resolve_para(s, st, &path, 0, len, true, true, accept)?;
        }
    }
    // Tables, rows, cells, sections and style definitions.
    fmt_revisions::resolve_containers(&mut s.doc.body, accept, 0);
    for part in s.doc.parts.values_mut() {
        fmt_revisions::resolve_containers(&mut part.blocks, accept, 0);
    }
    fmt_revisions::resolve_section(&mut s.doc.last_section, accept);
    for st in &mut s.doc.styles.styles {
        fmt_revisions::resolve_style(st, accept);
    }
    s.doc.revisions.clear();
    s.clamp_selection();
    sel_result(s)
}

pub(crate) fn resolve_sel(s: &mut Session, accept: bool) -> CmdResult {
    resolve_sel_with(s, accept, true)
}

/// WHIQ (item 66): the rows with an own insertion or deletion that `a..b` covers whole, or whose change marks text in `a..b`,
/// with each row's first paragraph — outer rows before the rows nested in them.
fn rows_in(s: &Session, a: &Pos, b: &Pos) -> Vec<(wordcraft_doc::Path, usize, wordcraft_doc::Path)> {
    let paths = s.doc.paths_between(a, b);
    let inside: std::collections::HashSet<&wordcraft_doc::Path> = paths.iter().collect();
    let mut found: Vec<(wordcraft_doc::Path, usize)> = Vec::new();
    let mut enclosing: Vec<(wordcraft_doc::Path, usize)> = Vec::new();
    for path in &paths {
        let Some(p) = s.doc.para(a.story, path) else { continue };
        let from = if *path == a.path { a.off } else { 0 };
        let to = if *path == b.path { b.off } else { p.len() };
        for (_, c) in p.run_ranges().filter(|(r, c)| r.end > from && r.start < to && (c.ins.is_some() || c.del.is_some())) {
            if let Some(x) = row_of(&s.doc, a.story, path, c.ins.or(c.del))
                && !found.contains(&x)
            {
                found.push(x);
            }
        }
        let mut q = path.clone();
        while let Some((tp, r, _)) = q.cell() {
            if !enclosing.iter().any(|x| x.0 == tp && x.1 == r) {
                enclosing.push((tp.clone(), r));
            }
            q = tp;
        }
    }
    let mut out: Vec<(wordcraft_doc::Path, usize, wordcraft_doc::Path)> = Vec::new();
    for (tp, r) in enclosing {
        let Some(t) = s.doc.table(a.story, &tp) else { continue };
        let marked = t.rows.get(r).is_some_and(|x| x.props.ins.is_some() || x.props.del.is_some());
        let own = table_paras(t, &tp, Some(r), None);
        let (Some(first), Some(last)) = (own.first(), own.last()) else { continue };
        // Covered whole: from its first paragraph's start to its last one's end
        let starts = inside.contains(first) && (*first != a.path || a.off == 0);
        let ends = inside.contains(last) && (*last != b.path || s.doc.para(a.story, last).is_some_and(|x| b.off >= x.len()));
        if marked && ((starts && ends) || found.iter().any(|x| x.0 == tp && x.1 == r)) {
            out.push((tp.clone(), r, first.clone()));
        }
    }
    // Outer rows first (resolved last, after the rows nested in them, which come later in the backward pass)
    out.sort_by_key(|x| x.0.0.len());
    out
}

/// [`resolve_sel`]; `editor`: Word's Accept / Reject on the selection, which also takes the style definitions' changes at the
/// start of the document, and the tables' own changes in it — a row's insertion or deletion when the selection covers the row
/// or that change's text (WHIQ item 66), a table's, row's or cell's formatting in the cells it covers. Resolving one change by
/// its id does not (WHIQ items 30 and 66): those are changes of their own, each with its own id.
pub(crate) fn resolve_sel_with(s: &mut Session, accept: bool, editor: bool) -> CmdResult {
    let (a, b) = s.sel.ordered();
    // A caret right before a tracked paragraph mark (and no tracked text around it): that mark.
    let mut caret_mark = None;
    // A caret in a paragraph whose own formatting changed (and no tracked text around it).
    let mut caret_props = None;
    let ranged = a != b;
    // WHIQ (item 66): the caret on text inserted or deleted with its row: that row's change
    if !ranged {
        let rev = s.doc.para_at(&a).and_then(|p| {
            p.run_ranges()
                .find(|(r, c)| r.start <= a.off && a.off <= r.end && (c.ins.is_some() || c.del.is_some()))
                .map(|(_, c)| c.ins.or(c.del))
                .or_else(|| (a.off == p.len()).then_some(p.mark.ins.or(p.mark.del)))
                .flatten()
        });
        if let Some((tp, r)) = row_of(&s.doc, a.story, &a.path, rev) {
            resolve_row(s, a.story, &tp, r, accept, None)?;
            s.clamp_selection();
            return sel_result(s);
        }
    }
    let (a, b) = if a == b {
        // The change at the caret: the run around it, else the paragraph mark right after it,
        // else the paragraph's formatting, else the table cell's.
        let found = s.doc.para_at(&a).and_then(|p| {
            let runs: Vec<_> = p.run_ranges().collect();
            let i = runs
                .iter()
                .position(|(r, c)| r.start <= a.off && a.off <= r.end && (c.ins.is_some() || c.del.is_some() || c.fmt_change.is_some()))?;
            let (mut start, mut end) = (runs[i].0.start, runs[i].0.end);
            let key = (runs[i].1.ins, runs[i].1.del);
            if key == (None, None) {
                return Some(start..end);
            }
            // Comment anchors split a revision's text into several runs; the revision goes on past them.
            let is_anchor = |k: usize| markers_only(p, &runs[k].0);
            let same = |k: usize| (runs[k].1.ins, runs[k].1.del) == key;
            let mut k = i;
            while k > 0 {
                if same(k - 1) {
                    k -= 1;
                } else if is_anchor(k - 1) && k > 1 && same(k - 2) {
                    k -= 2;
                } else {
                    break;
                }
                start = runs[k].0.start;
            }
            let mut k = i;
            while k + 1 < runs.len() {
                if same(k + 1) {
                    k += 1;
                } else if is_anchor(k + 1) && k + 2 < runs.len() && same(k + 2) {
                    k += 2;
                } else {
                    break;
                }
                end = runs[k].0.end;
            }
            Some(start..end)
        });
        let para_fmt = s.doc.para_at(&a).is_some_and(|p| p.props.fmt_change.is_some() || p.props.num_change.is_some());
        let mark_fmt = s.doc.para_at(&a).is_some_and(|p| a.off == p.len() && p.mark.fmt_change.is_some());
        match found {
            Some(r) => (Pos { off: r.start, ..a.clone() }, Pos { off: r.end, ..a }),
            None if mark_fmt || mark_change(s, a.story, &a.path).first().is_some_and(|m| m.a == a) => {
                caret_mark = Some(a.path.clone());
                (a.clone(), a)
            }
            None if para_fmt => {
                caret_props = Some(a.path.clone());
                (a.clone(), a)
            }
            None => {
                if editor && resolve_styles_sel(s, &a, accept)? {
                    return sel_result(s);
                }
                if resolve_cell(s, a.story, &a.path, accept)? {
                    return sel_result(s);
                }
                // WHIQ (item 66): the caret in a row inserted or deleted as a whole: that row's change
                if let Some((tp, r, _)) = a.path.cell()
                    && resolve_row(s, a.story, &tp, r, accept, None)?
                {
                    s.clamp_selection();
                    return sel_result(s);
                }
                return nav_change(s, 1);
            }
        }
    } else {
        (a, b)
    };
    // WHIQ (point 131): a selection that is exactly one listed change — where Next and Previous land — with other changes inside
    // it (another author's deletion in an insertion): Accept and Reject take that change alone and keep the ones inside, as Word's
    // Accept of a revision does (Revisions(1).Accept on Ann's insertion keeps Bob's deletion in it)
    if ranged && editor {
        let list = changes(s);
        let at = |p: &Pos| (p.path.clone(), p.off);
        let exact: Vec<&Change> = list.iter().filter(|c| c.a == a && c.b == b && c.part.is_none() && c.style.is_none()).collect();
        let inner = list.iter().any(|c| {
            c.a.story == a.story && !(c.a == a && c.b == b) && at(&c.a) >= at(&a) && at(&c.b) <= at(&b) && c.part.is_none() && c.style.is_none()
        });
        if !exact.is_empty() && inner {
            resolve_changes(s, &exact, accept)?;
            s.sel = Selection::caret(a);
            s.clamp_selection();
            return sel_result(s);
        }
    }
    // Moves with an end in the range: their other ends go with them.
    let moves = super::moves::names_in(s, &a, &b, caret_mark.as_ref());
    // WHIQ (item 66): Word's Accept / Reject on a selection takes the rows it covers whole, and the rows whose own change marks
    // text it touches; each is resolved when the backward pass reaches the row's first paragraph (its text done, the paths
    // before it still right)
    let rows = if ranged && editor { rows_in(s, &a, &b) } else { Vec::new() };
    for path in s.doc.paths_between(&a, &b).into_iter().rev() {
        let len = s.doc.para(a.story, &path).map(|p| p.len()).unwrap_or(0);
        let from = if path == a.path { a.off } else { 0 };
        let to = if path == b.path { b.off } else { len };
        // A paragraph's mark is in the selection when the selection goes on past it.
        let mark = path != b.path || caret_mark.as_ref() == Some(&path);
        let props = (ranged && (path != b.path || to > from)) || caret_props.as_ref() == Some(&path);
        resolve_para(s, a.story, &path, from, to, mark, props, accept)?;
        if ranged && editor {
            resolve_cell(s, a.story, &path, accept)?;
        }
        for (tp, r, _) in rows.iter().rev().filter(|x| x.2 == path) {
            resolve_row(s, a.story, tp, *r, accept, None)?;
        }
    }
    super::moves::resolve(s, &moves, accept)?;
    if editor {
        resolve_styles_sel(s, &a, accept)?;
    }
    s.sel = Selection::caret(a);
    s.clamp_selection();
    sel_result(s)
}

/// Whether `r` of `p` holds only the ends of comments and bookmarks: marks of a place, not text, so a change runs on across them
/// (WHIQ item 70: a bookmark inside one insertion — Word adds `_GoBack` and `_Ref` ones anywhere — listed it as several).
fn markers_only(p: &Paragraph, r: &std::ops::Range<usize>) -> bool {
    p.text.get(r.clone()).is_some_and(|t| {
        !t.is_empty()
            && t.char_indices().all(|(i, _)| {
                matches!(
                    p.object_at(r.start + i),
                    Some(
                        InlineObject::CommentStart { .. }
                            | InlineObject::CommentEnd { .. }
                            | InlineObject::BookmarkStart { .. }
                            | InlineObject::BookmarkEnd { .. }
                    )
                )
            })
    })
}

/// WHIQ (item 70): accept or reject exactly these changes (from [`changes`], read once): each on its own text, paragraph mark,
/// row or formatting, by its revision — text inserted by one author and deleted by another keeps the change not asked for, and
/// resolving an insertion leaves a formatting change on the same text. One pass from the end of each story back, a paragraph's
/// text before its mark (so a paragraph whose text and mark are deleted goes whole, as Accept All does, and the next keeps its
/// own numbering), a row when its first paragraph is reached (its content done first). A move's end takes its other end with it.
/// Returns the indices in `list` of the changes resolved.
pub(crate) fn resolve_changes(s: &mut Session, list: &[&Change], accept: bool) -> Result<Vec<usize>, CmdError> {
    let mut done = Vec::new();
    let mut moves: BTreeSet<String> = BTreeSet::new();
    // (story, path) → the changes on that paragraph; rows by their first paragraph, the deeper (nested) first
    let mut at: BTreeMap<(StoryRef, wordcraft_doc::Path), Vec<usize>> = BTreeMap::new();
    let mut rows: BTreeMap<(StoryRef, wordcraft_doc::Path), Vec<usize>> = BTreeMap::new();
    for (i, c) in list.iter().enumerate() {
        let story = c.a.story;
        if let Some(name) = c.rev.and_then(|r| s.doc.move_name(Some(r))).filter(|_| c.kind.starts_with("move")) {
            moves.insert(name.to_string());
            done.push(i);
            continue;
        }
        if let Some(id) = &c.style {
            if let Some(st) = s.doc.styles.styles.iter_mut().find(|x| &x.id == id) {
                fmt_revisions::resolve_style(st, accept);
                done.push(i);
            }
            continue;
        }
        match &c.part {
            // (listed at the row's first paragraph)
            Some(Part::Row(..)) => {
                rows.entry((story, c.a.path.clone())).or_default().push(i);
                continue;
            }
            // A table's, row's or cell's formatting: nothing moves, so now
            Some(part) => {
                if resolve_part(s, story, part, accept)? {
                    done.push(i);
                }
                continue;
            }
            None => {}
        }
        if c.on == On::LastSection {
            fmt_revisions::resolve_section(&mut s.doc.last_section, accept);
            done.push(i);
            continue;
        }
        at.entry((story, c.a.path.clone())).or_default().push(i);
    }
    for v in rows.values_mut() {
        v.sort_by_key(|i| match &list[*i].part {
            Some(Part::Row(tp, ..)) => std::cmp::Reverse(tp.0.len()),
            _ => std::cmp::Reverse(0),
        });
    }
    let stories: BTreeSet<StoryRef> = at.keys().chain(rows.keys()).map(|(st, _)| *st).collect();
    for story in stories {
        for path in s.doc.para_paths(story).into_iter().rev() {
            let key = (story, path);
            let here = at.remove(&key).unwrap_or_default();
            let path = key.1;
            // The text's changes: what each run does, read from the runs as they are before any of them changes, then done from
            // the end of the paragraph back (a deletion earlier in the pass moved the text under a later range: it resolved text
            // of a change not asked for)
            let text: Vec<usize> = here.iter().copied().filter(|i| list[*i].on == On::Text).collect();
            done.extend(resolve_text(s, story, &path, list, &text, accept)?);
            for i in here
                .iter()
                .copied()
                .filter(|i| matches!(list[*i].on, On::Para | On::Section) || (list[*i].on == On::Mark && list[*i].kind == "format"))
            {
                let c = list[i];
                let para = s.doc.para_mut(story, &path)?;
                match c.on {
                    On::Para => fmt_revisions::resolve_para(&mut para.props, accept),
                    On::Section => {
                        if let Some(sec) = para.section.as_deref_mut() {
                            fmt_revisions::resolve_section(sec, accept);
                        }
                    }
                    _ => fmt_revisions::resolve_char(&mut para.mark, accept),
                }
                para.touch();
                done.push(i);
            }
            let marks: Vec<usize> = here.iter().copied().filter(|i| list[*i].on == On::Mark && list[*i].kind != "format").collect();
            done.extend(resolve_mark(s, story, &path, list, &marks, accept)?);
            for i in rows.remove(&(story, path.clone())).unwrap_or_default() {
                if let Some(Part::Row(tp, r, mark)) = &list[i].part
                    && resolve_row(s, story, tp, *r, accept, Some(*mark))?
                {
                    done.push(i);
                }
            }
        }
    }
    super::moves::resolve(s, &moves, accept)?;
    done.sort_unstable();
    Ok(done)
}

/// [`resolve_changes`]: the text changes `chosen` (indices into `list`) of one paragraph — each run's insertion, deletion or
/// formatting change by its revision, in its range. What each run becomes is read from the runs as they are first (a run goes
/// when any chosen change takes it away: a rejected insertion, an accepted deletion), then done from the end back. Returns the
/// indices of the changes that marked some run.
fn resolve_text(
    s: &mut Session,
    story: StoryRef,
    path: &wordcraft_doc::Path,
    list: &[&Change],
    chosen: &[usize],
    accept: bool,
) -> Result<Vec<usize>, CmdError> {
    if chosen.is_empty() {
        return Ok(Vec::new());
    }
    let para = s.doc.para_mut(story, path)?;
    let runs: Vec<(std::ops::Range<usize>, wordcraft_doc::CharProps)> = para.run_ranges().map(|(r, c)| (r, c.clone())).collect();
    let mut hit = vec![false; chosen.len()];
    // Per run: goes, and the revisions whose insertion / deletion / formatting is resolved on it
    let mut plan: Vec<(std::ops::Range<usize>, bool, Option<u32>, Option<u32>, Option<u32>)> = Vec::new();
    for (r, c) in &runs {
        let (mut goes, mut ins, mut del, mut fmt) = (false, None, None, None);
        for (k, i) in chosen.iter().enumerate() {
            let ch = list[*i];
            let Some(rev) = ch.rev else { continue };
            if r.end <= ch.a.off || r.start >= ch.b.off {
                continue;
            }
            match ch.kind {
                "insert" if c.ins == Some(rev) => {
                    hit[k] = true;
                    goes |= !accept;
                    ins = Some(rev);
                }
                "delete" if c.del == Some(rev) => {
                    hit[k] = true;
                    goes |= accept;
                    del = Some(rev);
                }
                "format" if c.fmt_change.as_ref().is_some_and(|f| f.rev == rev) => {
                    hit[k] = true;
                    fmt = Some(rev);
                }
                _ => {}
            }
        }
        if goes || ins.is_some() || del.is_some() || fmt.is_some() {
            plan.push((r.clone(), goes, ins, del, fmt));
        }
    }
    for (r, goes, ins, del, fmt) in plan.into_iter().rev() {
        if goes {
            para.delete(r.start, r.end)?;
            continue;
        }
        para.format(r.start, r.end, &|x| {
            if ins.is_some() && x.ins == ins {
                x.ins = None;
            }
            if del.is_some() && x.del == del {
                x.del = None;
                x.moved_from = None;
            }
            if fmt.is_some() && x.fmt_change.as_ref().map(|f| f.rev) == fmt {
                fmt_revisions::resolve_char(x, accept);
            }
        })?;
    }
    para.touch();
    Ok(chosen.iter().zip(hit).filter(|(_, h)| *h).map(|(i, _)| *i).collect())
}

/// [`resolve_changes`]: the insertion and / or deletion of a paragraph's mark, together (`chosen`: indices into `list`). A mark
/// that goes (an accepted deletion, a rejected insertion) joins the next paragraph to this one, or takes this one away when it is
/// left empty — the next paragraph's own marks then come to this one and are not touched; the mark at the end of a story or cell
/// cannot go, so it stops being that change.
fn resolve_mark(
    s: &mut Session,
    story: StoryRef,
    path: &wordcraft_doc::Path,
    list: &[&Change],
    chosen: &[usize],
    accept: bool,
) -> Result<Vec<usize>, CmdError> {
    let Some(p) = s.doc.para(story, path) else { return Ok(Vec::new()) };
    let (mi, md) = (p.mark.ins, p.mark.del);
    let mut hit = Vec::new();
    let (mut goes, mut clear_ins, mut clear_del) = (false, false, false);
    for i in chosen {
        let c = list[*i];
        match c.kind {
            "insert" if c.rev.is_some() && mi == c.rev => {
                hit.push(*i);
                goes |= !accept;
                clear_ins = true;
            }
            "delete" if c.rev.is_some() && md == c.rev => {
                hit.push(*i);
                goes |= accept;
                clear_del = true;
            }
            _ => {}
        }
    }
    if hit.is_empty() {
        return Ok(hit);
    }
    if goes && (super::remove_empty_para(s, story, path)? || super::join_next_para(s, story, path)?) {
        return Ok(hit);
    }
    let para = s.doc.para_mut(story, path)?;
    if clear_ins {
        para.mark.ins = None;
    }
    if clear_del {
        para.mark.del = None;
    }
    para.touch();
    Ok(hit)
}

/// The stories whose changes are listed, in the order of Word's Reviewing Pane (main document and comments, headers and footers,
/// text boxes, footnotes, endnotes), each with where it is in words: the main text; the comments by their id in the comment list
/// ("comment 3"); the headers and footers by section, as Word names them ("First Page Header -Section 1-"); the text boxes; the
/// footnotes and the endnotes in the order the main text refers to them ("footnote 2" is the second; WHIQ item 70: they went by
/// part id, so the first one referred to could be "footnote 2").
pub(crate) fn review_stories(doc: &wordcraft_doc::Document) -> Vec<(StoryRef, String)> {
    use wordcraft_doc::para::NoteKind;
    let mut out: Vec<(StoryRef, String)> = vec![(StoryRef::Body, "main text".into())];
    let mut placed: BTreeSet<u32> = BTreeSet::new();
    let mut add = |out: &mut Vec<(StoryRef, String)>, id: u32, label: String| {
        if doc.parts.contains_key(&id) && placed.insert(id) {
            out.push((StoryRef::Part(id), label));
        }
    };
    let mut comments: Vec<(u32, u32)> = doc.comments.iter().map(|(cid, c)| (*cid, c.part)).collect();
    comments.sort_unstable();
    for (cid, part) in comments {
        add(&mut out, part, format!("comment {cid}"));
    }
    let (default, even) = if doc.settings.even_odd_headers { ("Odd Page ", "Even Page ") } else { ("", "Even Page ") };
    for (si, (_, sec)) in doc.sections().into_iter().enumerate() {
        for (set, what) in [(&sec.headers, "Header"), (&sec.footers, "Footer")] {
            for (id, kind) in [(set.first, "First Page "), (set.default, default), (set.even, even)] {
                if let Some(id) = id {
                    add(&mut out, id, format!("{kind}{what} -Section {}-", si + 1));
                }
            }
        }
    }
    let kind_of = |id: &u32| doc.parts.get(id).map(|p| p.kind);
    // Headers and footers no section refers to
    for id in doc.parts.keys().filter(|id| matches!(kind_of(id), Some(PartKind::Header | PartKind::Footer))).copied().collect::<Vec<_>>() {
        let what = if kind_of(&id) == Some(PartKind::Header) { "header" } else { "footer" };
        add(&mut out, id, format!("{what} no section uses"));
    }
    let mut n = 0;
    for id in doc.parts.keys().filter(|id| kind_of(id) == Some(PartKind::TextBox)).copied().collect::<Vec<_>>() {
        n += 1;
        add(&mut out, id, format!("text box {n}"));
    }
    let mut refs: [Vec<u32>; 2] = [Vec::new(), Vec::new()];
    for path in doc.para_paths(StoryRef::Body) {
        let Some(p) = doc.para(StoryRef::Body, &path) else { continue };
        for o in &p.objects {
            if let InlineObject::NoteRef { kind, id, .. } = o {
                let list = &mut refs[usize::from(*kind == NoteKind::Endnote)];
                if !list.contains(id) {
                    list.push(*id);
                }
            }
        }
    }
    for (k, (pk, word)) in [(PartKind::Footnote, "footnote"), (PartKind::Endnote, "endnote")].into_iter().enumerate() {
        let mut n = 0;
        for id in refs[k].iter().filter(|id| kind_of(id) == Some(pk)).copied().collect::<Vec<_>>() {
            n += 1;
            add(&mut out, id, format!("{word} {n}"));
        }
        for id in doc.parts.keys().filter(|id| kind_of(id) == Some(pk)).copied().collect::<Vec<_>>() {
            add(&mut out, id, format!("{word} the text does not refer to"));
        }
    }
    // Any other part: a comment's text no comment uses
    for id in doc.parts.keys().copied().collect::<Vec<_>>() {
        add(&mut out, id, "comment text no comment uses".into());
    }
    out
}

pub(crate) fn changes(s: &Session) -> Vec<Change> {
    let mut out: Vec<Change> = Vec::new();
    // Style-definition changes sit at the start of the document, as Word shows them.
    let start = s.doc.start_of(StoryRef::Body);
    for st in &s.doc.styles.styles {
        if let Some(ch) = &st.fmt_change {
            out.push(Change {
                style: Some(st.id.clone()),
                ..Change::format(start.clone(), start.clone(), ch.rev, fmt_revisions::style_diff(st), On::Other)
            });
        }
    }
    // WHIQ (item 70): every story, as Word's Reviewing Pane lists them — the main text, then headers and footers, footnotes,
    // endnotes, comments and text boxes (only the main text was listed, so a change in a footnote was neither listed nor resolved)
    for (story, _) in review_stories(&s.doc) {
        let mk = |path: &wordcraft_doc::Path, off| Pos { story, path: path.clone(), off };
        for path in s.doc.para_paths(story) {
            let Some(p) = s.doc.para(story, &path) else { continue };
            // A table's, row's and cell's changes sit at the start of its first paragraph (in a nested table when one comes first),
            // the outer table's before the nested one's
            let mut chain = Vec::new();
            let mut q = path.clone();
            while let Some((tp, r, c)) = q.cell() {
                chain.push((tp.clone(), r, c));
                q = tp;
            }
            for (tp, r, c) in chain.into_iter().rev() {
                let Some(t) = s.doc.table(story, &tp) else { continue };
                let starts = |row: Option<usize>, cell: Option<usize>| edge_para(t, &tp, row, cell, true).as_ref() == Some(&path);
                let (at_table, at_row, at_cell) = (starts(None, None), starts(Some(r), None), starts(Some(r), Some(c)));
                let row = t.rows.get(r);
                let cell = row.and_then(|x| x.cells.get(c));
                // WHIQ (item 66): the row's own insertion and deletion, each over the whole row (its first paragraph's start to its
                // last one's end)
                if at_row && let Some(x) = row {
                    for (rev, kind, mark) in [(x.props.ins, "insert", RowMark::Ins), (x.props.del, "delete", RowMark::Del)] {
                        // A nested table's row marked with its outer row is part of that row's change
                        let Some(rev) = rev.filter(|r| row_of(&s.doc, story, &tp, Some(*r)).is_none()) else { continue };
                        // (the row's last paragraph in this story: WHIQ item 70, the main text's at the same path was read)
                        let end = edge_para(t, &tp, Some(r), None, false)
                            .map(|q| mk(&q, s.doc.para(story, &q).map_or(0, Paragraph::len)))
                            .unwrap_or_else(|| mk(&path, 0));
                        out.push(Change {
                            a: mk(&path, 0),
                            b: end,
                            kind,
                            rev: Some(rev),
                            props: Vec::new(),
                            style: None,
                            part: Some(Part::Row(tp.clone(), r, mark)),
                            on: On::Other,
                        });
                    }
                }
                let found = [
                    at_table
                        .then(|| t.props.fmt_change.as_ref().map(|ch| (ch.rev, fmt_revisions::table_diff(&t.props), Part::TableFormat(tp.clone()))))
                        .flatten(),
                    at_row
                        .then(|| {
                            row.and_then(|x| {
                                x.props.fmt_change.as_ref().map(|ch| (ch.rev, fmt_revisions::row_diff(&x.props), Part::RowFormat(tp.clone(), r)))
                            })
                        })
                        .flatten(),
                    at_cell
                        .then(|| {
                            cell.and_then(|x| {
                                x.props.fmt_change.as_ref().map(|ch| (ch.rev, fmt_revisions::cell_diff(&x.props), Part::CellFormat(tp.clone(), r, c)))
                            })
                        })
                        .flatten(),
                ];
                for (rev, props, part) in found.into_iter().flatten() {
                    out.push(Change { part: Some(part), ..Change::format(mk(&path, 0), mk(&path, 0), rev, props, On::Other) });
                }
            }
            if let Some(ch) = &p.props.fmt_change {
                out.push(Change::format(mk(&path, 0), mk(&path, p.len()), ch.rev, fmt_revisions::para_diff(&p.props), On::Para));
            } else if let Some(nc) = &p.props.num_change {
                // A change of the list numbering alone (`w:numberingChange`; WHIQ item 70: it was never listed, and resolving by id
                // or by "all" left it while Accept All took it)
                let was = if nc.original.is_empty() { "changed".to_string() } else { format!("was {}", nc.original) };
                out.push(Change::format(mk(&path, 0), mk(&path, p.len()), nc.rev, vec![json!({"prop": "numbering", "value": was})], On::Para));
            }
            // The change each of the paragraph's insertions, deletions and formatting changes runs on in (WHIQ item 70: one
            // revision over runs of different formatting was listed as one change per run): its index in `out`, by slot
            let mut open: [Option<usize>; 3] = [None; 3];
            // The comment anchors just passed over: a change goes on across them
            let mut skipped: Option<(usize, usize)> = None;
            for (r, c) in p.run_ranges() {
                // A comment's or a bookmark's ends sit inside a change and do not end it
                if c.ins.is_none() && c.del.is_none() && c.fmt_change.is_none() && markers_only(p, &r) {
                    skipped = Some(match skipped {
                        Some((g0, g1)) if g1 == r.start => (g0, r.end),
                        _ => (r.start, r.end),
                    });
                    continue;
                }
                let gap = skipped.take();
                let joins = |end: usize| end == r.start || gap.is_some_and(|(g0, g1)| end == g0 && g1 == r.start);
                let marks = marks_of(&s.doc, c.ins, c.del).filter(|(_, rev)| row_of(&s.doc, story, &path, Some(*rev)).is_none());
                let (mut ins_seen, mut del_seen) = (false, false);
                for (kind, rev) in marks {
                    // WHIQ (item 66): text inserted or deleted with its row is that row's change, not one of its own (filtered above)
                    let slot = if Some(rev) == c.ins { 0 } else { 1 };
                    if slot == 0 {
                        ins_seen = true;
                    } else {
                        del_seen = true;
                    }
                    if let Some(l) = open[slot].and_then(|i| out.get_mut(i)).filter(|l| l.rev == Some(rev) && l.kind == kind && joins(l.b.off)) {
                        l.b = mk(&path, r.end);
                        continue;
                    }
                    open[slot] = Some(out.len());
                    out.push(Change {
                        a: mk(&path, r.start),
                        b: mk(&path, r.end),
                        kind,
                        rev: Some(rev),
                        props: Vec::new(),
                        style: None,
                        part: None,
                        on: On::Text,
                    });
                }
                if !ins_seen {
                    open[0] = None;
                }
                if !del_seen {
                    open[1] = None;
                }
                let Some(ch) = &c.fmt_change else {
                    open[2] = None;
                    continue;
                };
                let props = fmt_revisions::char_diff(c);
                // Neighbouring runs changed the same way by the same revision are one change.
                if let Some(l) = open[2].and_then(|i| out.get_mut(i)).filter(|l| l.rev == Some(ch.rev) && joins(l.b.off) && l.props == props) {
                    l.b = mk(&path, r.end);
                } else {
                    open[2] = Some(out.len());
                    out.push(Change::format(mk(&path, r.start), mk(&path, r.end), ch.rev, props, On::Text));
                }
            }
            if let Some(ch) = &p.mark.fmt_change {
                let end = mk(&path, p.len());
                out.push(Change::format(end.clone(), end, ch.rev, fmt_revisions::char_diff(&p.mark), On::Mark));
            }
            out.extend(mark_change(s, story, &path).into_iter().filter(|m| row_of(&s.doc, story, &path, m.rev).is_none()));
            if let Some(ch) = p.section.as_ref().and_then(|x| x.fmt_change.as_ref().map(|ch| (ch.rev, x))) {
                let end = mk(&path, p.len());
                out.push(Change::format(end.clone(), end, ch.0, fmt_revisions::section_diff(ch.1), On::Section));
            }
        }
        // The last section's change at the end of the main text, before the other stories' (WHIQ item 70: listed after them, so
        // the list was not in the order Next and Previous go)
        if story == StoryRef::Body
            && let Some(ch) = &s.doc.last_section.fmt_change
        {
            let end = s.doc.end_of(StoryRef::Body);
            out.push(Change::format(end.clone(), end, ch.rev, fmt_revisions::section_diff(&s.doc.last_section), On::LastSection));
        }
    }
    out
}

/// The formatting changes in the body, for balloons: (position, author, properties set).
pub fn format_changes(s: &Session) -> Vec<(Pos, String, Vec<Value>)> {
    changes(s)
        .into_iter()
        .filter(|c| c.kind == "format" && c.a.story == StoryRef::Body)
        .map(|c| {
            let author = c.rev.and_then(|r| s.doc.revisions.get(r as usize)).map(|r| r.author.clone()).unwrap_or_default();
            (c.a, author, c.props)
        })
        .collect()
}

/// WHIQ (item 66): whether a table row anywhere in the document (body, headers, footers, notes, text boxes) is tracked as
/// inserted or deleted.
pub fn has_row_changes(doc: &wordcraft_doc::Document) -> bool {
    fn any(bl: &wordcraft_doc::Blocks, depth: usize) -> bool {
        depth <= fmt_revisions::MAX_DEPTH
            && bl.iter().any(|b| {
                b.as_table().is_some_and(|t| {
                    t.rows.iter().any(|r| r.props.ins.is_some() || r.props.del.is_some() || r.cells.iter().any(|c| any(&c.blocks, depth + 1)))
                })
            })
    }
    any(&doc.body, 0) || doc.parts.values().any(|p| any(&p.blocks, 0))
}

/// Whether the document has any tracked formatting change (cheap: stops at the first).
pub fn has_format_changes(doc: &wordcraft_doc::Document) -> bool {
    if doc.last_section.fmt_change.is_some() {
        return true;
    }
    if doc.styles.styles.iter().any(|st| st.fmt_change.is_some()) {
        return true;
    }
    doc.para_paths(StoryRef::Body).iter().any(|path| {
        doc.para(StoryRef::Body, path).is_some_and(|p| {
            p.props.fmt_change.is_some()
                || p.props.num_change.is_some()
                || p.mark.fmt_change.is_some()
                || p.runs.iter().any(|r| r.props.fmt_change.is_some())
                || p.section.as_ref().is_some_and(|x| x.fmt_change.is_some())
                || path.cell().and_then(|(tp, r, c)| doc.table(StoryRef::Body, &tp).map(|t| (t, r, c))).is_some_and(|(t, r, c)| {
                    t.props.fmt_change.is_some()
                        || t.rows.get(r).is_some_and(|x| x.props.fmt_change.is_some() || x.cells.get(c).is_some_and(|x| x.props.fmt_change.is_some()))
                })
        })
    })
}

/// A tracked deletion in the body shown in a balloon (Show revisions in balloons).
#[derive(Clone, Debug, PartialEq)]
pub struct DeletionBalloon {
    /// Where the deleted text was: the balloon's anchor.
    pub at: Pos,
    pub author: String,
    /// The deleted text, a deleted paragraph mark as ¶, shortened to [`DELETION_TEXT_CHARS`].
    pub text: String,
}

/// At most this many characters of deleted text show in a balloon (a deleted page shows its start).
// AGREED LIMIT (owner, 2026-11-28): 200 characters of deleted text in a balloon, "…" after (a deleted page shows its start; the change
// list has it whole) — why: item 26 rule 4, "Defaults - agreed" (classified in item 76) — arbitrary by agreement. (item 76: every
// deletion has its balloon; past 500 the rest were left out without a word.)
pub const DELETION_TEXT_CHARS: usize = 200;

/// The tracked deletions in the body, for balloons, in document order. Deleted text running on
/// across runs, revisions and paragraph marks by the same author is one balloon. The source of a
/// move is left out: it has its "Moved from" balloon ([`move_changes`]).
pub fn deletion_balloons(s: &Session) -> Vec<DeletionBalloon> {
    let doc = &s.doc;
    let author = |rev: u32| doc.revisions.get(rev as usize).map(|r| r.author.clone()).unwrap_or_default();
    let mk = |path: &wordcraft_doc::Path, off| Pos { story: StoryRef::Body, path: path.clone(), off };
    let mut out = Vec::new();
    for path in doc.para_paths(StoryRef::Body) {
        let Some(p) = doc.para(StoryRef::Body, &path) else { continue };
        for (r, c) in p.run_ranges() {
            // Inserted and then deleted text is a deletion (it's drawn and left out as one).
            let Some(rev) = plain_deletion(doc, c.del) else { continue };
            push_deletion(&mut out, mk(&path, r.start), mk(&path, r.end), author(rev), p.text.get(r).unwrap_or(""));
        }
        if let Some(rev) = plain_deletion(doc, p.mark.del) {
            let at = mk(&path, p.len());
            let next = path.with_last(path.last().saturating_add(1));
            let end = if super::has_next_para(s, StoryRef::Body, &path) { mk(&next, 0) } else { at.clone() };
            push_deletion(&mut out, at, end, author(rev), "¶");
        }
    }
    out.into_iter().map(|(d, _, _)| d).collect()
}

/// Add `author`'s deleted `text` (from `at` to `end`) to `out`: to the last balloon when that
/// deletion ends at `at` and is theirs, else as a new one. Each balloon carries where its deletion
/// ends and how many characters its text has.
fn push_deletion(out: &mut Vec<(DeletionBalloon, Pos, usize)>, at: Pos, end: Pos, author: String, text: &str) {
    let joins = out.last().is_some_and(|(d, e, _)| *e == at && d.author == author);
    if !joins {
        out.push((DeletionBalloon { at, author, text: String::new() }, end.clone(), 0));
    }
    let Some((d, e, chars)) = out.last_mut() else { return };
    *e = end;
    for c in text.chars() {
        if *chars > DELETION_TEXT_CHARS {
            break;
        }
        let c = match c {
            // Pictures, fields and other objects show no text of their own.
            wordcraft_doc::para::OBJ => continue,
            '\t' | wordcraft_doc::para::LINE_BREAK | wordcraft_doc::para::PAGE_BREAK | wordcraft_doc::para::COLUMN_BREAK => ' ',
            c if c.is_control() => continue,
            c => c,
        };
        *chars += 1;
        d.text.push(if *chars > DELETION_TEXT_CHARS { '…' } else { c });
    }
}

/// A deletion revision that is not the source of a move (`w:moveFrom` is a deletion revision
/// with a move name).
fn plain_deletion(doc: &wordcraft_doc::Document, del: Option<u32>) -> Option<u32> {
    del.filter(|_| doc.move_name(del).is_none())
}

/// Whether the body has any tracked deletion other than a move's source (cheap: stops at the
/// first).
pub fn has_deletions(doc: &wordcraft_doc::Document) -> bool {
    doc.para_paths(StoryRef::Body).iter().any(|path| {
        doc.para(StoryRef::Body, path)
            .is_some_and(|p| plain_deletion(doc, p.mark.del).is_some() || p.runs.iter().any(|r| plain_deletion(doc, r.props.del).is_some()))
    })
}

fn nav_change(s: &mut Session, dir: i32) -> CmdResult {
    let list = changes(s);
    // Word: "The document contains no comments or tracked changes." (WHIQ item 70: the selection stayed, without a word)
    if list.is_empty() {
        let mut r = sel_result(s)?;
        r["note"] = json!("the document has no tracked changes: the selection stays where it was");
        return Ok(r);
    }
    // Positions compared in the list's order of stories (WHIQ item 70: compared by part id, Next and Previous never reached the
    // stories the two orders disagree on)
    let order: Vec<StoryRef> = review_stories(&s.doc).into_iter().map(|(st, _)| st).collect();
    let key = |p: &Pos| (order.iter().position(|x| *x == p.story).unwrap_or(order.len()), p.path.clone(), p.off);
    let (a, b) = s.sel.ordered();
    let (k0, k1) = (key(&a), key(&b));
    // The selection is a listed change: the one after (before) it in the list with another range, so a change inside a larger
    // one (text in a paragraph whose formatting changed) and a change with no width are reached too (WHIQ item 70: Next went to
    // the first change starting after the selection, past every change inside it)
    // (changes with the same range — text inserted by one author and deleted by another — are one place to go to)
    let mut seen: BTreeSet<(&Pos, &Pos)> = BTreeSet::new();
    let places: Vec<&Change> = list.iter().filter(|c| seen.insert((&c.a, &c.b))).collect();
    let t = match places.iter().position(|c| c.a == a && c.b == b) {
        Some(i) if dir > 0 => places.get(i + 1).or(places.first()),
        Some(i) => i.checked_sub(1).and_then(|j| places.get(j)).or(places.last()),
        None if dir > 0 => places.iter().find(|c| key(&c.a) >= k1).or(places.first()),
        None => places.iter().rev().find(|c| key(&c.a) < k0).or(places.last()),
    };
    if let Some(c) = t {
        s.sel = Selection { anchor: c.a.clone(), focus: c.b.clone() };
    }
    sel_result(s)
}

fn list_changes(s: &mut Session, _: &Value) -> CmdResult {
    let list = changes(s);
    Ok(Value::Array(
        list.iter()
            .map(|c| {
                let rev = c.rev.and_then(|r| s.doc.revisions.get(r as usize));
                let mut v = json!({
                    "kind": c.kind, "start": pos_json(&c.a), "end": pos_json(&c.b),
                    "text": s.doc.copy_range(&c.a, &c.b).plain_text(),
                    "author": rev.map(|r| r.author.clone()), "date": rev.map(|r| r.date.clone()),
                });
                if c.kind == "format" {
                    v["description"] = json!(fmt_revisions::describe(&c.props));
                    v["props"] = json!(c.props);
                }
                // WHIQ (item 66): a table row's own insertion or deletion
                if matches!(c.part, Some(Part::Row(..))) {
                    v["row"] = json!(true);
                }
                // One end of a move: its name links it with the other end.
                if let Some(name) = rev.and_then(|r| r.move_name.as_deref()).filter(|_| c.kind.starts_with("move")) {
                    v["move"] = json!(name);
                    v["description"] = json!(if c.kind == "moveFrom" { "Moved from" } else { "Moved to" });
                }
                v
            })
            .collect(),
    ))
}

fn word_count(s: &mut Session, v: &Value) -> CmdResult {
    if let Some(b) = p::bool(v, "includeTextBoxes") {
        s.prefs.count_notes = b;
    }
    let stories = if s.prefs.count_notes { s.doc.counted_stories() } else { vec![StoryRef::Body] };
    // A selected picture, shape or text box isn't a text selection: count the document.
    let text = if s.sel.is_collapsed() || super::objects::object_selection(s).is_some() {
        stories.iter().map(|st| s.doc.plain_text(*st)).collect::<Vec<_>>().join("\n")
    } else {
        s.selected_text()
    };
    let words = if s.sel.is_collapsed() || super::objects::object_selection(s).is_some() {
        stories.iter().map(|st| s.doc.story_word_count(*st)).sum()
    } else {
        wordcraft_doc::count_words(&text)
    };
    let chars = text.chars().filter(|c| *c != '\n').count();
    let chars_no_spaces = text.chars().filter(|c| !c.is_whitespace()).count();
    let paragraphs = text.split('\n').filter(|l| !l.trim().is_empty()).count();
    let lines: usize = {
        let l = s.layout();
        l.pages
            .iter()
            .flat_map(|p| p.items.iter())
            .map(|it| {
                if let wordcraft_layout::Placed::Lines { l0, l1, story, .. } = it
                    && stories.contains(story)
                {
                    l1 - l0
                } else {
                    0
                }
            })
            .sum()
    };
    let pages = s.layout().pages.len();
    Ok(json!({
        "pages": pages, "words": words, "characters": chars_no_spaces, "charactersWithSpaces": chars, "paragraphs": paragraphs, "lines": lines,
        "includeTextBoxes": s.prefs.count_notes,
    }))
}

/// Issues (spelling + grammar) in one paragraph as positions, each in its run's language and
/// skipping text left unchecked — the same issues the layout underlines.
fn para_issues(s: &Session, story: StoryRef, path: &wordcraft_doc::Path) -> Vec<(Pos, Pos, wordcraft_proof::Issue)> {
    let Some(p) = s.doc.para(story, path) else { return Vec::new() };
    let runs = wordcraft_layout::para::proof_runs(&s.doc, p, None);
    wordcraft_layout::para::paragraph_issues(p, &runs, &s.prefs.spelling(), true)
        .into_iter()
        .map(|i| (Pos { story, path: path.clone(), off: i.start }, Pos { story, path: path.clone(), off: i.end }, i))
        .collect()
}

/// The issue under a position.
fn issue_at(s: &Session, at: &Pos) -> Option<(Pos, Pos, wordcraft_proof::Issue)> {
    para_issues(s, at.story, &at.path).into_iter().find(|(a, b, _)| a.off <= at.off && at.off <= b.off)
}

fn issue_json(s: &Session, a: &Pos, b: &Pos, i: &wordcraft_proof::Issue) -> Value {
    let word = s.doc.para_at(a).and_then(|p| p.text.get(a.off..b.off)).unwrap_or("").to_string();
    // AGREED LIMIT (owner, 2026-12-15): the 6 best spelling suggestions, ranked — why: item 84 F2, "a ranked suggestion keeps its default
    // and says the rest" (classified in item 76) — arbitrary by agreement.
    let sugg = if i.kind == wordcraft_proof::IssueKind::Spelling { wordcraft_proof::suggest_in(&word, 6, i.lang) } else { i.suggestions.clone() };
    json!({
        "start": pos_json(a), "end": pos_json(b), "text": word,
        "kind": if i.kind == wordcraft_proof::IssueKind::Spelling { "spelling" } else { "grammar" },
        "message": i.message, "suggestions": sugg, "lang": i.lang.code(),
    })
}

/// F7: select the next issue after the caret and return it with suggestions.
fn next_issue(s: &mut Session, _: &Value) -> CmdResult {
    let caret = s.sel.ordered().1;
    let story = caret.story;
    let paths = s.doc.para_paths(story);
    let start = paths.iter().position(|p| *p == caret.path).unwrap_or(0);
    for k in 0..paths.len() {
        let Some(path) = paths.get((start + k) % paths.len().max(1)) else { break };
        for (a, b, i) in para_issues(s, story, path) {
            if k == 0 && a.off < caret.off && start + k < paths.len() && paths.len() > 1 {
                continue;
            }
            let r = issue_json(s, &a, &b, &i);
            s.sel = Selection { anchor: a, focus: b };
            return Ok(r);
        }
    }
    s.status = "The spelling and grammar check is complete.".into();
    Ok(json!({"done": true}))
}

fn all_issues(s: &mut Session, _: &Value) -> CmdResult {
    let mut out = Vec::new();
    for path in s.doc.para_paths(StoryRef::Body) {
        for (a, b, i) in para_issues(s, StoryRef::Body, &path) {
            // WHIQ (item 76): every issue of the document (it stopped at 500 without a word); the answer's size is the platform's rule
            out.push(issue_json(s, &a, &b, &i));
        }
    }
    Ok(Value::Array(out))
}

fn suggestions(s: &mut Session, v: &Value) -> CmdResult {
    let at = v.get("pos").and_then(super::parse_pos).unwrap_or_else(|| s.sel.focus.clone());
    match issue_at(s, &at) {
        Some((a, b, i)) => Ok(issue_json(s, &a, &b, &i)),
        None => Ok(Value::Null),
    }
}

/// A tiny built-in thesaurus of common words (our own list).
fn thesaurus(s: &mut Session, v: &Value) -> CmdResult {
    const T: &[(&str, &[&str])] = &[
        ("good", &["fine", "excellent", "decent", "solid", "worthy"]),
        ("bad", &["poor", "inferior", "faulty", "unpleasant"]),
        ("big", &["large", "huge", "sizable", "vast", "major"]),
        ("small", &["little", "tiny", "compact", "minor", "modest"]),
        ("fast", &["quick", "rapid", "swift", "speedy"]),
        ("slow", &["unhurried", "gradual", "leisurely", "sluggish"]),
        ("happy", &["glad", "cheerful", "content", "joyful", "pleased"]),
        ("sad", &["unhappy", "sorrowful", "downcast", "gloomy"]),
        ("important", &["significant", "key", "vital", "essential", "major"]),
        ("show", &["display", "reveal", "present", "demonstrate"]),
        ("make", &["create", "build", "produce", "craft", "form"]),
        ("use", &["employ", "apply", "utilize", "operate"]),
        ("help", &["assist", "aid", "support", "serve"]),
        ("start", &["begin", "launch", "open", "initiate"]),
        ("end", &["finish", "close", "conclude", "stop"]),
        ("say", &["state", "tell", "remark", "mention"]),
        ("think", &["believe", "consider", "reckon", "suppose"]),
        ("new", &["fresh", "novel", "recent", "modern"]),
        ("old", &["aged", "former", "ancient", "vintage"]),
        ("beautiful", &["lovely", "attractive", "gorgeous", "stunning"]),
        ("easy", &["simple", "effortless", "straightforward"]),
        ("hard", &["difficult", "tough", "demanding", "firm"]),
        ("work", &["labor", "effort", "job", "task", "operate"]),
        ("idea", &["concept", "notion", "thought", "plan"]),
        ("change", &["alter", "modify", "adjust", "shift"]),
        ("great", &["excellent", "superb", "terrific", "considerable"]),
        ("very", &["extremely", "highly", "truly", "really"]),
        ("shared", &["common", "joint", "communal", "mutual"]),
        ("community", &["group", "society", "collective", "circle"]),
    ];
    let word = match p::str(v, "word") {
        Some(w) => w.to_lowercase(),
        None => {
            let f = s.sel.focus.clone();
            let p = s.doc.para_at(&f).ok_or_else(|| CmdError::Failed("no word".into()))?;
            let (a, b) = p.word_at(f.off);
            p.text.get(a..b).unwrap_or("").trim().to_lowercase()
        }
    };
    let syn = T.iter().find(|(w, _)| *w == word).map(|(_, l)| l.to_vec()).unwrap_or_default();
    Ok(json!({"word": word, "synonyms": syn}))
}

/// Track Changes Options: change the fields given, return them all. A per-user preference.
fn tracking_options(s: &mut Session, v: &Value) -> CmdResult {
    use wordcraft_doc::Rgb;
    use wordcraft_layout::display::{BalloonMode, ChangeBar, CommentDisplay, DeleteMark, InsertMark};
    let mut m = s.prefs.markup.clone();
    let color = |k: &str, auto: &str, cur: Option<Rgb>| -> Result<Option<Rgb>, CmdError> {
        match p::str(v, k) {
            None => Ok(cur),
            Some(c) if c == auto => Ok(None),
            Some(c) => Rgb::parse(c).map(Some).ok_or_else(|| CmdError::Params(format!("`{k}`: \"{auto}\" or RRGGBB"))),
        }
    };
    let pick = |k: &str| p::str(v, k);
    for (k, f) in [
        ("comments", &mut m.comments),
        ("ink", &mut m.ink),
        ("insertionsDeletions", &mut m.insertions_deletions),
        ("formatting", &mut m.formatting),
        ("trackFormatting", &mut m.track_formatting),
    ] {
        if let Some(b) = p::bool(v, k) {
            *f = b;
        }
    }
    if let Some(x) = pick("balloons") {
        m.balloons = BalloonMode::parse(x).ok_or_else(|| CmdError::Params("`balloons`: revisions|inline|commentsAndFormatting".into()))?;
    }
    if let Some(x) = pick("commentDisplay") {
        m.comment_display = CommentDisplay::parse(x).ok_or_else(|| CmdError::Params("`commentDisplay`: margin|selected".into()))?;
    }
    if let Some(x) = pick("insertMark") {
        m.insert_mark = InsertMark::parse(x).ok_or_else(|| CmdError::Params("unknown `insertMark`".into()))?;
    }
    if let Some(x) = pick("deleteMark") {
        m.delete_mark = DeleteMark::parse(x).ok_or_else(|| CmdError::Params("unknown `deleteMark`".into()))?;
    }
    if let Some(x) = pick("changedLines") {
        m.changed_lines = ChangeBar::parse(x).ok_or_else(|| CmdError::Params("unknown `changedLines`".into()))?;
    }
    m.insert_color = color("insertColor", "byAuthor", m.insert_color)?;
    m.delete_color = color("deleteColor", "byAuthor", m.delete_color)?;
    m.changed_lines_color = color("changedLinesColor", "auto", m.changed_lines_color)?;
    if m != s.prefs.markup {
        s.prefs.markup = m;
        // Hidden deletions leave the layout.
        s.relayout();
    }
    Ok(tracking_json(&s.prefs.markup))
}

/// The Track Changes Options as `review.trackingOptions` takes them.
pub fn tracking_json(m: &wordcraft_layout::display::MarkupOptions) -> Value {
    let hex = |c: Option<wordcraft_doc::Rgb>, auto: &str| c.map(|c| c.hex()).unwrap_or_else(|| auto.to_string());
    json!({
        "comments": m.comments,
        "ink": m.ink,
        "insertionsDeletions": m.insertions_deletions,
        "formatting": m.formatting,
        "balloons": m.balloons.name(),
        "commentDisplay": m.comment_display.name(),
        "insertMark": m.insert_mark.name(),
        "insertColor": hex(m.insert_color, "byAuthor"),
        "deleteMark": m.delete_mark.name(),
        "deleteColor": hex(m.delete_color, "byAuthor"),
        "changedLines": m.changed_lines.name(),
        "changedLinesColor": hex(m.changed_lines_color, "auto"),
        "trackFormatting": m.track_formatting,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wordcraft_doc::Document;
    use wordcraft_layout::display::{DisplayOptions, Draw, page_display};

    use crate::Session;

    /// What the first page draws with the session's Track Changes Options.
    fn draws(s: &mut Session) -> (Vec<Draw>, f32) {
        let l = s.layout();
        let page = &l.pages[0];
        let opts = DisplayOptions { revisions: s.prefs.markup.clone(), ..Default::default() };
        (page_display(&s.doc, page, &opts), page.body.x)
    }

    fn glyph_colors(d: &[Draw]) -> Vec<(wordcraft_doc::Rgb, bool)> {
        d.iter().filter_map(|x| if let Draw::Glyphs { color, synth_bold, .. } = x { Some((*color, *synth_bold)) } else { None }).collect()
    }

    fn lines(d: &[Draw]) -> Vec<(f32, f32, f32, f32)> {
        d.iter().filter_map(|x| if let Draw::Line { x0, y0, x1, y1, .. } = x { Some((*x0, *y0, *x1, *y1)) } else { None }).collect()
    }

    /// #328: Track Changes Options change how an insertion and a deletion are drawn, the bar
    /// beside changed lines, and whether deletions take room.
    #[test]
    fn tracking_options_change_how_revisions_are_drawn() {
        let mut s = Session::new(Document::new());
        // No proofing squiggles among the lines.
        s.view.proofing = false;
        s.run("document.setText", &json!({"text": "keep gone"})).unwrap();
        s.run("review.trackChanges", &json!({"value": true})).unwrap();
        s.run("caret.docStart", &json!({})).unwrap();
        s.run("text.insert", &json!({"text": "new "})).unwrap();
        s.run("select.range", &json!({"anchor": {"block": 0, "off": 9}, "focus": {"block": 0, "off": 13}})).unwrap();
        s.run("text.delete", &json!({})).unwrap();

        // Defaults: underlined insertion and struck deletion in the author's colour, a bar left of
        // the text.
        let (d, body_x) = draws(&mut s);
        let bars: Vec<_> = lines(&d).into_iter().filter(|(x0, _, x1, _)| x0 == x1 && *x0 < body_x).collect();
        assert_eq!(bars.len(), 1, "one changed line, one bar in the left margin");
        let horizontal = lines(&d).into_iter().filter(|(_, y0, _, y1)| y0 == y1).count();
        assert_eq!(horizontal, 2, "an underline and a strikethrough: {:?}", lines(&d));
        let author = glyph_colors(&d).iter().filter(|(c, _)| *c != wordcraft_doc::Rgb::BLACK).count();
        assert!(author >= 2, "insertion and deletion in the author's colour");

        // Bold, fixed-colour insertions; hidden deletions; no bars.
        let r = s
            .run(
                "review.trackingOptions",
                &json!({"insertMark": "bold", "insertColor": "00AA00", "deleteMark": "hidden", "changedLines": "none", "balloons": "inline"}),
            )
            .unwrap();
        assert_eq!((r["insertMark"].as_str(), r["deleteColor"].as_str(), r["balloons"].as_str()), (Some("bold"), Some("byAuthor"), Some("inline")));
        let (d, _) = draws(&mut s);
        assert!(lines(&d).is_empty(), "no underline, no strikethrough, no bar: {:?}", lines(&d));
        assert!(glyph_colors(&d).contains(&(wordcraft_doc::Rgb(0, 0xAA, 0), true)), "a bold green insertion");
        let text: String = d.iter().filter_map(|x| if let Draw::Glyphs { text, .. } = x { Some(text.as_str()) } else { None }).collect();
        assert!(!text.contains("gone"), "the deletion takes no room: {text:?}");

        // Unknown choices are refused; reading changes nothing.
        assert!(s.run("review.trackingOptions", &json!({"deleteMark": "sparkles"})).is_err());
        assert_eq!(s.run("review.trackingOptions", &json!({})).unwrap()["insertColor"], "00AA00");
    }

    /// #1055: comments show in the margin as in Word unless the option says otherwise.
    #[test]
    fn comment_display_defaults_to_margin_and_is_validated() {
        let mut s = Session::new(wordcraft_doc::Document::new());
        assert_eq!(s.run("review.trackingOptions", &json!({})).unwrap()["commentDisplay"], "margin");
        assert_eq!(s.run("review.trackingOptions", &json!({"commentDisplay": "selected"})).unwrap()["commentDisplay"], "selected");
        assert_eq!(s.run("review.trackingOptions", &json!({})).unwrap()["commentDisplay"], "selected");
        assert!(s.run("review.trackingOptions", &json!({"commentDisplay": "never"})).is_err());
        assert_eq!(s.run("review.trackingOptions", &json!({"commentDisplay": "margin"})).unwrap()["commentDisplay"], "margin");
    }

    /// #1055: the caret's own comment is the one whose range holds it, not any in its paragraph.
    #[test]
    fn comment_range_at_caret_needs_the_caret_inside_the_range() {
        let mut s = Session::new(wordcraft_doc::Document::from_text("one two three"));
        s.run("select.text", &json!({"text": "two"})).unwrap();
        let id = s.run("review.newComment", &json!({"text": "note"})).unwrap()["id"].as_u64().unwrap() as u32;
        s.run("select.text", &json!({"text": "two"})).unwrap();
        s.run("caret.left", &json!({})).unwrap();
        assert_eq!(super::comment_range_at_caret(&s), Some(id), "inside the commented text");
        s.run("select.text", &json!({"text": "three"})).unwrap();
        assert_eq!(super::comment_range_at_caret(&s), None, "elsewhere in the paragraph");
        assert_eq!(super::comment_at_caret(&s), Some(id), "the older lookup still falls back to the paragraph's comment");
    }

    fn glyph_text(d: &[Draw]) -> String {
        d.iter().filter_map(|x| if let Draw::Glyphs { text, .. } = x { Some(text.as_str()) } else { None }).collect()
    }

    /// Show revisions in balloons: a tracked deletion leaves the text for a balloon at its place
    /// and keeps its change bar; it comes back inline in the other modes and wherever no balloons
    /// are shown (here the Comments pane, which changes the view without a relayout call).
    #[test]
    fn revisions_in_balloons_take_deletions_out_of_the_text() {
        use super::{DeletionBalloon, deletion_balloons};
        let mut s = Session::new(Document::new());
        s.view.proofing = false;
        s.author = "Ana".into();
        s.run("document.setText", &json!({"text": "keep gone stay"})).unwrap();
        s.run("review.trackChanges", &json!({"value": true})).unwrap();
        s.run("select.range", &json!({"anchor": {"block": 0, "off": 5}, "focus": {"block": 0, "off": 10}})).unwrap();
        s.run("text.delete", &json!({})).unwrap();

        // The default (only comments and formatting in balloons): struck through inline.
        assert!(!s.revisions_in_balloons());
        let (d, _) = draws(&mut s);
        assert!(glyph_text(&d).contains("gone"), "{:?}", glyph_text(&d));

        s.run("review.trackingOptions", &json!({"balloons": "revisions"})).unwrap();
        assert!(s.revisions_in_balloons());
        let (d, body_x) = draws(&mut s);
        assert!(!glyph_text(&d).contains("gone"), "the deletion left the text: {:?}", glyph_text(&d));
        let horizontal = lines(&d).into_iter().filter(|(_, y0, _, y1)| y0 == y1).count();
        assert_eq!(horizontal, 0, "no strikethrough left behind: {:?}", lines(&d));
        assert_eq!(lines(&d).into_iter().filter(|(x0, _, x1, _)| x0 == x1 && *x0 < body_x).count(), 1, "the changed line keeps its bar");
        let at = wordcraft_doc::Pos::body(0, 5);
        assert_eq!(deletion_balloons(&s), vec![DeletionBalloon { at: at.clone(), author: "Ana".into(), text: "gone ".into() }]);
        // The balloon's anchor is where the deletion was: between "keep " and "stay".
        let l = s.layout();
        let (anchor, stay) = (l.caret(&at).unwrap().x, l.caret(&wordcraft_doc::Pos::body(0, 10)).unwrap().x);
        assert!((anchor - stay).abs() < 0.01, "the deletion takes no room: {anchor} vs {stay}");

        // No balloons beside the page while the Comments pane lists comments: inline again.
        s.run("view.commentsPane", &json!({"value": true})).unwrap();
        assert!(!s.revisions_in_balloons());
        assert!(glyph_text(&draws(&mut s).0).contains("gone"));
        s.run("view.commentsPane", &json!({"value": false})).unwrap();
        assert!(!glyph_text(&draws(&mut s).0).contains("gone"));
        s.run("review.trackingOptions", &json!({"balloons": "inline"})).unwrap();
        assert!(!s.revisions_in_balloons());
        assert!(glyph_text(&draws(&mut s).0).contains("gone"));
    }

    /// Deleted text running on across runs, separate deletions and a paragraph mark is one balloon
    /// per author; a long deletion shows its start.
    #[test]
    fn deletion_balloons_join_runs_and_paragraph_marks_and_stay_short() {
        use super::{DELETION_TEXT_CHARS, deletion_balloons};
        let mut s = Session::new(Document::new());
        s.author = "Ana".into();
        s.run("document.setText", &json!({"text": "one two\nthree four"})).unwrap();
        s.run("review.trackChanges", &json!({"value": true})).unwrap();
        // "two", then the paragraph mark and "three" in a second deletion: one balloon.
        s.run("select.range", &json!({"anchor": {"block": 0, "off": 4}, "focus": {"block": 0, "off": 7}})).unwrap();
        s.run("text.delete", &json!({})).unwrap();
        s.run("select.range", &json!({"anchor": {"block": 0, "off": 7}, "focus": {"block": 1, "off": 5}})).unwrap();
        s.run("text.delete", &json!({})).unwrap();
        // Bo's deletion right after Ana's is a balloon of its own.
        s.author = "Bo".into();
        s.run("select.range", &json!({"anchor": {"block": 1, "off": 5}, "focus": {"block": 1, "off": 10}})).unwrap();
        s.run("text.delete", &json!({})).unwrap();
        let b = deletion_balloons(&s);
        let got: Vec<(&str, &str)> = b.iter().map(|d| (d.author.as_str(), d.text.as_str())).collect();
        assert_eq!(got, vec![("Ana", "two¶three"), ("Bo", " four")]);
        assert_eq!(b[0].at, wordcraft_doc::Pos::body(0, 4));

        // A deletion far longer than a balloon shows: its first characters and an ellipsis.
        let mut s = Session::new(Document::new());
        let long = "word ".repeat(400);
        s.run("document.setText", &json!({"text": long})).unwrap();
        s.run("review.trackChanges", &json!({"value": true})).unwrap();
        s.run("select.all", &json!({})).unwrap();
        s.run("text.delete", &json!({})).unwrap();
        let b = deletion_balloons(&s);
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].text.chars().count(), DELETION_TEXT_CHARS + 1);
        assert!(b[0].text.starts_with("word word") && b[0].text.ends_with('…'));
    }

    /// #404: the source of a move is a deletion revision with a move name. With revisions in
    /// balloons it leaves the text like a deletion but has only its "Moved from" balloon, not a
    /// "Deleted: …" one as well; a plain deletion right after it is a balloon of its own.
    #[test]
    fn a_moves_source_gets_no_deletion_balloon() {
        use super::{DeletionBalloon, deletion_balloons, has_deletions, move_changes};
        use wordcraft_doc::Pos;
        let mut s = Session::new(Document::new());
        s.run("document.setText", &json!({"text": "First one.\nSecond one.\nThird one."})).unwrap();
        s.run("file.setAuthor", &json!({"name": "Ana"})).unwrap();
        s.run("review.trackChanges", &json!({"value": true})).unwrap();
        // The second paragraph, with its mark, cut and pasted before the first: a move.
        s.run("select.range", &json!({"anchor": {"block": 1, "off": 0}, "focus": {"block": 2, "off": 0}})).unwrap();
        s.run("edit.cut", &json!({})).unwrap();
        s.run("caret.set", &json!({"pos": {"block": 0, "off": 0}})).unwrap();
        s.run("edit.paste", &json!({})).unwrap();
        s.run("review.trackingOptions", &json!({"balloons": "revisions"})).unwrap();
        assert!(s.revisions_in_balloons());

        let ends: Vec<(Pos, bool)> = move_changes(&s).into_iter().map(|(at, _, from)| (at, from)).collect();
        assert_eq!(ends, vec![(Pos::body(0, 0), false), (Pos::body(2, 0), true)]);
        assert!(deletion_balloons(&s).is_empty(), "the move's source has its \"Moved from\" balloon only: {:?}", deletion_balloons(&s));
        assert!(!has_deletions(&s.doc), "a move alone needs no deletion balloons");
        assert_eq!(glyph_text(&draws(&mut s).0), "Second one.First one.Third one.", "the moved-away text left the text");

        // "Third " deleted right where the moved-away paragraph ends: not joined to it.
        s.run("select.range", &json!({"anchor": {"block": 3, "off": 0}, "focus": {"block": 3, "off": 6}})).unwrap();
        s.run("text.delete", &json!({})).unwrap();
        assert!(has_deletions(&s.doc));
        assert_eq!(deletion_balloons(&s), vec![DeletionBalloon { at: Pos::body(3, 0), author: "Ana".into(), text: "Third ".into() }]);
        assert_eq!(move_changes(&s).len(), 2, "the move keeps both its balloons");
    }

    /// Revisions in balloons take deletions out of the body only, where their balloons are:
    /// headers, footers, footnotes, endnotes and text boxes get no balloons, so their deletions
    /// stay in the text, struck through, as in the other modes.
    #[test]
    fn deletions_outside_the_body_stay_inline_when_revisions_go_in_balloons() {
        use super::{DeletionBalloon, deletion_balloons};
        use wordcraft_doc::{Path, Pos, StoryRef};
        let mut s = Session::new(Document::new());
        s.view.proofing = false;
        s.author = "Ana".into();
        s.run("document.setText", &json!({"text": "Body zeta keep"})).unwrap();
        let part = |v: serde_json::Value, key: &str| StoryRef::Part(v[key].as_u64().unwrap() as u32);
        let header = part(s.run("insert.header", &json!({"text": "Head alpha"})).unwrap(), "story");
        s.run("insert.closeHeader", &json!({})).unwrap();
        let footer = part(s.run("insert.footer", &json!({"text": "Foot beta"})).unwrap(), "story");
        s.run("insert.closeHeader", &json!({})).unwrap();
        let in_body = json!({"pos": {"block": 0, "off": 4}});
        s.run("caret.set", &in_body).unwrap();
        let footnote = part(s.run("references.footnote", &json!({"text": "Note gamma"})).unwrap(), "id");
        s.run("caret.set", &in_body).unwrap();
        let endnote = part(s.run("references.endnote", &json!({"text": "End delta"})).unwrap(), "id");
        s.run("caret.set", &in_body).unwrap();
        let text_box = part(s.run("insert.textBox", &json!({"text": "Box epsilon"})).unwrap(), "story");

        // With Track Changes on, a word deleted in each story.
        s.run("review.trackChanges", &json!({"value": true})).unwrap();
        let words = [(StoryRef::Body, "zeta"), (header, "alpha"), (footer, "beta"), (footnote, "gamma"), (endnote, "delta"), (text_box, "epsilon")];
        for (story, word) in words {
            let at = s.doc.para(story, &Path::top(0)).and_then(|p| p.text.find(word)).unwrap();
            let pos = |off: usize| json!({"story": story, "path": [0], "off": off});
            s.run("select.range", &json!({"anchor": pos(at), "focus": pos(at + word.len())})).unwrap();
            s.run("text.delete", &json!({})).unwrap();
            let p = s.doc.para(story, &Path::top(0)).unwrap();
            assert!(p.run_ranges().any(|(r, c)| c.del.is_some() && p.text.get(r) == Some(word)), "{word} is a tracked deletion");
        }
        let struck = |d: &[Draw]| lines(d).into_iter().filter(|(_, y0, _, y1)| y0 == y1).count();

        // Comments and formatting in balloons: every deletion struck through where it was.
        let (d, _) = draws(&mut s);
        let text = glyph_text(&d);
        for (_, word) in words {
            assert!(text.contains(word), "{word} in {text:?}");
        }
        let all_struck = struck(&d);

        // Revisions in balloons: only the body's deletion leaves the text, for its balloon.
        s.run("review.trackingOptions", &json!({"balloons": "revisions"})).unwrap();
        assert!(s.revisions_in_balloons());
        let (d, _) = draws(&mut s);
        let text = glyph_text(&d);
        assert!(!text.contains("zeta"), "the body's deletion left the text: {text:?}");
        for (_, word) in &words[1..] {
            assert!(text.contains(word), "{word} stays inline: {text:?}");
        }
        assert_eq!(struck(&d), all_struck - 1, "the other deletions stay struck through");
        // Its balloon is the only one: the notes' and text box's objects sit before "zeta".
        let at = s.doc.para(StoryRef::Body, &Path::top(0)).and_then(|p| p.text.find("zeta")).unwrap();
        assert_eq!(deletion_balloons(&s), vec![DeletionBalloon { at: Pos::body(0, at), author: "Ana".into(), text: "zeta".into() }]);
    }

    fn body_para(s: &Session) -> &wordcraft_doc::Paragraph {
        s.doc.para(wordcraft_doc::StoryRef::Body, &wordcraft_doc::Path::top(0)).unwrap()
    }

    /// A comment inside a tracked insertion splits it into several runs; Accept and Reject at the
    /// caret resolve the whole insertion, not just the run around the caret.
    #[test]
    fn accept_and_reject_cover_a_change_split_by_a_comment() {
        for accept in [true, false] {
            let mut s = Session::new(Document::new());
            s.view.proofing = false;
            s.author = "Ana".into();
            s.run("review.trackChanges", &json!({"value": true})).unwrap();
            s.run("text.insert", &json!({"text": "hello world"})).unwrap();
            s.run("select.range", &json!({"anchor": {"block": 0, "off": 3}, "focus": {"block": 0, "off": 8}})).unwrap();
            s.run("review.newComment", &json!({"text": "note"})).unwrap();
            assert!(body_para(&s).runs.len() > 3, "the comment anchors split the insertion");
            s.run("select.range", &json!({"anchor": {"block": 0, "off": 1}, "focus": {"block": 0, "off": 1}})).unwrap();
            s.run(if accept { "review.accept" } else { "review.reject" }, &json!({})).unwrap();
            let p = body_para(&s);
            assert!(p.runs.iter().all(|r| r.props.ins.is_none()), "no tracked insertion is left");
            // The comment's anchors are objects in the text; read past them.
            let shown: String = p.text.chars().filter(|c| *c != wordcraft_doc::para::OBJ).collect();
            assert_eq!(shown.contains("hello"), accept, "{:?}", p.text);
        }
    }

    /// "plain words here" with "words" made bold, then 14 pt, and the paragraph centred, under
    /// Track Changes by Ana.
    fn formatted_while_tracking() -> Session {
        let mut s = Session::new(Document::new());
        s.view.proofing = false;
        s.author = "Ana".into();
        s.run("document.setText", &json!({"text": "plain words here"})).unwrap();
        // Untracked formatting is no revision.
        s.run("select.range", &json!({"anchor": {"block": 0, "off": 12}, "focus": {"block": 0, "off": 16}})).unwrap();
        s.run("format.italic", &json!({})).unwrap();
        assert!(body_para(&s).runs.iter().all(|r| r.props.fmt_change.is_none()));
        s.run("review.trackChanges", &json!({"value": true})).unwrap();
        s.run("select.range", &json!({"anchor": {"block": 0, "off": 6}, "focus": {"block": 0, "off": 11}})).unwrap();
        s.run("format.bold", &json!({})).unwrap();
        s.run("format.size", &json!({"size": 14})).unwrap();
        s.run("para.alignCenter", &json!({})).unwrap();
        s
    }

    /// #41: formatting with Track Changes on records the formatting before the author's first
    /// change; it's listed in the Reviewing Pane and marked by a bar beside the line.
    #[test]
    fn formatting_is_tracked_while_tracking_changes() {
        let mut s = formatted_while_tracking();
        let p = body_para(&s);
        let ch = p.props_of_char(6).fmt_change.as_deref().expect("a formatting change on \"words\"");
        assert_eq!((ch.old.bold, ch.old.size), (None, None), "the formatting before the first change is kept");
        let rev = &s.doc.revisions[ch.rev as usize];
        assert_eq!((rev.kind, rev.author.as_str()), (wordcraft_doc::RevisionKind::Format, "Ana"));
        assert!(p.props_of_char(0).fmt_change.is_none() && p.props_of_char(13).fmt_change.is_none());
        assert_eq!(p.props.fmt_change.as_deref().map(|c| c.old.align), Some(None));

        let list = s.run("review.changes", &json!({})).unwrap();
        let desc: Vec<&str> = list.as_array().unwrap().iter().filter(|c| c["kind"] == "format").filter_map(|c| c["description"].as_str()).collect();
        assert_eq!(desc, ["Formatted: Align: center", "Formatted: Bold, Bold cs, Size: 14, Size cs: 14"], "{list:#}");

        let (d, body_x) = draws(&mut s);
        let bars = lines(&d).into_iter().filter(|(x0, _, x1, _)| x0 == x1 && *x0 < body_x).count();
        assert_eq!(bars, 1, "one changed line, one bar");

        // Formatting changed back is no change any more.
        s.run("select.range", &json!({"anchor": {"block": 0, "off": 6}, "focus": {"block": 0, "off": 11}})).unwrap();
        s.run("format.set", &json!({"props": {"bold": false}})).unwrap();
        s.run("format.size", &json!({"size": 11})).unwrap();
        assert!(body_para(&s).props_of_char(6).fmt_change.is_some(), "explicit Not Bold and 11 pt differ from inherited");
    }

    /// #41: rejecting restores the formatting before the change; accepting keeps the new
    /// formatting and drops the record. Both find formatting changes at the caret too.
    #[test]
    fn formatting_changes_are_accepted_and_rejected() {
        let mut s = formatted_while_tracking();
        s.run("review.rejectAll", &json!({})).unwrap();
        let p = body_para(&s);
        let c = p.props_of_char(6);
        assert_eq!((c.bold, c.size, c.fmt_change.is_none()), (None, None, true));
        assert_eq!((p.props.align, p.props.fmt_change.is_none()), (None, true));
        assert_eq!(p.props_of_char(13).italic, Some(true), "untracked formatting stays");

        s.run("edit.undo", &json!({})).unwrap();
        // Accept at the caret: just the run's change.
        s.run("select.range", &json!({"anchor": {"block": 0, "off": 8}, "focus": {"block": 0, "off": 8}})).unwrap();
        s.run("review.accept", &json!({})).unwrap();
        let p = body_para(&s);
        assert_eq!((p.props_of_char(6).bold, p.props_of_char(6).fmt_change.is_none()), (Some(true), true));
        assert!(p.props.fmt_change.is_some(), "the paragraph's change is still there");
        s.run("review.acceptAll", &json!({})).unwrap();
        let p = body_para(&s);
        assert_eq!((p.props.align, p.props.fmt_change.is_none()), (Some(wordcraft_doc::props::Align::Center), true));
        assert!(s.run("review.changes", &json!({})).unwrap().as_array().unwrap().is_empty());
    }

    /// Comment anchors left in any story (the body, headers, footers, notes and text boxes), with
    /// the story each sits in.
    fn anchors(s: &Session) -> Vec<(wordcraft_doc::StoryRef, u32)> {
        use wordcraft_doc::StoryRef;
        use wordcraft_doc::para::InlineObject;
        let stories = std::iter::once(StoryRef::Body).chain(s.doc.parts.keys().map(|k| StoryRef::Part(*k)));
        let mut ids = Vec::new();
        for story in stories {
            for path in s.doc.para_paths(story) {
                let p = s.doc.para(story, &path).unwrap();
                for o in p.object_offsets() {
                    if let Some(InlineObject::CommentStart { id } | InlineObject::CommentEnd { id }) = p.object_at(o) {
                        ids.push((story, *id));
                    }
                }
            }
        }
        ids
    }

    /// #1345: deleting a comment anchored in a header removes its anchors there, not just in the
    /// body; Undo brings the comment and its anchors back.
    #[test]
    fn deleting_a_header_comment_removes_its_anchors() {
        let mut s = Session::new(Document::new());
        s.view.proofing = false;
        s.run("document.setText", &json!({"text": "Body text"})).unwrap();
        let hdr = s.run("insert.header", &json!({"text": "Header text"})).unwrap()["story"].as_u64().unwrap() as u32;
        s.run("select.all", &json!({})).unwrap();
        let id = s.run("review.newComment", &json!({"text": "in the header"})).unwrap()["id"].as_u64().unwrap() as u32;
        let in_header = vec![(wordcraft_doc::StoryRef::Part(hdr), id); 2];
        assert_eq!(anchors(&s), in_header, "both anchors sit in the header");
        s.run("review.deleteComment", &json!({"id": id})).unwrap();
        assert!(anchors(&s).is_empty(), "no anchor points at the deleted comment");
        assert!(s.doc.comments.is_empty());
        s.run("edit.undo", &json!({})).unwrap();
        assert_eq!(anchors(&s), in_header);
        assert!(s.doc.comments.contains_key(&id));
    }

    /// #1345: deleting a comment deletes the whole thread below it, replies to replies included,
    /// with their text parts; Undo restores all of them.
    #[test]
    fn deleting_a_comment_deletes_replies_to_replies() {
        let mut s = Session::new(Document::new());
        s.view.proofing = false;
        s.run("document.setText", &json!({"text": "hello world"})).unwrap();
        s.run("select.range", &json!({"anchor": {"block": 0, "off": 0}, "focus": {"block": 0, "off": 5}})).unwrap();
        let root = s.run("review.newComment", &json!({"text": "root"})).unwrap()["id"].as_u64().unwrap();
        let reply = s.run("review.reply", &json!({"id": root, "text": "reply"})).unwrap()["id"].as_u64().unwrap();
        let nested = s.run("review.reply", &json!({"id": reply, "text": "reply to reply"})).unwrap()["id"].as_u64().unwrap();
        let parts = |s: &Session| s.doc.comments.values().map(|c| c.part).collect::<Vec<_>>();
        let before = parts(&s);
        let deleted = s.run("review.deleteComment", &json!({"id": root})).unwrap();
        assert_eq!(deleted["deleted"], json!([root, reply, nested]));
        assert!(s.doc.comments.is_empty(), "no reply is left without its parent: {:?}", s.doc.comments);
        assert!(before.iter().all(|p| !s.doc.parts.contains_key(p)), "the comments' text parts are gone");
        assert!(anchors(&s).is_empty());
        s.run("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc.comments.keys().map(|k| u64::from(*k)).collect::<Vec<_>>(), vec![root, reply, nested]);
        assert_eq!(parts(&s), before);
        assert_eq!(anchors(&s).len(), 2);
    }

    /// A parent cycle (possible in a hostile file) doesn't hang Delete; both comments go.
    #[test]
    fn deleting_a_comment_in_a_parent_cycle_ends() {
        let mut s = Session::new(Document::new());
        s.view.proofing = false;
        s.run("document.setText", &json!({"text": "hello"})).unwrap();
        s.run("select.all", &json!({})).unwrap();
        let a = s.run("review.newComment", &json!({"text": "a"})).unwrap()["id"].as_u64().unwrap() as u32;
        let b = s.run("review.reply", &json!({"id": a, "text": "b"})).unwrap()["id"].as_u64().unwrap() as u32;
        s.doc.comments.get_mut(&a).unwrap().parent = Some(b);
        s.run("review.deleteComment", &json!({"id": a})).unwrap();
        assert!(s.doc.comments.is_empty());
    }

    /// A very long reply chain (as a hostile file could hold) is deleted in one pass over the
    /// comments, not one pass per reply: 50,000 replies would otherwise freeze the app.
    #[test]
    fn deleting_a_long_reply_chain_stays_fast() {
        let mut s = Session::new(Document::new());
        s.view.proofing = false;
        s.run("document.setText", &json!({"text": "hello"})).unwrap();
        s.run("select.all", &json!({})).unwrap();
        let root = s.run("review.newComment", &json!({"text": "root"})).unwrap()["id"].as_u64().unwrap() as u32;
        let template = s.doc.comments.get(&root).unwrap().clone();
        for k in 1..=50_000u32 {
            s.doc.comments.insert(root + k, wordcraft_doc::Comment { parent: Some(root + k - 1), ..template.clone() });
        }
        let started = std::time::Instant::now();
        s.run("review.deleteComment", &json!({"id": root})).unwrap();
        assert!(s.doc.comments.is_empty());
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "took {:?}", started.elapsed());
    }

    #[test]
    fn rtf_tracked_changes_accept_and_reject_after_opening_and_round_trip() {
        // Gap 19: an RTF file's tracked insertions and deletions open as tracked changes, also
        // after a WordCraft → RTF → WordCraft round trip.
        let rtf: &[u8] = br"{\rtf1\ansi\deff0{\fonttbl{\f0 Arial;}}{\*\revtbl {Unknown;}{Alice;}{Bob;}}
\pard Keep {\revised\revauth1\revdttm-1480361314 added }text{\deleted\revauthdel2\revdttmdel-2016341499  gone} end{\revised\revauth1\revdttm-1480361314\deleted\revauthdel2\revdttmdel-2016341499  both}.\par}";
        let opened = wordcraft_formats::rtf::import(rtf).unwrap();
        let again = wordcraft_formats::rtf::import(wordcraft_formats::rtf::export(&opened).as_bytes()).unwrap();
        for doc in [opened, again] {
            for (cmd, want) in [("review.acceptAll", "Keep added text end."), ("review.rejectAll", "Keep text gone end.")] {
                let mut s = Session::new(doc.clone());
                assert!(!s.run("review.changes", &json!({})).unwrap().as_array().unwrap().is_empty(), "{cmd}");
                s.run(cmd, &json!({})).unwrap();
                assert_eq!(s.doc.plain_text(wordcraft_doc::StoryRef::Body).trim_end(), want, "{cmd}");
                assert!(s.run("review.changes", &json!({})).unwrap().as_array().unwrap().is_empty(), "{cmd}");
            }
        }
    }
}
