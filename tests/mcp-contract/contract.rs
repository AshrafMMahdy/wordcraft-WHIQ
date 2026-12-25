//! WHIQ contract tests: drive the built `wordcraft-cli mcp` over stdio and prove the shared
//! contract (craft-fork-contract.md §1–10): error shape, busy, jobs, oversized results,
//! auto-save on eviction / panic / SIGTERM / disconnect, `server_status`, forgiving inputs,
//! confinement and `OLD_` saves, caller identity, annotations and `structuredContent`, and the
//! bidirectional base direction.
//!
//! Run: `cargo test -p wordcraft-cli --test mcp_contract` (set `WORDCRAFT_CLI` to test another
//! binary, e.g. the release build).
// Tests: unwrapping and panicking on failure is fine here (AGENTS.md).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod client;
#[path = "../../crates/docx/tests/corpus/mod.rs"]
mod corpus;

use std::time::{Duration, Instant};

use client::{Dir, Mcp};
use serde_json::{Value, json};

fn text_of(m: &mut Mcp) -> String {
    m.ok("execute", json!({"command": "document.text", "params": {}}))["text"].as_str().unwrap_or("").to_string()
}

// §1 Every error carries code, reason and next_step (checked on every call by the client).
#[test]
fn errors_carry_code_reason_and_next_step() {
    let d = Dir::new("errors");
    let mut m = Mcp::start(&d.0, &[]);
    let e = m.err("no_such_tool", json!({}), "not_found");
    assert!(e["next_step"].as_str().unwrap().contains("tools/list") || e["closest"].is_array(), "{e}");
    let e = m.err("execute", json!({"command": "format.blod"}), "not_found");
    assert_eq!(e["closest"][0], "format.bold", "{e}");
    let e = m.err("open", json!({}), "invalid_argument");
    assert!(e["next_step"].as_str().unwrap().contains("`path`"), "{e}");
    std::fs::write(d.path("report.docx"), b"x").unwrap();
    let e = m.err("open", json!({"path": "reprot.docx"}), "not_found");
    assert!(e["closest"].as_array().unwrap().iter().any(|c| c.as_str().unwrap().ends_with("report.docx")), "{e}");
    let e = m.err("render", json!({"page": 9}), "out_of_range");
    assert!(e["next_step"].as_str().unwrap().contains("1–1"), "{e}");
    let e = m.err("execute", json!({"command": "file.encrypt", "params": {"password": 5}}), "invalid_argument");
    assert!(e["next_step"].as_str().unwrap().contains("file.encrypt"), "{e}");
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "The quarterly report is ready."}}));
    let e = m.err("execute", json!({"command": "select.text", "params": {"text": "quartely reprot"}}), "not_found");
    assert_eq!(e["closest"][0], "quarterly report", "{e}");
    // A JSON-RPC level failure carries the same shape in `data`.
    let r = m.request("nope/nope", json!({}));
    assert_eq!(r["error"]["data"]["code"], "not_found", "{r}");
    assert!(r["error"]["data"]["next_step"].is_string(), "{r}");
    // So do the protocol errors the worker answers (a tools/call without a name).
    let r = m.request("tools/call", json!({"arguments": {}}));
    assert_eq!(r["error"]["data"]["code"], "invalid_argument", "{r}");
    assert!(r["error"]["data"]["reason"].as_str().is_some_and(|s| s.contains("name")), "{r}");
    // The text block an agent reads first: `[code] reason` and the next step.
    let r = m.call("render", json!({"page": 9}));
    let text = r["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("[out_of_range] ") && text.contains("\nnext_step: "), "{text}");
}

// §2 Nothing hangs: busy with a retry time, long work as a job whose result survives.
#[test]
fn a_long_call_becomes_a_job_and_others_get_busy() {
    let d = Dir::new("jobs");
    let mut m = Mcp::start(&d.0, &["--job-after-ms", "300"]);
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "Before the job."}}));
    let t0 = Instant::now();
    let long = m.send("tools/call", json!({"name": "__sleep", "arguments": {"ms": 2000}}));
    // While it runs: another call is answered at once with busy and a retry time.
    let busy = m.request("tools/call", json!({"name": "export_markdown", "arguments": {}}));
    let e = &busy["result"]["structuredContent"]["error"];
    assert_eq!(e["code"], "busy", "{busy}");
    assert!(e["retry_after_ms"].as_u64().is_some_and(|ms| ms > 0), "{busy}");
    assert!(t0.elapsed() < Duration::from_millis(1500), "busy came at once");
    // server_status is answered while the call runs and shows it.
    let st = m.ok("server_status", json!({}));
    assert_eq!(st["current_call"]["tool"], "__sleep", "{st}");
    // Past job_after_ms the long call answers with a job id.
    let started = m.reply(long);
    let job = started["result"]["structuredContent"].clone();
    assert_eq!(job["status"], "running", "{started}");
    let jid = job["job_id"].as_str().unwrap().to_string();
    assert!(t0.elapsed() < Duration::from_millis(1500), "the job id came before the work finished");
    // Busy now names the job.
    let e = m.err("execute", json!({"command": "document.text", "params": {}}), "busy");
    assert_eq!(e["job_id"], jid.as_str());
    // job_status: running (with progress in the shared shape), then done with the result,
    // which stays available.
    let st = m.ok("job_status", json!({"job_id": jid}));
    assert_eq!(st["status"], "running", "{st}");
    for k in ["job_id", "tool", "elapsed_ms", "progress", "stage", "steps", "stages", "retry_after_ms", "next_step"] {
        assert!(st.get(k).is_some(), "job_status lacks {k}: {st}");
    }
    let done = loop {
        std::thread::sleep(Duration::from_millis(200));
        let r = m.ok("job_status", json!({"job_id": jid.to_uppercase()}));
        if r["status"] == "done" {
            break r;
        }
        assert!(t0.elapsed() < Duration::from_secs(20), "the job never finished");
    };
    assert_eq!(done["result"]["slept_ms"], 2000, "{done}");
    assert_eq!(done["progress"], 1.0, "{done}");
    let again = m.ok("job_status", json!({"job_id": jid}));
    assert_eq!(again["result"]["slept_ms"], 2000, "the result survives being read");
    assert_eq!(text_of(&mut m), "Before the job.");
    // async: true makes any call a job at once (item 64: `background`, an older name, is refused, not read as it).
    assert!(
        m.call("execute", json!({"command": "document.text", "params": {}, "background": true}))
            .to_string()
            .contains("is not an argument of this tool")
    );
    for flag in ["async"] {
        let j = m.ok("execute", json!({"command": "document.text", "params": {}, flag: true}));
        let jid2 = j["job_id"].as_str().unwrap().to_string();
        let r = loop {
            let r = m.ok("job_status", json!({"job_id": jid2}));
            if r["status"] == "done" {
                break r;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(r["result"]["text"], "Before the job.");
    }
    // Every job, through list_jobs and job_status without an id.
    let all = m.ok("job_status", json!({}));
    assert_eq!(all["jobs"].as_array().unwrap().len(), 2, "the sleep and the async call (the refused one made none): {all}");
    assert_eq!(m.ok("job_status", json!({}))["jobs"], all["jobs"]);
    let e = m.err("job_status", json!({"job_id": "job-999"}), "not_found");
    assert!(e["closest"].is_array(), "{e}");
}

// §2 Opening a very large file is a job from the start (`--open-job-mb`); a call that waits behind
// another is served once it ends (within `--busy-after-ms`), else answered busy.
#[test]
fn a_big_open_is_a_job_and_pipelined_calls_wait_their_turn() {
    let d = Dir::new("bigopen");
    let mut m = Mcp::start(&d.0, &["--open-job-mb", "0.001"]);
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "A document a little over a kilobyte. ".repeat(40)}}));
    m.ok("save", json!({"path": "big.docx"}));
    let started = m.ok("open", json!({"path": "big.docx"}));
    let jid = started["job_id"].as_str().expect("a job id at once").to_string();
    let done = job_result(&mut m, &jid);
    assert_eq!(done["structuredContent"]["status"], "done", "{done}");
    // Pipelined: the second call waits for the first (it is short) instead of answering busy.
    let a = m.send("tools/call", json!({"name": "__sleep", "arguments": {"ms": 100}}));
    let b = m.send("tools/call", json!({"name": "export_markdown", "arguments": {}}));
    assert_eq!(m.reply(a)["result"]["isError"], false);
    assert_eq!(m.reply(b)["result"]["isError"], false, "served after the first call");
}

// §3 Work is never lost: SIGTERM auto-saves; the next server names the file.
#[cfg(unix)]
#[test]
fn sigterm_auto_saves_and_the_next_call_names_the_file() {
    let d = Dir::new("sigterm");
    let mut m = Mcp::start(&d.0, &[]);
    m.ok("save", json!({"path": "draft.docx"}));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "Unsaved words"}}));
    let pid = m.pid().to_string();
    assert!(std::process::Command::new("kill").args(["-TERM", &pid]).status().unwrap().success());
    client::wait_exit(&mut m.child);
    let recovered: Vec<String> = d.names().into_iter().filter(|n| n.starts_with("draft.recovered-") && n.ends_with(".docx")).collect();
    assert_eq!(recovered.len(), 1, "{:?}", d.names());
    assert!(d.path(".wordcraft-recovered.json").is_file());
    // A new server on the same root lists it and names it on its first answer (once).
    let mut m = Mcp::start(&d.0, &[]);
    let st = m.ok("server_status", json!({}));
    assert!(st["recovered_files"].to_string().contains(&recovered[0]), "{st}");
    let r = m.ok("execute", json!({"command": "document.text", "params": {}}));
    assert!(r["recovered_files"].to_string().contains(&recovered[0]), "{r}");
    assert_eq!(r["recovered_files"][0]["reason"], "found");
    assert!(m.ok("execute", json!({"command": "document.text", "params": {}})).get("recovered_files").is_none(), "named once");
    m.ok("open", json!({"path": recovered[0]}));
    assert_eq!(text_of(&mut m), "Unsaved words");
    assert!(!d.path(".wordcraft-recovered.json").exists());
}

/// Wait (bounded) for job `jid` to finish: its result.
fn job_result(m: &mut Mcp, jid: &str) -> Value {
    wait_for(&format!("job {jid}"), || {
        let r = m.call("job_status", json!({"job_id": jid}));
        let sc = &r["structuredContent"];
        (sc["status"] != "running").then(|| r.clone())
    })
}

// (item 29.3) A call answered at once gets no progress note sent with its answer: the client reads notes after the answer, and
// took each for a call it no longer knew ("Received a progress notification for an unknown token").
#[test]
fn a_quick_call_gets_no_progress_with_its_answer() {
    let d = Dir::new("quick-progress");
    let mut m = Mcp::start(&d.0, &[]);
    // (a call that runs over a second — the first on a cold machine — is told progress while it runs: that is right; what must
    // not happen is a note after the answer. Each call's notes are counted when its answer comes, and a later call reads any late.)
    let mut by_answer = Vec::new();
    for i in 0..5 {
        let id = m.send("tools/call", json!({"name": "inspect", "arguments": {}, "_meta": {"progressToken": format!("quick-{i}")}}));
        let r = m.reply(id);
        assert_eq!(r["result"]["isError"], false, "{r}");
        by_answer.push(m.notifications.len());
    }
    let id = m.send("tools/call", json!({"name": "server_status", "arguments": {}}));
    m.reply(id);
    for (at, n) in m.notifications.iter().enumerate() {
        if let Some(k) = n["params"]["progressToken"].as_str().and_then(|t| t.strip_prefix("quick-")).and_then(|k| k.parse::<usize>().ok()) {
            assert!(at < by_answer[k], "a progress note for call {k} came after its answer: {n}");
        }
    }
}

