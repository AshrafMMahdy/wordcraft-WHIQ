//! WHIQ (point 157): the XML way out. No set of commands covers the whole file format; these two read an element
//! or a part of the document as WordCraft saves it (.docx) and write it back, all or nothing, checked as Word reads
//! it (the shared ooxml-check: well-formed, the schemas, Markup Compatibility, nothing that loads or runs by
//! itself, references), then read back by WordCraft, which must keep everything written. One undo step.

use ooxml_check::{Kind, Package, Write};
use serde_json::{Value, json};
use wordcraft_doc::StoryRef;

use crate::{CmdError, CmdResult, CommandSpec, Session};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("xml.read", "Read XML", "Agents", read)
            .params(
                r#"{"targets"?: [target]} — no targets: the file's parts. A target is {"part", "path"?} (a part, or one element by its path from the part's root, e.g. /w:document/w:body/w:p[3]) or {"block": body block index (as document.inspect numbers them)} | {"story": "styles"|"numbering"|"settings"|"theme"|"fontTable"|"footnotes"|"endnotes"|"comments"} | {"header": n} | {"footer": n} (from 0, in the document's order) | {"selection": true} (the blocks the selection touches). Answers each target's part, path, revision and XML as WordCraft saves it; xml.write takes them back"#,
            )
            .pure(),
        CommandSpec::new("xml.write", "Write XML", "Agents", write).params(
            r#"{"targets": [{…a target as for xml.read, "revision" (from xml.read), "xml" (the new element or part; "" deletes an element)}]} — for what no command does; a command first. All or nothing: refused with every reason, nothing changed, when the XML is not well-formed, breaks Word's schema (element order, attributes, values), adds what loads or runs by itself (macros, controls, embedded objects, fields or content that fetch from outside; a click hyperlink is allowed), names a relationship or part that is not there, or is not kept by WordCraft's own save. One undo step"#,
        ),
    ]
}

fn instead(k: Kind) -> Option<String> {
    Some(
        match k {
            Kind::LinkedMedia => "a picture goes into the document with insert.picture",
            Kind::ExternalData => "a link to a web page or file is a click hyperlink (insert.hyperlink, or w:hyperlink in XML)",
            Kind::Object | Kind::Control | Kind::Code | Kind::ExternalTemplate | Kind::AddIn => {
                "WordCraft has no command for it either: macros, controls, embedded objects, templates and add-ins are not made by WordCraft"
            }
        }
        .to_string(),
    )
}

fn fault(cmd: &str, e: impl std::fmt::Display) -> CmdError {
    CmdError::Failed(format!("{cmd}: {e} (a fault of WordCraft, platform_fault; nothing was changed)"))
}

fn package(s: &Session, cmd: &str) -> Result<Package, CmdError> {
    let bytes = wordcraft_docx::write(&s.doc).map_err(|e| fault(cmd, format!("the document could not be saved to read its XML: {e}")))?;
    Package::from_zip(&bytes).map_err(|e| fault(cmd, e))
}

fn main_part(pkg: &Package) -> String {
    pkg.targets("", "/officeDocument").first().map(|x| x.1.clone()).unwrap_or_else(|| "word/document.xml".into())
}

fn index(t: &Value, key: &str) -> Result<Option<usize>, CmdError> {
    match t.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().map(|n| Some(n as usize)).ok_or_else(|| CmdError::Params(format!("`{key}` is an index from 0, not {v}"))),
    }
}

/// The paths of the body's blocks (its children but the final w:sectPr), in order.
fn blocks(pkg: &Package, part: &str) -> Result<Vec<String>, CmdError> {
    let text = pkg.text(part).ok_or_else(|| fault("xml.read", format!("the saved document has no {part}")))?;
    let root = ooxml_check::dom::parse(&text, &[]).map_err(|e| fault("xml.read", e))?;
    let Some(body) = root.elems().find(|e| e.uri == W && e.local == "body") else { return Err(fault("xml.read", "the saved document has no w:body")) };
    Ok(body.elems().filter(|e| !(e.uri == W && e.local == "sectPr")).filter_map(|e| ooxml_check::path_at(&root, e.start)).collect())
}

