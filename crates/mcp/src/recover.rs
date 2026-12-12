//! WHIQ: work is never lost. On eviction (memory pressure, the client going away), a panic or
//! SIGTERM, the open document is saved to `<name>.recovered-<stamp>.docx` inside the write root
//! (the document's folder, or the working directory, without one), and a marker
//! (`.wordcraft-recovered.json`) names it so the next call (in this process or the next one
//! started on the same root) answers `evicted` with the path and the step to take.
//!
//! A hard kill can't be caught (SIGKILL, the OOM killer, `TerminateProcess` on Windows, which is
//! how a supervisor or Task Manager ends a process there). For those, the runtime writes
//! **checkpoints**: every few edits or seconds of unsaved work ([`crate::runtime::Options`]), the
//! open document is saved to its recovered file in the background and listed in the marker, so a
//! hard kill loses at most the edits since the last checkpoint. One file serves the whole unsaved
//! stretch of a document (each checkpoint replaces it atomically; a later auto-save writes its final
//! state there too); once the document is saved, its checkpoint (never reported to the agent) is
//! removed.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Value, json};
use wordcraft_doc::Document;

/// The marker file listing recovered documents not yet reported to the agent.
pub const MARKER: &str = ".wordcraft-recovered.json";

/// The open document, as it stood after the last call.
#[derive(Clone)]
pub struct Snapshot {
    pub doc: Document,
    pub path: Option<PathBuf>,
    pub file_name: Option<String>,
    pub dirty: bool,
    pub paragraphs: usize,
    pub words: usize,
    /// Changes whenever the document does (to skip republishing an unchanged snapshot).
    pub rev: (u64, u64),
    /// WHIQ: the document's handle (`doc-3`).
    pub handle: String,
    /// WHIQ: the other open documents (most recently active first), with no `others` of their own.
    pub others: Vec<Snapshot>,
}

impl Snapshot {
    /// The document's name for people and for the recovered file: its file stem, else "untitled".
    pub fn stem(&self) -> String {
        let from_path = self.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned());
        let raw = from_path.or_else(|| self.file_name.clone()).unwrap_or_else(|| "untitled".into());
        // AGREED LIMIT (owner, 2026-11-28): 80 characters — a recovered file's name keeps the first 80 of the document's (other characters as `_`) — why: item 26 rule 6, "Necessary limits - agreed" — necessary because the name with its stamp must fit a file name on every system (the path is in the answer).
        let clean: String = raw.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ' | '.') { c } else { '_' }).take(80).collect();
        if clean.trim().is_empty() { "untitled".into() } else { clean.trim().to_string() }
    }

    pub fn info(&self) -> Value {
        json!({
            "document": self.handle,
            "name": self.stem(),
            "path": self.path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "dirty": self.dirty,
            "paragraphs": self.paragraphs,
            "words": self.words,
        })
    }
}

/// `2026-10-17T19:30:12Z` → `20261017-193012` (UTC): the stamp every craft app puts in a
/// recovered file's name, `<name>.recovered-<stamp>.<ext>` (CONTRACT-PARITY.md).
pub fn stamp() -> String {
    wordcraft_engine::cmd::now_iso().chars().filter(|c| !matches!(c, '-' | ':' | 'Z')).collect::<String>().replace('T', "-")
}

/// A recovered file as every craft app reports it (`recovered_files`): `{path, reason, original,
/// at}`. `reason` is one of `checkpoint`, `signal`, `disconnect`, `panic`, `memory`, `idle`,
/// `evict`, `close`, `found` (a file an earlier process left).
pub fn entry(path: &Path, reason: &str, original: Option<&Path>) -> Value {
    json!({
        "path": path.to_string_lossy(),
        "reason": reason,
        "original": original.map(|p| p.to_string_lossy().into_owned()),
        "at": wordcraft_engine::cmd::now_iso(),
    })
}

/// WordCraft's recovered files (.docx, .docm) an earlier process left in `dir`, newest first, as
/// entries with reason `found`.
pub fn scan(dir: &Path) -> Vec<Value> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut found: Vec<(std::time::SystemTime, Value)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.contains(".recovered-") || name.starts_with("OLD_") || name.starts_with('.') {
                return None;
            }
            // WHIQ (item 68): only the files WordCraft writes (.docx, .docm); another engine's in the same folder (a workbook, a
            // schedule) is not this server's unsaved work, and it cannot open them
            let lower = name.to_ascii_lowercase();
            if !(lower.ends_with(".docx") || lower.ends_with(".docm")) {
                return None;
            }
            let meta = e.metadata().ok().filter(std::fs::Metadata::is_file)?;
            let mut v = entry(&e.path(), "found", None);
            v["at"] = Value::Null;
            Some((meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH), v))
        })
        .collect();
    found.sort_by_key(|x| std::cmp::Reverse(x.0));
    // (item 26: every recovered file is reported, newest first; past the newest 50 they were left out without a word)
    found.into_iter().map(|(_, v)| v).collect()
}