// §5 Every long call reports progress (job_status, server_status, notifications/progress when
// asked for), and `cancel` stops it at its next safe point with the document consistent.
#[test]
fn long_calls_report_progress_and_cancel_stops_them_cleanly() {
    let d = Dir::new("cancel");
    let mut m = Mcp::start(&d.0, &[]);
    // Nothing running: nothing to stop.
    let c = m.ok("cancel", json!({}));
    assert_eq!((c["cancelled"].as_bool(), c["status"].as_str()), (Some(false), Some("not_running")), "{c}");
    // Progress notifications for a call that asks for them, as it runs.
    let id = m.send("tools/call", json!({"name": "__sleep", "arguments": {"ms": 2500}, "_meta": {"progressToken": "tok-1"}}));
    let r = m.reply(id);
    assert_eq!(r["result"]["isError"], false, "{r}");
    let notes: Vec<&Value> = m.notifications.iter().filter(|n| n["params"]["progressToken"] == "tok-1").collect();
    assert!(notes.len() >= 2, "{:?}", m.notifications);
    let values: Vec<f64> = notes.iter().map(|n| n["params"]["progress"].as_f64().unwrap()).collect();
    assert!(values.windows(2).all(|w| w[1] > w[0]), "progress only grows: {values:?}");
    assert!(notes[0]["params"]["message"].as_str().unwrap().contains("__sleep"), "{:?}", notes[0]);

    // A long multi-paragraph type_text as a job: progress counts paragraphs; cancel stops it
    // between paragraphs and the document is as it was before the call.
    let lines: Vec<String> = (0..40_000).map(|i| format!("Line {i}")).collect();
    let id = m.send(
        "tools/call",
        json!({"name": "execute", "arguments": {"command": "text.insert", "params": {"text": lines.join("\n"), "paragraphs": true}, "async": true}, "_meta": {"progressToken": 7}}),
    );
    let started = m.reply(id);
    let jid = started["result"]["structuredContent"]["job_id"].as_str().unwrap().to_string();
    let running = wait_for("progress", || {
        let st = m.ok("job_status", json!({"job_id": jid}));
        // Progress is rounded to 0.001: a few paragraphs of 40 000 still read 0.
        (st["steps"]["done"].as_u64().unwrap_or(0) > 0 && st["progress"].as_f64().unwrap_or(0.0) > 0.0).then_some(st)
    });
    assert!(running["stages"].to_string().contains("typing paragraphs"), "{running}");
    assert!(running["progress"].as_f64().unwrap() > 0.0, "{running}");
    let c = m.ok("cancel", json!({"job_id": jid}));
    assert_eq!((c["cancelled"].as_bool(), c["status"].as_str()), (Some(true), Some("cancelling")), "{c}");
    let done = job_result(&mut m, &jid);
    assert_eq!(done["structuredContent"]["status"], "cancelled", "{done}");
    let e = &done["structuredContent"]["error"];
    assert_eq!(e["code"], "cancelled", "{done}");
    assert_eq!(e["rolled_back"], true, "{e}");
    assert_eq!(text_of(&mut m), "", "nothing of the stopped call stays");
    // An ended job can't be cancelled.
    let again = m.ok("cancel", json!({"job_id": jid}));
    assert_eq!((again["cancelled"].as_bool(), again["status"].as_str()), (Some(false), Some("cancelled")), "{again}");
    // A batch stopped part way is undone as a whole.
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "kept"}}));
    let cmds: Vec<Value> = (0..20_000).map(|_| json!({"command": "text.insert", "params": {"text": "x"}})).collect();
    let id = m.send("tools/call", json!({"name": "batch", "arguments": {"commands": cmds, "async": true}}));
    let jid = m.reply(id)["result"]["structuredContent"]["job_id"].as_str().unwrap().to_string();
    wait_for("the batch to start", || (m.ok("job_status", json!({"job_id": jid}))["steps"]["done"].as_u64().unwrap_or(0) > 0).then_some(()));
    m.ok("cancel", json!({}));
    let done = job_result(&mut m, &jid);
    assert_eq!(done["structuredContent"]["error"]["code"], "cancelled", "{done}");
    assert_eq!(text_of(&mut m), "kept");
    m.ok("new", json!({}));

    // A batch of review comments stopped part way changes nothing (all or nothing). (item 64: comments made as in Word, the words
    // selected and commented on; review_edit was removed)
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "alpha beta gamma delta"}}));
    let mut ops: Vec<Value> = Vec::new();
    for i in 0..2000 {
        ops.push(json!({"command": "select.text", "params": {"text": "gamma"}}));
        ops.push(json!({"command": "review.newComment", "params": {"text": format!("note {i}")}}));
    }
    let id = m.send("tools/call", json!({"name": "batch", "arguments": {"commands": ops, "async": true}}));
    let jid = m.reply(id)["result"]["structuredContent"]["job_id"].as_str().unwrap().to_string();
    m.ok("cancel", json!({}));
    let done = job_result(&mut m, &jid);
    assert_eq!(done["structuredContent"]["error"]["code"], "cancelled", "{done}");
    assert_eq!(text_of(&mut m), "alpha beta gamma delta");
    assert_eq!(
        m.ok("execute", json!({"command": "review.changeReport", "params": {}}))["comments"].as_array().map_or(0, Vec::len),
        0,
        "nothing of the batch stayed"
    );
    // An unknown job.
    m.err("cancel", json!({"job_id": "job-99"}), "not_found");
}

/// Wait (bounded) until `f` finds something.
fn wait_for<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The text of a .docx file on disk.
fn file_text(path: &std::path::Path) -> String {
    let doc = wordcraft_docx::read(&std::fs::read(path).unwrap()).unwrap();
    doc.plain_text(wordcraft_doc::StoryRef::Body).trim_end().to_string()
}

// §3 A kill that can't be caught (SIGKILL here; TerminateProcess on Windows, the OOM killer):
// unsaved work is checkpointed every N edits, so it loses at most the edits since the last one,
// and the next server on the root reports the checkpoint like any recovered work.
#[test]
fn a_hard_kill_loses_at_most_the_edits_since_the_last_checkpoint() {
    let d = Dir::new("checkpoint");
    let mut m = Mcp::start(&d.0, &["--checkpoint-edits", "3", "--checkpoint-secs", "0"]);
    m.ok("save", json!({"path": "work.docx"}));
    for w in ["one ", "two ", "three"] {
        m.ok("execute", json!({"command": "text.insert", "params": {"text": w}}));
    }
    let ck = wait_for("the checkpoint", || d.names().into_iter().find(|n| n.starts_with("work.recovered-") && n.ends_with(".docx")));
    let st = wait_for("the checkpoint in server_status", || {
        let st = m.ok("server_status", json!({}));
        st["checkpoints"]["files"][0]["path"].as_str().is_some_and(|p| p.ends_with(&ck)).then_some(st)
    });
    assert_eq!(st["checkpoints"]["every_edits"], 3, "{st}");
    assert_eq!(st["checkpoints"]["writes"], 1, "{st}");
    assert!(d.path(".wordcraft-recovered.json").is_file());
    assert_eq!(file_text(&d.path(&ck)), "one two three");
    // After the checkpoint: this edit is what a hard kill loses.
    m.ok("execute", json!({"command": "text.insert", "params": {"text": " four"}}));
    m.child.kill().unwrap();
    client::wait_exit(&mut m.child);
    let recovered: Vec<String> = d.names().into_iter().filter(|n| n.starts_with("work.recovered-")).collect();
    assert_eq!(recovered, std::slice::from_ref(&ck), "{:?}", d.names());
    let mut m = Mcp::start(&d.0, &[]);
    let st = m.ok("server_status", json!({}));
    assert!(st["recovered_files"].to_string().contains(&ck), "the next server names it: {st}");
    m.ok("open", json!({"path": ck}));
    assert_eq!(text_of(&mut m), "one two three");
}

// §3 Checkpoints by time: one file per stretch of unsaved work (rewritten in place), gone once
// the work is saved.
#[test]
fn checkpoints_follow_the_clock_and_go_once_the_work_is_saved() {
    let d = Dir::new("checkpoint-clock");
    let mut m = Mcp::start(&d.0, &["--checkpoint-edits", "0", "--checkpoint-secs", "1"]);
    m.ok("save", json!({"path": "clock.docx"}));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "tick"}}));
    let ck = wait_for("the checkpoint", || d.names().into_iter().find(|n| n.starts_with("clock.recovered-") && n.ends_with(".docx")));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": " tock"}}));
    wait_for("the second checkpoint", || (file_text(&d.path(&ck)) == "tick tock").then_some(()));
    let recovered: Vec<String> = d.names().into_iter().filter(|n| n.starts_with("clock.recovered-")).collect();
    assert_eq!(recovered, std::slice::from_ref(&ck), "one file for the whole stretch: {:?}", d.names());
    m.ok("save", json!({"path": "clock.docx", "overwrite": true}));
    wait_for("the checkpoint to go", || (!d.names().iter().any(|n| n.starts_with("clock.recovered-"))).then_some(()));
    assert!(!d.path(".wordcraft-recovered.json").exists(), "{:?}", d.names());
    // Nothing unsaved: a hard kill now loses nothing and leaves nothing behind.
    m.child.kill().unwrap();
    client::wait_exit(&mut m.child);
    assert_eq!(d.names(), ["clock.docx"], "{:?}", d.names());
}

// §3 The client going away with unsaved changes: auto-saved; without changes: nothing written.
#[test]
fn disconnecting_with_unsaved_work_auto_saves_it() {
    let d = Dir::new("eof");
    let mut m = Mcp::start(&d.0, &[]);
    m.ok("save", json!({"path": "kept.docx"}));
    m.close();
    assert_eq!(d.names(), ["kept.docx"], "a clean session leaves nothing behind");
    let mut m = Mcp::start(&d.0, &[]);
    m.ok("open", json!({"path": "kept.docx"}));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "late edit"}}));
    m.close();
    assert!(d.names().iter().any(|n| n.starts_with("kept.recovered-")), "{:?}", d.names());
}

// §3 A panic outside any command: auto-saved, answered `internal`, the server keeps working.
#[test]
fn a_panic_is_answered_and_the_work_auto_saved() {
    let d = Dir::new("panic");
    let mut m = Mcp::start(&d.0, &[]);
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "Work before the failure"}}));
    // The call types half of its work, then panics: that half is taken back ("Undo the call").
    let e = m.err("__panic", json!({"text": " and half a call"}), "internal");
    let path = e["recovered_path"].as_str().unwrap().to_string();
    assert!(std::path::Path::new(&path).is_file(), "{e}");
    assert!(path.starts_with(&d.0.to_string_lossy().into_owned()), "inside the write root: {path}");
    assert_eq!(e["rolled_back"], true, "{e}");
    assert!(e["next_step"].as_str().unwrap().contains("nothing of this call was applied"), "{e}");
    assert_eq!(text_of(&mut m), "Work before the failure", "the server keeps answering, without the half call");
}

