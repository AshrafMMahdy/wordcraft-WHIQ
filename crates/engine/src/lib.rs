//! WordCraft engine: the editing session and its commands.
//!
//! **Everything is a command.** Each user-visible action is a [`CommandSpec`] with a stable id
//! (`format.bold`, `insert.table`), a label, the ribbon/menu location, a default shortcut, a
//! params description and a `run` function. Menus, ribbon, shortcuts, the command palette, the
//! CLI, the JSON control channel and the MCP server all call [`Session::run`].
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod catalog;
pub mod cmd;
pub mod file_access;
pub mod io;
mod io_ext;
pub mod keymap;
pub mod math_gallery;
pub mod print;
pub mod recovery;
pub mod ribbon;
pub mod sample;
mod session;
pub mod speech;
/// WHIQ: progress and cancellation of the running command (for the MCP runtime).
pub mod whiq_progress;

use std::collections::HashMap;

use serde_json::Value;

pub use io::Password;
pub use keymap::KeyMap;
pub use ribbon::RibbonLayout;
pub use session::{
    CellRange, ColumnBlock, EditSnapshot, FindState, MathEdit, Prefs, Selection, Session, UNDO_LIST_MAX, ViewState, blank_document, set_system_locale,
};
pub use wordcraft_doc as doc;
pub use wordcraft_geom::Region;
pub use wordcraft_layout as layout;
pub use wordcraft_proof as proof;
pub use wordcraft_render as render;

#[derive(Debug, thiserror::Error, Clone, PartialEq)]
pub enum CmdError {
    #[error("unknown command `{0}`")]
    Unknown(String),
    #[error("bad parameters: {0}")]
    Params(String),
    #[error("not available: {0}")]
    Disabled(String),
    #[error("{0}")]
    Failed(String),
}

impl From<wordcraft_doc::DocError> for CmdError {
    fn from(e: wordcraft_doc::DocError) -> Self {
        CmdError::Failed(e.to_string())
    }
}

pub type CmdResult = Result<Value, CmdError>;

/// A registered command.
#[derive(Clone)]
pub struct CommandSpec {
    pub id: &'static str,
    pub label: &'static str,
    /// Where it lives in the UI: `Home › Font`, `Insert › Tables`, `File`…
    pub location: &'static str,
    /// Default shortcut in a portable form (`Mod+B`, `Mod+Shift+>`, `F7`). `Mod` = Ctrl, or ⌘ on macOS.
    pub shortcut: &'static str,
    /// Parameter description for agents (`{"size": number}`).
    pub params: &'static str,
    pub mutates: bool,
    /// `None` = enabled; `Some(reason)` = disabled.
    pub enabled: fn(&Session) -> Option<&'static str>,
    pub run: fn(&mut Session, &Value) -> CmdResult,
}

fn always(_: &Session) -> Option<&'static str> {
    None
}

impl CommandSpec {
    pub const fn new(id: &'static str, label: &'static str, location: &'static str, run: fn(&mut Session, &Value) -> CmdResult) -> Self {
        CommandSpec { id, label, location, shortcut: "", params: "{}", mutates: true, enabled: always, run }
    }
    pub const fn key(mut self, s: &'static str) -> Self {
        self.shortcut = s;
        self
    }
    pub const fn params(mut self, p: &'static str) -> Self {
        self.params = p;
        self
    }
    /// Doesn't change the document (navigation, view, export).
    pub const fn pure(mut self) -> Self {
        self.mutates = false;
        self
    }
    pub const fn when(mut self, f: fn(&Session) -> Option<&'static str>) -> Self {
        self.enabled = f;
        self
    }
}

/// All commands by id.
pub struct Registry {
    specs: Vec<CommandSpec>,
    by_id: HashMap<&'static str, usize>,
}

