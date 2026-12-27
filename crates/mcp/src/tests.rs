//! An MCP client doing realistic tasks through the protocol only, checking results via MCP.

use serde_json::{Value, json};

use crate::{Headless, Server};

fn call(s: &mut Server, id: u64, method: &str, params: Value) -> Value {
    let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
    let r = s.handle_line(&line).expect("reply");
    serde_json::from_str(&r).expect("json")
}

fn tool(s: &mut Server, name: &str, args: Value) -> Value {
    let r = call(s, 9, "tools/call", json!({"name": name, "arguments": args}));
    let res = &r["result"];
    assert_eq!(res["isError"], false, "{name}: {res}");
    let text = res["content"][0]["text"].as_str().unwrap_or("null");
    serde_json::from_str(text).unwrap_or(Value::String(text.to_string()))
}

#[test]
fn lifecycle_and_tools() {
    let mut s = Server::new(Box::new(Headless::default()));
    let init = call(&mut s, 1, "initialize", json!({"protocolVersion": "2025-06-18"}));
    assert_eq!(init["result"]["serverInfo"]["name"], "wordcraft");
    assert!(s.handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
    let tools = call(&mut s, 2, "tools/list", json!({}));
    assert!(tools["result"]["tools"].as_array().unwrap().len() >= 12);
    let bad = call(&mut s, 3, "nope", json!({}));
    assert!(bad["error"].is_object());
    assert!(s.handle_line("{not json").unwrap().contains("parse error"));
}

#[test]
fn agent_writes_a_formatted_document() {
    let mut s = Server::new(Box::new(Headless::default()));
    tool(&mut s, "new", json!({}));
    tool(&mut s, "execute", json!({"command": "text.insert", "params": {"text": "Quarterly Report"}}));
    tool(&mut s, "execute", json!({"command": "para.style", "params": {"style": "Heading 1"}}));
    tool(&mut s, "execute", json!({"command": "text.newParagraph"}));
    tool(
        &mut s,
        "execute",
        json!({"command": "text.insert", "params": {"text": "Sales grew strongly this quarter.\nCosts fell.", "paragraphs": true}}),
    );
    tool(&mut s, "execute", json!({"command": "select.text", "params": {"text": "strongly"}}));
    tool(&mut s, "execute", json!({"command": "format.bold"}));
    tool(&mut s, "batch", json!({"commands": [{"command": "caret.docEnd"}, {"command": "insert.table", "params": {"rows": 2, "cols": 2}}]}));
    let doc = tool(&mut s, "inspect", json!({}));
    let blocks = doc["blocks"].as_array().unwrap();
    assert_eq!(blocks[0]["style"], "Heading1");
    assert_eq!(blocks[0]["text"], "Quarterly Report");
    let runs = blocks[1]["runs"].as_array().unwrap();
    assert!(runs.iter().any(|r| r["props"]["bold"] == true));
    assert!(blocks.iter().any(|b| b["type"] == "table"));
    let text = tool(&mut s, "execute", json!({"command": "document.text", "params": {}}));
    assert!(text["text"].as_str().unwrap().contains("Costs fell."));
    let r = call(&mut s, 10, "tools/call", json!({"name": "render", "arguments": {"page": 1, "scale": 0.5}}));
    assert_eq!(r["result"]["content"][0]["type"], "image");
    let r = call(&mut s, 11, "tools/call", json!({"name": "screenshot", "arguments": {}}));
    assert_eq!(r["result"]["isError"], true);
    // (item 29.8) the catalogue's coverage is the CLI's (wordcraft-cli parity), not a tool
    assert!(call(&mut s, 12, "tools/call", json!({"name": "parity", "arguments": {}}))["result"]["isError"] == true);
}

#[test]
fn resources() {
    let mut s = Server::new(Box::new(Headless::default()));
    let l = call(&mut s, 1, "resources/list", json!({}));
    assert_eq!(l["result"]["resources"].as_array().unwrap().len(), 2);
    let r = call(&mut s, 2, "resources/read", json!({"uri": "wordcraft://document"}));
    assert!(r["result"]["contents"][0]["text"].as_str().unwrap().contains("blocks"));
}

/// A backend standing in for a running app: it answers `ui.render` and `ui.screenshot` with a
/// PNG in the reply and records what it was asked.
struct FakeApp {
    calls: std::sync::Arc<std::sync::Mutex<Vec<(String, Value)>>>,
}

impl crate::backend::Backend for FakeApp {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.calls.lock().unwrap().push((method.to_string(), params.clone()));
        match method {
            "ui.render" | "ui.screenshot" => Ok(json!({"png": wordcraft_engine::cmd::insert::base64_encode(b"\x89PNG"), "width": 1, "height": 1})),
            other => Err(format!("unexpected {other}")),
        }
    }
    fn has_ui(&self) -> bool {
        true
    }
    fn describe(&self) -> String {
        "fake app".into()
    }
}

/// With an app attached, pictures travel inside the reply: the bridge never writes a file with a
/// predictable name into the shared temporary folder (another user could plant a link there).
#[test]
fn render_and_screenshot_through_the_app_use_no_temp_file() {
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut s = Server::new(Box::new(FakeApp { calls: calls.clone() }));
    for (tool, method) in [("render", "ui.render"), ("screenshot", "ui.screenshot")] {
        // (item 64: screenshot takes no page — the argument was ignored; an unknown argument is now refused)
        let args = if tool == "render" { json!({"page": 1}) } else { json!({}) };
        let r = call(&mut s, 10, "tools/call", json!({"name": tool, "arguments": args}));
        let content = &r["result"]["content"];
        assert_eq!(r["result"]["isError"], false, "{tool}: {r}");
        assert_eq!(content[0]["type"], "image", "{tool}");
        assert_eq!(content[0]["data"], wordcraft_engine::cmd::insert::base64_encode(b"\x89PNG"), "{tool}");
        let (m, params) = calls.lock().unwrap().pop().expect("one call");
        assert_eq!(m, method);
        assert!(params.get("path").is_none(), "{tool} asked for a file: {params}");
    }
}