// §3 Memory pressure evicts the document after the call, auto-saved; the next call says so.
#[test]
fn memory_pressure_evicts_with_the_work_auto_saved() {
    let d = Dir::new("evict");
    let mut m = Mcp::start(&d.0, &["--max-memory-mb", "1"]);
    // The process's resident memory as the operating system counts it (not an estimate).
    let st = m.ok("server_status", json!({}));
    let rss = st["memory"]["rss_bytes"].as_u64().unwrap_or(0);
    assert!(rss > 1024 * 1024, "{st}");
    assert!(st["memory"]["source"].as_str().is_some_and(|s| !s.is_empty()), "{st}");
    assert_eq!(st["memory"]["measured"], true, "{st}");
    assert_eq!(st["memory"]["limit_bytes"], 1024 * 1024, "{st}");
    let r = m.ok("execute", json!({"command": "text.insert", "params": {"text": "Precious"}}));
    assert!(r["warnings"].to_string().contains("evicted"), "{r}");
    let e = m.err("execute", json!({"command": "document.text", "params": {}}), "evicted");
    let p = e["recovered_path"].as_str().unwrap().to_string();
    assert!(e["next_step"].as_str().unwrap().contains(&p), "{e}");
    // Until a document is opened or started, every call that needs one says so.
    m.err("execute", json!({"command": "document.text", "params": {}}), "evicted");
    let mut m2 = Mcp::start(&d.0, &[]);
    m2.ok("open", json!({"path": p}));
    assert_eq!(text_of(&mut m2), "Precious");
}

// WHIQ §3: a save is never lost to an eviction: the save that comes after one writes the
// auto-saved work where it was asked, byte for byte.
#[test]
fn a_save_after_a_memory_eviction_writes_the_auto_saved_work() {
    let d = Dir::new("evict-save");
    let mut m = Mcp::start(&d.0, &["--max-memory-mb", "1"]);
    let r = m.ok("execute", json!({"command": "text.insert", "params": {"text": "Saved after the eviction"}}));
    assert!(r["warnings"].to_string().contains("evicted"), "{r}");
    let e = m.err("execute", json!({"command": "document.text", "params": {}}), "evicted");
    let rec = e["recovered_path"].as_str().unwrap().to_string();
    let out = d.0.join("after-eviction.docx");
    let s = m.ok("save", json!({"path": out.to_string_lossy()}));
    let name = std::path::Path::new(&rec).file_name().unwrap().to_string_lossy().into_owned();
    assert!(s["saved_from"].as_str().unwrap().ends_with(&name), "{s}");
    assert_eq!(std::fs::read(&out).unwrap(), std::fs::read(&rec).unwrap());
    let mut m2 = Mcp::start(&d.0, &[]);
    m2.ok("open", json!({"path": out.to_string_lossy()}));
    assert_eq!(text_of(&mut m2), "Saved after the eviction");
}

// WHIQ: a save after an eviction saves the document the call NAMES, not the first one closed.
#[test]
fn a_save_after_an_eviction_saves_the_document_it_names() {
    let d = Dir::new("evict-names");
    let mut m = Mcp::start(&d.0, &[]);
    let a = m.ok("new", json!({}))["document"].as_str().unwrap().to_string();
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "work of A"}, "document": a}));
    let b = m.ok("new", json!({}))["document"].as_str().unwrap().to_string();
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "work of B"}, "document": b}));
    assert_ne!(a, b);
    m.ok("evict", json!({}));
    let (out_b, out_a) = (d.0.join("b-saved.docx"), d.0.join("a-saved.docx"));
    let s = m.ok("save", json!({"path": out_b.to_string_lossy(), "document": b}));
    assert!(s["saved_from"].is_string(), "{s}");
    m.ok("save", json!({"path": out_a.to_string_lossy(), "document": a}));
    let mut m2 = Mcp::start(&d.0, &[]);
    m2.ok("open", json!({"path": out_b.to_string_lossy()}));
    assert_eq!(text_of(&mut m2), "work of B");
    drop(m2);
    let mut m3 = Mcp::start(&d.0, &[]);
    m3.ok("open", json!({"path": out_a.to_string_lossy()}));
    assert_eq!(text_of(&mut m3), "work of A");
    // A handle the eviction did not close is an error, not another document's work.
    m.err("save", json!({"path": d.0.join("c.docx").to_string_lossy(), "document": "doc-999"}), "failed");
}

// WHIQ: every block of a long document is reachable through inspect_document's continuation
// (the engine answered the first 2,000 and no more), and export_text writes the whole text.
#[test]
fn inspect_document_reaches_every_block_and_export_text_writes_it_all() {
    let d = Dir::new("long");
    let mut m = Mcp::start(&d.0, &[]);
    let lines: Vec<String> = (0..2600).map(|i| format!("Paragraph {i}.")).collect();
    m.ok("execute", json!({"command": "text.insert", "params": {"text": lines.join("\n"), "paragraphs": true}}));
    let mut seen = 0usize;
    let mut from = 0u64;
    let mut last = String::new();
    for _ in 0..200 {
        let r = m.ok("inspect", json!({"continue_from": from}));
        let blocks = r["blocks"].as_array().unwrap();
        assert!(!blocks.is_empty(), "{r}");
        assert_eq!(blocks[0]["index"].as_u64().unwrap(), from, "the continuation is absolute");
        seen += blocks.len();
        last = blocks.last().unwrap()["text"].as_str().unwrap_or("").to_string();
        match r["continue_from"].as_u64() {
            Some(n) => from = n,
            None => break,
        }
    }
    assert_eq!(seen, 2600);
    assert_eq!(last, "Paragraph 2599.");
    let out = d.0.join("all.txt");
    let t = m.ok("execute", json!({"command": "document.textToFile", "params": {"path": out.to_string_lossy()}}));
    assert_eq!(t["path"], json!(out.to_string_lossy()));
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(text.starts_with("Paragraph 0.") && text.trim_end().ends_with("Paragraph 2599."), "{}", &text[..40]);
}

// §4 Oversized results are trimmed with a marker and a way to continue; server_status reports.
#[test]
fn oversized_results_are_trimmed_with_continue_from() {
    // WHIQ (item 26): the answer-size rule, 131,072 characters, the platform's (no max_bytes any more): a reading tool pages by
    // size with continue_from, every block once and in order, each answer within the rule
    let d = Dir::new("big");
    let mut m = Mcp::start(&d.0, &[]);
    let lines: Vec<String> = (0..3000).map(|i| format!("Paragraph number {i} with some words in it, and a few more.")).collect();
    m.ok("execute", json!({"command": "text.insert", "params": {"text": lines.join("\n"), "paragraphs": true}}));
    let first = m.ok("inspect", json!({}));
    assert_eq!(first["truncated"], true, "{}", &first.to_string()[..300]);
    assert!(first.to_string().len() <= 131_072);
    let mut seen = first["blocks"].as_array().unwrap().len() as u64;
    let mut from = first["continue_from"].as_u64().unwrap();
    assert_eq!(from, seen);
    let mut rounds = 0;
    while from < 3000 {
        let next = m.ok("inspect", json!({"continue_from": from}));
        assert!(next.to_string().len() <= 131_072, "within the rule");
        let got = next["blocks"].as_array().unwrap();
        assert_eq!(got[0]["text"], format!("Paragraph number {from} with some words in it, and a few more."));
        seen += got.len() as u64;
        from = next["continue_from"].as_u64().unwrap_or(3000);
        rounds += 1;
        assert!(rounds < 200);
    }
    assert_eq!(seen, 3000);
    // Text too.
    let t = m.ok("execute", json!({"command": "document.text", "params": {}}));
    assert_eq!(t["truncated"], true);
    assert!(t["text"].as_str().unwrap().starts_with("Paragraph number 0"));
    // max_bytes is no argument any more: it is refused in words (item 64; it was said to be ignored)
    let e = m.err("execute", json!({"command": "document.text", "params": {}, "max_bytes": 2000}), "invalid_argument");
    assert!(e["reason"].as_str().unwrap().contains("`max_bytes` is not an argument of this tool"), "{e}");
    // server_status reports memory, the document, jobs, roots and version.
    let st = m.ok("server_status", json!({}));
    for k in [
        "server",
        "version",
        "protocol",
        "pid",
        "uptime_ms",
        "author",
        "memory",
        "fonts",
        "roots",
        "documents",
        "current_call",
        "jobs",
        "recovered_files",
        "evicted",
        "checkpoints",
        "limits",
    ] {
        assert!(st.get(k).is_some(), "server_status lacks {k}: {st}");
    }
    assert_eq!(st["documents"][0]["paragraphs"], 3000);
    assert!(st["fonts"]["faces"].is_number(), "{st}");
    assert_eq!(st["roots"]["write"], d.0.to_string_lossy().as_ref());
}

// §5 Names as the tools list them (item 64, rule A): another spelling of a tool, a command or an argument, an alias or a name a tool
// or command does not take is refused in words with the closest names, and nothing is done.
#[test]
fn names_and_arguments_are_taken_as_listed_and_others_refused_in_words() {
    let d = Dir::new("exact-names");
    let mut m = Mcp::start(&d.0, &[]);
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "Hello"}}));
    let e = m.err("ExportMarkdown", json!({}), "not_found");
    assert!(e["closest"].to_string().contains("export_markdown"), "{e}");
    let e = m.err("export_markdown", json!({"Markup": false}), "invalid_argument");
    assert!(e["reason"].as_str().unwrap().contains("`Markup` is not an argument") && e["next_step"].as_str().unwrap().contains("markup"), "{e}");
    let e = m.err("export_markdown", json!({"colour": "red"}), "invalid_argument");
    assert!(e["reason"].as_str().unwrap().contains("`colour`"), "{e}");
    // (item 26: a number sent as text is refused, saying so; item 29.8: the command select.text checks as the tool did)
    let e = m.err("execute", json!({"command": "select.text", "params": {"text": "hello", "occurrence": "1"}}), "invalid_argument");
    assert!(e["reason"].as_str().unwrap().contains("`occurrence` takes"), "{e}");
    let e = m.err("execute", json!({"command": "select.text", "params": {"text": "hello", "occurence": 1}}), "invalid_argument");
    assert!(e.to_string().contains("`occurence` is not read by `select.text`"), "{e}");
    // (review of item 64: text in another case is not selected unasked — the case-blind match is the engine's matchCase: false, and its
    // answer says how it matched)
    let e = m.err("execute", json!({"command": "select.text", "params": {"text": "hello", "occurrence": 1}}), "not_found");
    assert!(e["next_step"].as_str().unwrap().contains("matchCase: false"), "{e}");
    let r = m.ok("execute", json!({"command": "select.text", "params": {"text": "hello", "occurrence": 1, "matchCase": false}}));
    assert!(r.get("anchor").is_some() && r["match"]["kind"] == "case", "{r}");
    let e = m.err("execute", json!({"command": "FORMAT_BOLD"}), "not_found");
    assert!(e["closest"].to_string().contains("format.bold"), "{e}");
    let e = m.err("batch", json!({"commands": [{"command": "caret.docEnd"}], "keep_going": true}), "invalid_argument");
    assert!(e["next_step"].as_str().unwrap().contains("keepGoing"), "{e}");
    let r = m.ok("batch", json!({"commands": [{"command": "caret.docEnd"}, {"command": "text.insert", "params": {"text": "!"}}], "keepGoing": true}));
    assert_eq!(r["ran"], 2, "{r}");
    assert_eq!(text_of(&mut m), "Hello!", "nothing refused was done");
    m.err("status", json!({}), "not_found");
    assert!(m.ok("server_status", json!({}))["version"].is_string());
}