impl Registry {
    pub fn new(specs: Vec<CommandSpec>) -> Self {
        let mut by_id = HashMap::new();
        for (i, s) in specs.iter().enumerate() {
            by_id.insert(s.id, i);
        }
        Registry { specs, by_id }
    }
    pub fn get(&self, id: &str) -> Option<&CommandSpec> {
        self.by_id.get(id).and_then(|i| self.specs.get(*i))
    }
    pub fn all(&self) -> &[CommandSpec] {
        &self.specs
    }
    /// Command list as JSON (for agents: `commands` / `list_commands`).
    pub fn describe(&self) -> Value {
        Value::Array(
            self.specs
                .iter()
                .map(|s| serde_json::json!({"id": s.id, "label": s.label, "location": s.location, "shortcut": s.shortcut, "params": s.params, "mutates": s.mutates}))
                .collect(),
        )
    }
    /// WHIQ (item 64): the parameter names a command's description names (`"text"`, `"occurrence"?` …, with the options of the
    /// command it refers to, "…options of edit.find"), or None when the description cannot say (a name pattern like "<part>", or
    /// none written): what an agent's call is checked against.
    pub fn param_keys(&self, id: &str) -> Option<Vec<String>> {
        let doc = self.get(id)?.params;
        if doc.trim().is_empty() || doc.contains("\"<") {
            return None;
        }
        let mut keys = Vec::new();
        let b = doc.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'"' {
                let start = i + 1;
                let mut j = start;
                while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_' || b[j] == b'.') {
                    j += 1;
                }
                if j < b.len() && b[j] == b'"' && j > start && (b[start].is_ascii_alphabetic() || b[start] == b'_') {
                    let mut k = j + 1;
                    let optional = k < b.len() && b[k] == b'?';
                    if optional {
                        k += 1;
                    }
                    while k < b.len() && b[k] == b' ' {
                        k += 1;
                    }
                    // (`"k"?: …`, `"k", …`, `"k"}` and an optional `"k"? (what it is)`: review of item 64, the last was not read)
                    if k < b.len() && (matches!(b[k], b':' | b',' | b'}') || (optional && b[k] == b'(')) {
                        keys.push(doc[start..j].to_string());
                    }
                    i = j + 1;
                    continue;
                }
            }
            i += 1;
        }
        let mut rest = doc;
        while let Some(at) = rest.find("options of ") {
            let tail = &rest[at + "options of ".len()..];
            let name: String = tail.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '.').collect();
            let name = name.trim_end_matches('.');
            if name != id {
                keys.extend(self.param_keys(name)?);
            }
            rest = tail;
        }
        keys.sort();
        keys.dedup();
        Some(keys)
    }
    /// The command bound to a shortcut, if any.
    pub fn by_shortcut(&self, key: &str) -> Option<&CommandSpec> {
        self.specs.iter().find(|s| !s.shortcut.is_empty() && s.shortcut.split(" / ").any(|k| k.eq_ignore_ascii_case(key)))
    }
}

/// Parameter helpers.
pub mod p {

    use serde_json::Value;

    use crate::CmdError;

