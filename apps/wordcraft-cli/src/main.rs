//! `wordcraft-cli`: WordCraft from the command line.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod automation_args;

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{Value, json};
use wordcraft_engine::Session;

const USAGE: &str = "\
wordcraft-cli — WordCraft from the command line

USAGE:
  wordcraft-cli convert <in> <out> [--markup] [--format wordml2003|flatopc] [--pages 2-4]
                                              convert between formats (docx, doc [read], pdf, odt, rtf, html, md, tex, txt, json, png,
                                              xml); an .xml file is a Word XML Document (Flat OPC), or with
                                              --format wordml2003 a Word 2003 XML Document;
                                              --markup (Print Markup): comments beside each page and
                                              tracked changes in pdf/png, a comment list in html/md/txt
  wordcraft-cli info <file>                   pages, words, paragraphs, properties (JSON)
  wordcraft-cli text <file>                   plain text
  wordcraft-cli inspect <file>                document structure (JSON)
  wordcraft-cli render <file> <out.png> [--page N] [--scale S] [--dpi D] [--pages 2-4 (out-2.png…)] [--markup]
  wordcraft-cli preview <file> <out.html> [--part N] [--part-size N] [--pages 2-4] [--section N] [--no-markup] [--no-pictures]
                                              the preview page: one self-contained HTML page drawn from
                                              the document (a part of a long one; prints the summary)
  wordcraft-cli markdown <file> [<out.md>] [--part N] [--part-size N] [--pages 2-4] [--section N] [--no-markup]
                                              the document as Markdown for reading (stdout, or the
                                              file: the whole document unless a part or window is given)
  wordcraft-cli run [--file F | --template T] --cmd 'id={json}' [--cmd …] [--save OUT] [--print]
                    [--author NAME]           run commands headlessly, then save (--author names
                                              who tracked changes and comments are by)
  wordcraft-cli commands [--json]             list every command
  wordcraft-cli parity [--markdown]           feature-catalog parity
  wordcraft-cli mcp [--connect HOST:PORT | --author NAME] [--automation-read-root DIR] [--automation-write-root DIR]
                    [--job-after-ms N] [--busy-after-ms N] [--open-job-mb N]
                    [--max-memory-mb N] [--idle-evict-secs N] [--checkpoint-edits N] [--checkpoint-secs N]
                    [--automation-no-old-copies]
                                              MCP server on stdio (headless, or bridged to the app).
                                              --automation-read-root / --automation-write-root confine
                                              the files the agent's commands read (open, insert text
                                              or picture, mail-merge data, templates…) and write (save,
                                              export, merge output…) to DIR, links followed; a root left
                                              out grants none of its access. They apply to the headless
                                              server and are an error with --connect. Relative
                                              paths are inside the write root. A call running past
                                              --job-after-ms (default 15000), and opening a file of
                                              --open-job-mb (default 20) or more, become a job
                                              (job_status); a call arriving while another runs waits
                                              --busy-after-ms (default 300) then answers busy;
                                              an answer over 131,072 characters is cut by structure
                                              and saved whole in the write root (a reading tool's
                                              pages instead, continue_from); past --max-memory-mb, or
                                              after --idle-evict-secs without calls, the document is
                                              auto-saved and closed (evicted).
                                              SIGTERM / SIGINT auto-save unsaved work to
                                              <name>.recovered-<stamp>.docx in the write root;
                                              unsaved work is checkpointed there every
                                              --checkpoint-edits edits (default 20) or
                                              --checkpoint-secs (default 60; 0 turns either off),
                                              so a hard kill (SIGKILL, TerminateProcess) loses little.
                                              A save over an existing file keeps it as OLD_<name>
                                              unless the call passes overwrite: true;
                                              --automation-no-old-copies turns OLD_ copies off
                                              (saves replace files: the supervisor keeps backups).
  wordcraft-cli zotero <command> <file> [--cmd 'id={json}' …] [--save OUT] [--trace] [--port P]
                                              run a Zotero command on a document (Zotero must be
                                              running): addEditCitation, addEditBibliography,
                                              addNote, refresh, removeCodes, setDocPrefs
                                              (--cmd runs first, e.g. --cmd caret.docEnd)
  wordcraft-cli roundtrip-check <file.docx> [--save OUT]
                                              open and save a Word file in memory and report (JSON)
                                              whether anything was dropped: parts, relationships,
                                              elements of its stories, paragraph text (exit 1 when so)
  wordcraft-cli [<command>] -h | --help       this help
  wordcraft-cli --version

Paper: documents created here, and HTML, Markdown and text files (which give no page size), use
the system region's paper (A4, or Letter in the US and other Letter regions), read from
LC_ALL / LC_PAPER / LANG or the platform. Set WORDCRAFT_REGION=en-US (or another tag) for the
same output on every machine.
";

/// The subcommands, in `USAGE` order; `--help` or `-h` after any of them prints `USAGE` (#968).
const SUBCOMMANDS: &[&str] =
    &["convert", "info", "text", "inspect", "render", "preview", "markdown", "run", "commands", "parity", "mcp", "zotero", "roundtrip-check"];

fn wants_help(cmd: &str, rest: &[String]) -> bool {
    SUBCOMMANDS.contains(&cmd) && rest.iter().any(|a| a == "--help" || a == "-h")
}

fn open(path: &Path) -> Result<Session, String> {
    // A file that gives no page size (HTML, Markdown, plain text) opens on the system region's
    // paper, as in the app: A4 in Italy, Letter in the US (#1381).
    let region = system_region();
    let (doc, _) = wordcraft_engine::io::open_path_in(path, None, &region)?;
    let mut s = session(doc);
    s.path = Some(path.into());
    Ok(s)
}

/// The commands that open a file, and which of their arguments not starting with `--` it is (as
/// `pos` counts). `run` opens the value of `--file`.
const OPENS_FILE: &[(&str, usize)] = &[
    ("convert", 0),
    ("info", 0),
    ("text", 0),
    ("inspect", 0),
    ("render", 0),
    ("preview", 0),
    ("markdown", 0),
    ("zotero", 1),
    ("roundtrip-check", 0),
];

/// The arguments as text. Only the file the command opens may have a name that isn't valid Unicode,
/// such as a Latin-1 one (#1440): it comes back as the path to open, and lossy among the arguments.
/// Any other such argument is an error naming it.
fn text_args<S: AsRef<OsStr>>(raw: &[S]) -> Result<(Vec<String>, Option<PathBuf>), String> {
    let args: Vec<String> = raw.iter().map(|a| a.as_ref().to_string_lossy().into_owned()).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("");
    let file_at = match OPENS_FILE.iter().find(|(c, _)| *c == cmd) {
        Some((_, n)) => args.iter().enumerate().skip(1).filter(|(_, a)| !a.starts_with("--")).nth(*n).map(|(i, _)| i),
        None if cmd == "run" => args.iter().position(|a| a == "--file").map(|i| i + 1),
        None => None,
    };
    let mut file = None;
    for (i, a) in raw.iter().map(AsRef::as_ref).enumerate() {
        if a.to_str().is_none() {
            if Some(i) != file_at {
                return Err(format!("argument {} is not valid Unicode: {}", i + 1, a.to_string_lossy()));
            }
            file = Some(PathBuf::from(a));
        }
    }
    Ok((args, file))
}

