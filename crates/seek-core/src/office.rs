//! Quick Look for Word, Excel and PowerPoint files: their structure (headings,
//! bold/italic/underline, lists, tables, sheets, slides, pictures) as plain data
//! that the launcher turns into DOM nodes. No HTML is produced here, so nothing in
//! a document can inject markup into the launcher.

use base64::Engine as _;
use serde::Serialize;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

const MAX_BLOCKS: usize = 4000;
const MAX_ROWS: usize = 500;
const MAX_COLS: usize = 40;
const MAX_SHEETS: usize = 12;
const MAX_IMAGE: u64 = 4 * 1024 * 1024;
const MAX_IMAGES_TOTAL: usize = 16 * 1024 * 1024;
const MAX_PART: u64 = 64 * 1024 * 1024;
/// Text handed to the web view, all blocks together.
const MAX_TEXT_TOTAL: usize = 8 * 1024 * 1024;
/// Characters shown per spreadsheet cell (one shared string can fill thousands of cells).
const MAX_CELL_CHARS: usize = 1000;
/// Nesting of paragraphs (text boxes) and tables followed in a Word document.
const MAX_NESTING: usize = 32;
const MAX_IMAGES: usize = 200;

#[derive(Serialize, Debug, PartialEq)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum Block {
    /// Heading, level 1–6.
    H {
        level: u8,
        runs: Vec<Run>,
    },
    /// Paragraph; `list` is the bullet level (1 = top level), 0 for none.
    P {
        runs: Vec<Run>,
        #[serde(skip_serializing_if = "is_zero")]
        list: u8,
    },
    Table {
        rows: Vec<Vec<String>>,
        header: bool,
    },
    /// A picture as a `data:` URL.
    Img {
        src: String,
    },
    /// Start of a slide (PowerPoint) or sheet (Excel).
    Section {
        title: String,
    },
}

#[derive(Serialize, Debug, PartialEq, Clone, Default)]
pub struct Run {
    pub text: String,
    #[serde(skip_serializing_if = "is_false")]
    pub b: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub i: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub u: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}
fn is_zero(n: &u8) -> bool {
    *n == 0
}

pub struct Doc {
    pub blocks: Vec<Block>,
    pub truncated: bool,
}

impl Doc {
    /// The text of the document: headings, paragraphs, table cells and slide or sheet titles.
    pub fn plain_text(&self) -> String {
        let mut s = String::new();
        for b in &self.blocks {
            match b {
                Block::H { runs, .. } | Block::P { runs, .. } => {
                    runs.iter().for_each(|r| s.push_str(&r.text));
                    s.push('\n');
                }
                Block::Table { rows, .. } => {
                    for row in rows {
                        s.push_str(&row.join(" "));
                        s.push('\n');
                    }
                }
                Block::Section { title } => {
                    s.push_str(title);
                    s.push('\n');
                }
                Block::Img { .. } => {}
            }
        }
        s
    }
}

/// Structured contents of a .docx, .xlsx or .pptx; `None` if unreadable (the caller falls back to text).
pub fn render(path: &Path, ext_lower: &str) -> Option<Doc> {
    let family = crate::content::office_family(ext_lower)?;
    let mut z = Zip::open(path)?;
    let mut out = Out::default();
    match family {
        "docx" => docx(&mut z, &mut out)?,
        "xlsx" => xlsx(&mut z, &mut out)?,
        "pptx" => pptx(&mut z, &mut out)?,
        _ => return None,
    }
    Some(Doc { blocks: out.blocks, truncated: out.truncated })
}

#[derive(Default)]
struct Out {
    blocks: Vec<Block>,
    truncated: bool,
    image_bytes: usize,
    text_bytes: usize,
    /// Picture parts already read (or refused): each is decoded at most once.
    images_seen: std::collections::HashSet<String>,
}

fn block_bytes(b: &Block) -> usize {
    match b {
        Block::H { runs, .. } | Block::P { runs, .. } => runs.iter().map(|r| r.text.len()).sum(),
        Block::Table { rows, .. } => rows.iter().flatten().map(String::len).sum(),
        Block::Img { .. } => 0, // counted in image_bytes
        Block::Section { title } => title.len(),
    }
}

impl Out {
    fn push(&mut self, b: Block) {
        if self.full() {
            self.truncated = true;
        } else {
            self.text_bytes += block_bytes(&b);
            self.blocks.push(b);
        }
    }
    fn full(&self) -> bool {
        self.blocks.len() >= MAX_BLOCKS || self.text_bytes >= MAX_TEXT_TOTAL
    }

    /// Picture from the package, if it's a kind the web view can show and within the size limits.
    fn image(&mut self, z: &mut Zip, part: &str) {
        let lower = part.to_ascii_lowercase();
        let mime = match lower.rsplit('.').next().unwrap_or("") {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "bmp" => "image/bmp",
            "webp" => "image/webp",
            _ => return, // EMF/WMF and friends: browsers can't draw them
        };
        if self.images_seen.len() >= MAX_IMAGES || self.image_bytes >= MAX_IMAGES_TOTAL {
            self.truncated = true;
            return;
        }
        if !self.images_seen.insert(part.to_string()) {
            return;
        }
        let Some(bytes) = z.bytes(part, MAX_IMAGE) else { return };
        if self.image_bytes + bytes.len() > MAX_IMAGES_TOTAL {
            self.truncated = true;
            return;
        }
        self.image_bytes += bytes.len();
        let src = format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&bytes));
        self.push(Block::Img { src });
    }
}