// §6 Paths: confined, relative paths inside the write root, atomic saves, OLD_ instead of a
// silent overwrite.
#[test]
fn saves_are_confined_atomic_and_never_silently_overwrite() {
    let d = Dir::new("paths");
    let outside = Dir::new("paths-outside");
    let mut m = Mcp::start(&d.0, &[]);
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "Version one"}}));
    let r = m.ok("save", json!({"path": "report.docx"}));
    assert!(r.get("previous_files_renamed").is_none());
    assert!(d.path("report.docx").is_file(), "a relative path is inside the write root");
    m.ok("execute", json!({"command": "text.insert", "params": {"text": " and two"}}));
    let r = m.ok("save", json!({"path": "report.docx"}));
    assert_eq!(r["previous_files_renamed"][0]["previous"].as_str().map(|p| p.ends_with("OLD_report.docx")), Some(true), "{r}");
    assert!(r["notice"].as_str().unwrap().contains("OLD_report.docx"), "the response says so: {r}");
    // (item 78) said once: the list and one notice, no warning repeating it
    assert!(!r.get("warnings").is_some_and(|w| w.to_string().contains("OLD_report.docx")), "said once: {r}");
    // The kept file is the previous version.
    let mut m2 = Mcp::start(&d.0, &[]);
    m2.ok("open", json!({"path": "OLD_report.docx"}));
    assert_eq!(text_of(&mut m2), "Version one");
    drop(m2);
    // overwrite: true replaces.
    let r = m.ok("save", json!({"path": "report.docx", "overwrite": true}));
    assert!(r.get("previous_files_renamed").is_none(), "{r}");
    // Exports follow the same rule.
    m.ok("save", json!({"path": "report.pdf"}));
    let r = m.ok("save", json!({"path": "report.pdf"}));
    assert!(r["previous_files_renamed"].is_array(), "{r}");
    // No temporary files are left behind.
    assert_eq!(d.names(), ["OLD_report.docx", "OLD_report.pdf", "report.docx", "report.pdf"]);
    // Outside the roots: refused, nothing written.
    let e = m.err("save", json!({"path": outside.s("x.docx")}), "outside_root");
    assert_eq!(e["write_root"], d.0.to_string_lossy().as_ref(), "{e}");
    m.err("save", json!({"path": "../x.docx"}), "outside_root");
    m.err("open", json!({"path": outside.s("x.docx")}), "outside_root");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside.0, d.path("escape")).unwrap();
        m.err("save", json!({"path": "escape/y.docx"}), "outside_root");
    }
    assert!(outside.names().is_empty());
}

// §6 For a supervisor that keeps the backups itself: --automation-no-old-copies, no OLD_ files.
#[test]
fn old_copies_can_be_turned_off_for_a_supervisor() {
    let d = Dir::new("no-old");
    let mut m = Mcp::start(&d.0, &["--automation-no-old-copies"]);
    assert_eq!(m.ok("server_status", json!({}))["limits"]["old_copies"], false);
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "Version one"}}));
    m.ok("save", json!({"path": "report.docx"}));
    m.ok("save", json!({"path": "report.pdf"}));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": " and two"}}));
    for (tool, path) in [("save", "report.docx"), ("save", "report.pdf")] {
        let r = m.ok(tool, json!({"path": path}));
        assert!(r.get("previous_files_renamed").is_none() && r.get("notice").is_none(), "{r}");
    }
    assert_eq!(d.names(), ["report.docx", "report.pdf"], "replaced in place, no OLD_ copies");
    drop(m);
    let mut m = Mcp::start(&d.0, &[]);
    m.ok("open", json!({"path": "report.docx"}));
    assert_eq!(text_of(&mut m), "Version one and two");
    assert_eq!(m.ok("server_status", json!({}))["limits"]["old_copies"], true, "on by default");
}

// §7 Caller identity: --author by default, `caller` per call, on tracked changes and comments.
#[test]
fn tracked_changes_and_comments_carry_the_caller() {
    let d = Dir::new("caller");
    let mut m = Mcp::start(&d.0, &["--author", "Agent Default"]);
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "Base text."}}));
    m.ok("execute", json!({"command": "review.trackChanges", "params": {"value": true}}));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": " Added by B."}, "caller": "Reviewer B"}));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": " Added by default."}}));
    let changes = m.ok("execute", json!({"command": "review.changes"}));
    let authors: Vec<String> = changes["result"].as_array().unwrap().iter().map(|c| c["author"].as_str().unwrap_or("").to_string()).collect();
    assert!(authors.contains(&"Reviewer B".to_string()) && authors.contains(&"Agent Default".to_string()), "{changes}");
    m.ok("execute", json!({"command": "select.text", "params": {"text": "Base"}}));
    m.ok("execute", json!({"command": "review.newComment", "params": {"text": "Check"}, "caller": "Reviewer C"}));
    let comments = m.ok("execute", json!({"command": "review.comments"}));
    assert!(comments.to_string().contains("Reviewer C"), "{comments}");
    // Document properties: the last author of a save.
    m.ok("save", json!({"path": "signed.docx", "caller": "Reviewer D"}));
    let props = m.ok("execute", json!({"command": "file.properties", "params": {}}));
    assert_eq!(props["lastModifiedBy"], "Reviewer D", "{props}");
    assert_eq!(props["creator"], "Reviewer D", "a document with no author gets the caller (as in every craft app): {props}");
    // The default comes back after the call.
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "!"}}));
    let changes = m.ok("execute", json!({"command": "review.changes"}));
    assert_eq!(changes["result"].as_array().unwrap().last().unwrap()["author"], "Agent Default");
}

// §8 Annotations: readOnlyHint only on reads, destructiveHint on tools that delete or
// overwrite, idempotentHint where true; structuredContent on every result (checked by the client).
#[test]
fn annotations_say_what_each_tool_does() {
    let d = Dir::new("annotations");
    let mut m = Mcp::start(&d.0, &[]);
    let tools = m.request("tools/list", json!({}))["result"]["tools"].as_array().unwrap().clone();
    let reads = ["list_commands", "inspect", "render", "screenshot", "ui_inspect", "server_status", "job_status", "render_preview", "open"];
    for t in &tools {
        let name = t["name"].as_str().unwrap();
        let a = &t["annotations"];
        for k in ["readOnlyHint", "destructiveHint", "idempotentHint", "openWorldHint"] {
            assert!(a[k].is_boolean(), "{name} lacks {k}");
        }
        let ro = a["readOnlyHint"] == true;
        if reads.contains(&name) {
            assert!(ro && a["destructiveHint"] == false, "{name} reads only: {a}");
        } else {
            assert!(!ro, "{name} changes something and must not claim readOnlyHint: {a}");
        }
        assert!(t["inputSchema"]["properties"]["caller"].is_object(), "{name} takes caller");
    }
    let by = |n: &str| tools.iter().find(|t| t["name"] == n).unwrap()["annotations"].clone();
    for n in ["save", "execute", "batch", "new"] {
        assert_eq!(by(n)["destructiveHint"], true, "{n}");
    }
    // WHIQ (point 144): opening a document reads its file and changes nothing
    assert_eq!((by("open")["readOnlyHint"].as_bool(), by("open")["destructiveHint"].as_bool()), (Some(true), Some(false)));
    for n in ["cancel", "evict"] {
        assert_eq!(
            (by(n)["readOnlyHint"].as_bool(), by(n)["destructiveHint"].as_bool(), by(n)["idempotentHint"].as_bool()),
            (Some(false), Some(false), Some(true)),
            "{n}"
        );
    }
    assert_eq!(by("new")["idempotentHint"], true);
    assert_eq!(by("save")["idempotentHint"], false);
    // `_meta["whiq/files"]`: the arguments naming files a call reads, and whether it opens the document.
    let files = |n: &str| tools.iter().find(|t| t["name"] == n).unwrap()["_meta"]["whiq/files"].clone();
    assert_eq!(files("open"), json!({"read": ["path"], "opens": true}));
    assert_eq!(files("new"), json!({"read": ["path"], "opens": true}), "a template file to start from");
    assert!(files("save").is_null(), "a save's path is written, not read");
    // (item 29.8) the commands execute and batch run that read a file the call names, and the params naming it (a supervisor
    // stages those files); each is a command
    let cmds = json!({"read": [], "opens": false, "commands": {"insert.picture": ["path"], "insert.textFromFile": ["path"], "styles.organizer": ["path"], "styles.copyFrom": ["path"], "review.compare": ["path", "original"], "review.combine": ["path", "original"], "styles.applyTheme": ["theme.logo"], "font.add": ["path"], "mailings.recipients": ["path"], "insert.object": ["path"], "tools.attachTemplate": ["path"], "tools.updateStyles": ["path"], "picture.change": ["path"]}});
    assert_eq!(files("execute"), cmds);
    assert_eq!(files("batch"), cmds);
    for id in cmds["commands"].as_object().unwrap().keys() {
        let l = m.ok("list_commands", json!({"query": id}));
        assert!(l.to_string().contains(&format!("\"{id}\"")), "{id} is a command: {l}");
    }
    // a command shows the parameters its route reads (the tool it replaced read them): an agent finds them with the command
    let l = m.ok("list_commands", json!({"query": "text.insert"}));
    assert!(l.to_string().contains("paragraphs?: bool"), "{l}");
    // (item 64.3) one way in the five engines: query, offset, limit — one answer, {items, total, offset}
    let l = m.ok("list_commands", json!({"query": "format.", "offset": 1, "limit": 2}));
    assert!(l["items"].as_array().unwrap().len() == 2 && l["total"].as_u64().unwrap() > 2 && l["offset"] == 1, "{l}");
    let e = m.err("list_commands", json!({"filter": "format."}), "invalid_argument");
    assert!(e["next_step"].as_str().unwrap().contains("query"), "{e}");
    // the command door says what it runs and how a batch fails
    let desc = |n: &str| tools.iter().find(|t| t["name"] == n).unwrap()["description"].as_str().unwrap().to_string();
    assert!(desc("execute").contains("list_commands") && desc("execute").contains("are the tools new / open"), "{}", desc("execute"));
    assert!(desc("batch").contains("keepGoing") && desc("batch").contains("failed_at"), "{}", desc("batch"));
    // (item 29.8) the platform's own tools are marked
    let platform: Vec<&str> = tools.iter().filter(|t| t["_meta"]["whiq/audience"] == "platform").map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(platform, ["evict", "render_preview"]);
    for t in &tools {
        for k in t["_meta"]["whiq/files"]["read"].as_array().into_iter().flatten() {
            assert!(t["inputSchema"]["properties"][k.as_str().unwrap()].is_object(), "{}: `{k}` is in its schema", t["name"]);
        }
    }
    // Every kind of result carries structuredContent: JSON, images, errors.
    let img = m.call("render", json!({"page": 1, "dpi": 36}));
    assert_eq!(img["content"][0]["type"], "image");
    assert_eq!(img["structuredContent"]["pages"][0]["page"], 1);
}

// §10 Bidi: a paragraph's base direction from its first strong character; Arabic is shaped in
// PNG and PDF with embedded font subsets.
#[test]
fn arabic_paragraphs_are_right_to_left_and_exported_with_embedded_fonts() {
    let d = Dir::new("bidi");
    let mut m = Mcp::start(&d.0, &[]);
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "مرحبا بالعالم\nHello world\n١٢٣ ثم نص", "paragraphs": true}}));
    let doc = m.ok("inspect", json!({}));
    let blocks = doc["blocks"].as_array().unwrap();
    let rtl = |i: usize| blocks[i]["props"]["bidi"] == true;
    assert!(rtl(0), "Arabic first: right to left: {}", blocks[0]);
    assert!(!rtl(1), "English line: left to right: {}", blocks[1]);
    assert!(rtl(2), "digits then Arabic: right to left: {}", blocks[2]);
    let img = m.call("render", json!({"dpi": 72}));
    assert_eq!(img["isError"], false);
    m.ok("save", json!({"path": "arabic.pdf"}));
    let pdf = std::fs::read(d.path("arabic.pdf")).unwrap();
    let s = String::from_utf8_lossy(&pdf);
    assert!(s.contains("/FontFile") || s.contains("/FontFile2") || s.contains("/FontFile3"), "fonts are embedded");
    // Subset fonts are named with a six-letter tag (`ABCDEF+Name`).
    let subset = s.split("/BaseFont").skip(1).any(|t| t.trim_start().trim_start_matches('/').chars().take(7).collect::<String>().ends_with('+'));
    assert!(subset, "fonts are embedded as subsets");
    // WHIQ (corpus gate W6): the Arabic line (in the default font, Aptos) is set in the embedded
    // Arabic face server_status names, whatever the host has (Windows set it in its Arial).
    let st = m.ok("server_status", json!({}));
    if let Some(arabic) = st["fonts"]["arabic"].as_str() {
        let want = format!("+{}", arabic.replace(' ', ""));
        assert!(
            s.contains(&want),
            "the PDF embeds {want}: {:?}",
            s.split("/BaseFont").skip(1).map(|t| t.chars().take(40).collect::<String>()).collect::<Vec<_>>()
        );
        assert_eq!(st["fonts"]["default"], "Carlito", "the stand-in for Aptos and Calibri is embedded: {}", st["fonts"]);
    }
}

