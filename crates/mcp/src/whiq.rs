//! WHIQ: the tool layer agents call. It wraps the upstream tools (`tools.rs`) with the "no dead
//! stops" contract (`contract.rs`):
//!
//! - every result carries `structuredContent`; every error `{code, reason, next_step}`;
//! - tool names, command ids and arguments are matched forgivingly, with warnings;
//! - oversized results are trimmed with `truncated` / `continue_from`;
//! - saves never silently replace a file (`OLD_<name>` unless `overwrite: true`);
//! - `caller` names who tracked changes and comments are by, for one call;
//! - annotations say what each tool does (`readOnlyHint` only on reads, `destructiveHint` on
//!   tools that can delete or overwrite, `idempotentHint` where true);
//! - new tools: `server_status`, `job_status` (answered by the runtime while a call runs),
//!   `render` with a DPI, a page range and markup, `close`, `changes`;
//! - (item 29.8) seventeen tools for the agent (sixteen since item 63.3, import_markdown removed; thirteen since item 64, review_edit, changes and compare_documents removed — the review is the commands, as in Word); every other action is a command (`execute`, `batch`); each answer says which
//!   documents the call opened, closed, saved or changed (`documents_touched`); `open` of a Word file says what a save would drop.

use serde_json::{Map, Value, json};
use std::path::Path;
use wordcraft_engine::file_access::{Overwrite, with_overwrite};

use crate::backend::Backend;
use crate::contract::{self, ToolError, closest, code, normalise_args, trim};
use crate::tools::{self, ToolResult};

/// Limits a call works within (set from `wordcraft-cli mcp` flags).
#[derive(Clone, Debug)]
pub struct Limits {
    /// Largest total of PNG data (base64) one `render` call returns.
    pub max_image_bytes: usize,
    /// Hidden test tools (`__sleep`, `__panic`) are available (`WORDCRAFT_MCP_TEST_HOOKS=1`).
    pub test_hooks: bool,
    /// Above this much memory (resident, or the document's own estimate where the platform
    /// doesn't tell), the open document is auto-saved and closed after the call (evicted).
    pub max_memory_bytes: Option<u64>,
    /// A save over an existing file keeps it as `OLD_<name>` unless the call passes `overwrite:
    /// true`. Off (`--automation-no-old-copies`): saves replace files, a supervisor keeps backups.
    pub keep_old: bool,
}

impl Default for Limits {
    fn default() -> Self {
        // AGREED LIMIT (owner, 2026-11-28): 16 MiB of PNG in one render answer — a range stops before the page past it (continue_from), one page over it is refused with the dpi that fits — why: item 26 rule 6 — necessary because pictures travel in the answer.
        Limits { max_image_bytes: 16 * 1024 * 1024, test_hooks: false, max_memory_bytes: None, keep_old: true }
    }
}

/// What a tool does, for its annotations.
struct Ann {
    read_only: bool,
    destructive: bool,
    idempotent: bool,
}

const READ: Ann = Ann { read_only: true, destructive: false, idempotent: true };
const STATE: Ann = Ann { read_only: false, destructive: false, idempotent: true };
const CHANGES: Ann = Ann { read_only: false, destructive: true, idempotent: false };
const REPLACES: Ann = Ann { read_only: false, destructive: true, idempotent: true };

fn ann(name: &str) -> Ann {
    match name {
        "list_commands" | "inspect" | "render" | "screenshot" | "ui_inspect" | "server_status" | "job_status" | "render_preview" => READ,
        // WHIQ: reads; with `path` it writes a Markdown file (an existing one is kept as OLD_).
        "export_markdown" => STATE,
        // Stopping a call leaves the document as it was before it: asking twice is asking once.
        // Evicting auto-saves unsaved work first (nothing is lost) and leaves a blank document.
        "cancel" | "evict" => STATE,
        // WHIQ (point 144): opening reads a file into a document of its own beside the open ones — no file and no open document
        // changes — so it is a reader (a platform that counts a turn's first change by this mark took an open for making something)
        "open" => READ,
        // Starting a document makes one; closing one ends it (a close with discard loses its unsaved work).
        "new" | "close" => REPLACES,
        // Writing files: never silently over another one, but `overwrite: true` can.
        "save" => CHANGES,
        // Anything else edits the document and can delete or replace content.
        _ => CHANGES,
    }
}

/// A tool whose long answer is paged by size (`continue_from`): a reader that can be called again for the rest without effect.
/// Not `open`: a reader of a file, but a second call opens it again (WHIQ point 144).
fn pages_by_size(name: &str) -> bool {
    ann(name).read_only && name != "open"
}

/// The files a tool reads, for a supervisor that stages them (`_meta["whiq/files"]`): `read`
/// lists the arguments that name existing files the call reads; `opens` says the call opens or
/// starts the document the server works on (replacing the open one), which is the file of the
/// first `read` argument when one is given. Tools that read no file have no entry.
fn files_meta(name: &str) -> Option<Value> {
    // (item 29.8) the commands `execute` and `batch` run that read a file the call names: their parameters naming it, for a
    // supervisor that stages them (`commands`: command id → the params keys)
    if matches!(name, "execute" | "batch") {
        return Some(json!({"read": [], "opens": false, "commands": {
            "insert.picture": ["path"], "insert.textFromFile": ["path"], "styles.organizer": ["path"], "styles.copyFrom": ["path"],
            "review.compare": ["path", "original"], "review.combine": ["path", "original"], "styles.applyTheme": ["theme.logo"],
            "font.add": ["path"], "mailings.recipients": ["path"], "insert.object": ["path"], "tools.attachTemplate": ["path"],
            "tools.updateStyles": ["path"], "picture.change": ["path"]
        }}));
    }
    let (read, opens): (&[&str], bool) = match name {
        "open" | "new" => (&["path"], true),
        "render_preview" | "export_markdown" => (&["path"], false),
        _ => return None,
    };
    Some(json!({"read": read, "opens": opens}))
}

fn s(desc: &str) -> Value {
    json!({"type": "string", "description": desc})
}
fn n(desc: &str) -> Value {
    json!({"type": "number", "description": desc})
}
fn b(desc: &str) -> Value {
    json!({"type": "boolean", "description": desc})
}

/// WHIQ: tools that open or start a document: the open one stays open beside it (unless blank and
/// untouched), the new one becomes active, and the answer names its `document` handle.
pub const OPENS_DOCUMENT: &[&str] = &["open", "new"];

/// WHIQ: tools that act on no document (no `document` argument).
const NO_DOCUMENT: &[&str] = &["server_status", "job_status", "cancel", "evict", "list_commands", "screenshot", "click", "key", "ui_inspect"];

/// Arguments every tool takes.
fn common_props(name: &str) -> Vec<(&'static str, Value)> {
    let mut v = vec![
        (
            "caller",
            s(
                "Who is calling: the author of tracked changes and comments made by this call (default: --author), unless file.setAuthor set the document's author: that one holds while the document stays open",
            ),
        ),
        ("async", b("Run as a job: answer at once with a job_id; job_status gives progress and the result")),
    ];
    // WHIQ (item 26): a read-only tool pages a long answer by size (continue_from; calling it again changes nothing). Any other
    // tool's long answer is cut by structure and saved whole to a file (answer_cap): it takes no continue_from, as calling it
    // again would repeat its changes.
    if pages_by_size(name) {
        v.push(("continue_from", n("Where to resume an answer cut by size (its continue_from)")));
    } else if name == "execute" {
        // (item 29.8) a command that only reads, the change list and a check run page the same way
        v.push((
            "continue_from",
            n("Where to resume an answer cut by size (its continue_from), for a call that only reads (a command that changes nothing)"),
        ));
    }
    if !NO_DOCUMENT.contains(&name) && !OPENS_DOCUMENT.contains(&name) {
        v.push(("document", s("The document to act on: the `document` handle open / new returned (default: the active one)")));
    }
    if matches!(name, "save" | "export_markdown" | "execute" | "batch") {
        v.push(("overwrite", b("Replace an existing file at the path. Without it the existing file is kept as OLD_<name> and the response says so")));
    }
    v
}

fn def(name: &str, title: &str, desc: &str, props: Value, req: &[&str]) -> Value {
    json!({"name": name, "title": title, "description": desc, "inputSchema": {"type": "object", "properties": props, "required": req}})
}

