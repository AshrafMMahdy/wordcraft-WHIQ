//! WHIQ: the "no dead stops" contract for agents in long unattended runs.
//!
//! - Every error is a [`ToolError`]: a `code`, a one-line `reason` and a `next_step` the agent can
//!   act on (plus details such as `retry_after_ms`, `closest`, `recovered`).
//! - Inputs by their exact names (item 64, rule A): a tool, command or argument name in another
//!   spelling, an alias or one the tool does not take is refused with the closest names; a value
//!   of another type is refused saying what was sent (item 26); an enumerated value in another
//!   case is read, and said.
//! - Oversized results are trimmed with `truncated: true` and a `continue_from` to ask for the
//!   rest ([`trim`]).

use serde_json::{Map, Value, json};

/// The error codes an agent can branch on: the same set in WordCraft, GridCraft and DeckCraft
/// (CONTRACT-PARITY.md). Every error a tool answers carries one of these.
pub mod code {
    pub const BUSY: &str = "busy";
    pub const CANCELLED: &str = "cancelled";
    pub const DISK_FULL: &str = "disk_full";
    pub const EVICTED: &str = "evicted";
    pub const FAILED: &str = "failed";
    pub const INTERNAL: &str = "internal";
    pub const INVALID_ARGUMENT: &str = "invalid_argument";
    pub const INVALID_REQUEST: &str = "invalid_request";
    pub const LOCKED: &str = "locked";
    pub const NO_DOCUMENT: &str = "no_document";
    pub const NOT_AVAILABLE: &str = "not_available";
    pub const NOT_FOUND: &str = "not_found";
    pub const OUT_OF_RANGE: &str = "out_of_range";
    pub const OUTSIDE_ROOT: &str = "outside_root";
    pub const PASSWORD_REQUIRED: &str = "password_required";
    pub const TOO_LARGE: &str = "too_large";
    pub const UNSUPPORTED: &str = "unsupported";
    pub const WRONG_PASSWORD: &str = "wrong_password";
    /// Every code, sorted.
    pub const ALL: &[&str] = &[
        BUSY,
        CANCELLED,
        DISK_FULL,
        EVICTED,
        FAILED,
        INTERNAL,
        INVALID_ARGUMENT,
        INVALID_REQUEST,
        LOCKED,
        NO_DOCUMENT,
        NOT_AVAILABLE,
        NOT_FOUND,
        OUT_OF_RANGE,
        OUTSIDE_ROOT,
        PASSWORD_REQUIRED,
        TOO_LARGE,
        UNSUPPORTED,
        WRONG_PASSWORD,
    ];
}

/// A tool error in the contract's shape.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolError {
    pub code: &'static str,
    pub reason: String,
    pub next_step: String,
    /// More fields for the agent (`retry_after_ms`, `closest`, `recovered`, `job_id`…).
    pub extra: Map<String, Value>,
}

impl ToolError {
    pub fn new(code: &'static str, reason: impl Into<String>, next_step: impl Into<String>) -> Self {
        let reason: String = reason.into();
        // (item 26: the whole message — only its first line reached the agent)
        let reason = reason.trim().to_string();
        Self { code, reason, next_step: next_step.into(), extra: Map::new() }
    }

    pub fn with(mut self, key: &str, v: Value) -> Self {
        self.extra.insert(key.to_string(), v);
        self
    }

    /// `{code, reason, next_step, …extra}`.
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("code".into(), json!(self.code));
        m.insert("reason".into(), json!(self.reason));
        m.insert("next_step".into(), json!(self.next_step));
        for (k, v) in &self.extra {
            m.insert(k.clone(), v.clone());
        }
        Value::Object(m)
    }

    /// The text block shown to the model (the same form in every craft app).
    pub fn text(&self) -> String {
        format!("[{}] {}\nnext_step: {}", self.code, self.reason, self.next_step)
    }

    pub fn busy(retry_after_ms: u64, what: &str, job: Option<&str>) -> Self {
        let next = match job {
            Some(j) => format!("retry after {retry_after_ms} ms, or call job_status {{\"job_id\":\"{j}\"}} to follow the running job"),
            None => format!("retry the same call after {retry_after_ms} ms"),
        };
        let mut e = ToolError::new("busy", format!("the server is busy with {what}"), next).with("retry_after_ms", json!(retry_after_ms));
        if let Some(j) = job {
            e = e.with("job_id", json!(j));
        }
        e
    }
}

