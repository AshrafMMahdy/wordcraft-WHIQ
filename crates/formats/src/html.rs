//! HTML.
//!
//! Import is a tolerant tag-soup reader (no DOM): a tokenizer plus a stack of open elements with
//! HTML's implicit closes for `p`, `li`, `tr`, `td`/`th` and headings. It understands `p`, `div`,
//! `h1`–`h6`, `b`/`strong`, `i`/`em`, `u`, `s`/`strike`/`del`, `sup`/`sub`, `code`/`kbd`, `a`
//! (links and `id`/`name` anchors), `br`, `hr`, `ul`/`ol`/`li` (nested), `table`/`tr`/`td`/`th`
//! (colspan/rowspan), `img` (`data:` URIs, other sources through a caller's [`ImageLoader`]), `blockquote`, `pre`, `font`, and the CSS
//! properties `color`, `background-color`, `font-weight`, `font-style`, `font-size`,
//! `font-family`, `text-decoration`, `vertical-align`, `text-align`, `white-space` and page
//! breaks. Scripts and styles are skipped; nesting is capped.
//!
//! Export writes clean semantic HTML with inline CSS and pictures as `data:` URIs.

use std::sync::Arc;

use wordcraft_doc::{Align, Document};

use crate::model::{
    self, Cell, FBlock, FTable, Flow, Fmt, Inline, Kind, ListInfo, Meta, Para, base64_encode, data_uri, make_img, mime_of, parse_color,
};

/// Open elements kept at most (deeper start tags are ignored, and that is said).
// AGREED LIMIT (owner, 2026-11-28): 256 HTML elements open at once — deeper ones are read as the text of the element around them and the answer says so — why: item 26 rule 5 (classified in item
// 76), the reader keeps a state per open level — necessary because a damaged file can nest without end; real ones nest a handful deep.
const MAX_STACK: usize = 256;

// ---------------------------------------------------------------------------------------------
// Entities and decoding

/// Decode an entity body (`amp`, `#38`, `#x26`) to its text.
pub fn decode_entity(name: &str) -> Option<String> {
    if let Some(num) = name.strip_prefix('#') {
        let v = if let Some(h) = num.strip_prefix(['x', 'X']) { u32::from_str_radix(h, 16).ok()? } else { num.parse::<u32>().ok()? };
        let c = match v {
            0 => '\u{FFFD}',
            0x80..=0x9F => crate::txt::cp1252(v as u8),
            _ => char::from_u32(v).unwrap_or('\u{FFFD}'),
        };
        return Some(c.to_string());
    }
    let c = match name {
        "amp" | "AMP" => '&',
        "lt" | "LT" => '<',
        "gt" | "GT" => '>',
        "quot" | "QUOT" => '"',
        "apos" => '\'',
        "nbsp" => '\u{00A0}',
        "ensp" => '\u{2002}',
        "emsp" => '\u{2003}',
        "thinsp" => '\u{2009}',
        "shy" => '\u{00AD}',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "hellip" => '…',
        "mdash" => '—',
        "ndash" => '–',
        "lsquo" => '‘',
        "rsquo" => '’',
        "sbquo" => '‚',
        "ldquo" => '“',
        "rdquo" => '”',
        "bdquo" => '„',
        "laquo" => '«',
        "raquo" => '»',
        "bull" => '•',
        "middot" => '·',
        "deg" => '°',
        "plusmn" => '±',
        "times" => '×',
        "divide" => '÷',
        "frac12" => '½',
        "frac14" => '¼',
        "frac34" => '¾',
        "sect" => '§',
        "para" => '¶',
        "euro" => '€',
        "pound" => '£',
        "yen" => '¥',
        "cent" => '¢',
        "dagger" => '†',
        "Dagger" => '‡',
        "larr" => '←',
        "rarr" => '→',
        "uarr" => '↑',
        "darr" => '↓',
        "harr" => '↔',
        "le" => '≤',
        "ge" => '≥',
        "ne" => '≠',
        "infin" => '∞',
        "check" => '✓',
        "iexcl" => '¡',
        "iquest" => '¿',
        "szlig" => 'ß',
        "auml" => 'ä',
        "ouml" => 'ö',
        "uuml" => 'ü',
        "Auml" => 'Ä',
        "Ouml" => 'Ö',
        "Uuml" => 'Ü',
        "eacute" => 'é',
        "egrave" => 'è',
        "ecirc" => 'ê',
        "Eacute" => 'É',
        "aacute" => 'á',
        "agrave" => 'à',
        "acirc" => 'â',
        "iacute" => 'í',
        "oacute" => 'ó',
        "uacute" => 'ú',
        "ntilde" => 'ñ',
        "Ntilde" => 'Ñ',
        "ccedil" => 'ç',
        "Ccedil" => 'Ç',
        "aring" => 'å',
        "Aring" => 'Å',
        "oslash" => 'ø',
        "Oslash" => 'Ø',
        "aelig" => 'æ',
        "AElig" => 'Æ',
        "alpha" => 'α',
        "beta" => 'β',
        "gamma" => 'γ',
        "delta" => 'δ',
        "pi" => 'π',
        "sigma" => 'σ',
        "mu" => 'μ',
        "Omega" => 'Ω',
        "omega" => 'ω',
        "zwj" => '\u{200D}',
        "zwnj" => '\u{200C}',
        _ => return None,
    };
    Some(c.to_string())
}

/// Replace entity references in `s`.
pub fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(k) = rest.find('&') {
        out.push_str(&rest[..k]);
        let after = &rest[k + 1..];
        // An entity name is short; looking further would rescan the whole text for every stray `&`.
        let mut cut = after.len().min(33);
        while !after.is_char_boundary(cut) {
            cut -= 1;
        }
        let end = after.get(..cut).and_then(|w| w.find(';'));
        match end.and_then(|e| decode_entity(&after[..e]).map(|t| (t, e))) {
            Some((t, e)) => {
                out.push_str(&t);
                rest = &after[e + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Decode HTML bytes: BOM, then a `charset` in the first 2 KB, else UTF-8 with a Windows-1252
/// fallback.
pub fn decode(b: &[u8]) -> String {
    if b.starts_with(&[0xFF, 0xFE]) || b.starts_with(&[0xFE, 0xFF]) || b.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return crate::txt::decode(b);
    }
    let head = String::from_utf8_lossy(b.get(..b.len().min(2048)).unwrap_or(b)).to_ascii_lowercase();
    let latin = head.contains("charset=windows-1252") || head.contains("charset=iso-8859-1") || head.contains("charset=\"windows-1252\"");
    if !latin && let Ok(s) = std::str::from_utf8(b) {
        return s.to_string();
    }
    crate::txt::decode(b)
}

// ---------------------------------------------------------------------------------------------
// Tokenizer

#[derive(Debug)]
enum Tok {
    Text(String),
    Start { name: String, attrs: Vec<(String, String)>, self_close: bool },
    End(String),
}

struct Lexer<'a> {
    s: &'a str,
    pos: usize,
}

impl Lexer<'_> {
    fn rest(&self) -> &str {
        self.s.get(self.pos..).unwrap_or("")
    }

    /// Skip past the next occurrence of `pat` (ASCII case-insensitive), or to the end.
    fn skip_past(&mut self, pat: &str) -> usize {
        let start = self.pos;
        let hay = self.rest().as_bytes();
        let p = pat.as_bytes();
        let found = hay.windows(p.len().max(1)).position(|w| w.eq_ignore_ascii_case(p));
        match found {
            Some(k) => self.pos += k + p.len(),
            None => self.pos = self.s.len(),
        }
        found.map(|k| start + k).unwrap_or(self.s.len())
    }

    fn next(&mut self) -> Option<Tok> {
        let rest = self.rest();
        if rest.is_empty() {
            return None;
        }
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            let t = unescape(&rest[..end]);
            self.pos += end;
            return Some(Tok::Text(t));
        }
        let b = rest.as_bytes();
        if rest.starts_with("<!--") {
            self.pos += 4;
            self.skip_past("-->");
            return Some(Tok::Text(String::new()));
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            self.skip_past(">");
            return Some(Tok::Text(String::new()));
        }
        if rest.starts_with("</") {
            let name: String = rest
                .strip_prefix("</")
                .unwrap_or("")
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == ':' || *c == '-')
                .map(|c| c.to_ascii_lowercase())
                .collect();
            if name.is_empty() {
                self.pos += 2;
                return Some(Tok::Text("</".into()));
            }
            self.skip_past(">");
            return Some(Tok::End(name));
        }
        if !b.get(1).is_some_and(|c| c.is_ascii_alphabetic()) {
            self.pos += 1;
            return Some(Tok::Text("<".into()));
        }
        // Start tag.
        let name: String =
            rest[1..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == ':' || *c == '-').map(|c| c.to_ascii_lowercase()).collect();
        let mut i = 1 + name.len();
        let mut attrs = Vec::new();
        let mut self_close = false;
        loop {
            while b.get(i).is_some_and(|c| c.is_ascii_whitespace()) {
                i += 1;
            }
            match b.get(i) {
                None => break,
                Some(b'>') => {
                    i += 1;
                    break;
                }
                Some(b'/') => {
                    if b.get(i + 1) == Some(&b'>') {
                        self_close = true;
                        i += 2;
                        break;
                    }
                    i += 1;
                    continue;
                }
                _ => {}
            }
            let a0 = i;
            while b.get(i).is_some_and(|c| !c.is_ascii_whitespace() && !matches!(c, b'=' | b'>' | b'/')) {
                i += 1;
            }
            let an = rest.get(a0..i).unwrap_or("").to_ascii_lowercase();
            if an.is_empty() {
                i += 1;
                continue;
            }
            while b.get(i).is_some_and(|c| c.is_ascii_whitespace()) {
                i += 1;
            }
            let mut val = String::new();
            if b.get(i) == Some(&b'=') {
                i += 1;
                while b.get(i).is_some_and(|c| c.is_ascii_whitespace()) {
                    i += 1;
                }
                match b.get(i) {
                    Some(&q) if q == b'"' || q == b'\'' => {
                        let v0 = i + 1;
                        let e = rest.get(v0..).and_then(|r| r.find(q as char)).map(|k| v0 + k).unwrap_or(rest.len());
                        val = unescape(rest.get(v0..e).unwrap_or(""));
                        i = e + 1;
                    }
                    _ => {
                        let v0 = i;
                        while b.get(i).is_some_and(|c| !c.is_ascii_whitespace() && *c != b'>') {
                            i += 1;
                        }
                        val = unescape(rest.get(v0..i).unwrap_or(""));
                    }
                }
            }
            attrs.push((an, val));
        }
        self.pos += i.min(rest.len());
        Some(Tok::Start { name, attrs, self_close })
    }
}

// ---------------------------------------------------------------------------------------------
// The page's stylesheet (WHIQ item 68)
//
// The rules of a page's `<style>` elements apply to its elements before their own `style`, as a browser and Word apply them:
// type, class, id and universal selectors, joined by descendant and child combinators, the more specific rule over the less
// and the later over the earlier. A rule this reader cannot judge (an attribute selector, a pseudo-class, a sibling
// combinator) is not applied, nor are the rules inside an @-block (@media, @page, @font-face …).

/// An element as selectors see it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Tag {
    name: String,
    classes: Vec<String>,
    id: Option<String>,
}

impl Tag {
    fn of(name: &str, attrs: &[(String, String)]) -> Tag {
        Tag {
            name: name.to_string(),
            classes: attr(attrs, "class").map(|c| c.split_whitespace().map(str::to_string).collect()).unwrap_or_default(),
            id: attr(attrs, "id").map(|i| i.trim().to_string()).filter(|i| !i.is_empty()),
        }
    }
}

/// One compound selector (`td.n`, `#total`, `*`).
#[derive(Clone, Debug, Default, PartialEq)]
struct Compound {
    tag: Option<String>,
    classes: Vec<String>,
    id: Option<String>,
}