/// The tools WHIQ adds or redefines (by name, replacing an upstream one of the same name).
fn own_tools() -> Vec<Value> {
    vec![
        def(
            "server_status",
            "Server status",
            "Memory, the open document (name, path, unsaved changes), running and finished jobs, recovered files, roots, author and version. Answered even while another call runs.",
            json!({}),
            &[],
        ),
        def(
            "job_status",
            "Job status",
            "Progress of a job (a call that took long, or opened a big file) — status, progress 0..1, stage, steps and the stages passed — and, once done, its result (or error). Results stay available after the client times out. Without job_id: every job this server knows (running and finished, newest 64): job_id, tool, status, progress, stage, elapsed time.",
            json!({"job_id": s("The job_id a call returned")}),
            &[],
        ),
        def(
            "cancel",
            "Cancel",
            "Stop the running call (or job `job_id`) at its next safe point. The document is put back as it was before the call (a batch of commands, a multi-paragraph text.insert: nothing of it stays; a PDF export writes no file); a page range being rendered answers with continue_from. The stopped call answers with code `cancelled` (job status `cancelled`, for a job). queued: true also drops the calls waiting behind it. Answered even while the call runs.",
            json!({"job_id": s("The job to stop (default: the running call)"), "queued": b("Also drop the calls waiting behind the running one (each answers `cancelled`)")}),
            &[],
        ),
        def(
            "evict",
            "Evict",
            "For a supervisor: auto-save the open document's unsaved work to a recovered file and close it (a blank document takes its place). The next call that needs it answers `evicted` with the file to reopen.",
            json!({"reason": s("Why (shown to the agent)")}),
            &[],
        ),
        def(
            "render",
            "Render page",
            "Render pages to PNG to look at the result: one page, or a range (\"2-4,7\"), at a DPI, with or without markup (tracked changes and comment balloons, as Print Markup prints them).",
            json!({
                "page": n("1-based page (default 1)"),
                "pages": s("Page range instead of one page, e.g. \"1-3,5\" or \"4-\""),
                "dpi": n("Resolution, 7.2 to 576 (default 96; 72 = one pixel per point)"),
                "scale": n("Pixels per point (overrides dpi)"),
                "markup": b("true: Print Markup (tracked changes marked up, comments in balloons beside the page); false (default): the printed page"),
            }),
            &[],
        ),
        def(
            "render_preview",
            "Render preview",
            "The document as the Preview pane shows it: one self-contained HTML page (pictures as data URIs, charts as SVG, nothing fetched) drawn by WordCraft from its document model: headings and styles, fonts, colours, lists numbered as Word numbers them, tables with merged cells, shading and borders, pictures, headers and footers on each sheet, page and section breaks as new sheets, tracked insertions and deletions marked with author and date, comments and footnotes listed, right-to-left text. A long document comes in parts (about part_size characters of text each, a table split between rows): the answer says part, parts and next_part; ask for the next part, or a window by pages or section. The page is in structuredContent.html (the text block carries the rest of the answer). With `path`, a file is drawn without opening it (part and section windows).",
            json!({
                "part": n("1-based part (default 1)"),
                "part_size": n("Characters of text a part holds (default 200000, about 60 pages); parts also end at the picture budget"),
                "pages": s("Instead of a part: the blocks that start on these printed pages, e.g. \"3-5\""),
                "section": n("Instead of a part: 1-based section"),
                "markup": b("Show tracked changes and comments (default true); false: as if every change were accepted, no comments"),
                "pictures": b("Embed pictures (default true); false: placeholders of their size"),
                "picture_budget": n("Bytes of pictures a part embeds (default 12 MB); a part ends before passing it"),
                "path": s("Draw this Word (or other) file instead of an open document, without opening it"),
            }),
            &[],
        ),
        def(
            "export_markdown",
            "Export Markdown",
            "Read the document as Markdown, in parts for any size: headings, list labels, tables (GFM, merged cells noted under the table), pictures as ![alt](picture:name WxHpt), footnotes [^1], page breaks as <!-- pagebreak -->, and with markup (default) tracked changes and comments in CriticMarkup: {++inserted++}, {--deleted--}, {==commented text==}{>>C1 Author (date): comment<<}. part_size is the characters of text a part holds (default 40000, no upper limit); the answer says part, parts and next_part. `path` reads a file without opening it (the file is never changed); `out` writes the Markdown to a .md file instead of answering with it (the whole document unless part, part_size, pages or section is given).",
            json!({
                "part": n("1-based part (default 1)"),
                "part_size": n("Characters of text a part holds (default 40000; any larger number is honoured)"),
                "pages": s("Instead of a part: the blocks that start on these printed pages, e.g. \"3-5\""),
                "section": n("Instead of a part: 1-based section"),
                "markup": b("Tracked changes and comments in CriticMarkup (default true); false: the text as if every change were accepted"),
                "path": s("A file to read (.docx, .doc, .odt, .rtf…) without opening it: the open documents and the file are untouched. Default: the open document"),
                "out": s("Write the Markdown to this .md file (inside the write root) instead of answering with it; never a document file (.docx, .dotx, .docm…) or the file being read"),
            }),
            &[],
        ),
        def(
            "close",
            "Close document",
            "Close an open document (by its `document` handle, default the active one) to free its memory; another open document (or a blank one) becomes active. A document with unsaved changes stays open unless discard: true. The other open documents are untouched.",
            json!({"discard": b("Close even with unsaved changes (they are lost). Default false")}),
            &[],
        ),
    ]
}

/// Every tool with its schema and annotations: the upstream tools (with WHIQ's fixes) and WHIQ's.
pub fn tool_definitions() -> Value {
    let own = own_tools();
    let mut out: Vec<Value> = Vec::new();
    let upstream = match tools::tool_definitions() {
        Value::Array(v) => v,
        _ => Vec::new(),
    };
    let own_names: Vec<String> = own.iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect();
    for t in upstream.into_iter().filter(|t| !own_names.iter().any(|n| Some(n.as_str()) == t["name"].as_str())) {
        out.push(t);
    }
    out.extend(own);
    for t in out.iter_mut() {
        let name = t["name"].as_str().unwrap_or("").to_string();
        let title = t["title"].as_str().unwrap_or(&name).to_string();
        if let Some(props) = t.pointer_mut("/inputSchema/properties").and_then(Value::as_object_mut) {
            for (k, v) in common_props(&name) {
                props.entry(k).or_insert(v);
            }
        }
        // (item 29.8) the command door says what it runs and how a batch fails, as GridCraft's and DeckCraft's do
        if name == "execute" {
            t["description"] = json!(EXECUTE_DESC);
            if let Some(p) = t.pointer_mut("/inputSchema/properties").and_then(Value::as_object_mut) {
                p.insert("command".into(), s("Command id from list_commands"));
                p.insert("params".into(), json!({"type": "object", "description": "Parameters (the command's params in list_commands)"}));
            }
        }
        if name == "batch" {
            t["description"] = json!(BATCH_DESC);
            if let Some(p) = t.pointer_mut("/inputSchema/properties").and_then(Value::as_object_mut) {
                if let Some(c) = p.get_mut("commands") {
                    c["description"] = json!("The commands, in order: {command, params?}");
                }
                p.insert("keepGoing".into(), b("Run the rest past a failure and keep what worked (default false)"));
            }
        }
        // `save` writes files: say so, and how existing ones are treated.
        if name == "save"
            && let Some(p) = t.pointer_mut("/inputSchema/properties").and_then(Value::as_object_mut)
        {
            p.insert("format".into(), s("\"wordml2003\" or \"flatopc\" for an .xml file"));
            p.insert("markup".into(), b("Print Markup in a PDF, PNG, HTML, Markdown or text copy (a PDF: tracked changes marked up and comments beside each page; default false)"));
        }
        let a = ann(&name);
        t["annotations"] = json!({"title": title, "readOnlyHint": a.read_only, "destructiveHint": a.destructive, "idempotentHint": a.idempotent, "openWorldHint": false});
        if let Some(files) = files_meta(&name) {
            t["_meta"] = json!({"whiq/files": files});
        }
        // (item 29.8) the calls that only read, for the platform's Plan mode and its read-only advisor
        if let Some(rw) = reads_when(&name) {
            let mut meta = t.get("_meta").cloned().unwrap_or(json!({}));
            meta["whiq/reads_when"] = rw;
            t["_meta"] = meta;
        }
        if let Some(ww) = writes_when(&name) {
            let mut meta = t.get("_meta").cloned().unwrap_or(json!({}));
            meta["whiq/writes_when"] = ww;
            t["_meta"] = meta;
        }
        // (item 29.8) the platform's own tools: the preview pane and the supervisor's memory; not lent to agents
        if PLATFORM_TOOLS.contains(&name.as_str()) {
            let mut meta = t.get("_meta").cloned().unwrap_or(json!({}));
            meta["whiq/audience"] = json!("platform");
            t["_meta"] = meta;
        }
    }
    Value::Array(out)
}

/// The parameters a routed command reads beyond the engine's own summary (the tool it replaced read them), as list_commands shows them.
pub const EXTRAS: &[(&str, &str)] = &[(
    "text.insert",
    "paragraphs?: bool (each line of `text` its own paragraph, as typed), raw?: bool (default true: inserted as written; false applies AutoFormat and AutoCorrect as typing would)",
)];

/// `more` inside the first `{…}` of a parameter summary (before its closing brace).
fn with_extra(params: &str, more: &str) -> String {
    let mut depth = 0i32;
    for (i, ch) in params.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return format!("{}, {more}{}", &params[..i], &params[i..]);
                }
            }
            _ => {}
        }
    }
    format!("{params} — also {more}")
}

/// list_commands' entries with the parameters each route adds (item 29.8: the tool a command replaced read them; list_commands
/// says so, so an agent finds them where it finds the command).
pub fn with_extras(list: &mut serde_json::Value) {
    let Some(l) = list.as_array_mut() else { return };
    for c in l.iter_mut() {
        let Some((_, more)) = EXTRAS.iter().find(|(id, _)| c.get("id").and_then(serde_json::Value::as_str) == Some(*id)) else { continue };
        let p = c.get("params").and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
        c["params"] = serde_json::json!(with_extra(&p, more));
    }
}

const EXECUTE_DESC: &str = "Run any WordCraft command by id with its params — every ribbon and menu action is a command (list_commands \
finds them and says their params). E.g. {\"command\": \"format.bold\"}, {\"command\": \"insert.table\", \"params\": {\"rows\": 3, \
\"cols\": 4}}, {\"command\": \"text.insert\", \"params\": {\"paragraphs\": [\"First\", \"Second\"]}}. A command that changes nothing \
(a find, a list) pages its answer by size (continue_from). Creating, opening, saving and closing are the tools new / open / \
save / close. For an edit no command makes, xml.read and xml.write edit the file's XML directly (checked as Word reads it, all or \
nothing, one undo step) — a command first.";

const BATCH_DESC: &str = "Run many commands in one call, in order: each item is {command, params} as for execute. One command \
failing undoes the whole batch (the document is as it was before the call) and the error says which failed (`failed_at`, `results`): \
fix it and send the batch again; with keepGoing the rest run past a failure, what worked is kept and each result says ok or its \
error. A cancel (stop) undoes the whole batch too.";

