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
/// Code, logs and data files (CSV, JSON…) keep the old limit: a folder of ID-filled
/// exports would otherwise add up to 60,000 words each to the index in memory.
const MAX_TOKENS_PER_DATA_FILE: usize = 3_000;
const PROSE_EXTS: &[&str] = &["txt", "md", "markdown", "rst", "org", "adoc", "tex"];

/// Distinct words to keep for a file with this (lowercase) extension.
fn token_cap(ext_lower: &str) -> usize {
    if TEXT_EXTS.contains(&ext_lower) && !PROSE_EXTS.contains(&ext_lower) {
        MAX_TOKENS_PER_DATA_FILE
    } else {
        MAX_TOKENS_PER_DOC
    }
}
const MAX_DOCS: usize = 250_000;
const MAX_TOKENS_PER_TERM: usize = 512;
const MIN_TOKEN: usize = 3;
const MAX_TOKEN: usize = 40;

/// Folders whose files hold keys and tokens, whatever they are called.
const SECRET_DIRS: &[&str] = &[".ssh", ".aws", ".gnupg", ".azure", ".kube", ".docker"];
/// Parts of a file name that say it holds passwords.
const SECRET_WORDS: &[&str] = &["password", "passwd", "wachtwoord", "secret", "credential"];

/// Files whose words must never end up in the document index: the index is plain
/// text on disk and outlives the file, so a password in it stays readable after
/// the file is gone. Their names are still found, and the preview still shows them.
pub fn secret(path: &str) -> bool {
    let mut parts = path.rsplit(['/', '\\']);
    let name = parts.next().unwrap_or(path).to_lowercase();
    name.ends_with(".env") || name.starts_with(".env.") || SECRET_WORDS.iter().any(|w| name.contains(w)) || parts.any(|dir| SECRET_DIRS.iter().any(|s| dir.eq_ignore_ascii_case(s)))
}

/// Choose the documents to read when there are more than [`MAX_DOCS`]: the most
/// recently changed ones, which are the ones people look for. `ids` are all
/// candidates in index order; `take` is called in that same order for each chosen
/// id. Returns how many candidates were left out
/// by the limit. Memory: 12 bytes per candidate, no paths, so a disk with
/// millions of documents costs megabytes here instead of a path string each.
pub fn newest_docs(ids: impl Iterator<Item = u32>, mtime: impl Fn(u32) -> i64, take: impl FnMut(u32)) -> usize {
    newest(ids, mtime, take, MAX_DOCS)
}

fn newest(ids: impl Iterator<Item = u32>, mtime: impl Fn(u32) -> i64, mut take: impl FnMut(u32), max: usize) -> usize {
    let mut all: Vec<(i64, u32)> = ids.map(|id| (mtime(id), id)).collect();
    let total = all.len();
    if total > max {
        // Newest first; the id breaks ties so the choice is the same on every run
        // and the cache of already-read documents keeps matching.
        all.select_nth_unstable_by(max, |a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        all.truncate(max);
        all.sort_unstable_by_key(|&(_, id)| id);
    }
    for &(_, id) in &all {
        take(id);
    }
    total - all.len()
}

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
/// absurd nesting and decompression bombs. Comments and stream bodies are skipped
/// so brackets inside them don't count.
///
/// lopdf reads objects at their xref offsets, so bytes this scan treats as a string
/// can be parsed as objects (a stray `(` between objects). Strings therefore may hold
/// no more than `PDF_MAX_NESTING` brackets either, and a `<` only starts a hex string
/// when hex digits follow.
/// shortcut: a stray `stream` keyword still hides what follows until `endstream`;
/// the document reader process skips a file that kills it, upgrade if that shows up.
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
                let (mut level, mut brackets) = (0u32, 0u32);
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
                        b'[' => brackets += 1,
                        b'<' if b.get(i + 1) == Some(&b'<') => brackets += 1,
                        _ => {}
                    }
                    if brackets > PDF_MAX_NESTING {
                        return false;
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
                let mut j = i + 1;
                while j < b.len() && (b[j].is_ascii_hexdigit() || b[j].is_ascii_whitespace()) {
                    j += 1;
                }
                if b.get(j) == Some(&b'>') {
                    i = j;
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
                // The stream's dictionary: back to its `obj` keyword.
                let window = &b[i.saturating_sub(64 * 1024)..i];
                let dict = rfind(window, b"obj").map_or(window, |o| &window[o..]);
                match stream_inflated(dict, &b[start..end]) {
                    Some(n) => {
                        inflated += n;
                        if inflated > PDF_MAX_INFLATED {
                            return false;
                        }
                    }
                    None => return false,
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

/// Bytes lopdf may inflate this stream to, or `None` if it is unsafe to let lopdf
/// at it. lopdf decodes FlateDecode, LZWDecode and ASCII85Decode, in a chain, and
/// never decompresses images.
fn stream_inflated(dict: &[u8], data: &[u8]) -> Option<u64> {
    let count = |name: &[u8]| dict.windows(name.len()).filter(|w| *w == name).count();
    let flate = count(b"FlateDecode");
    // shortcut: LZW and filter chains are refused rather than measured; they are
    // rare in PDFs written since about 2000. Measure them if users miss such files.
    if count(b"LZWDecode") > 0 || flate > 1 || (flate == 1 && count(b"ASCII85Decode") > 0) {
        return None;
    }
    if flate == 0 || is_image(dict) {
        return Some(0);
    }
    if find(dict, b"ObjStm").is_some() {
        // Objects packed in a compressed stream: lopdf parses them at load, so they
        // get the same nesting check.
        let mut out = Vec::new();
        flate2::read::ZlibDecoder::new(data).take(PDF_MAX_STREAM + 1).read_to_end(&mut out).ok()?;
        return (out.len() as u64 <= PDF_MAX_STREAM && pdf_is_safe(&out)).then_some(out.len() as u64);
    }
    let n = inflated_len(data, PDF_MAX_STREAM + 1);
    (n <= PDF_MAX_STREAM).then_some(n)
}

/// `/Subtype /Image` in the stream's own dictionary (one `/Subtype` only, so a
/// nested dictionary can't claim it for a stream that isn't an image).
fn is_image(dict: &[u8]) -> bool {
    let Some(at) = find(dict, b"/Subtype") else { return false };
    if find(&dict[at + 1..], b"/Subtype").is_some() {
        return false;
    }
    let rest = &dict[at + 8..];
    let rest = &rest[rest.iter().take_while(|c| c.is_ascii_whitespace()).count()..];
    rest.starts_with(b"/Image") && rest.get(6).is_none_or(|c| !c.is_ascii_alphanumeric())
}

fn rfind(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).rposition(|w| w == needle)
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
    let mut z = crate::office::open_package(path)?;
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

/// The finished index as one block of bytes: on the heap when it was just built in
/// this process, otherwise the index file mapped into memory. A mapped file costs
/// no private memory: Windows pages it in as it is searched and can drop the pages
/// again, where a copy on the heap stayed for as long as Seek ran.
enum Bytes {
    Heap(Vec<u8>),
    Map(memmap2::Mmap),
}

impl std::ops::Deref for Bytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Bytes::Heap(v) => v,
            Bytes::Map(m) => m,
        }
    }
}