    thread_local! {
        /// WHIQ (item 67, rule A): how many commands are running on this thread ([`crate::Session::run`], nested ones included).
        /// While one is, a parameter sent as another type stops it where it is read — before it acts — with [`WrongType`]
        /// (it was read as absent before, so the command used its default or did nothing, without a word).
        static RUNNING: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// A parameter of another type than the command reads: the command stops there and is refused in words.
    pub(crate) struct WrongType {
        key: String,
        want: &'static str,
        got: String,
        /// The object the key was read from, to name its path in the parameters.
        object: usize,
    }

    impl WrongType {
        /// The refusal, naming the parameter by its path in `params` (`shadow.transparency`, `parts[1].size`).
        pub(crate) fn refusal(&self, params: &Value) -> CmdError {
            fn find(v: &Value, object: usize, at: String, out: &mut Option<String>) {
                if out.is_some() {
                    return;
                }
                if std::ptr::from_ref(v) as usize == object {
                    *out = Some(at);
                    return;
                }
                match v {
                    Value::Object(m) => m.iter().for_each(|(k, x)| find(x, object, if at.is_empty() { k.clone() } else { format!("{at}.{k}") }, out)),
                    Value::Array(a) => a.iter().enumerate().for_each(|(i, x)| find(x, object, format!("{at}[{i}]"), out)),
                    _ => {}
                }
            }
            let mut parent = None;
            find(params, self.object, String::new(), &mut parent);
            let path = match parent {
                Some(p) if !p.is_empty() => format!("{p}.{}", self.key),
                _ => self.key.clone(),
            };
            CmdError::Params(format!("`{path}` takes {}; it was sent as {}, so nothing was done", self.want, self.got))
        }
    }

    /// A command starts reading its parameters ([`crate::Session::run`]).
    pub(crate) fn begin() {
        RUNNING.with(|r| r.set(r.get() + 1));
    }

    /// The command is done (or stopped).
    pub(crate) fn end() {
        RUNNING.with(|r| r.set(r.get().saturating_sub(1)));
    }

    fn kind(x: &Value) -> String {
        match x {
            Value::String(s) => format!("text ({s:?})"),
            Value::Bool(b) => format!("true / false ({b})"),
            Value::Number(n) => format!("the number {n}"),
            Value::Array(_) => "a list".to_string(),
            Value::Object(_) => "an object".to_string(),
            Value::Null => "null".to_string(),
        }
    }

    /// The value of `k` for a typed reader: `None` when it is absent or null. Of another type while a command runs, the command
    /// stops here and is refused ([`WrongType`]); outside a command, `None`.
    fn typed<'a, T>(v: &'a Value, k: &str, want: &'static str, get: impl Fn(&'a Value) -> Option<T>) -> Option<T> {
        let x = v.get(k).filter(|x| !x.is_null())?;
        let t = get(x);
        if t.is_none() && RUNNING.with(std::cell::Cell::get) > 0 {
            std::panic::resume_unwind(Box::new(WrongType { key: k.to_string(), want, got: kind(x), object: std::ptr::from_ref(v) as usize }));
        }
        t
    }

    pub fn str<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
        typed(v, k, "text", Value::as_str)
    }
    pub fn req_str<'a>(v: &'a Value, k: &str) -> Result<&'a str, CmdError> {
        str(v, k).ok_or_else(|| CmdError::Params(format!("`{k}` (string) is required")))
    }
    pub fn f32(v: &Value, k: &str) -> Option<f32> {
        typed(v, k, "a number (within ±3.4 × 10^38)", |x| x.as_f64().map(|x| x as f32).filter(|x| x.is_finite()))
    }
    pub fn req_f32(v: &Value, k: &str) -> Result<f32, CmdError> {
        f32(v, k).ok_or_else(|| CmdError::Params(format!("`{k}` (number) is required")))
    }
    /// A whole number from 0 (a fraction or a number below 0 is of another type: refused, it was cut or read as absent).
    pub fn u64(v: &Value, k: &str) -> Option<u64> {
        typed(v, k, "a whole number (0 or more)", |x| {
            x.as_u64().or_else(|| x.as_f64().filter(|f| *f >= 0.0 && f.is_finite() && f.fract() == 0.0).map(|f| f as u64))
        })
    }
    /// A whole number, negative or not.
    pub fn i64(v: &Value, k: &str) -> Option<i64> {
        typed(v, k, "a whole number", |x| {
            x.as_i64().or_else(|| x.as_f64().filter(|f| f.is_finite() && f.fract() == 0.0 && f.abs() < 9.0e18).map(|f| f as i64))
        })
    }
    pub fn bool(v: &Value, k: &str) -> Option<bool> {
        typed(v, k, "true or false", Value::as_bool)
    }

    /// WHIQ (item 67, rule A): a number of the range `lo..=hi` (`unit` after each number, e.g. " pt"): outside it, refused in
    /// words naming the range (it was moved into the range without a word). Absent: `None`.
    pub fn f32_in(v: &Value, k: &str, lo: f32, hi: f32, unit: &str) -> Result<Option<f32>, CmdError> {
        match f32(v, k) {
            Some(x) if !(lo..=hi).contains(&x) => Err(out_of(k, &x.to_string(), &lo.to_string(), &hi.to_string(), unit)),
            x => Ok(x),
        }
    }

    /// [`f32_in`] for a required number.
    pub fn req_f32_in(v: &Value, k: &str, lo: f32, hi: f32, unit: &str) -> Result<f32, CmdError> {
        f32_in(v, k, lo, hi, unit)?.ok_or_else(|| CmdError::Params(format!("`{k}` (number) is required")))
    }

    /// [`f32_in`] for a whole number.
    pub fn u64_in(v: &Value, k: &str, lo: u64, hi: u64) -> Result<Option<u64>, CmdError> {
        match u64(v, k) {
            Some(x) if !(lo..=hi).contains(&x) => Err(out_of(k, &x.to_string(), &lo.to_string(), &hi.to_string(), "")),
            x => Ok(x),
        }
    }

    fn out_of(k: &str, x: &str, lo: &str, hi: &str, unit: &str) -> CmdError {
        CmdError::Params(format!("`{k}` is from {lo}{unit} to {hi}{unit}; it was sent as {x}{unit}, so nothing was done"))
    }
    /// The `value` param, or the first positional-ish string.
    pub fn value(v: &Value) -> Option<&Value> {
        v.get("value")
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_bidi;
#[cfg(test)]
mod tests_fonts;
#[cfg(test)]
mod tests_input_limits;
#[cfg(test)]
mod tests_pictures;
#[cfg(test)]
mod tests_revision_checks;
#[cfg(test)]
mod tests_tracked_rows;
#[cfg(test)]
mod tests_typing;
#[cfg(test)]
mod tests_wordart;