/// A name in comparable form: lower case, without `_`, `-`, `.`, spaces.
pub fn norm(s: &str) -> String {
    s.chars().filter(|c| !matches!(c, '_' | '-' | '.' | ' ' | '/')).flat_map(char::to_lowercase).collect()
}

/// Levenshtein distance (bounded inputs: names), on characters.
// AGREED LIMIT (owner, 2026-11-28): the first 128 characters of each side are compared — for the `closest` suggestions only — why: item 26
// rule 5, "Timers, memory, and safety - agreed" (classified in item 76) — arbitrary by agreement (the work of comparing many names).
pub fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().take(128).collect();
    let b: Vec<char> = b.chars().take(128).collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let sub = prev[j] + usize::from(ca != cb);
            cur[j + 1] = sub.min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// The names a `closest` list offers.
// AGREED LIMIT (owner, 2026-12-15): 5 names or phrases — the closest to one that is not known, ranked; the list of all is named beside it
// (tools/list, the tool's schema, the folder, the document) — why: item 84 F2, "a ranked suggestion keeps its default and says the rest"
// (classified in item 76; it was 3 or 5 by the call) — arbitrary by agreement.
pub const CLOSEST: usize = 5;

/// Up to `n` candidates closest to `want` (by normalised edit distance, substrings first).
pub fn closest<'a>(want: &str, candidates: impl IntoIterator<Item = &'a str>, n: usize) -> Vec<String> {
    let w = norm(want);
    let mut scored: Vec<(usize, &str)> = candidates
        .into_iter()
        .map(|c| {
            let nc = norm(c);
            let d = if !w.is_empty() && (nc.contains(&w) || w.contains(&nc)) { 0 } else { distance(&w, &nc) };
            (d, c)
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.len().cmp(&b.1.len())));
    scored.dedup_by(|a, b| a.1 == b.1);
    let limit = (w.chars().count() / 2).max(3);
    scored.into_iter().filter(|(d, _)| *d <= limit).take(n).map(|(_, c)| c.to_string()).collect()
}

/// Phrases of `haystack` (runs of as many words as `needle` has) closest to `needle`, best
/// first, for a `not_found` answer: (phrase, edit distance).
pub fn closest_phrases(haystack: &str, needle: &str, n: usize) -> Vec<(String, usize)> {
    let want: Vec<&str> = needle.split_whitespace().collect();
    // AGREED LIMIT (owner, 2026-11-28): phrases of up to 32 words, looked for in the document's first 200,000 words — for the `closest`
    // suggestions of a text not found only — why: item 26 rule 5, "Timers, memory, and safety - agreed" (classified in item 76) —
    // arbitrary by agreement (the work of scoring every run of words).
    let k = want.len().clamp(1, 32);
    let words: Vec<&str> = haystack.split_whitespace().take(200_000).collect();
    let target = want.join(" ").to_lowercase();
    let mut scored: Vec<(String, usize)> = words
        .windows(k.min(words.len().max(1)))
        .map(|w| {
            let p = w.join(" ");
            let d = distance(&p.to_lowercase(), &target);
            (p, d)
        })
        .collect();
    scored.sort_by_key(|x| x.1);
    let mut out: Vec<(String, usize)> = Vec::new();
    for (p, d) in scored {
        if out.len() >= n {
            break;
        }
        if d <= target.chars().count().max(4) / 2 + 1 && !out.iter().any(|(q, _)| *q == p) {
            out.push((p, d));
        }
    }
    out
}

/// Byte offset of the `occurrence`-th (1-based) case-insensitive match of `needle` in `hay`.
pub fn find_ci(hay: &str, needle: &str, occurrence: usize) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let lower_needle: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    let mut seen = 0;
    for (i, _) in hay.char_indices() {
        let mut it = hay.get(i..)?.chars().flat_map(char::to_lowercase);
        if lower_needle.iter().all(|c| it.next() == Some(*c)) {
            seen += 1;
            if seen == occurrence.max(1) {
                return Some(i);
            }
        }
    }
    None
}

/// Arguments every tool takes besides its own (see [`crate::tools::tool_definitions`]): the same
/// in every craft app. (Review of item 64: `overwrite` is an argument of the tools that write a file — save, export_markdown,
/// execute, batch — in their schemas; on any other tool it was taken and did nothing.)
pub const COMMON_ARGS: &[&str] = &["caller", "async"];

