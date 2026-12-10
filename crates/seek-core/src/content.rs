//! "Search inside documents": text in PDF, Word, PowerPoint and Excel (current and
//! 97–2003 formats), ODT, MD and source code.
//!
//! An inverted index of unique words per document. Dictionary is sorted, so a
//! query term is a prefix range (`inv` → invoice, invoices, inventory…).
//! Postings are delta + varint encoded (~1.5 bytes per word-in-doc). Extraction
//! results are cached by path + modified time, so only changed files are re-read.

use crate::persist::{put_str, put_varint, Reader};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const TEXT_EXTS: &[&str] = &[
    "txt",
    "md",
    "markdown",
    "rst",
    "log",
    "csv",
    "tsv",
    "json",
    "jsonc",
    "toml",
    "yaml",
    "yml",
    "ini",
    "cfg",
    "conf",
    "xml",
    "html",
    "htm",
    "css",
    "scss",
    "less",
    "js",
    "jsx",
    "ts",
    "tsx",
    "mjs",
    "cjs",
    "vue",
    "svelte",
    "rs",
    "cs",
    "fs",
    "vb",
    "java",
    "kt",
    "kts",
    "scala",
    "go",
    "py",
    "rb",
    "php",
    "pl",
    "lua",
    "r",
    "swift",
    "m",
    "mm",
    "c",
    "h",
    "cc",
    "cpp",
    "hpp",
    "hh",
    "cxx",
    "sql",
    "sh",
    "bash",
    "zsh",
    "ps1",
    "psm1",
    "bat",
    "cmd",
    "gradle",
    "cmake",
    "tex",
    "proto",
    "graphql",
    "razor",
    "cshtml",
    "xaml",
    "csproj",
    "sln",
    "props",
    "targets",
    "dart",
    "zig",
    "ex",
    "exs",
    "erl",
    "hs",
    "ml",
    "clj",
    "srt",
    "vtt",
    "org",
    "adoc",
    "env",
    "gitignore",
    "dockerfile",
    "makefile",
    "frd",
];
const DOC_EXTS: &[&str] = &["pdf", "rtf"];

/// The format an Office or OpenDocument file really is: macro-enabled, template and
/// slideshow variants (`.docm`, `.xltx`, `.ppsx`, …) are the same package as the base type.
pub fn office_family(ext_lower: &str) -> Option<&'static str> {
    Some(match ext_lower {
        "docx" | "docm" | "dotx" | "dotm" => "docx",
        "xlsx" | "xlsm" | "xltx" | "xltm" => "xlsx",
        "pptx" | "pptm" | "ppsx" | "ppsm" | "potx" | "potm" => "pptx",
        "odt" | "ott" => "odt",
        "ods" | "ots" => "ods",
        "odp" | "otp" => "odp",
        _ => return None,
    })
}

const MAX_TEXT_BYTES: u64 = 4 * 1024 * 1024;
const MAX_DOC_BYTES: u64 = 40 * 1024 * 1024;
/// Distinct words kept per document: enough for whole books (a 300-page novel has
/// ~15k), while a pathological file (a log of random IDs) can't bloat the index.
const MAX_TOKENS_PER_DOC: usize = 60_000;
const MAX_DOCS: usize = 250_000;
const MAX_TOKENS_PER_TERM: usize = 512;
const MIN_TOKEN: usize = 3;
const MAX_TOKEN: usize = 40;

pub fn indexable(ext_lower: &str) -> bool {
    TEXT_EXTS.contains(&ext_lower) || DOC_EXTS.contains(&ext_lower) || office_family(ext_lower).is_some() || crate::legacy::format(ext_lower).is_some()
}

/// Decode bytes as text: UTF-8 (with/without BOM), UTF-16 with BOM, else Windows-1252.
/// Returns `None` for binary data. `partial` tolerates a cut-off last character.
pub fn decode_text(bytes: &[u8], partial: bool) -> Option<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let u: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return Some(String::from_utf16_lossy(&u));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let u: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        return Some(String::from_utf16_lossy(&u));
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return None;
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => Some(s.to_string()),
        Err(e) if partial && e.error_len().is_none() => Some(String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned()),
        Err(_) => Some(bytes.iter().map(|&b| cp1252(b)).collect()),
    }
}

pub(crate) fn cp1252(b: u8) -> char {
    const HI: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ',
        '\u{9d}', 'ž', 'Ÿ',
    ];
    if (0x80..0xA0).contains(&b) {
        HI[(b - 0x80) as usize]
    } else {
        b as char
    }
}

thread_local! {
    static IN_PDF_PARSER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// True while this thread is inside the PDF parser, whose panics on malformed
/// files are expected and caught. A panic hook can use this to stay quiet about
/// those, and only those.
pub fn in_pdf_parser() -> bool {
    IN_PDF_PARSER.with(|f| f.get())
}

/// Run PDF parsing (or another third-party document parser) with its panics caught
/// (pdf-extract panics on malformed files; never let that take down the indexer or the preview).
pub(crate) fn guarded_pdf<T>(parse: impl FnOnce() -> Option<T>) -> Option<T> {
    IN_PDF_PARSER.with(|flag| flag.set(true));
    let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(parse));
    IN_PDF_PARSER.with(|flag| flag.set(false));
    out.ok()?
}

fn parse_pdf(bytes: &[u8]) -> Option<String> {
    if !pdf_is_safe(bytes) {
        return None;
    }
    guarded_pdf(|| pdf_extract::extract_text_from_mem(bytes).ok())
}

/// Deepest `[`/`<<` nesting the PDF parser is allowed to see. lopdf recurses once
/// per level with no limit of its own, and a stack overflow aborts the process.
const PDF_MAX_NESTING: u32 = 128;
/// lopdf inflates streams with no size limit; a 3 MB file can expand to gigabytes,
/// and a failed allocation also aborts the process.
const PDF_MAX_STREAM: u64 = 48 * 1024 * 1024;
const PDF_MAX_INFLATED: u64 = 160 * 1024 * 1024;