/// The round trip through MCP: every corpus document (hand-written packages with tracked changes,
/// moves, SmartArt, a chart, custom XML, `w14` and future markup, OLE, a 3-D model, headers,
/// footers, notes, macros…) opens with nothing a save would drop (`open`'s check), and opened and saved through the server
/// keeps every part, relationship and story element.
#[test]
fn every_corpus_document_survives_open_and_save_through_mcp() {
    let d = Dir::new("corpus");
    let mut m = Mcp::start(&d.0, &[]);
    for (name, bytes) in corpus::corpus() {
        std::fs::write(d.path(name), &bytes).unwrap();
        let rc = m.ok("open", json!({"path": name}));
        assert!(rc.get("would_drop").is_none() && rc.get("save_check").is_none(), "{name}: {rc}");
        let saved = format!("saved-{name}");
        m.ok("save", json!({"path": saved}));
        let after = std::fs::read(d.path(&saved)).unwrap();
        let report = wordcraft_docx::roundtrip::compare(&bytes, &after).unwrap();
        assert!(report.lossless(), "{name}: {:?}", report.summary());
        // An edit elsewhere in the document keeps the unknown markup too.
        m.ok("execute", json!({"command": "caret.docEnd"}));
        m.ok("execute", json!({"command": "text.insert", "params": {"text": " (edited)"}}));
        let edited = format!("edited-{name}");
        m.ok("save", json!({"path": edited}));
        let after = std::fs::read(d.path(&edited)).unwrap();
        let report = wordcraft_docx::roundtrip::compare(&bytes, &after).unwrap();
        let losses: Vec<String> = report.summary().into_iter().filter(|l| !l.contains("paragraph") || !l.contains("(edited)")).collect();
        assert!(losses.is_empty(), "{name} after an edit: {losses:?}");
    }
    let e = m.err("open", json!({"path": "missing.docx"}), "not_found");
    assert!(!e["next_step"].as_str().unwrap().is_empty());
}

/// Hostile input never takes the server down.
#[test]
fn garbage_lines_get_answers_and_the_server_stays_up() {
    let d = Dir::new("garbage");
    let mut m = Mcp::start(&d.0, &[]);
    // Hostile numbers are clamped or refused, never fatal.
    let id = m.send("tools/call", json!({"name": "execute", "arguments": {"command": "insert.table", "params": {"rows": 1e30, "cols": -5}}}));
    let r = m.reply(id);
    client::check_shape("execute", &r["result"]);
    let r = m.call("execute", json!({"command": "text.insert", "params": [1, 2, 3]}));
    client::check_shape("execute", &r);
    let r = m.request("tools/call", json!({"name": 42, "arguments": "nope"}));
    assert!(r.get("error").is_some() || r["result"]["isError"] == true, "{r}");
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "still here"}}));
    assert_eq!(text_of(&mut m), "still here");
    let _: Value = m.ok("server_status", json!({}));
}

// Review as in Word (item 64: review_edit and changes were removed): Track Changes on, the words selected — a near match for a
// misspelt anchor — and typed over, commented on or deleted, by the caller; the change report with locations; accept / reject per
// change and per author.
#[test]
fn review_edits_by_anchor_are_tracked_reported_and_resolvable() {
    let d = Dir::new("review");
    let mut m = Mcp::start(&d.0, &["--author", "Drafting Agent"]);
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "Payment is due within thirty days.\nThe supplier may terminate on notice.\nGoverning law: England.", "paragraphs": true}}),
    );
    m.ok("save", json!({"path": "contract.docx"}));
    let r = m.ok(
        "batch",
        json!({"caller": "Legal Reviewer", "commands": [
            {"command": "review.trackChanges", "params": {"value": true}},
            {"command": "select.text", "params": {"text": "thirty days"}},
            {"command": "text.insert", "params": {"text": "forty-five days"}},
            {"command": "select.text", "params": {"text": "terminate on notice."}},
            {"command": "caret.end", "params": {}},
            {"command": "text.newParagraph", "params": {}},
            {"command": "text.insert", "params": {"text": "Notice must be given in writing."}},
            {"command": "select.text", "params": {"text": "Governing law"}},
            {"command": "review.newComment", "params": {"text": "Confirm with the client."}},
            {"command": "select.text", "params": {"text": "The suplier may", "fuzzy": true}},
            {"command": "text.delete", "params": {}},
        ]}),
    );
    let results = r["results"].as_array().unwrap();
    assert!(results.iter().all(|x| x["ok"] == true), "{r}");
    assert_eq!(results[9]["result"]["match"]["kind"], "fuzzy", "a near match is reported as such: {}", results[9]);
    // The report: every change by the caller, with location and context; the comment too.
    let rep = m.ok("execute", json!({"command": "review.changeReport", "params": {}}));
    let list = rep["changes"].as_array().unwrap();
    assert!(list.iter().all(|c| c["author"] == "Legal Reviewer"), "{rep}");
    assert!(list.iter().all(|c| c["location"]["start"]["path"].is_array() && c["context"].is_string()));
    assert_eq!(rep["comments"][0]["author"], "Legal Reviewer");
    let replace_ids: Vec<Value> =
        list.iter().filter(|c| matches!(c["text"].as_str(), Some("thirty days" | "forty-five days"))).map(|c| c["id"].clone()).collect();
    assert_eq!(replace_ids.len(), 2, "a deletion and an insertion: {rep}");
    // A second reviewer's edit, then accept one change, reject by author.
    m.ok("batch", json!({"caller": "Second Reviewer", "commands": [{"command": "select.text", "params": {"text": "England"}}, {"command": "text.insert", "params": {"text": "England and Wales"}}]}));
    let r = m.ok("execute", json!({"command": "review.resolve", "params": {"accept": true, "ids": replace_ids}}));
    assert_eq!(r["resolved"].as_array().unwrap().len(), 2, "{r}");
    let r = m.ok("execute", json!({"command": "review.resolve", "params": {"accept": false, "author": "second reviewer"}}));
    assert!(!r["resolved"].as_array().unwrap().is_empty(), "{r}");
    let text = m.ok("execute", json!({"command": "document.text", "params": {}}))["text"].as_str().unwrap().to_string();
    assert!(text.contains("forty-five days") && text.contains("Governing law: England.") && !text.contains("Wales"), "{text}");
    // Words that are not there: nothing is selected, the closest phrases are said.
    let before = m.ok("execute", json!({"command": "document.text", "params": {}}))["text"].clone();
    let e = m.err("execute", json!({"command": "select.text", "params": {"text": "zebra crossing rules", "fuzzy": true}}), "not_found");
    assert!(e.to_string().contains("nothing was selected"), "{e}");
    assert_eq!(m.ok("execute", json!({"command": "document.text", "params": {}}))["text"], before);
    let f = m.ok("execute", json!({"command": "select.text", "params": {"text": "GOVERNING LAW", "matchCase": false}}));
    assert_eq!(f["match"]["kind"], "case", "{f}");
    // Saved, the changes are in the file with the reviewer's name.
    m.ok("save", json!({"path": "reviewed.docx"}));
    let bytes = std::fs::read(d.path("reviewed.docx")).unwrap();
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    std::io::Read::read_to_string(&mut z.by_name("word/document.xml").unwrap(), &mut xml).unwrap();
    assert!(xml.contains("w:author=\"Legal Reviewer\"") && xml.contains("<w:ins ") && xml.contains("<w:del "), "tracked in the file");
    // Comparing with the original lists the differences.
    // (item 64: Review > Compare, the command review.compare; compare_documents, the tool, was removed)
    m.ok("execute", json!({"command": "review.compare", "params": {"original": "contract.docx", "path": "reviewed.docx", "author": "Comparer"}}));
    let cmp = m.ok("execute", json!({"command": "review.changeReport", "params": {}}));
    assert!(!cmp["changes"].as_array().unwrap().is_empty(), "{cmp}");
}

// A theme restyles the open document as one style batch.
#[test]
fn a_theme_restyles_the_open_document() {
    let d = Dir::new("theme");
    let mut m = Mcp::start(&d.0, &[]);
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "Hello"}}));
    let t =
        m.ok("execute", json!({"command": "styles.applyTheme", "params": {"theme": {"fonts": {"body": "Inter"}, "colors": {"primary": "#880000"}}}}));
    assert!(t["applied"].as_array().unwrap().iter().any(|x| x == "body font"), "{t}");
}

// A hard kill: the documents set aside beside the active one are in checkpoints too.
#[test]
fn a_hard_kill_keeps_a_checkpoint_of_every_open_document() {
    let d = Dir::new("checkpoint-all");
    let mut m = Mcp::start(&d.0, &["--checkpoint-edits", "1", "--checkpoint-secs", "0"]);
    m.ok("save", json!({"path": "first.docx"}));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "first draft"}}));
    // An open sets the unsaved first document aside (it stays open) and edits a second one.
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "Second document."}}));
    m.ok("save", json!({"path": "second.docx"}));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "More. "}}));
    let find = |prefix: &str| d.names().into_iter().find(|n| n.starts_with(prefix) && n.ends_with(".docx"));
    let first = wait_for("the first document's checkpoint", || find("first.recovered-"));
    let second = wait_for("the second document's checkpoint", || find("second.recovered-"));
    m.child.kill().unwrap();
    client::wait_exit(&mut m.child);
    assert_eq!(file_text(&d.path(&first)), "first draft");
    assert!(file_text(&d.path(&second)).contains("Second document."));
}