/// (item 29.8) The tools the platform calls itself, marked `_meta["whiq/audience"] = "platform"`.
pub const PLATFORM_TOOLS: [&str; 2] = ["render_preview", "evict"];

/// WHIQ: the tools that drive the desktop app's window (they work only with `--connect` to a running app).
pub const DESKTOP_ONLY: [&str; 4] = ["screenshot", "click", "key", "ui_inspect"];

/// WHIQ: the tools as `tools/list` answers them: without a desktop app attached (`has_ui` false: the headless
/// server), the desktop-only tools are not listed — hidden, not removed: their code stays, and a call to one still
/// answers that it needs the desktop app.
pub fn listed_tools(has_ui: bool) -> Value {
    match tool_definitions() {
        Value::Array(v) if !has_ui => Value::Array(v.into_iter().filter(|t| !DESKTOP_ONLY.iter().any(|n| t["name"].as_str() == Some(*n))).collect()),
        all => all,
    }
}

/// The tool `name` names, exactly; any other name is refused with the closest tools.
pub fn resolve_tool(name: &str, defs: &Value) -> Result<(String, Option<String>), ToolError> {
    let names: Vec<&str> = defs.as_array().map(|v| v.iter().filter_map(|t| t["name"].as_str()).collect()).unwrap_or_default();
    if names.contains(&name) {
        return Ok((name.to_string(), None));
    }
    // (item 64: exact names only — another spelling or an alias was read as a tool, which made a removed tool's name run another)
    let near = closest(name, names.iter().copied(), contract::CLOSEST);
    Err(ToolError::new(
        "not_found",
        format!("no tool `{name}`"),
        if near.is_empty() { "call tools/list for the tools".to_string() } else { format!("call one of: {}", near.join(", ")) },
    )
    .with("closest", json!(near)))
}

/// The JSON a tool result's first text block carries (the result itself).
fn result_json(r: &ToolResult) -> Value {
    let text = r.content.iter().find_map(|c| c.get("text").and_then(Value::as_str)).unwrap_or("");
    serde_json::from_str(text).unwrap_or_else(|_| json!({"text": text}))
}

/// An error result in the contract's shape: the error as JSON text and as structured content.
pub fn error_result(e: &ToolError, warnings: &[String]) -> Value {
    let err = e.to_json();
    let mut body = json!({"error": err});
    let mut text = e.text();
    if !warnings.is_empty() {
        body["warnings"] = json!(warnings);
        text.push_str(&format!("\nwarnings: {}", warnings.join("; ")));
    }
    // (item 26, from DeckCraft's blind review: an error is held to the answer rule too — a message can echo what was sent)
    let root = answer_root();
    let body = crate::answer_cap::cap(crate::answer_cap::listed(body, "error", root.as_deref()), "error", root.as_deref(), "");
    if body.get("result_truncated").is_some() || body.get("warnings_total").is_some() {
        text = serde_json::to_string(&body).unwrap_or_default();
    }
    json!({"content": [{"type": "text", "text": text}], "isError": true, "structuredContent": body})
}

/// The folder a cut answer's whole copy is saved in: the write root (item 29.3 — it went to the system's temp folder, where neither
/// the platform, which reads a cut answer from the engine's write root, nor an agent could reach it).
fn answer_root() -> Option<std::path::PathBuf> {
    wordcraft_engine::file_access::current().and_then(|r| r.write_root().map(Path::to_path_buf))
}

/// A successful JSON result: `v` (an object; other values under `result`) as text and as
/// structured content, with warnings and notes added.
pub fn json_result(v: Value, warnings: &[String]) -> Value {
    let root = answer_root();
    let mut obj = match v {
        Value::Object(m) => m,
        other => {
            let mut m = Map::new();
            m.insert("result".into(), other);
            m
        }
    };
    if !warnings.is_empty() {
        obj.insert("warnings".into(), json!(warnings));
    }
    // (item 26, from DeckCraft's blind review: what is added after the rules — the warnings, the renamed files — is held to them too:
    // 25 of a long list with its total and the file, and the whole answer within the rule)
    for k in ["warnings", "previous_files_renamed"] {
        if obj.get(k).and_then(Value::as_array).is_some_and(|a| a.len() > crate::answer_cap::LISTED)
            && let Value::Object(cut) = crate::answer_cap::listed(json!({ k: obj.remove(k).unwrap_or(Value::Null) }), "answer", root.as_deref())
        {
            obj.extend(cut);
        }
    }
    let v = crate::answer_cap::cap(Value::Object(obj), "answer", root.as_deref(), "");
    // (item 26: the text is the compact JSON, the size the answer rule measures; the pretty form was larger than the rule allowed)
    json!({"content": [{"type": "text", "text": serde_json::to_string(&v).unwrap_or_default()}], "isError": false, "structuredContent": v})
}

/// What a tool produced.
pub enum Out {
    Json(Value),
    /// Images (base64 PNG) and the summary that goes with them.
    Images(Vec<String>, Value),
}

fn exec(b: &mut dyn Backend, id: &str, params: Value) -> Result<Value, String> {
    b.call("engine.execute", json!({"command": id, "params": params}))
}

/// Every command id (for matching a misspelt one).
fn command_ids(b: &mut dyn Backend) -> Vec<String> {
    match b.call("engine.commands", json!({})) {
        Ok(Value::Array(v)) => v.iter().filter_map(|c| c.get("id").and_then(Value::as_str).map(str::to_string)).collect(),
        _ => Vec::new(),
    }
}

/// Run command `id`, matching a misspelt id (case, `_`/`-`) to the one it means.
fn exec_forgiving(b: &mut dyn Backend, id: &str, params: Value, _warnings: &mut Vec<String>) -> Result<Value, ToolError> {
    match exec(b, id, params.clone()) {
        // WHIQ (item 64): an id the engine does not have is refused with the closest ids; it was read as the one it most looked like
        // and THAT command ran ("command `x` read as `y`") — a removed command's name could run another command
        Err(e) if e.starts_with("unknown command") => {
            let ids = command_ids(b);
            Err(contract::classify(&e, "execute", &json!({"command": id}), &ids))
        }
        Err(e) => Err(contract::classify(&e, "execute", &json!({"command": id, "path": params.get("path")}), &[])),
        Ok(v) => Ok(v),
    }
}

/// One line of a `text.insert {paragraphs: true}`: a new paragraph (after the first) whose
/// direction comes from its first letter, then the line's text. `last` is the last command's
/// result.
fn type_paragraph(b: &mut dyn Backend, new_paragraph: bool, line: &str, last: &mut Value) -> Result<(), String> {
    if new_paragraph {
        *last = exec(b, "text.newParagraph", json!({}))?;
        if let Some(rtl) = first_strong(line) {
            exec(b, if rtl { "para.rtl" } else { "para.ltr" }, json!({"value": true}))?;
        }
    }
    if !line.is_empty() {
        *last = exec(b, "text.insert", json!({"text": line, "raw": true}))?;
    }
    Ok(())
}

/// WHIQ "Undo the call": the error of a call that failed half way. `rolled`: the document was
/// put back as it was before the call, and the error says nothing of the call was applied.
/// Either way `rolled_back` says which.
pub(crate) fn nothing_applied(e: ToolError, rolled: bool) -> ToolError {
    let e = if rolled {
        let next_step = format!("nothing of this call was applied (the document is as it was before it): {}, then send it again", e.next_step);
        ToolError { next_step, ..e }
    } else {
        e
    };
    e.with("rolled_back", json!(rolled))
}

/// WHIQ: what a tool call that panicked passes on to the runtime, which auto-saves and answers
/// it: the panic's message, and whether the document was put back as it was before the call
/// (`undone`).
pub struct Panicked {
    pub message: String,
    pub undone: bool,
}

/// The message a panic carries (a `&str` or a `String`; a [`Panicked`] passes its own on).
pub fn panic_message(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .or_else(|| p.downcast_ref::<Panicked>().map(|c| c.message.clone()))
        .unwrap_or_default()
}

/// `Some(true)` when the first letter of `text` is right-to-left, `Some(false)` left-to-right,
/// `None` without letters.
pub fn first_strong(text: &str) -> Option<bool> {
    text.chars().any(|c| c.is_alphabetic() || c == '\u{200E}' || c == '\u{200F}').then(|| wordcraft_doc::bidi::first_strong_is_rtl(text))
}

/// The pages `spec` names in a document of `total` pages (1-based, in order, no repeats).
fn page_list(spec: &str, total: usize) -> Result<Vec<usize>, ToolError> {
    wordcraft_engine::print::parse_page_range(spec, total).map(|v| v.into_iter().map(|p| p + 1).collect()).map_err(|e| {
        ToolError::new("out_of_range", format!("pages \"{spec}\": {e}"), format!("ask for pages within 1–{total}, e.g. \"1-{}\"", total.min(3)))
    })
}

/// WHIQ: the printed page count, counted holding a few pages at a time and remembered for the
/// revision (`document.layout` laid the whole document out and listed every page). A connected
/// app without the command falls back to that.
fn page_count(b: &mut dyn Backend, markup: bool) -> usize {
    if let Ok(v) = exec(b, "document.pageCount", json!({"markup": markup}))
        && let Some(n) = v.get("pages").and_then(Value::as_u64)
    {
        return (n as usize).max(1);
    }
    exec(b, "document.layout", json!({})).ok().and_then(|v| v.get("pages").and_then(Value::as_array).map(Vec::len)).unwrap_or(1).max(1)
}