/// Where recovered documents go: the write root, else the document's folder, else the working
/// directory.
pub fn recovery_dir(write_root: Option<&Path>, snap: Option<&Snapshot>) -> PathBuf {
    if let Some(r) = write_root {
        return r.to_path_buf();
    }
    if let Some(dir) = snap.and_then(|s| s.path.as_ref()).and_then(|p| p.parent()).filter(|d| !d.as_os_str().is_empty()) {
        return dir.to_path_buf();
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// The recovered file of each document (by its id) that later saves of it reuse: the checkpoint
/// file, or the file an auto-save wrote.
static RECOVERY_FILE: Mutex<Vec<(u64, PathBuf)>> = Mutex::new(Vec::new());
/// The newest state of each document saved to a recovered file: (document id, revision).
static SAVED: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());
/// One recovery save at a time (a checkpoint in the background, an auto-save on the way out).
static SAVE_LOCK: Mutex<()> = Mutex::new(());

/// Save `snap` to its recovered file in `dir` and record it in the marker: the file this document
/// was checkpointed or auto-saved to already, else a new `<stem>.recovered-<stamp>.docx` (never
/// over another file). Returns the recovered file's path.
pub fn autosave(snap: &Snapshot, dir: &Path, reason: &str) -> Result<PathBuf, String> {
    save_recovery(snap, dir, reason, false)?.ok_or_else(|| "nothing to save".to_string())
}

/// A checkpoint of `snap` ([`autosave`] in the background, marked `checkpoint`). `None` when a
/// newer state of the document is saved already.
pub fn checkpoint(snap: &Snapshot, dir: &Path) -> Result<Option<PathBuf>, String> {
    save_recovery(snap, dir, "checkpoint", true)
}

fn save_recovery(snap: &Snapshot, dir: &Path, reason: &str, checkpoint: bool) -> Result<Option<PathBuf>, String> {
    let _one = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (doc_id, rev) = snap.rev;
    let saved = SAVED.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(d, _)| *d == doc_id).map(|x| x.1);
    if checkpoint && saved.is_some_and(|r| r >= rev) {
        return Ok(None);
    }
    let reuse = recovery_file(doc_id);
    let path = match reuse {
        Some(p) => p,
        None => {
            let ext = match snap.path.as_ref().and_then(|p| p.extension()).map(|e| e.to_string_lossy().to_ascii_lowercase()).as_deref() {
                Some("docm" | "dotm") => "docm",
                _ => "docx",
            };
            let base = format!("{}.recovered-{}", snap.stem(), stamp());
            let mut path = dir.join(format!("{base}.{ext}"));
            let mut n = 2;
            // (item 26: no count — after 999 clashes the last name was replaced)
            while path.exists() {
                path = dir.join(format!("{base}-{n}.{ext}"));
                n += 1;
            }
            path
        }
    };
    // A recovery copy never keeps anything as OLD_ (it replaces only its own earlier state).
    let (saved, _) = wordcraft_engine::file_access::with_overwrite(wordcraft_engine::file_access::Overwrite::Replace, || {
        wordcraft_engine::io::save_path(&path, &snap.doc)
    });
    saved?;
    let entry = json!({
        "path": path.to_string_lossy(),
        "reason": reason,
        "source": snap.path.as_ref().map(|p| p.to_string_lossy().into_owned()),
        "at": wordcraft_engine::cmd::now_iso(),
        "checkpoint": checkpoint,
    });
    marker_put(dir, &path, Some(entry));
    put(&SAVED, doc_id, rev);
    put(&RECOVERY_FILE, doc_id, path.clone());
    if !checkpoint {
        eprintln!("wordcraft-cli: work auto-saved ({reason}) at {}", path.display());
    }
    Ok(Some(path))
}

/// Set document `doc_id`'s value in one of the per-document lists.
fn put<T>(list: &Mutex<Vec<(u64, T)>>, doc_id: u64, v: T) {
    let mut l = list.lock().unwrap_or_else(|e| e.into_inner());
    l.retain(|(d, _)| *d != doc_id);
    l.push((doc_id, v));
}

/// Replace the marker's entry for `path` with `entry` (or remove it); the marker goes when empty.
fn marker_put(dir: &Path, path: &Path, entry: Option<Value>) {
    let p = path.to_string_lossy();
    let mut list: Vec<Value> = read_marker(dir).into_iter().filter(|e| e["path"].as_str() != Some(&p)).collect();
    list.extend(entry);
    let marker = dir.join(MARKER);
    if list.is_empty() {
        let _ = std::fs::remove_file(&marker);
    } else {
        let _ = std::fs::write(&marker, serde_json::to_vec_pretty(&Value::Array(list)).unwrap_or_default());
    }
}