/// Where each part of the index starts in [`Bytes`]. Tables of little-endian
/// numbers, then the texts they point into (see [`Parts::write`]).
#[derive(Clone, Copy)]
struct Layout {
    words: usize,
    docs: usize,
    /// `words + 1` offsets into `dict`: word `i` is `dict[o[i]..o[i + 1]]`. Sorted words.
    word_offs: usize,
    /// `words + 1` offsets into `post`, the same way.
    post_offs: usize,
    /// `docs + 1` offsets into `paths`.
    doc_offs: usize,
    /// `docs` modification times, 8 bytes each.
    mtimes: usize,
    /// (start, length) of the three blobs.
    dict: (usize, usize),
    paths: (usize, usize),
    post: (usize, usize),
}

pub struct ContentIndex {
    data: Bytes,
    lay: Layout,
}

/// Lowercase alphanumeric part of a query term, if long enough to search contents.
pub fn content_term(t: &str) -> Option<String> {
    let s: String = t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    (s.chars().count() >= MIN_TOKEN).then_some(s)
}

impl ContentIndex {
    pub fn len(&self) -> usize {
        self.lay.docs
    }

    pub fn is_empty(&self) -> bool {
        self.lay.docs == 0
    }

    /// Private memory held. A mapped file is not: the OS owns those pages.
    pub fn memory_bytes(&self) -> usize {
        match &self.data {
            Bytes::Heap(v) => v.capacity(),
            Bytes::Map(_) => 0,
        }
    }

    // Every read below is checked against the block and gives nothing when it
    // does not fit: the file is not verified when mapped (that would read all of
    // it), so a damaged one must give wrong answers at worst, never a panic.