/// Cheap pre-scan for the two ways a PDF can kill the process inside lopdf:
/// absurd nesting and decompression bombs. Strings, comments and stream bodies are
/// skipped so brackets inside them don't count.
pub(crate) fn pdf_is_safe(b: &[u8]) -> bool {
    let (mut i, mut depth, mut inflated) = (0usize, 0u32, 0u64);
    while i < b.len() {
        match b[i] {
            b'%' => {
                while i < b.len() && b[i] != b'\n' && b[i] != b'\r' {
                    i += 1;
                }
            }
            b'(' => {
                let mut level = 0u32;
                while i < b.len() {
                    match b[i] {
                        b'\\' => i += 1,
                        b'(' => level += 1,
                        b')' => {
                            level -= 1;
                            if level == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
            }
            b'[' => depth += 1,
            b']' => depth = depth.saturating_sub(1),
            b'<' if b.get(i + 1) == Some(&b'<') => {
                depth += 1;
                i += 1;
            }
            b'>' if b.get(i + 1) == Some(&b'>') => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'<' => {
                while i < b.len() && b[i] != b'>' {
                    i += 1;
                }
            }
            b's' if b[i..].starts_with(b"stream") && !b[..i].ends_with(b"end") => {
                let mut start = i + 6;
                if b.get(start) == Some(&b'\r') {
                    start += 1;
                }
                if b.get(start) == Some(&b'\n') {
                    start += 1;
                }
                let end = find(&b[start..], b"endstream").map_or(b.len(), |e| start + e);
                let dict = &b[i.saturating_sub(1024)..i];
                if find(dict, b"FlateDecode").is_some() {
                    let n = inflated_len(&b[start..end], PDF_MAX_STREAM + 1);
                    inflated += n;
                    if n > PDF_MAX_STREAM || inflated > PDF_MAX_INFLATED {
                        return false;
                    }
                }
                i = end + 9;
                continue;
            }
            _ => {}
        }
        if depth > PDF_MAX_NESTING {
            return false;
        }
        i += 1;
    }
    true
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Bytes a zlib stream inflates to, counting no further than `cap`.
fn inflated_len(data: &[u8], cap: u64) -> u64 {
    let mut z = flate2::read::ZlibDecoder::new(data).take(cap);
    std::io::copy(&mut z, &mut std::io::sink()).unwrap_or(0)
}

/// Read at most `max` bytes (a file can grow between the size check and the read).
pub(crate) fn read_capped(path: &Path, max: u64) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    std::fs::File::open(path).ok()?.take(max).read_to_end(&mut out).ok()?;
    Some(out)
}

/// Text of the first `pages` pages only: for the preview pane, which shows a few
/// lines, so a 400-page PDF costs about as much as a 3-page one.
pub fn pdf_first_pages(path: &Path, pages: u32) -> Option<String> {
    if std::fs::metadata(path).ok()?.len() > MAX_DOC_BYTES {
        return None;
    }
    let bytes = read_capped(path, MAX_DOC_BYTES)?;
    if !pdf_is_safe(&bytes) {
        return None;
    }
    guarded_pdf(|| {
        let mut doc = lopdf::Document::load_mem(&bytes).ok()?;
        if doc.is_encrypted() && doc.decrypt("").is_err() {
            return None;
        }
        let last = pages.min(doc.get_pages().len() as u32);
        let mut text = String::new();
        {
            let mut out = pdf_extract::PlainTextOutput::new(&mut text);
            for page in 1..=last {
                if pdf_extract::output_doc_page(&doc, &mut out, page).is_err() {
                    break;
                }
            }
        }
        Some(text)
    })
}

/// Plain text of a document, or `None` if unsupported/unreadable.
pub fn extract(path: &Path, ext_lower: &str) -> Option<String> {
    let len = std::fs::metadata(path).ok()?.len();
    match office_family(ext_lower).unwrap_or(ext_lower) {
        "pdf" if len <= MAX_DOC_BYTES => parse_pdf(&read_capped(path, MAX_DOC_BYTES)?),
        "docx" if len <= MAX_DOC_BYTES => zip_xml(path, |n| n == "word/document.xml"),
        "pptx" if len <= MAX_DOC_BYTES => zip_xml(path, |n| n.starts_with("ppt/slides/slide") && n.ends_with(".xml")),
        // Cells are either in the shared-strings table or inline in the sheets (files
        // written by many tools other than Excel); the structured reader handles both.
        "xlsx" if len <= MAX_DOC_BYTES => xlsx_text(path, ext_lower),
        "odt" | "ods" | "odp" if len <= MAX_DOC_BYTES => zip_xml(path, |n| n == "content.xml"),
        "rtf" if len <= MAX_DOC_BYTES => Some(rtf_text(&read_capped(path, MAX_DOC_BYTES)?)),
        e if crate::legacy::format(e).is_some() && len <= MAX_DOC_BYTES => crate::legacy::render(path, e).map(|d| d.text()),
        e if TEXT_EXTS.contains(&e) && len <= MAX_TEXT_BYTES => decode_text(&read_capped(path, MAX_TEXT_BYTES)?, false),
        _ => None,
    }
}

/// Cells of the visible sheets row by row (numbers and inline text included, dates
/// and percentages as Excel shows them). Past the preview's row and sheet limits,
/// all shared strings are added too, so search still finds text further down.
fn xlsx_text(path: &Path, ext_lower: &str) -> Option<String> {
    let Some(doc) = crate::office::render(path, ext_lower) else { return zip_xml(path, |n| n == "xl/sharedStrings.xml") };
    let mut text = doc.text();
    if doc.truncated {
        if let Some(rest) = zip_xml(path, |n| n == "xl/sharedStrings.xml") {
            text.push('\n');
            text.push_str(&rest);
        }
    }
    Some(text)
}

/// Readable text of an RTF document: control words and the font, colour, style and
/// picture tables are dropped; `\par`, `\line`, `\tab`, `\'hh` and `\uN` are kept.
pub fn rtf_text(raw: &[u8]) -> String {
    let mut out = String::new();
    // Per group: (skip this group's text, chars to skip after \uN)
    let mut stack: Vec<(bool, usize)> = vec![(false, 1)];
    let mut skip_after_u = 0usize;
    let mut i = 0;
    let n = raw.len();
    while i < n {
        let skip = stack.last().is_some_and(|s| s.0);
        match raw[i] {
            b'{' => {
                if stack.len() < 256 {
                    let top = *stack.last().unwrap_or(&(false, 1));
                    stack.push(top);
                }
                i += 1;
            }
            b'}' => {
                if stack.len() > 1 {
                    stack.pop();
                }
                i += 1;
            }
            b'\\' => {
                i += 1;
                if i >= n {
                    break;
                }
                let c = raw[i];
                if c.is_ascii_alphabetic() {
                    let s = i;
                    while i < n && raw[i].is_ascii_alphabetic() && i - s < 32 {
                        i += 1;
                    }
                    let word = &raw[s..i];
                    let ns = i;
                    if i < n && raw[i] == b'-' {
                        i += 1;
                    }
                    while i < n && raw[i].is_ascii_digit() && i - ns < 10 {
                        i += 1;
                    }
                    let arg: Option<i64> = std::str::from_utf8(&raw[ns..i]).ok().and_then(|a| a.parse().ok());
                    if i < n && raw[i] == b' ' {
                        i += 1;
                    }
                    match word {
                        b"fonttbl"
                        | b"colortbl"
                        | b"stylesheet"
                        | b"info"
                        | b"pict"
                        | b"object"
                        | b"header"
                        | b"footer"
                        | b"headerl"
                        | b"headerr"
                        | b"footerl"
                        | b"footerr"
                        | b"listtable"
                        | b"listoverridetable"
                        | b"rsidtbl"
                        | b"generator"
                        | b"xmlnstbl"
                        | b"themedata"
                        | b"colorschememapping"
                        | b"datastore"
                        | b"latentstyles"
                        | b"pgdsctbl"
                        | b"revtbl"
                        | b"fldinst" => {
                            if let Some(t) = stack.last_mut() {
                                t.0 = true;
                            }
                        }
                        b"uc" => {
                            if let Some(t) = stack.last_mut() {
                                t.1 = arg.unwrap_or(1).clamp(0, 8) as usize;
                            }
                        }
                        b"u" if !skip => {
                            let v = arg.unwrap_or(0);
                            let v = if v < 0 { v + 65536 } else { v };
                            if let Some(ch) = char::from_u32(v as u32) {
                                out.push(ch);
                            }
                            skip_after_u = stack.last().map_or(1, |t| t.1);
                        }
                        b"par" | b"line" | b"row" | b"sect" | b"page" if !skip => out.push('\n'),
                        b"tab" | b"cell" if !skip => out.push(' '),
                        _ => {}
                    }
                    continue;
                }
                match c {
                    b'*' => {
                        if let Some(t) = stack.last_mut() {
                            t.0 = true;
                        }
                        i += 1;
                    }
                    b'\'' => {
                        let h = raw.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
                        i += 3;
                        if skip_after_u > 0 {
                            skip_after_u -= 1;
                        } else if let (Some(b), false) = (h, skip) {
                            // Windows-1252 for the common Western range; other code pages approximate.
                            out.push(if b < 0x80 { b as char } else { cp1252(b) });
                        }
                    }
                    b'\n' | b'\r' => {
                        if !skip {
                            out.push('\n');
                        }
                        i += 1;
                    }
                    b'~' => {
                        if !skip {
                            out.push(' ');
                        }
                        i += 1;
                    }
                    _ => {
                        if !skip && matches!(c, b'\\' | b'{' | b'}') {
                            out.push(c as char);
                        }
                        i += 1;
                    }
                }
            }
            b'\r' | b'\n' => i += 1,
            b => {
                i += 1;
                if skip_after_u > 0 {
                    skip_after_u -= 1;
                } else if !skip {
                    out.push(if b < 0x80 { b as char } else { cp1252(b) });
                }
            }
        }
    }
    out
}

fn zip_xml(path: &Path, want: impl Fn(&str) -> bool) -> Option<String> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).ok()?).ok()?;
    let mut out = String::new();
    let mut names: Vec<String> = z.file_names().filter(|n| want(n)).map(str::to_string).collect();
    names.sort_by_key(|n| (n.len(), n.clone())); // slide2 before slide10
                                                 // One budget for the whole document, not per part.
    let mut budget: u64 = 24 * 1024 * 1024;
    let mut raw = Vec::new();
    for n in names {
        if budget == 0 {
            break;
        }
        raw.clear();
        let Ok(part) = z.by_name(&n) else { continue };
        if part.take(budget).read_to_end(&mut raw).is_err() {
            continue;
        }
        budget -= raw.len() as u64;
        xml_text(&String::from_utf8_lossy(&raw), &mut out);
        out.push('\n');
    }
    Some(out)
}