impl Compound {
    fn matches(&self, t: &Tag) -> bool {
        self.tag.as_ref().is_none_or(|n| *n == t.name)
            && self.id.as_ref().is_none_or(|i| t.id.as_ref() == Some(i))
            && self.classes.iter().all(|c| t.classes.contains(c))
    }
}

/// A selector, its subject first; each later step is joined to the one before it by a child (`>`) or descendant combinator.
#[derive(Clone, Debug, PartialEq)]
struct Selector {
    steps: Vec<(Compound, bool)>,
    /// (ids, classes, types)
    spec: (u32, u32, u32),
}

#[derive(Clone, Debug, PartialEq)]
struct Rule {
    sel: Selector,
    order: usize,
    decls: String,
}

/// The rules of a page's stylesheets.
#[derive(Clone, Debug, Default)]
struct Css {
    rules: Vec<Rule>,
}

fn ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '-' || c == '_' || !c.is_ascii()
}

/// Parse one selector; `None` for one this reader cannot judge.
fn parse_selector(text: &str) -> Option<Selector> {
    let mut steps: Vec<(Compound, bool)> = Vec::new();
    let mut cur = Compound::default();
    let mut started = false;
    let mut child = false;
    let mut chars = text.trim().chars().peekable();
    let ident = |chars: &mut std::iter::Peekable<std::str::Chars>| {
        let mut out = String::new();
        while let Some(&c) = chars.peek() {
            if !ident_char(c) {
                break;
            }
            out.push(c);
            chars.next();
        }
        out
    };
    fn push(cur: &mut Compound, started: &mut bool, child: &mut bool, steps: &mut Vec<(Compound, bool)>) {
        if *started {
            steps.push((std::mem::take(cur), *child));
            *started = false;
            *child = false;
        }
    }
    while let Some(&c) = chars.peek() {
        match c {
            c if c.is_whitespace() => {
                chars.next();
                push(&mut cur, &mut started, &mut child, &mut steps);
            }
            '>' => {
                chars.next();
                push(&mut cur, &mut started, &mut child, &mut steps);
                if steps.is_empty() {
                    return None;
                }
                child = true;
            }
            '*' => {
                chars.next();
                started = true;
            }
            '.' | '#' => {
                chars.next();
                let n = ident(&mut chars);
                if n.is_empty() {
                    return None;
                }
                if c == '.' {
                    cur.classes.push(n);
                } else {
                    cur.id = Some(n);
                }
                started = true;
            }
            c if ident_char(c) => {
                if started {
                    return None;
                }
                cur.tag = Some(ident(&mut chars).to_ascii_lowercase());
                started = true;
            }
            // attribute selectors, pseudo-classes and -elements, sibling combinators
            _ => return None,
        }
    }
    push(&mut cur, &mut started, &mut child, &mut steps);
    if steps.is_empty() || child {
        return None;
    }
    // Each step's flag says it is a child (`>`) of the step written before it; read from the subject out, that is the step
    // after it in `out`.
    let out: Vec<(Compound, bool)> = steps.into_iter().rev().collect();
    let spec =
        out.iter().fold((0, 0, 0), |(a, b, c), (s, _)| (a + u32::from(s.id.is_some()), b + s.classes.len() as u32, c + u32::from(s.tag.is_some())));
    Some(Selector { steps: out, spec })
}

impl Selector {
    /// Does this selector match `el` among its open ancestors (outermost first)?
    fn matches(&self, el: &Tag, ancestors: &[Tag]) -> bool {
        let Some((subject, child)) = self.steps.first() else { return false };
        subject.matches(el) && Self::up(&self.steps[1..], *child, ancestors)
    }

    /// Match `steps` (the next first) among `ancestors`, the first step joined to the element below by `child`.
    fn up(steps: &[(Compound, bool)], child: bool, ancestors: &[Tag]) -> bool {
        let Some((step, next_child)) = steps.first() else { return true };
        if child {
            return ancestors.split_last().is_some_and(|(p, rest)| step.matches(p) && Self::up(&steps[1..], *next_child, rest));
        }
        (0..ancestors.len()).rev().any(|i| step.matches(&ancestors[i]) && Self::up(&steps[1..], *next_child, &ancestors[..i]))
    }
}

/// Remove `/* … */` comments.
fn strip_css_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("/*") {
        out.push_str(&rest[..i]);
        match rest[i + 2..].find("*/") {
            Some(j) => rest = &rest[i + 2 + j + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

impl Css {
    /// Add a stylesheet's rules.
    fn add(&mut self, sheet: &str) {
        let text = strip_css_comments(sheet);
        let text = text.trim().trim_start_matches("<!--").trim_end_matches("-->");
        let mut i = 0usize;
        while i < text.len() {
            // an at-rule without a block (`@charset "utf-8";`, `@import url(x.css);`) ends at its `;`
            let rest = text[i..].trim_start();
            i = text.len() - rest.len();
            if rest.starts_with('@') {
                let (semi, brace) = (unquoted(text, i, b';'), unquoted(text, i, b'{'));
                if let Some(s) = semi.filter(|s| brace.is_none_or(|b| *s < b)) {
                    i = s + 1;
                    continue;
                }
            }
            let Some(open) = unquoted(text, i, b'{') else { break };
            let prelude = text[i..open].trim();
            // the block's end, nested blocks counted (an @media block holds rules), braces in quoted strings not
            let close = block_end(text, open);
            let body = text.get(open + 1..close).unwrap_or("");
            if !prelude.starts_with('@') {
                for sel in prelude.split(',') {
                    if let Some(sel) = parse_selector(sel) {
                        let order = self.rules.len();
                        self.rules.push(Rule { sel, order, decls: body.to_string() });
                    }
                }
            }
            i = close + 1;
        }
    }

    /// The declarations that apply to `el`, least specific first: (normal, `!important`).
    fn decls_for(&self, el: &Tag, ancestors: &[Tag]) -> (String, String) {
        let mut hits: Vec<&Rule> = self.rules.iter().filter(|r| r.sel.matches(el, ancestors)).collect();
        hits.sort_by_key(|r| (r.sel.spec, r.order));
        let (mut normal, mut important) = (Vec::new(), Vec::new());
        for r in hits {
            let (n, i) = by_weight(&r.decls);
            normal.extend(n);
            important.extend(i);
        }
        (normal.join(";"), important.join(";"))
    }
}

/// The next `want` in `text` from `from` that is not inside a quoted string.
fn unquoted(text: &str, from: usize, want: u8) -> Option<usize> {
    let b = text.as_bytes();
    let (mut i, mut quote) = (from, None::<u8>);
    while i < b.len() {
        let c = b[i];
        match quote {
            Some(_) if c == b'\\' => i += 1,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == b'"' || c == b'\'' => quote = Some(c),
            None if c == want => return Some(i),
            None => {}
        }
        i += 1;
    }
    None
}

/// The `}` that closes the block opened at `open`.
fn block_end(text: &str, open: usize) -> usize {
    let mut depth = 0usize;
    let mut i = open;
    loop {
        match [unquoted(text, i, b'{'), unquoted(text, i, b'}')] {
            [Some(o), Some(c)] if o < c => {
                depth += 1;
                i = o + 1;
            }
            [_, Some(c)] => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return c;
                }
                i = c + 1;
            }
            _ => return text.len(),
        }
    }
}

/// `css`'s declarations split by `!important`: (normal, important).
fn by_weight(css: &str) -> (Vec<&str>, Vec<&str>) {
    css.split(';').filter(|d| !d.trim().is_empty()).partition(|d| !d.trim_end().to_ascii_lowercase().ends_with("!important"))
}

/// The declarations of `css` without the ones named `skip`.
fn without(css: &str, skip: &[&str]) -> String {
    css.split(';')
        .filter(|d| d.split_once(':').is_none_or(|(k, _)| !skip.contains(&k.trim().to_ascii_lowercase().as_str())))
        .collect::<Vec<_>>()
        .join(";")
}

/// A CSS border width (`1px`, `.5pt`, `thin`) in points.
fn border_width_pt(v: &str) -> Option<f32> {
    match v.to_ascii_lowercase().as_str() {
        "thin" => Some(0.75),
        "medium" => Some(2.25),
        "thick" => Some(3.75),
        x if x.ends_with('%') || x.ends_with("em") => None,
        x => css_len_pt(x),
    }
}

/// A CSS border style name as Word's.
fn css_border_style(t: &str) -> Option<Option<wordcraft_doc::props::BorderStyle>> {
    use wordcraft_doc::props::BorderStyle;
    Some(match t {
        "none" | "hidden" => None,
        "solid" | "groove" | "ridge" | "inset" | "outset" => Some(BorderStyle::Single),
        "dashed" => Some(BorderStyle::Dashed),
        "dotted" => Some(BorderStyle::Dotted),
        "double" => Some(BorderStyle::Double),
        _ => return None,
    })
}

/// One side of a cell's border as its CSS declares it.
#[derive(Clone, Copy, Default)]
struct BorderSide {
    declared: bool,
    style: Option<Option<wordcraft_doc::props::BorderStyle>>,
    width: Option<f32>,
    color: Option<wordcraft_doc::Rgb>,
}

/// CSS's one-to-four values (top, right, bottom, left).
fn four<T: Clone>(v: &[T]) -> Option<[T; 4]> {
    Some(match v {
        [a] => [a.clone(), a.clone(), a.clone(), a.clone()],
        [a, b] => [a.clone(), b.clone(), a.clone(), b.clone()],
        [a, b, c] => [a.clone(), b.clone(), c.clone(), b.clone()],
        [a, b, c, d] => [a.clone(), b.clone(), c.clone(), d.clone()],
        _ => return None,
    })
}

/// A cell's own borders from its CSS — the `border` shorthands and the `border-width`, `border-style` and `border-color`
/// longhands, a later declaration over an earlier one — when it sets any. A side whose style is none (or not given: CSS draws
/// no border without a style) is an explicit no border.
fn css_cell_borders(css: &str) -> Option<wordcraft_doc::props::Borders> {
    use wordcraft_doc::props::{Border, BorderStyle, Borders};
    let mut sides = [BorderSide::default(); 4]; // top, right, bottom, left
    let side_of = |s: &str| match s {
        "top" => Some(0),
        "right" => Some(1),
        "bottom" => Some(2),
        "left" => Some(3),
        _ => None,
    };
    for decl in css.split(';') {
        let Some((k, v)) = decl.split_once(':') else { continue };
        let v = v.trim().trim_end_matches("!important").trim();
        let k = k.trim().to_ascii_lowercase();
        let Some(rest) = k.strip_prefix("border") else { continue };
        let toks: Vec<&str> = v.split_whitespace().collect();
        let (which, prop): (Vec<usize>, &str) = match rest.trim_start_matches('-').split_once('-') {
            None if rest.is_empty() => ((0..4).collect(), ""),
            None => match side_of(rest.trim_start_matches('-')) {
                Some(i) => (vec![i], ""),
                None => ((0..4).collect(), rest.trim_start_matches('-')),
            },
            Some((side, prop)) => match side_of(side) {
                Some(i) => (vec![i], prop),
                None => continue,
            },
        };
        match prop {
            // a shorthand sets all three, what it leaves out at its initial value
            "" => {
                let mut side = BorderSide { declared: true, ..Default::default() };
                for tok in &toks {
                    let t = tok.to_ascii_lowercase();
                    if let Some(st) = css_border_style(&t) {
                        side.style = Some(st);
                    } else if let Some(w) = border_width_pt(&t) {
                        side.width = Some(w);
                    } else if let Some(c) = parse_color(tok) {
                        side.color = Some(c);
                    }
                }
                for i in which {
                    sides[i] = side;
                }
            }
            "style" | "width" | "color" => {
                let set = |s: &mut BorderSide, tok: &str| {
                    let t = tok.to_ascii_lowercase();
                    s.declared = true;
                    match prop {
                        "style" => s.style = css_border_style(&t).or(s.style),
                        "width" => s.width = border_width_pt(&t).or(s.width),
                        _ => s.color = parse_color(tok).or(s.color),
                    }
                };
                if which.len() == 1 {
                    if let Some(tok) = toks.first() {
                        set(&mut sides[which[0]], tok);
                    }
                } else if let Some(vals) = four(&toks) {
                    for (i, tok) in vals.iter().enumerate() {
                        set(&mut sides[i], tok);
                    }
                }
            }
            _ => {}
        }
    }
    if !sides.iter().any(|s| s.declared) {
        return None;
    }
    let border = |s: &BorderSide| -> Option<Border> {
        if !s.declared {
            return None;
        }
        let width = s.width.unwrap_or(2.25);
        Some(match s.style.flatten() {
            Some(style) if width > 0.0 => Border { style, width: width.min(wordcraft_doc::MAX_LINE_WIDTH), color: s.color, space: 0.0 },
            _ => Border { style: BorderStyle::None, width: 0.0, color: None, space: 0.0 },
        })
    };
    Some(Borders { top: border(&sides[0]), right: border(&sides[1]), bottom: border(&sides[2]), left: border(&sides[3]), ..Default::default() })
}

/// A column's or cell's width in points: its CSS `width` (an absolute length), else its `width` attribute (pixels). A
/// percentage or `auto` gives none.
fn width_pt(attrs: &[(String, String)], css: &str) -> Option<f32> {
    let from_css = css
        .split(';')
        .filter_map(|d| d.split_once(':'))
        .filter(|(k, _)| k.trim().eq_ignore_ascii_case("width"))
        .last()
        .map(|(_, v)| v.trim().to_string());
    let len = |v: &str| {
        let v = v.trim().to_ascii_lowercase();
        if v.is_empty() || v.ends_with('%') || v.ends_with("em") || v == "auto" { None } else { css_len_pt(&v).filter(|w| w.is_finite() && *w > 0.0) }
    };
    match from_css {
        Some(v) => len(&v),
        None => attr(attrs, "width").and_then(len),
    }
}

// ---------------------------------------------------------------------------------------------
// Builder

#[derive(Clone, Copy, PartialEq, Debug)]
enum ElKind {
    Inline,
    Block,
    Heading(u8),
    Quote,
    Pre,
    List(bool),
    Li,
    Table,
    Tr,
    Cell,
    Head,
}

#[derive(Clone, Debug)]
struct El {
    name: String,
    kind: ElKind,
    fmt: Fmt,
    align: Option<Align>,
    preserve: bool,
    page_break: bool,
    /// Li: a paragraph of this item was already emitted.
    used: bool,
    /// Its name, classes and id, as the stylesheet's selectors see it (WHIQ item 68).
    tag: Tag,
}

struct TableB {
    rows: Vec<Vec<Cell>>,
    row: Option<Vec<Cell>>,
    /// The table or one of its cells asks for borders.
    bordered: bool,
    /// WHIQ (item 68): the widths its `<col>` elements give, one per grid column (`None`: not given).
    cols: Vec<Option<f32>>,
    /// The widths its first row's cells give, one per grid column (`None`: not given, or a merged cell's).
    first: Vec<Option<f32>>,
    /// Its own width: points, or a percentage of the text width.
    width: Option<f32>,
    width_pct: Option<f32>,
}

/// Whether an element's `border` attribute or its CSS (the stylesheet's rules for it and its `style`) declares a visible border.
fn declares_border(attrs: &[(String, String)], css: &str, is_table: bool) -> bool {
    if is_table && attr(attrs, "border").is_some_and(|b| b.trim().parse::<u32>().map(|n| n > 0).unwrap_or(b.trim().is_empty())) {
        return true;
    }
    css.split(';').any(|decl| {
        let Some((name, value)) = decl.split_once(':') else { return false };
        let name = name.trim().to_ascii_lowercase();
        if !matches!(name.as_str(), "border" | "border-top" | "border-right" | "border-bottom" | "border-left") {
            return false;
        }
        let value = value.trim().to_ascii_lowercase();
        !value.is_empty() && !value.split_whitespace().any(|tok| matches!(tok, "none" | "hidden" | "0" | "0px" | "0pt"))
    })
}

/// Loads the bytes of an image an `img` names by a source other than a `data:` URI (a path
/// relative to the HTML file). `None` when it can't be found. A picture used more than once can
/// share one buffer.
pub type ImageLoader<'a> = &'a dyn Fn(&str) -> Option<Arc<Vec<u8>>>;

struct Builder<'r> {
    images: ImageLoader<'r>,
    containers: Vec<Vec<FBlock>>,
    cells: Vec<Cell>,
    tables: Vec<TableB>,
    stack: Vec<El>,
    para: Option<Para>,
    /// The current paragraph continues a list item (joins the previous paragraph).
    para_cont: bool,
    /// Whether the current paragraph's first / last text was read with preserved white space
    /// (CSS `white-space: pre…`): those edge spaces are kept when the paragraph ends.
    pre_lead: Option<bool>,
    pre_tail: bool,
    meta: Meta,
    title: Option<String>,
    /// The page's stylesheet (WHIQ item 68).
    css: Css,
}