    fn offset(&self, table: usize, i: usize) -> usize {
        let at = table + 4 * i;
        self.data.get(at..at + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()) as usize)
    }

    /// Entry `i` of a blob, by its offset table.
    fn span(&self, table: usize, i: usize, blob: (usize, usize)) -> &[u8] {
        let (a, b) = (self.offset(table, i), self.offset(table, i + 1));
        if a <= b && b <= blob.1 {
            self.data.get(blob.0 + a..blob.0 + b).unwrap_or(&[])
        } else {
            &[]
        }
    }

    fn word(&self, i: usize) -> &[u8] {
        self.span(self.lay.word_offs, i, self.lay.dict)
    }

    /// Path of document `d`; empty if `d` is out of range or the file is damaged.
    pub fn doc_path(&self, d: u32) -> &str {
        if d as usize >= self.lay.docs {
            return "";
        }
        std::str::from_utf8(self.span(self.lay.doc_offs, d as usize, self.lay.paths)).unwrap_or("")
    }

    pub fn doc_mtime(&self, d: u32) -> i64 {
        let at = self.lay.mtimes + 8 * d as usize;
        if d as usize >= self.lay.docs {
            return 0;
        }
        self.data.get(at..at + 8).map_or(0, |b| i64::from_le_bytes(b.try_into().unwrap()))
    }

    fn postings(&self, tid: usize, out: &mut Vec<u32>) {
        let mut r = Reader { d: self.span(self.lay.post_offs, tid, self.lay.post), p: 0 };
        let mut doc = 0u32;
        while r.p < r.d.len() {
            match r.varint() {
                Some(d) => {
                    doc = doc.wrapping_add(d as u32);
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
            let t = t.as_bytes();
            // First word not before the term: the words that start with it follow.
            let (mut lo, mut hi) = (0, self.lay.words);
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                if self.word(mid) < t {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            let mut docs = Vec::new();
            for tid in (lo..self.lay.words).take_while(|&i| self.word(i).starts_with(t)).take(MAX_TOKENS_PER_TERM) {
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
        v.retain(|&d| (d as usize) < self.lay.docs); // a damaged index file must not index past the end
        let total = v.len();
        v.truncate(limit);
        (total, v)
    }

    /// Build from string tokens (tests and small inputs).
    pub fn build(docs: Vec<(Doc, Vec<String>)>) -> ContentIndex {
        let mut words = Interner::default();
        let docs: Vec<(Doc, Vec<u32>)> = docs.into_iter().map(|(d, toks)| (d, toks.iter().map(|t| words.id(t)).collect())).collect();
        build_postings(&words, |visit| {
            for (d, ids) in &docs {
                visit(d, ids);
            }
            Ok(())
        })
        .and_then(ContentIndex::from_parts)
        .expect("in-memory build cannot fail")
    }
}

/// What [`build_postings`] produces, before it is laid out as an index.
struct Parts<'a> {
    words: &'a Interner,
    /// Ids of the words in use, sorted by word.
    order: Vec<u32>,
    /// `order.len() + 1` offsets into `post`.
    offs: Vec<u32>,
    post: Vec<u8>,
    docs: Vec<Doc>,
}

/// Turn documents (each a list of unique word ids) into the index. `pass` is called
/// three times and must hand over the same documents in the same order each time,
/// so they can be streamed from disk instead of held in memory. Memory: the
/// finished postings plus about 24 bytes per distinct word.
/// Something that hands over every document (with its word ids) once per call.
type Pass<'a> = dyn FnMut(&mut dyn FnMut(&Doc, &[u32])) -> std::io::Result<()> + 'a;

fn build_postings(words: &Interner, mut pass: impl FnMut(&mut dyn FnMut(&Doc, &[u32])) -> std::io::Result<()>) -> std::io::Result<Parts<'_>> {
    let n = words.len();
    // Pass 1: how many documents use each word; keep the documents that have words.
    let mut count = vec![0u32; n];
    let mut out_docs = Vec::new();
    pass(&mut |d, ids| {
        if ids.is_empty() {
            return;
        }
        for &t in ids {
            if let Some(c) = count.get_mut(t as usize) {
                *c += 1;
            }
        }
        out_docs.push(d.clone());
    })?;
    // Sorted dictionary: prefixes are contiguous.
    let mut order: Vec<u32> = (0..n as u32).filter(|&w| count[w as usize] > 0).collect();
    drop(count);
    order.par_sort_unstable_by(|&a, &b| words.get(a).cmp(words.get(b)));
    let mut rank = vec![u32::MAX; n];
    for (r, &w) in order.iter().enumerate() {
        rank[w as usize] = r as u32;
    }
    let m = order.len();
    // Documents are visited in order, so every posting list comes out sorted:
    // store the gaps between document numbers as varints.
    let each = |pass: &mut Pass, f: &mut dyn FnMut(usize, u32)| -> std::io::Result<u32> {
        let mut di = 0u32;
        pass(&mut |_, ids| {
            if ids.is_empty() {
                return;
            }
            for &t in ids {
                match rank.get(t as usize) {
                    Some(&r) if r != u32::MAX => f(r as usize, di),
                    _ => {}
                }
            }
            di += 1;
        })?;
        Ok(di)
    };
    // Pass 2: bytes each word's list takes.
    let (mut last, mut len) = (vec![0u32; m], vec![0u32; m]);
    let docs2 = each(&mut pass, &mut |r, di| {
        len[r] += varint_len((di - last[r]) as u64);
        last[r] = di;
    })?;
    let too_big = || std::io::Error::other("document index over 4 GB");
    let mut offs = Vec::with_capacity(m + 1);
    let mut at = 0u64;
    for &l in &len {
        offs.push(u32::try_from(at).map_err(|_| too_big())?);
        at += l as u64;
    }
    offs.push(u32::try_from(at).map_err(|_| too_big())?);
    drop(len);
    // Pass 3: write them.
    let mut post = vec![0u8; at as usize];
    let mut cursor: Vec<u32> = offs[..m].to_vec();
    last.fill(0);
    let docs3 = each(&mut pass, &mut |r, di| {
        let mut v = (di - last[r]) as u64;
        last[r] = di;
        let c = &mut cursor[r];
        while v >= 0x80 {
            post[*c as usize] = (v as u8) | 0x80;
            *c += 1;
            v >>= 7;
        }
        post[*c as usize] = v as u8;
        *c += 1;
    })?;
    if docs2 as usize != out_docs.len() || docs3 as usize != out_docs.len() || cursor.iter().zip(&offs[1..]).any(|(c, o)| c != o) {
        return Err(std::io::Error::other("documents changed between passes"));
    }
    Ok(Parts { words, order, offs, post, docs: out_docs })
}

fn varint_len(v: u64) -> u32 {
    (64 - (v | 1).leading_zeros()).div_ceil(7)
}

/// Words stored once, back to back in one string; documents refer to them by id.
#[derive(Default)]
struct Interner {
    text: String,
    spans: Vec<(u32, u32)>,
    table: hashbrown::HashTable<u32>,
}

fn fx(s: &str) -> u64 {
    use std::hash::BuildHasher;
    rustc_hash::FxBuildHasher.hash_one(s)
}

impl Interner {
    fn len(&self) -> usize {
        self.spans.len()
    }

    fn get(&self, id: u32) -> &str {
        let (o, l) = self.spans[id as usize];
        &self.text[o as usize..(o + l) as usize]
    }

    fn id(&mut self, w: &str) -> u32 {
        let Interner { text, spans, table } = self;
        let word = |i: &u32| {
            let (o, l) = spans[*i as usize];
            &text[o as usize..(o + l) as usize]
        };
        match table.entry(fx(w), |i| word(i) == w, |i| fx(word(i))) {
            hashbrown::hash_table::Entry::Occupied(e) => *e.get(),
            hashbrown::hash_table::Entry::Vacant(v) => {
                let id = spans.len() as u32;
                spans.push((text.len() as u32, w.len() as u32));
                text.push_str(w);
                v.insert(id);
                id
            }
        }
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
/// 2: fixed-width tables, so the file can be searched where it is mapped.
const INDEX_VERSION: u32 = 2;
const INDEX_HEAD: usize = 56;

impl Parts<'_> {
    /// The index file: header (magic, version, five counts), the offset tables,
    /// the modification times, then the words, the paths and the postings.
    fn write(&self, f: &mut impl Write) -> std::io::Result<()> {
        let too_big = || std::io::Error::other("document index over 4 GB");
        let table = |lens: &mut dyn Iterator<Item = usize>| -> std::io::Result<Vec<u8>> {
            let (mut out, mut at) = (Vec::new(), 0u64);
            out.extend_from_slice(&0u32.to_le_bytes());
            for l in lens {
                at += l as u64;
                out.extend_from_slice(&u32::try_from(at).map_err(|_| too_big())?.to_le_bytes());
            }
            Ok(out)
        };
        let word_offs = table(&mut self.order.iter().map(|&w| self.words.get(w).len()))?;
        let doc_offs = table(&mut self.docs.iter().map(|d| d.path.len()))?;
        let last = |t: &[u8]| u32::from_le_bytes(t[t.len() - 4..].try_into().unwrap()) as u64;
        let mut head = Vec::with_capacity(INDEX_HEAD);
        head.extend_from_slice(INDEX_MAGIC);
        head.extend_from_slice(&INDEX_VERSION.to_le_bytes());
        head.extend_from_slice(&0u32.to_le_bytes());
        for n in [self.order.len() as u64, self.docs.len() as u64, last(&word_offs), last(&doc_offs), self.post.len() as u64] {
            head.extend_from_slice(&n.to_le_bytes());
        }
        f.write_all(&head)?;
        f.write_all(&word_offs)?;
        for &o in &self.offs {
            f.write_all(&o.to_le_bytes())?;
        }
        f.write_all(&doc_offs)?;
        for d in &self.docs {
            f.write_all(&d.mtime.to_le_bytes())?;
        }
        for &w in &self.order {
            f.write_all(self.words.get(w).as_bytes())?;
        }
        for d in &self.docs {
            f.write_all(d.path.as_bytes())?;
        }
        f.write_all(&self.post)
    }

    /// Write the index file, for the separate document-reading process to hand
    /// over to the app. Straight to disk: no second copy of the postings.
    fn save(&self, path: &Path) -> std::io::Result<()> {
        let tmp = path.with_extension("idx.tmp");
        let mut f = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&tmp)?);
        self.write(&mut f)?;
        f.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&tmp, path)
    }
}