/// Strip XML tags. Paragraph ends become newlines; runs inside a word are joined.
fn xml_text(xml: &str, out: &mut String) {
    let mut rest = xml;
    while let Some(lt) = rest.find('<') {
        decode_entities(&rest[..lt], out);
        let Some(gt) = rest[lt..].find('>') else { break };
        let tag = &rest[lt + 1..lt + gt];
        let local = tag.trim_start_matches('/').split([' ', '/', '>']).next().unwrap_or("");
        let local = local.rsplit(':').next().unwrap_or(local);
        if tag.starts_with('/') && matches!(local, "p" | "si" | "tr") || matches!(local, "br" | "cr") {
            out.push('\n');
        } else if matches!(local, "tab" | "tc") {
            out.push(' ');
        }
        rest = &rest[lt + gt + 1..];
    }
    decode_entities(rest, out);
}

pub(crate) fn decode_entities(s: &str, out: &mut String) {
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp..];
        // Look only a few bytes ahead: searching the whole rest for ';' is quadratic.
        let semi = after.as_bytes()[..after.len().min(12)].iter().position(|&c| c == b';').filter(|&i| i <= 10);
        let decoded = semi.and_then(|i| match &after[1..i] {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            e if e.starts_with("#x") => u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        });
        match (decoded, semi) {
            (Some(c), Some(i)) => {
                out.push(c);
                rest = &after[i + 1..];
            }
            _ => {
                out.push('&');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
}

/// Unique lowercase words; camelCase and letter/digit parts are added too
/// (`InvoiceService` → invoiceservice, invoice, service). `snake_case` splits on `_`.
pub fn tokenize(text: &str, out: &mut Vec<String>) {
    let mut seen: FxHashSet<String> = FxHashSet::default();
    for word in text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        if out.len() >= MAX_TOKENS_PER_DOC {
            return;
        }
        add_token(word, &mut seen, out);
        let parts = word_parts(word);
        if parts.len() > 1 {
            for p in parts {
                add_token(p, &mut seen, out);
            }
        }
    }
}