/// Header or footer parts in the order the document's sections name them.
fn hdr_ftr(pkg: &Package, part: &str, kind: &str) -> Vec<String> {
    let rels = pkg.rels(part);
    let refs = ooxml_check::find_paths(pkg, part, &|n| n.uri == W && n.local == format!("{kind}Reference")).unwrap_or_default();
    let text = pkg.text(part).unwrap_or_default();
    let Ok(root) = ooxml_check::dom::parse(&text, &[]) else { return vec![] };
    let mut out: Vec<String> = vec![];
    for p in refs {
        let Ok(chain) = ooxml_check::dom::find(&root, &p, &|x| ooxml_check::schema::schema().uri_of(x)) else { continue };
        let Some(id) = chain.last().and_then(|n| n.attr(R, "id")) else { continue };
        if let Some(r) = rels.iter().find(|r| r.id == id && !r.external) {
            let t = Package::resolve(part, &r.target);
            if !out.contains(&t) {
                out.push(t);
            }
        }
    }
    out
}

fn resolve(s: &Session, pkg: &Package, t: &Value) -> Result<Vec<(String, Option<String>)>, CmdError> {
    let main = main_part(pkg);
    if let Some(part) = t.get("part").and_then(Value::as_str) {
        return Ok(vec![(part.trim_start_matches('/').to_string(), t.get("path").and_then(Value::as_str).map(str::to_string))]);
    }
    if t.get("path").is_some() {
        return Err(CmdError::Params("`path` goes with `part` (the part it is a path in)".into()));
    }
    let body_block = |i: usize| -> Result<(String, Option<String>), CmdError> {
        let b = blocks(pkg, &main)?;
        if b.len() != s.doc.body.len() {
            return Err(fault("xml.read", format!("the saved body has {} blocks where the document has {}", b.len(), s.doc.body.len())));
        }
        b.get(i).map(|p| (main.clone(), Some(p.clone()))).ok_or_else(|| CmdError::Params(format!("there is no block {i}: the body has {} (from 0)", b.len())))
    };
    if let Some(i) = index(t, "block")? {
        return Ok(vec![body_block(i)?]);
    }
    if let Some(name) = t.get("story").and_then(Value::as_str) {
        let suffix = match name {
            "styles" | "numbering" | "settings" | "theme" | "fontTable" | "footnotes" | "endnotes" | "comments" | "webSettings" => format!("/{name}"),
            "body" | "document" => return Ok(vec![(main, None)]),
            other => return Err(CmdError::Params(format!("`story` is styles, numbering, settings, theme, fontTable, footnotes, endnotes, comments or body, not {other}"))),
        };
        return pkg
            .targets(&main, &suffix)
            .first()
            .map(|x| vec![(x.1.clone(), None)])
            .ok_or_else(|| CmdError::Params(format!("the document has no {name} part (nothing uses it yet)")));
    }
    for kind in ["header", "footer"] {
        if let Some(i) = index(t, kind)? {
            let list = hdr_ftr(pkg, &main, kind);
            return list.get(i).map(|p| vec![(p.clone(), None)]).ok_or_else(|| CmdError::Params(format!("there is no {kind} {i}: the document has {} (from 0)", list.len())));
        }
    }
    if t.get("selection").and_then(Value::as_bool) == Some(true) {
        let (a, b) = s.sel.ordered();
        if a.story != StoryRef::Body {
            return Err(CmdError::Params("the selection is not in the body: name its part (xml.read with no target lists them)".into()));
        }
        let (from, to) = (a.path.0.first().copied().unwrap_or(0) as usize, b.path.0.first().copied().unwrap_or(0) as usize);
        return (from..=to).map(body_block).collect();
    }
    Err(CmdError::Params(format!("a target is {{part, path?}}, {{block}}, {{story}}, {{header}}, {{footer}} or {{selection: true}}, not {t}")))
}