/// WHIQ: the tools that drive the desktop app's window are listed only with an app attached. The headless server
/// hides them (an agent there could only get an error from them); a call to one still answers that it needs the app.
/// WHIQ (2026-11-27): the tools that need the desktop app are not listed headless — hidden, not removed: a call still
/// answers that it needs the app — and are listed, with their annotations, when the app is attached. The names are written
/// out here, not read from `whiq::DESKTOP_ONLY`, so a tool left out of it fails this test.
#[test]
fn desktop_only_tools_are_listed_only_with_the_app() {
    let hidden = ["screenshot", "click", "key", "ui_inspect"];
    let names = |s: &mut Server| -> Vec<String> {
        let r = call(s, 2, "tools/list", json!({}));
        r["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect()
    };
    let all: Vec<String> =
        crate::whiq::tool_definitions().as_array().unwrap().iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect();
    let mut headless = Server::new(Box::new(Headless::default()));
    let want: Vec<String> = all.iter().filter(|n| !hidden.contains(&n.as_str())).cloned().collect();
    assert_eq!(names(&mut headless), want, "headless: every tool but the desktop-only ones");
    for (n, args) in [("screenshot", json!({})), ("click", json!({"x": 1, "y": 1})), ("key", json!({"key": "a"})), ("ui_inspect", json!({}))] {
        let r = call(&mut headless, 3, "tools/call", json!({"name": n, "arguments": args}));
        assert_eq!(r["result"]["structuredContent"]["error"]["code"], "unsupported", "{n} still answers that it needs the app: {r}");
    }
    let mut app = Server::new(Box::new(FakeApp { calls: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())) }));
    assert_eq!(names(&mut app), all, "with the app every tool, as before");
    // the contract's per-tool checks (tests/mcp-contract) see only what is listed headless: the hidden ones are checked here
    let tools = call(&mut app, 4, "tools/list", json!({}))["result"]["tools"].as_array().unwrap().clone();
    for n in hidden {
        let t = tools.iter().find(|t| t["name"] == n).unwrap();
        for k in ["readOnlyHint", "destructiveHint", "idempotentHint", "openWorldHint"] {
            assert!(t["annotations"][k].is_boolean(), "{n}: {k}");
        }
        let reads = ["screenshot", "ui_inspect"].contains(&n);
        assert_eq!(t["annotations"]["readOnlyHint"], reads, "{n}");
        if reads {
            assert_eq!(t["annotations"]["destructiveHint"], false, "{n}");
        }
        assert!(t["inputSchema"]["properties"]["caller"].is_object(), "{n} takes caller");
    }
}

/// WHIQ: the same through the stdio loop the CLI runs (`runtime::serve`), whose quick `tools/list` reads `Shared::has_ui`
/// (set by the CLI before the loop starts): hidden headless, listed with an app.
#[test]
fn the_stdio_loop_lists_desktop_only_tools_only_with_the_app() {
    let listed = |has_ui: bool| -> Vec<String> {
        let shared = crate::runtime::SharedState::default();
        shared.lock().unwrap().has_ui = has_ui;
        let worker = shared.clone();
        let make = move || {
            let b: Box<dyn crate::backend::Backend> = if has_ui {
                Box::new(FakeApp { calls: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())) })
            } else {
                Box::new(Headless::default())
            };
            Server::new(b).with_shared(worker)
        };
        let input = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":{}}\n";
        let mut out = Vec::new();
        crate::runtime::serve(make, shared, Default::default(), Default::default(), std::io::Cursor::new(input.as_bytes().to_vec()), &mut out)
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        let r: Value = serde_json::from_str(text.lines().find(|l| l.contains("\"tools\"")).expect("a tools/list answer")).unwrap();
        r["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect()
    };
    let headless = listed(false);
    assert!(
        !headless.iter().any(|n| ["screenshot", "click", "key", "ui_inspect"].contains(&n.as_str())) && headless.iter().any(|n| n == "render"),
        "{headless:?}"
    );
    let app = listed(true);
    assert!(["screenshot", "click", "key", "ui_inspect"].iter().all(|n| app.iter().any(|t| t == n)), "{app:?}");
}

/// #40: a headless session never reads or writes the person's custom dictionary file: an agent's
/// Add to Dictionary stays in memory (only the desktop app saves the dictionary).
#[test]
fn headless_sessions_keep_the_dictionary_in_memory() {
    let mut h = Headless::default();
    assert!(h.session.user_dict_path.is_none());
    let mut s = Server::new(Box::new(Headless::default()));
    tool(&mut s, "execute", json!({"command": "review.addToDictionary", "params": {"word": "zxqmcpword"}}));
    h.session.run("review.addToDictionary", &json!({"word": "zxqmcpword2"})).expect("added");
    assert!(h.session.user_dict_path.is_none());
}

/// A backend whose paragraph break is refused while text insertion would succeed.
struct RefusesParagraph {
    calls: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl crate::backend::Backend for RefusesParagraph {
    fn call(&mut self, _method: &str, params: Value) -> Result<Value, String> {
        let command = params["command"].as_str().unwrap_or("").to_string();
        self.calls.lock().unwrap().push(command.clone());
        match command.as_str() {
            "text.newParagraph" => Err("paragraph break refused".into()),
            _ => Ok(json!({"ok": true})),
        }
    }
    fn has_ui(&self) -> bool {
        false
    }
    fn describe(&self) -> String {
        "refuses paragraphs".into()
    }
}

/// #1356: a refused paragraph break is reported and the next line is not typed after it.
#[test]
fn type_text_stops_at_a_refused_paragraph_break() {
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut s = Server::new(Box::new(RefusesParagraph { calls: calls.clone() }));
    let r = call(
        &mut s,
        11,
        "tools/call",
        json!({"name": "execute", "arguments": {"command": "text.insert", "params": {"text": "one\ntwo", "paragraphs": true}}}),
    );
    assert_eq!(r["result"]["isError"], true, "{r}");
    assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("paragraph break refused"), "{r}");
    assert_eq!(*calls.lock().unwrap(), vec!["text.insert", "text.newParagraph"]);
}

/// A headless session whose `nth` run of `command` fails (or, with `panics`, runs and then
/// panics): a call that breaks half way, for "Undo the call".
struct Faulty {
    inner: Headless,
    command: &'static str,
    nth: usize,
    seen: usize,
    panics: bool,
}

impl Faulty {
    fn server(command: &'static str, nth: usize, panics: bool) -> Server {
        Server::new(Box::new(Faulty { inner: Headless::default(), command, nth, seen: 0, panics }))
    }
}

impl crate::backend::Backend for Faulty {
    #[allow(clippy::panic)]
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let hit = params["command"] == self.command && {
            self.seen += 1;
            self.seen == self.nth
        };
        if hit && !self.panics {
            return Err(format!("{} refused", self.command));
        }
        let r = self.inner.call(method, params);
        if hit {
            std::panic::panic_any("half way");
        }
        r
    }
    fn has_ui(&self) -> bool {
        false
    }
    fn describe(&self) -> String {
        "faulty headless session".into()
    }
    fn snapshot(&mut self) -> Option<crate::recover::Snapshot> {
        self.inner.snapshot()
    }
    fn author(&self) -> Option<String> {
        self.inner.author()
    }
    fn begin_call(&mut self) {
        self.inner.begin_call()
    }
    fn rollback_call(&mut self) -> bool {
        self.inner.rollback_call()
    }
    fn end_call(&mut self) {
        self.inner.end_call()
    }
    fn has_handles(&self) -> bool {
        self.inner.has_handles()
    }
    fn active_document(&self) -> Option<String> {
        self.inner.active_document()
    }
    fn select_document(&mut self, handle: &str) -> Result<(), Vec<String>> {
        self.inner.select_document(handle)
    }
    fn open_slot(&mut self) {
        self.inner.open_slot()
    }
    fn copy_slot(&mut self) -> bool {
        self.inner.copy_slot()
    }
    fn end_open(&mut self, opened: bool) {
        self.inner.end_open(opened)
    }
}

