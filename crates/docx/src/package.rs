//! OPC package access: bounded zip reading, relationships, part names.
//!
//! WHIQ: a package is read from its file (or bytes) lazily: a part is inflated when the reader
//! asks for it, pictures are handed over without a second copy ([`Package::take`]), and the
//! in-memory limits are shares of the process's memory budget ([`wordcraft_doc::memory`]). A
//! limit that is reached fails the read with the reason and the route, never a silent skip.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Read, Seek, Write};

use crate::DocxError;
use crate::xml::{self, El};

/// Largest single part we decompress at the smallest memory budget ([`max_part`]: half the
/// budget when that is more).
// AGREED LIMIT (owner, 2026-11-28): 256 MiB a part, 512 MiB in all, 20,000 zip entries (or their shares of the memory budget) — a .docx past them is refused with the numbers — why: item 26 rule 6, "Necessary limits - agreed" — necessary because a part is held in memory to be read.
pub const MAX_PART: u64 = 256 * 1024 * 1024;
/// Largest total of all decompressed parts at the smallest memory budget ([`max_total`]: twice
/// the budget when that is more).
pub const MAX_TOTAL: u64 = 512 * 1024 * 1024;
/// Most zip entries we look at at the smallest memory budget ([`max_entries`]: one per kilobyte
/// of the budget when that is more).
pub const MAX_ENTRIES: usize = 20_000;

/// The working per-part limit for this process.
pub fn max_part() -> u64 {
    wordcraft_doc::memory::share(MAX_PART, 2)
}
/// The working total limit for this process.
pub fn max_total() -> u64 {
    MAX_TOTAL.max(wordcraft_doc::memory::budget().saturating_mul(2))
}
/// The working entry limit for this process.
pub fn max_entries() -> usize {
    usize::try_from(wordcraft_doc::memory::share(MAX_ENTRIES as u64, 1024)).unwrap_or(usize::MAX)
}

/// A part this big must not claim more than [`BOMB_RATIO`] times its compressed size.
// AGREED LIMIT (owner, 2026-11-28): a part over 256 MB that inflates more than 1,000:1 is refused, saying so — why: item 26 rule 6 — necessary because a zip bomb fills the memory.
const BOMB_FLOOR: u64 = 256 << 20;
const BOMB_RATIO: u64 = 1000;

/// The route a limit message gives.
const ROUTE: &str = "the parts of a document (its text and pictures) are held in memory; the platform's engine memory limit (WHIQ_ENGINE_PROC_MB) \
sets how much, or compress the pictures in Word (Picture Format › Compress Pictures) and open it again";

/// Is this part a picture or other binary media (kept by the document's media map, not by the
/// package)?
fn is_media_name(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.contains("/media/")
        || [".png", ".jpg", ".jpeg", ".gif", ".bmp", ".tif", ".tiff", ".webp", ".emf", ".wmf", ".svg"].iter().any(|e| l.ends_with(e))
}

/// Anything a zip can be read from: the file on disk, or bytes in memory.
pub trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

/// Relationship type suffixes (after `.../relationships/`).
pub mod rt {
    pub const OFFICE_DOC: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
    pub const CORE: &str = "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties";
    pub const APP: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties";
    pub const CUSTOM: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/custom-properties";
    pub const CUSTOM_XML_PROPS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXmlProps";
    pub const STYLES: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles";
    pub const NUMBERING: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering";
    pub const SETTINGS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings";
    pub const ATTACHED_TEMPLATE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/attachedTemplate";
    pub const FONT_TABLE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/fontTable";
    pub const THEME: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme";
    pub const FOOTNOTES: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes";
    pub const ENDNOTES: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/endnotes";
    pub const COMMENTS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments";
    pub const COMMENTS_EX: &str = "http://schemas.microsoft.com/office/2011/relationships/commentsExtended";
    pub const COMMENTS_IDS: &str = "http://schemas.microsoft.com/office/2016/09/relationships/commentsIds";
    pub const COMMENTS_EXTENSIBLE: &str = "http://schemas.microsoft.com/office/2018/08/relationships/commentsExtensible";
    pub const HEADER: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/header";
    pub const FOOTER: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer";
    pub const IMAGE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image";
    pub const HYPERLINK: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink";
    pub const VBA_PROJECT: &str = "http://schemas.microsoft.com/office/2006/relationships/vbaProject";
    pub const CHART: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart";
    pub const DIAGRAM_DATA: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramData";
    pub const DIAGRAM_DRAWING: &str = "http://schemas.microsoft.com/office/2007/relationships/diagramDrawing";
    pub const DIAGRAM_LAYOUT: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramLayout";
    pub const DIAGRAM_QUICK_STYLE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramQuickStyle";
    pub const DIAGRAM_COLORS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramColors";
    pub const CUSTOM_XML: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml";
}

