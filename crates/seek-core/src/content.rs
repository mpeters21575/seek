//! "Search inside documents": text in PDF, DOCX, PPTX, XLSX, MD and source code.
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
    "txt", "md", "markdown", "rst", "log", "csv", "tsv", "json", "jsonc", "toml", "yaml", "yml", "ini", "cfg", "conf", "xml", "html", "htm",
    "css", "scss", "less", "js", "jsx", "ts", "tsx", "mjs", "cjs", "vue", "svelte", "rs", "cs", "fs", "vb", "java", "kt", "kts", "scala", "go",
    "py", "rb", "php", "pl", "lua", "r", "swift", "m", "mm", "c", "h", "cc", "cpp", "hpp", "hh", "cxx", "sql", "sh", "bash", "zsh", "ps1",
    "psm1", "bat", "cmd", "gradle", "cmake", "tex", "proto", "graphql", "razor", "cshtml", "xaml", "csproj", "sln", "props", "targets", "dart",
    "zig", "ex", "exs", "erl", "hs", "ml", "clj", "srt", "vtt", "org", "adoc", "env", "gitignore", "dockerfile", "makefile", "frd",
];
const DOC_EXTS: &[&str] = &["pdf", "docx", "pptx", "xlsx", "odt"];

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
    TEXT_EXTS.contains(&ext_lower) || DOC_EXTS.contains(&ext_lower)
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

fn cp1252(b: u8) -> char {
    const HI: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜',
        '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    if (0x80..0xA0).contains(&b) { HI[(b - 0x80) as usize] } else { b as char }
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

/// Run PDF parsing with its panics caught (pdf-extract panics on malformed files;
/// never let that take down the indexer or the preview).
fn guarded_pdf<T>(parse: impl FnOnce() -> Option<T>) -> Option<T> {
    IN_PDF_PARSER.with(|flag| flag.set(true));
    let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(parse));
    IN_PDF_PARSER.with(|flag| flag.set(false));
    out.ok()?
}

fn parse_pdf(bytes: &[u8]) -> Option<String> {
    guarded_pdf(|| pdf_extract::extract_text_from_mem(bytes).ok())
}

/// Text of the first `pages` pages only: for the preview pane, which shows a few
/// lines, so a 400-page PDF costs about as much as a 3-page one.
pub fn pdf_first_pages(path: &Path, pages: u32) -> Option<String> {
    if std::fs::metadata(path).ok()?.len() > MAX_DOC_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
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
    match ext_lower {
        "pdf" if len <= MAX_DOC_BYTES => {
            parse_pdf(&std::fs::read(path).ok()?)
        }
        "docx" if len <= MAX_DOC_BYTES => zip_xml(path, |n| n == "word/document.xml"),
        "pptx" if len <= MAX_DOC_BYTES => zip_xml(path, |n| n.starts_with("ppt/slides/slide") && n.ends_with(".xml")),
        "xlsx" if len <= MAX_DOC_BYTES => zip_xml(path, |n| n == "xl/sharedStrings.xml"),
        "odt" if len <= MAX_DOC_BYTES => zip_xml(path, |n| n == "content.xml"),
        e if TEXT_EXTS.contains(&e) && len <= MAX_TEXT_BYTES => decode_text(&std::fs::read(path).ok()?, false),
        _ => None,
    }
}