fn is_void(n: &str) -> bool {
    matches!(
        n,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
            | "basefont"
            | "frame"
    )
}

fn block_kind(n: &str) -> Option<ElKind> {
    Some(match n {
        "p" | "div" | "section" | "article" | "header" | "footer" | "main" | "nav" | "aside" | "figure" | "figcaption" | "address" | "dl" | "dt"
        | "dd" | "center" | "form" | "fieldset" | "body" | "html" | "caption" | "thead" | "tbody" | "tfoot" | "details" | "summary" | "legend"
        | "hgroup" => ElKind::Block,
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => ElKind::Heading(n.get(1..2).and_then(|d| d.parse().ok()).unwrap_or(1)),
        "blockquote" => ElKind::Quote,
        "pre" | "listing" | "xmp" | "plaintext" => ElKind::Pre,
        "ul" | "menu" | "dir" => ElKind::List(false),
        "ol" => ElKind::List(true),
        "li" => ElKind::Li,
        "table" => ElKind::Table,
        "tr" => ElKind::Tr,
        "td" | "th" => ElKind::Cell,
        "head" => ElKind::Head,
        _ => return None,
    })
}

/// Closes an open `p` (HTML's "close a p element" on block starts).
fn closes_p(n: &str) -> bool {
    matches!(
        n,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "div"
            | "dl"
            | "fieldset"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "ul"
            | "figure"
            | "center"
            | "dd"
            | "dt"
            | "li"
    )
}

fn css_len_pt(v: &str) -> Option<f32> {
    let v = v.trim().to_ascii_lowercase();
    let num = |s: &str| s.trim().parse::<f32>().ok().filter(|x| x.is_finite());
    if let Some(x) = v.strip_suffix("pt") {
        num(x)
    } else if let Some(x) = v.strip_suffix("px") {
        num(x).map(|p| p * 0.75)
    } else if let Some(x) = v.strip_suffix("rem").or_else(|| v.strip_suffix("em")) {
        num(x).map(|p| p * 12.0)
    } else if let Some(x) = v.strip_suffix("in") {
        num(x).map(|p| p * 72.0)
    } else if let Some(x) = v.strip_suffix("cm") {
        num(x).map(|p| p * 72.0 / 2.54)
    } else if let Some(x) = v.strip_suffix("mm") {
        num(x).map(|p| p * 72.0 / 25.4)
    } else if let Some(x) = v.strip_suffix('%') {
        num(x).map(|p| p * 0.12)
    } else {
        match v.as_str() {
            "xx-small" => Some(7.0),
            "x-small" => Some(7.5),
            "small" => Some(10.0),
            "medium" => Some(12.0),
            "large" => Some(13.5),
            "x-large" => Some(18.0),
            "xx-large" => Some(24.0),
            _ => num(&v).map(|p| p * 0.75),
        }
    }
}

/// Apply a `style` attribute to formatting / block properties.
fn apply_style(css: &str, f: &mut Fmt, align: &mut Option<Align>, preserve: &mut bool, page_break: &mut bool) {
    for decl in css.split(';') {
        let Some((k, v)) = decl.split_once(':') else { continue };
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim().trim_end_matches("!important").trim();
        let lv = v.to_ascii_lowercase();
        match k.as_str() {
            "font-weight" => f.bold = lv.starts_with("bold") || lv.parse::<u32>().is_ok_and(|w| w >= 600),
            "font-style" => f.italic = lv == "italic" || lv == "oblique",
            "text-decoration" | "text-decoration-line" => {
                if lv.contains("none") {
                    f.underline = false;
                    f.strike = false;
                }
                if lv.contains("underline") {
                    f.underline = true;
                }
                if lv.contains("line-through") {
                    f.strike = true;
                }
            }
            "color" => {
                if let Some(c) = parse_color(v) {
                    f.color = Some(c);
                }
            }
            "background-color" | "background" => {
                if let Some(c) = v.split_whitespace().find_map(parse_color) {
                    f.background = Some(c);
                }
            }
            "font-size" => {
                if let Some(p) = css_len_pt(v).filter(|p| *p >= 1.0 && *p <= 1638.0) {
                    f.size = Some(p);
                }
            }
            "font-family" => font_family(v, f),
            // WHIQ (item 68): the shorthand, `[style] [weight] size[/line-height] family`; what it leaves out is normal
            "font" => {
                let toks: Vec<&str> = v.split_whitespace().collect();
                let is_size = |t: &str| {
                    let t = t.split('/').next().unwrap_or("").to_ascii_lowercase();
                    ["pt", "px", "em", "rem", "%", "in", "cm", "mm"].iter().any(|u| t.ends_with(u))
                        || matches!(t.as_str(), "xx-small" | "x-small" | "small" | "medium" | "large" | "x-large" | "xx-large")
                };
                if let Some(at) = toks.iter().position(|t| is_size(t)) {
                    let lead: Vec<String> = toks[..at].iter().map(|t| t.to_ascii_lowercase()).collect();
                    f.italic = lead.iter().any(|t| t == "italic" || t == "oblique");
                    f.bold = lead.iter().any(|t| t.starts_with("bold") || t.parse::<u32>().is_ok_and(|w| w >= 600));
                    if let Some(p) = css_len_pt(toks[at].split('/').next().unwrap_or("")).filter(|p| *p >= 1.0 && *p <= 1638.0) {
                        f.size = Some(p);
                    }
                    font_family(&toks[at + 1..].join(" "), f);
                }
            }
            "vertical-align" => {
                f.sup = lv == "super";
                f.sub = lv == "sub";
            }
            "text-align" => {
                *align = match lv.as_str() {
                    "center" => Some(Align::Center),
                    "right" | "end" => Some(Align::Right),
                    "justify" => Some(Align::Justify),
                    "left" | "start" => Some(Align::Left),
                    _ => *align,
                }
            }
            "white-space" => *preserve = lv.starts_with("pre"),
            "page-break-before" | "break-before" => *page_break = lv == "always" || lv == "page",
            _ => {}
        }
    }
}