/// `Document::passthrough` key for a macro project, kept as opaque bytes (never parsed or run).
pub const VBA_PROJECT_PART: &str = "word/vbaProject.bin";
/// `Document::passthrough` key listing the parts the project relates to (VBA data, signatures…),
/// one `relationship type \t part name \t content type` line each; each part's bytes are kept
/// under its part name. Not a package part: WordCraft's own bookkeeping.
pub const VBA_RELATED: &str = "wordcraft:vbaProject.related";

/// `Document::passthrough` key listing the parts that objects read from a file refer to (charts,
/// SmartArt diagrams, OLE objects: see `wordcraft_doc::graphic::Embedded`), with their content
/// types and own relationships, as [`EmbeddedManifest`] lines. Each part's bytes are kept under its
/// part name. Not a package part: WordCraft's own bookkeeping.
pub const EMBEDDED_PARTS: &str = "wordcraft:embedded.parts";
/// The font table kept from a file (read by `Reader::keep_part_tree`), with the fonts it embeds.
pub const FONT_TABLE_PART: &str = "word/fontTable.xml";
/// Custom XML roots kept by the package (P) or main document (D): `owner\ttype\tpart`.
/// Their opaque bytes and related parts use the same bounded manifest as embedded objects.
pub const CUSTOM_XML_ROOTS: &str = "wordcraft:customXml.roots";
/// The original `word/settings.xml` when it holds settings the model doesn't (merged into on
/// save by `write::settings_merge`). Not a package part: WordCraft's own bookkeeping.
pub const SETTINGS_ORIG: &str = "wordcraft:settings.orig";
/// Extended properties (`docProps/app.xml`) the model doesn't hold but a save keeps
/// ([`APP_KEPT_PROPS`]): `name\tvalue` lines. Not a package part: WordCraft's own bookkeeping.
pub const APP_KEPT: &str = "wordcraft:app.kept";
/// The `docProps/app.xml` properties carried over from the file. Counts (pages, lines,
/// characters, editing time) and the producing application's version are not: they describe
/// the file Word saved, not the one WordCraft writes.
pub const APP_KEPT_PROPS: &[&str] =
    &["Template", "Manager", "Company", "HyperlinkBase", "ScaleCrop", "LinksUpToDate", "SharedDoc", "HyperlinksChanged"];
/// Parts WordCraft doesn't model, carried verbatim: `owner\ttype\tpart` lines (owner `P` for
/// the package, `D` for the main document), with their bytes and relationships in the
/// [`EmbeddedManifest`]. Not a package part: WordCraft's own bookkeeping.
pub const UNMODELLED_ROOTS: &str = "wordcraft:unmodelled.roots";
// (Parts carried along for a file's embedded objects and its macro project, the relationships kept for one, and the markup kept for
// one object: all of them — item 76: past 4,096 parts, 64 macro parts, 1,024 relationships or 1 MiB of markup they were dropped
// without a word; the file is in memory already, and what is kept is what a save writes back.)

/// One part an embedded object needs: its content type and its own relationships (internal
/// targets are part names).
#[derive(Clone, Debug, Default)]
pub struct EmbeddedPart {
    pub content_type: String,
    pub rels: Vec<Rel>,
}

/// The parts kept for embedded objects, by part name (see [`EMBEDDED_PARTS`]). Stored as text:
/// `P\tpart\tcontent type` per part, then `R\tpart\tid\ttype\ttarget\tI|E` per relationship of
/// that part (`E`: `target` is an external URL).
#[derive(Clone, Debug, Default)]
pub struct EmbeddedManifest {
    pub parts: BTreeMap<String, EmbeddedPart>,
}

/// Can `s` be a field of a manifest line?
pub fn manifest_field_ok(s: &str) -> bool {
    !s.is_empty() && !s.contains(['\t', '\r', '\n'])
}