// ───────────────────────────── package access ─────────────────────────────

struct Zip(zip::ZipArchive<std::fs::File>);

impl Zip {
    fn open(path: &Path) -> Option<Zip> {
        Some(Zip(zip::ZipArchive::new(std::fs::File::open(path).ok()?).ok()?))
    }
    fn bytes(&mut self, name: &str, limit: u64) -> Option<Vec<u8>> {
        let f = self.0.by_name(name).ok()?;
        if f.size() > limit {
            return None;
        }
        let mut v = Vec::with_capacity(f.size() as usize);
        f.take(limit).read_to_end(&mut v).ok()?;
        Some(v)
    }
    fn text(&mut self, name: &str) -> Option<String> {
        String::from_utf8(self.bytes(name, MAX_PART)?).ok()
    }
    fn names(&self) -> Vec<String> {
        self.0.file_names().map(str::to_string).collect()
    }
}

/// Relationship id → package path, for the part `part` (e.g. `word/document.xml`).
fn rels(z: &mut Zip, part: &str) -> HashMap<String, String> {
    let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
    let rels_path = if dir.is_empty() { format!("_rels/{file}.rels") } else { format!("{dir}/_rels/{file}.rels") };
    let mut map = HashMap::new();
    let Some(xml) = z.text(&rels_path) else { return map };
    for ev in Xml::new(&xml) {
        if let Ev::Start { name: "Relationship", attrs, .. } = ev {
            if let (Some(id), Some(target)) = (attr(attrs, "Id"), attr(attrs, "Target")) {
                if attr(attrs, "TargetMode").as_deref() != Some("External") {
                    map.insert(id, resolve(dir, &target));
                }
            }
        }
    }
    map
}

/// `word` + `media/image1.png` → `word/media/image1.png`; handles `../` and absolute `/ppt/...`.
fn resolve(dir: &str, target: &str) -> String {
    if let Some(abs) = target.strip_prefix('/') {
        return abs.to_string();
    }
    let mut parts: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    for seg in target.split('/') {
        match seg {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            s => parts.push(s),
        }
    }
    parts.join("/")
}

// ───────────────────────────── tiny XML reader ─────────────────────────────

#[derive(Debug)]
enum Ev<'a> {
    Start { name: &'a str, attrs: &'a str, empty: bool },
    End { name: &'a str },
    Text(&'a str),
}

struct Xml<'a> {
    rest: &'a str,
}

impl<'a> Xml<'a> {
    fn new(s: &'a str) -> Self {
        Xml { rest: s }
    }
}

impl<'a> Iterator for Xml<'a> {
    type Item = Ev<'a>;
    fn next(&mut self) -> Option<Ev<'a>> {
        loop {
            if self.rest.is_empty() {
                return None;
            }
            if !self.rest.starts_with('<') {
                let end = self.rest.find('<').unwrap_or(self.rest.len());
                let (t, rest) = self.rest.split_at(end);
                self.rest = rest;
                return Some(Ev::Text(t));
            }
            for (open, close) in [("<!--", "-->"), ("<?", "?>"), ("<![CDATA[", "]]>")] {
                if self.rest.starts_with(open) {
                    let end = self.rest.find(close).map(|i| i + close.len()).unwrap_or(self.rest.len());
                    self.rest = &self.rest[end..];
                }
            }
            if self.rest.starts_with("<!") {
                let end = self.rest.find('>').map(|i| i + 1).unwrap_or(self.rest.len());
                self.rest = &self.rest[end..];
                continue;
            }
            if !self.rest.starts_with('<') {
                continue;
            }
            let gt = self.rest.find('>')?;
            let tag = &self.rest[1..gt];
            self.rest = &self.rest[gt + 1..];
            if let Some(n) = tag.strip_prefix('/') {
                return Some(Ev::End { name: local(n.trim()) });
            }
            let empty = tag.ends_with('/');
            let tag = tag.trim_end_matches('/');
            let (name, attrs) = tag.split_once(|c: char| c.is_ascii_whitespace()).unwrap_or((tag, ""));
            return Some(Ev::Start { name: local(name), attrs, empty });
        }
    }
}

fn local(n: &str) -> &str {
    n.rsplit(':').next().unwrap_or(n)
}

/// Value of the attribute whose local name is `key` (`w:val` matches `val`).
fn attr(attrs: &str, key: &str) -> Option<String> {
    attr_where(attrs, |name| local(name) == key)
}

/// A relationship reference (`r:id`, `r:embed`): prefixed, so `<p:sldId id="257" r:id="rId3">`
/// gives `rId3`, not the slide number.
fn rel_attr(attrs: &str, key: &str) -> Option<String> {
    attr_where(attrs, |name| name.contains(':') && local(name) == key)
}