// Document handles: an export started in the process the user's document is open in never touches it.
#[test]
fn document_handles_keep_an_export_apart_from_the_open_document() {
    let d = Dir::new("handles");
    let mut m = Mcp::start(&d.0, &[]);
    let user = m.ok("new", json!({}))["document"].as_str().unwrap().to_string();
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "The user's unsaved work."}}));
    let export = m.ok("new", json!({}))["document"].as_str().unwrap().to_string();
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "Export\nBody.", "paragraphs": true}}));
    assert_ne!(export, user);
    m.ok("save", json!({"path": "export.docx", "document": export}));
    assert!(d.path("export.docx").is_file());
    // The user's document is as it was, unsaved; a call naming it acts on it, the active one comes back.
    assert_eq!(m.ok("execute", json!({"command": "document.text", "params": {}, "document": user}))["text"], "The user's unsaved work.");
    assert!(text_of(&mut m).contains("Export"), "the export is still the active document");
    let st = m.ok("server_status", json!({}));
    let docs = st["documents"].as_array().unwrap();
    assert_eq!(docs.len(), 2, "{st}");
    assert_eq!((docs[0]["document"].as_str(), docs[0]["active"].as_bool()), (Some(export.as_str()), Some(true)), "{st}");
    assert!(docs.iter().any(|x| x["document"] == user.as_str() && x["dirty"] == true), "{st}");
    // close: refused with unsaved changes; the saved export closes and the user's document is active.
    m.err("close", json!({"document": user}), "failed");
    let r = m.ok("close", json!({"document": export}));
    assert_eq!(r["active_document"], user.as_str(), "{r}");
    assert_eq!(text_of(&mut m), "The user's unsaved work.");
    // An unknown handle names the open ones; a failed open leaves everything as it was.
    let e = m.err("execute", json!({"command": "document.text", "params": {}, "document": "doc-99"}), "not_found");
    assert_eq!(e["open_documents"], json!([user]), "{e}");
    m.err("open", json!({"path": "missing.docx"}), "not_found");
    assert_eq!(m.ok("server_status", json!({}))["documents"].as_array().unwrap().len(), 1);
    assert_eq!(text_of(&mut m), "The user's unsaved work.");
    // Every document with unsaved work is recovered when the client goes away, each to its own file.
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "Second export, not saved."}}));
    m.close();
    let recovered: Vec<String> = d.names().into_iter().filter(|n| n.contains(".recovered-") && n.ends_with(".docx")).collect();
    assert_eq!(recovered.len(), 2, "{:?}", d.names());
    let mut texts = Vec::new();
    for f in &recovered {
        let mut m = Mcp::start(&d.0, &[]);
        m.ok("open", json!({"path": f}));
        texts.push(text_of(&mut m));
    }
    assert!(texts.iter().any(|t| t == "The user's unsaved work.") && texts.iter().any(|t| t.contains("Second export")), "{texts:?}");
    // `evict` saves and closes every open document too.
    let mut m = Mcp::start(&d.0, &[]);
    let a = m.ok("new", json!({}))["document"].as_str().unwrap().to_string();
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "one"}}));
    let b = m.ok("new", json!({}))["document"].as_str().unwrap().to_string();
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "two"}}));
    let r = m.ok("evict", json!({}));
    let ev = r["evicted"].as_array().unwrap();
    assert_eq!(ev.len(), 2, "{r}");
    assert!(ev.iter().all(|e| e["recovered_path"].is_string()) && ev[0]["document"] == b.as_str() && ev[1]["document"] == a.as_str(), "{r}");
}

/// Pages of a PDF (`/Type /Page` objects, not `/Pages`).
fn pdf_pages(bytes: &[u8]) -> usize {
    // Objects may sit in compressed object streams: inflate every stream first.
    let mut text = String::from_utf8_lossy(bytes).into_owned();
    let mut at = 0;
    while let Some(i) = find(bytes, b"stream", at) {
        let start = i + 6 + if bytes.get(i + 6) == Some(&b'\r') { 2 } else { 1 };
        let Some(end) = find(bytes, b"endstream", start) else { break };
        if let Ok(out) = miniz_oxide::inflate::decompress_to_vec_zlib(&bytes[start..end]) {
            text.push_str(&String::from_utf8_lossy(&out));
        }
        at = end + 9;
    }
    let t = text.replace("/Type/", "/Type /");
    t.matches("/Type /Page").count() - t.matches("/Type /Pages").count()
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    hay.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|i| i + from)
}

fn png_size(b64: &str) -> (u32, u32) {
    // The PNG header (IHDR) lies within the first bytes: decode just enough of the base64.
    let head: String = b64.chars().take(44).collect();
    let mut bytes = Vec::new();
    let val = |c: char| "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".find(c).unwrap() as u32;
    for chunk in head.as_bytes().chunks(4) {
        let n = chunk.iter().fold(0u32, |acc, c| (acc << 6) | val(*c as char));
        bytes.extend_from_slice(&[(n >> 16) as u8, (n >> 8) as u8, n as u8]);
    }
    (u32::from_be_bytes(bytes[16..20].try_into().unwrap()), u32::from_be_bytes(bytes[20..24].try_into().unwrap()))
}

// Render: PNG at a chosen DPI and PDF, with and without markup, for a page range.
#[test]
fn pages_render_to_png_and_pdf_by_range_with_and_without_markup() {
    let d = Dir::new("render");
    let mut m = Mcp::start(&d.0, &[]);
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "One\nFirst page text.", "paragraphs": true}}));
    m.ok("execute", json!({"command": "insert.pageBreak"}));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "Two\nSecond page text.", "paragraphs": true}}));
    m.ok("execute", json!({"command": "insert.pageBreak"}));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "Three\nThird page text.", "paragraphs": true}}));
    m.ok("batch", json!({"caller": "Reviewer", "commands": [
        {"command": "review.trackChanges", "params": {"value": true}},
        {"command": "select.text", "params": {"text": "Second page"}}, {"command": "text.insert", "params": {"text": "Middle page"}},
        {"command": "select.text", "params": {"text": "Third page"}}, {"command": "review.newComment", "params": {"text": "A remark for the margin."}},
    ]}));
    // A range at a DPI: one image per page, sized by the DPI.
    let r = m.call("render", json!({"pages": "1-3", "dpi": 72}));
    let imgs: Vec<String> =
        r["content"].as_array().unwrap().iter().filter(|c| c["type"] == "image").map(|c| c["data"].as_str().unwrap().to_string()).collect();
    assert_eq!(imgs.len(), 3);
    assert_eq!(png_size(&imgs[0]), (612, 792), "Letter at 72 dpi");
    let hi = m.call("render", json!({"page": 2, "dpi": 144}));
    assert_eq!(png_size(hi["content"][0]["data"].as_str().unwrap()), (1224, 1584));
    let some = m.call("render", json!({"pages": "2-", "dpi": 36}));
    assert_eq!(some["structuredContent"]["pages"].as_array().unwrap().iter().map(|p| p["page"].as_u64().unwrap()).collect::<Vec<_>>(), [2, 3]);
    // With and without markup: the page with the change and comment differs.
    let plain = m.call("render", json!({"page": 3, "dpi": 50, "markup": false}));
    let marked = m.call("render", json!({"page": 3, "dpi": 50, "markup": true}));
    assert_ne!(plain["content"][0]["data"], marked["content"][0]["data"], "markup shows the comment");
    assert_eq!(marked["structuredContent"]["markup"], true);
    m.err("render", json!({"pages": "4-9"}), "out_of_range");
    m.err("render", json!({"page": 1, "dpi": 5000}), "invalid_argument");
    // PDF: all pages, a range, with and without markup.
    m.ok("save", json!({"path": "all.pdf"}));
    m.ok("save", json!({"path": "two.pdf", "pages": "2-3"}));
    m.ok("save", json!({"path": "marked.pdf", "pages": "2-3", "markup": true}));
    let (all, two, marked) =
        (std::fs::read(d.path("all.pdf")).unwrap(), std::fs::read(d.path("two.pdf")).unwrap(), std::fs::read(d.path("marked.pdf")).unwrap());
    assert_eq!((pdf_pages(&all), pdf_pages(&two), pdf_pages(&marked)), (3, 2, 2));
    assert_ne!(two, marked, "markup changes the PDF");
    m.err("save", json!({"path": "bad.pdf", "pages": "7"}), "out_of_range");
    // The command line does the same.
    m.ok("save", json!({"path": "doc.docx"}));
    let cli = |args: &[&str]| std::process::Command::new(client::binary()).args(args).current_dir(&d.0).output().unwrap();
    let o = cli(&["render", "doc.docx", "page.png", "--pages", "2-3", "--dpi", "36", "--markup"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(d.path("page-2.png").is_file() && d.path("page-3.png").is_file() && !d.path("page-1.png").exists());
    let o = cli(&["convert", "doc.docx", "cli.pdf", "--pages", "1-2"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(pdf_pages(&std::fs::read(d.path("cli.pdf")).unwrap()), 2);
}

// §3 Idle eviction (`--idle-evict-secs`) and `evict` (for a supervisor): the work is auto-saved in
// the write root, a call that needs the document answers `evicted` with the file until one is
// opened, and server_status lists the eviction.
#[test]
fn idle_eviction_and_evict_auto_save_and_name_the_file() {
    let d = Dir::new("idle");
    let mut m = Mcp::start(&d.0, &["--idle-evict-secs", "1"]);
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "Idle work"}}));
    std::thread::sleep(Duration::from_millis(2600));
    let e = m.err("execute", json!({"command": "document.text", "params": {}}), "evicted");
    let p = e["recovered_path"].as_str().unwrap().to_string();
    assert!(p.starts_with(&d.0.to_string_lossy().into_owned()) && p.contains(".recovered-"), "{e}");
    let st = m.ok("server_status", json!({}));
    assert_eq!(st["evicted"][0]["recovered_path"], p.as_str(), "{st}");
    m.ok("open", json!({"path": p}));
    assert_eq!(text_of(&mut m), "Idle work");
    drop(m);
    let mut m = Mcp::start(&d.0, &[]);
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "Supervised"}}));
    let r = m.ok("evict", json!({"reason": "the supervisor needs the memory"}));
    let p = r["evicted"][0]["recovered_path"].as_str().unwrap().to_string();
    let e = m.err("execute", json!({"command": "text.insert", "params": {"text": "x"}}), "evicted");
    assert_eq!(e["recovered_path"], p.as_str());
    m.ok("open", json!({"path": p}));
    assert_eq!(text_of(&mut m), "Supervised");
}