impl EmbeddedManifest {
    pub fn parse(bytes: &[u8]) -> EmbeddedManifest {
        let mut m = EmbeddedManifest::default();
        for line in String::from_utf8_lossy(bytes).lines() {
            let f: Vec<&str> = line.split('\t').collect();
            match f.as_slice() {
                ["P", part, ct] => {
                    m.parts.entry((*part).to_string()).or_insert_with(|| EmbeddedPart { content_type: (*ct).to_string(), rels: Vec::new() });
                }
                ["R", part, id, kind, target, mode] => {
                    if let Some(p) = m.parts.get_mut(*part)
                        && !p.rels.iter().any(|r| r.id == *id)
                    {
                        p.rels.push(Rel { id: (*id).to_string(), kind: (*kind).to_string(), target: (*target).to_string(), external: *mode == "E" });
                    }
                }
                _ => {}
            }
        }
        m
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut s = String::new();
        for (part, p) in &self.parts {
            if !manifest_field_ok(part) || !manifest_field_ok(&p.content_type) {
                continue;
            }
            s.push_str(&format!("P\t{part}\t{}\n", p.content_type));
        }
        for (part, p) in &self.parts {
            for r in p.rels.iter().filter(|r| [&r.id, &r.kind, &r.target].iter().all(|f| manifest_field_ok(f))) {
                s.push_str(&format!("R\t{part}\t{}\t{}\t{}\t{}\n", r.id, r.kind, r.target, if r.external { "E" } else { "I" }));
            }
        }
        s.into_bytes()
    }
}

/// Does relationship type `t` end with `suffix` (ignoring the transitional/strict prefix)?
pub fn rel_is(t: &str, full: &str) -> bool {
    let tail = |s: &str| s.rsplit('/').next().unwrap_or(s).to_string();
    t == full || tail(t) == tail(full)
}

/// One zip entry, inflated on first use.
struct Entry {
    index: usize,
    size: u64,
    data: OnceCell<Option<Vec<u8>>>,
}

/// A package's zip, read lazily within the limits.
struct Zip {
    zip: RefCell<zip::ZipArchive<Box<dyn ReadSeek>>>,
    entries: BTreeMap<String, Entry>,
    max_part: u64,
    max_total: u64,
    total: std::cell::Cell<u64>,
    /// The first limit reached or entry that failed, with its reason.
    failed: RefCell<Option<String>>,
}

/// The parts of a package (bounded): read lazily from a zip, or given in memory.
pub struct Package {
    files: BTreeMap<String, Vec<u8>>,
    zip: Option<Zip>,
}

impl Package {
    pub fn open(bytes: &[u8]) -> Result<Package, DocxError> {
        Package::open_reader_limited(Box::new(Cursor::new(bytes.to_vec())), max_part(), max_total())
    }

    /// WHIQ: a package read straight from its file (never read whole; parts inflated on use).
    pub fn open_reader(r: Box<dyn ReadSeek>) -> Result<Package, DocxError> {
        Package::open_reader_limited(r, max_part(), max_total())
    }

    #[cfg(test)]
    pub fn open_limited(bytes: &[u8], max_part: u64, max_total: u64) -> Result<Package, DocxError> {
        Package::open_reader_limited(Box::new(Cursor::new(bytes.to_vec())), max_part, max_total)
    }

    fn open_reader_limited(r: Box<dyn ReadSeek>, max_part: u64, max_total: u64) -> Result<Package, DocxError> {
        let mut zip = zip::ZipArchive::new(r).map_err(|e| DocxError::Zip(e.to_string()))?;
        if zip.len() > max_entries() {
            return Err(DocxError::Limit(format!("{} zip entries, more than this process indexes ({}); {ROUTE}", zip.len(), max_entries())));
        }
        let mut entries = BTreeMap::new();
        for i in 0..zip.len() {
            let f = match zip.by_index_raw(i) {
                Ok(f) => f,
                Err(e) => {
                    log::warn!("docx: skipping unreadable zip entry {i}: {e}");
                    continue;
                }
            };
            if f.is_dir() {
                continue;
            }
            let name = f.name().trim_start_matches('/').to_string();
            // WHIQ: a picture is not held by the package: it goes to the document's media map, in
            // memory or on disk (`take_into`), so the per-part limit is not for it.
            if f.size() > max_part && !is_media_name(&name) {
                return Err(DocxError::Limit(format!(
                    "part {name} unpacks to {} MB, more than one part this process holds in memory ({} MB); {ROUTE}",
                    f.size() >> 20,
                    max_part >> 20
                )));
            }
            entries.insert(name, Entry { index: i, size: f.size(), data: OnceCell::new() });
        }
        let zip = Zip { zip: RefCell::new(zip), entries, max_part, max_total, total: std::cell::Cell::new(0), failed: RefCell::new(None) };
        Ok(Package { files: BTreeMap::new(), zip: Some(zip) })
    }