fn add_token(w: &str, seen: &mut FxHashSet<String>, out: &mut Vec<String>) {
    let n = w.chars().count();
    let digits = w.chars().all(|c| c.is_ascii_digit());
    if !(MIN_TOKEN..=MAX_TOKEN).contains(&n) || (digits && n < 4) || out.len() >= MAX_TOKENS_PER_DOC {
        return;
    }
    let lw = w.to_lowercase();
    if !seen.contains(&lw) {
        seen.insert(lw.clone());
        out.push(lw);
    }
}

/// Split at lower→Upper and letter↔digit boundaries.
fn word_parts(w: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut prev: Option<char> = None;
    for (i, c) in w.char_indices() {
        if let Some(p) = prev {
            if (p.is_lowercase() && c.is_uppercase()) || (p.is_alphabetic() != c.is_alphabetic()) {
                parts.push(&w[start..i]);
                start = i;
            }
        }
        prev = Some(c);
    }
    parts.push(&w[start..]);
    parts
}

#[derive(Clone, Debug)]
pub struct Doc {
    pub path: String,
    pub mtime: i64,
}

#[derive(Default)]
pub struct ContentIndex {
    dict: Vec<Box<str>>,
    offs: Vec<u32>,
    post: Vec<u8>,
    pub docs: Vec<Doc>,
}

/// Lowercase alphanumeric part of a query term, if long enough to search contents.
pub fn content_term(t: &str) -> Option<String> {
    let s: String = t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    (s.chars().count() >= MIN_TOKEN).then_some(s)
}

impl ContentIndex {
    pub fn len(&self) -> usize {
        self.docs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }

    pub fn memory_bytes(&self) -> usize {
        self.post.capacity() + self.offs.capacity() * 4 + self.dict.iter().map(|w| w.len() + 16).sum::<usize>() + self.docs.iter().map(|d| d.path.len() + 32).sum::<usize>()
    }

    fn postings(&self, tid: usize, out: &mut Vec<u32>) {
        let mut r = Reader { d: &self.post[self.offs[tid] as usize..self.offs[tid + 1] as usize], p: 0 };
        let mut doc = 0u32;
        while r.p < r.d.len() {
            match r.varint() {
                Some(d) => {
                    doc += d as u32;
                    out.push(doc);
                }
                None => break,
            }
        }
    }

    /// Documents containing words starting with every term. Returns (total, first `limit` doc ids).
    pub fn query(&self, terms: &[String], limit: usize) -> (usize, Vec<u32>) {
        let mut acc: Option<Vec<u32>> = None;
        for t in terms {
            let lo = self.dict.partition_point(|w| w.as_ref() < t.as_str());
            let mut docs = Vec::new();
            for tid in (lo..self.dict.len()).take_while(|&i| self.dict[i].starts_with(t.as_str())).take(MAX_TOKENS_PER_TERM) {
                self.postings(tid, &mut docs);
            }
            docs.sort_unstable();
            docs.dedup();
            acc = Some(match acc {
                None => docs,
                Some(prev) => intersect(&prev, &docs),
            });
            if acc.as_ref().is_some_and(|a| a.is_empty()) {
                break;
            }
        }
        let mut v = acc.unwrap_or_default();
        v.retain(|&d| (d as usize) < self.docs.len()); // a damaged index file must not index past the end
        let total = v.len();
        v.truncate(limit);
        (total, v)
    }

    /// Build from string tokens (tests and small inputs).
    pub fn build(docs: Vec<(Doc, Vec<String>)>) -> ContentIndex {
        let mut words = Interner::default();
        let docs = docs.into_iter().map(|(d, toks)| (d, toks.iter().map(|t| words.id(t)).collect())).collect();
        Self::build_ids(words, docs)
    }

    /// Build from interned word ids. Each document's ids must be unique. Memory
    /// during the build: 4 bytes per word-in-document on top of the inputs (a
    /// counting sort, no (word, doc) pair list).
    fn build_ids(words: Interner, docs: Vec<(Doc, Vec<u32>)>) -> ContentIndex {
        let words = words.words;
        let mut count = vec![0u32; words.len()];
        for (_, toks) in &docs {
            for &t in toks {
                count[t as usize] += 1;
            }
        }
        // Sorted dictionary: prefixes are contiguous.
        let mut order: Vec<u32> = (0..words.len() as u32).filter(|&w| count[w as usize] > 0).collect();
        order.par_sort_unstable_by(|&a, &b| words[a as usize].cmp(&words[b as usize]));
        let mut rank = vec![u32::MAX; words.len()];
        let mut start = Vec::with_capacity(order.len() + 1);
        let mut at = 0usize;
        for (r, &w) in order.iter().enumerate() {
            rank[w as usize] = r as u32;
            start.push(at);
            at += count[w as usize] as usize;
        }
        start.push(at);
        drop(count);
        // Documents are visited in order, so every posting list comes out sorted.
        let mut flat = vec![0u32; at];
        let mut cursor = start.clone();
        let mut out_docs = Vec::with_capacity(docs.len());
        for (di, (doc, toks)) in docs.into_iter().filter(|(_, t)| !t.is_empty()).enumerate() {
            for t in toks {
                let r = rank[t as usize] as usize;
                flat[cursor[r]] = di as u32;
                cursor[r] += 1;
            }
            out_docs.push(doc);
        }
        drop(cursor);
        let mut offs = Vec::with_capacity(order.len() + 1);
        let mut post = Vec::with_capacity(at + at / 2);
        for r in 0..order.len() {
            offs.push(post.len() as u32);
            let mut prev = 0u32;
            for &d in &flat[start[r]..start[r + 1]] {
                put_varint(&mut post, (d - prev) as u64);
                prev = d;
            }
        }
        offs.push(post.len() as u32);
        post.shrink_to_fit();
        let mut words = words;
        let dict: Vec<Box<str>> = order.iter().map(|&w| std::mem::take(&mut words[w as usize])).collect();
        ContentIndex { dict, offs, post, docs: out_docs }
    }
}