/// WHIQ: trim a window the engine already started at `from` (inspect): the
/// continuation is absolute, and a window that fits but is not the last says where the next
/// one starts.
fn trim_window(v: Value, from: usize, max: usize) -> Value {
    let next_window = v.get("nextOffset").and_then(Value::as_u64);
    let mut t = trim(v, 0, max);
    if t["truncated"] == true {
        let rel = t["continue_from"].as_u64().unwrap_or(0) as usize;
        let n = from + rel;
        t["continue_from"] = json!(n);
        t["next_step"] = json!(format!("call the same tool again with continue_from: {n} for the rest"));
    } else if let Some(n) = next_window {
        t["truncated"] = json!(true);
        t["continue_from"] = json!(n);
        t["next_step"] = json!(format!("call the same tool again with continue_from: {n} for the rest"));
    }
    t
}

/// The command text.insert as the tool type_text typed (item 29.8): literally (`raw`, no AutoCorrect) unless `raw` says, and with
/// `paragraphs: true` each line a paragraph whose direction comes from its first letter.
fn insert_text(b: &mut dyn Backend, a: &Value, whole_call: bool, warnings: &mut Vec<String>) -> Result<Value, ToolError> {
    let mut p = a.clone();
    let paragraphs = p.as_object_mut().and_then(|o| o.remove("paragraphs")).and_then(|v| v.as_bool()).unwrap_or(false);
    if paragraphs {
        return type_paragraphs(b, &p, whole_call);
    }
    if p.get("raw").is_none() {
        p["raw"] = json!(true);
    }
    exec_forgiving(b, "text.insert", p, warnings)
}

/// text.insert with `paragraphs: true`: each line a new paragraph (item 29.8, was the tool type_text's). `whole_call`: the command is
/// the call (execute), and a failure or a cancel takes the paragraphs typed back; in a batch they stay, as the commands before it do.
fn type_paragraphs(b: &mut dyn Backend, a: &Value, whole_call: bool) -> Result<Value, ToolError> {
    // Each line is a new paragraph whose direction comes from its first letter (an
    // Arabic line is right to left, an English one left to right), not from the line
    // before it.
    let t = a.get("text").and_then(Value::as_str).unwrap_or("");
    let mut last = Value::Null;
    let lines = t.split('\n').count();
    // call_tool took the call's snapshot: a cancel or a failure puts the document back.
    for (i, line) in t.split('\n').enumerate() {
        progress(i as u64, lines as u64, "typing paragraphs");
        // A safe point between paragraphs: the whole call is undone.
        if wordcraft_engine::whiq_progress::cancel_requested() {
            let rolled = whole_call && b.rollback_call();
            return Err(ToolError::new(
                "cancelled",
                format!("cancelled before paragraph {} of {lines}", i + 1),
                if rolled {
                    "the document is as it was before the call (nothing was typed): call it again to type the text"
                } else {
                    "the paragraphs before it are typed; send the rest of the text to go on"
                },
            )
            .with("rolled_back", json!(rolled))
            .with("typed_paragraphs", json!(if rolled { 0 } else { i })));
        }
        if let Err(e) = type_paragraph(b, i > 0, line, &mut last) {
            // WHIQ "Undo the call": the paragraphs before it are taken back too.
            let rolled = whole_call && b.rollback_call();
            let mut e = contract::classify(&e, "execute", a, &[]);
            e.reason = format!("paragraph {} of {lines}: {}", i + 1, e.reason);
            if !rolled {
                e.next_step = format!("{}; the paragraphs before it are typed: send the rest of the text to go on", e.next_step);
            }
            return Err(nothing_applied(e, rolled).with("typed_paragraphs", json!(if rolled { 0 } else { i })));
        }
    }
    Ok(last)
}

/// The command select.text as the tool select_text selected (item 29.8): occurrence 0 refused, and the closest phrases when the text is
/// not there.
fn select_text(b: &mut dyn Backend, a: &Value) -> Result<Value, ToolError> {
    let text = a.get("text").and_then(Value::as_str).unwrap_or("");
    // (item 26: occurrence 0 is refused; it was read as 1)
    let occ = match a.get("occurrence").and_then(Value::as_u64) {
        Some(0) => {
            return Err(ToolError::new(
                "invalid_argument",
                "`occurrence` counts from 1 (the first match)",
                "give occurrence 1 for the first match, 2 for the second…",
            ));
        }
        n => n.unwrap_or(1) as usize,
    };
    // WHIQ (item 64): the near match (fuzzy, matchCase, minScore) and `story` are the engine's own: passed as they are
    if ["fuzzy", "matchCase", "minScore", "story"].iter().any(|k| a.get(*k).is_some_and(|v| !v.is_null())) {
        let mut p = a.clone();
        p["occurrence"] = json!(occ);
        return exec(b, "select.text", p).map_err(|e| contract::classify(&e, "execute", a, &[]));
    }
    match exec(b, "select.text", json!({"text": text, "occurrence": occ})) {
        Ok(v) => Ok(v),
        Err(e) if e.contains("not found") => {
            let doc =
                exec(b, "document.text", json!({})).ok().and_then(|v| v.get("text").and_then(Value::as_str).map(str::to_string)).unwrap_or_default();
            // (review of item 64: the same text in another case was selected here, its match said "exact"; a match ignoring case is
            // the engine's own, asked for with matchCase: false, and its answer says how it matched)
            let near = contract::closest_phrases(&doc, text, contract::CLOSEST);
            let list: Vec<String> = near.iter().map(|(p, _)| p.clone()).collect();
            let what = e.strip_prefix("failed: ").unwrap_or(&e).to_string();
            Err(ToolError::new(
                "not_found",
                if what.contains("as occurrence") { what } else { format!("`{text}` is not in the document") },
                if list.is_empty() {
                    "check the text with export_markdown (markup: false), or send matchCase: false (another case) or fuzzy: true (the closest phrase)"
                        .to_string()
                } else {
                    format!(
                        "select one of the closest matches: {}; or send matchCase: false (another case) or fuzzy: true (the closest phrase)",
                        list.iter().map(|p| format!("`{p}`")).collect::<Vec<_>>().join(", ")
                    )
                },
            )
            .with("closest", json!(list)))
        }
        Err(e) => Err(contract::classify(&e, "execute", a, &[])),
    }
}

/// Commands that open, make, save or close a document: their tools give and check the `document` handle (item 29.8).
const LIFECYCLE: &[(&str, &str)] = &[
    ("file.open", "open"),
    ("file.new", "new"),
    ("file.newFromTemplate", "new"),
    ("file.save", "save"),
    ("file.saveAs", "save"),
    ("file.saveTemplate", "save"),
    ("file.close", "close"),
];

/// Run one command for `execute` or a `batch` (item 29.8): a lifecycle command is refused naming its tool; text.insert and
/// select.text do what the tools they replaced did; any other runs as it is.
fn command(b: &mut dyn Backend, id: &str, params: Value, whole_call: bool, warnings: &mut Vec<String>) -> Result<Value, ToolError> {
    if let Some((_, tool)) = LIFECYCLE.iter().find(|(c, _)| c.eq_ignore_ascii_case(id)) {
        let why = match *tool {
            "open" => "it gives the document's handle and says what a save would drop",
            "save" => "the Word formats save the document, any other writes a copy; each answer says what was saved",
            "close" => "it closes a document by its handle",
            _ => "it gives the new document's handle",
        };
        return Err(ToolError::new("invalid_argument", format!("`{id}` is the tool `{tool}`"), format!("call {tool}: {why}")));
    }
    // WHIQ (item 64, rule A): a parameter the command does not read is refused in words, naming it and what the command takes (it
    // was dropped without a word, or with a note on the two commands below). What it takes: its description's names, with what this
    // layer reads on top (text.insert's `raw` and `paragraphs`).
    let extra: &[&str] = match id.to_ascii_lowercase().as_str() {
        "text.insert" => &["raw", "paragraphs"],
        _ => &[],
    };
    if let (Some(obj), Some(mut keys)) = (params.as_object(), registry().param_keys(id)) {
        keys.extend(extra.iter().map(|k| k.to_string()));
        if let Some(k) = obj.keys().find(|k| !keys.iter().any(|x| x == *k)) {
            let takes = if keys.is_empty() { "no parameters".to_string() } else { keys.join(", ") };
            return Err(ToolError::new(
                "invalid_argument",
                format!("`{k}` is not read by `{id}` (it takes {takes}); nothing was done"),
                format!("list_commands with query \"{id}\" gives its parameters; fix them and call again"),
            ));
        }
    }
    // (review of item 64) a comparison shown in a new document, or of another original, is a new document: the open one stays as it
    // is under its handle (it was replaced by the comparison, unsaved work and all), and the result gets a handle of its own
    if (id.eq_ignore_ascii_case("review.compare") || id.eq_ignore_ascii_case("review.combine"))
        && (params.get("original").is_some_and(|x| !x.is_null()) || matches!(params.get("showIn").and_then(Value::as_str), Some("revised" | "new")))
    {
        if !b.copy_slot() {
            return Err(ToolError::new(
                "invalid_argument",
                "a comparison shown in a new document needs a server that keeps several documents open; this one would replace the open document",
                "compare with showIn \"original\" (the changes marked in the open document), or save the open document first",
            ));
        }
        let r = exec_forgiving(b, id, params, warnings);
        b.end_open(r.is_ok());
        return r;
    }
    if matches!(id.to_ascii_lowercase().as_str(), "text.insert" | "select.text")
        && let Some(o) = params.get("occurrence").filter(|o| !o.is_u64())
    {
        return Err(ToolError::new(
            "invalid_argument",
            format!("`occurrence` takes a whole number from 1 (got {o})"),
            "send it without quotes: occurrence 1 for the first match, 2 for the second…",
        ));
    }
    match id.to_ascii_lowercase().as_str() {
        "text.insert" => insert_text(b, &params, whole_call, warnings),
        "select.text" => select_text(b, &params),
        _ => exec_forgiving(b, id, params, warnings),
    }
}