    /// WHIQ: the reason the package could not be read whole (a limit reached or a part that
    /// failed to inflate), once a read asked for that part. The reader fails with it.
    pub fn failure(&self) -> Option<String> {
        self.zip.as_ref().and_then(|z| z.failed.borrow().clone())
    }

    fn entry_name(&self, name: &str) -> Option<String> {
        let z = self.zip.as_ref()?;
        let n = name.trim_start_matches('/');
        if z.entries.contains_key(n) {
            return Some(n.to_string());
        }
        z.entries.keys().find(|k| k.eq_ignore_ascii_case(n)).cloned()
    }

    fn inflate(z: &Zip, name: &str, e: &Entry) -> Option<Vec<u8>> {
        let room = z.max_part.min(z.max_total.saturating_sub(z.total.get()));
        let fail = |msg: String| {
            log::warn!("docx: {msg}");
            let mut f = z.failed.borrow_mut();
            if f.is_none() {
                *f = Some(msg);
            }
        };
        let mut zip = z.zip.borrow_mut();
        let mut f = match zip.by_index(e.index) {
            Ok(f) => f,
            Err(err) => {
                // A corrupt entry: the reader goes on without it unless it needs it.
                log::warn!("docx: zip entry {name} unreadable: {err}");
                return None;
            }
        };
        let mut buf = Vec::with_capacity(e.size.min(16 * 1024 * 1024) as usize);
        if let Err(err) = (&mut f).take(room + 1).read_to_end(&mut buf) {
            log::warn!("docx: zip entry {name} unreadable: {err}");
            return None;
        }
        if buf.len() as u64 > room {
            fail(format!("the document unpacks past what this process holds in memory ({} MB, reached at part {name}); {ROUTE}", z.max_total >> 20));
            return None;
        }
        z.total.set(z.total.get().saturating_add(buf.len() as u64));
        Some(buf)
    }

    /// WHIQ: a picture handed to the document's media map, not kept by the package: a picture of
    /// any size is inflated straight from the zip into memory or, past the document's share of the
    /// budget, into a spill file on disk (one copy, never whole in memory then). `false` when the
    /// picture is not there or is unreadable (logged); a disk that cannot take it fails the read
    /// with the reason ([`Package::failure`]).
    pub fn take_into(&self, name: &str, media: &mut wordcraft_doc::media::MediaMap, key: String) -> bool {
        if let Some(v) = self.files.get(name.trim_start_matches('/')) {
            media.insert(key, std::sync::Arc::new(v.clone()));
            return true;
        }
        let Some(entry) = self.entry_name(name) else { return false };
        let Some(z) = self.zip.as_ref() else { return false };
        let Some(e) = z.entries.get(&entry) else { return false };
        if let Some(Some(d)) = e.data.get() {
            media.insert(key, std::sync::Arc::new(d.clone()));
            return true;
        }
        let fail = |msg: String| {
            log::warn!("docx: {msg}");
            let mut f = z.failed.borrow_mut();
            if f.is_none() {
                *f = Some(msg);
            }
        };
        let mut zip = z.zip.borrow_mut();
        let mut f = match zip.by_index(e.index) {
            Ok(f) => f,
            Err(err) => {
                log::warn!("docx: zip entry {entry} unreadable: {err}");
                return false;
            }
        };
        // A bomb: a picture that claims to be a thousand times its compressed size.
        if e.size > BOMB_FLOOR && e.size > f.compressed_size().saturating_mul(BOMB_RATIO) {
            fail(format!(
                "picture {entry} unpacks to {} MB from {} MB (more than {BOMB_RATIO}:1); the file is damaged or hostile",
                e.size >> 20,
                f.compressed_size() >> 20
            ));
            return false;
        }
        match media.insert_reader(key, &mut f, e.size, e.size) {
            Ok(()) => true,
            Err(err) if err.kind() == std::io::ErrorKind::InvalidData => {
                log::warn!("docx: zip entry {entry} unreadable: {err}");
                false
            }
            Err(err) => {
                fail(format!(
                    "picture {entry} could not be kept: {err} (the folder for large pictures is WORDCRAFT_SPILL_DIR, now {})",
                    wordcraft_doc::media::spill_dir().display()
                ));
                false
            }
        }
    }