/// A headless session in the system region: every way the CLI starts one gives `file.new` the
/// same paper (#1381).
fn session(doc: wordcraft_doc::Document) -> Session {
    let mut s = Session::new(doc);
    s.system_region = system_region();
    s
}

/// The system region, read as the app reads it (locale variables, else the platform's locale).
fn system_region() -> wordcraft_engine::Region {
    wordcraft_engine::Region::from_locale_vars(|name| std::env::var(name).ok(), sys_locale::get_locale)
}

/// The body text for `text`: the plain-text export, so list items keep their bullet or number label.
fn listed_text(doc: &wordcraft_doc::Document) -> Result<String, String> {
    let bytes = wordcraft_engine::io::save_bytes("out.txt", doc)?;
    Ok(String::from_utf8_lossy(&bytes).replace("\r\n", "\n"))
}

/// `--author NAME`: the author recorded on tracked changes and comments (`file.setAuthor`).
fn set_author(s: &mut Session, name: &str) -> Result<(), String> {
    s.run("file.setAuthor", &json!({"name": name})).map(|_| ()).map_err(|e| format!("--author: {e}"))
}

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

enum OptionArg<'a> {
    Absent,
    Duplicate,
    MissingValue,
    Value(&'a str),
}

fn find_option_arg<'a>(args: &'a [String], name: &str) -> OptionArg<'a> {
    let mut matches = args.iter().enumerate().filter(|(_, a)| *a == name);
    let Some((i, _)) = matches.next() else {
        return OptionArg::Absent;
    };
    if matches.next().is_some() {
        return OptionArg::Duplicate;
    }
    match args.get(i + 1) {
        None => OptionArg::MissingValue,
        Some(val) if val.starts_with("--") => OptionArg::MissingValue,
        Some(val) => OptionArg::Value(val.as_str()),
    }
}

fn parse_page_arg(command: &str, args: &[String]) -> Result<Option<u64>, String> {
    match find_option_arg(args, "--page") {
        OptionArg::Absent => Ok(None),
        OptionArg::Duplicate => Err(format!("{command}: duplicate --page option")),
        OptionArg::MissingValue => Err(format!("{command}: --page requires a value")),
        OptionArg::Value(val) => {
            let n = val.parse::<u64>().map_err(|_| format!("{command}: invalid --page `{val}`: not a valid integer"))?;
            if n == 0 {
                return Err(format!("{command}: invalid --page `0`: page numbers start at 1"));
            }
            Ok(Some(n))
        }
    }
}

fn parse_scale_arg(command: &str, args: &[String]) -> Result<Option<f64>, String> {
    match find_option_arg(args, "--scale") {
        OptionArg::Absent => Ok(None),
        OptionArg::Duplicate => Err(format!("{command}: duplicate --scale option")),
        OptionArg::MissingValue => Err(format!("{command}: --scale requires a value")),
        OptionArg::Value(val) => {
            let scale = val.parse::<f64>().map_err(|_| format!("{command}: invalid --scale `{val}`: not a number"))?;
            if !scale.is_finite() || scale <= 0.0 {
                return Err(format!("{command}: invalid --scale `{val}`: scale must be a positive number"));
            }
            Ok(Some(scale))
        }
    }
}

#[derive(Clone, Copy)]
struct OptionSpec {
    name: &'static str,
    takes_value: bool,
}

fn validate_options(command: &str, args: &[String], specs: &[OptionSpec]) -> Result<(), String> {
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        if let Some(name) = arg.strip_prefix("--") {
            let Some(spec) = specs.iter().find(|spec| spec.name == arg) else {
                return Err(format!("{command}: unknown option --{name}"));
            };
            if spec.takes_value && args.get(i + 1).is_some_and(|value| !value.starts_with("--")) {
                i += 2;
            } else {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    Ok(())
}

/// Take `--automation-read-root` / `--automation-write-root` (each `--flag DIR` or `--flag=DIR`,
/// once) out of `args`, and open the roots, which must be existing folders. Returns the arguments
/// that are left. A malformed root flag is an error, never a root silently left out.
fn automation_roots(
    command: &str,
    args: &[String],
) -> Result<(Option<std::sync::Arc<wordcraft_engine::file_access::AutomationRoots>>, Vec<String>), String> {
    let mut found = automation_args::AutomationArgs::new(None, None);
    let mut left = Vec::new();
    let mut it = args.iter().cloned();
    while let Some(arg) = it.next() {
        if !found.consume(&arg, &mut it).map_err(|e| format!("{command}: {e}"))? {
            left.push(arg);
        }
    }
    let roots = wordcraft_engine::file_access::AutomationRoots::new(found.read_root.as_deref(), found.write_root.as_deref())
        .map_err(|e| format!("{command}: {e}"))?;
    Ok((roots, left))
}

const NO_OPTIONS: &[OptionSpec] = &[];
const CONVERT_OPTIONS: &[OptionSpec] = &[
    OptionSpec { name: "--markup", takes_value: false },
    OptionSpec { name: "--format", takes_value: true },
    OptionSpec { name: "--pages", takes_value: true },
];
const RENDER_OPTIONS: &[OptionSpec] = &[
    OptionSpec { name: "--page", takes_value: true },
    OptionSpec { name: "--scale", takes_value: true },
    // WHIQ: a page range, a resolution, Print Markup.
    OptionSpec { name: "--pages", takes_value: true },
    OptionSpec { name: "--dpi", takes_value: true },
    OptionSpec { name: "--markup", takes_value: false },
];
// WHIQ: the preview page and the Markdown, by part or window.
const PREVIEW_OPTIONS: &[OptionSpec] = &[
    OptionSpec { name: "--part", takes_value: true },
    OptionSpec { name: "--part-size", takes_value: true },
    OptionSpec { name: "--pages", takes_value: true },
    OptionSpec { name: "--section", takes_value: true },
    OptionSpec { name: "--no-markup", takes_value: false },
    OptionSpec { name: "--no-pictures", takes_value: false },
];
const RUN_OPTIONS: &[OptionSpec] = &[
    OptionSpec { name: "--file", takes_value: true },
    OptionSpec { name: "--template", takes_value: true },
    OptionSpec { name: "--cmd", takes_value: true },
    OptionSpec { name: "--save", takes_value: true },
    OptionSpec { name: "--page", takes_value: true },
    OptionSpec { name: "--scale", takes_value: true },
    OptionSpec { name: "--print", takes_value: false },
    OptionSpec { name: "--author", takes_value: true },
];
const COMMANDS_OPTIONS: &[OptionSpec] = &[OptionSpec { name: "--json", takes_value: false }];
const ROUNDTRIP_OPTIONS: &[OptionSpec] = &[OptionSpec { name: "--save", takes_value: true }];
const PARITY_OPTIONS: &[OptionSpec] = &[OptionSpec { name: "--markdown", takes_value: false }];
const MCP_OPTIONS: &[OptionSpec] = &[
    OptionSpec { name: "--connect", takes_value: true },
    OptionSpec { name: "--author", takes_value: true },
    // WHIQ: the "no dead stops" contract's limits.
    OptionSpec { name: "--job-after-ms", takes_value: true },
    OptionSpec { name: "--busy-after-ms", takes_value: true },
    OptionSpec { name: "--open-job-mb", takes_value: true },
    OptionSpec { name: "--idle-evict-secs", takes_value: true },
    OptionSpec { name: "--max-memory-mb", takes_value: true },
    OptionSpec { name: "--checkpoint-edits", takes_value: true },
    OptionSpec { name: "--checkpoint-secs", takes_value: true },
    // WHIQ: the supervisor keeps the backups; saves replace files without OLD_ copies.
    OptionSpec { name: "--automation-no-old-copies", takes_value: false },
];
const ZOTERO_OPTIONS: &[OptionSpec] = &[
    OptionSpec { name: "--cmd", takes_value: true },
    OptionSpec { name: "--save", takes_value: true },
    OptionSpec { name: "--trace", takes_value: false },
    OptionSpec { name: "--port", takes_value: true },
];

/// Why a CLI run stopped early.
#[derive(Debug, PartialEq)]
enum Failure {
    /// A real error, reported on stderr with a failing exit status.
    Error(String),
    /// Whoever read stdout closed it (`wordcraft-cli commands --json | head`): there is nobody left
    /// to write to, so stop quietly and exit 0 like other command-line tools.
    StdoutClosed,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Error(e) => f.write_str(e),
            Failure::StdoutClosed => f.write_str("stdout closed"),
        }
    }
}