fn attr_where(attrs: &str, matches: impl Fn(&str) -> bool) -> Option<String> {
    let mut rest = attrs;
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq].trim();
        let after = rest[eq + 1..].trim_start();
        let quote = after.chars().next()?;
        if quote != '"' && quote != '\'' {
            return None;
        }
        let end = after[1..].find(quote)? + 1;
        if matches(name) {
            let mut v = String::new();
            crate::content::decode_entities(&after[1..end], &mut v);
            return Some(v);
        }
        rest = &after[end + 1..];
    }
    None
}

/// `<w:b/>`, `<w:b w:val="1"/>` on; `w:val="0"`/`"false"`/`"none"` off.
fn flag_on(attrs: &str) -> bool {
    !matches!(attr(attrs, "val").as_deref(), Some("0" | "false" | "off" | "none"))
}

fn push_text(runs: &mut Vec<Run>, text: &str, style: &Run) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = runs.last_mut() {
        if (last.b, last.i, last.u) == (style.b, style.i, style.u) {
            last.text.push_str(text);
            return;
        }
    }
    runs.push(Run { text: text.to_string(), ..style.clone() });
}

fn runs_text(runs: &[Run]) -> String {
    runs.iter().map(|r| r.text.as_str()).collect()
}

fn blank(runs: &[Run]) -> bool {
    runs.iter().all(|r| r.text.trim().is_empty())
}

// ───────────────────────────── Word ─────────────────────────────

/// Heading level from a style's English name in styles.xml ("heading 2", "Title").
fn heading_levels(z: &mut Zip) -> HashMap<String, u8> {
    let mut map = HashMap::new();
    let Some(xml) = z.text("word/styles.xml") else { return map };
    let mut id: Option<String> = None;
    for ev in Xml::new(&xml) {
        match ev {
            Ev::Start { name: "style", attrs, .. } => id = attr(attrs, "styleId"),
            Ev::Start { name: "name", attrs, .. } => {
                if let (Some(sid), Some(n)) = (&id, attr(attrs, "val")) {
                    let n = n.to_lowercase();
                    let level = match n.as_str() {
                        "title" => Some(1),
                        "subtitle" => Some(2),
                        _ => n.strip_prefix("heading ").and_then(|d| d.trim().parse::<u8>().ok()),
                    };
                    if let Some(l) = level {
                        map.insert(sid.clone(), l.clamp(1, 6));
                    }
                }
            }
            Ev::End { name: "style" } => id = None,
            _ => {}
        }
    }
    map
}

#[derive(Default)]
struct Para {
    runs: Vec<Run>,
    heading: u8,
    list: u8,
    images: Vec<String>,
}

#[derive(Default)]
struct Table {
    rows: Vec<Vec<String>>,
}

impl Table {
    fn cell(&mut self) -> &mut String {
        if self.rows.is_empty() {
            self.rows.push(Vec::new());
        }
        let row = self.rows.last_mut().expect("row");
        if row.is_empty() {
            row.push(String::new());
        }
        row.last_mut().expect("cell")
    }
    fn add_text(&mut self, text: &str) {
        let c = self.cell();
        if !c.is_empty() && !text.is_empty() {
            c.push('\n');
        }
        c.push_str(text);
    }
}