/// A CSS font family list: its first family (a monospaced one is code).
fn font_family(v: &str, f: &mut Fmt) {
    let fam = v.split(',').next().unwrap_or("").trim().trim_matches(['"', '\'']).to_string();
    if model::is_mono(&fam) || fam.eq_ignore_ascii_case("monospace") {
        f.code = true;
    } else if !fam.is_empty() && !matches!(fam.to_ascii_lowercase().as_str(), "serif" | "sans-serif" | "inherit" | "initial") {
        f.font = Some(fam);
    }
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

impl<'r> Builder<'r> {
    fn new(images: ImageLoader<'r>) -> Builder<'r> {
        Builder {
            images,
            containers: vec![Vec::new()],
            cells: Vec::new(),
            tables: Vec::new(),
            stack: Vec::new(),
            para: None,
            para_cont: false,
            pre_lead: None,
            pre_tail: false,
            meta: Meta::default(),
            title: None,
            css: Css::default(),
        }
    }

    fn fmt(&self) -> Fmt {
        self.stack.last().map(|e| e.fmt.clone()).unwrap_or_default()
    }

    fn preserve(&self) -> bool {
        self.stack.last().is_some_and(|e| e.preserve)
    }

    fn in_head(&self) -> bool {
        self.stack.iter().any(|e| e.kind == ElKind::Head)
    }

    /// Paragraph context from the open elements (innermost first, up to the enclosing cell).
    fn start_para(&mut self) -> &mut Para {
        if self.para.is_none() {
            let mut p = Para::default();
            let mut list_level: Option<(bool, usize)> = None;
            let mut li_at: Option<usize> = None;
            let mut lists = 0usize;
            for (i, e) in self.stack.iter().enumerate().rev() {
                match e.kind {
                    ElKind::Cell => {
                        // CSS inherits `text-align` from the cell, its row, row group and table
                        // (#1381); the paragraph's own (found above) wins.
                        if p.align.is_none() {
                            p.align = self.stack.get(..=i).and_then(|outer| {
                                outer
                                    .iter()
                                    .rev()
                                    .take_while(|o| o.kind != ElKind::Table)
                                    .chain(outer.iter().rev().find(|o| o.kind == ElKind::Table))
                                    .find_map(|o| o.align)
                            });
                        }
                        break;
                    }
                    ElKind::Table => break,
                    ElKind::Heading(n) if p.kind == Kind::Normal => p.kind = Kind::Heading(n.clamp(1, 6)),
                    ElKind::Pre if p.kind == Kind::Normal => p.kind = Kind::Code,
                    ElKind::Quote if p.kind == Kind::Normal => p.kind = Kind::Quote,
                    ElKind::Li if li_at.is_none() => li_at = Some(i),
                    ElKind::List(o) => {
                        if list_level.is_none() {
                            list_level = Some((o, 0));
                        }
                        lists += 1;
                    }
                    _ => {}
                }
                if p.align.is_none() && e.align.is_some() && e.kind != ElKind::Inline {
                    p.align = e.align;
                }
            }
            if let (Some((o, _)), Some(li)) = (list_level, li_at) {
                p.list = Some(ListInfo { ordered: o, level: lists.saturating_sub(1).min(8) as u8 });
                self.para_cont = self.stack.get(li).is_some_and(|e| e.used);
                if let Some(e) = self.stack.get_mut(li) {
                    e.used = true;
                }
            } else {
                self.para_cont = false;
            }
            p.page_break = self.stack.iter().rev().take_while(|e| e.kind != ElKind::Cell).any(|e| e.page_break);
            self.para = Some(p);
        }
        self.para.get_or_insert_with(Para::default)
    }

    fn container(&mut self) -> &mut Vec<FBlock> {
        if self.containers.is_empty() {
            self.containers.push(Vec::new());
        }
        let n = self.containers.len() - 1;
        &mut self.containers[n]
    }

    fn flush(&mut self) {
        let Some(mut p) = self.para.take() else { return };
        let (pre_lead, pre_tail) = (self.pre_lead.take().unwrap_or(false), std::mem::take(&mut self.pre_tail));
        if p.kind != Kind::Code {
            // Preserved white space keeps its spaces and tabs at the edges; line breaks there
            // (source formatting) still go.
            const ALL: &[char] = &[' ', '\t', '\r', '\n'];
            const BREAKS: &[char] = &['\r', '\n'];
            p.trim_with(if pre_lead { BREAKS } else { ALL }, if pre_tail { BREAKS } else { ALL });
            if p.text().trim().is_empty() {
                // Only white space (indentation between blocks): nothing to keep.
                p.trim();
            }
        }
        if p.inlines.len() == 1 && p.text() == "\u{00A0}" {
            // `<p>&nbsp;</p>`: an empty paragraph on purpose.
            p.inlines.clear();
            self.para_cont = false;
            self.container().push(FBlock::Para(p));
            return;
        }
        if p.is_empty() && p.kind != Kind::Code && p.list.is_none() {
            // Whitespace-only text between blocks.
            return;
        }
        let cont = std::mem::take(&mut self.para_cont);
        let level = p.list.map(|l| l.level);
        let c = self.container();
        if cont
            && let Some(FBlock::Para(prev)) = c.last_mut()
            && prev.list.is_some()
            && prev.list.map(|l| l.level) == level
        {
            prev.push_text("\n", &Fmt::default());
            prev.inlines.extend(p.inlines);
            return;
        }
        c.push(FBlock::Para(p));
    }

    fn text(&mut self, t: &str) {
        if self.in_head() {
            if let Some(title) = &mut self.title {
                title.push_str(t);
            }
            return;
        }
        if t.is_empty() {
            return;
        }
        let inside_table_only = matches!(
            self.stack.iter().rev().find(|e| matches!(e.kind, ElKind::Table | ElKind::Tr | ElKind::Cell)).map(|e| e.kind),
            Some(ElKind::Table | ElKind::Tr)
        );
        if inside_table_only && t.trim().is_empty() {
            return;
        }
        let code = self.stack.iter().any(|e| e.kind == ElKind::Pre);
        let f = self.fmt();
        if code {
            let mut first = true;
            for line in t.split('\n') {
                if !first {
                    // A newline right after <pre> is ignored.
                    let empty_start = self.para.as_ref().is_none_or(|p| p.inlines.is_empty()) && self.pre_fresh();
                    if !empty_start {
                        self.start_para();
                        self.flush();
                    }
                }
                first = false;
                let line = line.trim_end_matches('\r');
                if !line.is_empty() {
                    self.start_para().push_text(line, &Fmt { code: false, ..f.clone() });
                    self.mark_pre_used();
                }
            }
            return;
        }
        if self.preserve() {
            self.note_edge(true);
            self.start_para().push_text(t, &f);
            return;
        }
        // Collapse whitespace.
        let mut s = String::with_capacity(t.len());
        let mut prev_space = self.para.as_ref().is_none_or(|p| match p.inlines.last() {
            Some(Inline::Text(x, _)) => x.ends_with([' ', '\n']),
            Some(_) => false,
            None => true,
        });
        for c in t.chars() {
            if matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{000C}') {
                if !prev_space {
                    s.push(' ');
                    prev_space = true;
                }
            } else {
                s.push(c);
                prev_space = false;
            }
        }
        if s.is_empty() {
            return;
        }
        self.note_edge(false);
        self.start_para().push_text(&s, &f);
    }

    /// Record whether text about to be added keeps its white space (see `pre_lead`).
    fn note_edge(&mut self, preserved: bool) {
        if self.para.as_ref().is_none_or(|p| p.inlines.is_empty()) {
            self.pre_lead = Some(preserved);
        }
        self.pre_tail = preserved;
    }

    fn pre_fresh(&self) -> bool {
        self.stack.iter().rev().find(|e| e.kind == ElKind::Pre).is_some_and(|e| !e.used)
    }

    fn mark_pre_used(&mut self) {
        if let Some(e) = self.stack.iter_mut().rev().find(|e| e.kind == ElKind::Pre) {
            e.used = true;
        }
    }

    /// Pop elements down to and including index `k`.
    fn pop_to(&mut self, k: usize) {
        while self.stack.len() > k {
            let Some(e) = self.stack.pop() else { break };
            self.close(&e);
        }
    }

    fn close(&mut self, e: &El) {
        if e.kind != ElKind::Inline {
            self.flush();
        }
        match e.kind {
            ElKind::Cell => {
                self.flush();
                let blocks = if self.containers.len() > 1 { self.containers.pop().unwrap_or_default() } else { Vec::new() };
                let mut cell = self.cells.pop().unwrap_or_default();
                cell.blocks = blocks;
                if let Some(t) = self.tables.last_mut() {
                    t.row.get_or_insert_with(Vec::new).push(cell);
                }
            }
            ElKind::Tr => {
                if let Some(t) = self.tables.last_mut()
                    && let Some(r) = t.row.take()
                {
                    t.rows.push(r);
                }
            }
            ElKind::Table => {
                if let Some(mut t) = self.tables.pop() {
                    if let Some(r) = t.row.take() {
                        t.rows.push(r);
                    }
                    let borderless = !t.bordered;
                    // A Word table holds 32,767 rows: the rows past them are left out, and said
                    let all: Vec<_> = t.rows.into_iter().filter(|r| !r.is_empty()).collect();
                    let max_rows = wordcraft_doc::table::MAX_ROWS;
                    if all.len() > max_rows {
                        wordcraft_doc::notes::note(format!(
                            "a table of {} rows is more than a Word table holds ({max_rows}): the rows past {max_rows} were left out",
                            all.len()
                        ));
                    }
                    let rows: Vec<_> = all.into_iter().take(max_rows).collect();
                    let mut ft = FTable { rows, widths: Vec::new(), borderless, auto: true, width: t.width, width_pct: t.width_pct };
                    if !ft.rows.is_empty() {
                        ft.insert_covered();
                        // WHIQ (item 68): the columns' widths when every column has one (from its `<col>`, else its first-row
                        // cell); with none or only some, the columns fit their contents, as Word imports a web page's table
                        let ncols = ft.cols();
                        let given = |w: &Vec<Option<f32>>| {
                            (w.len() == ncols && w.iter().all(Option::is_some)).then(|| w.iter().flatten().copied().collect::<Vec<f32>>())
                        };
                        ft.widths = given(&t.cols).or_else(|| given(&t.first)).unwrap_or_default();
                        ft.auto = ft.widths.is_empty();
                        self.container().push(FBlock::Table(ft));
                    }
                }
            }
            ElKind::Head => {}
            _ => {}
        }
    }

    /// Index of the innermost open element named `name`, not looking past a table boundary
    /// unless `cross_tables`.
    fn find_open(&self, pred: impl Fn(&El) -> bool, stop: impl Fn(&El) -> bool) -> Option<usize> {
        for (i, e) in self.stack.iter().enumerate().rev() {
            if pred(e) {
                return Some(i);
            }
            if stop(e) {
                return None;
            }
        }
        None
    }

    fn close_head_for_start(&mut self, name: &str) {
        // A body-content start tag implicitly ends an omitted </head>.
        if !matches!(
            name,
            "html" | "head" | "base" | "basefont" | "bgsound" | "link" | "meta" | "noframes" | "noscript" | "script" | "style" | "template" | "title"
        ) && let Some(k) = self.find_open(|e| e.kind == ElKind::Head, |_| false)
        {
            self.pop_to(k);
        }
    }

    fn start(&mut self, name: &str, attrs: &[(String, String)], self_close: bool) {
        // Head metadata.
        match name {
            "title" => {
                self.title = Some(String::new());
            }
            "meta" => {
                let n = attr(attrs, "name").unwrap_or("").to_ascii_lowercase();
                let c = attr(attrs, "content").unwrap_or("").to_string();
                match n.as_str() {
                    "author" => self.meta.author = c,
                    "description" => self.meta.description = c,
                    "keywords" => self.meta.keywords = c,
                    "subject" => self.meta.subject = c,
                    _ => {}
                }
                return;
            }
            _ => {}
        }
        let is_table_part = matches!(name, "tr" | "td" | "th");
        let in_table = self.tables.len() < model::MAX_DEPTH;
        // Implicit closes.
        if closes_p(name)
            && let Some(k) = self.find_open(|e| e.name == "p", |e| matches!(e.kind, ElKind::Cell | ElKind::Table | ElKind::Li | ElKind::Quote))
        {
            self.pop_to(k);
        }
        if matches!(name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6") && self.stack.last().is_some_and(|e| matches!(e.kind, ElKind::Heading(_))) {
            let k = self.stack.len() - 1;
            self.pop_to(k);
        }
        if name == "li"
            && let Some(k) = self.find_open(|e| e.kind == ElKind::Li, |e| matches!(e.kind, ElKind::List(_) | ElKind::Table | ElKind::Cell))
        {
            self.pop_to(k);
        }
        if matches!(name, "dt" | "dd")
            && let Some(k) =
                self.find_open(|e| e.name == "dt" || e.name == "dd", |e| matches!(e.kind, ElKind::Table | ElKind::Cell) || e.name == "dl")
        {
            self.pop_to(k);
        }
        if is_table_part && !self.tables.is_empty() {
            if matches!(name, "td" | "th")
                && let Some(k) = self.find_open(|e| e.kind == ElKind::Cell, |e| matches!(e.kind, ElKind::Table | ElKind::Tr))
            {
                self.pop_to(k);
            }
            if name == "tr"
                && let Some(k) = self.find_open(|e| matches!(e.kind, ElKind::Tr | ElKind::Cell), |e| e.kind == ElKind::Table)
            {
                // Pop to the outermost of cell/row inside the current table.
                let mut kk = k;
                while kk > 0 && self.stack.get(kk - 1).is_some_and(|e| matches!(e.kind, ElKind::Tr | ElKind::Cell)) {
                    kk -= 1;
                }
                self.pop_to(kk);
            }
        }
        if name == "a"
            && !self.in_head()
            && let Some(id) = attr(attrs, "id").or_else(|| attr(attrs, "name")).filter(|s| !s.is_empty())
        {
            self.start_para().inlines.push(Inline::Anchor(id.to_string()));
        }
        // Element-specific work.
        match name {
            "br" => {
                if self.stack.iter().any(|e| e.kind == ElKind::Pre) {
                    self.start_para();
                    self.flush();
                } else {
                    let f = self.fmt();
                    self.start_para().push_text("\n", &f);
                }
                return;
            }
            "hr" => {
                self.flush();
                self.container().push(FBlock::Para(Para::new(Kind::Rule)));
                return;
            }
            "img" => {
                let alt = attr(attrs, "alt").unwrap_or("").to_string();
                let dim = |k: &str| attr(attrs, k).and_then(|v| v.trim().trim_end_matches("px").trim().parse::<f32>().ok()).map(|p| p * 0.75);
                let mut w = dim("width");
                let mut h = dim("height");
                // Its border (CSS `outline` or `border`, "2.25pt solid #1f4e79"): the picture's outline (WHIQ item 72).
                let mut line: Option<(wordcraft_doc::Rgb, f32)> = None;
                if let Some(st) = attr(attrs, "style") {
                    for decl in st.split(';') {
                        if let Some((k, v)) = decl.split_once(':') {
                            match k.trim().to_ascii_lowercase().as_str() {
                                "width" => w = css_len_pt(v).or(w),
                                "height" => h = css_len_pt(v).or(h),
                                "outline" | "border" => {
                                    let parts: Vec<&str> = v.split_whitespace().collect();
                                    if !parts.iter().any(|p| matches!(p.to_ascii_lowercase().as_str(), "none" | "hidden"))
                                        && let Some(lw) = parts.iter().find_map(|p| css_len_pt(p))
                                    {
                                        let c = parts.iter().find_map(|p| model::parse_color(p)).unwrap_or(wordcraft_doc::Rgb::BLACK);
                                        line = Some((c, lw.clamp(0.0, wordcraft_doc::MAX_LINE_WIDTH)));
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
                let img = attr(attrs, "src")
                    .and_then(|src| if src.trim_start().starts_with("data:") { data_uri(src).map(Arc::new) } else { (self.images)(src.trim()) })
                    .and_then(|d| make_img(d, w, h, &alt))
                    .map(|mut im| {
                        im.line = line;
                        im
                    });
                let f = self.fmt();
                match img {
                    Some(im) => self.start_para().inlines.push(Inline::Image(im)),
                    None if !alt.is_empty() => self.start_para().push_text(&alt, &f),
                    None => {}
                }
                return;
            }
            _ => {}
        }
        // WHIQ (item 68): a table's column widths, as Word reads them from `<col width=…>` (Excel's web pages write them)
        if name == "colgroup"
            && let Some(span) = attr(attrs, "span").and_then(|v| v.trim().parse::<usize>().ok())
            && let Some(t) = self.tables.last_mut()
        {
            // a column group's own span (its <col> children, when it has them, give the widths instead)
            let w = width_pt(attrs, attr(attrs, "style").unwrap_or(""));
            t.cols.extend(std::iter::repeat_n(w, span.clamp(1, wordcraft_doc::table::MAX_COLS + 1)));
        }
        if name == "col" && !self.tables.is_empty() {
            let tag = Tag::of(name, attrs);
            let css = self.css_for(&tag, attrs, true);
            let w = width_pt(attrs, &css);
            let span = attr(attrs, "span").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, wordcraft_doc::table::MAX_COLS);
            if let Some(t) = self.tables.last_mut() {
                t.cols.extend(std::iter::repeat_n(w, span));
            }
            return;
        }
        if is_void(name) || self_close && block_kind(name).is_none() && !matches!(name, "a" | "span") {
            return;
        }
        if self.stack.len() >= MAX_STACK {
            wordcraft_doc::notes::note(format!(
                "the HTML nests elements more than {MAX_STACK} deep: the deeper elements were read as the text of the element around them"
            ));
            return;
        }
        let mut kind = block_kind(name).unwrap_or(ElKind::Inline);
        if matches!(kind, ElKind::Table | ElKind::Tr | ElKind::Cell) && !in_table {
            kind = ElKind::Block;
        }
        if matches!(kind, ElKind::Tr | ElKind::Cell) && self.tables.is_empty() {
            kind = ElKind::Block;
        }
        if kind != ElKind::Inline {
            self.flush();
        }
        let mut fmt = self.fmt();
        let mut align = None;
        let mut preserve = self.preserve();
        let mut page_break = false;
        match name {
            // A header cell is bold, as in browsers and Word, unless its own CSS says otherwise.
            "b" | "strong" | "th" => fmt.bold = true,
            "i" | "em" | "cite" | "var" | "dfn" | "address" => fmt.italic = true,
            "u" | "ins" => fmt.underline = true,
            "s" | "strike" | "del" => fmt.strike = true,
            "code" | "kbd" | "tt" | "samp" => fmt.code = true,
            "sup" => fmt.sup = true,
            "sub" => fmt.sub = true,
            "mark" => fmt.background = Some(wordcraft_doc::Rgb(255, 255, 0)),
            "font" => {
                if let Some(c) = attr(attrs, "color").and_then(parse_color) {
                    fmt.color = Some(c);
                }
                if let Some(face) = attr(attrs, "face") {
                    let fam = face.split(',').next().unwrap_or("").trim().to_string();
                    if model::is_mono(&fam) {
                        fmt.code = true;
                    } else if !fam.is_empty() {
                        fmt.font = Some(fam);
                    }
                }
                if let Some(sz) = attr(attrs, "size").and_then(|s| s.trim().parse::<i32>().ok()) {
                    fmt.size = Some([7.5, 10.0, 12.0, 13.5, 18.0, 24.0, 36.0].get((sz.clamp(1, 7) - 1) as usize).copied().unwrap_or(12.0));
                }
            }
            "a" => {
                if let Some(h) = attr(attrs, "href").filter(|h| wordcraft_doc::link::is_safe_href(h)) {
                    fmt.link = Some(h.trim().to_string());
                }
            }
            _ => {}
        }
        // `align` on a table is about where the table sits (not imported); it doesn't align the
        // text in its cells.
        if let Some(a) = attr(attrs, "align").filter(|_| kind != ElKind::Table) {
            align = match a.to_ascii_lowercase().as_str() {
                "center" | "middle" => Some(Align::Center),
                "right" => Some(Align::Right),
                "justify" => Some(Align::Justify),
                "left" => Some(Align::Left),
                _ => None,
            };
        }
        if name == "center" {
            align = Some(Align::Center);
        }
        // a row's or a table's `bgcolor` shades its cells (a cell's own is read with the cell), under any CSS background
        if matches!(name, "tr" | "table" | "thead" | "tbody" | "tfoot")
            && let Some(c) = attr(attrs, "bgcolor").and_then(parse_color)
        {
            fmt.background = Some(c);
        }
        // The stylesheet's rules for this element, then its own `style` (WHIQ item 68). A background from the stylesheet shades
        // a table, its rows and cells, or a run of text; on the page or a paragraph it is not a highlight of every word in it.
        let tag = Tag::of(name, attrs);
        let css = self.css_for(&tag, attrs, matches!(kind, ElKind::Table | ElKind::Tr | ElKind::Cell | ElKind::Inline));
        if !css.is_empty() {
            apply_style(&css, &mut fmt, &mut align, &mut preserve, &mut page_break);
        }
        if kind == ElKind::Pre {
            preserve = true;
        }
        match kind {
            ElKind::Table => {
                // its own width, as Word takes it: a percentage of the text width, or a length
                let stated = css
                    .split(';')
                    .filter_map(|d| d.split_once(':'))
                    .filter(|(k, _)| k.trim().eq_ignore_ascii_case("width"))
                    .last()
                    .map(|(_, v)| v.trim().trim_end_matches("!important").trim().to_string())
                    .or_else(|| attr(attrs, "width").map(str::to_string));
                let pct = stated
                    .as_deref()
                    .and_then(|v| v.trim().strip_suffix('%'))
                    .and_then(|v| v.trim().parse::<f32>().ok())
                    .filter(|p| p.is_finite() && *p > 0.0);
                let width = if pct.is_some() { None } else { width_pt(&[("width".into(), stated.unwrap_or_default())], "") };
                self.tables.push(TableB {
                    rows: Vec::new(),
                    row: None,
                    bordered: declares_border(attrs, &css, true),
                    cols: Vec::new(),
                    first: Vec::new(),
                    width,
                    width_pct: pct,
                })
            }
            ElKind::Tr => {
                if let Some(t) = self.tables.last_mut()
                    && let Some(r) = t.row.take()
                {
                    t.rows.push(r);
                }
            }
            ElKind::Cell => {
                let tb = self.find_open(|e| e.kind == ElKind::Tr, |e| e.kind == ElKind::Table).is_none();
                // (item 68) a cell's own borders are its own (they turned on every cell's grid lines)
                if tb && let Some(t) = self.tables.last_mut() {
                    // A cell without a row: start one.
                    if let Some(r) = t.row.take() {
                        t.rows.push(r);
                    }
                    t.row = Some(Vec::new());
                }
                let num = |k: &str| attr(attrs, k).and_then(|v| v.trim().parse::<u32>().ok()).map(|v| v.clamp(1, 63));
                let shading = attr(attrs, "bgcolor").and_then(parse_color).or(fmt.background);
                let colspan = num("colspan").unwrap_or(1);
                // The first row's cells give the columns' widths when no `<col>` does (a merged cell's are left to the others)
                if let Some(t) = self.tables.last_mut()
                    && t.rows.is_empty()
                {
                    let w = if colspan == 1 { width_pt(attrs, &css) } else { None };
                    t.first.extend(std::iter::repeat_n(w, colspan as usize));
                }
                self.cells.push(Cell {
                    blocks: Vec::new(),
                    colspan,
                    // WHIQ (item 68): as many rows as a Word table holds (it was cut at 1,000 without a word)
                    rowspan: attr(attrs, "rowspan")
                        .and_then(|v| v.trim().parse::<u32>().ok())
                        .map(|v| v.clamp(1, wordcraft_doc::table::MAX_ROWS as u32))
                        .unwrap_or(1),
                    covered: false,
                    header: name == "th",
                    shading,
                    borders: css_cell_borders(&css),
                });
                fmt.background = None;
                self.containers.push(Vec::new());
            }
            _ => {}
        }
        self.stack.push(El { name: name.to_string(), kind, fmt, align, preserve, page_break, used: false, tag });
    }

    /// The CSS that applies to an element about to open: the stylesheet's rules for it among the open elements, then its own
    /// `style`. `shades`: a background from the stylesheet is kept (see `start`).
    fn css_for(&self, tag: &Tag, attrs: &[(String, String)], shades: bool) -> String {
        let (sheet, sheet_important) = if self.css.rules.is_empty() {
            (String::new(), String::new())
        } else {
            // a row straight in a table sits in a `tbody`, as a browser reads it
            let mut ancestors: Vec<Tag> = Vec::with_capacity(self.stack.len() + 1);
            for e in &self.stack {
                if e.tag.name == "tr" && ancestors.last().is_some_and(|t| t.name == "table") {
                    ancestors.push(Tag { name: "tbody".into(), ..Tag::default() });
                }
                ancestors.push(e.tag.clone());
            }
            if tag.name == "tr" && ancestors.last().is_some_and(|t| t.name == "table") {
                ancestors.push(Tag { name: "tbody".into(), ..Tag::default() });
            }
            self.css.decls_for(tag, &ancestors)
        };
        let keep =
            |c: String| if shades && !matches!(tag.name.as_str(), "html" | "body") { c } else { without(&c, &["background", "background-color"]) };
        // the stylesheet, then the element's own style, then what either marks !important (the element's last)
        let (own, own_important) = by_weight(attr(attrs, "style").unwrap_or(""));
        [keep(sheet), own.join(";"), keep(sheet_important), own_important.join(";")]
            .into_iter()
            .filter(|c| !c.is_empty())
            .collect::<Vec<_>>()
            .join(";")
    }

    fn end(&mut self, name: &str) {
        if name == "title" {
            if let Some(t) = self.title.take() {
                self.meta.title = t.split_whitespace().collect::<Vec<_>>().join(" ");
            }
            return;
        }
        let crosses = matches!(name, "table");
        let target = if matches!(name, "td" | "th") {
            self.find_open(|e| e.kind == ElKind::Cell, |e| e.kind == ElKind::Table)
        } else if name == "tr" {
            self.find_open(|e| e.kind == ElKind::Tr, |e| e.kind == ElKind::Table)
        } else {
            self.find_open(|e| e.name == name, |e| !crosses && matches!(e.kind, ElKind::Table | ElKind::Cell))
        };
        if let Some(k) = target {
            self.pop_to(k);
        }
    }

    fn finish(mut self) -> Flow {
        self.pop_to(0);
        self.flush();
        // Unclosed cells: fold remaining containers into the body.
        while self.containers.len() > 1 {
            let c = self.containers.pop().unwrap_or_default();
            self.container().extend(c);
        }
        let blocks = self.containers.pop().unwrap_or_default();
        if let Some(t) = self.title.take() {
            self.meta.title = t;
        }
        Flow { blocks, meta: self.meta }
    }
}

/// Parse HTML text into the flow model.
pub fn parse(s: &str) -> Flow {
    parse_with(s, &|_| None)
}

/// [`parse`], loading pictures that aren't `data:` URIs through `images`.
pub fn parse_with(s: &str, images: ImageLoader) -> Flow {
    let mut lx = Lexer { s, pos: 0 };
    let mut b = Builder::new(images);
    let mut guard = 0usize;
    while let Some(t) = lx.next() {
        guard += 1;
        if guard > 50_000_000 {
            break;
        }
        match t {
            Tok::Text(t) => b.text(&t),
            Tok::Start { name, attrs, self_close } => {
                b.close_head_for_start(&name);
                if crate::mathml::local(&name) == "math" && !self_close {
                    let el = read_math(&mut lx, name, attrs);
                    if !b.in_head()
                        && let Some((linear, display)) = crate::mathml::read(&el)
                    {
                        b.start_para().inlines.push(Inline::Equation { linear, display });
                    }
                    continue;
                }
                if matches!(name.as_str(), "script" | "style" | "noscript" | "template" | "textarea") && !self_close {
                    let from = lx.pos;
                    let to = lx.skip_past(&format!("</{name}"));
                    // WHIQ (item 68): the page's stylesheet is read, not skipped
                    if name == "style" {
                        b.css.add(s.get(from..to).unwrap_or(""));
                    }
                    lx.skip_past(">");
                    continue;
                }
                b.start(&name, &attrs, self_close);
            }
            Tok::End(name) => b.end(&name),
        }
    }
    b.finish()
}

/// A `<math>` element (#816): its tokens up to the matching end tag, as a tree. Nesting and size
/// are bounded; an unclosed element ends with the input.
fn read_math(lx: &mut Lexer, name: String, attrs: Vec<(String, String)>) -> crate::mathml::El {
    use crate::mathml::{El, Item, MAX_NODES, local};
    let mut stack: Vec<El> = vec![El { name, attrs, children: Vec::new() }];
    let mut count = 0usize;
    let close = |stack: &mut Vec<El>| {
        if stack.len() > 1
            && let Some(done) = stack.pop()
            && let Some(parent) = stack.last_mut()
        {
            parent.children.push(Item::El(done));
        }
    };
    while let Some(t) = lx.next() {
        count += 1;
        if count > MAX_NODES * 4 {
            // Over the cap: drop the rest of this element so its tokens aren't read as HTML text.
            skip_math(lx, t);
            break;
        }
        match t {
            Tok::Text(t) => {
                if let Some(top) = stack.last_mut()
                    && !t.is_empty()
                {
                    top.children.push(Item::Text(t));
                }
            }
            Tok::Start { name, attrs, self_close } => {
                let el = El { name, attrs, children: Vec::new() };
                if self_close || stack.len() > wordcraft_doc::math::MAX_DEPTH {
                    if let Some(top) = stack.last_mut() {
                        top.children.push(Item::El(el));
                    }
                } else {
                    stack.push(el);
                }
            }
            Tok::End(name) => {
                let name = local(&name).to_string();
                // Close up to the matching open element; a stray end tag is ignored.
                if let Some(k) = stack.iter().rposition(|e| local(&e.name) == name) {
                    if k == 0 {
                        break;
                    }
                    while stack.len() > k {
                        close(&mut stack);
                    }
                }
            }
        }
    }
    while stack.len() > 1 {
        close(&mut stack);
    }
    stack.pop().unwrap_or_default()
}

/// Skip tokens (starting with `first`) up to and including the `</math>` that closes the element
/// being read; nested `<math>` elements are counted. An unclosed element ends with the input.
fn skip_math(lx: &mut Lexer, first: Tok) {
    use crate::mathml::local;
    let mut depth = 0usize;
    let mut t = Some(first);
    while let Some(tok) = t {
        match tok {
            Tok::Start { name, self_close: false, .. } if local(&name) == "math" => depth = depth.saturating_add(1),
            Tok::End(name) if local(&name) == "math" => {
                if depth == 0 {
                    return;
                }
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
        t = lx.next();
    }
}

/// Parse HTML into a document.
pub fn import(s: &str) -> Document {
    model::to_doc(&parse(s))
}

/// [`import`], loading pictures that aren't `data:` URIs through `images`.
pub fn import_with(s: &str, images: ImageLoader) -> Document {
    model::to_doc(&parse_with(s, images))
}

/// [`import_with`] onto `page` (its size and margins), which tables size to: HTML gives no page
/// size, so the caller picks it (the region's paper, #1381).
pub fn import_on(s: &str, images: ImageLoader, page: &wordcraft_doc::SectionProps) -> Document {
    model::to_doc_in(&parse_with(s, images), page.clone())
}

// ---------------------------------------------------------------------------------------------
// Export

/// Escape text for HTML content and attribute values.
pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\u{000C}' | '\u{000E}' => {}
            _ => o.push(c),
        }
    }
    o
}

fn align_css(a: Option<Align>) -> Option<&'static str> {
    match a? {
        Align::Center => Some("text-align:center"),
        Align::Right => Some("text-align:right"),
        Align::Justify | Align::Distribute => Some("text-align:justify"),
        Align::Left => None,
    }
}

fn text_html(t: &str) -> String {
    let mut o = String::new();
    let mut prev_space = false;
    for c in t.chars() {
        match c {
            '\n' => {
                o.push_str("<br>");
                prev_space = true;
                continue;
            }
            '\t' => o.push_str("<span style=\"white-space:pre\">\t</span>"),
            ' ' if prev_space => o.push_str("&nbsp;"),
            _ => o.push_str(&esc(&c.to_string())),
        }
        prev_space = c == ' ';
    }
    o
}

/// Inline spans → HTML.
pub fn inlines_html(inlines: &[Inline]) -> String {
    let mut o = String::new();
    for i in inlines.iter() {
        match i {
            Inline::Text(t, f) => {
                let mut open = String::new();
                let mut close: Vec<&str> = Vec::new();
                // A script or other non-web target is written as plain text (`is_safe_href`).
                if let Some(l) = f.link.as_deref().filter(|l| wordcraft_doc::link::is_safe_href(l)) {
                    open.push_str(&format!("<a href=\"{}\">", esc(l)));
                    close.push("</a>");
                }
                let mut tag = |o: &str, c: &'static str| {
                    open.push_str(o);
                    close.push(c);
                };
                if f.bold {
                    tag("<strong>", "</strong>");
                }
                if f.italic {
                    tag("<em>", "</em>");
                }
                if f.underline {
                    tag("<u>", "</u>");
                }
                if f.strike {
                    tag("<s>", "</s>");
                }
                if f.sup {
                    tag("<sup>", "</sup>");
                } else if f.sub {
                    tag("<sub>", "</sub>");
                }
                if f.code {
                    tag("<code>", "</code>");
                }
                let mut css = Vec::new();
                if let Some(c) = f.color {
                    css.push(format!("color:#{}", c.hex()));
                }
                if let Some(c) = f.background {
                    css.push(format!("background-color:#{}", c.hex()));
                }
                if let Some(s) = f.size {
                    css.push(format!("font-size:{}pt", trim_num(s)));
                }
                if let Some(fam) = &f.font {
                    css.push(format!("font-family:'{}'", esc(&fam.replace('\'', ""))));
                }
                if !css.is_empty() {
                    open.push_str(&format!("<span style=\"{}\">", css.join(";")));
                    close.push("</span>");
                }
                o.push_str(&open);
                o.push_str(&text_html(t));
                for c in close.iter().rev() {
                    o.push_str(c);
                }
            }
            Inline::Image(img) => {
                // Its Picture Border: Word's outline, centred on the picture's edge (a weight of 0 is the thinnest line).
                let style = match img.line {
                    Some((c, lw)) if lw > 0.0 => {
                        format!(" style=\"outline:{}pt solid #{};outline-offset:-{}pt\"", trim_num(lw), c.hex(), trim_num(lw / 2.0))
                    }
                    Some((c, _)) => format!(" style=\"outline:1px solid #{}\"", c.hex()),
                    None => String::new(),
                };
                o.push_str(&format!(
                    "<img src=\"data:{};base64,{}\" alt=\"{}\" width=\"{}\" height=\"{}\"{style}>",
                    mime_of(&img.ext),
                    base64_encode(&img.bytes()),
                    esc(&img.alt),
                    (img.w / 0.75).round(),
                    (img.h / 0.75).round()
                ));
            }
            Inline::Anchor(a) => o.push_str(&format!("<a id=\"{}\"></a>", esc(a))),
            // No picture to show: the browser shows the alt text in its place.
            Inline::Figure(alt) => o.push_str(&format!("<img alt=\"{}\">", esc(alt))),
            // MathML, which browsers, Word and LibreOffice show as an equation (#816).
            Inline::Equation { linear, display } => o.push_str(&crate::mathml::linear_to_mathml(linear, *display)),
        }
    }
    o
}

fn trim_num(v: f32) -> String {
    let s = format!("{:.2}", v);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn para_attrs(p: &Para) -> String {
    let mut css: Vec<&str> = Vec::new();
    if let Some(a) = align_css(p.align) {
        css.push(a);
    }
    if p.page_break {
        css.push("break-before:page;page-break-before:always");
    }
    if css.is_empty() { String::new() } else { format!(" style=\"{}\"", css.join(";")) }
}

fn para_html(p: &Para) -> String {
    let body = inlines_html(&p.inlines);
    let attrs = para_attrs(p);
    match p.kind {
        Kind::Heading(n) => format!("<h{n}{attrs}>{body}</h{n}>", n = n.clamp(1, 6)),
        Kind::Title => format!("<h1{attrs}>{body}</h1>"),
        Kind::Rule => "<hr>".to_string(),
        _ if body.is_empty() => format!("<p{attrs}>&nbsp;</p>"),
        _ => format!("<p{attrs}>{body}</p>"),
    }
}

fn table_html(t: &FTable, out: &mut String, depth: usize) {
    // the table's own border too (item 68): a reader takes a border on the cells as those cells', not a grid over the table
    out.push_str(if t.borderless {
        "<table style=\"border-collapse:collapse\">\n"
    } else {
        "<table border=\"1\" style=\"border-collapse:collapse\">\n"
    });
    for row in &t.rows {
        out.push_str("<tr>");
        for c in row {
            if c.covered {
                continue;
            }
            let tag = if c.header { "th" } else { "td" };
            let mut attrs = String::new();
            if c.colspan > 1 {
                attrs.push_str(&format!(" colspan=\"{}\"", c.colspan));
            }
            if c.rowspan > 1 {
                attrs.push_str(&format!(" rowspan=\"{}\"", c.rowspan));
            }
            let mut css = vec!["padding:4px 6px".to_string(), "vertical-align:top".to_string()];
            if !t.borderless {
                css.insert(0, "border:1px solid #999".to_string());
            }
            if let Some(s) = c.shading {
                css.push(format!("background-color:#{}", s.hex()));
            }
            let single = match c.blocks.as_slice() {
                [FBlock::Para(p)] if p.kind == Kind::Normal && p.list.is_none() && !p.page_break => Some(p),
                _ => None,
            };
            if let Some(a) = single.and_then(|p| align_css(p.align)) {
                css.push(a.to_string());
            }
            out.push_str(&format!("<{tag}{attrs} style=\"{}\">", css.join(";")));
            match single {
                Some(p) => out.push_str(&inlines_html(&p.inlines)),
                None => {
                    out.push('\n');
                    blocks_html(&c.blocks, out, depth + 1);
                }
            }
            out.push_str(&format!("</{tag}>"));
        }
        out.push_str("</tr>\n");
    }
    out.push_str("</table>\n");
}

fn blocks_html(blocks: &[FBlock], out: &mut String, depth: usize) {
    let mut i = 0;
    while let Some(b) = blocks.get(i) {
        match b {
            FBlock::Table(t) => {
                if depth < model::MAX_DEPTH {
                    table_html(t, out, depth);
                }
                i += 1;
            }
            FBlock::Para(p) if p.list.is_some() => {
                // Nested lists from consecutive list paragraphs.
                let mut stack: Vec<(bool, bool)> = Vec::new(); // (ordered, li open)
                while let Some(FBlock::Para(q)) = blocks.get(i) {
                    let Some(li) = q.list else { break };
                    let lv = li.level.min(8) as usize;
                    while stack.len() > lv + 1 {
                        close_list(&mut stack, out);
                    }
                    if stack.len() == lv + 1 && stack.last().is_some_and(|s| s.0 != li.ordered) {
                        close_list(&mut stack, out);
                    }
                    while stack.len() < lv + 1 {
                        if let Some(top) = stack.last_mut()
                            && !top.1
                        {
                            out.push_str("<li>");
                            top.1 = true;
                        }
                        out.push_str(if li.ordered { "<ol>" } else { "<ul>" });
                        stack.push((li.ordered, false));
                    }
                    if let Some(top) = stack.last_mut() {
                        if top.1 {
                            out.push_str("</li>\n");
                        }
                        top.1 = true;
                    }
                    let body = inlines_html(&q.inlines);
                    let attrs = para_attrs(q);
                    out.push_str(&format!("<li{attrs}>{body}"));
                    i += 1;
                }
                while !stack.is_empty() {
                    close_list(&mut stack, out);
                }
                out.push('\n');
            }
            FBlock::Para(p) if p.kind == Kind::Code => {
                out.push_str("<pre><code>");
                let mut first = true;
                while let Some(FBlock::Para(q)) = blocks.get(i) {
                    if q.kind != Kind::Code || q.list.is_some() {
                        break;
                    }
                    if !first {
                        out.push('\n');
                    }
                    first = false;
                    out.push_str(&esc(&q.text()));
                    i += 1;
                }
                out.push_str("</code></pre>\n");
            }
            FBlock::Para(p) if p.kind == Kind::Quote => {
                out.push_str("<blockquote>\n");
                while let Some(FBlock::Para(q)) = blocks.get(i) {
                    if q.kind != Kind::Quote || q.list.is_some() {
                        break;
                    }
                    out.push_str(&para_html(&Para { kind: Kind::Normal, ..q.clone() }));
                    out.push('\n');
                    i += 1;
                }
                out.push_str("</blockquote>\n");
            }
            FBlock::Para(p) => {
                out.push_str(&para_html(p));
                out.push('\n');
                i += 1;
            }
        }
    }
}

fn close_list(stack: &mut Vec<(bool, bool)>, out: &mut String) {
    if let Some((ordered, li_open)) = stack.pop() {
        if li_open {
            out.push_str("</li>");
        }
        out.push_str(if ordered { "</ol>" } else { "</ul>" });
    }
}

/// A complete HTML document.
pub fn export(doc: &Document) -> String {
    let flow = model::from_doc(doc);
    export_flow(&flow, doc.styles.default_chr.lang.as_deref().unwrap_or("en"))
}

/// `doc`'s content as an HTML fragment (no head or style sheet): what a copy puts on the system
/// clipboard beside its text, equations as MathML (#816).
pub fn export_fragment(doc: &Document) -> String {
    let flow = model::from_doc(doc);
    let mut out = String::from("<meta charset=\"utf-8\">");
    blocks_html(&flow.blocks, &mut out, 0);
    out
}

pub fn export_flow(flow: &Flow, lang: &str) -> String {
    let m = &flow.meta;
    let mut out = String::new();
    out.push_str("<!DOCTYPE html>\n");
    out.push_str(&format!("<html lang=\"{}\">\n<head>\n<meta charset=\"utf-8\">\n", esc(lang)));
    out.push_str("<meta name=\"generator\" content=\"WordCraft\">\n");
    out.push_str(&format!("<title>{}</title>\n", esc(&m.title)));
    for (k, v) in [("author", &m.author), ("description", &m.description), ("keywords", &m.keywords), ("subject", &m.subject)] {
        if !v.is_empty() {
            out.push_str(&format!("<meta name=\"{k}\" content=\"{}\">\n", esc(v)));
        }
    }
    out.push_str(
        "<style>\nbody{font-family:Aptos,Calibri,'Segoe UI',Arial,sans-serif;font-size:12pt;line-height:1.15;max-width:48em;margin:2em auto;padding:0 1em}\n\
         table{border-collapse:collapse;margin:0.5em 0}\nblockquote{margin:0.5em 2em;font-style:italic;color:#404040}\n\
         pre{background:#f5f5f5;padding:0.5em;font-family:'Courier New',monospace;font-size:10pt}\n</style>\n</head>\n<body>\n",
    );
    blocks_html(&flow.blocks, &mut out, 0);
    out.push_str("</body>\n</html>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(f: &Flow) -> Vec<String> {
        f.blocks
            .iter()
            .map(|b| match b {
                FBlock::Para(p) => format!("{:?}{:?}:{}", p.kind, p.list.map(|l| (l.ordered, l.level)), p.text()),
                FBlock::Table(t) => format!("table{}x{}", t.rows.len(), t.cols()),
            })
            .collect()
    }

    fn table_style(html: &str) -> Option<String> {
        let doc = crate::model::to_doc(&parse(html));
        doc.body.iter().find_map(|b| match &**b {
            wordcraft_doc::Block::Table(t) => Some(t.props.style.clone().unwrap_or_default()),
            _ => None,
        })
    }

    #[test]
    fn borderless_tables_get_no_grid_style() {
        assert_eq!(table_style("<table><tr><td>a<td>b</table>").as_deref(), Some(""));
        assert_eq!(table_style("<table style='border:none'><tr><td style='border:0'>a</table>").as_deref(), Some(""));
        assert_eq!(table_style("<table border=0><tr><td style='border: 0px none'>a</table>").as_deref(), Some(""));
        assert_eq!(table_style("<table border=1><tr><td>a</table>").as_deref(), Some("TableGrid"));
        assert_eq!(table_style("<table style='border:1px solid #000'><tr><td>a</table>").as_deref(), Some("TableGrid"));
        // (item 68) a cell's own border is that cell's, not a grid over the whole table (Word draws only the cells that have one)
        assert_eq!(table_style("<table><tr><td style='border:1px solid #999'>a<td>b</table>").as_deref(), Some(""));
        let f = parse("<table><tr><td style='border:1px solid #999'>a<td>b</table>");
        let t = first_table(&f);
        assert!(t.rows[0][0].borders.and_then(|b| b.top).is_some() && t.rows[0][1].borders.is_none());
    }

    #[test]
    fn borderless_tables_export_without_cell_borders() {
        // #438: a table without grid style and borders writes no cell borders and reopens borderless.
        for (src, grid) in [
            ("<table style='border:none'><tr><td>A<td>B</table>", false),
            ("<table><tr><td>A<td>B</table>", false),
            ("<table border=1><tr><td>A<td>B</table>", true),
        ] {
            let out = export(&crate::model::to_doc(&parse(src)));
            assert_eq!(out.contains("border:1px"), grid, "{src}: {out}");
            assert_eq!(table_style(&out).as_deref(), Some(if grid { "TableGrid" } else { "" }), "{src}");
            assert!(out.contains(">A</td>") && out.contains(">B</td>"), "{out}");
        }
    }

    #[test]
    fn css_preformatted_paragraphs_keep_edge_spaces() {
        // #439: `white-space:pre` keeps leading and trailing spaces like `<pre>`; normal
        // paragraphs still collapse.
        let f = parse(
            "<p style=\"white-space:pre\">  Alpha  Beta  </p><p style=\"white-space:pre-wrap\">\n  Gamma  \n</p><pre>  Alpha  </pre><p>  Alpha  Beta  </p>",
        );
        assert_eq!(texts(&f), vec!["NormalNone:  Alpha  Beta  ", "NormalNone:  Gamma  ", "CodeNone:  Alpha  ", "NormalNone:Alpha Beta"]);
    }

    #[test]
    fn tag_soup() {
        let f = parse(
            "<html><head><title>T &amp; U</title><style>p{}</style><script>if(a<b)x</script></head><body><h1>Head</h1><p>One <b>bold<p>Two <i>it</i>\n  text<ul><li>a<li>b<ol><li>c</ol></ul><table><tr><td>x<td colspan=2>y<tr><th>z</table><blockquote>q</blockquote><pre>l1\nl2</pre>",
        );
        assert_eq!(f.meta.title, "T & U");
        assert_eq!(
            texts(&f),
            vec![
                "Heading(1)None:Head",
                "NormalNone:One bold",
                "NormalNone:Two it text",
                "NormalSome((false, 0)):a",
                "NormalSome((false, 0)):b",
                "NormalSome((true, 1)):c",
                "table2x3",
                "QuoteNone:q",
                "CodeNone:l1",
                "CodeNone:l2",
            ]
        );
        let FBlock::Para(p) = &f.blocks[1] else { panic!() };
        assert!(matches!(&p.inlines[1], Inline::Text(t, f) if t == "bold" && f.bold));
    }

    #[test]
    fn omitted_head_keeps_body_text() {
        let f = parse("<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>T</title>\n<body><p>Hello world</p><p>Second</p></body></html>");
        assert_eq!(f.meta.title, "T");
        assert_eq!(texts(&f), vec!["NormalNone:Hello world", "NormalNone:Second"]);

        for body in [
            "<p>Hello world</p>",
            "<div>Hello world</div>",
            "<span>Hello world</span>",
            "<a href='https://example.test'>Hello world</a>",
            "<custom>Hello world</custom>",
            "<textarea>ignored</textarea>Hello world",
        ] {
            let f = parse(&format!(
                "<html><head><title>T &amp; U</title><meta name='author' content='Ann'><style>p{{}}</style><script>ignored</script>{body}",
            ));
            assert_eq!(f.meta.title, "T & U");
            assert_eq!(f.meta.author, "Ann");
            assert_eq!(texts(&f), vec!["NormalNone:Hello world"], "{body}");
        }
    }

    #[test]
    fn styles_and_links() {
        let f = parse("<p style='text-align:center'><span style=\"color:#ff0000;font-weight:700\">red</span> <a href=\"http://x\">l</a><br>n</p>");
        let FBlock::Para(p) = &f.blocks[0] else { panic!() };
        assert_eq!(p.align, Some(Align::Center));
        assert!(matches!(&p.inlines[0], Inline::Text(t, f) if t == "red" && f.bold && f.color == Some(wordcraft_doc::Rgb(255,0,0))));
        assert!(p.inlines.iter().any(|i| matches!(i, Inline::Text(t, f) if t == "l" && f.link.as_deref() == Some("http://x"))));
        assert!(p.text().ends_with("l\nn"));
    }

    /// The paragraphs of every cell of the first table, row by row.
    fn cell_paras(f: &Flow) -> Vec<Vec<Vec<Para>>> {
        let Some(FBlock::Table(t)) = f.blocks.iter().find(|b| matches!(b, FBlock::Table(_))) else { panic!("no table") };
        t.rows
            .iter()
            .map(|r| {
                r.iter().map(|c| c.blocks.iter().filter_map(|b| if let FBlock::Para(p) = b { Some(p.clone()) } else { None }).collect()).collect()
            })
            .collect()
    }

    fn all_bold(p: &Para) -> bool {
        !p.inlines.is_empty() && p.inlines.iter().all(|i| matches!(i, Inline::Text(_, f) if f.bold))
    }

    fn any_bold(p: &Para) -> bool {
        p.inlines.iter().any(|i| matches!(i, Inline::Text(_, f) if f.bold))
    }

    #[test]
    fn header_cells_are_bold_unless_their_css_says_otherwise() {
        // #1381: a <th> is bold, as in browsers and Word; `font-weight:normal` on it or inside it wins.
        let f = parse(
            "<table><thead><tr><th>Head</th><th style='font-weight:normal'>Plain</th><th><span style='font-weight:400'>Inner</span></th></tr></thead><tbody><tr><td>a<td>b<td>c</tbody></table>",
        );
        let rows = cell_paras(&f);
        assert!(all_bold(&rows[0][0][0]), "{:?}", rows[0][0]);
        assert!(!any_bold(&rows[0][1][0]), "{:?}", rows[0][1]);
        assert!(!any_bold(&rows[0][2][0]), "{:?}", rows[0][2]);
        assert!(!any_bold(&rows[1][0][0]), "td stays regular");
    }

    #[test]
    fn cell_text_align_reaches_the_cell_paragraphs() {
        // #1381: `text-align` on a td/th, or inherited from its tr/thead/tbody/table, aligns the
        // cell's paragraphs; a paragraph's own text-align inside the cell wins.
        let f = parse(
            "<table style='text-align:center'><tbody style='text-align:justify'><tr style='text-align:right'>\
             <td style='text-align:right;'>r</td><td>inherited</td><td style='text-align:right'><p style='text-align:center'>own</p></td>\
             <td align=right>attr</td></tr><tr><td>body</td></tr></tbody><tr><td>table</td></tr></table>",
        );
        let rows = cell_paras(&f);
        assert_eq!(rows[0][0][0].align, Some(Align::Right), "td style");
        assert_eq!(rows[0][1][0].align, Some(Align::Right), "from tr");
        assert_eq!(rows[0][2][0].align, Some(Align::Center), "own paragraph wins");
        assert_eq!(rows[0][3][0].align, Some(Align::Right), "align attribute");
        assert_eq!(rows[1][0][0].align, Some(Align::Justify), "from tbody");
        assert_eq!(rows[2][0][0].align, Some(Align::Center), "from table");
        // `align` on a table places the table; it doesn't align the text in its cells.
        let f = parse("<table align=center><tr><td>x</td></tr></table>");
        assert_eq!(cell_paras(&f)[0][0][0].align, None);
    }

    #[test]
    fn reporter_sample_header_bold_and_right_aligned_cells() {
        // #1381: the reporter's table.
        let f = parse(
            "<table border=\"1\" style=\"width:100%;border-collapse:collapse;\">\n<thead><tr style=\"background-color:#e8f0fa;\"><th>Indicatore</th><th>Valore atteso</th></tr></thead>\n<tbody>\n<tr><td>Audit</td><td style=\"text-align:right;\">4</td></tr>\n</tbody></table>",
        );
        let rows = cell_paras(&f);
        assert!(all_bold(&rows[0][0][0]) && all_bold(&rows[0][1][0]), "{:?}", rows[0]);
        assert_eq!(rows[1][1][0].align, Some(Align::Right));
        assert_eq!(rows[1][0][0].align, None);
    }

    // WHIQ (item 68): a page's stylesheet, as the P6 clone's reports and GridCraft's web pages write theirs
    fn first_table(f: &Flow) -> &FTable {
        f.blocks.iter().find_map(|b| if let FBlock::Table(t) = b { Some(t) } else { None }).expect("a table")
    }

    fn fmt_of(p: &Para) -> Fmt {
        p.inlines.iter().find_map(|i| if let Inline::Text(_, f) = i { Some(f.clone()) } else { None }).expect("text")
    }

    #[test]
    fn the_stylesheet_formats_a_report_table() {
        let f = parse(
            "<!doctype html><html><head><style>\n/* the report */\nbody { font: 13px Arial, Helvetica, sans-serif; background: #fff }\n\
             table { border-collapse: collapse; } th { background: #dde4ee; border: 1px solid #8a9ab0; text-align: left; }\n\
             td { border: 1px solid #d0d0d0; } tr.g td { background: #eef2fa; font-weight: bold; } td.n { text-align: right; }\n\
             @media print { td { color: red } }\n</style></head><body><p>Intro</p>\
             <table><thead><tr><th>ID</th><th>Float</th></tr></thead><tbody>\
             <tr class=g><td>WBS 1</td><td class=n></td></tr><tr><td>A100</td><td class=n>-35</td></tr></tbody></table></body></html>",
        );
        // the page's font reaches the text; the page's background highlights nothing
        let intro = match &f.blocks[0] {
            FBlock::Para(p) => fmt_of(p),
            b => panic!("{b:?}"),
        };
        assert_eq!(intro.font.as_deref(), Some("Arial"));
        assert_eq!(intro.size, Some(9.75));
        assert_eq!(intro.background, None);
        let t = first_table(&f);
        assert!(t.auto && t.widths.is_empty(), "no widths given: the columns fit their contents");
        let head = &t.rows[0][0];
        assert_eq!(head.shading, Some(wordcraft_doc::Rgb(0xdd, 0xe4, 0xee)));
        let b = head.borders.expect("the header cell's own borders");
        for side in [b.top, b.left, b.bottom, b.right] {
            let side = side.expect("all four sides");
            assert_eq!((side.width, side.color), (0.75, Some(wordcraft_doc::Rgb(0x8a, 0x9a, 0xb0))));
        }
        assert_eq!(t.rows[2][0].borders.and_then(|b| b.top).and_then(|b| b.color), Some(wordcraft_doc::Rgb(0xd0, 0xd0, 0xd0)));
        // a descendant selector: the group row's cells, shaded and bold
        assert_eq!(t.rows[1][0].shading, Some(wordcraft_doc::Rgb(0xee, 0xf2, 0xfa)));
        assert_eq!(t.rows[2][0].shading, None);
        let rows = cell_paras(&f);
        assert!(all_bold(&rows[1][0][0]));
        assert!(!any_bold(&rows[2][0][0]));
        // a class selector
        assert_eq!(rows[2][1][0].align, Some(Align::Right));
        // the rules of an @media block are not applied
        assert_eq!(fmt_of(&rows[2][0][0]).color, None);
    }

    #[test]
    fn selectors_are_matched_as_css_matches_them() {
        let f = parse(
            "<style>td { color: #010101 } .x { color: #020202 } td.x { color: #030303 } #only { color: #040404 }\
             table > tr > td { font-weight: bold } div td { font-style: italic } td[colspan] { color: #ff0000 } td:hover { color: #ff0000 }\
             li + td, td ~ td { color: #ff0000 }</style>\
             <table><tr><td>plain</td><td class=x>class</td><td class='x y' id=only>id</td></tr></table>",
        );
        let rows = cell_paras(&f);
        assert_eq!(fmt_of(&rows[0][0][0]).color, Some(wordcraft_doc::Rgb(1, 1, 1)), "type");
        assert_eq!(fmt_of(&rows[0][1][0]).color, Some(wordcraft_doc::Rgb(3, 3, 3)), "type.class over .class");
        assert_eq!(fmt_of(&rows[0][2][0]).color, Some(wordcraft_doc::Rgb(4, 4, 4)), "an id over classes");
        // a browser puts the rows in an implied <tbody>, so `table > tr > td` does not match (and there is no div)
        assert!(!all_bold(&rows[0][0][0]));
        assert!(!fmt_of(&rows[0][0][0]).italic);
        let f = parse("<style>table > tbody > tr > td { font-weight: bold }</style><table><tr><td>a</td></tr></table>");
        assert!(all_bold(&cell_paras(&f)[0][0][0]), "the implied tbody is matched");
        // the element's own style wins over the stylesheet
        let f = parse("<style>td { color: #010101 }</style><table><tr><td style='color:#050505'>own</td></tr></table>");
        assert_eq!(fmt_of(&cell_paras(&f)[0][0][0]).color, Some(wordcraft_doc::Rgb(5, 5, 5)));
        // a later rule of the same weight wins
        let f = parse("<style>td { color: #010101 } td { color: #060606 }</style><table><tr><td>x</td></tr></table>");
        assert_eq!(fmt_of(&cell_paras(&f)[0][0][0]).color, Some(wordcraft_doc::Rgb(6, 6, 6)));
    }

    #[test]
    fn column_widths_come_from_col_or_the_first_row() {
        // Excel's web page: <col width=… style='width:…pt'>, a span over several columns
        let f = parse("<table><col width=64 style='width:48pt'><col width=128 span=2 style='width:96pt'><tr><td>a<td>b<td>c</tr></table>");
        let t = first_table(&f);
        assert_eq!(t.widths, vec![48.0, 96.0, 96.0]);
        assert!(!t.auto);
        // the first row's widths (pixels) when no <col> gives them
        let f = parse("<table><tr><td width=100>a<td style='width:72pt'>b</tr><tr><td width=300>c<td>d</tr></table>");
        assert_eq!(first_table(&f).widths, vec![75.0, 72.0]);
        // a percentage, or a column without one, leaves the columns to their contents
        let f = parse("<table><tr><td width='50%'>a<td width=100>b</tr></table>");
        let t = first_table(&f);
        assert!(t.widths.is_empty() && t.auto);
    }

    #[test]
    fn the_font_shorthand_sets_what_it_names_and_resets_the_rest() {
        let f = parse("<p style='font: italic bold 12pt/1.4 \"Times New Roman\", serif'>a</p><p><b><span style='font: 10pt Arial'>b</span></b></p>");
        let FBlock::Para(p) = &f.blocks[0] else { panic!() };
        let a = fmt_of(p);
        assert!(a.italic && a.bold);
        assert_eq!((a.size, a.font.as_deref()), (Some(12.0), Some("Times New Roman")));
        let FBlock::Para(p) = &f.blocks[1] else { panic!() };
        let b = fmt_of(p);
        assert!(!b.bold, "the shorthand's weight is normal when it names none");
        assert_eq!((b.size, b.font.as_deref()), (Some(10.0), Some("Arial")));
    }

    #[test]
    fn a_long_style_is_read_whole() {
        // its 65th declaration was not read
        let mut st: String = (0..64).map(|i| format!("x-{i}: 1;")).collect();
        st.push_str("color: #070707");
        let f = parse(&format!("<p style='{st}'>a</p>"));
        let FBlock::Para(p) = &f.blocks[0] else { panic!() };
        assert_eq!(fmt_of(p).color, Some(wordcraft_doc::Rgb(7, 7, 7)));
    }

    #[test]
    fn entities() {
        assert_eq!(unescape("a &lt;b&gt; &#65;&#x42; &bogus; &"), "a <b> AB &bogus; &");
    }
}