fn tool_err(s: &mut Server, name: &str, args: Value) -> Value {
    let r = call(s, 12, "tools/call", json!({"name": name, "arguments": args}));
    assert_eq!(r["result"]["isError"], true, "{name} should fail: {r}");
    r["result"]["structuredContent"]["error"].clone()
}

/// The call panics half way (in MCP code, not in an engine command): what comes back to the
/// runtime, which answers it.
fn panicked(s: &mut Server, name: &str, args: Value) -> crate::whiq::Panicked {
    let line = json!({"jsonrpc": "2.0", "id": 13, "method": "tools/call", "params": {"name": name, "arguments": args}}).to_string();
    let p = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.handle_line(&line))).expect_err("the call panics");
    *p.downcast::<crate::whiq::Panicked>().expect("the call's panic, passed on")
}

fn text(s: &mut Server) -> String {
    tool(s, "execute", json!({"command": "document.text", "params": {}}))["text"].as_str().unwrap_or("").trim_end().to_string()
}

/// "Undo the call": type_text {paragraphs: true} that fails on its third line types nothing; the
/// selection and the undo history are as before it.
#[test]
fn type_text_that_fails_half_way_types_nothing() {
    // text.insert runs: 1 "Before", 2 "one", 3 "two", 4 "three" (refused).
    let mut s = Faulty::server("text.insert", 4, false);
    tool(&mut s, "execute", json!({"command": "text.insert", "params": {"text": "Before"}}));
    let e = tool_err(&mut s, "execute", json!({"command": "text.insert", "params": {"text": "one\ntwo\nthree", "paragraphs": true}}));
    assert_eq!((e["rolled_back"].as_bool(), e["typed_paragraphs"].as_u64()), (Some(true), Some(0)), "{e}");
    assert!(e["next_step"].as_str().unwrap().contains("nothing of this call was applied"), "{e}");
    assert!(e["reason"].as_str().unwrap().contains("paragraph 3 of 3"), "{e}");
    assert_eq!(text(&mut s), "Before");
    // The call left no undo step: one undo takes back the typing before it, redo brings it back.
    tool(&mut s, "execute", json!({"command": "edit.undo"}));
    assert_eq!(text(&mut s), "");
    tool(&mut s, "execute", json!({"command": "edit.redo"}));
    assert_eq!(text(&mut s), "Before");
}

/// "Undo the call": a panic half way through a call leaves the live document as it was before
/// the call (and the caller's name is put back), and says so to the runtime.
#[test]
fn a_panic_half_way_leaves_the_document_as_it_was() {
    // text.insert runs: 1 "Before", 2 "one", 3 "two" (runs, then panics).
    let mut s = Faulty::server("text.insert", 3, true);
    tool(&mut s, "execute", json!({"command": "text.insert", "params": {"text": "Before"}}));
    let author = s.backend().author();
    let p = panicked(&mut s, "execute", json!({"command": "text.insert", "params": {"text": "one\ntwo", "paragraphs": true}, "caller": "Reviewer"}));
    assert!(p.undone);
    assert_eq!(p.message, "half way");
    assert_eq!(s.backend().author(), author);
    assert_eq!(text(&mut s), "Before");
    tool(&mut s, "execute", json!({"command": "text.insert", "params": {"text": "!"}}));
    assert_eq!(text(&mut s), "Before!");
}

/// "Undo the call": an open that panics half way brings back the document it set aside.
#[test]
fn an_open_that_panics_brings_back_the_open_document() {
    let mut s = Faulty::server("file.new", 1, true);
    tool(&mut s, "execute", json!({"command": "text.insert", "params": {"text": "Keep"}}));
    let active = s.backend().active_document();
    assert!(panicked(&mut s, "new", json!({})).undone);
    assert_eq!(s.backend().active_document(), active);
    assert_eq!(text(&mut s), "Keep");
}