fn docx(z: &mut Zip, out: &mut Out) -> Option<()> {
    let xml = z.text("word/document.xml")?;
    let rel = rels(z, "word/document.xml");
    let headings = heading_levels(z);
    let mut paras: Vec<Para> = Vec::new(); // a stack: text boxes nest paragraphs
    let mut tables: Vec<Table> = Vec::new();
    let mut style = Run::default();
    let (mut in_run, mut in_text, mut in_rpr) = (false, false, false);
    let mut skip = 0usize; // depth inside mc:Fallback (a duplicate of mc:Choice)
    for ev in Xml::new(&xml) {
        if out.full() {
            break;
        }
        if skip > 0 {
            match ev {
                Ev::Start { name: "Fallback", empty: false, .. } => skip += 1,
                Ev::End { name: "Fallback" } => skip -= 1,
                _ => {}
            }
            continue;
        }
        match ev {
            Ev::Start { name: "Fallback", empty: false, .. } => skip = 1,
            Ev::Start { name: "p", empty, .. } if paras.len() < MAX_NESTING => {
                paras.push(Para::default());
                if empty {
                    finish_para(&mut paras, &mut tables, out, z);
                }
            }
            Ev::End { name: "p" } => finish_para(&mut paras, &mut tables, out, z),
            Ev::Start { name: "pStyle", attrs, .. } => {
                if let (Some(p), Some(v)) = (paras.last_mut(), attr(attrs, "val")) {
                    p.heading = headings.get(&v).copied().unwrap_or(0);
                }
            }
            Ev::Start { name: "ilvl", attrs, .. } => {
                if let Some(p) = paras.last_mut() {
                    p.list = attr(attrs, "val").and_then(|v| v.parse::<u8>().ok()).unwrap_or(0).min(8) + 1;
                }
            }
            Ev::Start { name: "numPr", .. } => {
                if let Some(p) = paras.last_mut() {
                    p.list = p.list.max(1);
                }
            }
            Ev::Start { name: "r", empty: false, .. } => {
                in_run = true;
                style = Run::default();
            }
            Ev::End { name: "r" } => in_run = false,
            Ev::Start { name: "rPr", empty: false, .. } => in_rpr = true,
            Ev::End { name: "rPr" } => in_rpr = false,
            Ev::Start { name: n @ ("b" | "i" | "u"), attrs, .. } if in_run && in_rpr => {
                let on = flag_on(attrs);
                match n {
                    "b" => style.b = on,
                    "i" => style.i = on,
                    _ => style.u = on,
                }
            }
            Ev::Start { name: "t", empty: false, .. } if in_run => in_text = true,
            Ev::End { name: "t" } => in_text = false,
            Ev::Text(t) if in_text => {
                if let Some(p) = paras.last_mut() {
                    let mut s = String::new();
                    crate::content::decode_entities(t, &mut s);
                    push_text(&mut p.runs, &s, &style);
                }
            }
            Ev::Start { name: "tab", .. } if in_run => {
                if let Some(p) = paras.last_mut() {
                    push_text(&mut p.runs, "\t", &style);
                }
            }
            Ev::Start { name: "br" | "cr", .. } if in_run => {
                if let Some(p) = paras.last_mut() {
                    push_text(&mut p.runs, "\n", &style);
                }
            }
            Ev::Start { name: "blip", attrs, .. } => {
                if let (Some(p), Some(target)) = (paras.last_mut(), rel_attr(attrs, "embed").and_then(|id| rel.get(&id))) {
                    p.images.push(target.clone());
                }
            }
            Ev::Start { name: "tbl", empty: false, .. } if tables.len() < MAX_NESTING => tables.push(Table::default()),
            Ev::Start { name: "tr", empty: false, .. } => {
                if let Some(t) = tables.last_mut() {
                    t.rows.push(Vec::new());
                }
            }
            Ev::Start { name: "tc", empty: false, .. } => {
                if let Some(t) = tables.last_mut() {
                    t.rows.last_mut().get_or_insert(&mut Vec::new()).push(String::new());
                }
            }
            Ev::End { name: "tbl" } => {
                if let Some(t) = tables.pop() {
                    match tables.last_mut() {
                        // A table inside a cell: its text goes into that cell.
                        Some(parent) => {
                            let text = t.rows.iter().map(|r| r.join("  ")).collect::<Vec<_>>().join("\n");
                            parent.add_text(&text);
                        }
                        None => push_table(out, t.rows, false),
                    }
                }
            }
            _ => {}
        }
    }
    Some(())
}

fn finish_para(paras: &mut Vec<Para>, tables: &mut [Table], out: &mut Out, z: &mut Zip) {
    let Some(p) = paras.pop() else { return };
    if let Some(t) = tables.last_mut() {
        t.add_text(runs_text(&p.runs).trim_end());
        return;
    }
    if !blank(&p.runs) {
        out.push(if p.heading > 0 { Block::H { level: p.heading, runs: p.runs } } else { Block::P { runs: p.runs, list: p.list } });
    }
    for img in p.images {
        out.image(z, &img);
    }
}

fn push_table(out: &mut Out, mut rows: Vec<Vec<String>>, header: bool) {
    rows.retain(|r| r.iter().any(|c| !c.trim().is_empty()));
    if rows.is_empty() {
        return;
    }
    if rows.len() > MAX_ROWS {
        rows.truncate(MAX_ROWS);
        out.truncated = true;
    }
    let width = rows.iter().map(Vec::len).max().unwrap_or(0).min(MAX_COLS);
    for r in &mut rows {
        r.resize(width, String::new());
    }
    out.push(Block::Table { rows, header });
}

// ───────────────────────────── Excel ─────────────────────────────

fn xlsx(z: &mut Zip, out: &mut Out) -> Option<()> {
    let shared = shared_strings(z);
    let wb = z.text("xl/workbook.xml")?;
    let rel = rels(z, "xl/workbook.xml");
    let mut sheets: Vec<(String, String)> = Vec::new();
    for ev in Xml::new(&wb) {
        if let Ev::Start { name: "sheet", attrs, .. } = ev {
            let hidden = attr(attrs, "state").is_some_and(|s| s != "visible");
            if let (false, Some(name), Some(part)) = (hidden, attr(attrs, "name"), rel_attr(attrs, "id").and_then(|id| rel.get(&id).cloned())) {
                sheets.push((name, part));
            }
        }
    }
    if sheets.len() > MAX_SHEETS {
        sheets.truncate(MAX_SHEETS);
        out.truncated = true;
    }
    for (name, part) in sheets {
        let Some(xml) = z.text(&part) else { continue };
        out.push(Block::Section { title: name });
        let rows = sheet_rows(&xml, &shared, out);
        push_table(out, rows, true);
        if out.full() {
            break;
        }
    }
    Some(())
}