// WHIQ (2026-10-30): the Preview pane is drawn by the engine (render_preview), and agents read
// Word files through it as Markdown (export_markdown), in parts for any size.
#[test]
fn render_preview_and_export_markdown_draw_the_document_in_parts() {
    let d = Dir::new("preview");
    std::fs::write(d.path("chart.png"), corpus::PNG).unwrap();
    let mut m = Mcp::start(&d.0, &[]);
    // A Markdown file opened as Word opens a file; the picture inserted and the Arabic line typed as a person would.
    let md = "# Findings\n\nThe roof is **sound**.\n\n| Room | Area |\n|---|---|\n| Hall | 40 m² |\n\n1. First step\n2. Second step\n";
    std::fs::write(d.path("survey.md"), md).unwrap();
    m.ok("open", json!({"path": "survey.md"}));
    m.ok("execute", json!({"command": "caret.docEnd"}));
    m.ok("execute", json!({"command": "text.newParagraph"}));
    m.ok("execute", json!({"command": "insert.picture", "params": {"path": "chart.png", "alt": "Floor plan"}}));
    m.ok("execute", json!({"command": "text.newParagraph"}));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "مرحبا بالعالم"}}));
    let full = m.call("render_preview", json!({}));
    assert_eq!(full["isError"], false, "{full}");
    let sc = &full["structuredContent"];
    let html = sc["html"].as_str().unwrap();
    assert!(html.starts_with("<!DOCTYPE html>") && html.contains("<div class=\"file-head\">") && html.contains("<div class=\"page\""));
    assert!(html.contains(">Findings</h1>") && html.contains("font-weight:700") && html.contains("<table"));
    assert!(html.contains("data:image/png;base64,"), "the picture is embedded");
    assert!(html.contains(">1.</span>") && html.contains("<p dir=\"rtl\""), "list labels and RTL");
    assert_eq!((sc["part"].as_u64(), sc["parts"].as_u64()), (Some(1), Some(1)));
    assert_eq!(sc["stats"]["pictures"], 1);
    // The page is sent once: the text block carries the rest of the answer.
    let text = full["content"][0]["text"].as_str().unwrap();
    assert!(!text.contains("<!DOCTYPE") && text.contains("\"html_in\""), "{text}");
    // Markdown for reading.
    let r = m.ok("export_markdown", json!({}));
    let md = r["markdown"].as_str().unwrap();
    assert!(md.starts_with("# Findings\n\nThe roof is **sound**."), "{md}");
    assert!(
        md.contains("| Room | Area |\n| --- | --- |\n| Hall | 40 m² |")
            && md.contains("1. First step\n2. Second step")
            && md.contains("![Floor plan](picture:"),
        "{md}"
    );
    // A long document: parts of the caller's size, every one reachable, nothing cut.
    m.ok("new", json!({}));
    let lines: Vec<String> = (0..1500).map(|i| format!("Paragraph {i} {}", "with words ".repeat(10))).collect();
    m.ok("execute", json!({"command": "text.insert", "params": {"text": lines.join("\n"), "paragraphs": true}}));
    let first = m.ok("export_markdown", json!({"part_size": 20000}));
    let parts = first["parts"].as_u64().unwrap();
    assert!(parts >= 8, "{first}");
    assert_eq!(first["next_part"], 2);
    let mut joined = String::new();
    for n in 1..=parts {
        let r = m.ok("export_markdown", json!({"part_size": 20000, "part": n}));
        assert!(r.get("truncated").is_none(), "parts are never trimmed");
        joined.push_str(r["markdown"].as_str().unwrap());
        joined.push_str("\n\n");
    }
    assert_eq!(joined.matches("Paragraph ").count(), 1500);
    // (item 26) a part larger than the answer rule allows is refused in words; the whole document goes to a file
    let e = m.err("export_markdown", json!({"part_size": 100_000_000u64}), "invalid_argument");
    assert!(e["reason"].as_str().unwrap().contains("partSize is from 200 to 114688 characters"), "{e}");
    m.ok("export_markdown", json!({"out": "whole.md"}));
    assert_eq!(std::fs::read_to_string(d.path("whole.md")).unwrap().matches("Paragraph ").count(), 1500, "the file holds the whole document");
    let last = m.ok("render_preview", json!({"part_size": 20000, "part": parts}));
    assert_eq!(last["next_part"], Value::Null);
    let e = m.err("render_preview", json!({"part_size": 20000, "part": parts + 5}), "out_of_range");
    assert!(e["reason"].as_str().unwrap().contains(&format!("{parts} parts")), "{e}");
    let w = m.ok("render_preview", json!({"pages": "2"}));
    assert!(w["pages"]["from"] == 2 && w["blocks"]["from"].as_u64().unwrap() > 0, "{}", w["blocks"]);
    // To a file, the whole document.
    let f = m.ok("export_markdown", json!({"out": "long.md"}));
    assert_eq!(f["parts"], 1);
    assert_eq!(std::fs::read_to_string(d.path("long.md")).unwrap().matches("Paragraph ").count(), 1500);
    // A file drawn without opening it: the open document is untouched.
    m.ok("save", json!({"path": "long.docx"}));
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "Open one"}}));
    let pf = m.ok("render_preview", json!({"path": "long.docx", "part_size": 20000}));
    assert!(pf["html"].as_str().unwrap().contains("<div class=\"file-head\">long.docx · part 1 of"));
    assert_eq!(m.ok("execute", json!({"command": "document.text", "params": {}}))["text"], "Open one");
    m.err("render_preview", json!({"path": "missing.docx"}), "not_found");
}

/// Many edits in one call: 300 review operations (replace all, paragraphs, comments, table rows
/// and cells) and a batch of 300 commands.
#[test]
fn hundreds_of_edits_go_in_one_call() {
    let d = Dir::new("bulk");
    let mut m = Mcp::start(&d.0, &[]);
    let mut md = String::from("# Register\n\n| Item | Owner |\n|---|---|\n| first | nobody |\n\n");
    for i in 0..200 {
        md.push_str(&format!("Clause {i}: the Contractor shall deliver item {i}.\n\n"));
    }
    std::fs::write(d.path("clauses.md"), &md).unwrap();
    m.ok("open", json!({"path": "clauses.md"}));
    // As a reviewer in Word (item 64: what review_edit's 300 operations did): Track Changes on, Replace All, a note typed after
    // each of 100 clauses, a comment on each of 100 more, a cell typed over, 98 rows added by Tab in the last cell — one batch.
    let mut commands = vec![
        json!({"command": "review.trackChanges", "params": {"value": true}}),
        json!({"command": "edit.replaceAll", "params": {"text": "Contractor", "with": "Supplier"}}),
    ];
    for i in 0..100 {
        commands.push(json!({"command": "select.text", "params": {"text": format!("item {i}.")}}));
        commands.push(json!({"command": "caret.right"}));
        commands.push(json!({"command": "text.newParagraph"}));
        commands.push(json!({"command": "text.insert", "params": {"text": format!("Note {i} added.")}}));
    }
    for i in 100..200 {
        commands.push(json!({"command": "select.text", "params": {"text": format!("item {i}.")}}));
        commands.push(json!({"command": "review.newComment", "params": {"text": format!("Check {i}")}}));
    }
    commands.push(json!({"command": "select.text", "params": {"text": "nobody"}}));
    commands.push(json!({"command": "text.insert", "params": {"text": "Alice"}}));
    for i in 0..98 {
        commands.push(json!({"command": "text.tab"}));
        commands.push(json!({"command": "text.insert", "params": {"text": format!("row {i}")}}));
        commands.push(json!({"command": "text.tab"}));
        commands.push(json!({"command": "text.insert", "params": {"text": "owner"}}));
    }
    let n = commands.len();
    let t0 = Instant::now();
    let r = m.ok("batch", json!({"commands": commands}));
    let took = t0.elapsed();
    assert_eq!(r["ran"].as_u64(), Some(n as u64), "{}", &r.to_string()[..500.min(r.to_string().len())]);
    assert_eq!(r["results"][1]["result"]["replaced"], 200, "Replace All, every place");
    eprintln!("a reviewer's {n} commands in one batch: {took:?}");
    let text = m.ok("export_markdown", json!({"part_size": 114_688}))["markdown"].as_str().unwrap().to_string();
    assert_eq!(text.matches("{++Supplier++}{--Contractor--}").count(), 200, "replace all, tracked: {}", &text[..1500.min(text.len())]);
    assert_eq!(text.matches("{++Note ").count(), 100, "each note a tracked insertion");
    assert_eq!(text.matches("{>>C").count(), 100);
    assert!(text.contains("| {++row 97++} | {++owner++} |") && text.contains("| first | {++Alice++}{--nobody--} |"), "{}", &text[..600]);
    let changes = m.ok("execute", json!({"command": "review.changeReport", "params": {}}));
    assert!(changes["changes"].as_array().unwrap().len() >= 300);
    // 300 commands in one batch.
    let mut commands = vec![json!({"command": "caret.docEnd"})];
    for i in 0..299 {
        commands.push(if i % 3 == 0 {
            json!({"command": "text.newParagraph"})
        } else {
            json!({"command": "text.insert", "params": {"text": format!("typed {i} ")}})
        });
    }
    let t0 = Instant::now();
    let b = m.ok("batch", json!({"commands": commands}));
    eprintln!("batch, 300 commands: {:?}", t0.elapsed());
    assert_eq!(b["ran"], 300);
    assert!(text_of(&mut m).contains("typed 298"));
    // Not tracked: a plain Replace All of 200 places.
    let r = m.ok(
        "batch",
        json!({"commands": [
            {"command": "review.trackChanges", "params": {"value": false}},
            {"command": "edit.replaceAll", "params": {"text": "shall deliver", "with": "delivers"}}
        ]}),
    );
    assert_eq!(r["results"][1]["result"]["replaced"], 200, "{r}");
    let after = m.ok("export_markdown", json!({"part_size": 114_688}))["markdown"].as_str().unwrap().to_string();
    assert_eq!(after.matches("delivers ").count(), 200);
    assert!(!after.contains("shall deliver"));
    assert!(!after.contains("{++delivers"));
}