/// "Undo the call": an open into the blank document that panics after reading the file leaves
/// the blank, untouched document (no file behind it: a save can't overwrite the file with it).
#[test]
fn an_open_into_the_blank_document_that_panics_leaves_it_blank() {
    let dir = std::env::temp_dir().join(format!("wordcraft-mcp-undo-open-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("on-disk.docx");
    let mut w = Server::new(Box::new(Headless::default()));
    tool(&mut w, "execute", json!({"command": "text.insert", "params": {"text": "On disk"}}));
    tool(&mut w, "save", json!({"path": path.to_string_lossy(), "overwrite": true}));
    let mut s = Faulty::server("file.open", 1, true);
    let active = s.backend().active_document();
    assert!(panicked(&mut s, "open", json!({"path": path.to_string_lossy()})).undone);
    assert_eq!(s.backend().active_document(), active);
    assert_eq!(text(&mut s), "");
    let snap = s.backend().snapshot().unwrap();
    assert!(snap.path.is_none() && !snap.dirty, "{:?}", snap.path);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A refused comparison leaves the document as it was (item 64: the command review.compare; the tool compare_documents, whose own
/// change report could fail after the comparison, was removed).
#[test]
fn a_refused_comparison_leaves_the_document_as_it_was() {
    let dir = std::env::temp_dir().join(format!("wordcraft-mcp-undo-compare-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let revised = dir.join("revised.docx");
    let mut w = Server::new(Box::new(Headless::default()));
    tool(&mut w, "execute", json!({"command": "text.insert", "params": {"text": "The revised text"}}));
    tool(&mut w, "save", json!({"path": revised.to_string_lossy(), "overwrite": true}));
    // (item 64: Review > Compare is the command review.compare; compare_documents, the tool, was removed) a compare that stops
    // half way leaves the document as it was
    let mut s = Faulty::server("review.compare", 1, false);
    tool(&mut s, "execute", json!({"command": "text.insert", "params": {"text": "The original text"}}));
    let before = tool(&mut s, "inspect", json!({}));
    let e = tool_err(&mut s, "execute", json!({"command": "review.compare", "params": {"path": revised.to_string_lossy()}}));
    assert!(e.to_string().contains("refused"), "{e}");
    assert_eq!(tool(&mut s, "inspect", json!({})), before);
    let _ = std::fs::remove_dir_all(&dir);
}

/// "Undo the call": a save that fails after stamping the caller as the document's creator takes
/// the stamp back.
#[test]
fn a_failed_save_takes_back_the_creator_it_stamped() {
    let mut s = Faulty::server("file.save", 1, false);
    tool(&mut s, "execute", json!({"command": "text.insert", "params": {"text": "Unsaved"}}));
    let e = tool_err(&mut s, "save", json!({"path": "never-written.docx", "caller": "Reviewer"}));
    assert_eq!(e["rolled_back"], true, "{e}");
    let p = tool(&mut s, "execute", json!({"command": "file.properties"}));
    assert!(p["creator"].as_str().is_none_or(str::is_empty), "{p}");
    assert_eq!(text(&mut s), "Unsaved");
}

/// Item 64.4 (owner 2026-12-10): a failed command undoes the whole batch, as GridCraft's does (it kept the commands before it); with
/// keepGoing what worked is kept.
#[test]
fn a_failed_batch_command_undoes_the_batch() {
    let mut s = Faulty::server("text.insert", 2, false);
    let e = tool_err(
        &mut s,
        "batch",
        json!({"commands": [{"command": "text.insert", "params": {"text": "undone"}}, {"command": "text.insert", "params": {"text": " failed"}}]}),
    );
    assert_eq!(e["failed_at"], 1, "{e}");
    assert_eq!(e["rolled_back"], true, "{e}");
    assert!(e["next_step"].as_str().unwrap().contains("nothing of the batch was kept"), "{e}");
    assert_eq!(text(&mut s), "");
    let mut s = Faulty::server("text.insert", 2, false);
    tool(
        &mut s,
        "batch",
        json!({"commands": [{"command": "text.insert", "params": {"text": "kept"}}, {"command": "text.insert", "params": {"text": " failed"}}], "keepGoing": true}),
    );
    assert_eq!(text(&mut s), "kept");
}

/// item 29.8: the tools the agent has (17, and two marked for the platform), the documents a call touched, what a save of a Word file
/// would drop, the lifecycle commands left to their tools, and the change list and a check run paged as reads.
#[test]
fn sixteen_tools_and_what_each_answer_says() {
    let mut s = Server::new(Box::new(Headless::default()));
    let list = call(&mut s, 2, "tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().filter(|t| t["_meta"]["whiq/audience"].is_null()).filter_map(|t| t["name"].as_str()).collect();
    let mut want = vec![
        "list_commands",
        "execute",
        "batch",
        "new",
        "open",
        "save",
        "close",
        "inspect",
        "export_markdown",
        "render",
        "server_status",
        "job_status",
        "cancel",
    ];
    let mut got = names.clone();
    want.sort_unstable();
    got.sort_unstable();
    assert_eq!(got, want);
    let platform: Vec<&str> = tools.iter().filter(|t| t["_meta"]["whiq/audience"] == "platform").filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(platform, ["evict", "render_preview"]);

    let dir = std::env::temp_dir().join(format!("wordcraft-mcp-298-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let doc = tool(&mut s, "new", json!({}));
    let h = doc["document"].as_str().unwrap().to_string();
    assert_eq!(doc["documents_touched"]["opened"], json!([{"document": h, "path": null}]), "a new document has no file: {doc}");
    assert_eq!(doc["documents_touched"]["active"], json!(h), "{doc}");
    let v = tool(&mut s, "execute", json!({"command": "text.insert", "params": {"text": "Alpha\nBeta", "paragraphs": true}}));
    assert_eq!(v["documents_touched"], json!({"changed": [h]}), "{v}");
    assert!(tool(&mut s, "inspect", json!({})).get("documents_touched").is_none(), "a read touches nothing");
    let path = dir.join("a.docx");
    let v = tool(&mut s, "save", json!({"path": path.to_str().unwrap(), "overwrite": true}));
    assert_eq!(v["documents_touched"]["saved"][0]["document"], json!(h), "{v}");
    let v = tool(&mut s, "save", json!({"path": dir.join("a.pdf").to_str().unwrap(), "pages": "1", "overwrite": true}));
    assert!(v.get("documents_touched").is_none() && v["pages"] == 1, "a PDF is a copy: {v}");

    // a document of ours opens with nothing to drop, and its answer names its file; a Word file with a part nothing refers to says so
    let v = tool(&mut s, "open", json!({"path": path.to_str().unwrap()}));
    assert!(v.get("would_drop").is_none() && v.get("save_check").is_none(), "{v}");
    let opened = v["document"].clone();
    assert_eq!(v["documents_touched"]["opened"], json!([{"document": opened, "path": path.to_str().unwrap()}]), "{v}");
    assert_eq!(v["documents_touched"]["active"], opened, "{v}");
    // a close says what it closed and the document of the caller's now active — not the blank Word keeps in place of the last one
    let c = tool(&mut s, "close", json!({"document": opened, "discard": true}));
    assert_eq!(c["documents_touched"], json!({"closed": [opened], "active": h}), "{c}");
    let c = tool(&mut s, "close", json!({"document": h, "discard": true}));
    assert_eq!(c["documents_touched"], json!({"closed": [h]}), "{c}");
    let src = std::fs::read(&path).unwrap();
    let mut z = zip::ZipWriter::new_append(std::io::Cursor::new(src)).unwrap();
    z.start_file("customXml/item9.xml", zip::write::SimpleFileOptions::default()).unwrap();
    std::io::Write::write_all(&mut z, b"<root>kept?</root>").unwrap();
    let odd = dir.join("odd.docx");
    std::fs::write(&odd, z.finish().unwrap().into_inner()).unwrap();
    let v = tool(&mut s, "open", json!({"path": odd.to_str().unwrap()}));
    assert!(v["would_drop"].to_string().contains("customXml/item9.xml"), "{v}");
    assert!(v["next_step"].as_str().unwrap().contains("would_drop"), "{v}");
    // (WHIQ item 30) a bare `&` opens what comes before it, says so once in next_step with what a save drops; damage before the
    // text begins is refused as a damaged file, not as a missing one
    let damaged = |name: &str, xml: &str| {
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        z.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut z, xml.as_bytes()).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, z.finish().unwrap().into_inner()).unwrap();
        p
    };
    let w = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
    let p = damaged(
        "amp.docx",
        &format!("<w:document {w}><w:body><w:p><w:r><w:t>Alpha</w:t></w:r></w:p><w:p><w:r><w:t>Smith & Sons</w:t></w:r></w:p></w:body></w:document>"),
    );
    let v = tool(&mut s, "open", json!({"path": p.to_str().unwrap()}));
    assert!(v["damaged"].as_str().unwrap().contains("the text before the damage opened"), "{v}");
    assert!(v["would_drop"].to_string().contains("word/document.xml not compared"), "{v}");
    let step = v["next_step"].as_str().unwrap();
    assert!(step.contains("damaged") && step.contains("would_drop"), "one next step says both: {v}");
    let p = damaged("broken.docx", &format!("& <w:document {w}><w:body/></w:document>"));
    let r = call(&mut s, 18, "tools/call", json!({"name": "open", "arguments": {"path": p.to_str().unwrap()}}));
    let e = &r["result"]["structuredContent"];
    assert!(r["result"]["isError"] == true && e["error"]["code"] != "not_found", "{r}");
    assert!(e.to_string().contains("damaged"), "{r}");
    let notes = dir.join("notes.docx");
    std::fs::write(&notes, "plain text named .docx").unwrap();
    let r = call(&mut s, 19, "tools/call", json!({"name": "open", "arguments": {"path": notes.to_str().unwrap()}}));
    assert!(
        r["result"]["isError"] == true && r["result"]["structuredContent"].get("save_check").is_none(),
        "a text file named .docx is refused: {r}"
    );

    // a lifecycle command is its tool's, in execute and in a batch
    let r = call(&mut s, 20, "tools/call", json!({"name": "execute", "arguments": {"command": "file.open", "params": {"path": "x.docx"}}}));
    assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("is the tool `open`"), "{r}");
    let r = call(
        &mut s,
        21,
        "tools/call",
        json!({"name": "batch", "arguments": {"commands": [{"command": "text.insert", "params": {"text": "x"}}, {"command": "file.saveAs", "params": {"path": "y.docx"}}]}}),
    );
    assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("is the tool `save`"), "{r}");

    // forty tracked changes listed whole (a read pages by size; the list rule of a changing call cut at 25)
    tool(&mut s, "new", json!({}));
    let lines: Vec<String> = (0..40).map(|i| format!("Line {i}")).collect();
    tool(&mut s, "execute", json!({"command": "text.insert", "params": {"text": lines.join("\n"), "paragraphs": true}}));
    // (item 64: tracked edits made as in Word — Track Changes on, the words selected and typed over — and listed by the command)
    let mut ops = vec![json!({"command": "review.trackChanges", "params": {"value": true}})];
    for i in 0..40 {
        ops.push(json!({"command": "select.text", "params": {"text": format!("Line {i}")}}));
        ops.push(json!({"command": "text.insert", "params": {"text": format!("Row {i}")}}));
    }
    tool(&mut s, "batch", json!({"commands": ops}));
    let ch = tool(&mut s, "execute", json!({"command": "review.changeReport", "params": {}}));
    assert_eq!(ch["changes"].as_array().unwrap().len(), 80, "{}", &ch.to_string()[..300]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// (item 29.8, blind review) The calls that only read are declared for the platform (its Plan mode and read-only advisor): the command
/// the read-only tool it replaced ran, the change list, a check run — and the command changes nothing.
#[test]
fn the_calls_that_only_read_are_declared() {
    let mut s = Server::new(Box::new(Headless::default()));
    let tools = call(&mut s, 1, "tools/list", json!({}));
    let def = |n: &str| tools["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == n).cloned().unwrap();
    let rc = json!(crate::whiq::READ_COMMANDS);
    assert_eq!(def("execute")["_meta"]["whiq/reads_when"], json!({"command": rc, "params.out": [null]}));
    assert_eq!(def("batch")["_meta"]["whiq/reads_when"], json!({"commands[].command": rc, "commands[].params.out": [null]}));
    assert!(def("save")["_meta"].get("whiq/reads_when").is_none());
    // (point 162) a find reads; a close reads unless it discards
    assert!(crate::whiq::READ_COMMANDS.contains(&"edit.find"));
    assert_eq!(def("close")["_meta"]["whiq/writes_when"], json!(["discard"]));
    assert!(def("save")["_meta"].get("whiq/writes_when").is_none() && def("execute")["_meta"].get("whiq/writes_when").is_none());
    tool(&mut s, "new", json!({}));
    tool(&mut s, "execute", json!({"command": "text.insert", "params": {"text": "Alpha"}}));
    let v = tool(&mut s, "execute", json!({"command": "document.text", "params": {}}));
    assert!(v.get("documents_touched").is_none() && v.to_string().contains("Alpha"), "{v}");
}

/// (item 29.8, blind review) The lifecycle commands are their tools, file.saveTemplate too.
#[test]
fn save_template_is_the_save_tool() {
    let mut s = Server::new(Box::new(Headless::default()));
    tool(&mut s, "new", json!({}));
    let r = call(&mut s, 9, "tools/call", json!({"name": "execute", "arguments": {"command": "file.saveTemplate", "params": {"path": "x.dotx"}}}));
    assert_eq!(r["result"]["isError"], true, "{r}");
    assert!(r["result"]["structuredContent"]["error"]["reason"].as_str().unwrap().contains("`save`"), "{r}");
}

/// WHIQ (review of item 64): a command's parameters are the ones it reads, by their own names — view.ruler takes `value`, chart.legend
/// `pos` (its synonym `position` went); select.text with text in another case is refused with the way to ask for it (it was selected,
/// its match said "exact"); a comparison shown in a new document leaves the open one as it was, under its handle.
#[test]
fn parameters_by_their_names_and_a_comparison_beside_the_open_document() {
    let mut s = Server::new(Box::new(Headless::default()));
    let doc = tool(&mut s, "new", json!({}));
    let h = doc["document"].as_str().unwrap().to_string();
    tool(&mut s, "execute", json!({"command": "text.insert", "params": {"text": "Hello world"}}));
    tool(&mut s, "execute", json!({"command": "view.ruler", "params": {"value": false}}));
    let e = tool_err(&mut s, "execute", json!({"command": "readAloud.speed", "params": {"rate": 2}}));
    assert!(e["reason"].as_str().unwrap_or("").contains("`rate` is not read by `readAloud.speed`"), "{e}");
    let e = tool_err(&mut s, "execute", json!({"command": "select.text", "params": {"text": "WORLD"}}));
    assert_eq!(e["code"], "not_found", "{e}");
    assert!(e["next_step"].as_str().unwrap_or("").contains("matchCase: false"), "{e}");
    let v = tool(&mut s, "execute", json!({"command": "select.text", "params": {"text": "WORLD", "matchCase": false}}));
    assert_eq!(v["match"]["kind"], "case", "{v}");
    // the comparison is a new document; the open one keeps its text and its handle
    let v = tool(&mut s, "execute", json!({"command": "review.compare", "params": {"text": "Hello there world", "showIn": "new"}}));
    let new = v["documents_touched"]["opened"][0]["document"].as_str().unwrap_or_default().to_string();
    assert!(!new.is_empty() && new != h, "the comparison has a handle of its own: {v}");
    let md = tool(&mut s, "export_markdown", json!({"document": h, "markup": false}));
    assert!(md.to_string().contains("Hello world") && !md.to_string().contains("there"), "the open document is as it was: {md}");
}

/// Ledger point 121 (2026-12-21): a document saved, then exported as a PDF, closes without "unsaved changes" — the export leaves
/// the document as it was, as Word's does. The platform passes `caller` on every call.
#[test]
fn a_pdf_export_after_a_save_leaves_nothing_unsaved() {
    let mut s = Server::new(Box::new(Headless::default()));
    let dir = std::env::temp_dir().join(format!("wordcraft-mcp-121-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    tool(&mut s, "new", json!({"caller": "Ann Example"}));
    tool(&mut s, "execute", json!({"command": "text.insert", "params": {"text": "Alpha"}, "caller": "Ann Example"}));
    let docx = dir.join("a.docx");
    tool(&mut s, "save", json!({"path": docx.to_str().unwrap(), "overwrite": true, "caller": "Ann Example"}));
    let v = tool(&mut s, "save", json!({"path": dir.join("a.pdf").to_str().unwrap(), "overwrite": true, "caller": "Ann Example"}));
    assert!(v.get("documents_touched").is_none(), "a PDF is a copy: nothing of the document changes: {v}");
    let c = tool(&mut s, "close", json!({"caller": "Ann Example"}));
    assert_eq!(c["closed"], true, "{c}");
    std::fs::remove_dir_all(&dir).ok();
}

/// Point 121, the other path: a new document with no creator exported straight to PDF is not stamped (nothing changes), and a
/// save of the document itself still names the caller as its creator.
#[test]
fn a_pdf_export_stamps_nothing_and_a_save_still_names_the_creator() {
    let mut s = Server::new(Box::new(Headless::default()));
    let dir = std::env::temp_dir().join(format!("wordcraft-mcp-121b-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    tool(&mut s, "new", json!({"caller": "Ann Example"}));
    tool(&mut s, "execute", json!({"command": "text.insert", "params": {"text": "Alpha"}, "caller": "Ann Example"}));
    let docx = dir.join("b.docx");
    tool(&mut s, "save", json!({"path": docx.to_str().unwrap(), "overwrite": true, "caller": "Ann Example"}));
    tool(&mut s, "execute", json!({"command": "text.insert", "params": {"text": " more"}, "caller": "Ann Example"}));
    let undo_before = tool(&mut s, "execute", json!({"command": "edit.undoHistory", "params": {}, "caller": "Ann Example"}));
    tool(&mut s, "save", json!({"path": dir.join("b.pdf").to_str().unwrap(), "overwrite": true, "caller": "Ann Example"}));
    let undo_after = tool(&mut s, "execute", json!({"command": "edit.undoHistory", "params": {}, "caller": "Ann Example"}));
    assert_eq!(undo_before, undo_after, "the export adds no undo step");
    let info = tool(&mut s, "execute", json!({"command": "file.info", "params": {}, "caller": "Ann Example"}));
    assert_eq!(info["properties"]["creator"], "Ann Example", "the .docx save named its creator: {info}");
    std::fs::remove_dir_all(&dir).ok();
}

/// Ledger point 124 (2026-12-21): a Word shape whose outline and fill come from its style (`wps:style`) — a cloud callout named
/// "Cloud callout", outline accent1 shaded 15 % — moved and given a shadow keeps its name and its style block, and its outline and
/// fill are not written as fixed colours; the untouched star keeps its name, and the Selection Pane lists both as the file names them.
#[test]
fn a_shape_moved_and_shadowed_keeps_its_name_and_its_style() {
    use std::io::Write as _;
    let dir = std::env::temp_dir().join(format!("wordcraft-mcp-124-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ns = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
    let shape = |id: u32, name: &str, prst: &str, x: i64| {
        format!(
            r#"<w:r><w:drawing><wp:anchor distT="0" distB="0" distL="114300" distR="114300" simplePos="0" relativeHeight="{id}" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column"><wp:posOffset>{x}</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV><wp:extent cx="1270000" cy="762000"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapNone/><wp:docPr id="{id}" name="{name}"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1270000" cy="762000"/></a:xfrm><a:prstGeom prst="{prst}"><a:avLst/></a:prstGeom></wps:spPr><wps:style><a:lnRef idx="2"><a:schemeClr val="accent1"><a:shade val="15000"/></a:schemeClr></a:lnRef><a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef><a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></wps:style><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>"#
        )
    };
    let doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {ns}><w:body><w:p>{}{}<w:r><w:t>Shapes</w:t></w:r></w:p></w:body></w:document>"#,
        shape(1, "Cloud callout", "cloudCallout", 0),
        shape(2, "Star", "star5", 2_000_000)
    );
    let path = dir.join("shapes.docx");
    {
        let f = std::fs::File::create(&path).unwrap();
        let mut z = zip::ZipWriter::new(f);
        let o = zip::write::SimpleFileOptions::default();
        for (n, x) in [
            ("[Content_Types].xml", r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#.to_string()),
            ("_rels/.rels", r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#.to_string()),
            ("word/document.xml", doc),
        ] {
            z.start_file(n, o).unwrap();
            z.write_all(x.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }
    let mut s = Server::new(Box::new(Headless::default()));
    tool(&mut s, "open", json!({"path": path.to_str().unwrap()}));
    let pane = tool(&mut s, "execute", json!({"command": "arrange.selectionPane", "params": {}}));
    let names: Vec<&str> = pane["result"].as_array().or(pane.as_array()).unwrap().iter().filter_map(|o| o["name"].as_str()).collect();
    assert_eq!(names, ["Cloud callout", "Star"], "the Selection Pane names them as the file does: {pane}");
    tool(
        &mut s,
        "batch",
        json!({"commands": [
            {"command": "select.objects", "params": {"index": 0}},
            {"command": "shape.effects", "params": {"shadow": "offsetBottomRight"}},
            {"command": "arrange.nudge", "params": {"dx": 12}}
        ]}),
    );
    let out = dir.join("shapes-out.docx");
    tool(&mut s, "save", json!({"path": out.to_str().unwrap(), "overwrite": true}));
    let mut z = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
    let mut xml = String::new();
    std::io::Read::read_to_string(&mut z.by_name("word/document.xml").unwrap(), &mut xml).unwrap();
    assert!(xml.contains(r#"name="Cloud callout""#) && xml.contains(r#"name="Star""#), "both names kept: {xml}");
    assert_eq!(xml.matches("<wps:style>").count(), 2, "both style blocks kept: {xml}");
    let callout = &xml[xml.find("Cloud callout").unwrap()..xml.find(r#"name="Star""#).unwrap()];
    assert!(callout.contains("a:outerShdw"), "the new shadow: {callout}");
    let callout = &callout[..callout.find("</wps:wsp>").unwrap()];
    assert!(
        !callout.contains("<a:ln>") && !callout.contains("<a:ln ") && !callout.contains("<a:solidFill"),
        "outline and fill still the style's, not fixed colours: {callout}"
    );
    assert!(!xml.contains(r#"<wp:posOffset>0</wp:posOffset></wp:positionH>"#), "the callout moved: {xml}");
    std::fs::remove_dir_all(&dir).ok();
}

/// WHIQ (ledger point 122, owner 2026-12-23): a query's matches past the page are named by id, so no command sits behind a page
/// (insert.textFromFile was 49 places past `limit: 40` and the agent built its table cell by cell).
#[test]
fn a_query_names_the_matches_its_page_leaves_out() {
    let mut s = Server::new(Box::new(Headless::default()));
    let all = tool(&mut s, "list_commands", json!({"query": "insert"}));
    let total = all["total"].as_u64().unwrap() as usize;
    assert!(total > 6 && all.get("not_shown").is_none(), "every match shown, nothing named: {all}");
    let page = tool(&mut s, "list_commands", json!({"query": "insert", "offset": 2, "limit": 3}));
    let shown: Vec<&str> = page["items"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    let named: Vec<&str> = page["not_shown"].as_array().unwrap().iter().map(|c| c.as_str().unwrap()).collect();
    assert_eq!((shown.len(), named.len()), (3, total - 3));
    let every: Vec<&str> = all["items"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(named, [&every[..2], &every[5..]].concat(), "the ids before and after the page, in order");
    assert!(named.contains(&"insert.textFromFile") || shown.contains(&"insert.textFromFile"));
    // no query: a page of the whole list, as asked
    assert!(tool(&mut s, "list_commands", json!({"limit": 3})).get("not_shown").is_none());
}

/// Ledger point 118 (owner 2026-12-23: "if the agent sets the author it holds, but the default if the agent doesn't touch it is the
/// user's name"): the platform names the person on every call; an author the agent sets for a document holds over it, through a
/// later call, a refused batch and a call that does not set it again; another document keeps the person's name; set back to the
/// person's name, the person's name is the default again.
#[test]
fn an_author_the_agent_sets_holds_and_the_persons_name_is_the_default() {
    let mut s = Server::new(Box::new(Headless::default()));
    let me = |mut v: Value| {
        v["caller"] = json!("Bob Person");
        v
    };
    let authors = |s: &mut Server| -> Vec<String> {
        let ch = tool(s, "execute", me(json!({"command": "review.changeReport", "params": {}})));
        let mut a: Vec<String> = ch["changes"].as_array().unwrap().iter().filter_map(|c| c["author"].as_str().map(str::to_string)).collect();
        a.dedup();
        a
    };
    tool(&mut s, "new", me(json!({})));
    tool(&mut s, "execute", me(json!({"command": "text.insert", "params": {"text": "Alpha beta gamma delta"}})));
    tool(
        &mut s,
        "batch",
        me(json!({"commands": [
            {"command": "file.setAuthor", "params": {"name": "Subcontractor"}},
            {"command": "review.trackChanges", "params": {"value": true}},
            {"command": "select.text", "params": {"text": "Alpha"}},
            {"command": "text.insert", "params": {"text": "One"}}
        ]})),
    );
    // a batch refused and rolled back (a text not found)
    let r = call(
        &mut s,
        9,
        "tools/call",
        json!({"name": "batch", "arguments": me(json!({"commands": [
        {"command": "select.text", "params": {"text": "nowhere"}}, {"command": "text.insert", "params": {"text": "x"}}]}))}),
    );
    assert_eq!(r["result"]["isError"], true, "{r}");
    tool(&mut s, "execute", me(json!({"command": "select.text", "params": {"text": "beta"}})));
    tool(&mut s, "execute", me(json!({"command": "text.insert", "params": {"text": "Two"}})));
    assert_eq!(authors(&mut s), ["Subcontractor"], "every change in the agent's name");
    // another document: the person's name
    tool(&mut s, "new", me(json!({})));
    tool(
        &mut s,
        "batch",
        me(
            json!({"commands": [{"command": "review.trackChanges", "params": {"value": true}}, {"command": "text.insert", "params": {"text": "Mine"}}]}),
        ),
    );
    assert_eq!(authors(&mut s), ["Bob Person"]);
    // back on the first, the agent sets the person's name: the default again (the next caller's name is used)
    tool(&mut s, "execute", me(json!({"command": "file.setAuthor", "params": {"name": "Bob Person"}, "document": "doc-1"})));
    let mut v = json!({"command": "select.text", "params": {"text": "gamma"}, "document": "doc-1", "caller": "Ann Other"});
    tool(&mut s, "execute", v.take());
    tool(&mut s, "execute", json!({"command": "text.insert", "params": {"text": "Three"}, "document": "doc-1", "caller": "Ann Other"}));
    let ch = tool(&mut s, "execute", json!({"command": "review.changeReport", "params": {}, "document": "doc-1", "caller": "Ann Other"}));
    let names: std::collections::BTreeSet<&str> = ch["changes"].as_array().unwrap().iter().filter_map(|c| c["author"].as_str()).collect();
    assert_eq!(names.into_iter().collect::<Vec<_>>(), ["Ann Other", "Subcontractor"], "{ch}");
}

/// Point 118, blind review: closing another document leaves the agent's author where it set it; a refused batch keeps no
/// file.setAuthor; a copy (.md, .html, .txt) leaves the document saved, as a PDF does (point 121's siblings).
#[test]
fn an_agents_author_survives_another_documents_close_and_a_refused_batch_keeps_none() {
    let mut s = Server::new(Box::new(Headless::default()));
    let me = |mut v: Value| {
        v["caller"] = json!("Bob Person");
        v
    };
    tool(&mut s, "new", me(json!({})));
    tool(&mut s, "execute", me(json!({"command": "text.insert", "params": {"text": "Alpha beta"}})));
    tool(&mut s, "new", me(json!({})));
    tool(&mut s, "execute", me(json!({"command": "file.setAuthor", "params": {"name": "Subcontractor"}, "document": "doc-1"})));
    tool(&mut s, "close", me(json!({"document": "doc-2", "discard": true})));
    // a refused batch that set another name keeps none of it
    let r = call(
        &mut s,
        9,
        "tools/call",
        json!({"name": "batch", "arguments": me(json!({"commands": [
        {"command": "file.setAuthor", "params": {"name": "Consultant"}}, {"command": "select.text", "params": {"text": "nowhere"}}]}))}),
    );
    assert_eq!(r["result"]["isError"], true, "{r}");
    tool(
        &mut s,
        "batch",
        me(
            json!({"commands": [{"command": "review.trackChanges", "params": {"value": true}}, {"command": "select.text", "params": {"text": "beta"}}, {"command": "text.insert", "params": {"text": "gamma"}}]}),
        ),
    );
    let ch = tool(&mut s, "execute", me(json!({"command": "review.changeReport", "params": {}})));
    let names: std::collections::BTreeSet<&str> = ch["changes"].as_array().unwrap().iter().filter_map(|c| c["author"].as_str()).collect();
    assert_eq!(names.into_iter().collect::<Vec<_>>(), ["Subcontractor"], "{ch}");
    // copies leave the document as it is
    let dir = std::env::temp_dir().join(format!("wordcraft-mcp-118c-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    tool(&mut s, "save", me(json!({"path": dir.join("a.docx").to_str().unwrap(), "overwrite": true})));
    for ext in ["md", "html", "txt", "pdf"] {
        let v = tool(&mut s, "save", me(json!({"path": dir.join(format!("a.{ext}")).to_str().unwrap(), "overwrite": true})));
        assert!(v.get("documents_touched").is_none(), "{ext}: {v}");
    }
    assert_eq!(tool(&mut s, "close", me(json!({})))["closed"], true);
    std::fs::remove_dir_all(&dir).ok();
}

/// Point 121, blind review: a document never saved, exported as a PDF, still names its author in the PDF (the user's name, as
/// Word gives a new document), and the document itself is left as it was.
#[test]
fn a_new_documents_pdf_names_the_user_as_its_author() {
    let mut s = Server::new(Box::new(Headless::default()));
    let dir = std::env::temp_dir().join(format!("wordcraft-mcp-121c-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    tool(&mut s, "new", json!({"caller": "Ann Example"}));
    tool(&mut s, "execute", json!({"command": "text.insert", "params": {"text": "Alpha"}, "caller": "Ann Example"}));
    let pdf = dir.join("n.pdf");
    let v = tool(&mut s, "save", json!({"path": pdf.to_str().unwrap(), "caller": "Ann Example"}));
    assert!(v.get("documents_touched").is_none(), "{v}");
    let bytes = std::fs::read(&pdf).unwrap();
    let utf16: Vec<u8> = "Ann Example".encode_utf16().flat_map(|u| u.to_be_bytes()).collect();
    let hex: String = utf16.iter().map(|b| format!("{b:02X}")).collect();
    let text = String::from_utf8_lossy(&bytes);
    assert!(
        text.contains("Ann Example") || bytes.windows(utf16.len()).any(|w| w == utf16.as_slice()) || text.to_uppercase().contains(&hex),
        "the PDF's Author"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// (point 162) Every command declared as only reading changes neither the document nor its unsaved-changes flag, run on a document
/// holding text, a table, a comment, a tracked change, a footnote, a header and a bookmark — checked by running each one, not by
/// its name. Commands that need an argument get one that works on this document.
#[test]
fn every_declared_reading_command_leaves_the_document_as_it_was() {
    use wordcraft_engine::Session;
    let mut s = Session::new(wordcraft_doc::Document::new());
    let r = |s: &mut Session, id: &str, v: Value| s.run(id, &v).unwrap_or_else(|e| panic!("{id}: {e}"));
    r(&mut s, "text.insert", json!({"text": "Alpha beta gamma. Second sentence here.\nAnother paragraph with teh word.", "paragraphs": true}));
    r(&mut s, "para.bullets", json!({}));
    r(&mut s, "caret.docEnd", json!({}));
    r(&mut s, "insert.table", json!({"rows": 2, "cols": 2}));
    let in_table = s.sel.clone();
    r(&mut s, "insert.header", json!({"text": "Head"}));
    r(&mut s, "insert.editHeader", json!({}));
    let in_header = s.sel.clone();
    r(&mut s, "insert.closeHeader", json!({}));
    r(&mut s, "caret.docStart", json!({}));
    r(&mut s, "insert.field", json!({"instr": "PAGE", "result": "1"}));
    r(&mut s, "caret.docStart", json!({}));
    r(&mut s, "select.word", json!({}));
    r(&mut s, "review.newComment", json!({"text": "a note"}));
    r(&mut s, "insert.bookmark", json!({"name": "here"}));
    r(&mut s, "caret.docEnd", json!({}));
    r(&mut s, "references.footnote", json!({}));
    r(&mut s, "text.insert", json!({"text": "foot"}));
    r(&mut s, "caret.docStart", json!({}));
    r(&mut s, "review.trackChanges", json!({"value": true}));
    r(&mut s, "text.insert", json!({"text": "Tracked "}));
    s.dirty = false;
    let params = |id: &str| -> Value {
        match id {
            "edit.find" | "edit.advancedFind" | "edit.findNext" | "edit.findPrevious" => json!({"text": "beta"}),
            "select.text" => json!({"text": "gamma"}),
            "select.range" | "select.column" => json!({"anchor": {"block": 0, "off": 0}, "focus": {"block": 0, "off": 3}}),
            "caret.set" => json!({"pos": {"block": 0, "off": 2}}),
            "select.dragUnit" => json!({"unit": "word", "start": {"block": 0, "off": 0}, "end": {"block": 0, "off": 2}, "pos": {"block": 0, "off": 2}}),
            "document.paragraph" => json!({"path": [0]}),
            "edit.goto" => json!({"bookmark": "here"}),
            "review.thesaurus" => json!({"word": "big"}),
            "tools.search" => json!({"query": "find"}),
            "table.selectAt" => json!({"page": 0, "x": 80.0, "y": 120.0}),
            _ => json!({}),
        }
    };
    let before = s.doc.clone();
    let mut ran = 0;
    let mut failed = Vec::new();
    for id in crate::whiq::READ_COMMANDS {
        // the commands that work where the caret is: in the table, in the header
        if id.starts_with("table.") {
            s.sel = in_table.clone();
        } else if id.starts_with("hf.") {
            s.sel = in_header.clone();
        }
        let res = s.run(id, &params(id));
        if let Err(e) = &res {
            failed.push(format!("{id}: {e}"));
        }
        ran += res.is_ok() as usize;
        assert!(s.doc == before, "{id} changed the document");
        assert!(!s.dirty, "{id} marked the document changed");
    }
    // most run here (a few need a state this document is not in: an equation being edited, a header open, a mail merge)
    assert!(ran * 10 >= crate::whiq::READ_COMMANDS.len() * 8, "only {ran} of {} ran: {failed:#?}", crate::whiq::READ_COMMANDS.len());
}