fn shared_strings(z: &mut Zip) -> Vec<String> {
    let mut v = Vec::new();
    let Some(xml) = z.text("xl/sharedStrings.xml") else { return v };
    let (mut cur, mut in_t, mut in_rph) = (String::new(), false, false);
    for ev in Xml::new(&xml) {
        match ev {
            Ev::Start { name: "si", .. } => cur.clear(),
            Ev::End { name: "si" } => v.push(std::mem::take(&mut cur)),
            Ev::Start { name: "rPh", empty: false, .. } => in_rph = true, // phonetic hints, not shown in Excel
            Ev::End { name: "rPh" } => in_rph = false,
            Ev::Start { name: "t", empty: false, .. } => in_t = !in_rph,
            Ev::End { name: "t" } => in_t = false,
            Ev::Text(t) if in_t => crate::content::decode_entities(t, &mut cur),
            _ => {}
        }
    }
    v
}

/// `"BC12"` → column index 54 (0-based).
fn column_of(cell_ref: &str) -> Option<usize> {
    let letters: String = cell_ref.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    if letters.is_empty() || letters.len() > 3 {
        return None;
    }
    Some(letters.bytes().fold(0usize, |n, b| n * 26 + (b.to_ascii_uppercase() - b'A' + 1) as usize) - 1)
}

fn sheet_rows(xml: &str, shared: &[String], out: &mut Out) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut col = 0usize;
    let mut kind = String::new();
    let mut value = String::new();
    let mut in_value = false;
    for ev in Xml::new(xml) {
        match ev {
            Ev::Start { name: "row", empty, .. } => {
                if rows.len() >= MAX_ROWS {
                    out.truncated = true;
                    break;
                }
                rows.push(Vec::new());
                col = 0;
                let _ = empty;
            }
            Ev::Start { name: "c", attrs, empty } => {
                col = attr(attrs, "r").and_then(|r| column_of(&r)).unwrap_or(col);
                kind = attr(attrs, "t").unwrap_or_default();
                value.clear();
                if empty {
                    col += 1;
                }
            }
            Ev::Start { name: "v" | "t", empty: false, .. } => in_value = true,
            Ev::End { name: "v" | "t" } => in_value = false,
            Ev::Text(t) if in_value => crate::content::decode_entities(t, &mut value),
            Ev::End { name: "c" } => {
                let shown = match kind.as_str() {
                    "s" => value.trim().parse::<usize>().ok().and_then(|i| shared.get(i)).cloned().unwrap_or_default(),
                    "b" => {
                        if value.trim() == "1" {
                            "TRUE".into()
                        } else {
                            "FALSE".into()
                        }
                    }
                    _ => value.clone(),
                };
                let shown = match shown.char_indices().nth(MAX_CELL_CHARS) {
                    Some((cut, _)) => format!("{}…", &shown[..cut]),
                    None => shown,
                };
                if col < MAX_COLS {
                    if let Some(row) = rows.last_mut() {
                        if row.len() <= col {
                            row.resize(col + 1, String::new());
                        }
                        row[col] = shown;
                    }
                } else {
                    out.truncated = true;
                }
                col += 1;
            }
            _ => {}
        }
    }
    // Drop empty trailing columns.
    let width = rows.iter().map(|r| r.iter().rposition(|c| !c.is_empty()).map_or(0, |i| i + 1)).max().unwrap_or(0);
    for r in &mut rows {
        r.truncate(width);
    }
    rows
}

// ───────────────────────────── PowerPoint ─────────────────────────────

fn pptx(z: &mut Zip, out: &mut Out) -> Option<()> {
    // Slide order from presentation.xml (falls back to slide1, slide2, … by number).
    let mut slides: Vec<String> = Vec::new();
    if let Some(pres) = z.text("ppt/presentation.xml") {
        let rel = rels(z, "ppt/presentation.xml");
        for ev in Xml::new(&pres) {
            if let Ev::Start { name: "sldId", attrs, .. } = ev {
                if let Some(p) = rel_attr(attrs, "id").and_then(|id| rel.get(&id)) {
                    slides.push(p.clone());
                }
            }
        }
    }
    if slides.is_empty() {
        slides = z.names().into_iter().filter(|n| n.starts_with("ppt/slides/slide") && n.ends_with(".xml")).collect();
        slides.sort_by_key(|n| n.trim_start_matches("ppt/slides/slide").trim_end_matches(".xml").parse::<u32>().unwrap_or(u32::MAX));
    }
    if slides.is_empty() {
        return None;
    }
    let mut seen = std::collections::HashSet::new();
    for (n, part) in slides.iter().enumerate() {
        if !seen.insert(part.as_str()) {
            continue; // listed twice
        }
        let Some(xml) = z.text(part) else { continue };
        let rel = rels(z, part);
        out.push(Block::Section { title: format!("Slide {}", n + 1) });
        slide(&xml, &rel, z, out);
        if out.full() {
            break;
        }
    }
    Some(())
}