fn zip_xml(path: &Path, want: impl Fn(&str) -> bool) -> Option<String> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).ok()?).ok()?;
    let mut out = String::new();
    let mut names: Vec<String> = z.file_names().filter(|n| want(n)).map(str::to_string).collect();
    names.sort_by_key(|n| (n.len(), n.clone())); // slide2 before slide10
    for n in names {
        let mut xml = String::new();
        z.by_name(&n).ok()?.take(64 * 1024 * 1024).read_to_string(&mut xml).ok()?;
        xml_text(&xml, &mut out);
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
        let semi = after.find(';').filter(|&i| i <= 10);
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
        let total = v.len();
        v.truncate(limit);
        (total, v)
    }

    pub fn build(docs: Vec<(Doc, Vec<String>)>) -> ContentIndex {
        let mut ids: FxHashMap<String, u32> = FxHashMap::default();
        let mut words: Vec<String> = Vec::new();
        let mut pairs: Vec<(u32, u32)> = Vec::new();
        let mut out_docs = Vec::with_capacity(docs.len());
        for (di, (doc, toks)) in docs.into_iter().enumerate() {
            for t in toks {
                let next = words.len() as u32;
                let id = *ids.entry(t).or_insert_with_key(|k| {
                    words.push(k.clone());
                    next
                });
                pairs.push((id, di as u32));
            }
            out_docs.push(doc);
        }
        drop(ids);
        // Sort the dictionary so prefixes are contiguous, and remap word ids.
        let mut order: Vec<u32> = (0..words.len() as u32).collect();
        order.sort_unstable_by(|&a, &b| words[a as usize].cmp(&words[b as usize]));
        let mut rank = vec![0u32; words.len()];
        for (r, &w) in order.iter().enumerate() {
            rank[w as usize] = r as u32;
        }
        for p in &mut pairs {
            p.0 = rank[p.0 as usize];
        }
        pairs.par_sort_unstable();
        let dict: Vec<Box<str>> = order.iter().map(|&w| std::mem::take(&mut words[w as usize]).into_boxed_str()).collect();
        let mut offs = Vec::with_capacity(dict.len() + 1);
        let mut post = Vec::with_capacity(pairs.len() * 2);
        let mut i = 0;
        for tid in 0..dict.len() as u32 {
            offs.push(post.len() as u32);
            let mut prev = 0u32;
            while i < pairs.len() && pairs[i].0 == tid {
                put_varint(&mut post, (pairs[i].1 - prev) as u64);
                prev = pairs[i].1;
                i += 1;
            }
        }
        offs.push(post.len() as u32);
        post.shrink_to_fit();
        ContentIndex { dict, offs, post, docs: out_docs }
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

const CACHE_MAGIC: &[u8; 8] = b"SEEKTXT\0";
/// 2: documents were cut at 3,000 words in version 1, so re-read them whole.
const CACHE_VERSION: u32 = 2;

type Cached = FxHashMap<String, (i64, Vec<String>)>;

fn load_cache(path: &Path) -> Cached {
    let Ok(data) = std::fs::read(path) else { return Cached::default() };
    let parse = || -> Option<Cached> {
        let mut r = Reader { d: &data, p: 0 };
        if r.take(8)? != CACHE_MAGIC || r.u32()? != CACHE_VERSION {
            return None;
        }
        let nwords = r.varint()? as usize;
        let mut words = Vec::with_capacity(nwords.min(1 << 24));
        for _ in 0..nwords {
            words.push(r.str()?.to_string());
        }
        let ndocs = r.varint()? as usize;
        let mut out = Cached::default();
        for _ in 0..ndocs {
            let path = r.str()?.to_string();
            let mtime = r.i64()?;
            let n = r.varint()? as usize;
            let mut toks = Vec::with_capacity(n.min(MAX_TOKENS_PER_DOC));
            for _ in 0..n {
                toks.push(words.get(r.varint()? as usize)?.clone());
            }
            out.insert(path, (mtime, toks));
        }
        Some(out)
    };
    parse().unwrap_or_default()
}

fn save_cache(path: &Path, docs: &[(Doc, Vec<String>)]) -> std::io::Result<()> {
    let mut ids: FxHashMap<&str, u32> = FxHashMap::default();
    let mut words: Vec<&str> = Vec::new();
    for (_, toks) in docs {
        for t in toks {
            ids.entry(t.as_str()).or_insert_with(|| {
                words.push(t.as_str());
                (words.len() - 1) as u32
            });
        }
    }
    let mut out = Vec::with_capacity(1 << 20);
    out.extend_from_slice(CACHE_MAGIC);
    out.extend_from_slice(&CACHE_VERSION.to_le_bytes());
    put_varint(&mut out, words.len() as u64);
    for w in &words {
        put_str(&mut out, w);
    }
    put_varint(&mut out, docs.len() as u64);
    for (d, toks) in docs {
        put_str(&mut out, &d.path);
        out.extend_from_slice(&d.mtime.to_le_bytes());
        put_varint(&mut out, toks.len() as u64);
        for t in toks {
            put_varint(&mut out, ids[t.as_str()] as u64);
        }
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("bin.tmp");
    std::fs::File::create(&tmp)?.write_all(&out)?;
    std::fs::rename(&tmp, path)
}

/// Extract (or reuse cached) text for `files` and build the index.
/// Runs on a small dedicated pool so it never competes with search.
pub fn build_index(files: Vec<Doc>, cache: &Path, cancel: &AtomicBool, progress: &AtomicUsize) -> Option<ContentIndex> {
    let old = load_cache(cache);
    let threads = (std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4) / 4).max(1);
    // Large stacks: deeply nested PDFs recurse deeply in the parser, and a stack
    // overflow aborts the whole process (catch_unwind cannot stop it).
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .stack_size(64 << 20)
        .thread_name(|i| format!("seek-content-{i}"))
        .build()
        .ok()?;
    let mut files = files;
    files.truncate(MAX_DOCS);
    let docs: Vec<(Doc, Vec<String>)> = pool.install(|| {
        files
            .into_par_iter()
            .filter_map(|d| {
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                progress.fetch_add(1, Ordering::Relaxed);
                if let Some((mt, toks)) = old.get(&d.path) {
                    if *mt == d.mtime {
                        return Some((d, toks.clone()));
                    }
                }
                // Files with no text (scanned PDFs) or that fail to parse are kept with an
                // empty word list, so they are not parsed again until they change.
                let mut toks = Vec::new();
                if let Some(text) = Path::new(&d.path).extension().and_then(|e| extract(Path::new(&d.path), &e.to_string_lossy().to_lowercase())) {
                    tokenize(&text, &mut toks);
                }
                Some((d, toks))
            })
            .collect()
    });
    drop(old);
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    if let Err(e) = save_cache(cache, &docs) {
        log::warn!("could not save content cache: {e}");
    }
    Some(ContentIndex::build(docs.into_iter().filter(|(_, toks)| !toks.is_empty()).collect()))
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
        assert_eq!(load_cache(&cache).get(&files[0].path), Some(&(5, Vec::new())));
        // Not read again: replace the file's text without changing the recorded mtime.
        std::fs::write(&empty, "zanzibar").unwrap();
        assert!(build_index(files, &cache, &c, &p).unwrap().is_empty());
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
        let ci = ContentIndex::build(vec![
            (doc("a"), mk("quarterly invoice for acme")),
            (doc("b"), mk("inventory list for acme")),
            (doc("c"), mk("nothing relevant")),
        ]);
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
}