impl From<String> for Failure {
    fn from(e: String) -> Self {
        Failure::Error(e)
    }
}

impl From<&str> for Failure {
    fn from(e: &str) -> Self {
        Failure::Error(e.into())
    }
}

impl From<std::io::Error> for Failure {
    fn from(e: std::io::Error) -> Self {
        if e.kind() == std::io::ErrorKind::BrokenPipe { Failure::StdoutClosed } else { Failure::Error(e.to_string()) }
    }
}

/// Write to stdout through one locked handle and flush. Unlike `println!`, a closed stdout comes
/// back as an error (`Failure::StdoutClosed`) instead of a panic.
fn write_stdout(write: impl FnOnce(&mut std::io::StdoutLock<'static>) -> std::io::Result<()>) -> Result<(), Failure> {
    let mut out = std::io::stdout().lock();
    write(&mut out)?;
    out.flush()?;
    Ok(())
}

fn run<S: AsRef<OsStr>>(args: &[S]) -> Result<(), Failure> {
    let (args, file) = text_args(args)?;
    // Opens the file by its real name, which its text in `args` may have lost.
    let open = |text: &str| open(file.as_deref().unwrap_or(Path::new(text)));
    let cmd = args.first().map(String::as_str).unwrap_or("");
    let rest: Vec<String> = args.iter().skip(1).cloned().collect();
    // Before options are checked or files and folders opened.
    if wants_help(cmd, &rest) {
        return write_stdout(|o| write!(o, "{USAGE}"));
    }
    let pos = |i: usize| rest.iter().filter(|a| !a.starts_with("--")).nth(i).cloned().ok_or_else(|| format!("missing argument\n\n{USAGE}"));
    match cmd {
        "convert" => {
            validate_options("convert", &rest, CONVERT_OPTIONS)?;
            // `--format wordml2003` (or `flatopc`) picks the kind of `.xml` file; its value isn't a path.
            let format = arg_value(&rest, "--format");
            let paths: Vec<&String> = rest
                .iter()
                .enumerate()
                .filter(|(n, a)| !a.starts_with("--") && !(*n > 0 && rest.get(n - 1).is_some_and(|p| p == "--format" || p == "--pages")))
                .map(|(_, a)| a)
                .collect();
            let missing = || format!("missing argument\n\n{USAGE}");
            let (i, o) = (paths.first().ok_or_else(missing)?.to_string(), paths.get(1).ok_or_else(missing)?.to_string());
            let markup = rest.iter().any(|a| a == "--markup");
            let mut s = open(&i)?;
            let pages = arg_value(&rest, "--pages");
            let r = if o.to_ascii_lowercase().ends_with(".png") {
                s.run("file.exportPng", &json!({"path": o, "page": 1, "markup": markup}))
            } else if let Some(spec) = pages.filter(|_| o.to_ascii_lowercase().ends_with(".pdf")) {
                // WHIQ: some pages of the PDF.
                s.run("file.printPdf", &json!({"path": o, "pages": spec, "markup": markup}))
            } else {
                let mut params = json!({"path": o, "markup": markup});
                if let Some(f) = format {
                    params["format"] = json!(f);
                }
                s.run("file.save", &params)
            };
            r.map_err(|e| e.to_string())?;
            eprintln!("wrote {o}");
            Ok(())
        }
        "info" => {
            validate_options("info", &rest, NO_OPTIONS)?;
            let mut s = open(&pos(0)?)?;
            let info = serde_json::to_string_pretty(&s.run("file.info", &json!({})).map_err(|e| e.to_string())?).unwrap_or_default();
            write_stdout(|o| writeln!(o, "{info}"))
        }
        "text" => {
            validate_options("text", &rest, NO_OPTIONS)?;
            let s = open(&pos(0)?)?;
            let text = listed_text(&s.doc)?;
            write_stdout(|o| writeln!(o, "{text}"))
        }
        "inspect" => {
            validate_options("inspect", &rest, NO_OPTIONS)?;
            let mut s = open(&pos(0)?)?;
            let tree = serde_json::to_string_pretty(&s.run("document.inspect", &json!({})).map_err(|e| e.to_string())?).unwrap_or_default();
            write_stdout(|o| writeln!(o, "{tree}"))
        }
        "render" => {
            validate_options("render", &rest, RENDER_OPTIONS)?;
            let (i, o) = (pos(0)?, pos(1)?);
            let page = parse_page_arg("render", &rest)?.unwrap_or(1);
            let mut scale = parse_scale_arg("render", &rest)?.unwrap_or(2.0);
            if let Some(d) = arg_value(&rest, "--dpi") {
                let dpi: f64 = d
                    .trim()
                    .parse()
                    .ok()
                    .filter(|x: &f64| x.is_finite() && (7.0..=576.0).contains(x))
                    .ok_or_else(|| format!("render: invalid --dpi `{d}`: 7–576"))?;
                scale = dpi / 72.0;
            }
            let markup = rest.iter().any(|a| a == "--markup");
            let mut s = open(&i)?;
            // WHIQ: `--pages 2-4` writes out-2.png, out-3.png, out-4.png.
            let Some(spec) = arg_value(&rest, "--pages") else {
                let r = s.run("file.exportPng", &json!({"path": o, "page": page, "scale": scale, "markup": markup})).map_err(|e| e.to_string())?;
                return write_stdout(|w| writeln!(w, "{r}"));
            };
            let total = s.export_layout_with(markup).pages.len();
            let pages = wordcraft_engine::print::parse_page_range(&spec, total)
                .map_err(|e| format!("render: --pages {spec}: {e} (the document has {total} pages)"))?;
            let (stem, ext) = o.rsplit_once('.').map_or((o.as_str(), "png"), |(a, b)| (a, b));
            let mut out = Vec::new();
            for p in pages {
                let path = format!("{stem}-{}.{ext}", p + 1);
                out.push(
                    s.run("file.exportPng", &json!({"path": path, "page": p + 1, "scale": scale, "markup": markup})).map_err(|e| e.to_string())?,
                );
            }
            let list = Value::Array(out);
            write_stdout(|w| writeln!(w, "{list}"))
        }
        // WHIQ: the preview page (`document.preview`) and the Markdown (`document.markdown`).
        "preview" | "markdown" => {
            validate_options(cmd, &rest, PREVIEW_OPTIONS)?;
            let input = pos(0)?;
            let output = rest
                .iter()
                .enumerate()
                .filter(|(n, a)| {
                    !a.starts_with("--")
                        && !(*n > 0 && rest.get(n - 1).is_some_and(|p| matches!(p.as_str(), "--part" | "--part-size" | "--pages" | "--section")))
                })
                .map(|(_, a)| a.clone())
                .nth(1);
            let mut params = json!({"markup": !rest.iter().any(|a| a == "--no-markup"), "pictures": !rest.iter().any(|a| a == "--no-pictures")});
            for (flag, key) in [("--part", "part"), ("--part-size", "partSize"), ("--section", "section")] {
                if let Some(v) = arg_value(&rest, flag) {
                    let n: u64 = v.trim().parse().map_err(|_| format!("{cmd}: {flag} needs a whole number, not `{v}`"))?;
                    params[key] = json!(n);
                }
            }
            if let Some(v) = arg_value(&rest, "--pages") {
                params["pages"] = json!(v);
            }
            let mut s = open(&input)?;
            if cmd == "markdown" {
                if let Some(o) = &output {
                    params["out"] = json!(o);
                }
                let mut r = s.run("document.markdown", &params).map_err(|e| e.to_string())?;
                return match r.get_mut("markdown").map(serde_json::Value::take) {
                    Some(Value::String(md)) => write_stdout(|w| writeln!(w, "{md}")),
                    _ => write_stdout(|w| writeln!(w, "{r}")),
                };
            }
            let out = output.ok_or_else(|| format!("missing argument\n\n{USAGE}"))?;
            let mut r = s.run("document.preview", &params).map_err(|e| e.to_string())?;
            let html = match r.get_mut("html").map(serde_json::Value::take) {
                Some(Value::String(h)) => h,
                _ => String::new(),
            };
            wordcraft_engine::io::write_file(&out, html.as_bytes())?;
            if let Some(m) = r.as_object_mut() {
                m.remove("html");
                m.insert("path".into(), json!(out));
            }
            write_stdout(|w| writeln!(w, "{r}"))
        }
        "run" => {
            validate_options("run", &rest, RUN_OPTIONS)?;
            let page = parse_page_arg("run", &rest)?;
            let scale = parse_scale_arg("run", &rest)?;
            let mut s = match (arg_value(&rest, "--file"), arg_value(&rest, "--template")) {
                (Some(f), _) => open(&f)?,
                (None, Some(t)) => {
                    let mut s = session(wordcraft_doc::Document::new());
                    s.run("file.new", &json!({"template": t})).map_err(|e| e.to_string())?;
                    s
                }
                _ => session(wordcraft_doc::Document::new()),
            };
            if let Some(name) = arg_value(&rest, "--author") {
                set_author(&mut s, &name)?;
            }
            let mut i = 0;
            while i < rest.len() {
                if rest.get(i).map(String::as_str) == Some("--cmd") {
                    let spec = rest.get(i + 1).ok_or("--cmd needs a value")?;
                    let (id, params) = match spec.split_once('=') {
                        Some((id, p)) => (id.to_string(), serde_json::from_str::<Value>(p).map_err(|e| format!("{id}: bad JSON params: {e}"))?),
                        None => (spec.clone(), json!({})),
                    };
                    let r = s.run(&id, &params).map_err(|e| format!("{id}: {e}"))?;
                    if rest.iter().any(|a| a == "--print") {
                        write_stdout(|o| writeln!(o, "{id}: {r}"))?;
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if let Some(out) = arg_value(&rest, "--save") {
                let r = if out.to_ascii_lowercase().ends_with(".png") {
                    let mut v = json!({"path": out});
                    if let Some(n) = page {
                        v["page"] = json!(n);
                    }
                    if let Some(k) = scale {
                        v["scale"] = json!(k);
                    }
                    s.run("file.exportPng", &v)
                } else {
                    s.run("file.save", &json!({"path": out}))
                };
                r.map_err(|e| e.to_string())?;
                eprintln!("wrote {out}");
            }
            Ok(())
        }
        "commands" => {
            validate_options("commands", &rest, COMMANDS_OPTIONS)?;
            let s = session(wordcraft_doc::Document::new());
            if rest.iter().any(|a| a == "--json") {
                let list = serde_json::to_string_pretty(&s.registry.describe()).unwrap_or_default();
                write_stdout(|o| writeln!(o, "{list}"))
            } else {
                write_stdout(|o| {
                    for c in s.registry.all() {
                        writeln!(o, "{:<32} {:<36} {:<24} {}", c.id, c.label, c.shortcut, c.location)?;
                    }
                    Ok(())
                })
            }
        }
        "parity" => {
            validate_options("parity", &rest, PARITY_OPTIONS)?;
            let s = session(wordcraft_doc::Document::new());
            let p = wordcraft_engine::catalog::parity(&s.registry);
            if rest.iter().any(|a| a == "--markdown") {
                write_stdout(|o| write!(o, "{}", parity_markdown(&p)))
            } else {
                write_stdout(|o| writeln!(o, "{}", serde_json::to_string_pretty(&p).unwrap_or_default()))
            }
        }
        "mcp" => {
            let (roots, rest) = automation_roots("mcp", &rest)?;
            validate_options("mcp", &rest, MCP_OPTIONS)?;
            let author = arg_value(&rest, "--author");
            let connect = arg_value(&rest, "--connect");
            if roots.is_some() && connect.is_some() {
                return Err(
                    "mcp: --automation-read-root and --automation-write-root confine the headless server; a running app is not confined by them"
                        .into(),
                );
            }
            let backend: Box<dyn wordcraft_mcp::Backend> = match connect {
                // The app's user name is the person's own setting; don't rewrite it from a flag.
                Some(_) if author.is_some() => {
                    return Err("mcp: --author applies to the headless server; with --connect, run file.setAuthor".into());
                }
                Some(addr) => {
                    let remote = wordcraft_mcp::Remote::connect(&addr).map_err(|e| format!("can't reach the WordCraft app at {addr}: {e}"))?;
                    if let Some(w) = remote.key_warning() {
                        eprintln!("wordcraft-cli: {w}");
                    }
                    Box::new(remote)
                }
                None => {
                    let mut headless = wordcraft_mcp::Headless::default();
                    if let Some(roots) = roots {
                        // Every thread of this process, not only the server's: nothing reaches past the roots.
                        wordcraft_engine::file_access::confine_process(roots.clone());
                        let show = |root: Option<&std::path::Path>| root.map_or_else(|| "none".to_string(), |r| r.display().to_string());
                        eprintln!("wordcraft-cli: files confined: read root {}, write root {}", show(roots.read_root()), show(roots.write_root()));
                        headless = headless.with_automation_roots(Some(roots));
                    }
                    if let Some(name) = author {
                        set_author(&mut headless.session, &name)?;
                    }
                    Box::new(headless)
                }
            };
            // WHIQ: the contract's runtime (busy, jobs, auto-save on SIGTERM / eviction / panic).
            let number = |flag: &str| -> Result<Option<u64>, String> {
                arg_value(&rest, flag)
                    .map(|v| v.trim().parse::<u64>().map_err(|_| format!("mcp: {flag} needs a whole number, got `{v}`")))
                    .transpose()
            };
            // WHIQ (item 26): a flag outside what works is refused, naming the range (they were raised, lowered or cut without a word)
            let within = |flag: &str, lo: u64, hi: u64| -> Result<Option<u64>, String> {
                match number(flag)? {
                    Some(n) if n < lo || n > hi => Err(format!("mcp: {flag} is from {lo} to {hi} (got {n})")),
                    n => Ok(n),
                }
            };
            let mut options = wordcraft_mcp::runtime::Options::default();
            // AGREED LIMIT (owner, 2026-11-28): --job-after-ms is 10 ms or more — refused below — why: item 26 rule 5, "Timers, memory,
            // and safety - agreed" (classified in item 76) — arbitrary by agreement (a call is answered before it is made a job).
            if let Some(ms) = within("--job-after-ms", 10, u64::MAX)? {
                options.job_after = std::time::Duration::from_millis(ms);
            }
            // WHIQ (item 76): any wait (600,000 ms was the most, a number of no one's)
            if let Some(ms) = within("--busy-after-ms", 0, u64::MAX)? {
                options.busy_after = std::time::Duration::from_millis(ms);
            }
            if let Some(v) = arg_value(&rest, "--open-job-mb") {
                let mb: f64 = v
                    .trim()
                    .parse()
                    .ok()
                    .filter(|m: &f64| m.is_finite() && *m >= 0.0)
                    .ok_or_else(|| format!("mcp: --open-job-mb needs a number, got `{v}`"))?;
                options.open_job_bytes = (mb * 1024.0 * 1024.0) as u64;
            }
            // (0 turns idle eviction off; any number of seconds else — it was cut to 30 days)
            if let Some(s) = number("--idle-evict-secs")? {
                options.idle_evict = (s > 0).then(|| std::time::Duration::from_secs(s));
            }
            if let Some(n) = within("--checkpoint-edits", 0, u64::from(u32::MAX))? {
                options.checkpoint_edits = n as u32;
            }
            // (0 turns the timed checkpoint off; any number of seconds else — it was cut to a day)
            if let Some(s) = number("--checkpoint-secs")? {
                options.checkpoint_every = (s > 0).then(|| std::time::Duration::from_secs(s));
            }
            let mut limits = wordcraft_mcp::whiq::Limits::default();
            // (0 MB evicted every document after every call: refused — item 26)
            limits.max_memory_bytes = within("--max-memory-mb", 1, u64::MAX / (1024 * 1024))?.map(|mb| mb * 1024 * 1024);
            // WHIQ: the readers' in-memory limits are shares of this budget.
            if let Some(b) = limits.max_memory_bytes {
                wordcraft_engine::doc::memory::set_budget(b);
            }
            // WHIQ: spill files (pictures kept on disk) a killed process left behind go.
            let swept = wordcraft_engine::doc::media::sweep_stale();
            if swept > 0 {
                eprintln!("wordcraft-cli: removed {swept} stale spill file(s) from {}", wordcraft_engine::doc::media::spill_dir().display());
            }
            limits.test_hooks = std::env::var("WORDCRAFT_MCP_TEST_HOOKS").is_ok_and(|v| v == "1");
            limits.keep_old = !rest.iter().any(|a| a == "--automation-no-old-copies");
            let shared = wordcraft_mcp::runtime::SharedState::default();
            if let Ok(mut g) = shared.lock() {
                g.backend = backend.describe();
                g.has_ui = backend.has_ui(); // WHIQ: from the first `tools/list` on (the desktop-only tools: whiq::listed_tools)
            }
            if let (Ok(mut g), Some(r)) = (shared.lock(), wordcraft_engine::file_access::current()) {
                g.read_root = r.read_root().map(std::path::Path::to_path_buf);
                g.write_root = r.write_root().map(std::path::Path::to_path_buf);
            }
            // Work an earlier server auto-saved here, for server_status from the first request on.
            if let Ok(mut g) = shared.lock() {
                let dir = wordcraft_mcp::recover::recovery_dir(g.write_root.as_deref(), None);
                for f in wordcraft_mcp::recover::scan(&dir) {
                    g.add_recovered(f);
                }
            }
            // Relative paths are resolved inside the write root.
            if let Some(w) = shared.lock().ok().and_then(|g| g.write_root.clone()) {
                std::env::set_current_dir(&w).map_err(|e| format!("mcp: cannot enter the write root {}: {e}", w.display()))?;
            }
            let (worker_shared, worker_limits) = (shared.clone(), limits.clone());
            let make = move || wordcraft_mcp::Server::new(backend).with_limits(worker_limits).with_shared(worker_shared);
            let stdin = std::io::BufReader::new(std::io::stdin());
            // A client that closes our stdout has hung up: `serve` returns BrokenPipe and we end cleanly.
            Ok(wordcraft_mcp::runtime::serve(make, shared, options, limits, stdin, std::io::stdout())?)
        }
        "zotero" => {
            validate_options("zotero", &rest, ZOTERO_OPTIONS)?;
            let name = pos(0)?;
            let command = wordcraft_zotero::Command::from_name(&name).ok_or_else(|| format!("unknown Zotero command `{name}`\n\n{USAGE}"))?;
            let file = pos(1)?;
            let mut s = open(&file)?;
            for spec in rest.iter().zip(rest.iter().skip(1)).filter(|(a, _)| *a == "--cmd").map(|(_, v)| v) {
                let (id, params) = match spec.split_once('=') {
                    Some((id, p)) => (id.to_string(), serde_json::from_str::<Value>(p).map_err(|e| format!("{id}: bad JSON params: {e}"))?),
                    None => (spec.clone(), json!({})),
                };
                s.run(&id, &params).map_err(|e| format!("{id}: {e}"))?;
            }
            let mut opts = wordcraft_zotero::client::Options::default();
            if let Some(p) = arg_value(&rest, "--port") {
                opts.addr.set_port(p.parse().map_err(|_| format!("bad port `{p}`"))?);
            }
            let trace = rest.iter().any(|a| a == "--trace");
            let mut bridge = wordcraft_zotero::Bridge::new();
            let mut host = wordcraft_zotero::Headless::default();
            let out = wordcraft_zotero::client::run_command(&opts, command, &mut |call| {
                let r = bridge.handle(&mut s, &mut host, call);
                if trace {
                    eprintln!("← {} {}", call.method, clip(&Value::Array(call.args.clone()).to_string()));
                    eprintln!("→ {}", clip(&String::from_utf8_lossy(&wordcraft_zotero::wire::encode_reply(&r))));
                }
                r
            })
            .map_err(|e| e.to_string())?;
            for a in &host.alerts {
                eprintln!("Zotero: {a}");
            }
            eprintln!("{} calls, {}", out.calls, if out.completed { "completed" } else { "ended without completing (cancelled?)" });
            if let Some(o) = arg_value(&rest, "--save") {
                s.run("file.save", &json!({"path": o})).map_err(|e| e.to_string())?;
                eprintln!("wrote {o}");
            }
            Ok(())
        }
        // WHIQ: the round-trip diff tool on any file.
        "roundtrip-check" => {
            validate_options("roundtrip-check", &rest, ROUNDTRIP_OPTIONS)?;
            let input = pos(0)?;
            let bytes = std::fs::read(file.as_deref().unwrap_or(Path::new(&input))).map_err(|e| format!("{input}: {e}"))?;
            let (report, saved) = wordcraft_docx::roundtrip::check(&bytes, &input).map_err(|e| format!("{input}: {e}"))?;
            if let Some(out) = arg_value(&rest, "--save") {
                std::fs::write(&out, &saved).map_err(|e| format!("{out}: {e}"))?;
            }
            let json = report.to_json();
            write_stdout(|o| writeln!(o, "{json}"))?;
            if report.lossless() { Ok(()) } else { Err(Failure::Error(format!("{input}: the round trip dropped something (see \"problems\")"))) }
        }
        "--version" | "-V" => write_stdout(|o| writeln!(o, "wordcraft-cli {}", env!("CARGO_PKG_VERSION"))),
        "" | "help" | "--help" | "-h" => write_stdout(|o| write!(o, "{USAGE}")),
        other => Err(format!("unknown command `{other}`\n\n{USAGE}").into()),
    }
}

/// At most 400 characters of `s`, for traces.
fn clip(s: &str) -> String {
    match s.char_indices().nth(400) {
        Some((i, _)) => format!("{}…", s.get(..i).unwrap_or(s)),
        None => s.to_string(),
    }
}

fn parity_markdown(p: &Value) -> String {
    let mut s = String::from(
        "# WordCraft feature parity\n\nGenerated by `cargo xtask parity` (`wordcraft-cli parity --markdown`): the word-processor feature catalog (`crates/engine/src/catalog.rs`) compared with the live command registry.\n\n",
    );
    s += &format!(
        "**{} of {} catalog features have commands ({}%).**\n\n| Tab | Live | Total |\n|---|---|---|\n",
        p["live"], p["total"], p["percent"]
    );
    for t in p["tabs"].as_array().cloned().unwrap_or_default() {
        s += &format!("| {} | {} | {} |\n", t["tab"].as_str().unwrap_or(""), t["live"], t["total"]);
    }
    s += "\n## Missing\n\n";
    for t in p["tabs"].as_array().cloned().unwrap_or_default() {
        let m = t["missing"].as_array().cloned().unwrap_or_default();
        if m.is_empty() {
            continue;
        }
        s += &format!("### {}\n\n", t["tab"].as_str().unwrap_or(""));
        for x in m {
            s += &format!("- {}\n", x.as_str().unwrap_or(""));
        }
        s += "\n";
    }
    s
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match run(&args) {
        Ok(()) | Err(Failure::StdoutClosed) => ExitCode::SUCCESS,
        Err(Failure::Error(e)) => {
            eprintln!("wordcraft-cli: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).into()).collect()
    }

    #[test]
    fn validators_accept_only_the_documented_options() {
        assert!(validate_options("info", &args(&["file.docx"]), NO_OPTIONS).is_ok());
        assert!(validate_options("render", &args(&["in.docx", "out.png", "--page", "2", "--scale", "1.5"]), RENDER_OPTIONS).is_ok());
        assert!(validate_options("run", &args(&["--cmd", "text.insert={}", "--cmd", "edit.undo", "--print"]), RUN_OPTIONS).is_ok());
        assert!(validate_options("commands", &args(&["--json"]), COMMANDS_OPTIONS).is_ok());
        assert!(validate_options("parity", &args(&["--markdown"]), PARITY_OPTIONS).is_ok());
        assert!(validate_options("mcp", &args(&["--connect", "127.0.0.1:9000"]), MCP_OPTIONS).is_ok());
        assert!(validate_options("render", &args(&["in.docx", "out.png", "--page"]), RENDER_OPTIONS).is_ok());
        assert!(
            validate_options(
                "zotero",
                &args(&["refresh", "in.docx", "--cmd", "caret.docEnd", "--save", "out.docx", "--trace", "--port", "23119"]),
                ZOTERO_OPTIONS
            )
            .is_ok()
        );
    }

    #[test]
    fn unknown_options_are_rejected_before_file_access() {
        assert_eq!(run(&args(&["info", "missing.docx", "--passwrod", "x"])), Err("info: unknown option --passwrod".into()));
        assert_eq!(run(&args(&["render", "missing.docx", "out.png", "--sclae", "2"])), Err("render: unknown option --sclae".into()));
        assert_eq!(run(&args(&["zotero", "refresh", "missing.docx", "--prot", "1"])), Err("zotero: unknown option --prot".into()));
    }

    #[test]
    fn help_or_h_after_a_subcommand_asks_for_the_usage() {
        for cmd in SUBCOMMANDS {
            assert!(wants_help(cmd, &args(&["in.docx", "--help"])), "{cmd}");
            assert!(wants_help(cmd, &args(&["-h"])), "{cmd}");
            assert!(!wants_help(cmd, &args(&["in.docx", "--hepl"])), "{cmd}");
        }
        assert!(!wants_help("frobnicate", &args(&["--help"])));
    }

    #[test]
    fn usage_lists_exactly_the_subcommands() {
        let listed: Vec<&str> = USAGE
            .lines()
            .filter_map(|line| line.strip_prefix("  wordcraft-cli ")?.split_whitespace().next())
            .filter(|word| !word.starts_with(['-', '[']))
            .collect();
        assert_eq!(listed, SUBCOMMANDS);
    }

    #[test]
    fn text_keeps_bullet_and_number_labels() {
        let doc = wordcraft_engine::io::open_bytes("lists.md", b"- alpha\n- beta\n\n1. first\n2. second\n").unwrap();
        assert_eq!(listed_text(&doc).unwrap(), "\u{2022}\talpha\n\u{2022}\tbeta\n1.\tfirst\n2.\tsecond");
    }

    #[test]
    fn author_flag_names_the_headless_session() {
        assert!(validate_options("run", &args(&["--author", "Claude (copyedit)", "--cmd", "edit.undo"]), RUN_OPTIONS).is_ok());
        assert!(validate_options("mcp", &args(&["--author", "Claude"]), MCP_OPTIONS).is_ok());
        let mut s = Session::new(wordcraft_doc::Document::new());
        assert!(set_author(&mut s, " Claude (copyedit) ").is_ok());
        assert_eq!(s.author, "Claude (copyedit)");
        assert!(set_author(&mut s, "   ").is_err_and(|e| e.starts_with("--author:")));
        assert!(run(&args(&["run", "--author", "Claude", "--cmd", "review.trackChanges={\"value\":true}"])).is_ok());
        // The app's user name is the person's own; a bridge flag must not rewrite it.
        assert!(run(&args(&["mcp", "--connect", "127.0.0.1:9", "--author", "Claude"])).is_err_and(|e| e.to_string().contains("--author")));
    }

    #[test]
    fn automation_root_flags_are_taken_out_of_the_mcp_arguments() {
        let base = std::env::temp_dir().join(format!("wc-cli-roots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("in")).unwrap();
        std::fs::create_dir_all(base.join("out")).unwrap();
        let (read, write) = (base.join("in").to_string_lossy().into_owned(), base.join("out").to_string_lossy().into_owned());

        let (roots, left) =
            automation_roots("mcp", &args(&["--automation-read-root", &read, "--author", "Claude", &format!("--automation-write-root={write}")]))
                .unwrap();
        let roots = roots.unwrap();
        assert_eq!(left, args(&["--author", "Claude"]));
        assert!(roots.read_root().is_some() && roots.write_root().is_some());
        assert!(validate_options("mcp", &left, MCP_OPTIONS).is_ok());

        // A root left out grants none of its access.
        let (roots, _) = automation_roots("mcp", &args(&["--automation-read-root", &read])).unwrap();
        let roots = roots.unwrap();
        assert!(roots.write_root().is_none());
        assert!(
            roots.check(&format!("{write}/x.docx"), wordcraft_engine::file_access::Access::Write).unwrap_err().contains("write authority is absent")
        );

        // No flags: nothing is confined and the arguments pass through.
        let (roots, left) = automation_roots("mcp", &args(&["--connect", "127.0.0.1:9"])).unwrap();
        assert!(roots.is_none());
        assert_eq!(left, args(&["--connect", "127.0.0.1:9"]));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn automation_root_flags_reject_bad_operands_and_missing_folders() {
        for bad in [
            args(&["--automation-read-root"]),
            args(&["--automation-read-root", "--author"]),
            args(&["--automation-write-root="]),
            args(&["--automation-read-root", "a", "--automation-read-root=b"]),
        ] {
            assert!(automation_roots("mcp", &bad).is_err(), "{bad:?}");
        }
        let e = automation_roots("mcp", &args(&["--automation-read-root", "/definitely/not/a/folder"])).err().unwrap();
        assert!(e.starts_with("mcp: cannot open the automation read root"), "{e}");
        // Through the command line: an error, not a server that quietly runs unconfined.
        assert!(run(&args(&["mcp", "--automation-write-root", "/definitely/not/a/folder"])).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn only_the_opened_file_may_be_other_than_unicode() {
        use std::os::unix::ffi::OsStringExt;
        let latin1 = || OsString::from_vec(b"caf\xe9.docx".to_vec());
        let ok = |raw: Vec<OsString>| text_args(&raw).unwrap().1;
        assert_eq!(ok(vec!["zotero".into(), "refresh".into(), latin1()]), Some(PathBuf::from(latin1())));
        assert_eq!(ok(vec!["render".into(), latin1(), "out.png".into(), "--page".into(), "2".into()]), Some(PathBuf::from(latin1())));
        assert_eq!(ok(vec!["run".into(), "--print".into(), "--file".into(), latin1()]), Some(PathBuf::from(latin1())));
        assert_eq!(ok(vec!["info".into(), "in.docx".into()]), None);
        // Every command that opens a file reaches the open with it (no such file here), so
        // `OPENS_FILE` and the commands' own arguments agree.
        let missing = || OsString::from_vec(b"/definitely/not/caf\xe9.docx".to_vec());
        let mut opening: Vec<Vec<OsString>> = OPENS_FILE
            .iter()
            .map(|(cmd, n)| [vec![(*cmd).into()], vec![OsString::from("refresh"); *n], vec![missing(), "out.png".into()]].concat())
            .collect();
        opening.push(vec!["run".into(), "--file".into(), missing()]);
        for raw in opening {
            let e = run(&raw).unwrap_err().to_string();
            assert!(e.contains("No such file"), "{raw:?}: {e}");
        }
        for (raw, n) in [
            (vec!["zotero".into(), latin1(), "in.docx".into()], 2),
            (vec!["render".into(), "in.docx".into(), latin1()], 3),
            (vec!["run".into(), "--save".into(), latin1()], 3),
            (vec!["commands".into(), latin1()], 2),
        ] {
            assert_eq!(text_args(&raw).unwrap_err(), format!("argument {n} is not valid Unicode: caf\u{FFFD}.docx"));
        }
    }

    #[test]
    fn automation_roots_are_an_error_with_connect() {
        let dir = std::env::temp_dir().to_string_lossy().into_owned();
        let e = run(&args(&["mcp", "--connect", "127.0.0.1:9", "--automation-read-root", &dir])).unwrap_err().to_string();
        assert!(e.contains("--automation-read-root") && e.contains("headless"), "{e}");
    }

    #[test]
    fn render_rejects_missing_or_invalid_page_and_scale() {
        // Missing operands
        assert_eq!(run(&args(&["render", "missing.docx", "out.png", "--page"])), Err("render: --page requires a value".into()));
        assert_eq!(run(&args(&["render", "missing.docx", "out.png", "--scale"])), Err("render: --scale requires a value".into()));
        assert_eq!(run(&args(&["render", "missing.docx", "out.png", "--page", "--scale", "2"])), Err("render: --page requires a value".into()));
        assert_eq!(run(&args(&["render", "missing.docx", "out.png", "--scale", "--page", "1"])), Err("render: --scale requires a value".into()));

        // Non-numeric operands
        assert_eq!(
            run(&args(&["render", "missing.docx", "out.png", "--page", "banana"])),
            Err("render: invalid --page `banana`: not a valid integer".into())
        );
        assert_eq!(
            run(&args(&["render", "missing.docx", "out.png", "--scale", "banana"])),
            Err("render: invalid --scale `banana`: not a number".into())
        );

        // Out-of-range values
        assert_eq!(
            run(&args(&["render", "missing.docx", "out.png", "--page", "0"])),
            Err("render: invalid --page `0`: page numbers start at 1".into())
        );
        assert_eq!(
            run(&args(&["render", "missing.docx", "out.png", "--page", "-1"])),
            Err("render: invalid --page `-1`: not a valid integer".into())
        );
        assert_eq!(
            run(&args(&["render", "missing.docx", "out.png", "--scale", "0"])),
            Err("render: invalid --scale `0`: scale must be a positive number".into())
        );
        assert_eq!(
            run(&args(&["render", "missing.docx", "out.png", "--scale", "-2"])),
            Err("render: invalid --scale `-2`: scale must be a positive number".into())
        );
        assert_eq!(
            run(&args(&["render", "missing.docx", "out.png", "--scale", "NaN"])),
            Err("render: invalid --scale `NaN`: scale must be a positive number".into())
        );
        assert_eq!(
            run(&args(&["render", "missing.docx", "out.png", "--scale", "inf"])),
            Err("render: invalid --scale `inf`: scale must be a positive number".into())
        );

        // Duplicate options
        assert_eq!(run(&args(&["render", "missing.docx", "out.png", "--page", "1", "--page", "2"])), Err("render: duplicate --page option".into()));
        assert_eq!(
            run(&args(&["render", "missing.docx", "out.png", "--scale", "1", "--scale", "2"])),
            Err("render: duplicate --scale option".into())
        );
    }

    #[test]
    fn run_rejects_missing_or_invalid_page_and_scale() {
        // Missing operands
        assert_eq!(run(&args(&["run", "--template", "sample", "--save", "out.png", "--page"])), Err("run: --page requires a value".into()));
        assert_eq!(run(&args(&["run", "--template", "sample", "--save", "out.png", "--scale"])), Err("run: --scale requires a value".into()));
        assert_eq!(
            run(&args(&["run", "--template", "sample", "--save", "out.png", "--page", "--scale", "2"])),
            Err("run: --page requires a value".into())
        );
        assert_eq!(
            run(&args(&["run", "--template", "sample", "--save", "out.png", "--scale", "--page", "1"])),
            Err("run: --scale requires a value".into())
        );

        // Non-numeric operands
        assert_eq!(
            run(&args(&["run", "--template", "sample", "--save", "out.png", "--page", "banana"])),
            Err("run: invalid --page `banana`: not a valid integer".into())
        );
        assert_eq!(
            run(&args(&["run", "--template", "sample", "--save", "out.png", "--scale", "banana"])),
            Err("run: invalid --scale `banana`: not a number".into())
        );

        // Out-of-range values
        assert_eq!(
            run(&args(&["run", "--template", "sample", "--save", "out.png", "--page", "0"])),
            Err("run: invalid --page `0`: page numbers start at 1".into())
        );
        assert_eq!(
            run(&args(&["run", "--template", "sample", "--save", "out.png", "--page", "-1"])),
            Err("run: invalid --page `-1`: not a valid integer".into())
        );
        assert_eq!(
            run(&args(&["run", "--template", "sample", "--save", "out.png", "--scale", "0"])),
            Err("run: invalid --scale `0`: scale must be a positive number".into())
        );
        assert_eq!(
            run(&args(&["run", "--template", "sample", "--save", "out.png", "--scale", "-1"])),
            Err("run: invalid --scale `-1`: scale must be a positive number".into())
        );
        assert_eq!(
            run(&args(&["run", "--template", "sample", "--save", "out.png", "--scale", "NaN"])),
            Err("run: invalid --scale `NaN`: scale must be a positive number".into())
        );
        assert_eq!(
            run(&args(&["run", "--template", "sample", "--save", "out.png", "--scale", "inf"])),
            Err("run: invalid --scale `inf`: scale must be a positive number".into())
        );

        // Duplicate options
        assert_eq!(
            run(&args(&["run", "--template", "sample", "--save", "out.png", "--page", "1", "--page", "2"])),
            Err("run: duplicate --page option".into())
        );
        assert_eq!(
            run(&args(&["run", "--template", "sample", "--save", "out.png", "--scale", "1", "--scale", "2"])),
            Err("run: duplicate --scale option".into())
        );
    }

    #[test]
    fn render_and_run_valid_options_and_defaults_produce_files() {
        let dir = std::env::temp_dir().join(format!("wc-cli-render-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let docx_path = dir.join("sample.docx");
        // Create sample docx via `run --save sample.docx`
        assert!(run(&args(&["run", "--template", "sample", "--save", &docx_path.to_string_lossy()])).is_ok());
        assert!(docx_path.exists());

        let docx_str = docx_path.to_string_lossy().into_owned();

        // 1. render with defaults
        let out_default = dir.join("out_default.png");
        assert!(run(&args(&["render", &docx_str, &out_default.to_string_lossy()])).is_ok());
        assert!(out_default.exists());

        // 2. render with valid --page and --scale
        let out_valid = dir.join("out_valid.png");
        assert!(run(&args(&["render", &docx_str, &out_valid.to_string_lossy(), "--page", "1", "--scale", "2"])).is_ok());
        assert!(out_valid.exists());

        // 3. render with different flag order
        let out_reordered = dir.join("out_reordered.png");
        assert!(run(&args(&["render", &docx_str, &out_reordered.to_string_lossy(), "--scale", "1", "--page", "1"])).is_ok());
        assert!(out_reordered.exists());

        // 4. render failure leaves no output file
        let out_invalid = dir.join("out_invalid.png");
        assert!(run(&args(&["render", &docx_str, &out_invalid.to_string_lossy(), "--page", "banana"])).is_err());
        assert!(!out_invalid.exists());

        // 5. run --save out.png with defaults
        let run_default = dir.join("run_default.png");
        assert!(run(&args(&["run", "--file", &docx_str, "--save", &run_default.to_string_lossy()])).is_ok());
        assert!(run_default.exists());

        // 6. run --save out.png with --page and --scale
        let run_valid = dir.join("run_valid.png");
        assert!(run(&args(&["run", "--file", &docx_str, "--save", &run_valid.to_string_lossy(), "--page", "1", "--scale", "1"])).is_ok());
        assert!(run_valid.exists());

        // 7. run --save out.png with different flag order
        let run_reordered = dir.join("run_reordered.png");
        assert!(run(&args(&["run", "--file", &docx_str, "--scale", "1", "--page", "1", "--save", &run_reordered.to_string_lossy()])).is_ok());
        assert!(run_reordered.exists());

        // 8. run --save out.png failure leaves no output file
        let run_invalid = dir.join("run_invalid.png");
        assert!(run(&args(&["run", "--file", &docx_str, "--save", &run_invalid.to_string_lossy(), "--scale", "banana"])).is_err());
        assert!(!run_invalid.exists());

        let _ = std::fs::remove_dir_all(dir);
    }
}