/// Words stored once; documents refer to them by id.
#[derive(Default)]
struct Interner {
    map: FxHashMap<Box<str>, u32>,
    words: Vec<Box<str>>,
}

impl Interner {
    fn id(&mut self, w: &str) -> u32 {
        if let Some(&id) = self.map.get(w) {
            return id;
        }
        let id = self.words.len() as u32;
        let b: Box<str> = w.into();
        self.words.push(b.clone());
        self.map.insert(b, id);
        id
    }
}

fn intersect(a: &[u32], b: &[u32]) -> Vec<u32> {
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                out.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    out
}

const INDEX_MAGIC: &[u8; 8] = b"SEEKCIX\0";
const INDEX_VERSION: u32 = 1;

impl ContentIndex {
    /// Write the finished index (what search needs, nothing else), for the
    /// separate document-reading process to hand over to the app.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let tmp = path.with_extension("idx.tmp");
        let mut f = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&tmp)?);
        let mut head = Vec::new();
        head.extend_from_slice(INDEX_MAGIC);
        head.extend_from_slice(&INDEX_VERSION.to_le_bytes());
        put_varint(&mut head, self.dict.len() as u64);
        f.write_all(&head)?;
        let mut buf = Vec::with_capacity(1 << 16);
        for w in &self.dict {
            put_str(&mut buf, w);
            if buf.len() > 1 << 15 {
                f.write_all(&buf)?;
                buf.clear();
            }
        }
        for &o in &self.offs {
            put_varint(&mut buf, o as u64);
            if buf.len() > 1 << 15 {
                f.write_all(&buf)?;
                buf.clear();
            }
        }
        put_varint(&mut buf, self.post.len() as u64);
        f.write_all(&buf)?;
        buf.clear();
        f.write_all(&self.post)?;
        put_varint(&mut buf, self.docs.len() as u64);
        for d in &self.docs {
            put_str(&mut buf, &d.path);
            buf.extend_from_slice(&d.mtime.to_le_bytes());
            if buf.len() > 1 << 15 {
                f.write_all(&buf)?;
                buf.clear();
            }
        }
        f.write_all(&buf)?;
        f.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&tmp, path)
    }

    /// Read what [`save`](Self::save) wrote; `None` if missing or damaged. Every
    /// count is checked against the file size and every posting range against
    /// the postings, so a damaged file can't cause a panic later.
    pub fn load(path: &Path) -> Option<ContentIndex> {
        let data = std::fs::read(path).ok()?;
        let mut r = Reader { d: &data, p: 0 };
        if r.take(8)? != INDEX_MAGIC || r.u32()? != INDEX_VERSION {
            return None;
        }
        let nwords = r.varint()? as usize;
        if nwords > data.len() {
            return None;
        }
        let mut dict = Vec::with_capacity(nwords);
        for _ in 0..nwords {
            dict.push(Box::<str>::from(r.str()?));
        }
        let mut offs = Vec::with_capacity(nwords + 1);
        for _ in 0..=nwords {
            offs.push(u32::try_from(r.varint()?).ok()?);
        }
        let npost = r.varint()? as usize;
        let post = r.take(npost)?.to_vec();
        if offs.windows(2).any(|w| w[0] > w[1]) || offs.last().is_some_and(|&l| l as usize > post.len()) {
            return None;
        }
        let ndocs = r.varint()? as usize;
        if ndocs > data.len() {
            return None;
        }
        let mut docs = Vec::with_capacity(ndocs);
        for _ in 0..ndocs {
            let path = r.str()?.to_string();
            let mtime = r.i64()?;
            docs.push(Doc { path, mtime });
        }
        Some(ContentIndex { dict, offs, post, docs })
    }
}

const CACHE_MAGIC: &[u8; 8] = b"SEEKTXT\0";
/// 2: documents were cut at 3,000 words in version 1, so re-read them whole.
/// 3: Excel files gained numbers and inline text, so re-read them.
const CACHE_VERSION: u32 = 3;

/// The previous run's words, by path: (modified time, ids into `words`).
#[derive(Default)]
struct Cached {
    words: Vec<Box<str>>,
    docs: FxHashMap<String, (i64, Vec<u32>)>,
}

fn load_cache(path: &Path) -> Cached {
    let Ok(data) = std::fs::read(path) else { return Cached::default() };
    let parse = || -> Option<Cached> {
        let mut r = Reader { d: &data, p: 0 };
        if r.take(8)? != CACHE_MAGIC || r.u32()? != CACHE_VERSION {
            return None;
        }
        // Counts come from the file: never reserve more than its size allows.
        let nwords = r.varint()? as usize;
        let mut words = Vec::with_capacity(nwords.min(data.len() / 2));
        for _ in 0..nwords {
            words.push(Box::<str>::from(r.str()?));
        }
        let ndocs = r.varint()? as usize;
        let mut docs = FxHashMap::default();
        docs.reserve(ndocs.min(data.len() / 10).min(MAX_DOCS));
        for _ in 0..ndocs {
            let path = r.str()?.to_string();
            let mtime = r.i64()?;
            let n = r.varint()? as usize;
            let mut toks = Vec::with_capacity(n.min(MAX_TOKENS_PER_DOC).min(data.len()));
            for _ in 0..n {
                let id = r.varint()?;
                if id >= words.len() as u64 {
                    return None;
                }
                toks.push(id as u32);
            }
            docs.insert(path, (mtime, toks));
        }
        Some(Cached { words, docs })
    };
    parse().unwrap_or_default()
}