impl Layout {
    /// `None` unless the header is ours and the parts it announces fill the block exactly.
    fn parse(data: &[u8]) -> Option<Layout> {
        let mut r = Reader { d: data, p: 0 };
        if r.take(8)? != INDEX_MAGIC || r.u32()? != INDEX_VERSION {
            return None;
        }
        r.u32()?;
        let mut n = || usize::try_from(r.u64()?).ok().filter(|&v| v <= data.len());
        let (words, docs, dict_len, paths_len, post_len) = (n()?, n()?, n()?, n()?, n()?);
        let mut at = INDEX_HEAD;
        let mut part = |len: usize| {
            let start = at;
            at = at.checked_add(len)?;
            Some(start)
        };
        let lay = Layout {
            words,
            docs,
            word_offs: part((words + 1).checked_mul(4)?)?,
            post_offs: part((words + 1).checked_mul(4)?)?,
            doc_offs: part((docs + 1).checked_mul(4)?)?,
            mtimes: part(docs.checked_mul(8)?)?,
            dict: (part(dict_len)?, dict_len),
            paths: (part(paths_len)?, paths_len),
            post: (part(post_len)?, post_len),
        };
        (at == data.len()).then_some(lay)
    }
}

impl ContentIndex {
    fn from_bytes(data: Bytes) -> Option<ContentIndex> {
        let lay = Layout::parse(&data)?;
        Some(ContentIndex { data, lay })
    }

    fn from_parts(p: Parts) -> std::io::Result<ContentIndex> {
        let mut bytes = Vec::new();
        p.write(&mut bytes)?;
        ContentIndex::from_bytes(Bytes::Heap(bytes)).ok_or_else(|| std::io::Error::other("index layout"))
    }

    /// Map the file [`Parts::save`] wrote; `None` if missing, from another version,
    /// or not the size its header says. Nothing else is read here, so opening a
    /// 250 MB index is instant; see the checked reads above for damaged contents.
    ///
    /// The file must not be replaced or shortened while it is mapped (Windows
    /// refuses both). Each build therefore writes a new file; see the engine.
    pub fn load(path: &Path) -> Option<ContentIndex> {
        let f = std::fs::File::open(path).ok()?;
        if f.metadata().ok()?.len() < INDEX_HEAD as u64 {
            return None;
        }
        // SAFETY: the mapping is read-only and private to this process. Seek writes
        // an index file once, under another name, and renames it into place; it
        // never writes to one afterwards.
        let map = unsafe { memmap2::Mmap::map(&f) }.ok()?;
        ContentIndex::from_bytes(Bytes::Map(map))
    }
}

const CACHE_MAGIC: &[u8; 8] = b"SEEKTXT\0";
/// 2: documents were cut at 3,000 words in version 1, so re-read them whole.
/// 3: Excel files gained numbers and inline text, so re-read them.
/// 4: documents first, then the words, then a trailer, so it can be written while
///    documents are read. Version 3 files are still read (same content).
const CACHE_VERSION: u32 = 4;
const CACHE_HEAD: u64 = 12;