/// The engine's commands, read once (their parameter descriptions check an agent's parameters, item 64).
fn registry() -> &'static wordcraft_engine::Registry {
    static R: std::sync::OnceLock<wordcraft_engine::Registry> = std::sync::OnceLock::new();
    R.get_or_init(wordcraft_engine::cmd::registry)
}

/// Whether command `id` changes nothing (the engine's `mutates` flag), from the command list read once.
fn reads_only(id: &str) -> bool {
    READ_COMMANDS.iter().any(|c| c.eq_ignore_ascii_case(id))
}

/// (item 29.8, point 162) The commands that only read: they change neither the document nor a file — the reads (find, text, counts,
/// lists, inspections, checks) and the moves of the caret and the selection, as Word's own reading and navigation are. Read in each
/// command's code, not from the engine's `mutates` flag: that one is also false on undo, styles.apply, file.saveAs, view settings
/// the document keeps, and other commands that change the document or write a file. `document.markdown` reads only without `out`
/// (the `params.out` rule below).
pub const READ_COMMANDS: &[&str] = &[
    // reads
    "document.text", "document.inspect", "document.paragraph", "document.selection", "document.layout", "document.pageCount",
    "document.preview", "document.markdown", "review.changeReport", "xml.read", "edit.find", "edit.findNext", "edit.findPrevious",
    "edit.advancedFind", "edit.undoHistory", "edit.clipboardItems", "format.state", "styles.list", "styles.inspect", "list.get",
    "font.list", "equation.get", "layout.section", "review.wordCount", "review.issues", "review.suggestions", "review.thesaurus",
    "review.spelling", "file.info", "file.compatibility", "file.accessibility", "view.state", "outline.state", "link.targets",
    "fields.selected", "mailings.checkErrors", "readAloud.status", "developer.control", "design.themes", "tools.search",
    // moves of the caret and the selection
    "caret.left", "caret.right", "caret.up", "caret.down", "caret.wordLeft", "caret.wordRight", "caret.home", "caret.end",
    "caret.paraUp", "caret.paraDown", "caret.docStart", "caret.docEnd", "caret.pageUp", "caret.pageDown", "caret.set",
    "caret.pastCitation", "select.all", "select.range", "select.word", "select.sentence", "select.paragraph", "select.dragUnit",
    "select.line", "select.text", "select.collapse", "select.column", "select.similar", "select.extend", "select.addObject",
    "select.objects", "edit.goto", "edit.goBack", "edit.copy", "table.selectTable", "table.selectRow", "table.selectColumn",
    "table.selectCell", "table.selectAt", "outline.selectSubtree", "review.nextComment", "review.previousComment",
    "review.nextChange", "review.previousChange", "references.nextFootnote", "fields.next", "fields.previous", "hf.next",
    "hf.previous",
];

/// (item 29.8) `_meta["whiq/reads_when"]`: the values of an argument with which a call only reads (every value at the path one of
/// them; `null`: the argument left out). The platform lets a planning chat and its read-only advisor make such a call.
fn reads_when(name: &str) -> Option<Value> {
    match name {
        "execute" => Some(json!({"command": READ_COMMANDS, "params.out": [null]})),
        "batch" => Some(json!({"commands[].command": READ_COMMANDS, "commands[].params.out": [null]})),
        _ => None,
    }
}

/// (point 162) `_meta["whiq/writes_when"]`: the arguments that, set, make a call of a tool that otherwise only reads change something.
/// A close without `discard` loses nothing (a document with unsaved changes is refused, or its work kept in a recovered file), as
/// closing a document in Word that was only read; `discard: true` drops the unsaved changes.
fn writes_when(name: &str) -> Option<Value> {
    match name {
        "close" => Some(json!(["discard"])),
        _ => None,
    }
}