/// The document `doc_id` is saved: its checkpoint file (written in the background, never reported
/// to the agent) and its marker entry go. A file an auto-save wrote (and reported) stays.
pub fn discard_checkpoint(doc_id: u64, dir: &Path) {
    let _one = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut files = RECOVERY_FILE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(path) = files.iter().find(|(d, _)| *d == doc_id).map(|(_, p)| p.clone()) else { return };
    let p = path.to_string_lossy().into_owned();
    let entry = read_marker(dir).into_iter().find(|e| e["path"].as_str() == Some(&p));
    if entry.as_ref().is_some_and(|e| e["checkpoint"] == json!(true)) {
        let _ = std::fs::remove_file(&path);
        marker_put(dir, &path, None);
    }
    files.retain(|(d, _)| *d != doc_id);
}

/// The current checkpoint or recovered file of document `doc_id`, if any.
pub fn recovery_file(doc_id: u64) -> Option<PathBuf> {
    RECOVERY_FILE.lock().ok()?.iter().find(|(d, _)| *d == doc_id).map(|(_, p)| p.clone())
}

/// The recovered documents the marker in `dir` lists (empty without one).
pub fn read_marker(dir: &Path) -> Vec<Value> {
    std::fs::read(dir.join(MARKER))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}

/// Forget the marker (its documents were reported); the recovered documents stay.
pub fn clear_marker(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(MARKER));
}

/// Resident memory of this process in bytes, as the operating system counts it: the working set
/// on Windows (`GetProcessMemoryInfo`), the resident size on macOS (`task_info`), `VmRSS` on Linux.
/// `None` only where the platform doesn't say (the web build).
pub fn rss_bytes() -> Option<u64> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        memory_stats::memory_stats().map(|m| m.physical_mem as u64).filter(|b| *b > 0).or_else(proc_rss)
    }
    #[cfg(target_arch = "wasm32")]
    {
        proc_rss()
    }
}

/// Linux's own count, should the call above fail.
fn proc_rss() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let s = std::fs::read_to_string("/proc/self/status").ok()?;
        let kb: u64 = s.lines().find_map(|l| l.strip_prefix("VmRSS:"))?.trim().trim_end_matches("kB").trim().parse().ok()?;
        Some(kb * 1024)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// The committed (virtual) size of this process as the operating system counts it: the pagefile
/// usage on Windows, the virtual size on macOS and Linux.
pub fn committed_bytes() -> Option<u64> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        memory_stats::memory_stats().map(|m| m.virtual_mem as u64).filter(|b| *b > 0)
    }
    #[cfg(target_arch = "wasm32")]
    {
        None
    }
}

/// Where [`rss_bytes`] comes from on this platform (for `server_status`): the same words in
/// every craft app.
pub fn rss_source() -> &'static str {
    if cfg!(target_os = "windows") {
        "GetProcessMemoryInfo: WorkingSetSize (rss), PagefileUsage (committed)"
    } else if cfg!(target_os = "macos") {
        "task_info(MACH_TASK_BASIC_INFO): resident_size (rss), virtual_size (committed)"
    } else if cfg!(target_os = "linux") {
        "/proc/self: resident set size (rss), virtual size (committed)"
    } else {
        "memory-stats"
    }
}

/// A portable estimate of the memory the open document holds: its media, kept parts and text.
pub fn doc_bytes(doc: &Document) -> u64 {
    // Pictures kept on disk (spill files) are not memory.
    let media: u64 = doc.media.memory_bytes();
    let kept: u64 = doc.passthrough.values().map(|b| b.len() as u64).sum();
    let text: u64 = doc.body.iter().filter_map(|b| b.as_para()).map(|p| p.text.len() as u64 * 8).sum();
    media + kept + text
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_wordcrafts_own_recovered_files_are_found() {
        // WHIQ (item 68): another engine's recovered file in the same folder (the P6 clone's schedule, GridCraft's workbook)
        // is not this server's unsaved work
        let dir = std::env::temp_dir().join(format!("wordcraft-recover-scan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in [
            "report.recovered-20261212-101010.docx",
            "macro.recovered-20261212-101011.DOCM",
            "zone2.recovered-20261212-101012.xer",
            "rates.recovered-20261212-101013.xlsx",
            "OLD_a.recovered-20261212-101014.docx",
        ] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        let mut found: Vec<String> =
            super::scan(&dir).iter().filter_map(|v| v["path"].as_str().map(|p| p.rsplit(['/', '\\']).next().unwrap_or("").to_string())).collect();
        found.sort();
        assert_eq!(found, ["macro.recovered-20261212-101011.DOCM", "report.recovered-20261212-101010.docx"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resident_memory_comes_from_the_operating_system() {
        // This process holds a few megabytes at least; the count isn't an estimate of documents.
        let rss = super::rss_bytes();
        if cfg!(any(target_os = "linux", target_os = "windows", target_os = "macos")) {
            assert!(rss.is_some_and(|b| b > 1024 * 1024), "{rss:?}");
        }
        let grow: Vec<u8> = vec![1; 64 * 1024 * 1024];
        let after = super::rss_bytes();
        assert!(after >= rss, "{rss:?} {after:?}");
        assert_eq!(grow.iter().map(|b| *b as u64).sum::<u64>(), 64 * 1024 * 1024);
    }
}