/// The previous run's words, by path, kept as the raw file: a document's word ids
/// are decoded only when it is reused.
#[derive(Default)]
struct OldCache {
    data: Vec<u8>,
    /// (offset, length) of each word in `data`.
    words: Vec<(u32, u32)>,
    /// Path → (modified time, offset of its word count in `data`).
    docs: FxHashMap<Box<str>, (i64, usize)>,
}

impl OldCache {
    fn open(path: &Path) -> OldCache {
        let Ok(data) = std::fs::read(path) else { return OldCache::default() };
        type Parsed = (Vec<(u32, u32)>, FxHashMap<Box<str>, (i64, usize)>);
        let parse = |data: &[u8]| -> Option<Parsed> {
            if data.len() > u32::MAX as usize {
                return None;
            }
            let mut r = Reader { d: data, p: 0 };
            if r.take(8)? != CACHE_MAGIC {
                return None;
            }
            let version = r.u32()?;
            let read_words = |r: &mut Reader| -> Option<Vec<(u32, u32)>> {
                // Counts come from the file: never reserve more than its size allows.
                let n = r.varint()? as usize;
                let mut words = Vec::with_capacity(n.min(data.len() / 2));
                for _ in 0..n {
                    let w = r.str()?;
                    words.push(((r.p - w.len()) as u32, w.len() as u32));
                }
                Some(words)
            };
            let read_docs = |r: &mut Reader, n: usize, nwords: usize| -> Option<FxHashMap<Box<str>, (i64, usize)>> {
                let mut docs = FxHashMap::default();
                docs.reserve(n.min(data.len() / 10).min(MAX_DOCS));
                for _ in 0..n {
                    let path = r.str()?;
                    let mtime = r.i64()?;
                    let at = r.p;
                    for _ in 0..r.varint()? {
                        if r.varint()? >= nwords as u64 {
                            return None;
                        }
                    }
                    docs.insert(path.into(), (mtime, at));
                }
                Some(docs)
            };
            match version {
                3 => {
                    let words = read_words(&mut r)?;
                    let n = r.varint()? as usize;
                    let docs = read_docs(&mut r, n, words.len())?;
                    Some((words, docs))
                }
                CACHE_VERSION => {
                    let tail = data.len().checked_sub(16)?;
                    let mut t = Reader { d: data, p: tail };
                    let (ndocs, words_at) = (t.u64()? as usize, t.u64()? as usize);
                    if words_at < CACHE_HEAD as usize || words_at > tail {
                        return None;
                    }
                    let words = read_words(&mut Reader { d: &data[..tail], p: words_at })?;
                    let docs = read_docs(&mut Reader { d: &data[..words_at], p: CACHE_HEAD as usize }, ndocs, words.len())?;
                    Some((words, docs))
                }
                _ => None,
            }
        };
        match parse(&data) {
            Some((words, docs)) => OldCache { data, words, docs },
            None => OldCache::default(),
        }
    }

    fn word(&self, id: u32) -> &str {
        let (o, l) = self.words[id as usize];
        std::str::from_utf8(&self.data[o as usize..(o + l) as usize]).unwrap_or("")
    }

    /// Word ids of the document whose count starts at `at` (checked when opened).
    fn ids(&self, at: usize, out: &mut Vec<u32>) {
        out.clear();
        let mut r = Reader { d: &self.data, p: at };
        let n = r.varint().unwrap_or(0);
        for _ in 0..n {
            out.push(r.varint().unwrap_or(0) as u32);
        }
    }
}

/// Writes the cache while documents are read: one record per document, then the
/// words, then (document count, where the words start).
struct CacheWriter {
    f: std::io::BufWriter<std::fs::File>,
    buf: Vec<u8>,
    at: u64,
    docs: u64,
}

impl CacheWriter {
    fn create(path: &Path) -> std::io::Result<CacheWriter> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut f = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(path)?);
        f.write_all(CACHE_MAGIC)?;
        f.write_all(&CACHE_VERSION.to_le_bytes())?;
        Ok(CacheWriter { f, buf: Vec::with_capacity(1 << 16), at: CACHE_HEAD, docs: 0 })
    }

    fn doc(&mut self, path: &str, mtime: i64, ids: &[u32]) -> std::io::Result<()> {
        self.buf.clear();
        put_str(&mut self.buf, path);
        self.buf.extend_from_slice(&mtime.to_le_bytes());
        put_varint(&mut self.buf, ids.len() as u64);
        for &t in ids {
            put_varint(&mut self.buf, t as u64);
        }
        self.f.write_all(&self.buf)?;
        self.at += self.buf.len() as u64;
        self.docs += 1;
        Ok(())
    }

    fn finish(mut self, words: &Interner) -> std::io::Result<()> {
        let words_at = self.at;
        self.buf.clear();
        put_varint(&mut self.buf, words.len() as u64);
        for i in 0..words.len() as u32 {
            put_str(&mut self.buf, words.get(i));
            if self.buf.len() > 1 << 15 {
                self.f.write_all(&self.buf)?;
                self.buf.clear();
            }
        }
        self.buf.extend_from_slice(&self.docs.to_le_bytes());
        self.buf.extend_from_slice(&words_at.to_le_bytes());
        self.f.write_all(&self.buf)?;
        self.f.into_inner().map_err(|e| e.into_error())?.sync_all()
    }
}

