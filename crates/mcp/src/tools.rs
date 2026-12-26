//! MCP tools: names, schemas and implementations on top of a [`Backend`].

use serde_json::{Value, json};

use crate::backend::Backend;

/// An image tool result from a reply carrying base64 PNG in `png`.
fn png_result(v: &Value, info: &Value) -> ToolResult {
    match v.get("png").and_then(Value::as_str) {
        Some(png) if !png.is_empty() => ToolResult::image(png.to_string(), info),
        _ => ToolResult::error("the reply carried no picture"),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolResult {
    pub content: Vec<Value>,
    pub is_error: bool,
}

impl ToolResult {
    pub fn text(t: impl Into<String>) -> Self {
        Self { content: vec![json!({"type": "text", "text": t.into()})], is_error: false }
    }
    pub fn json(v: &Value) -> Self {
        Self::text(serde_json::to_string_pretty(v).unwrap_or_default())
    }
    pub fn error(t: impl Into<String>) -> Self {
        Self { content: vec![json!({"type": "text", "text": t.into()})], is_error: true }
    }
    pub fn image(png_base64: String, info: &Value) -> Self {
        Self {
            content: vec![json!({"type": "image", "data": png_base64, "mimeType": "image/png"}), json!({"type": "text", "text": info.to_string()})],
            is_error: false,
        }
    }
    pub fn to_value(&self) -> Value {
        json!({"content": self.content, "isError": self.is_error})
    }
}

fn s(desc: &str) -> Value {
    json!({"type": "string", "description": desc})
}
fn n(desc: &str) -> Value {
    json!({"type": "number", "description": desc})
}
fn obj(props: Value, req: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": req})
}
fn tool(name: &str, title: &str, desc: &str, schema: Value, ro: bool) -> Value {
    json!({"name": name, "title": title, "description": desc, "inputSchema": schema, "annotations": {"title": title, "readOnlyHint": ro, "openWorldHint": false}})
}

pub fn tool_definitions() -> Value {
    json!([
        tool(
            "list_commands",
            "List commands",
            "Every WordCraft command: id, label, ribbon location, shortcut and params, as {items, total, offset}. Filter with `query`; page with offset / limit. With a query, the ids of the matches the page leaves out are in `not_shown`.",
            obj(
                json!({"query": s("Case-insensitive filter on id/label/location"), "offset": n("Skip this many commands (default 0)"), "limit": n("Return at most this many (default: every match)")}),
                &[]
            ),
            true
        ),
        tool(
            "execute",
            "Run a command",
            "Run one command by id with params, e.g. {command:\"format.bold\"} or {command:\"insert.table\", params:{rows:3, cols:4}}.",
            obj(json!({"command": s("Command id"), "params": {"type": "object", "description": "Command parameters"}}), &["command"]),
            false
        ),
        tool(
            "batch",
            "Run several commands",
            "Run commands in order; stops at the first error unless keepGoing.",
            obj(
                json!({"commands": {"type": "array", "items": {"type": "object", "properties": {"command": {"type": "string"}, "params": {"type": "object"}}, "required": ["command"]}}, "keepGoing": {"type": "boolean"}}),
                &["commands"]
            ),
            false
        ),
        tool(
            "new",
            "New document",
            "Start a document: blank, sample, letter, resume or report, or from a Word template file (`path`: .dotx, .dotm, .docx).",
            obj(json!({"template": s("blank|sample|letter|resume|report"), "path": s("A template file to start from (.dotx, .dotm or .docx)")}), &[]),
            false
        ),
        tool(
            "open",
            "Open",
            "Open a Word document (.docx, the macro-enabled .docm, the templates .dotx and .dotm, Word 97-2003 .doc), an .odt, .rtf, .md, .tex, .html, .txt or .json file, or any other text file (.m3u, .log, .ini…) as plain text.",
            obj(json!({"path": s("File path")}), &["path"]),
            false
        ),
        tool(
            "save",
            "Save",
            "Write the document to a file; the format follows the extension. .docx, .docm, .dotx, .dotm, .odt, .rtf, .json and .xml \
             save the document: it is on that file after (without `path`, saved where it is). Any other writes a copy and the \
             document stays on its file: .pdf (all pages or `pages`, with or without markup; fonts embedded, complex scripts \
             shaped), .png (one page), .html, .md, .tex, .txt.",
            obj(json!({"path": s("File path; omit to save in place"), "pages": s("A PDF of these pages only, e.g. \"1-3,5\" (default all)")}), &[]),
            false
        ),
        tool(
            "inspect",
            "Inspect document",
            "Structure: blocks with text, styles, formatting runs, lists, tables, sections, parts, selection, pages.",
            obj(json!({}), &[]),
            true
        ),
        tool(
            "render",
            "Render page",
            "Render a page to PNG to look at the result.",
            obj(json!({"page": n("1-based page"), "scale": n("Pixels per point (default 1)")}), &[]),
            true
        ),
        tool("screenshot", "Screenshot app", "Screenshot of the whole WordCraft window (desktop app only).", obj(json!({}), &[]), true),
        tool(
            "click",
            "Click",
            "Click at window coordinates (desktop app only).",
            obj(json!({"x": n("x"), "y": n("y"), "count": n("1-3 clicks"), "shift": {"type": "boolean"}, "cmd": {"type": "boolean"}}), &["x", "y"]),
            false
        ),
        tool(
            "key",
            "Press key",
            "Press a key with modifiers (desktop app only), e.g. {key:\"B\", cmd:true}.",
            obj(json!({"key": s("Key name"), "shift": {"type": "boolean"}, "alt": {"type": "boolean"}, "cmd": {"type": "boolean"}}), &["key"]),
            false
        ),
        tool(
            "ui_inspect",
            "Inspect UI",
            "UI state: tab, panes, dialog, page rectangles on screen, caret (desktop app only).",
            obj(json!({}), &[]),
            true
        ),
    ])
}

fn exec(b: &mut dyn Backend, id: &str, params: Value) -> Result<Value, String> {
    b.call("engine.execute", json!({"command": id, "params": params}))
}

fn wrap(r: Result<Value, String>) -> ToolResult {
    match r {
        Ok(v) => ToolResult::json(&v),
        Err(e) => ToolResult::error(e),
    }
}

pub fn call_tool(b: &mut dyn Backend, name: &str, a: &Value) -> ToolResult {
    let st = |k: &str| a.get(k).and_then(Value::as_str);
    match name {
        "list_commands" => {
            let q = st("query").unwrap_or("").to_lowercase();
            match b.call("engine.commands", json!({})) {
                Ok(Value::Array(v)) => {
                    let f: Vec<Value> = v
                        .into_iter()
                        .filter(|c| {
                            q.is_empty()
                                || ["id", "label", "location"]
                                    .iter()
                                    .any(|k| c.get(*k).and_then(Value::as_str).is_some_and(|x| x.to_lowercase().contains(&q)))
                        })
                        .collect();
                    // WHIQ (item 64.3, owner 2026-12-10): one way in the five engines — query, offset, limit, continue_from — and one
                    // answer, {items, total, offset}
                    let total = f.len();
                    let offset = a.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
                    let limit = a.get("limit").and_then(Value::as_u64).map_or(usize::MAX, |l| l as usize);
                    // WHIQ (ledger point 122, owner 2026-12-23): a query's matches this page leaves out are named by id, so no
                    // command sits behind a page
                    let not_shown: Vec<Value> = if q.is_empty() {
                        Vec::new()
                    } else {
                        f.iter().enumerate().filter(|(i, _)| *i < offset || *i - offset >= limit).filter_map(|(_, c)| c.get("id").cloned()).collect()
                    };
                    // WHIQ (item 29.8): the parameters a routed command reads beyond the engine's summary
                    let mut items = Value::Array(f.into_iter().skip(offset).take(limit).collect());
                    crate::whiq::with_extras(&mut items);
                    let mut out = json!({"items": items, "total": total, "offset": offset});
                    if !not_shown.is_empty() {
                        out["not_shown"] = Value::Array(not_shown);
                    }
                    // WHIQ (point 157): a search that finds no command names the way out
                    if total == 0 && !q.is_empty() {
                        out["note"] = json!(format!(
                            "no command matches \"{q}\": search other words, or edit the file's XML with xml.read and xml.write (for what no command does)"
                        ));
                    }
                    ToolResult::json(&out)
                }
                Ok(v) => ToolResult::json(&v),
                Err(e) => ToolResult::error(e),
            }
        }
        "execute" => match st("command") {
            Some(c) => wrap(exec(b, c, a.get("params").cloned().unwrap_or(json!({})))),
            None => ToolResult::error("missing `command`"),
        },
        "batch" => {
            let keep = a.get("keepGoing").and_then(Value::as_bool).unwrap_or(false);
            let mut out = Vec::new();
            for c in a.get("commands").and_then(Value::as_array).cloned().unwrap_or_default() {
                let id = c.get("command").and_then(Value::as_str).unwrap_or("");
                let r = exec(b, id, c.get("params").cloned().unwrap_or(json!({})));
                let failed = r.is_err();
                out.push(match r {
                    Ok(v) => json!({"command": id, "ok": true, "result": v}),
                    Err(e) => json!({"command": id, "ok": false, "error": e}),
                });
                if failed && !keep {
                    return ToolResult { content: vec![json!({"type": "text", "text": Value::Array(out).to_string()})], is_error: true };
                }
            }
            ToolResult::json(&Value::Array(out))
        }
        "new" => match st("path") {
            Some(p) => wrap(exec(b, "file.newFromTemplate", json!({"path": p}))),
            None => wrap(exec(b, "file.new", json!({"template": st("template").unwrap_or("blank")}))),
        },
        "open" => wrap(exec(b, "file.open", json!({"path": st("path").unwrap_or("")}))),
        "save" => {
            let p = st("path");
            let ext = p.and_then(|x| x.rsplit('.').next()).unwrap_or("").to_ascii_lowercase();
            if ext == "png" {
                wrap(exec(b, "file.exportPng", json!({"path": p})))
            } else {
                // (item 26: a document never saved, with no `path`, is refused; it answered success, saved: false, and wrote nothing
                // — the desktop's Save As dialog, which no agent sees)
                match exec(
                    b,
                    "file.save",
                    match p {
                        Some(p) => json!({"path": p}),
                        None => json!({}),
                    },
                ) {
                    Ok(v) if p.is_none() && v["saved"] == false => {
                        ToolResult::error("this document has never been saved: give `path` (a file inside the write root) to save it")
                    }
                    r => wrap(r),
                }
            }
        }
        "inspect" => wrap(b.call("document.inspect", json!({}))),
        // Pictures travel inside the reply (`png`), headless or through the app: no file with a
        // predictable name in the shared temporary folder.
        "render" => {
            let params = json!({"page": a.get("page").cloned().unwrap_or(json!(1)), "scale": a.get("scale").cloned().unwrap_or(json!(1.0))});
            match b.call("ui.render", params) {
                Ok(v) => png_result(&v, &json!({"width": v["width"], "height": v["height"], "pages": v["pages"]})),
                Err(e) => ToolResult::error(e),
            }
        }
        "screenshot" => match b.call("ui.screenshot", json!({})) {
            Ok(v) => png_result(&v, &json!({"width": v["width"], "height": v["height"]})),
            Err(e) => ToolResult::error(e),
        },
        "click" => wrap(b.call("ui.click", a.clone())),
        "key" => wrap(b.call("ui.key", a.clone())),
        "ui_inspect" => wrap(b.call("ui.inspect", json!({}))),
        other => ToolResult::error(format!("unknown tool `{other}`")),
    }
}