/// The extension of `path`, lower case.
fn ext_of(path: &str) -> String {
    Path::new(path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// (item 29.8, owner D2 A) What a save would drop from the Word file at `path` (it is opened and saved in memory; the open document
/// and the file are untouched): None when nothing would. Only Word packages are checked.
fn would_drop(path: &str, bytes: &[u8]) -> Result<Option<Value>, String> {
    // a file that is not a package (text named .docx, read as text) has no parts to keep
    if !bytes.starts_with(b"PK\x03\x04") {
        return Ok(None);
    }
    let (report, _) = wordcraft_docx::roundtrip::check(bytes, path).map_err(|e| format!("{path}: {e}"))?;
    if report.lossless() {
        return Ok(None);
    }
    let v: Value = serde_json::from_str(&report.to_json()).unwrap_or(json!({}));
    Ok(Some(v["problems"].clone()))
}

/// Run one tool (by its resolved name) on normalised arguments.
fn run(b: &mut dyn Backend, name: &str, a: &Value, limits: &Limits, warnings: &mut Vec<String>) -> Result<Out, ToolError> {
    let st = |k: &str| a.get(k).and_then(Value::as_str);
    match name {
        "render" => {
            let scale = match (a.get("scale").and_then(Value::as_f64), a.get("dpi").and_then(Value::as_f64)) {
                (Some(s), _) => s,
                (None, Some(d)) => d / 72.0,
                (None, None) => 96.0 / 72.0,
            };
            // AGREED LIMIT (owner, 2026-11-28): 7.2 to 576 dpi (scale 0.1 to 8) — said in the argument's description, refused outside it —
            // why: item 26 rule 6, "Necessary limits - agreed" (classified in item 76) — 576 dpi keeps Word's largest page (22 in) within
            // the 16,000 pixels a side the renderer draws (render MAX_SIDE); below 7 dpi a page is no longer readable.
            if !scale.is_finite() || !(0.1..=8.0).contains(&scale) {
                return Err(ToolError::new(
                    "invalid_argument",
                    format!("resolution {} dpi is outside 7.2–576 dpi", (scale * 720.0).round() / 10.0),
                    "ask for a dpi between 7.2 and 576 (96 is screen size)",
                ));
            }
            let total = page_count(b, a.get("markup").and_then(Value::as_bool).unwrap_or(false));
            let pages = match (st("pages"), a.get("page").and_then(Value::as_u64)) {
                (Some(spec), _) => page_list(spec, total)?,
                (None, Some(p)) => vec![p.max(1) as usize],
                (None, None) => vec![1],
            };
            let from = a.get("continue_from").and_then(Value::as_u64).map(|n| n as usize);
            // The printed page by default (no spelling marks or editing view furniture).
            let markup = Some(a.get("markup").and_then(Value::as_bool).unwrap_or(false));
            let mut images = Vec::new();
            let mut info = Vec::new();
            let mut used = 0usize;
            let mut next = None;
            let todo: Vec<usize> = pages.iter().copied().filter(|p| from.is_none_or(|f| *p >= f)).collect();
            for (k, &p) in todo.iter().enumerate() {
                // A safe point between pages: what is rendered so far stays out of the answer.
                progress(k as u64, todo.len() as u64, "rendering pages");
                if wordcraft_engine::whiq_progress::cancel_requested() {
                    return Err(ToolError::new(
                        "cancelled",
                        format!("cancelled before page {p} ({k} of {} rendered)", todo.len()),
                        format!("call render again with continue_from: {p} to go on"),
                    )
                    .with("continue_from", json!(p)));
                }
                if p > total {
                    return Err(ToolError::new(
                        "out_of_range",
                        format!("no page {p}: the document has {total}"),
                        format!("ask for a page within 1–{total}"),
                    )
                    .with("pages", json!(total)));
                }
                let mut params = json!({"page": p, "scale": scale});
                if let Some(m) = markup {
                    params["markup"] = json!(m);
                }
                let v = b.call("ui.render", params).map_err(|e| contract::classify(&e, "render", a, &[]))?;
                let png = v.get("png").and_then(Value::as_str).unwrap_or("").to_string();
                if png.is_empty() {
                    return Err(ToolError::new("failed", "the reply carried no picture", "retry, or render another page"));
                }
                if used + png.len() > limits.max_image_bytes {
                    if images.is_empty() {
                        let fit = (scale * ((limits.max_image_bytes as f64 / png.len() as f64).sqrt()) * 72.0 * 0.9).floor();
                        return Err(ToolError::new(
                            "too_large",
                            format!(
                                "page {p} at {:.0} dpi is {} bytes of PNG, over the {}-byte limit",
                                scale * 72.0,
                                png.len(),
                                limits.max_image_bytes
                            ),
                            format!("ask for dpi {fit:.0} or lower"),
                        )
                        .with("max_dpi", json!(fit)));
                    }
                    next = Some(p);
                    break;
                }
                used += png.len();
                info.push(json!({"page": p, "width": v["width"], "height": v["height"]}));
                images.push(png);
            }
            let mut summary = json!({"pages": info, "total_pages": total, "dpi": (scale * 72.0).round(), "markup": markup});
            if let (Some(first), true) = (info.first(), info.len() == 1) {
                summary["width"] = first["width"].clone();
                summary["height"] = first["height"].clone();
            }
            if let Some(nx) = next {
                summary["truncated"] = json!(true);
                summary["continue_from"] = json!(nx);
                summary["next_step"] = json!(format!("call render again with the same pages and continue_from: {nx}"));
            }
            Ok(Out::Images(images, summary))
        }
        "inspect" => {
            // WHIQ: the engine reads a window of blocks from `continue_from` (every block is
            // reachable; nothing is laid out to count the pages).
            let from = a.get("continue_from").or_else(|| a.get("offset")).and_then(Value::as_u64).unwrap_or(0);
            // AGREED LIMIT (owner, 2026-11-28): 2,000 blocks a window of inspect — the answer continues with continue_from — why: item 26 rule 5 — arbitrary by agreement (the window one call lays out).
            let mut p = json!({"offset": from, "limit": 2000});
            if let Some(t) = a.get("text").and_then(Value::as_bool) {
                p["text"] = json!(t);
            }
            b.call("document.inspect", p).map(Out::Json).map_err(|e| contract::classify(&e, "inspect", a, &[]))
        }
        "render_preview" | "export_markdown" => {
            // WHIQ: the Preview pane's page / the agent's Markdown, drawn by the engine.
            let preview = name == "render_preview";
            let mut p = json!({});
            for (from, to) in [
                ("part", "part"),
                ("part_size", "partSize"),
                ("pages", "pages"),
                ("section", "section"),
                ("markup", "markup"),
                ("pictures", "pictures"),
                ("picture_budget", "pictureBudget"),
            ] {
                if let Some(v) = a.get(from).filter(|v| !v.is_null()) {
                    p[to] = v.clone();
                }
            }
            let command = if preview { "document.preview" } else { "document.markdown" };
            // `path` is a file to read without opening it (both tools); `out` the Markdown file
            // to write (export_markdown).
            let file = st("path").map(str::trim).filter(|x| !x.is_empty());
            if !preview && let Some(out) = st("out") {
                p["out"] = json!(out);
            }
            progress(0, 1, if preview { "drawing the preview" } else { "reading as Markdown" });
            let r = match file {
                Some(path) => preview_file(path, command, &p),
                None => exec(b, command, p),
            };
            r.map(|v| Out::Json(preview_shape(v))).map_err(|e| preview_error(&e, name, a))
        }
        // a PDF: every page or `pages`, with or without markup (as export_pdf wrote it; the document stays on its file)
        "save" if ext_of(st("path").unwrap_or("")) == "pdf" => {
            let path = st("path").unwrap_or("");
            let mut p = json!({"path": path, "markup": a.get("markup").and_then(Value::as_bool).unwrap_or(false)});
            if let Some(spec) = st("pages") {
                // Checked first, for an answer in the contract's terms.
                page_list(spec, page_count(b, a.get("markup").and_then(Value::as_bool).unwrap_or(false)))?;
                p["pages"] = json!(spec);
            }
            exec(b, "file.printPdf", p).map(Out::Json).map_err(|e| contract::classify(&e, "save", a, &[]))
        }
        "close" if b.has_handles() => {
            let discard = a.get("discard").and_then(Value::as_bool).unwrap_or(false);
            let (closed, active) = b.close_active(discard).map_err(|e| {
                ToolError::new(
                    code::FAILED,
                    e,
                    "save {\"document\": …} first (or pass discard: true to lose the changes); server_status lists the open documents",
                )
            })?;
            Ok(Out::Json(json!({"closed": true, "document": closed, "active_document": active})))
        }
        "close" => {
            let mut out = json!({"closed": true});
            if !a.get("discard").and_then(Value::as_bool).unwrap_or(false)
                && let Some(snap) = b.snapshot().filter(|s| s.dirty)
            {
                let dir = crate::recover::recovery_dir(wordcraft_engine::file_access::current().as_deref().and_then(|r| r.write_root()), Some(&snap));
                let path = crate::recover::autosave(&snap, &dir, "closed with unsaved changes").map_err(|e| {
                    ToolError::new("failed", format!("could not keep the unsaved changes: {e}"), "save first, or close with discard: true")
                })?;
                crate::recover::clear_marker(&dir);
                out["recovered_path"] = json!(path.to_string_lossy());
                warnings.push(format!("the unsaved changes were kept in {} (open on it to continue)", path.display()));
            }
            exec(b, "file.new", json!({"template": "blank"})).map_err(|e| contract::classify(&e, "close", a, &[]))?;
            Ok(Out::Json(out))
        }
        "execute" => {
            let Some(c) = st("command") else {
                return Err(ToolError::new("invalid_argument", "missing `command`", "pass {\"command\": \"<id>\", \"params\": {…}}"));
            };
            command(b, c, a.get("params").cloned().filter(|p| !p.is_null()).unwrap_or(json!({})), true, warnings).map(Out::Json)
        }
        "batch" => {
            let keep = a.get("keepGoing").and_then(Value::as_bool).unwrap_or(false);
            let list = a.get("commands").and_then(Value::as_array).cloned().unwrap_or_default();
            let total = list.len();
            let mut out = Vec::new();
            // WHIQ parity pass: a cancelled call leaves the document as it was before the call
            // (call_tool took its snapshot). WHIQ (item 64.4, owner 2026-12-10): a failed command undoes the whole batch too, unless
            // keepGoing, as GridCraft's batch does — a review sent as one batch lands whole or not at all, as review_edit did.
            // WHIQ (item 78): a command is named by its index in `commands`, as `failed_at` / `stopped_at` give it (it said "command 9"
            // for failed_at 8)
            for (i, c) in list.into_iter().enumerate() {
                progress(i as u64, total as u64, "batch commands");
                let id = c.get("command").and_then(Value::as_str).unwrap_or("").to_string();
                // A safe point between commands: the whole batch is undone.
                if wordcraft_engine::whiq_progress::cancel_requested() {
                    let rolled = b.rollback_call();
                    return Err(ToolError::new(
                        "cancelled",
                        format!("cancelled before commands[{i}] (`{id}`, counted from 0 of {total})"),
                        if rolled {
                            "the document is as it was before the batch (nothing of it stays): send the batch again to do it"
                        } else {
                            "the commands before it ran (see results); send the rest as a new batch to go on"
                        },
                    )
                    .with("results", json!(out))
                    .with("rolled_back", json!(rolled))
                    .with("stopped_at", json!(i)));
                }
                match command(b, &id, c.get("params").cloned().filter(|p| !p.is_null()).unwrap_or(json!({})), false, warnings) {
                    Ok(v) => out.push(json!({"command": id, "ok": true, "result": v})),
                    Err(e) => {
                        out.push(json!({"command": id, "ok": false, "error": e.to_json()}));
                        if !keep {
                            let rolled = b.rollback_call();
                            return Err(ToolError::new(
                                e.code,
                                format!("commands[{i}] (`{id}`, counted from 0 of {total}) failed: {}", e.reason),
                                if rolled {
                                    format!("{}; nothing of the batch was kept (the document is as it was before it): fix that command and send the batch again, or pass keepGoing: true to run the rest past a failure", e.next_step)
                                } else {
                                    format!("{}; the commands before it ran (see results); pass keepGoing: true to run the rest anyway", e.next_step)
                                },
                            )
                            .with("results", json!(out))
                            .with("rolled_back", json!(rolled))
                            .with("failed_at", json!(i)));
                        }
                    }
                }
            }
            Ok(Out::Json(json!({"results": out, "ran": total})))
        }
        "__sleep" if limits.test_hooks => {
            let ms = a.get("ms").and_then(Value::as_u64).unwrap_or(1000).min(120_000);
            std::thread::sleep(std::time::Duration::from_millis(ms));
            Ok(Out::Json(json!({"slept_ms": ms})))
        }
        "__panic" if limits.test_hooks => {
            // Half a call first (`text`, typed), so the contract test sees it taken back.
            if let Some(t) = st("text") {
                exec(b, "text.insert", json!({"text": t, "raw": true})).map_err(|e| contract::classify(&e, "__panic", a, &[]))?;
            }
            test_panic()
        }
        _ => {
            // The upstream tool, its result mapped into the contract's shape.
            let r = tools::call_tool(b, name, a);
            if r.is_error {
                let text = r.content.iter().find_map(|c| c.get("text").and_then(Value::as_str)).unwrap_or("failed").to_string();
                let ids = if text.starts_with("unknown command") { command_ids(b) } else { Vec::new() };
                return Err(contract::classify(&text, name, a, &ids));
            }
            if let Some(img) = r.content.iter().find(|c| c["type"] == "image") {
                let info = r
                    .content
                    .iter()
                    .find_map(|c| c.get("text").and_then(Value::as_str))
                    .and_then(|t| serde_json::from_str(t).ok())
                    .unwrap_or(json!({}));
                return Ok(Out::Images(vec![img["data"].as_str().unwrap_or("").to_string()], info));
            }
            Ok(Out::Json(result_json(&r)))
        }
    }
}

/// The running call is at step `done` of `total` of `phase` (for `job_status`, `server_status`
/// and progress notifications).
fn progress(done: u64, total: u64, phase: &str) {
    wordcraft_engine::whiq_progress::report(done, total, phase);
}

/// A document's file as an answer names it: absolute (as the platform's staging paths are).
fn abs_path(p: &str) -> String {
    std::path::absolute(p).map(|a| a.to_string_lossy().into_owned()).unwrap_or_else(|_| p.to_string())
}

/// (item 29.8) What a call did to the open documents, from their states before and after it: `{opened: [{document, path}], closed, saved: [{document,
/// path}], changed}`, each only when not empty; None when nothing. A handle another document took (an open into the blank one) is
/// opened. An opened document carries its file (none for a new or imported one).
fn touched(before: &[crate::backend::DocState], after: &[crate::backend::DocState]) -> Option<Value> {
    let (mut opened, mut closed, mut saved, mut changed) = (vec![], vec![], vec![], vec![]);
    for d in after {
        match before.iter().find(|o| o.handle == d.handle) {
            Some(o) if o.identity == d.identity => {
                if d.saves > o.saves {
                    saved.push(json!({"document": d.handle, "path": d.path}));
                }
                if d.revision != o.revision {
                    changed.push(json!(d.handle));
                }
            }
            _ => opened.push(json!({"document": d.handle, "path": d.path.as_deref().map(abs_path)})),
        }
    }
    for o in before {
        if !after.iter().any(|d| d.handle == o.handle) {
            closed.push(json!(o.handle));
        }
    }
    let mut v = Map::new();
    for (k, l) in [("opened", opened), ("closed", closed), ("saved", saved), ("changed", changed)] {
        if !l.is_empty() {
            v.insert(k.into(), Value::Array(l));
        }
    }
    (!v.is_empty()).then_some(Value::Object(v))
}

/// Call tool `name` with arguments `a` on `b`: the full contract pipeline. Returns the MCP
/// `tools/call` result.
pub fn call_tool(b: &mut dyn Backend, name: &str, a: &Value, limits: &Limits) -> Value {
    let hidden = limits.test_hooks && matches!(name, "__sleep" | "__panic");
    let defs = tool_definitions();
    let (name, mut warnings) = if hidden {
        (name.to_string(), Vec::new())
    } else {
        match resolve_tool(name, &defs) {
            Ok((n, w)) => (n, w.into_iter().collect::<Vec<_>>()),
            Err(e) => return error_result(&e, &[]),
        }
    };
    let schema = defs.as_array().and_then(|v| v.iter().find(|t| t["name"] == name.as_str())).map(|t| t["inputSchema"].clone()).unwrap_or(json!({}));
    let (args, w) = if hidden {
        (a.clone(), Vec::new())
    } else {
        match normalise_args(a, &schema) {
            Ok(x) => x,
            Err(e) => return error_result(&e, &warnings),
        }
    };
    warnings.extend(w);
    // WHIQ: `document` names the document a call acts on; the active one comes back after it.
    let target = args.get("document").and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_u64().map(|n| format!("doc-{n}"))));
    let mut restore = None;
    if let Some(h) = &target {
        let before = b.active_document();
        match b.select_document(h) {
            Ok(()) => restore = before,
            Err(_) if !b.has_handles() => {
                let e = ToolError::new(
                    code::NOT_AVAILABLE,
                    "document handles exist in the headless server only",
                    "leave out `document`: the call acts on the app's open document",
                );
                return error_result(&e, &warnings);
            }
            Err(open) => {
                let e = ToolError::new(
                    code::NOT_FOUND,
                    format!("no open document has the handle `{h}` (closed, evicted or never opened)"),
                    "use a handle from server_status `documents`, or open the file again with open",
                )
                .with("closest", json!(closest(h, open.iter().map(String::as_str), contract::CLOSEST)))
                .with("open_documents", json!(open));
                return error_result(&e, &warnings);
            }
        }
    }
    // (item 29.8) the documents as they are before the call, for the answer's documents_touched
    let docs_before = b.doc_states();
    let active_before = b.active_document();
    // Before the caller's name is set: a new document starts with the server's own author (never an author the agent set for
    // another document, ledger point 118).
    let opens = OPENS_DOCUMENT.contains(&name.as_str());
    if opens {
        b.open_slot();
    }
    // WHIQ "Undo the call": the document as it is before this call (after the open slot and the
    // `document` switch), so a call that fails half way, is cancelled or panics puts it back.
    b.begin_call();
    // (item 26: what a reader leaves out of a file at one of its limits is noted; a note of an earlier call is not this one's)
    let _ = wordcraft_engine::doc::notes::take();
    // Who is calling: their name on tracked changes and comments made by this call — unless the agent set this document's author
    // (file.setAuthor): that one holds until it sets another (ledger point 118, owner 2026-12-23: "if the agent sets the author it
    // holds, but the default if the agent doesn't touch it is the user's name").
    let caller = args.get("caller").and_then(Value::as_str).map(str::trim).filter(|c| !c.is_empty()).map(str::to_string);
    let (author_doc, chosen) = (b.active_document(), b.author_chosen());
    // the author as the call found it: put back after the call, and after a call that failed (a batch that is undone keeps nothing,
    // its file.setAuthor too: the author is not part of the document it puts back)
    let before = b.author();
    let mut applied = caller.clone().filter(|_| !chosen);
    if let Some(c) = applied.clone()
        && let Err(e) = exec(b, "file.setAuthor", json!({"name": c}))
    {
        warnings.push(format!("caller `{c}` not used: {e}"));
        applied = None;
    }
    // A save names its author as the document's creator when it has none (as every craft app
    // does); the last modifier is stamped by the save itself.
    let mut stamped = false;
    // (ledger point 121) a copy (.pdf, .png, .html, .md, .tex, .txt — the save tool's own list) is not the document saved: nothing
    // of the document is stamped for it, as Word's export and Save a Copy; without `path` the document is saved where it is
    let document_format =
        |p: Option<&str>| p.is_none_or(|p| matches!(ext_of(p).as_str(), "docx" | "docm" | "dotx" | "dotm" | "odt" | "rtf" | "json" | "xml"));
    let saves = (name == "save" && document_format(args.get("path").and_then(Value::as_str)))
        || (name == "execute"
            && args.get("command").and_then(Value::as_str).is_some_and(|c| c.to_ascii_lowercase().starts_with("file.save"))
            && document_format(args.get("params").and_then(|p| p.get("path")).and_then(Value::as_str)));
    if saves
        && let Some(who) = applied.clone().or_else(|| b.author()).filter(|a| !a.trim().is_empty() && a != "WordCraft User")
        // read, never through file.properties (an edit: it left a PDF export with "unsaved changes", ledger point 121); a creator
        // that could not be read is not taken for none
        && b.creator().or_else(|| exec(b, "file.info", json!({})).ok().and_then(|i| i["properties"]["creator"].as_str().map(str::to_string))).is_some_and(|c| c.trim().is_empty())
    {
        stamped = exec(b, "file.properties", json!({"author": who})).is_ok();
    }
    let policy =
        if !limits.keep_old || args.get("overwrite").and_then(Value::as_bool) == Some(true) { Overwrite::Replace } else { Overwrite::KeepOld };
    // Every call reports at least what it is doing (tools with steps count them).
    if wordcraft_engine::whiq_progress::current().is_none() {
        wordcraft_engine::whiq_progress::phase(&name);
    }
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| with_overwrite(policy, || run(b, &name, &args, limits, &mut warnings))));
    // WHIQ "Undo the call": a call that panicked half way, or a save that failed after its
    // creator was stamped, leaves nothing behind: the document is as it was before the call.
    let failed = !matches!(ran, Ok((Ok(_), _)));
    let undone = (ran.is_err() || (stamped && failed)) && b.rollback_call();
    if opens {
        b.end_open(!failed);
    }
    b.end_call();
    // (ledger point 118) a command of this call set the document's author: it is the agent's, and holds; set back to the caller's
    // name, the caller's name is the default again. Anything else puts back the author the call found, on the document it found
    // (a close leaves another document active: that one keeps its own).
    // (what the engine kept: a name it refused, inside a batch that went on, set nothing)
    let set_to = (!failed).then(|| agent_author(&name, &args)).flatten().filter(|n| b.author().is_none_or(|a| a.trim() == n));
    match set_to {
        Some(n) if caller.as_deref().is_none_or(|c| c != n) => b.choose_author(true),
        Some(_) => b.choose_author(false),
        None if failed || applied.is_some() => {
            if let Some(prev) = before.clone() {
                let now = b.active_document();
                if now == author_doc {
                    let _ = exec(b, "file.setAuthor", json!({"name": prev}));
                } else if let Some(h) = &author_doc
                    && b.select_document(h).is_ok()
                {
                    let _ = exec(b, "file.setAuthor", json!({"name": prev}));
                    if let Some(n) = &now {
                        let _ = b.select_document(n);
                    }
                }
            }
        }
        None => {}
    }
    if let Some(prev) = restore.filter(|_| !opens && name != "close") {
        // The document active before comes back (when it is still open).
        let _ = b.select_document(&prev);
    }
    // A panic goes on to the runtime (which auto-saves and answers it), saying whether the
    // document was put back.
    let (mut out, kept) = match ran {
        Ok(r) => r,
        Err(p) => std::panic::resume_unwind(Box::new(Panicked { message: panic_message(p.as_ref()), undone })),
    };
    if undone {
        out = out.map_err(|e| nothing_applied(e, true));
    }
    if opens && let (Ok(Out::Json(v)), Some(h)) = (&mut out, b.active_document()) {
        if !v.is_object() {
            *v = json!({"result": v.take()});
        }
        v["document"] = json!(h);
    }
    // (item 29.8, owner D2 A) the open of a Word file says what a save would drop, before anything is edited; nothing when nothing
    if name == "open"
        && let (Ok(Out::Json(v)), Some(path)) = (&mut out, args.get("path").and_then(Value::as_str))
        && matches!(ext_of(path).as_str(), "docx" | "docm" | "dotx" | "dotm")
    {
        match wordcraft_engine::io::read_file(path) {
            Err(e) => v["save_check"] = json!(format!("what a save would drop could not be checked: {e}")),
            Ok(bytes) => {
                // (item 30, owner: "a damaged Word file opens with a warning") a main part that is not well formed opens as far
                // as it reads
                let damaged = wordcraft_docx::main_part_damage(&bytes);
                if let Some(why) = &damaged {
                    v["damaged"] = json!(format!(
                        "the file's main text part is damaged ({why}): the text before the damage opened, the text after it did not, and a save writes only what opened"
                    ));
                }
                let drops = match would_drop(path, &bytes) {
                    Ok(d) => d,
                    Err(e) => {
                        v["save_check"] = json!(format!("what a save would drop could not be checked: {e}"));
                        None
                    }
                };
                let drops = drops.is_some_and(|problems| {
                    v["would_drop"] = problems;
                    true
                });
                let step = match (damaged.is_some(), drops) {
                    (true, true) => Some(
                        "tell the user the file is damaged, that only the text before the damage opened, and that a save would also drop what would_drop lists; keep the original file",
                    ),
                    (true, false) => {
                        Some("tell the user the file is damaged and that only the text before the damage opened; keep the original file")
                    }
                    (false, true) => Some("a save would drop what would_drop lists: tell the user before editing, or keep the original file"),
                    (false, false) => None,
                };
                if let Some(step) = step {
                    v["next_step"] = json!(step);
                }
            }
        }
    }
    // (item 29.8) which documents the call opened, closed, saved or changed: the platform tracks them from this, not from a name
    // (a close leaves a blank document in the closed one's place, as Word keeps a window: it is no document of the caller's, and is
    // not said as opened, so a supervisor sees the engine hold nothing)
    // `active`: the document active after the call when it is another than before (the one a call without `document` acts on next)
    // (a document opened in the place of the one before it under the same handle — `new` over the blank — is a change of it too)
    let touched_raw = touched(&docs_before, &b.doc_states());
    let opened = |a: &str| touched_raw.as_ref().and_then(|t| t["opened"].as_array()).is_some_and(|o| o.iter().any(|d| d["document"] == a));
    let active_after = b.active_document().filter(|a| active_before.as_deref() != Some(a.as_str()) || opened(a));
    let touched_now = touched_raw.clone().or_else(|| active_after.as_ref().map(|_| json!({}))).and_then(|mut t| {
        if let Some(a) = &active_after {
            t["active"] = json!(a);
        }
        // (the blank is said neither as opened nor as active; another document of the caller's that is active now is)
        if name == "close"
            && let Some(o) = t.as_object_mut()
            && let Some(blank) = o.remove("opened")
            && blank.as_array().is_some_and(|b| b.iter().any(|d| d["document"] == o.get("active").cloned().unwrap_or_default()))
        {
            o.remove("active");
        }
        (t.as_object().is_some_and(|o| !o.is_empty())).then_some(t)
    });
    if let Some(t) = touched_now.clone() {
        match &mut out {
            Ok(Out::Json(v)) => {
                if !v.is_object() {
                    *v = json!({"result": v.take()});
                }
                v["documents_touched"] = t;
            }
            Ok(Out::Images(_, summary)) => summary["documents_touched"] = t,
            Err(_) => {}
        }
    }
    // WHIQ (item 78): the rename is said once, in `notice`, with the list beside it (a warning said it a third time)
    let kept_json: Vec<Value> = kept.iter().map(|(dest, old)| json!({"path": dest.to_string_lossy(), "previous": old.to_string_lossy()})).collect();
    let notice = (!kept_json.is_empty()).then(|| {
        format!(
            "an existing file was kept: {} (pass overwrite: true to replace instead)",
            kept_json.iter().filter_map(|k| k["previous"].as_str()).collect::<Vec<_>>().join(", ")
        )
    });
    // WHIQ (item 26): the answer-size rule, the platform's (answer_cap). A read-only tool pages by size under it; any other tool's
    // answer has each list over 25 cut with its count (the list rule) and, over the rule, is cut by structure, the whole answer
    // saved in the write root.
    warnings.extend(wordcraft_engine::doc::notes::take());
    let max = crate::answer_cap::MAX_ANSWER_CHARS;
    // (item 29.8) a call that only reads pages a long answer by size, as the read tools the commands replaced did (get_text,
    // list_changes, find_anchor): a command that changes nothing
    let read_only = pages_by_size(&name)
        || (name == "execute" && args.get("command").and_then(Value::as_str).is_some_and(reads_only) && args.pointer("/params/out").is_none_or(Value::is_null));
    let from = if read_only { args.get("continue_from").and_then(Value::as_u64).unwrap_or(0) as usize } else { 0 };
    let dir = wordcraft_engine::file_access::current().and_then(|r| r.write_root().map(Path::to_path_buf));
    match out {
        Ok(Out::Json(v)) => {
            let mut v = match name.as_str() {
                // WHIQ: these come in parts of the caller's size, not paged here; a part over the answer rule is cut by structure in
                // json_result, the whole saved in the write root (the platform's preview reads it from there).
                "render" | "render_preview" | "export_markdown" => v,
                // (a page that still does not fit — one item larger than the rule — is cut by structure, the whole in a file)
                "inspect" => crate::answer_cap::cap(trim_window(v, from, max), &name, dir.as_deref(), ""),
                _ if read_only => crate::answer_cap::cap(trim(v, from, max), &name, dir.as_deref(), ""),
                _ => crate::answer_cap::cap(crate::answer_cap::listed(v, &name, dir.as_deref()), &name, dir.as_deref(), ""),
            };
            if !kept_json.is_empty() {
                if !v.is_object() {
                    v = json!({"result": v});
                }
                v["previous_files_renamed"] = json!(kept_json);
                v["notice"] = json!(notice);
            }
            if name == "render_preview" { preview_result(v, &warnings) } else { json_result(v, &warnings) }
        }
        Ok(Out::Images(images, mut summary)) => {
            if !warnings.is_empty() {
                summary["warnings"] = json!(warnings);
            }
            if !kept_json.is_empty() {
                summary["previous_files_renamed"] = json!(kept_json);
                summary["notice"] = json!(notice);
            }
            let mut content: Vec<Value> = images.into_iter().map(|d| json!({"type": "image", "data": d, "mimeType": "image/png"})).collect();
            content.push(json!({"type": "text", "text": summary.to_string()}));
            json!({"content": content, "isError": false, "structuredContent": summary})
        }
        Err(mut e) => {
            if !kept_json.is_empty() {
                e = e.with("previous_files_renamed", json!(kept_json));
            }
            // (item 29.8) a failed call names what it did all the same: a batch stopped at a failure keeps the commands before it
            let mut r = error_result(&e, &warnings);
            if let Some(t) = touched_now {
                r["structuredContent"]["documents_touched"] = t;
            }
            r
        }
    }
}