/// Hand every document record of a version-4 cache file to `visit`, in file order.
fn read_records(path: &Path, visit: &mut dyn FnMut(&Doc, &[u32])) -> std::io::Result<()> {
    use std::io::{Seek, SeekFrom};
    let bad = || std::io::Error::other("damaged cache");
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::End(-16))?;
    let mut tail = [0u8; 16];
    f.read_exact(&mut tail)?;
    let ndocs = u64::from_le_bytes(tail[..8].try_into().unwrap());
    let end = u64::from_le_bytes(tail[8..].try_into().unwrap());
    f.seek(SeekFrom::Start(CACHE_HEAD))?;
    let mut f = f.take(end.saturating_sub(CACHE_HEAD));
    // Read in blocks; a record is parsed from the block once it is wholly inside.
    let mut buf: Vec<u8> = Vec::with_capacity(1 << 20);
    let mut p = 0usize;
    let mut doc = Doc { path: String::new(), mtime: 0 };
    let mut ids = Vec::new();
    for _ in 0..ndocs {
        loop {
            let mut r = Reader { d: &buf, p };
            let parsed = (|| {
                let path = r.str()?;
                let mtime = r.i64()?;
                doc.path.clear();
                doc.path.push_str(path);
                doc.mtime = mtime;
                ids.clear();
                for _ in 0..r.varint()? {
                    ids.push(u32::try_from(r.varint()?).ok()?);
                }
                Some(r.p)
            })();
            if let Some(next) = parsed {
                p = next;
                break;
            }
            // Incomplete: move the rest to the front and read more.
            buf.drain(..p);
            p = 0;
            let had = buf.len();
            let want = (had * 2).max(1 << 20);
            buf.reserve(want);
            let got = (&mut f).take(want as u64).read_to_end(&mut buf)?;
            if got == 0 {
                return Err(bad());
            }
        }
        visit(&doc, &ids);
    }
    Ok(())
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
    let Ok(log) = std::fs::File::create(reading_log(list)) else { return false };
    let log = std::sync::Mutex::new(log);
    // One write per line, so a crash leaves whole lines behind.
    let note = |mark: char, path: &str| {
        if let Ok(mut f) = log.lock() {
            let _ = f.write_all(format!("{mark}{path}\n").as_bytes());
        }
    };
    let (cancel, progress) = (AtomicBool::new(false), AtomicUsize::new(0));
    build_with(files, cache, &cancel, &progress, &note, |p| p.save(out)).is_some()
}

/// Next to the worker's document list: `+path` before a document is read and
/// `-path` after it, so a worker that died or hung shows what it was reading.
pub fn reading_log(list: &Path) -> std::path::PathBuf {
    list.with_extension("reading")
}

/// Documents the reading log says were still being read when it stopped.
pub fn unfinished(log: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(log) else { return Vec::new() };
    let mut open: Vec<&str> = Vec::new();
    for line in text.lines() {
        if let Some(p) = line.strip_prefix('+') {
            open.push(p);
        } else if let Some(p) = line.strip_prefix('-') {
            open.retain(|o| *o != p);
        }
    }
    open.into_iter().map(str::to_string).collect()
}

/// Extract (or reuse cached) text for `files` and build the index.
/// Runs on a small dedicated pool so it never competes with search.
///
/// Memory stays close to the size of the result: a few documents are read at a
/// time, each one's words are interned and written straight to the new cache file,
/// and the index is then built from that file (see [`build_postings`]). The
/// previous cache is kept as raw bytes and decoded per document when reused.
pub fn build_index(files: Vec<Doc>, cache: &Path, cancel: &AtomicBool, progress: &AtomicUsize) -> Option<ContentIndex> {
    build_with(files, cache, cancel, progress, &|_, _| {}, ContentIndex::from_parts)
}