/// Arguments checked against the schema's `properties` by their exact names (another name is refused, item 64) and types (item
/// 26). `Err` when a required argument is missing.
pub fn normalise_args(args: &Value, schema: &Value) -> Result<(Value, Vec<String>), ToolError> {
    let props = schema.get("properties").and_then(Value::as_object).cloned().unwrap_or_default();
    let mut names: Vec<String> = props.keys().cloned().collect();
    names.extend(COMMON_ARGS.iter().map(|s| s.to_string()));
    names.sort();
    names.dedup();
    let mut out = Map::new();
    let mut warnings = Vec::new();
    match args {
        Value::Null => {}
        Value::Object(m) => {
            for (k, v) in m {
                // WHIQ (item 64, rule A): an argument by its exact name; another spelling, an alias or a name the tool does not take is
                // refused with the closest names (it was read as another argument, or dropped with a note)
                if !names.iter().any(|n| n == k) {
                    let near = closest(k, names.iter().map(String::as_str), CLOSEST);
                    return Err(ToolError::new(
                        "invalid_argument",
                        format!("`{k}` is not an argument of this tool; nothing was done"),
                        if k == "overwrite" {
                            "leave it out: this tool writes no file (save, export_markdown, execute and batch write one)".to_string()
                        } else if near.is_empty() {
                            format!("the tool takes: {}", names.join(", "))
                        } else {
                            format!("send it as {} (the tool takes: {})", near.join(" or "), names.join(", "))
                        },
                    ));
                }
                let key = k.clone();
                let ty = props.get(&key).and_then(|p| p.get("type")).cloned().unwrap_or(Value::Null);
                let mut v = coerce(v, ty.as_str().unwrap_or(""));
                // (item 26, rule 1: a value of another type is refused, saying what was sent; null is a value left out)
                if v.is_null() {
                    continue;
                }
                if !type_fits(&v, &ty) {
                    return Err(type_error(&key, &v, &ty));
                }
                // Enumerated values in any case or spelling.
                if let (Some(allowed), Some(given)) = (props.get(&key).and_then(|p| p.get("enum")).and_then(Value::as_array), v.as_str())
                    && !allowed.iter().any(|a| a.as_str() == Some(given))
                    && let Some(hit) = allowed.iter().filter_map(Value::as_str).find(|a| norm(a) == norm(given))
                {
                    warnings.push(format!("`{key}`: `{given}` read as `{hit}`"));
                    v = json!(hit);
                }
                if key == "async" && out.contains_key("async") {
                    continue;
                }
                out.insert(key, v);
            }
        }
        other => {
            return Err(ToolError::new(
                code::INVALID_ARGUMENT,
                format!("arguments must be an object, got {}", kind(other)),
                "send the arguments as a JSON object, e.g. {\"path\": \"out.docx\"}",
            ));
        }
    }
    let required: Vec<String> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    let missing: Vec<&String> = required.iter().filter(|r| !out.contains_key(*r)).collect();
    if !missing.is_empty() {
        let list: Vec<String> = missing.iter().map(|m| format!("`{m}`")).collect();
        let props_doc: Vec<String> = props
            .iter()
            .map(|(k, p)| {
                format!("{k}: {}", p.get("description").and_then(Value::as_str).or_else(|| p.get("type").and_then(Value::as_str)).unwrap_or(""))
            })
            .collect();
        return Err(ToolError::new(
            code::INVALID_ARGUMENT,
            format!("missing required argument {}", list.join(", ")),
            format!("call again with {}; arguments: {}", list.join(" and "), props_doc.join("; ")),
        ));
    }
    Ok((Value::Object(out), warnings))
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

/// `v` read as `ty` only where nothing can be misread: a whole number written as 2.0 for an integer. (Item 26: "2" was read as a
/// number, "yes" / "on" / 1 as true, "a, b" as a list, a number as text — each now refused in words by [`type_error`].)
fn coerce(v: &Value, ty: &str) -> Value {
    match (ty, v) {
        ("integer", Value::Number(n)) if n.as_f64().is_some_and(|f| f.fract() == 0.0 && f.abs() < 9.0e15) && !n.is_i64() && !n.is_u64() => {
            json!(n.as_f64().unwrap_or(0.0) as i64)
        }
        _ => v.clone(),
    }
}

/// Whether `v` is of the schema type `ty` (a type name, or a list of them).
fn type_fits(v: &Value, ty: &Value) -> bool {
    let one = |t: &str| match t {
        "string" => v.is_string(),
        "number" => v.is_number(),
        "integer" => v.is_i64() || v.is_u64(),
        "boolean" => v.is_boolean(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        "null" => v.is_null(),
        _ => true,
    };
    match ty {
        Value::String(t) => one(t),
        Value::Array(ts) => ts.iter().filter_map(Value::as_str).any(one),
        _ => true,
    }
}

/// The refusal of an argument of the wrong type: what was sent, what is taken (item 26, rule 1).
fn type_error(key: &str, v: &Value, ty: &Value) -> ToolError {
    let want = match ty {
        Value::Array(ts) => ts.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" or "),
        t => t.as_str().unwrap_or("").to_string(),
    };
    let quoted = v.as_str().is_some_and(|s| {
        let t = s.trim();
        t.parse::<f64>().is_ok() || matches!(t.to_ascii_lowercase().as_str(), "true" | "false")
    });
    let shown = v.to_string();
    // AGREED LIMIT (owner, 2026-11-28): a wrong value is quoted to its first 80 characters, "…" after — the caller has it whole — why:
    // item 26 rule 2, "Answer Size" (classified in item 76) — arbitrary by agreement.
    let shown = if shown.chars().count() > 80 { format!("{}…", shown.chars().take(80).collect::<String>()) } else { shown };
    ToolError::new(
        code::INVALID_ARGUMENT,
        format!("`{key}` takes {want}, and {} was sent ({shown})", kind(v)),
        if quoted { format!("send `{key}` as {want}, without quotes") } else { format!("send `{key}` as {want} (tools/list has the tool's schema)") },
    )
}

/// An engine error message in the contract's shape. `tool` and `args` name the call (for the
/// next step); `commands` lists command ids, for an unknown one.
pub fn classify(msg: &str, tool: &str, args: &Value, commands: &[String]) -> ToolError {
    let lower = msg.to_ascii_lowercase();
    // Stopped by `cancel` at a safe point (the command was undone).
    if let Some(what) = msg.strip_prefix("cancelled: ") {
        return ToolError::new(
            code::CANCELLED,
            format!("cancelled: {what}"),
            format!("the document is as it was before `{tool}`: call it again to do it"),
        );
    }
    let path = args.get("path").and_then(Value::as_str).unwrap_or("");
    if let Some(id) = msg.strip_prefix("unknown command `").and_then(|r| r.split('`').next()) {
        let near = closest(id, commands.iter().map(String::as_str), CLOSEST);
        return ToolError::new(
            code::NOT_FOUND,
            format!("no command `{id}`"),
            format!("use one of {} (list_commands {{\"query\": \"…\"}} lists them all)", list_or(&near, "list_commands")),
        )
        .with("closest", json!(near));
    }
    if lower.contains("outside the read root")
        || lower.contains("outside the write root")
        || lower.contains("authority is absent")
        || lower.contains("automation path rejected")
    {
        let next = if lower.contains("write") {
            "save inside the write root: give a file name or a path under it (relative paths are resolved inside it)"
        } else {
            "open files from inside the read root (server_status shows the roots)"
        };
        let roots = wordcraft_engine::file_access::current();
        let show = |p: Option<&std::path::Path>| p.map(|p| p.to_string_lossy().into_owned());
        return ToolError::new(code::OUTSIDE_ROOT, msg, next)
            .with("read_root", json!(roots.as_deref().and_then(|r| show(r.read_root()))))
            .with("write_root", json!(roots.as_deref().and_then(|r| show(r.write_root()))));
    }
    // (item 26: a file in use is retried; a permission refused is not, and says so — it was told to retry in 5 s)
    let name = || std::path::Path::new(path).file_name().map_or_else(|| "the file".to_string(), |n| n.to_string_lossy().into_owned());
    if lower.contains("os error 32") || lower.contains("os error 33") || lower.contains("being used by another process") {
        // AGREED LIMIT (owner, 2026-11-28): 5 s — the wait an agent is told before retrying a file another program holds — why: item 26 rule 5, "Timers, memory, and safety - agreed" — arbitrary by agreement.
        return ToolError::new(
            code::LOCKED,
            msg,
            format!("{} is open in another program: close it there and retry, or save under another name", name()),
        )
        .with("retry_after_ms", json!(5000));
    }
    if lower.contains("permission denied") || lower.contains("access is denied") {
        return ToolError::new(
            code::LOCKED,
            msg,
            format!(
                "{} or its folder cannot be changed by this server (read-only, or no permission): save under another name or in another folder inside the write root",
                name()
            ),
        );
    }
    if lower.contains("no space left") || lower.contains("os error 28") || lower.contains("os error 112") || lower.contains("disk full") {
        return ToolError::new(code::DISK_FULL, msg, "free space on the disk and save again; the document is still open");
    }
    // (WHIQ item 30) a file whose markup is broken before anything of it reads (the parser's "`;` not found" is no missing file)
    if lower.contains("malformed xml") && !path.is_empty() {
        return ToolError::new(
            code::FAILED,
            msg,
            "the file is damaged (its markup is not well formed) and could not be read: tell the user, and ask for an intact copy (Word can repair some damaged files)",
        );
    }
    if lower.contains("no such file") || lower.contains("os error 2") || lower.contains("not found") || lower.contains("cannot find") {
        let near = nearby_files(path);
        let next =
            if near.is_empty() { "check the path (server_status shows the roots)".to_string() } else { format!("did you mean {}?", near.join(", ")) };
        return ToolError::new(code::NOT_FOUND, msg, next).with("closest", json!(near));
    }
    if let Some(n) = lower.strip_prefix("no page ") {
        return ToolError::new(
            code::OUT_OF_RANGE,
            msg,
            format!("ask for an existing page (inspect or server_status gives the page count); page {} doesn't exist", n.trim()),
        );
    }
    if lower.starts_with("bad parameters") || lower.contains("missing `") || lower.contains("must be") || lower.contains("required") {
        let next = if tool == "execute" {
            let cmd = args.get("command").and_then(Value::as_str).unwrap_or("");
            format!("fix the parameters; list_commands {{\"query\": \"{cmd}\"}} shows what `{cmd}` takes")
        } else {
            format!("fix the arguments; tools/list shows what `{tool}` takes")
        };
        return ToolError::new(code::INVALID_ARGUMENT, msg, next);
    }
    if lower.starts_with("not available") {
        return ToolError::new(
            code::NOT_AVAILABLE,
            msg,
            "the command can't run in the current state (selection, view or protection): change that first, or use another command",
        );
    }
    if lower.contains("needs the desktop app") {
        return ToolError::new(
            code::UNSUPPORTED,
            msg,
            "this tool drives the desktop app: start `wordcraft --control 7981` and `wordcraft-cli mcp --connect 127.0.0.1:7981`, or use render instead of screenshots",
        );
    }
    if lower.contains("password") && (lower.contains("wrong") || lower.contains("incorrect") || lower.contains("invalid")) {
        return ToolError::new(code::WRONG_PASSWORD, msg, "call again with the right `password`");
    }
    if lower.contains("password") {
        return ToolError::new(code::PASSWORD_REQUIRED, msg, "call again with the document's `password`");
    }
    if lower.contains("too large") || lower.contains("too big") || lower.contains("too many") {
        return ToolError::new(code::TOO_LARGE, msg, "ask for less at once: a page range (pages: \"1-10\"), a lower dpi, or continue_from");
    }
    if lower.contains("panicked") {
        return ToolError::new(code::INTERNAL, msg, "the document is unchanged; try another way to do this (the failure was logged)");
    }
    ToolError::new(code::FAILED, msg, "check the document with inspect, then retry with other arguments or another command")
}

fn list_or(v: &[String], fallback: &str) -> String {
    if v.is_empty() { fallback.to_string() } else { v.iter().map(|s| format!("`{s}`")).collect::<Vec<_>>().join(", ") }
}

/// File names in `path`'s folder closest to its name (for a `not_found`).
fn nearby_files(path: &str) -> Vec<String> {
    if path.is_empty() {
        return Vec::new();
    }
    let p = std::path::Path::new(path);
    let dir = p.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    let want = p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    // AGREED LIMIT (owner, 2026-11-28): 2,000 names of the folder are looked at for the `closest` suggestions — the suggestions only —
    // why: item 26 rule 5, "Timers, memory, and safety - agreed" (classified in item 76; as CadCraft's) — arbitrary by agreement.
    let names: Vec<String> = entries.filter_map(Result::ok).take(2000).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    closest(&want, names.iter().map(String::as_str), CLOSEST).into_iter().map(|n| dir.join(n).to_string_lossy().into_owned()).collect()
}

/// Trim `v` to at most `max` bytes of JSON, starting at `from`: the largest list in it (the value
/// itself, or one of its fields) is cut to the items that fit, or its largest text to the
/// characters that fit; the result says `truncated: true`, `continue_from` (pass it back to get
/// the rest) and `total`. Within the limit (and `from` 0), `v` is returned as is.
pub fn trim(v: Value, from: usize, max: usize) -> Value {
    let size = |x: &Value| serde_json::to_string(x).map(|s| s.len()).unwrap_or(0);
    if from == 0 && size(&v) <= max {
        return v;
    }
    // Where the bulk is: the value itself or one field of it.
    let field = match &v {
        Value::Object(m) => m.iter().filter(|(_, x)| x.is_array() || x.is_string()).max_by_key(|(_, x)| size(x)).map(|(k, _)| k.clone()),
        _ => None,
    };
    let (bulk, rest) = match (&field, v) {
        (Some(f), Value::Object(mut m)) => {
            let b = m.remove(f).unwrap_or(Value::Null);
            (b, Some((f.clone(), m)))
        }
        (_, other) => (other, None),
    };
    let overhead = rest.as_ref().map_or(0, |(_, m)| size(&Value::Object(m.clone()))) + 160;
    let room = max.saturating_sub(overhead).max(256);
    let (part, next, total) = match bulk {
        Value::Array(items) => {
            let total = items.len();
            let mut used = 2;
            let mut out = Vec::new();
            for it in items.into_iter().skip(from) {
                let s = size(&it) + 1;
                if used + s > room && !out.is_empty() {
                    break;
                }
                used += s;
                out.push(it);
            }
            let next = from + out.len();
            (Value::Array(out), (next < total).then_some(next), total)
        }
        Value::String(s) => {
            let total = s.chars().count();
            let mut out = String::new();
            let mut n = 0;
            for c in s.chars().skip(from) {
                if out.len() + c.len_utf8() + 8 > room {
                    break;
                }
                out.push(c);
                n += 1;
            }
            let next = from + n;
            (Value::String(out), (next < total).then_some(next), total)
        }
        other => (other, None, 1),
    };
    let mut m = match rest {
        Some((f, mut m)) => {
            m.insert(f, part);
            m
        }
        None => {
            let mut m = Map::new();
            m.insert("items".into(), part);
            m
        }
    };
    m.insert("truncated".into(), json!(next.is_some()));
    if let Some(n) = next {
        m.insert("continue_from".into(), json!(n));
        m.insert("next_step".into(), json!(format!("call the same tool again with continue_from: {n} for the rest")));
    }
    m.insert("total".into(), json!(total));
    Value::Object(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review of item 64: `overwrite` is an argument of the tools that write a file (in their schemas), refused on any other.
    #[test]
    fn overwrite_only_where_a_tool_writes() {
        let reads = json!({"type": "object", "properties": {"kind": {"type": "string"}}});
        let e = normalise_args(&json!({"overwrite": true}), &reads).unwrap_err();
        assert!(e.reason.contains("`overwrite` is not an argument") && e.next_step.contains("writes no file"), "{e:?}");
        let writes = json!({"type": "object", "properties": {"path": {"type": "string"}, "overwrite": {"type": "boolean"}}});
        assert!(normalise_args(&json!({"overwrite": true}), &writes).is_ok());
    }
    #[test]
    fn a_misspelt_name_finds_its_closest() {
        let tools = ["save_document", "open_document", "server_status"];
        assert_eq!(closest("save_documnet", tools, 2).first().map(String::as_str), Some("save_document"));
    }

    #[test]
    fn arguments_are_forgiving() {
        let schema = json!({"type": "object", "properties": {"keepGoing": {"type": "boolean"}, "page": {"type": "number"}, "path": {"type": "string"}}, "required": ["path"]});
        let (a, w) = normalise_args(&json!({"keepGoing": true, "page": 3, "path": "x"}), &schema).unwrap();
        assert_eq!((a, w.len()), (json!({"keepGoing": true, "page": 3, "path": "x"}), 0));
        // (item 64, rule A) another spelling, an alias or an unknown argument is refused with the closest names; it was read as
        // another argument or dropped with a note
        for bad in [json!({"keep_going": true, "path": "x"}), json!({"PAGE": 3, "path": "x"}), json!({"bogus": 1, "path": "x"})] {
            let e = normalise_args(&bad, &schema).unwrap_err();
            assert!(e.code == "invalid_argument" && e.reason.contains("is not an argument of this tool"), "{bad}: {e:?}");
        }
        let e = normalise_args(&json!({}), &schema).unwrap_err();
        assert_eq!(e.code, "invalid_argument");
        assert!(e.next_step.contains("`path`"), "{e:?}");
        // (item 26, rule 1) a value of another type is refused, saying what was sent: "true" / "3" as text, a number as text
        for (args, says) in [
            (json!({"keepGoing": "true", "path": "x"}), "`keepGoing` takes boolean, and a string was sent (\"true\")"),
            (json!({"page": "3", "path": "x"}), "`page` takes number, and a string was sent (\"3\")"),
            (json!({"path": 5}), "`path` takes string, and a number was sent (5)"),
        ] {
            let e = normalise_args(&args, &schema).unwrap_err();
            assert_eq!(e.code, "invalid_argument");
            assert!(e.reason.contains(says), "{}", e.reason);
        }
        assert!(normalise_args(&json!({"keepGoing": "true", "path": "x"}), &schema).unwrap_err().next_step.contains("without quotes"));
        // Enumerations in any case (said); a list is a list (text is refused); `file` is not `path`, `background` not `async`
        let schema = json!({"properties": {"path": {"type": "string"}, "kind": {"type": "string", "enum": ["bar", "line"]}, "ids": {"type": "array", "items": {"type": "string"}}, "n": {"type": "integer"}, "async": {"type": "boolean"}}});
        let (a, _) = normalise_args(&json!({"path": "a.docx", "kind": "BAR", "ids": ["x", "y"], "async": true, "n": 2.0}), &schema).unwrap();
        assert_eq!(a, json!({"path": "a.docx", "kind": "bar", "ids": ["x", "y"], "async": true, "n": 2}));
        assert!(normalise_args(&json!({"file": "a.docx"}), &schema).is_err() && normalise_args(&json!({"background": true}), &schema).is_err());
        assert!(normalise_args(&json!({"ids": "x, y"}), &schema).unwrap_err().reason.contains("`ids` takes array"));
        assert!(normalise_args(&json!({"n": 2.5}), &schema).unwrap_err().reason.contains("`n` takes integer"));
    }

    #[test]
    fn oversized_lists_and_text_are_trimmed_with_a_continuation() {
        let big: Vec<Value> = (0..1000).map(|i| json!({"i": i, "text": "x".repeat(50)})).collect();
        let t = trim(json!({"blocks": big, "pages": 3}), 0, 4000);
        assert_eq!(t["truncated"], true);
        let n = t["continue_from"].as_u64().unwrap() as usize;
        assert!(n > 10 && n < 1000, "{n}");
        assert_eq!(t["pages"], 3);
        assert!(serde_json::to_string(&t).unwrap().len() <= 4000);
        let t2 = trim(json!({"blocks": (0..1000).map(|i| json!({"i": i, "text": "x".repeat(50)})).collect::<Vec<_>>(), "pages": 3}), n, 4000);
        assert_eq!(t2["blocks"][0]["i"], n);
        let s = trim(json!({"text": "é".repeat(10_000)}), 0, 2000);
        assert_eq!(s["truncated"], true);
        assert!(s["text"].as_str().unwrap().chars().all(|c| c == 'é'));
        // Small results are untouched.
        assert_eq!(trim(json!({"a": 1}), 0, 100), json!({"a": 1}));
    }

    #[test]
    fn engine_errors_get_codes_and_next_steps() {
        let e = classify("unknown command `format.blod`", "execute", &json!({}), &["format.bold".into(), "format.italic".into()]);
        assert_eq!(e.code, "not_found");
        assert_eq!(e.extra["closest"][0], "format.bold");
        let e = classify("automation path rejected: outside the write root /w: /etc/x", "save_document", &json!({}), &[]);
        assert_eq!(e.code, "outside_root");
        let e = classify("bad parameters: `rows` must be 1–63", "execute", &json!({"command": "insert.table"}), &[]);
        assert_eq!(e.code, "invalid_argument");
        assert!(e.next_step.contains("insert.table"));
        let e = classify("x.docx: No space left on device (os error 28)", "save_document", &json!({}), &[]);
        assert_eq!(e.code, "disk_full");
        assert!(code::ALL.contains(&e.code));
        assert!(!e.reason.is_empty() && !e.next_step.is_empty());
    }
}