/// The owner's checklist (2026-10-30): an agent works a Word document fully, as a person in Word
/// does — read, create, edit, delete, search — on a real .docx saved and opened again.
#[test]
fn an_agent_works_a_word_document_like_a_person_in_word() {
    let d = Dir::new("person");
    std::fs::write(d.path("plan.png"), corpus::PNG).unwrap();
    std::fs::write(d.path("photo.png"), corpus::PNG).unwrap();
    let mut m = Mcp::start(&d.0, &[]);
    let md = "# Site report\n\nThe roof is sound.\n\n## Rooms\n\n| Room | Area |\n|---|---|\n| Hall | 40 m² |\n| Office | 12 m² |\n| Store | 6 m² |\n\n1. Inspect the stair\n2. Fix the gutter\n\nObsolete paragraph to remove.\n";
    std::fs::write(d.path("report.md"), md).unwrap();
    m.ok("open", json!({"path": "report.md"}));
    m.ok("execute", json!({"command": "insert.header", "params": {"text": "Acme Survey"}}));
    m.ok("execute", json!({"command": "insert.footer", "params": {"text": "Page "}}));
    m.ok("execute", json!({"command": "insert.closeHeader"}));
    m.ok("execute", json!({"command": "caret.docEnd"}));
    m.ok("execute", json!({"command": "text.newParagraph"}));
    m.ok("execute", json!({"command": "insert.picture", "params": {"path": "plan.png", "alt": "Floor plan"}}));
    // CREATE — a caption under the picture, a footnote, a comment, a heading, a section, a TOC.
    m.ok("execute", json!({"command": "select.text", "params": {"text": "The roof is sound."}}));
    m.ok("execute", json!({"command": "caret.end"}));
    m.ok("execute", json!({"command": "references.footnote", "params": {"text": "Checked on 30 October."}}));
    // (item 64: as in Word, where review_edit's operations did it) a heading above the list, a comment, a heading at the end
    let created = m.ok(
        "batch",
        json!({"commands": [
            {"command": "select.text", "params": {"text": "Inspect the stair"}},
            {"command": "caret.home"},
            {"command": "text.newParagraph"},
            {"command": "caret.left"},
            {"command": "text.insert", "params": {"text": "Actions"}},
            {"command": "para.numbering", "params": {"off": true}},
            {"command": "para.style", "params": {"style": "Heading 2"}},
            {"command": "select.text", "params": {"text": "Fix the gutter"}},
            {"command": "review.newComment", "params": {"text": "Before winter"}},
            {"command": "select.text", "params": {"text": "Obsolete paragraph to remove."}},
            {"command": "caret.right"},
            {"command": "text.newParagraph"},
            {"command": "text.insert", "params": {"text": "Appendix"}},
            {"command": "para.style", "params": {"style": "Heading 1"}},
        ]}),
    );
    assert_eq!(created["ran"], 14, "{created}");
    m.ok("execute", json!({"command": "select.text", "params": {"text": "Appendix"}}));
    m.ok("execute", json!({"command": "caret.home"}));
    m.ok("execute", json!({"command": "layout.break", "params": {"kind": "nextPage"}}));
    m.ok("execute", json!({"command": "caret.docEnd"}));
    m.ok("execute", json!({"command": "text.newParagraph"}));
    m.ok("execute", json!({"command": "insert.picture", "params": {"path": "photo.png", "alt": "Site photo"}}));
    m.ok("execute", json!({"command": "text.newParagraph"}));
    m.ok("execute", json!({"command": "insert.table", "params": {"rows": 2, "cols": 2}}));
    // the caret is in the new table's first cell: type, Tab, type
    m.ok(
        "batch",
        json!({"commands": [
            {"command": "text.insert", "params": {"text": "Key"}},
            {"command": "text.tab"},
            {"command": "text.insert", "params": {"text": "Value"}},
        ]}),
    );
    m.ok("execute", json!({"command": "caret.docStart"}));
    m.ok("execute", json!({"command": "references.toc", "params": {}}));
    // A real Word file: saved, closed, opened again.
    m.ok("save", json!({"path": "report.docx"}));
    m.ok("close", json!({}));
    m.ok("open", json!({"path": "report.docx"}));

    // READ — text in order with headings, lists, tables, footnotes, headers/footers, comments,
    // pictures, fields; styles; a picture of a page.
    let md = m.ok("export_markdown", json!({}))["markdown"].as_str().unwrap().to_string();
    let at = |s: &str| md.find(s).unwrap_or_else(|| panic!("`{s}` not in:\n{md}"));
    assert!(at("# Site report") < at("## Rooms") && at("## Rooms") < at("| Hall | 40 m² |"), "in order");
    assert!(at("1. Inspect the stair\n2. {==Fix the gutter") > 0, "list labels, a tight list");
    assert!(md.contains("> **Header:** Acme Survey") && md.contains("> **Footer:** Page"), "header and footer");
    assert!(md.contains("[^1]") && md.contains("[^1]: Checked on 30 October."), "footnote");
    assert!(md.contains("{>>C1") && md.contains("Before winter<<}"), "comment");
    assert!(md.contains("![Floor plan](picture:") && md.contains("![Site photo](picture:"), "pictures with alt text");
    assert!(md.contains("<!-- pagebreak -->"), "the section starts a new page");
    assert!(md.contains("Site report") && md.to_lowercase().contains("contents") || md.contains("Rooms\t"), "the TOC field's text");
    let styles: Vec<String> =
        m.ok("inspect", json!({}))["blocks"].as_array().unwrap().iter().filter_map(|b| b["style"].as_str().map(str::to_string)).collect();
    assert!(styles.iter().any(|s| s == "Heading1") && styles.iter().any(|s| s == "Heading2"), "{styles:?}");
    let page = m.call("render", json!({"page": 1, "dpi": 40}));
    assert_eq!(page["content"][0]["type"], "image");
    let prev = m.ok("render_preview", json!({}));
    assert!(
        prev["html"].as_str().unwrap().contains("Acme Survey") && prev["stats"]["footnotes"] == 1 && prev["stats"]["comments"] == 1,
        "{}",
        prev["stats"]
    );

    // SEARCH — find text with its locations; find and replace, tracked and not.
    let found = m.ok("execute", json!({"command": "edit.find", "params": {"text": "Office"}}));
    assert!(found["matches"].as_array().is_some_and(|v| !v.is_empty() && v[0]["start"]["path"].is_array()), "{found}");
    let r = m.ok(
        "batch",
        json!({"commands": [
            {"command": "review.trackChanges", "params": {"value": true}},
            {"command": "edit.replaceAll", "params": {"text": "m²", "with": "sq m"}},
            {"command": "review.trackChanges", "params": {"value": false}},
            {"command": "edit.replaceAll", "params": {"text": "gutter", "with": "downpipe"}},
        ]}),
    );
    assert_eq!(r["results"][1]["result"]["replaced"], 3, "tracked replace of every match: {r}");

    // EDIT — text, styles, tables, accept / reject, in one batch where they can be.
    let e = m.ok(
        "batch",
        json!({"commands": [
            {"command": "review.trackChanges", "params": {"value": true}},
            {"command": "select.text", "params": {"text": "The roof is sound"}},
            {"command": "caret.right"},
            {"command": "text.insert", "params": {"text": " and dry"}},
            // (the table of contents lists the heading first: the heading itself is the second "Appendix")
            {"command": "select.text", "params": {"text": "Appendix", "occurrence": 2}},
            {"command": "para.style", "params": {"style": "Heading 2"}},
            {"command": "select.text", "params": {"text": "Store"}},
            {"command": "table.insertRowBelow"},
            {"command": "text.insert", "params": {"text": "Lab"}},
            {"command": "text.tab"},
            {"command": "text.insert", "params": {"text": "9 sq m"}},
            {"command": "select.text", "params": {"text": "Store"}},
            {"command": "text.tab"},
            {"command": "text.insert", "params": {"text": "7 sq m"}},
        ]}),
    );
    assert_eq!(e["ran"], 14, "{e}");
    let ch = m.ok("execute", json!({"command": "review.changeReport", "params": {}}));
    let id_of = |want: &str| -> Vec<String> {
        ch["changes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["text"].as_str().is_some_and(|t| t.contains(want)))
            .map(|c| c["id"].as_str().unwrap().to_string())
            .collect()
    };
    let dry = id_of("and dry");
    assert_eq!(dry.len(), 1, "{ch}");
    // (item 66) the row added with Track Changes on is a tracked insertion of its own, as in Word
    assert!(
        ch["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["row"] == json!(true) && c["kind"] == "insert" && c["text"].as_str().is_some_and(|t| t.contains("Lab"))),
        "{ch}"
    );
    m.ok("execute", json!({"command": "review.resolve", "params": {"accept": false, "ids": dry}}));
    let sq = id_of("sq m");
    assert!(!sq.is_empty());
    let acc = m.ok("execute", json!({"command": "review.resolve", "params": {"accept": true, "ids": sq}}));
    assert!(acc["resolved"].as_array().is_some_and(|v| !v.is_empty()), "{acc}");
    let b = m.ok("batch", json!({"commands": [{"command": "caret.docStart"}, {"command": "para.heading1"}]}));
    assert_eq!(b["ran"], 2);

    // DELETE — a paragraph, a table row, a picture, a comment, a section.
    m.ok("execute", json!({"command": "review.resolve", "params": {"accept": true, "all": true}}));
    // As in Word: Track Changes off; the paragraph selected and deleted, the row deleted, the picture (found by its alt text in
    // inspect) selected and deleted, the comment deleted by its id (review.comments), the section break joined away.
    let blocks = m.ok("inspect", json!({}))["blocks"].as_array().unwrap().clone();
    let photo = blocks
        .iter()
        .find(|b| b["objects"].as_array().is_some_and(|o| o.iter().any(|x| x["alt"] == "Site photo")))
        .unwrap_or_else(|| panic!("no Site photo in {blocks:?}"));
    let at = |off: u64| json!({"story": "body", "path": [photo["index"]], "off": off});
    let comments = m.ok("execute", json!({"command": "review.comments", "params": {}}));
    let winter = comments["result"].as_array().unwrap().iter().find(|c| c["text"] == "Before winter").unwrap()["id"].clone();
    let del = m.ok(
        "batch",
        json!({"commands": [
            {"command": "review.trackChanges", "params": {"value": false}},
            {"command": "select.range", "params": {"anchor": at(0), "focus": at(photo["len"].as_u64().unwrap())}},
            {"command": "text.delete"},
            {"command": "select.text", "params": {"text": "Obsolete paragraph"}},
            {"command": "select.paragraph"},
            {"command": "text.delete"},
            {"command": "select.text", "params": {"text": "Office"}},
            {"command": "table.deleteRow"},
            {"command": "review.deleteComment", "params": {"id": winter}},
            {"command": "select.text", "params": {"text": "Appendix", "occurrence": 2}},
            {"command": "caret.home"},
            {"command": "text.backspace"},
        ]}),
    );
    assert_eq!(del["ran"], 12, "{del}");
    m.ok("save", json!({"path": "report-2.docx"}));
    m.ok("close", json!({}));
    m.ok("open", json!({"path": "report-2.docx"}));
    let md2 = m.ok("export_markdown", json!({}))["markdown"].as_str().unwrap().to_string();
    for gone in ["Obsolete paragraph", "| Office", "Site photo", "{>>", "{++", "{--", "<!-- section break -->"] {
        assert!(!md2.contains(gone), "`{gone}` is gone:\n{md2}");
    }
    assert!(!md2.contains("and dry"), "the rejected insertion is gone");
    for kept in ["The roof is sound.", "| Store | 7 sq m |", "| Lab | 9 sq m |", "Fix the downpipe", "![Floor plan](picture:"] {
        assert!(md2.contains(kept), "`{kept}` is kept:\n{md2}");
    }
}

/// v0.7.4: `export_markdown {path}` READS the file (as render_preview does) and never writes it;
/// `out` is where the Markdown goes, and it may not name a document or the file being read.
#[test]
fn export_markdown_reads_path_and_never_writes_over_it() {
    let d = Dir::new("md-read");
    let mut m = Mcp::start(&d.0, &[]);
    std::fs::write(d.path("contract.md"), "# Contract\n\nThe Supplier shall deliver.\n").unwrap();
    m.ok("open", json!({"path": "contract.md"}));
    m.ok("save", json!({"path": "contract.docx"}));
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "Open one"}}));
    let before = std::fs::read(d.path("contract.docx")).unwrap();
    let r = m.ok("export_markdown", json!({"path": "contract.docx"}));
    assert!(r["markdown"].as_str().unwrap().starts_with("# Contract\n\nThe Supplier shall deliver."), "{r}");
    assert_eq!(r["read"], "contract.docx");
    assert_eq!(std::fs::read(d.path("contract.docx")).unwrap(), before, "the file is byte for byte as it was");
    assert!(!d.names().iter().any(|n| n.starts_with("OLD_")), "no OLD_ copy: nothing was written over: {:?}", d.names());
    assert_eq!(m.ok("execute", json!({"command": "document.text", "params": {}}))["text"], "Open one", "the open document is untouched");
    // `out` writes the Markdown; `output` is refused with the name to use (item 64: it was read as `out`).
    let w = m.ok("export_markdown", json!({"path": "contract.docx", "out": "contract.md"}));
    assert_eq!(w["out"], "contract.md");
    assert!(std::fs::read_to_string(d.path("contract.md")).unwrap().starts_with("# Contract"));
    let e = m.err("export_markdown", json!({"path": "contract.docx", "output": "copy.md"}), "invalid_argument");
    assert!(e["next_step"].as_str().unwrap().contains("out"), "{e}");
    assert!(!d.path("copy.md").exists());
    // Never over a document, or over the file being read.
    for out in ["contract.docx", "other.docx", "t.dotx", "m.docm"] {
        let e = m.err("export_markdown", json!({"path": "contract.docx", "out": out}), "invalid_argument");
        assert!(e["reason"].as_str().unwrap().contains("out"), "{e}");
    }
    assert_eq!(std::fs::read(d.path("contract.docx")).unwrap(), before);
    m.err("export_markdown", json!({"path": "missing.docx"}), "not_found");
}

/// WHIQ item 29.3: the whole copy of a cut answer — a long warnings list, an error that echoes what was sent — is saved in the write
/// root, where the platform reads it and an agent can open it (it went to the system's temp folder).
#[test]
fn a_cut_answer_is_saved_whole_in_the_write_root() {
    let d = Dir::new("cut-root");
    let mut m = Mcp::start(&d.0, &[]);
    m.ok("execute", json!({"command": "text.insert", "params": {"text": "One paragraph."}}));
    // (item 64: three thousand unknown arguments made a long warnings list; they are refused now, at the first one)
    let root = d.0.to_string_lossy().to_string();
    let r = m.call("open", json!({"path": format!("{}.docx", "x".repeat(300_000))}));
    let path = r["structuredContent"]["result_truncated"]["full_result_path"].as_str().unwrap_or("").to_string();
    assert!(
        path.starts_with(&root) && std::path::Path::new(&path).is_file(),
        "the cut error is saved whole in the write root: {}",
        &r.to_string()[..400.min(r.to_string().len())]
    );
}