fn save_cache(path: &Path, words: &[Box<str>], docs: &[(Doc, Vec<u32>)]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("bin.tmp");
    let mut f = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&tmp)?);
    let mut buf = Vec::with_capacity(1 << 16);
    buf.extend_from_slice(CACHE_MAGIC);
    buf.extend_from_slice(&CACHE_VERSION.to_le_bytes());
    put_varint(&mut buf, words.len() as u64);
    for w in words {
        put_str(&mut buf, w);
        if buf.len() > 1 << 15 {
            f.write_all(&buf)?;
            buf.clear();
        }
    }
    put_varint(&mut buf, docs.len() as u64);
    for (d, toks) in docs {
        put_str(&mut buf, &d.path);
        buf.extend_from_slice(&d.mtime.to_le_bytes());
        put_varint(&mut buf, toks.len() as u64);
        for &t in toks {
            put_varint(&mut buf, t as u64);
        }
        if buf.len() > 1 << 15 {
            f.write_all(&buf)?;
            buf.clear();
        }
    }
    f.write_all(&buf)?;
    f.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    std::fs::rename(&tmp, path)
}

/// Document list handed to the worker process: one `mtime<TAB>path` per line.
pub fn write_doc_list(files: &[Doc], path: &Path) -> std::io::Result<()> {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    for d in files {
        writeln!(f, "{}\t{}", d.mtime, d.path)?;
    }
    f.into_inner().map_err(|e| e.into_error())?.sync_all()
}

pub fn read_doc_list(path: &Path) -> Option<Vec<Doc>> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(text.lines().filter_map(|l| l.split_once('\t')).filter_map(|(m, p)| Some(Doc { path: p.to_string(), mtime: m.parse().ok()? })).collect())
}

/// Body of the separate document-reading process: read the list, extract text
/// (reusing `cache`), write the finished index to `out` and exit. All the memory
/// used while reading documents is returned to the OS when the process ends, and
/// a document that crashes the parser can't take the app down with it.
pub fn run_worker(list: &Path, cache: &Path, out: &Path) -> bool {
    let Some(files) = read_doc_list(list) else { return false };
    let (cancel, progress) = (AtomicBool::new(false), AtomicUsize::new(0));
    match build_index(files, cache, &cancel, &progress) {
        Some(ci) => ci.save(out).is_ok(),
        None => false,
    }
}