/// WHIQ: the engine's preview answer in the tool's terms (snake_case), for render_preview and
/// export_markdown.
fn preview_shape(mut v: Value) -> Value {
    if let Some(m) = v.as_object_mut() {
        for (from, to) in [("partSize", "part_size"), ("nextPart", "next_part")] {
            if let Some(x) = m.remove(from) {
                m.insert(to.into(), x);
            }
        }
        if let Some(Value::Object(st)) = m.get_mut("stats") {
            for (from, to) in [("picturesOmitted", "pictures_omitted"), ("pictureBytes", "picture_bytes"), ("formatChanges", "format_changes")] {
                if let Some(x) = st.remove(from) {
                    st.insert(to.into(), x);
                }
            }
        }
        if let Some(n) = m.get("next_part").and_then(Value::as_u64) {
            m.insert("next_step".into(), json!(format!("call the same tool with part: {n} for the next part")));
        }
    }
    v
}

/// Draw the file at `path` without opening it in the server: a scratch session of its own.
fn preview_file(path: &str, command: &str, p: &Value) -> Result<Value, String> {
    let region = wordcraft_engine::Region::default();
    let (doc, _) = wordcraft_engine::io::open_path_in(std::path::Path::new(path), None, &region)?;
    let mut s = wordcraft_engine::Session::new(doc);
    s.path = Some(path.into());
    let mut r = s.run(command, p).map_err(|e| e.to_string())?;
    r["read"] = json!(path);
    Ok(r)
}