fn slide(xml: &str, rel: &HashMap<String, String>, z: &mut Zip, out: &mut Out) {
    let mut title = false; // current shape is a title placeholder
    let mut bullets = false; // current shape is a body placeholder
    let mut para: Option<(Vec<Run>, u8)> = None;
    let mut style = Run::default();
    let mut in_text = false;
    let mut table: Option<Table> = None;
    let mut images: Vec<String> = Vec::new();
    let mut skip = 0usize;
    for ev in Xml::new(xml) {
        if skip > 0 {
            match ev {
                Ev::Start { name: "Fallback", empty: false, .. } => skip += 1,
                Ev::End { name: "Fallback" } => skip -= 1,
                _ => {}
            }
            continue;
        }
        match ev {
            Ev::Start { name: "Fallback", empty: false, .. } => skip = 1,
            Ev::Start { name: "sp", empty: false, .. } => {
                title = false;
                bullets = false;
            }
            Ev::Start { name: "ph", attrs, .. } => {
                let t = attr(attrs, "type").unwrap_or_default();
                title = matches!(t.as_str(), "title" | "ctrTitle");
                bullets = matches!(t.as_str(), "" | "body" | "obj");
            }
            Ev::Start { name: "p", empty, .. } => {
                para = Some((Vec::new(), 0));
                if empty {
                    para = None;
                }
            }
            Ev::Start { name: "pPr", attrs, .. } => {
                if let Some((_, lvl)) = para.as_mut() {
                    *lvl = attr(attrs, "lvl").and_then(|v| v.parse::<u8>().ok()).unwrap_or(0).min(8);
                }
            }
            Ev::Start { name: "rPr" | "endParaRPr", attrs, .. } => {
                style = Run {
                    text: String::new(),
                    b: attr(attrs, "b").is_some_and(|v| v == "1" || v == "true"),
                    i: attr(attrs, "i").is_some_and(|v| v == "1" || v == "true"),
                    u: attr(attrs, "u").is_some_and(|v| v != "none"),
                };
            }
            Ev::Start { name: "r", empty: false, .. } => style = Run::default(),
            Ev::Start { name: "t", empty: false, .. } => in_text = true,
            Ev::End { name: "t" } => in_text = false,
            Ev::Text(t) if in_text => {
                if let Some((runs, _)) = para.as_mut() {
                    let mut s = String::new();
                    crate::content::decode_entities(t, &mut s);
                    push_text(runs, &s, &style);
                }
            }
            Ev::Start { name: "br", .. } => {
                if let Some((runs, _)) = para.as_mut() {
                    push_text(runs, "\n", &style);
                }
            }
            Ev::End { name: "p" } => {
                let Some((runs, lvl)) = para.take() else { continue };
                if let Some(t) = table.as_mut() {
                    t.add_text(runs_text(&runs).trim_end());
                } else if !blank(&runs) {
                    out.push(if title { Block::H { level: 2, runs } } else { Block::P { runs, list: if bullets { lvl + 1 } else { 0 } } });
                }
            }
            Ev::Start { name: "tbl", empty: false, .. } => table = Some(Table::default()),
            Ev::Start { name: "tr", empty: false, .. } => {
                if let Some(t) = table.as_mut() {
                    t.rows.push(Vec::new());
                }
            }
            Ev::Start { name: "tc", empty: false, .. } => {
                if let Some(row) = table.as_mut().and_then(|t| t.rows.last_mut()) {
                    row.push(String::new());
                }
            }
            Ev::End { name: "tbl" } => {
                if let Some(t) = table.take() {
                    push_table(out, t.rows, true);
                }
            }
            Ev::Start { name: "blip", attrs, .. } => {
                if let Some(target) = rel_attr(attrs, "embed").and_then(|id| rel.get(&id)) {
                    images.push(target.clone());
                }
            }
            _ => {}
        }
    }
    for img in images {
        out.image(z, &img);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn package(dir: &Path, name: &str, parts: &[(&str, &[u8])]) -> std::path::PathBuf {
        let p = dir.join(name);
        let mut w = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        for (n, data) in parts {
            w.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap();
        p
    }

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0];

    #[test]
    fn word_headings_styles_lists_tables_images() {
        let d = tempfile::tempdir().unwrap();
        let styles =
            br#"<w:styles xmlns:w="w"><w:style w:styleId="Kop1"><w:name w:val="heading 1"/></w:style><w:style w:styleId="Titel"><w:name w:val="Title"/></w:style></w:styles>"#;
        let doc = br#"<?xml version="1.0"?><w:document xmlns:w="w" xmlns:a="a" xmlns:r="r"><w:body>
<w:p><w:pPr><w:pStyle w:val="Titel"/></w:pPr><w:r><w:t>Q3 report</w:t></w:r></w:p>
<w:p><w:pPr><w:pStyle w:val="Kop1"/><w:rPr><w:b/></w:rPr></w:pPr><w:r><w:t>Summary</w:t></w:r></w:p>
<w:p><w:r><w:t xml:space="preserve">Plain </w:t></w:r><w:r><w:rPr><w:b/><w:i w:val="0"/></w:rPr><w:t>bold</w:t></w:r><w:r><w:rPr><w:u w:val="single"/></w:rPr><w:t> &amp; underlined</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t>nested bullet</w:t></w:r></w:p>
<w:p/>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Region</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Sales</w:t></w:r></w:p></w:tc></w:tr>
<w:tr><w:tc><w:p><w:r><w:t>North</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>12</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
<w:p><w:r><w:drawing><a:blip r:embed="rId9"/></w:drawing></w:r></w:p>
<w:p><w:r><mc:AlternateContent><mc:Choice><w:t>once</w:t></mc:Choice><mc:Fallback><w:p><w:r><w:t>twice</w:t></w:r></w:p></mc:Fallback></mc:AlternateContent></w:r></w:p>
</w:body></w:document>"#;
        let rels = br#"<Relationships><Relationship Id="rId9" Target="media/image1.png"/><Relationship Id="rId2" Target="http://x" TargetMode="External"/></Relationships>"#;
        let p = package(d.path(), "r.docx", &[("word/document.xml", doc), ("word/styles.xml", styles), ("word/_rels/document.xml.rels", rels), ("word/media/image1.png", PNG)]);
        let doc = render(&p, "docx").unwrap();
        let b = &doc.blocks;
        assert_eq!(b[0], Block::H { level: 1, runs: vec![Run { text: "Q3 report".into(), ..Default::default() }] });
        assert!(matches!(&b[1], Block::H { level: 1, runs } if runs[0].text == "Summary" && !runs[0].b), "{:?}", b[1]);
        let Block::P { runs, list: 0 } = &b[2] else { panic!("{:?}", b[2]) };
        assert_eq!(runs.len(), 3);
        assert_eq!((runs[1].text.as_str(), runs[1].b, runs[1].i), ("bold", true, false));
        assert_eq!((runs[2].text.as_str(), runs[2].u), (" & underlined", true));
        assert!(matches!(&b[3], Block::P { list: 2, .. }));
        assert_eq!(b[4], Block::Table { rows: vec![vec!["Region".into(), "Sales".into()], vec!["North".into(), "12".into()]], header: false });
        assert!(matches!(&b[5], Block::Img { src } if src.starts_with("data:image/png;base64,")));
        assert!(matches!(&b[6], Block::P { runs, .. } if runs_text(runs) == "once"));
        assert_eq!(b.len(), 7, "{b:?}");
        assert!(!doc.truncated);
    }

    #[test]
    fn excel_sheets_as_tables() {
        let d = tempfile::tempdir().unwrap();
        let wb = br#"<workbook><sheets><sheet name="Sales" sheetId="1" r:id="rId1"/><sheet name="Secret" state="hidden" r:id="rId2"/><sheet name="Notes" r:id="rId3"/></sheets></workbook>"#;
        let rels = br#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Target="worksheets/sheet2.xml"/><Relationship Id="rId3" Target="/xl/worksheets/sheet3.xml"/></Relationships>"#;
        let ss = br#"<sst><si><t>Region</t></si><si><r><t>Am</t></r><r><t>ount</t></r><rPh><t>x</t></rPh></si><si><t>North &amp; East</t></si></sst>"#;
        let s1 = br#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="C1" t="s"><v>1</v></c></row><row r="2"><c r="A2" t="s"><v>2</v></c><c r="C2"><v>1250.5</v></c><c r="D2" t="b"><v>1</v></c><c r="E2"/></row></sheetData></worksheet>"#;
        let s3 = br#"<worksheet><sheetData><row r="1"><c r="B1" t="inlineStr"><is><t>hello</t></is></c></row></sheetData></worksheet>"#;
        let p = package(
            d.path(),
            "b.xlsx",
            &[("xl/workbook.xml", wb), ("xl/_rels/workbook.xml.rels", rels), ("xl/sharedStrings.xml", ss), ("xl/worksheets/sheet1.xml", s1), ("xl/worksheets/sheet3.xml", s3)],
        );
        let doc = render(&p, "xlsx").unwrap();
        assert_eq!(doc.blocks[0], Block::Section { title: "Sales".into() });
        assert_eq!(
            doc.blocks[1],
            Block::Table {
                rows: vec![vec!["Region".into(), "".into(), "Amount".into(), "".into()], vec!["North & East".into(), "".into(), "1250.5".into(), "TRUE".into()]],
                header: true
            }
        );
        assert_eq!(doc.blocks[2], Block::Section { title: "Notes".into() });
        assert_eq!(doc.blocks[3], Block::Table { rows: vec![vec!["".into(), "hello".into()]], header: true });
        assert_eq!(doc.blocks.len(), 4);
    }

    #[test]
    fn powerpoint_slides_in_order() {
        let d = tempfile::tempdir().unwrap();
        let pres = br#"<p:presentation><p:sldIdLst><p:sldId id="257" r:id="rId3"/><p:sldId id="256" r:id="rId2"/></p:sldIdLst></p:presentation>"#;
        let prels = br#"<Relationships><Relationship Id="rId2" Target="slides/slide1.xml"/><Relationship Id="rId3" Target="slides/slide2.xml"/></Relationships>"#;
        let s1 = br#"<p:sld><p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>Second</a:t></a:r></a:p></p:txBody></p:sp></p:sld>"#;
        let s2 = br#"<p:sld><p:sp><p:nvSpPr><p:nvPr><p:ph type="ctrTitle"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>First</a:t></a:r></a:p></p:txBody></p:sp>
<p:sp><p:nvSpPr><p:nvPr><p:ph idx="1"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:rPr b="1"/><a:t>Point</a:t></a:r></a:p><a:p><a:pPr lvl="1"/><a:r><a:t>Sub point</a:t></a:r></a:p></p:txBody></p:sp>
<p:pic><p:blipFill><a:blip r:embed="rId5"/></p:blipFill></p:pic></p:sld>"#;
        let s2rels = br#"<Relationships><Relationship Id="rId5" Target="../media/image2.png"/></Relationships>"#;
        let p = package(
            d.path(),
            "deck.pptx",
            &[
                ("ppt/presentation.xml", pres),
                ("ppt/_rels/presentation.xml.rels", prels),
                ("ppt/slides/slide1.xml", s1),
                ("ppt/slides/slide2.xml", s2),
                ("ppt/slides/_rels/slide2.xml.rels", s2rels),
                ("ppt/media/image2.png", PNG),
            ],
        );
        let b = render(&p, "pptx").unwrap().blocks;
        assert_eq!(b[0], Block::Section { title: "Slide 1".into() });
        assert!(matches!(&b[1], Block::H { level: 2, runs } if runs_text(runs) == "First"), "{b:?}");
        assert!(matches!(&b[2], Block::P { list: 1, runs } if runs[0].b && runs[0].text == "Point"));
        assert!(matches!(&b[3], Block::P { list: 2, runs } if runs_text(runs) == "Sub point"));
        assert!(matches!(&b[4], Block::Img { .. }));
        assert_eq!(b[5], Block::Section { title: "Slide 2".into() });
        assert!(matches!(&b[6], Block::H { runs, .. } if runs_text(runs) == "Second"));
    }

    #[test]
    fn hostile_packages_stay_small() {
        let d = tempfile::tempdir().unwrap();
        // One long shared string used by every cell.
        let wb = br#"<workbook><sheets><sheet name="S" r:id="rId1"/></sheets></workbook>"#;
        let rels = br#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#;
        let ss = format!("<sst><si><t>{}</t></si></sst>", "x".repeat(100_000));
        let mut sheet = String::from("<worksheet><sheetData>");
        for r in 0..500 {
            sheet.push_str(&format!("<row r=\"{}\">", r + 1));
            for _ in 0..40 {
                sheet.push_str(r#"<c t="s"><v>0</v></c>"#);
            }
            sheet.push_str("</row>");
        }
        sheet.push_str("</sheetData></worksheet>");
        let p = package(
            d.path(),
            "big.xlsx",
            &[("xl/workbook.xml", wb), ("xl/_rels/workbook.xml.rels", rels), ("xl/sharedStrings.xml", ss.as_bytes()), ("xl/worksheets/sheet1.xml", sheet.as_bytes())],
        );
        let doc = render(&p, "xlsx").unwrap();
        let bytes: usize = doc.blocks.iter().map(block_bytes).sum();
        assert!(bytes < 30 * 1024 * 1024, "{bytes}");

        // The same slide listed many times is shown once; nested <w:p> is capped.
        let pres = format!("<p:presentation>{}</p:presentation>", r#"<p:sldId r:id="rId2"/>"#.repeat(500));
        let prels = br#"<Relationships><Relationship Id="rId2" Target="slides/slide1.xml"/></Relationships>"#;
        let s1 = br#"<p:sld><p:sp><p:txBody><a:p><a:r><a:t>Only</a:t></a:r></a:p></p:txBody></p:sp></p:sld>"#;
        let p = package(d.path(), "dup.pptx", &[("ppt/presentation.xml", pres.as_bytes()), ("ppt/_rels/presentation.xml.rels", prels), ("ppt/slides/slide1.xml", s1)]);
        assert_eq!(render(&p, "pptx").unwrap().blocks.iter().filter(|b| matches!(b, Block::Section { .. })).count(), 1);

        let doc = format!("<w:document><w:body>{}<w:r><w:t>deep</w:t></w:r></w:body></w:document>", "<w:p>".repeat(200_000));
        let p = package(d.path(), "deep.docx", &[("word/document.xml", doc.as_bytes())]);
        let t = std::time::Instant::now();
        let _ = render(&p, "docx");
        assert!(t.elapsed() < std::time::Duration::from_secs(3));
    }

    #[test]
    fn helpers() {
        assert_eq!(column_of("A1"), Some(0));
        assert_eq!(column_of("Z9"), Some(25));
        assert_eq!(column_of("AA10"), Some(26));
        assert_eq!(column_of("BC12"), Some(54));
        assert_eq!(column_of("ZZZZZZZZZZZZZZZZ1"), None);
        assert_eq!(resolve("ppt/slides", "../media/a.png"), "ppt/media/a.png");
        assert_eq!(resolve("xl", "/xl/worksheets/s.xml"), "xl/worksheets/s.xml");
        assert_eq!(attr(r#"w:val="x &amp; y" r:id='rId1'"#, "id").as_deref(), Some("rId1"));
        assert_eq!(rel_attr(r#"id="257" r:id="rId3""#, "id").as_deref(), Some("rId3"));
        assert_eq!(attr(r#"w:val="x &amp; y""#, "val").as_deref(), Some("x & y"));
        assert!(render(Path::new("/nonexistent.docx"), "docx").is_none());
    }
}
