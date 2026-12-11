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
    use std::cell::RefCell;

    use serde_json::Value;

    use crate::CmdError;

    thread_local! {
        /// WHIQ (item 67, rule A): for each command running (a nested command has its own), the parameters it looked for that were
        /// sent as another type — read as absent before, so the command used its default or did nothing, without a word.
        static WRONG: RefCell<Vec<Vec<(String, &'static str, String)>>> = const { RefCell::new(Vec::new()) };
    }

    /// A command starts reading its parameters ([`crate::Session::run`]).
    pub(crate) fn begin() {
        WRONG.with(|w| w.borrow_mut().push(Vec::new()));
    }

    /// The command is done: the first parameter it looked for that was of another type (no other read of it succeeded), as the
    /// refusal to give.
    pub(crate) fn end() -> Option<CmdError> {
        let frame = WRONG.with(|w| w.borrow_mut().pop()).unwrap_or_default();
        frame.into_iter().next().map(|(k, want, got)| CmdError::Params(format!("`{k}` takes {want}; it was sent as {got}, so nothing was done")))
    }

    fn kind(x: &Value) -> String {
        match x {
            Value::String(s) => format!("text (\"{}\")", s.chars().take(40).collect::<String>()),
            Value::Bool(b) => format!("true / false ({b})"),
            Value::Number(n) => format!("the number {n}"),
            Value::Array(_) => "a list".to_string(),
            Value::Object(_) => "an object".to_string(),
            Value::Null => "null".to_string(),
        }
    }

    /// `k` was there with another type than the reader wanted.
    fn wrong(k: &str, want: &'static str, got: &Value) {
        WRONG.with(|w| {
            if let Some(f) = w.borrow_mut().last_mut()
                && !f.iter().any(|x| x.0 == k)
            {
                f.push((k.to_string(), want, kind(got)));
            }
        });
    }

    /// `k` was read as some type: a reader of another type that missed it was a probe, not a wrong input.
    fn read(k: &str) {
        WRONG.with(|w| {
            if let Some(f) = w.borrow_mut().last_mut() {
                f.retain(|x| x.0 != k);
            }
        });
    }

    /// The value of `k` for a typed reader: `None` when it is absent or null; when it is of another type, noted for the refusal.
    fn typed<'a, T>(v: &'a Value, k: &str, want: &'static str, get: impl Fn(&'a Value) -> Option<T>) -> Option<T> {
        let x = v.get(k).filter(|x| !x.is_null())?;
        match get(x) {
            Some(t) => {
                read(k);
                Some(t)
            }
            None => {
                wrong(k, want, x);
                None
            }
        }
    }

    pub fn str<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
        typed(v, k, "text", Value::as_str)
    }
    pub fn req_str<'a>(v: &'a Value, k: &str) -> Result<&'a str, CmdError> {
        str(v, k).ok_or_else(|| CmdError::Params(format!("`{k}` (string) is required")))
    }
    pub fn f32(v: &Value, k: &str) -> Option<f32> {
        typed(v, k, "a number", |x| x.as_f64().map(|x| x as f32).filter(|x| x.is_finite()))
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
mod tests_revision_checks;
#[cfg(test)]
mod tests_tracked_rows;
#[cfg(test)]
mod tests_typing;
#[cfg(test)]
mod tests_wordart;