/// [`build_index`], with what to make of the result left to `finish`: an index in
/// memory, or the index file.
/// `note('+' / '-', path)` is called before and after a document is read.
fn build_with<T>(
    files: Vec<Doc>,
    cache: &Path,
    cancel: &AtomicBool,
    progress: &AtomicUsize,
    note: &(dyn Fn(char, &str) + Sync),
    finish: impl FnOnce(Parts) -> std::io::Result<T>,
) -> Option<T> {
    let old = OldCache::open(cache);
    let threads = (std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4) / 4).max(1);
    // Large stacks: deeply nested PDFs recurse deeply in the parser, and a stack
    // overflow aborts the whole process (catch_unwind cannot stop it).
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).stack_size(64 << 20).thread_name(|i| format!("seek-content-{i}")).build().ok()?;
    let mut files = files;
    files.truncate(MAX_DOCS);
    let tmp = cache.with_extension("bin.tmp");
    let fail = |what: &str, e: std::io::Error| {
        log::warn!("content cache: {what}: {e}");
        let _ = std::fs::remove_file(&tmp);
        None
    };
    let mut out = match CacheWriter::create(&tmp) {
        Ok(w) => w,
        Err(e) => return fail("create", e),
    };
    let mut words = Interner::default();
    let mut old_map = vec![u32::MAX; old.words.len()];
    let (mut ids, mut old_ids) = (Vec::new(), Vec::new());
    enum Got {
        Cached(usize),
        Read(Vec<String>),
        Skip,
    }
    // Small chunks: a chunk's words are held as separate strings until interned.
    let chunk_len = threads * 8;
    let mut files = files.into_iter().peekable();
    while files.peek().is_some() {
        if cancel.load(Ordering::Relaxed) {
            let _ = std::fs::remove_file(&tmp);
            return None;
        }
        let chunk: Vec<Doc> = files.by_ref().take(chunk_len).collect();
        let read: Vec<(Doc, Got)> = pool.install(|| {
            chunk
                .into_par_iter()
                .map(|d| {
                    progress.fetch_add(1, Ordering::Relaxed);
                    if cancel.load(Ordering::Relaxed) {
                        return (d, Got::Skip);
                    }
                    if let Some(&(mt, at)) = old.docs.get(d.path.as_str()) {
                        if mt == d.mtime {
                            return (d, Got::Cached(at));
                        }
                    }
                    let path = Path::new(&d.path);
                    // Online-only (OneDrive, SharePoint): reading would download it. Not
                    // cached either, so it is read once it is on this computer.
                    if crate::walk::cloud_only(path) {
                        return (d, Got::Skip);
                    }
                    // Files with no text (scanned PDFs) or that fail to parse are kept with an
                    // empty word list, so they are not parsed again until they change.
                    let mut toks = Vec::new();
                    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                    note('+', &d.path);
                    if let Some(text) = extract(path, &ext) {
                        tokenize(&text, &mut toks);
                        toks.truncate(token_cap(&ext));
                    }
                    note('-', &d.path);
                    (d, Got::Read(toks))
                })
                .collect()
        });
        for (d, got) in read {
            ids.clear();
            match got {
                Got::Read(toks) => ids.extend(toks.iter().map(|t| words.id(t))),
                Got::Cached(at) => {
                    old.ids(at, &mut old_ids);
                    for &o in &old_ids {
                        let slot = &mut old_map[o as usize];
                        if *slot == u32::MAX {
                            *slot = words.id(old.word(o));
                        }
                        ids.push(*slot);
                    }
                }
                Got::Skip => continue,
            }
            if let Err(e) = out.doc(&d.path, d.mtime, &ids) {
                return fail("write", e);
            }
        }
    }
    drop(old);
    drop(old_map);
    if cancel.load(Ordering::Relaxed) {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    words.table = hashbrown::HashTable::new(); // only the words themselves are needed from here on
    if let Err(e) = out.finish(&words).and_then(|_| std::fs::rename(&tmp, cache)) {
        return fail("save", e);
    }
    match build_postings(&words, |visit| read_records(cache, visit)).and_then(finish) {
        Ok(done) => Some(done),
        Err(e) => {
            log::warn!("building the document index from {}: {e}", cache.display());
            None
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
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
        let old = OldCache::open(&cache);
        let &(mtime, at) = old.docs.get(files[0].path.as_str()).unwrap();
        let mut ids = vec![1];
        old.ids(at, &mut ids);
        assert_eq!((mtime, ids), (5, Vec::new()));
        // Not read again: replace the file's text without changing the recorded mtime.
        std::fs::write(&empty, "zanzibar").unwrap();
        assert!(build_index(files, &cache, &c, &p).unwrap().is_empty());
    }

    #[test]
    fn cache_reuse_changes_and_version_3() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a.md"), d.path().join("b.md"));
        std::fs::write(&a, "alpha shared words").unwrap();
        std::fs::write(&b, "bravo shared words").unwrap();
        let cache = d.path().join("c.bin");
        let (c, n) = (AtomicBool::new(false), AtomicUsize::new(0));
        let doc = |p: &Path, mtime| Doc { path: p.to_string_lossy().into(), mtime };
        let ci = build_index(vec![doc(&a, 1), doc(&b, 1)], &cache, &c, &n).unwrap();
        assert_eq!(ci.query(&["shared".into()], 10), (2, vec![0, 1]));
        // b changed (new time): read again; a comes from the cache.
        std::fs::write(&a, "ignored, a is cached").unwrap();
        std::fs::write(&b, "charlie only").unwrap();
        let ci = build_index(vec![doc(&a, 1), doc(&b, 2)], &cache, &c, &n).unwrap();
        assert_eq!(ci.query(&["alpha".into()], 10), (1, vec![0]));
        assert_eq!(ci.query(&["charlie".into()], 10), (1, vec![1]));
        assert_eq!(ci.query(&["bravo".into()], 10).0, 0);
        assert_eq!(ci.query(&["shared".into()], 10), (1, vec![0]));

        // A version 3 cache (words first, then documents) from the previous release is reused.
        let mut v3 = CACHE_MAGIC.to_vec();
        v3.extend_from_slice(&3u32.to_le_bytes());
        put_varint(&mut v3, 2);
        put_str(&mut v3, "zulu");
        put_str(&mut v3, "yankee");
        put_varint(&mut v3, 1);
        put_str(&mut v3, &a.to_string_lossy());
        v3.extend_from_slice(&9i64.to_le_bytes());
        put_varint(&mut v3, 2);
        put_varint(&mut v3, 1);
        put_varint(&mut v3, 0);
        std::fs::write(&cache, v3).unwrap();
        let ci = build_index(vec![doc(&a, 9)], &cache, &c, &n).unwrap();
        assert_eq!(ci.query(&["yank".into(), "zulu".into()], 10), (1, vec![0]));
        // ...and rewritten as version 4.
        assert_eq!(&std::fs::read(&cache).unwrap()[8..12], &CACHE_VERSION.to_le_bytes());
        let ci = build_index(vec![doc(&a, 9)], &cache, &c, &n).unwrap();
        assert_eq!(ci.query(&["zulu".into()], 10).0, 1);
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
        assert_eq!((ci.doc_mtime(0), ci.doc_path(0)), (7, files[0].path.as_str()));
        assert_eq!(ci.memory_bytes(), 0, "mapped, not copied");
        // Damaged files are refused, not trusted. Unmap first: Windows refuses to
        // write to a file that is mapped (which is why each build gets a new file).
        drop(ci);
        let mut bytes = std::fs::read(&out).unwrap();
        bytes.truncate(bytes.len() - 3);
        std::fs::write(&out, &bytes).unwrap();
        assert!(ContentIndex::load(&out).is_none());
    }

    #[test]
    fn damaged_index_never_panics() {
        let mk = |s: &str| {
            let mut v = Vec::new();
            tokenize(s, &mut v);
            v
        };
        let good =
            ContentIndex::build(vec![(doc("/a/one.md"), mk("quarterly invoice for acme")), (doc("/a/two.md"), mk("inventory list for acme")), (doc("/a/three.md"), mk("zebra"))]);
        let bytes = good.data.to_vec();
        let terms = |ci: &ContentIndex| {
            for t in ["acme", "inv", "z", "quarterly", "zzz"] {
                let (_, docs) = ci.query(&[t.to_string()], 10);
                for d in docs.into_iter().chain([0, 1, 2, 3, u32::MAX]) {
                    let _ = (ci.doc_path(d), ci.doc_mtime(d));
                }
            }
        };
        // Every byte wrong in turn, and every length: refused, or wrong answers, never a panic.
        for i in 0..bytes.len() {
            for flip in [0xFF, 0x01, 0x80] {
                let mut b = bytes.clone();
                b[i] ^= flip;
                if let Some(ci) = ContentIndex::from_bytes(Bytes::Heap(b)) {
                    terms(&ci);
                }
            }
            assert!(ContentIndex::from_bytes(Bytes::Heap(bytes[..i].to_vec())).is_none(), "cut at {i}");
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(ContentIndex::from_bytes(Bytes::Heap(longer)).is_none());
        // Counts that would overflow when multiplied.
        let mut huge = bytes.clone();
        huge[16..24].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(ContentIndex::from_bytes(Bytes::Heap(huge)).is_none());
        assert_eq!(good.query(&["acme".into()], 10), (2, vec![0, 1]));
        assert_eq!((good.doc_path(2), good.doc_path(9)), ("/a/three.md", ""));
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
        // Brackets inside strings and comments don't add depth.
        let mut fine = b"%PDF-1.4\n%[[[[[[\n1 0 obj (".to_vec();
        fine.extend(std::iter::repeat_n(b'[', 100));
        fine.extend_from_slice(b") [ << /A [1 2] >> ] endobj");
        assert!(pdf_is_safe(&fine));
        // ...but a stray `(` before an object can't hide its nesting (lopdf reads by offset).
        let mut stray = b"%PDF-1.4\n(\n1 0 obj ".to_vec();
        stray.extend(std::iter::repeat_n(b'[', 1000));
        assert!(!pdf_is_safe(&stray));
        // Nor a stray `<`.
        let mut lt = b"%PDF-1.4\n<\n1 0 obj ".to_vec();
        lt.extend(std::iter::repeat_n(b'[', 1000));
        assert!(!pdf_is_safe(&lt));
        // Nesting packed into a compressed object stream.
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        std::io::Write::write_all(&mut z, &vec![b'['; 1_000_000]).unwrap();
        let mut objstm = b"%PDF-1.4\n1 0 obj << /Type /ObjStm /N 1 /First 4 /Filter /FlateDecode >>\nstream\n".to_vec();
        objstm.extend_from_slice(&z.finish().unwrap());
        objstm.extend_from_slice(b"\nendstream endobj");
        assert!(!pdf_is_safe(&objstm));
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
        // The same bomb behind ASCII85 (lopdf decodes the chain), or behind LZW.
        assert!(!pdf_is_safe(b"%PDF-1.4\n1 0 obj << /Filter [/ASCII85Decode /FlateDecode] >>\nstream\nxx\nendstream endobj"));
        assert!(!pdf_is_safe(b"%PDF-1.4\n1 0 obj << /Filter /LZWDecode >>\nstream\nxx\nendstream endobj"));
        // Images are never inflated by lopdf, so they don't count towards the limits.
        let mut img = b"%PDF-1.4\n1 0 obj << /Type /XObject /Subtype /Image /Filter /FlateDecode >>\nstream\n".to_vec();
        img.extend_from_slice(&bomb_data);
        img.extend_from_slice(b"\nendstream endobj");
        assert!(pdf_is_safe(&img));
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
    fn data_files_keep_the_small_word_limit() {
        assert_eq!(token_cap("csv"), MAX_TOKENS_PER_DATA_FILE);
        assert_eq!(token_cap("log"), MAX_TOKENS_PER_DATA_FILE);
        assert_eq!(token_cap("md"), MAX_TOKENS_PER_DOC);
        assert_eq!(token_cap("pdf"), MAX_TOKENS_PER_DOC);
        assert_eq!(token_cap("docx"), MAX_TOKENS_PER_DOC);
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

    #[test]
    fn over_the_limit_the_newest_documents_win() {
        let mtimes = [50i64, 10, 90, 30, 90, 70];
        let mut got = Vec::new();
        let left = newest(0..6u32, |id| mtimes[id as usize], |id| got.push(id), 3);
        assert_eq!((left, got), (3, vec![2, 4, 5]), "the three newest, in index order");
        let mut got = Vec::new();
        assert_eq!(newest(0..6u32, |id| mtimes[id as usize], |id| got.push(id), 10), 0);
        assert_eq!(got, vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(newest(std::iter::empty(), |_| 0, |_| {}, 3), 0);
    }

    #[test]
    fn secrets_are_never_read() {
        assert!(!indexable("env"));
        for p in [
            "/home/a/app/.env",
            r"C:\Users\a\app\prod.ENV",
            "/a/.env.local",
            "/a/Passwords.txt",
            r"C:\x\Wachtwoorden 2026.docx",
            "/home/a/.aws/config.json",
            r"C:\Users\a\.SSH\notes.txt",
            "/a/client_secret.json",
        ] {
            assert!(secret(p), "{p}");
        }
        for p in ["/home/a/notes.md", "/a/environment.md", r"C:\Users\a\ssh\readme.txt", "/a/.envrc.md"] {
            assert!(!secret(p), "{p}");
        }
    }
}