/// A preview or Markdown refusal: a part, page or section past the end is `out_of_range`.
fn preview_error(e: &str, name: &str, a: &Value) -> ToolError {
    if e.contains("out of range") || e.contains("names no page") || e.contains("pages \"") {
        let reason = e.strip_prefix("bad parameters: ").unwrap_or(e).to_string();
        return ToolError::new(
            code::OUT_OF_RANGE,
            reason,
            format!("call {name} with part: 1 (the answer says how many parts there are), or a smaller page range"),
        );
    }
    contract::classify(e, name, a, &[])
}

/// render_preview's answer: the page in `structuredContent.html`; the text block carries the
/// rest (the page is not sent twice).
fn preview_result(v: Value, warnings: &[String]) -> Value {
    let mut r = json_result(v, warnings);
    if let Some(sc) = r.get("structuredContent").cloned() {
        let mut summary = sc;
        if let Some(m) = summary.as_object_mut()
            && m.remove("html").is_some()
        {
            m.insert("html_in".into(), json!("structuredContent.html"));
        }
        r["content"] = json!([{"type": "text", "text": serde_json::to_string_pretty(&summary).unwrap_or_default()}]);
    }
    r
}

/// Test hook, reachable only with `WORDCRAFT_MCP_TEST_HOOKS=1` (never in normal use): an
/// unexpected failure outside any command, so `tests/mcp-contract` can prove the work is
/// auto-saved, the half-done call taken back, and the server keeps answering. The one
/// deliberate panic in shipped code.
#[allow(clippy::panic)]
fn test_panic() -> Result<Out, ToolError> {
    std::panic::panic_any("__panic test hook")
}

/// WHIQ (ledger point 118): the author the agent's own call set (its last file.setAuthor, alone or in a batch), if it set one.
fn agent_author(name: &str, args: &Value) -> Option<String> {
    let set = |c: &Value| {
        c.get("command")
            .and_then(Value::as_str)
            .is_some_and(|id| id.eq_ignore_ascii_case("file.setAuthor"))
            .then(|| c.get("params").and_then(|p| p.get("name")).and_then(Value::as_str).map(|n| n.trim().to_string()))
            .flatten()
    };
    match name {
        "execute" => set(args),
        "batch" => args.get("commands").and_then(Value::as_array).and_then(|cs| cs.iter().rev().find_map(set)),
        _ => None,
    }
}