    /// A package from parts already in memory (a Flat OPC file, a converted document), by part
    /// name without the leading `/`.
    pub fn from_parts(files: BTreeMap<String, Vec<u8>>) -> Package {
        Package { files, zip: None }
    }

    /// WHIQ: every part name (for the round-trip diff, [`crate::roundtrip`]).
    pub fn part_names(&self) -> std::collections::BTreeSet<String> {
        let mut names: std::collections::BTreeSet<String> = self.files.keys().cloned().collect();
        if let Some(z) = &self.zip {
            names.extend(z.entries.keys().cloned());
        }
        names
    }

    /// Part bytes by name (leading `/` ignored; case-insensitive fallback).
    pub fn get(&self, name: &str) -> Option<&[u8]> {
        let n = name.trim_start_matches('/');
        if let Some(v) = self.files.get(n) {
            return Some(v);
        }
        if let Some(v) = self.files.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.as_slice()) {
            return Some(v);
        }
        let key = self.entry_name(n)?;
        let z = self.zip.as_ref()?;
        let e = z.entries.get(&key)?;
        e.data.get_or_init(|| Self::inflate(z, &key, e)).as_deref()
    }

    /// [`Package::xml`] for the main document part: malformed XML is an error, not a truncated read.
    pub fn xml_strict(&self, name: &str) -> Result<Option<El>, DocxError> {
        match self.get(name) {
            Some(b) => xml::parse_strict(b).map(Some),
            None => Ok(None),
        }
    }

    /// [`Package::xml`], read as far as the part is well formed ([`xml::parse_partial`]).
    pub fn xml_partial(&self, name: &str) -> Result<Option<El>, DocxError> {
        match self.get(name) {
            Some(b) => xml::parse_partial(b).map(Some),
            None => Ok(None),
        }
    }

    pub fn xml(&self, name: &str) -> Result<Option<El>, DocxError> {
        match self.get(name) {
            Some(b) => xml::parse(b).map(Some),
            None => Ok(None),
        }
    }

    /// Relationships of `part` (from `dir/_rels/name.rels`).
    pub fn rels(&self, part: &str) -> Rels {
        let (dir, file) = split_dir(part);
        let path = if dir.is_empty() { format!("_rels/{file}.rels") } else { format!("{dir}/_rels/{file}.rels") };
        let mut rels = Rels::default();
        let root = match self.xml(&path) {
            Ok(Some(root)) => root,
            Ok(None) => return rels,
            Err(e) => {
                log::warn!("docx: ignoring unreadable relationships {path}: {e}");
                return rels;
            }
        };
        for r in root.els().filter(|e| e.local() == "Relationship") {
            let (Some(id), Some(target)) = (r.attr("Id"), r.attr("Target")) else { continue };
            let external = r.attr("TargetMode").is_some_and(|m| m.eq_ignore_ascii_case("External"));
            let resolved = if external { target.to_string() } else { resolve(dir, target) };
            rels.list.push(Rel { id: id.to_string(), kind: r.attr("Type").unwrap_or("").to_string(), target: resolved, external });
        }
        rels
    }
}

/// `[Content_Types].xml`: Override by part name, then Default by extension (both case-insensitive).
#[derive(Default)]
pub struct ContentTypes {
    overrides: HashMap<String, String>,
    defaults: HashMap<String, String>,
}

impl ContentTypes {
    pub fn read(pkg: &Package) -> ContentTypes {
        let mut ct = ContentTypes::default();
        let root = match pkg.xml("[Content_Types].xml") {
            Ok(Some(root)) => root,
            Ok(None) => return ct,
            Err(e) => {
                log::warn!("docx: ignoring unreadable [Content_Types].xml: {e}");
                return ct;
            }
        };
        for e in root.els() {
            let (Some(key), Some(t)) = (e.attr("PartName").or_else(|| e.attr("Extension")), e.attr("ContentType")) else { continue };
            let map = if e.local() == "Override" { &mut ct.overrides } else { &mut ct.defaults };
            map.entry(key.trim_start_matches('/').to_ascii_lowercase()).or_insert_with(|| t.to_string());
        }
        ct
    }

    /// Content type of `part` (a package path without the leading `/`).
    pub fn of(&self, part: &str) -> Option<&str> {
        let part = part.trim_start_matches('/').to_ascii_lowercase();
        if let Some(t) = self.overrides.get(&part) {
            return Some(t);
        }
        let ext = part.rsplit_once('.').map(|(_, e)| e)?;
        self.defaults.get(ext).map(String::as_str)
    }
}