fn targets_of(v: &Value) -> Result<&[Value], CmdError> {
    match v.get("targets") {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(a)) => Ok(a.as_slice()),
        Some(x) => Err(CmdError::Params(format!("`targets` is a list of targets, not {x}"))),
    }
}

fn read(s: &mut Session, v: &Value) -> CmdResult {
    let pkg = package(s, "xml.read")?;
    let ts = targets_of(v)?;
    if ts.is_empty() {
        let parts: Vec<Value> = ooxml_check::parts(&pkg).into_iter().map(|(n, ct)| json!({"part": n, "contentType": ct})).collect();
        return Ok(json!({"parts": parts}));
    }
    let mut out = vec![];
    for t in ts {
        for (part, path) in resolve(s, &pkg, t)? {
            let r = ooxml_check::read(&pkg, &part, path.as_deref()).map_err(CmdError::Params)?;
            out.push(json!({"part": r.part, "path": r.path, "contentType": r.content_type, "revision": r.revision, "xml": r.xml}));
        }
    }
    Ok(json!({"targets": out}))
}

fn write(s: &mut Session, v: &Value) -> CmdResult {
    const CMD: &str = "xml.write";
    let pkg = package(s, CMD)?;
    let ts = targets_of(v)?;
    if ts.is_empty() {
        return Err(CmdError::Params("give `targets`: [{…target, revision, xml}] (xml.read gives each target's revision and XML)".into()));
    }
    let mut writes = vec![];
    for t in ts {
        let xml = t.get("xml").and_then(Value::as_str).ok_or_else(|| CmdError::Params("each target needs `xml`: the new element or part (\"\" deletes an element)".into()))?;
        let found = resolve(s, &pkg, t)?;
        let [(part, path)] = <[_; 1]>::try_from(found).map_err(|_| CmdError::Params("a written target names one element or part: write each block as its own target".into()))?;
        writes.push(Write { part, path, revision: t.get("revision").and_then(Value::as_str).map(str::to_string), xml: xml.to_string() });
    }
    let opts = ooxml_check::Options { max_depth: wordcraft_docx::XML_MAX_DEPTH, instead: &instead };
    let applied = ooxml_check::apply(&pkg, &writes, &opts).map_err(|e| CmdError::Params(format!("nothing was changed: {}", e.join("; "))))?;
    let bytes = applied.package.to_zip().map_err(|e| fault(CMD, e))?;
    let doc = wordcraft_docx::read(&bytes)
        .map_err(|e| fault(CMD, format!("WordCraft could not read the written document back ({e}); the XML passed Word's schema, so this is WordCraft's reader")))?;
    let saved = wordcraft_docx::write(&doc).map_err(|e| fault(CMD, format!("the written document could not be saved again: {e}")))?;
    let saved = Package::from_zip(&saved).map_err(|e| fault(CMD, e))?;
    if let Err(lost) = ooxml_check::kept(&applied, &saved) {
        return Err(CmdError::Params(format!(
            "nothing was changed: WordCraft would not keep what was written on its next save — {}. WordCraft writes these from its own model: look for a command that sets them (list_commands), or write them where WordCraft keeps XML as written",
            lost.join("; ")
        )));
    }
    let collateral = ooxml_check::differing(&pkg, &saved, &applied.changed);
    if !collateral.is_empty() {
        return Err(fault(CMD, format!("reading the written document back would also change {}", collateral.join(", "))));
    }
    let revisions: serde_json::Map<String, Value> =
        applied.changed.iter().filter_map(|part| saved.data.get(part).map(|b| (part.clone(), Value::String(ooxml_check::revision(b))))).collect();
    let written: Vec<Value> = writes.iter().map(|w| json!({"part": w.part, "path": w.path})).collect();
    s.doc = doc;
    s.clamp_selection();
    let mut out = json!({"written": written, "revisions": revisions});
    if !applied.notes.is_empty() {
        out["notes"] = json!(applied.notes);
    }
    Ok(out)
}