/// Extract (or reuse cached) text for `files` and build the index.
/// Runs on a small dedicated pool so it never competes with search.
///
/// Files are read in chunks: a chunk's words exist as strings only until they are
/// interned, so peak memory is the interned dictionary plus 4 bytes per
/// word-in-document, not one heap string per word.
pub fn build_index(files: Vec<Doc>, cache: &Path, cancel: &AtomicBool, progress: &AtomicUsize) -> Option<ContentIndex> {
    let mut old = load_cache(cache);
    let threads = (std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4) / 4).max(1);
    // Large stacks: deeply nested PDFs recurse deeply in the parser, and a stack
    // overflow aborts the whole process (catch_unwind cannot stop it).
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).stack_size(64 << 20).thread_name(|i| format!("seek-content-{i}")).build().ok()?;
    let mut files = files;
    files.truncate(MAX_DOCS);
    let mut words = Interner::default();
    let mut old_map = vec![u32::MAX; old.words.len()];
    let mut docs: Vec<(Doc, Vec<u32>)> = Vec::with_capacity(files.len());
    let mut files = files.into_iter().peekable();
    while files.peek().is_some() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let chunk: Vec<Doc> = files.by_ref().take(256).collect();
        // `None`: unchanged since the cached run.
        let read: Vec<(Doc, Option<Vec<String>>)> = pool.install(|| {
            chunk
                .into_par_iter()
                .map(|d| {
                    progress.fetch_add(1, Ordering::Relaxed);
                    if cancel.load(Ordering::Relaxed) || old.docs.get(&d.path).is_some_and(|(mt, _)| *mt == d.mtime) {
                        return (d, None);
                    }
                    // Files with no text (scanned PDFs) or that fail to parse are kept with an
                    // empty word list, so they are not parsed again until they change.
                    let mut toks = Vec::new();
                    if let Some(text) = Path::new(&d.path).extension().and_then(|e| extract(Path::new(&d.path), &e.to_string_lossy().to_lowercase())) {
                        tokenize(&text, &mut toks);
                    }
                    (d, Some(toks))
                })
                .collect()
        });
        for (d, toks) in read {
            let ids = match toks {
                Some(toks) => toks.iter().map(|t| words.id(t)).collect(),
                None => match old.docs.remove(&d.path) {
                    Some((_, ids)) => ids
                        .into_iter()
                        .map(|o| {
                            let slot = &mut old_map[o as usize];
                            if *slot == u32::MAX {
                                *slot = words.id(&old.words[o as usize]);
                            }
                            *slot
                        })
                        .collect(),
                    None => continue, // cancelled mid-chunk
                },
            };
            docs.push((d, ids));
        }
    }
    drop(old);
    drop(old_map);
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    words.map = FxHashMap::default(); // only `words` is needed from here on
    if let Err(e) = save_cache(cache, &words.words, &docs) {
        log::warn!("could not save content cache: {e}");
    }
    Some(ContentIndex::build_ids(words, docs))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(p: &str) -> Doc {
        Doc { path: p.into(), mtime: 1 }
    }

    /// A small valid PDF with one line of text per page (offsets computed, so any reader accepts it).
    pub(crate) fn make_pdf(pages: &[&str]) -> Vec<u8> {
        let n = pages.len();
        let mut objs: Vec<String> = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            format!("<< /Type /Pages /Count {n} /Kids [{}] >>", (0..n).map(|i| format!("{} 0 R", 4 + i * 2)).collect::<Vec<_>>().join(" ")),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        ];
        for (i, text) in pages.iter().enumerate() {
            objs.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>", 5 + i * 2));
            let stream = format!("BT /F1 12 Tf 20 100 Td ({text}) Tj ET");
            objs.push(format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()));
        }
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for off in offsets {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
        out
    }

    #[test]
    fn preview_reads_only_the_first_pages() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("five.pdf");
        std::fs::write(&p, make_pdf(&["alpha", "bravo", "charlie", "delta", "echo"])).unwrap();
        let first = pdf_first_pages(&p, 3).unwrap();
        assert!(first.contains("alpha") && first.contains("charlie"), "{first:?}");
        assert!(!first.contains("delta") && !first.contains("echo"), "{first:?}");
        // The whole-file path (used for the search index) still sees every page.
        assert!(extract(&p, "pdf").unwrap().contains("echo"));
        assert!(!in_pdf_parser());
    }

    #[test]
    fn malformed_pdf_is_skipped_and_flag_is_reset() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("broken.pdf");
        std::fs::write(&p, b"%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 9 0 R >> endobj\ntrailer << /Root 1 0 R >>\n%%EOF").unwrap();
        assert_eq!(extract(&p, "pdf").filter(|t| !t.trim().is_empty()), None);
        assert!(!in_pdf_parser());
    }

    #[test]
    fn empty_documents_are_cached_and_not_reread() {
        let d = tempfile::tempdir().unwrap();
        let empty = d.path().join("blank.txt");
        std::fs::write(&empty, "   ").unwrap();
        let cache = d.path().join("content.bin");
        let files = vec![Doc { path: empty.to_string_lossy().into(), mtime: 5 }];
        let (c, p) = (AtomicBool::new(false), AtomicUsize::new(0));
        let ci = build_index(files.clone(), &cache, &c, &p).unwrap();
        assert!(ci.is_empty());
        // Kept in the cache with no words, at the same modified time.
        assert_eq!(load_cache(&cache).docs.get(&files[0].path), Some(&(5, Vec::new())));
        // Not read again: replace the file's text without changing the recorded mtime.
        std::fs::write(&empty, "zanzibar").unwrap();
        assert!(build_index(files, &cache, &c, &p).unwrap().is_empty());
    }

    #[test]
    fn worker_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a.md");
        std::fs::write(&a, "zanzibar offsite notes").unwrap();
        let files = vec![Doc { path: a.to_string_lossy().into(), mtime: 7 }];
        let (list, cache, out) = (d.path().join("list"), d.path().join("c.bin"), d.path().join("c.idx"));
        write_doc_list(&files, &list).unwrap();
        assert!(run_worker(&list, &cache, &out));
        let ci = ContentIndex::load(&out).unwrap();
        assert_eq!(ci.query(&["zanz".into()], 10), (1, vec![0]));
        assert_eq!(ci.docs[0].mtime, 7);
        // Damaged files are refused, not trusted.
        let mut bytes = std::fs::read(&out).unwrap();
        bytes.truncate(bytes.len() - 3);
        std::fs::write(&out, &bytes).unwrap();
        assert!(ContentIndex::load(&out).is_none());
    }

    #[test]
    fn hostile_inputs_are_cheap() {
        // Entities: one '&' after another used to rescan the rest of the text each time.
        let amps = "&".repeat(2_000_000);
        let t = std::time::Instant::now();
        let mut out = String::new();
        decode_entities(&amps, &mut out);
        assert_eq!(out.len(), amps.len());
        assert!(t.elapsed() < std::time::Duration::from_secs(2), "{:?}", t.elapsed());

        // Deep nesting would overflow lopdf's stack (an abort, not a panic).
        let mut deep = b"%PDF-1.4\n1 0 obj ".to_vec();
        deep.extend(std::iter::repeat_n(b'[', 100_000));
        assert!(!pdf_is_safe(&deep));
        // Brackets inside strings and comments don't count.
        let mut fine = b"%PDF-1.4\n%[[[[[[\n1 0 obj (".to_vec();
        fine.extend(std::iter::repeat_n(b'[', 1000));
        fine.extend_from_slice(b") [ << /A [1 2] >> ] endobj");
        assert!(pdf_is_safe(&fine));
        assert!(pdf_is_safe(&make_pdf(&["Hello"])));

        // A small stream that inflates to a huge size.
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        std::io::Write::write_all(&mut z, &vec![0u8; 200 * 1024 * 1024]).unwrap();
        let bomb_data = z.finish().unwrap();
        let mut bomb = b"%PDF-1.4\n1 0 obj << /Filter /FlateDecode /Length 1 >>\nstream\n".to_vec();
        bomb.extend_from_slice(&bomb_data);
        bomb.extend_from_slice(b"\nendstream endobj");
        assert!(bomb.len() < 1024 * 1024);
        assert!(!pdf_is_safe(&bomb));
    }

    #[test]
    fn tokenizer() {
        let mut t = Vec::new();
        tokenize("public class InvoiceService { int total_due = 42; } Invoice invoice", &mut t);
        for w in ["invoiceservice", "invoice", "service", "public", "class", "total", "due"] {
            assert!(t.contains(&w.to_string()), "{w} missing from {t:?}");
        }
        assert!(!t.contains(&"42".to_string()));
        assert_eq!(t.iter().filter(|w| *w == "invoice").count(), 1);
    }

    #[test]
    fn words_at_the_end_of_long_documents_are_indexed() {
        let mut text: String = (0..20_000).map(|i| format!("word{i:05}x ")).collect();
        text.push_str("zanzibarfinale");
        let mut toks = Vec::new();
        tokenize(&text, &mut toks);
        assert!(toks.iter().any(|t| t == "zanzibarfinale"), "last word missing of {}", toks.len());
    }

    #[test]
    fn query_prefix_and_intersection() {
        let mk = |s: &str| {
            let mut v = Vec::new();
            tokenize(s, &mut v);
            v
        };
        let ci = ContentIndex::build(vec![(doc("a"), mk("quarterly invoice for acme")), (doc("b"), mk("inventory list for acme")), (doc("c"), mk("nothing relevant"))]);
        assert_eq!(ci.query(&["inv".into()], 10), (2, vec![0, 1]));
        assert_eq!(ci.query(&["invoice".into(), "acme".into()], 10), (1, vec![0]));
        assert_eq!(ci.query(&["zzz".into()], 10).0, 0);
    }

    #[test]
    fn xml_and_decode() {
        let mut s = String::new();
        xml_text(r#"<w:p><w:r><w:t>Inv</w:t></w:r><w:r><w:t>oice &amp; co</w:t></w:r></w:p><w:p><w:t>next</w:t></w:p>"#, &mut s);
        assert_eq!(s, "Invoice & co\nnext\n");
        assert_eq!(decode_text(b"caf\xe9", false).unwrap(), "café");
        assert_eq!(decode_text(&[0xFF, 0xFE, b'h', 0, b'i', 0], false).unwrap(), "hi");
        assert!(decode_text(b"a\0b", false).is_none());
        assert_eq!(decode_text("ab\u{e9}".as_bytes().split_last().unwrap().1, true).unwrap(), "ab");
    }

    #[test]
    fn office_variants_and_rtf() {
        assert_eq!(office_family("docm"), Some("docx"));
        assert_eq!(office_family("ppsx"), Some("pptx"));
        assert_eq!(office_family("xltx"), Some("xlsx"));
        assert_eq!(office_family("ods"), Some("ods"));
        assert_eq!(office_family("doc"), None, "legacy binary Word is not a zip package");
        assert!(indexable("xlsm") && indexable("rtf") && indexable("odp"));

        let rtf = br#"{\rtf1\ansi\deff0{\fonttbl{\f0 Arial;}}{\colortbl;\red0\green0\blue0;}{\*\generator Writer;}
\pard Quarterly invoice\par Caf\'e9 \u8211? na\'efve\tab 5\par {\pict\pngblip 89504e47}\cell}"#;
        let t = rtf_text(rtf);
        assert!(t.contains("Quarterly invoice\n"), "{t:?}");
        assert!(t.contains("Café – naïve 5"), "{t:?}");
        assert!(!t.contains("Arial") && !t.contains("Writer") && !t.contains("89504e47"), "tables and pictures are skipped: {t:?}");
        // Unbalanced or hostile input stays cheap and does not panic.
        let deep = "{".repeat(100_000) + "x";
        assert_eq!(rtf_text(deep.as_bytes()).trim(), "x");
        let _ = rtf_text(b"\\u\\'zz\\");

        // A sheet with inline strings (no shared-strings table), as written by many non-Excel tools.
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("inline.xlsm");
        {
            use std::io::Write;
            let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            z.start_file("xl/workbook.xml", o).unwrap();
            z.write_all(br#"<workbook xmlns:r="r"><sheets><sheet name="Stock" sheetId="1" r:id="rId1"/></sheets></workbook>"#).unwrap();
            z.start_file("xl/_rels/workbook.xml.rels", o).unwrap();
            z.write_all(br#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#).unwrap();
            z.start_file("xl/worksheets/sheet1.xml", o).unwrap();
            z.write_all(br#"<worksheet><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Speaker</t></is></c><c r="B1"><v>349</v></c></row></sheetData></worksheet>"#).unwrap();
            z.finish().unwrap();
        }
        let t = extract(&p, "xlsm").unwrap();
        assert!(t.contains("Speaker") && t.contains("349"), "{t:?}");
    }

    #[test]
    fn docx_roundtrip_and_cache() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("t.docx");
        {
            let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
            z.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b"<w:document><w:p><w:t>Quarterly invoice</w:t></w:p></w:document>").unwrap();
            z.finish().unwrap();
        }
        assert_eq!(extract(&p, "docx").unwrap().trim(), "Quarterly invoice");
        let cache = d.path().join("c.bin");
        let (c, n) = (AtomicBool::new(false), AtomicUsize::new(0));
        let files = vec![Doc { path: p.to_string_lossy().into(), mtime: 5 }];
        let ci = build_index(files.clone(), &cache, &c, &n).unwrap();
        assert_eq!(ci.query(&["quart".into()], 5).0, 1);
        std::fs::remove_file(&p).unwrap(); // second build must come from cache
        let ci = build_index(files, &cache, &c, &n).unwrap();
        assert_eq!(ci.query(&["invoice".into()], 5).0, 1);
    }

    #[test]
    fn office_variants_and_excel_cells() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("t.xlsm");
        {
            let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
            for (name, data) in [
                ("xl/workbook.xml", &br#"<workbook><sheets><sheet name="S" r:id="rId1"/></sheets></workbook>"#[..]),
                ("xl/_rels/workbook.xml.rels", br#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#),
                (
                    "xl/worksheets/sheet1.xml",
                    br#"<worksheet><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Total</t></is></c><c r="B1"><v>1250.5</v></c></row></sheetData></worksheet>"#,
                ),
            ] {
                z.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
                z.write_all(data).unwrap();
            }
            z.finish().unwrap();
        }
        // Inline text and numbers, which the shared strings alone don't have.
        assert_eq!(extract(&p, "xlsm").unwrap(), "S\nTotal\t1250.5\n");
        for e in ["docm", "dotx", "xltx", "pptm", "ppsx", "doc", "xls", "ppt", "pps"] {
            assert!(indexable(e), "{e}");
        }
        assert!(!indexable("xlsb"));
    }
}