#[derive(Clone, Debug)]
pub struct Rel {
    pub id: String,
    pub kind: String,
    /// Package path (internal) or URL (external).
    pub target: String,
    pub external: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Rels {
    pub list: Vec<Rel>,
}

impl Rels {
    pub fn by_id(&self, id: &str) -> Option<&Rel> {
        self.list.iter().find(|r| r.id == id)
    }
    pub fn by_type(&self, full: &str) -> Option<&Rel> {
        self.list.iter().find(|r| rel_is(&r.kind, full))
    }
}

fn split_dir(part: &str) -> (&str, &str) {
    let p = part.trim_start_matches('/');
    match p.rfind('/') {
        Some(i) => (p.get(..i).unwrap_or(""), p.get(i + 1..).unwrap_or(p)),
        None => ("", p),
    }
}

/// Resolve a relative target against a source directory into a package path.
pub fn resolve(dir: &str, target: &str) -> String {
    let target = target.split('#').next().unwrap_or(target);
    let mut parts: Vec<&str> = if target.starts_with('/') { Vec::new() } else { dir.split('/').filter(|s| !s.is_empty()).collect() };
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

/// The relative reference from part `from` to part `to` (both package paths), as a
/// relationship target: `word/document.xml` → `word/charts/chart1.xml` is `charts/chart1.xml`.
pub fn relative(from: &str, to: &str) -> String {
    let from_dir: Vec<&str> = from.split('/').filter(|s| !s.is_empty()).collect();
    let from_dir = from_dir.get(..from_dir.len().saturating_sub(1)).unwrap_or(&[]);
    let to: Vec<&str> = to.split('/').filter(|s| !s.is_empty()).collect();
    let to_dir = to.get(..to.len().saturating_sub(1)).unwrap_or(&[]);
    let common = from_dir.iter().zip(to_dir).take_while(|(a, b)| a == b).count();
    let mut out: Vec<&str> = vec![".."; from_dir.len() - common];
    out.extend(to.get(common..).unwrap_or(&[]));
    let s = out.join("/");
    // A relative reference whose first segment has a colon would read as a URI scheme.
    if s.split('/').next().is_some_and(|seg| seg.contains(':')) { format!("./{s}") } else { s }
}

/// Build a zip from (name, bytes) entries.
pub fn zip_entries(entries: &[(String, Vec<u8>)]) -> Result<Vec<u8>, DocxError> {
    let none = BTreeMap::new();
    zip_into(Cursor::new(Vec::new()), entries, &none, &wordcraft_doc::media::MediaMap::new()).map(Cursor::into_inner)
}

/// WHIQ: [`zip_entries`] written to `w`, a file as it is made. An entry named in `deferred` (part
/// name to media key) has no bytes in `entries`: they are streamed from the document's media map,
/// so a picture kept on disk is never held in memory by a save.
pub fn zip_into<W: Write + Seek>(
    w: W,
    entries: &[(String, Vec<u8>)],
    deferred: &BTreeMap<String, String>,
    media: &wordcraft_doc::media::MediaMap,
) -> Result<W, DocxError> {
    let mut zw = zip::ZipWriter::new(w);
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).compression_level(Some(6));
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let zerr = |e: &dyn std::fmt::Display| DocxError::Zip(e.to_string());
    for (name, bytes) in entries {
        // Already-compressed media gain nothing from deflate.
        let lower = name.to_ascii_lowercase();
        let o = if [".png", ".jpg", ".jpeg", ".gif", ".webp"].iter().any(|e| lower.ends_with(e)) { stored } else { opts };
        let len = match deferred.get(name) {
            Some(key) => media.byte_len(key).unwrap_or(0),
            None => bytes.len() as u64,
        };
        zw.start_file(name.as_str(), o.large_file(len >= u64::from(u32::MAX))).map_err(|e| zerr(&e))?;
        match deferred.get(name) {
            Some(key) => {
                media.copy_to(key, &mut zw).map_err(|e| zerr(&e))?;
            }
            None => zw.write_all(bytes).map_err(|e| zerr(&e))?,
        }
    }
    zw.finish().map_err(|e| zerr(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip_of(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let e: Vec<(String, Vec<u8>)> = entries.iter().map(|(n, b)| (n.to_string(), b.clone())).collect();
        zip_entries(&e).unwrap()
    }

    #[test]
    fn decompression_bomb_is_rejected() {
        let z = zip_of(&[("word/document.xml", vec![b' '; 2_000_000])]);
        assert!(z.len() < 100_000);
        // Past the part limit: refused at open (the declared size says so).
        assert!(matches!(Package::open_limited(&z, 1_000_000, 10_000_000), Err(DocxError::Limit(_))));
        // Past the total: WHIQ, parts inflate on use; the read is refused, with the reason.
        let p = Package::open_limited(&z, 10_000_000, 1_000_000).unwrap();
        assert!(p.get("word/document.xml").is_none());
        assert!(p.failure().is_some());
        let p = Package::open_limited(&z, 10_000_000, 10_000_000).unwrap();
        assert!(p.get("word/document.xml").is_some() && p.failure().is_none());
    }

    #[test]
    fn lying_declared_size_is_rejected_or_bounded() {
        let mut z = zip_of(&[("a.xml", b"<a/>".to_vec())]);
        // Patch the uncompressed size in the central directory and local header to ~4 GB.
        let mut patched = 0;
        for sig in [[0x50u8, 0x4B, 0x01, 0x02], [0x50, 0x4B, 0x03, 0x04]] {
            if let Some(pos) = z.windows(4).position(|w| w == sig) {
                let off = if sig[2] == 1 { pos + 24 } else { pos + 22 };
                z[off..off + 4].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
                patched += 1;
            }
        }
        assert_eq!(patched, 2);
        match Package::open(&z) {
            Err(_) => {}
            Ok(p) => assert!(p.get("a.xml").is_none_or(|b| b.len() < 1024)),
        }
    }

    #[test]
    fn resolves_targets() {
        assert_eq!(resolve("word", "media/image1.png"), "word/media/image1.png");
        assert_eq!(resolve("word", "../customXml/item1.xml"), "customXml/item1.xml");
        assert_eq!(resolve("word", "/word/styles.xml"), "word/styles.xml");
        assert_eq!(resolve("", "word/document.xml"), "word/document.xml");
        assert_eq!(resolve("word", "../../../x"), "x");
    }

    #[test]
    fn relative_targets_resolve_back() {
        for (from, to, want) in [
            ("word/document.xml", "word/charts/chart1.xml", "charts/chart1.xml"),
            ("word/charts/chart1.xml", "word/embeddings/book.xlsx", "../embeddings/book.xlsx"),
            ("word/charts/chart1.xml", "word/charts/colors1.xml", "colors1.xml"),
            ("word/document.xml", "customXml/item1.xml", "../customXml/item1.xml"),
            ("word/document.xml", "word/a:b.bin", "./a:b.bin"),
        ] {
            let r = relative(from, to);
            assert_eq!(r, want);
            assert_eq!(resolve(from.rsplit_once('/').map_or("", |(d, _)| d), &r), to);
        }
    }

    #[test]
    fn embedded_manifest_round_trips_and_ignores_junk() {
        let mut m = EmbeddedManifest::default();
        let rel = Rel { id: "rId1".into(), kind: "k".into(), target: "word/embeddings/x.xlsx".into(), external: false };
        let url = Rel { id: "rId2".into(), kind: "k".into(), target: "https://example.com/x".into(), external: true };
        m.parts.insert("word/charts/chart1.xml".into(), EmbeddedPart { content_type: "ct".into(), rels: vec![rel, url] });
        let back = EmbeddedManifest::parse(&m.to_bytes());
        let p = &back.parts["word/charts/chart1.xml"];
        assert_eq!((p.content_type.as_str(), p.rels.len(), p.rels[1].external), ("ct", 2, true));
        let junk = EmbeddedManifest::parse(b"R\tnope\trId1\tk\tt\tI\nP\tonly-two\n\t\t\n\xff\xfe");
        assert!(junk.parts.is_empty());
    }

    #[test]
    fn whiq_parts_inflate_on_use_and_a_limit_reached_is_reported() {
        let mut zw = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        zw.start_file("word/document.xml", o).unwrap();
        zw.write_all(b"<w:document/>").unwrap();
        zw.start_file("word/footnotes.xml", o).unwrap();
        zw.write_all(&[b' '; 4000]).unwrap();
        let bytes = zw.finish().unwrap().into_inner();
        // Room for the document, not for the footnotes as well.
        let pkg = Package::open_limited(&bytes, 10_000, 3000).unwrap();
        assert!(pkg.part_names().contains("word/footnotes.xml"));
        assert_eq!(pkg.get("word/document.xml"), Some(&b"<w:document/>"[..]));
        assert!(pkg.failure().is_none(), "nothing was refused yet");
        assert!(pkg.get("word/footnotes.xml").is_none());
        let why = pkg.failure().expect("the refusal is kept for the reader to fail with");
        assert!(why.contains("footnotes.xml") && why.contains("WHIQ_ENGINE_PROC_MB"), "{why}");
    }

    /// A picture goes to the media map (memory, or disk past the document's share), whatever the
    /// package's part and total limits; it is not counted against them.
    #[test]
    fn whiq_a_picture_is_handed_to_the_media_map_past_the_part_limit() {
        let mut zw = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        zw.start_file("word/document.xml", o).unwrap();
        zw.write_all(b"<w:document/>").unwrap();
        zw.start_file("word/media/big.png", o).unwrap();
        zw.write_all(&[7u8; 400_000]).unwrap();
        zw.start_file("word/media/big2.png", o).unwrap();
        zw.write_all(&[8u8; 400_000]).unwrap();
        let bytes = zw.finish().unwrap().into_inner();
        // Parts of at most 10,000 bytes and 20,000 in all: the pictures are far past both.
        let pkg = Package::open_limited(&bytes, 10_000, 20_000).unwrap();
        wordcraft_doc::media::set_memory_share(500_000);
        let mut media = wordcraft_doc::media::MediaMap::new();
        assert!(pkg.take_into("word/media/big.png", &mut media, "big.png".into()));
        assert!(pkg.take_into("/word/media/big2.png", &mut media, "big2.png".into()));
        assert!(!pkg.take_into("word/media/none.png", &mut media, "none.png".into()));
        assert!(!media.is_spilled("big.png") && media.is_spilled("big2.png"), "the second is past the share");
        assert_eq!(media.get("big2.png").unwrap().len(), 400_000);
        assert_eq!(media.get("big.png").unwrap().first(), Some(&7));
        assert!(pkg.failure().is_none());
        wordcraft_doc::media::set_memory_share(0);
    }
}

/// WHIQ (point 160): the parts `src`'s kept objects (charts, diagrams, OLE objects) refer to, carried into `dst` when its
/// content comes into `dst` (Insert › Text from File, a document pasted): each part under its own name when that is free
/// in `dst` or holds the same bytes there, else under a free name. Answers `src`'s part names → `dst`'s, for the objects'
/// references.
pub fn adopt_embedded(dst: &mut wordcraft_doc::Document, src: &wordcraft_doc::Document) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Some(sm) = src.passthrough.get(EMBEDDED_PARTS).map(|m| EmbeddedManifest::parse(m)) else { return map };
    let mut dm = dst.passthrough.get(EMBEDDED_PARTS).map(|m| EmbeddedManifest::parse(m)).unwrap_or_default();
    let taken = |name: &str, dst: &wordcraft_doc::Document, dm: &EmbeddedManifest| {
        let lower = name.to_ascii_lowercase();
        dst.passthrough.keys().any(|k| k.to_ascii_lowercase() == lower) || dm.parts.keys().any(|k| k.to_ascii_lowercase() == lower)
    };
    for name in sm.parts.keys() {
        let Some(bytes) = src.passthrough.get(name) else { continue };
        let same = dst.passthrough.get(name).is_some_and(|b| b == bytes);
        let new = if same || !taken(name, dst, &dm) {
            name.clone()
        } else {
            let file_at = name.rfind('/').map_or(0, |i| i + 1);
            let (stem, ext) = match name.rfind('.').filter(|i| *i > file_at) {
                Some(i) => (&name[..i], &name[i..]),
                None => (name.as_str(), ""),
            };
            (2u64..).map(|n| format!("{stem}_{n}{ext}")).find(|c| !taken(c, dst, &dm)).unwrap_or_else(|| name.clone())
        };
        map.insert(name.clone(), new);
    }
    for (name, part) in &sm.parts {
        let (Some(new), Some(bytes)) = (map.get(name), src.passthrough.get(name)) else { continue };
        if dm.parts.contains_key(new) {
            continue;
        }
        let rels = part
            .rels
            .iter()
            .map(|r| Rel { target: if r.external { r.target.clone() } else { map.get(&r.target).cloned().unwrap_or_else(|| r.target.clone()) }, ..r.clone() })
            .collect();
        dm.parts.insert(new.clone(), EmbeddedPart { content_type: part.content_type.clone(), rels });
        dst.passthrough.insert(new.clone(), bytes.clone());
    }
    dst.passthrough.insert(EMBEDDED_PARTS.to_string(), std::sync::Arc::new(dm.to_bytes()));
    map
}
