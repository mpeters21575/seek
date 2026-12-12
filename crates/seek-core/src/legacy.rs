//! Quick Look and searchable text for the binary formats of Office 97–2003: Word
//! (`.doc`), Excel (`.xls`) and PowerPoint (`.ppt`). Text, tables, sheets and slides
//! come out as the same [`Block`]s as [`crate::office`] gives; formatting and pictures
//! don't. Excel files are read by `calamine`; Word and PowerPoint text is read here
//! from the compound file (`cfb`), following [MS-DOC] and [MS-PPT].
//!
//! [MS-DOC]: https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/
//! [MS-PPT]: https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-ppt/

use crate::office::{push_table, Block, Doc, Out, Run, MAX_CELL_CHARS, MAX_COLS, MAX_ROWS, MAX_SHEETS};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

/// One stream read from a compound file, at most.
const MAX_STREAM: u64 = 64 * 1024 * 1024;
/// Characters of document text read from a Word file.
const MAX_CHARS: usize = 2 * 1024 * 1024;
/// Cells calamine may load for a whole workbook (it reads every sheet on open).
const MAX_XLS_CELLS: usize = 4_000_000;
/// Nesting of PowerPoint records followed.
const MAX_DEPTH: usize = 16;

/// The binary format behind an extension (templates and slide shows included).
pub fn format(ext_lower: &str) -> Option<&'static str> {
    Some(match ext_lower {
        "doc" | "dot" => "doc",
        "xls" | "xlt" => "xls",
        "ppt" | "pps" | "pot" => "ppt",
        _ => return None,
    })
}

/// Contents of a `.doc`, `.xls` or `.ppt`; `None` if unreadable (encrypted, damaged,
/// older than Office 97, or not that format after all).
pub fn render(path: &Path, ext_lower: &str) -> Option<Doc> {
    let fmt = format(ext_lower)?;
    crate::content::guarded_pdf(|| {
        let mut out = Out::default();
        match fmt {
            "doc" => doc(path, &mut out)?,
            "xls" => xls(path, &mut out)?,
            _ => ppt(path, &mut out)?,
        }
        Some(out.into_doc())
    })
}

fn para(text: &str, list: u8) -> Block {
    Block::P { runs: vec![Run { text: text.to_string(), ..Default::default() }], list }
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i.checked_add(2)?)?.try_into().ok()?))
}

fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i.checked_add(4)?)?.try_into().ok()?))
}

fn read_stream(cf: &mut cfb::CompoundFile<std::fs::File>, name: &str) -> Option<Vec<u8>> {
    let s = cf.open_stream(name).ok()?;
    if s.len() > MAX_STREAM {
        return None;
    }
    let mut v = Vec::with_capacity(s.len() as usize);
    s.take(MAX_STREAM).read_to_end(&mut v).ok()?;
    Some(v)
}

fn utf16(b: &[u8]) -> String {
    let u: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
    String::from_utf16_lossy(&u)
}

// ───────────────────────────── Word ─────────────────────────────

fn doc(path: &Path, out: &mut Out) -> Option<()> {
    let mut cf = cfb::open(path).ok()?;
    let wd = read_stream(&mut cf, "WordDocument")?;
    let (text, row_ends) = doc_text(&wd, |name| read_stream(&mut cf, name))?;
    let row_end = |fc: u32| {
        if row_ends.is_empty() {
            return None; // no paragraph properties: guess
        }
        let i = row_ends.partition_point(|r| r.1 <= fc);
        Some(row_ends.get(i).is_some_and(|r| r.0 <= fc))
    };
    doc_blocks(&text, row_end, out);
    Some(())
}

/// The main document text (body only: no headers, footnotes or comments), with
/// Word's control characters still in it and each character's offset in the
/// WordDocument stream; and the stream ranges of the paragraphs that end a table row.
#[allow(clippy::type_complexity)]
fn doc_text(wd: &[u8], mut stream: impl FnMut(&str) -> Option<Vec<u8>>) -> Option<(Vec<(char, u32)>, Vec<(u32, u32)>)> {
    if u16_at(wd, 0)? != 0xA5EC {
        return None;
    }
    let flags = u16_at(wd, 0x0A)?;
    if flags & 0x0100 != 0 {
        return None; // encrypted
    }
    // The FIB: a fixed part, then counted arrays of shorts, longs and (fc, lcb) pairs.
    let mut pos = 32;
    let csw = u16_at(wd, pos)? as usize;
    pos += 2 + csw * 2;
    let cslw = u16_at(wd, pos)? as usize;
    let longs = pos + 2;
    pos += 2 + cslw * 4;
    let ccp_text = u32_at(wd, longs + 3 * 4)? as usize;
    let pairs = u16_at(wd, pos)? as usize;
    pos += 2;
    if pairs <= 33 {
        return None; // Word 6/95: no piece table where Word 97+ has it
    }
    let fc_clx = u32_at(wd, pos + 33 * 8)? as usize;
    let lcb_clx = u32_at(wd, pos + 33 * 8 + 4)? as usize;
    let table = stream(if flags & 0x0200 != 0 { "1Table" } else { "0Table" })?;
    let clx = table.get(fc_clx..fc_clx.checked_add(lcb_clx)?)?;
    // Clx: property modifiers (0x01) to skip, then the piece table (0x02).
    let mut i = 0;
    while clx.get(i) == Some(&1) {
        i += 3 + u16_at(clx, i + 1)? as usize;
    }
    if clx.get(i) != Some(&2) {
        return None;
    }
    let lcb = u32_at(clx, i + 1)? as usize;
    let plc = clx.get(i + 5..(i + 5).checked_add(lcb)?)?;
    if lcb < 4 || !(lcb - 4).is_multiple_of(12) {
        return None;
    }
    let n = (lcb - 4) / 12;
    let mut text: Vec<(char, u32)> = Vec::new();
    for k in 0..n {
        let start = u32_at(plc, k * 4)? as usize;
        let end = (u32_at(plc, (k + 1) * 4)? as usize).min(ccp_text);
        if start >= ccp_text || text.len() > MAX_CHARS {
            break;
        }
        if end <= start {
            continue;
        }
        let count = (end - start).min(MAX_CHARS);
        let fc = u32_at(plc, (n + 1) * 4 + k * 8 + 2)?;
        if fc & 0x4000_0000 != 0 {
            // "Compressed": one byte per character, Windows-1252.
            let off = (fc & 0x3FFF_FFFF) / 2;
            let Some(bytes) = wd.get(off as usize..(off as usize).saturating_add(count)) else { continue };
            text.extend(bytes.iter().enumerate().map(|(i, &b)| (crate::content::cp1252(b), off + i as u32)));
        } else {
            let Some(bytes) = wd.get(fc as usize..(fc as usize).saturating_add(count * 2)) else { continue };
            let units = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c));
            let mut at = fc;
            for c in char::decode_utf16(units) {
                let c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
                text.push((c, at));
                at += 2 * c.len_utf16() as u32;
            }
        }
    }
    let row_ends = row_end_paragraphs(wd, &table, pos).unwrap_or_default();
    Some((text, row_ends))
}

/// Stream ranges of the paragraphs marked as table row ends (`sprmPFTtp`), from the
/// paragraph property pages (PlcBtePapx → PapxFkp). `pairs` is where the FIB's
/// (fc, lcb) pairs start.
fn row_end_paragraphs(wd: &[u8], table: &[u8], pairs: usize) -> Option<Vec<(u32, u32)>> {
    let fc = u32_at(wd, pairs + 13 * 8)? as usize;
    let lcb = u32_at(wd, pairs + 13 * 8 + 4)? as usize;
    let plc = table.get(fc..fc.checked_add(lcb)?)?;
    if lcb < 4 || !(lcb - 4).is_multiple_of(8) {
        return None;
    }
    let n = (lcb - 4) / 8;
    let mut ends = Vec::new();
    for i in 0..n {
        let pn = (u32_at(plc, (n + 1) * 4 + i * 4)? & 0x3F_FFFF) as usize;
        let Some(page) = wd.get(pn * 512..pn * 512 + 512) else { continue };
        let cpara = page[511] as usize;
        for j in 0..cpara {
            let (Some(start), Some(end)) = (u32_at(page, j * 4), u32_at(page, (j + 1) * 4)) else { break };
            let b = *page.get((cpara + 1) * 4 + j * 13).unwrap_or(&0) as usize * 2;
            if b == 0 || b >= 511 {
                continue;
            }
            let (from, len) = match page[b] {
                0 => (b + 2, 2 * *page.get(b + 1).unwrap_or(&0) as usize),
                cb => (b + 1, 2 * cb as usize - 1),
            };
            // Skip the style index (2 bytes) before the properties.
            if let Some(props) = page.get(from + 2..from + len.max(2)) {
                if ends_row(props) {
                    ends.push((start, end));
                }
            }
        }
    }
    ends.sort_unstable();
    Some(ends)
}

/// The paragraph properties set sprmPFTtp or sprmPFInnerTtp.
fn ends_row(mut props: &[u8]) -> bool {
    while let Some(sprm) = u16_at(props, 0) {
        props = &props[2..];
        let size = match sprm >> 13 {
            0 | 1 => 1,
            2 | 4 | 5 => 2,
            3 => 4,
            7 => 3,
            // Variable: a size byte first; sprmTDefTable has a 2-byte size (plus one).
            _ if sprm == 0xD608 => 1 + u16_at(props, 0).unwrap_or(0) as usize,
            _ if sprm == 0xC615 && props.first() == Some(&255) => return false,
            _ => 1 + *props.first().unwrap_or(&0) as usize,
        };
        if matches!(sprm, 0x2417 | 0x244C) && props.first() == Some(&1) {
            return true;
        }
        let Some(rest) = props.get(size..) else { return false };
        props = rest;
    }
    false
}

/// Paragraphs and tables from Word's text stream. `\r` ends a paragraph; in a table,
/// 0x07 ends a cell, or the row when `row_end` says so for its stream offset (`None`:
/// unknown, then an empty "cell" ends the row). Field instructions (between 0x13 and
/// 0x14) are dropped, their results kept.
fn doc_blocks(text: &[(char, u32)], row_end: impl Fn(u32) -> Option<bool>, out: &mut Out) {
    let mut fields: Vec<bool> = Vec::new(); // per open field: still in its instructions
    let mut cur = String::new();
    let mut row: Vec<String> = Vec::new();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut width = 0usize;
    let flush_table = |rows: &mut Vec<Vec<String>>, out: &mut Out| {
        if !rows.is_empty() {
            push_table(out, std::mem::take(rows), false);
        }
    };
    for &(c, fc) in text {
        if out.full() {
            out.truncated = true;
            return;
        }
        match c {
            '\u{13}' if fields.len() < 64 => fields.push(true),
            '\u{14}' => {
                if let Some(f) = fields.last_mut() {
                    *f = false;
                }
            }
            '\u{15}' => {
                fields.pop();
            }
            _ if fields.last() == Some(&true) => {}
            '\u{07}' => {
                // Without paragraph properties: a row ends with an empty mark, but an
                // empty cell looks the same, so trust that only once the row is as
                // wide as the first one.
                let ends = row_end(fc).unwrap_or(cur.is_empty() && !row.is_empty() && row.len() >= width);
                if ends {
                    if !cur.trim().is_empty() {
                        row.push(std::mem::take(&mut cur).trim_end().to_string());
                    }
                    cur.clear();
                    width = width.max(row.len());
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.push(std::mem::take(&mut cur).trim_end().to_string());
                }
            }
            '\r' => {
                if !row.is_empty() {
                    cur.push('\n'); // another paragraph in the same cell
                } else {
                    flush_table(&mut rows, out);
                    width = 0;
                    let p = std::mem::take(&mut cur);
                    if !p.trim().is_empty() {
                        out.push(para(p.trim_end(), 0));
                    }
                }
            }
            '\u{0b}' | '\u{0c}' | '\u{0e}' => cur.push('\n'),
            '\t' => cur.push('\t'),
            '\u{1e}' => cur.push('‑'),
            c if (c as u32) < 0x20 => {} // pictures, footnote marks, soft hyphens, …
            c => cur.push(c),
        }
    }
    if !row.is_empty() {
        rows.push(row);
    }
    flush_table(&mut rows, out);
    if !cur.trim().is_empty() {
        out.push(para(cur.trim_end(), 0));
    }
}

// ───────────────────────────── Excel ─────────────────────────────

fn xls(path: &Path, out: &mut Out) -> Option<()> {
    use calamine::{Data, Reader, SheetType, SheetVisible};
    let mut opts = calamine::XlsOptions::default();
    opts.max_cells = MAX_XLS_CELLS;
    let file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let mut wb = calamine::Xls::new_with_options(file, opts).ok()?;
    let mut sheets: Vec<String> = wb.sheets_metadata().iter().filter(|s| s.visible == SheetVisible::Visible && s.typ == SheetType::WorkSheet).map(|s| s.name.clone()).collect();
    if sheets.len() > MAX_SHEETS {
        sheets.truncate(MAX_SHEETS);
        out.truncated = true;
    }
    for name in sheets {
        let Ok(range) = wb.worksheet_range(&name) else { continue };
        out.push(Block::Section { title: name });
        let first_col = range.start().map_or(0, |(_, c)| c as usize);
        let mut rows: Vec<Vec<String>> = Vec::new();
        for r in range.rows() {
            if rows.len() >= MAX_ROWS {
                out.truncated = true;
                break;
            }
            let mut row = vec![String::new(); first_col.min(MAX_COLS)];
            for cell in r {
                if row.len() >= MAX_COLS {
                    out.truncated = true;
                    break;
                }
                let shown = match cell {
                    Data::Empty => String::new(),
                    Data::String(s) | Data::DateTimeIso(s) | Data::DurationIso(s) => match s.char_indices().nth(MAX_CELL_CHARS) {
                        Some((cut, _)) => format!("{}…", &s[..cut]),
                        None => s.clone(),
                    },
                    Data::Int(i) => i.to_string(),
                    Data::Float(f) => crate::office::general_number(*f),
                    Data::Bool(b) => (if *b { "TRUE" } else { "FALSE" }).into(),
                    Data::DateTime(dt) => {
                        let v = dt.as_f64();
                        let (y, mo, d, h, mi, s, _) = dt.to_ymd_hms_milli();
                        let day = format!("{y:04}-{mo:02}-{d:02}");
                        let clock = if s == 0 { format!("{h:02}:{mi:02}") } else { format!("{h:02}:{mi:02}:{s:02}") };
                        match (v >= 1.0 && !dt.is_duration(), v.fract() != 0.0) {
                            (true, true) => format!("{day} {clock}"),
                            (true, false) => day,
                            _ => clock,
                        }
                    }
                    Data::Error(e) => format!("{e}"),
                };
                row.push(shown);
            }
            rows.push(row);
        }
        // Drop empty trailing columns.
        let width = rows.iter().map(|r| r.iter().rposition(|c| !c.is_empty()).map_or(0, |i| i + 1)).max().unwrap_or(0);
        for r in &mut rows {
            r.truncate(width);
        }
        push_table(out, rows, true);
        if out.full() {
            break;
        }
    }
    Some(())
}

// ───────────────────────────── PowerPoint ─────────────────────────────

const RT_DOCUMENT: u16 = 0x03E8;
const RT_SLIDE: u16 = 0x03EE;
const RT_SLIDE_PERSIST_ATOM: u16 = 0x03F3;
const RT_TEXT_HEADER_ATOM: u16 = 0x0F9F;
const RT_TEXT_CHARS_ATOM: u16 = 0x0FA0;
const RT_TEXT_BYTES_ATOM: u16 = 0x0FA8;
const RT_SLIDE_LIST_WITH_TEXT: u16 = 0x0FF0;
const RT_PERSIST_DIRECTORY_ATOM: u16 = 0x1772;
const RT_CLIENT_TEXTBOX: u16 = 0xF00D;

/// A record: (instance, type, body).
struct Rec<'a> {
    instance: u16,
    kind: u16,
    container: bool,
    body: &'a [u8],
}

/// The records one after another in `data` (a stream, or a container's body).
fn records(data: &[u8]) -> impl Iterator<Item = Rec<'_>> {
    let mut pos = 0usize;
    std::iter::from_fn(move || {
        let ver_inst = u16_at(data, pos)?;
        let kind = u16_at(data, pos + 2)?;
        let len = u32_at(data, pos + 4)? as usize;
        let body = data.get(pos + 8..(pos + 8).checked_add(len)?)?;
        pos += 8 + len;
        Some(Rec { instance: ver_inst >> 4, kind, container: ver_inst & 0xF == 0xF, body })
    })
}

/// Text of a TextCharsAtom or TextBytesAtom, if `r` is one.
fn atom_text(r: &Rec) -> Option<String> {
    match r.kind {
        RT_TEXT_CHARS_ATOM => Some(utf16(r.body)),
        RT_TEXT_BYTES_ATOM => Some(r.body.iter().map(|&b| b as char).collect()),
        _ => None,
    }
}

/// Text on one slide: (text type from the TextHeaderAtom, text).
#[derive(Default)]
struct SlideText {
    persist: Option<u32>,
    texts: Vec<(u32, String)>,
}

fn ppt(path: &Path, out: &mut Out) -> Option<()> {
    let mut cf = cfb::open(path).ok()?;
    let pd = read_stream(&mut cf, "PowerPoint Document")?;
    // Edits are appended to the stream, so later records win: the last Document
    // container is the current one, and later persist entries replace earlier ones.
    let mut persist: HashMap<u32, usize> = HashMap::new();
    let mut document: Option<&[u8]> = None;
    for r in records(&pd) {
        match r.kind {
            RT_DOCUMENT => document = Some(r.body),
            RT_PERSIST_DIRECTORY_ATOM => {
                let mut i = 0;
                while let Some(head) = u32_at(r.body, i) {
                    let (first, count) = (head & 0xFFFFF, (head >> 20) as usize);
                    for k in 0..count {
                        let Some(off) = u32_at(r.body, i + 4 + k * 4) else { break };
                        persist.insert(first + k as u32, off as usize);
                    }
                    i += 4 + count * 4;
                }
            }
            _ => {}
        }
    }

    // Placeholder text (titles, bullets) lives in the document's slide list, in slide order.
    let mut slides: Vec<SlideText> = Vec::new();
    if let Some(doc) = document {
        for r in records(doc) {
            if r.kind != RT_SLIDE_LIST_WITH_TEXT || r.instance != 0 {
                continue;
            }
            let mut kind = 4; // "other" until a TextHeaderAtom says otherwise
            for a in records(r.body) {
                match a.kind {
                    RT_SLIDE_PERSIST_ATOM => {
                        slides.push(SlideText { persist: u32_at(a.body, 0), texts: Vec::new() });
                        kind = 4;
                    }
                    RT_TEXT_HEADER_ATOM => kind = u32_at(a.body, 0).unwrap_or(4),
                    _ => {
                        if let (Some(t), Some(s)) = (atom_text(&a), slides.last_mut()) {
                            s.texts.push((kind, t));
                        }
                    }
                }
            }
        }
    }

    // Text boxes that aren't placeholders live in the slide itself. Each slide record is
    // walked once, within one budget for the whole file: a crafted slide list can point
    // thousands of entries at one slide full of boxes.
    let mut walked = std::collections::HashSet::new();
    let mut budget = 10_000usize;
    for s in &mut slides {
        let Some(&off) = s.persist.and_then(|p| persist.get(&p)) else { continue };
        if budget == 0 || !walked.insert(off) {
            continue;
        }
        let Some(r) = pd.get(off..).and_then(|d| records(d).next()) else { continue };
        if r.kind != RT_SLIDE {
            continue;
        }
        let mut boxes = Vec::new();
        textboxes(r.body, false, 0, &mut boxes);
        budget = budget.saturating_sub(boxes.len());
        let mut have: std::collections::HashSet<String> = s.texts.iter().map(|(_, t)| t.clone()).collect();
        for t in boxes {
            if have.insert(t.1.clone()) {
                s.texts.push(t);
            }
        }
    }

    if slides.is_empty() {
        // No slide list: show whatever text the stream holds.
        let mut boxes = Vec::new();
        textboxes(&pd, true, 0, &mut boxes);
        slides.push(SlideText { persist: None, texts: boxes });
    }
    let numbered = slides.len() > 1 || slides[0].persist.is_some();
    for (n, s) in slides.iter().enumerate() {
        if numbered {
            out.push(Block::Section { title: format!("Slide {}", n + 1) });
        }
        for (kind, text) in &s.texts {
            // 0 title, 6 centred title; 1 body, 5 centred body, 7/8 half/quarter body.
            let (title, body) = (matches!(kind, 0 | 6), matches!(kind, 1 | 5 | 7 | 8));
            for line in text.split(['\r', '\u{0b}']) {
                let line: String = line.chars().filter(|c| *c == '\t' || (*c as u32) >= 0x20).collect();
                if line.trim().is_empty() {
                    continue;
                }
                out.push(if title { Block::H { level: 2, runs: vec![Run { text: line, ..Default::default() }] } } else { para(&line, u8::from(body)) });
            }
        }
        if out.full() {
            out.truncated = true;
            break;
        }
    }
    Some(())
}

/// Text atoms inside the text boxes of `data` (or anywhere, with `everywhere`).
fn textboxes(data: &[u8], everywhere: bool, depth: usize, out: &mut Vec<(u32, String)>) {
    if depth > MAX_DEPTH || out.len() > 10_000 {
        return;
    }
    let mut kind = 4;
    for r in records(data) {
        if r.container {
            textboxes(r.body, everywhere || r.kind == RT_CLIENT_TEXTBOX, depth + 1, out);
        } else if r.kind == RT_TEXT_HEADER_ATOM {
            kind = u32_at(r.body, 0).unwrap_or(4);
        } else if everywhere {
            if let Some(t) = atom_text(&r) {
                out.push((kind, t));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(blocks: &[Block]) -> Vec<String> {
        blocks
            .iter()
            .map(|b| match b {
                Block::H { runs, .. } => format!("H:{}", crate::office::runs_text(runs)),
                Block::P { runs, list } => format!("P{list}:{}", crate::office::runs_text(runs)),
                Block::Table { rows, .. } => format!("T:{rows:?}"),
                Block::Section { title } => format!("S:{title}"),
                Block::Img { .. } => "IMG".into(),
            })
            .collect()
    }

    #[test]
    fn word_text_stream() {
        let mut out = Out::default();
        let chars = |s: &str| s.chars().map(|c| (c, 0)).collect::<Vec<_>>();
        let text = "Title\rHello \u{13} HYPERLINK \"x\" \u{14}link\u{15} there\u{0b}next line\rA\u{07}B\u{07}\u{07}C\u{07}D\u{07}\u{07}After\r\u{01}\r";
        doc_blocks(&chars(text), |_| None, &mut out);
        assert_eq!(texts(&out.blocks), vec!["P0:Title".to_string(), "P0:Hello link there\nnext line".into(), r#"T:[["A", "B"], ["C", "D"]]"#.into(), "P0:After".into(),]);
    }

    #[test]
    fn records_and_text_atoms() {
        fn rec(ver_inst: u16, kind: u16, body: &[u8]) -> Vec<u8> {
            let mut v = Vec::new();
            v.extend(ver_inst.to_le_bytes());
            v.extend(kind.to_le_bytes());
            v.extend((body.len() as u32).to_le_bytes());
            v.extend(body);
            v
        }
        let chars: Vec<u8> = "Hé\rthere".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let tb = [rec(0, RT_TEXT_HEADER_ATOM, &1u32.to_le_bytes()), rec(0, RT_TEXT_CHARS_ATOM, &chars)].concat();
        let data = [rec(0x000F, RT_SLIDE, &rec(0x000F, RT_CLIENT_TEXTBOX, &tb)), rec(0, RT_TEXT_BYTES_ATOM, b"loose")].concat();
        let mut found = Vec::new();
        textboxes(&data, false, 0, &mut found);
        assert_eq!(found, vec![(1, "Hé\rthere".to_string())]);
        // Truncated records end the walk instead of reading past the data.
        assert_eq!(records(&data[..data.len() - 2]).count(), 1);
    }

    /// Many slide-list entries pointing at one slide full of text boxes used to be
    /// walked once per entry, with an O(n²) duplicate check: minutes for a 0.5 MB file.
    #[test]
    fn repeated_slide_entries_are_cheap() {
        use std::io::Write;
        fn rec(ver_inst: u16, kind: u16, body: &[u8]) -> Vec<u8> {
            [&ver_inst.to_le_bytes()[..], &kind.to_le_bytes(), &(body.len() as u32).to_le_bytes(), body].concat()
        }
        let tb: Vec<u8> = (0..10_000).flat_map(|i| rec(0x000F, RT_CLIENT_TEXTBOX, &rec(0, RT_TEXT_BYTES_ATOM, format!("t{i}").as_bytes()))).collect();
        let slide = rec(0x000F, RT_SLIDE, &tb);
        let persist_dir = [((1u32 << 20) | 1).to_le_bytes(), 0u32.to_le_bytes()].concat();
        let mut atom = vec![0u8; 20];
        atom[..4].copy_from_slice(&1u32.to_le_bytes());
        let list: Vec<u8> = (0..2_000).flat_map(|_| rec(0, RT_SLIDE_PERSIST_ATOM, &atom)).collect();
        let doc = rec(0x000F, RT_DOCUMENT, &rec(0x000F, RT_SLIDE_LIST_WITH_TEXT, &list));
        let stream = [slide, doc, rec(0, RT_PERSIST_DIRECTORY_ATOM, &persist_dir)].concat();
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x.ppt");
        let mut cf = cfb::create(&p).unwrap();
        cf.create_stream("PowerPoint Document").unwrap().write_all(&stream).unwrap();
        cf.flush().unwrap();
        drop(cf);
        let t = std::time::Instant::now();
        assert!(render(&p, "ppt").is_some());
        assert!(t.elapsed() < std::time::Duration::from_secs(5), "{:?}", t.elapsed());
    }

    #[test]
    fn formats_and_bad_files() {
        assert_eq!(format("dot"), Some("doc"));
        assert_eq!(format("pps"), Some("ppt"));
        assert_eq!(format("xlsx"), None);
        let d = tempfile::tempdir().unwrap();
        for name in ["a.doc", "b.xls", "c.ppt"] {
            let p = d.path().join(name);
            std::fs::write(&p, b"not an OLE file at all").unwrap();
            assert!(render(&p, &name[2..]).is_none(), "{name}");
        }
    }

    fn fixture(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
    }

    /// Files saved by LibreOffice in the 97–2003 formats.
    #[test]
    fn real_files() {
        let doc = render(&fixture("sample.doc"), "doc").unwrap();
        assert_eq!(
            texts(&doc.blocks),
            vec!["P0:Rapport".to_string(), "P0:Café € — “quote” 日本語 😀".into(), r#"T:[["r0c0", "", "r0c2"], ["r1c0", "r1c1", "r1c2"]]"#.into(), "P0:Na de tabel.".into(),]
        );

        let xls = render(&fixture("sample.xls"), "xls").unwrap();
        assert_eq!(
            texts(&xls.blocks),
            vec![
                "S:Blad1".to_string(),
                r#"T:[["Naam", "Bedrag", "Datum", "Pct", ""], ["Jan", "0.3", "2026-12-10", "0.25", "0.6"]]"#.into(),
                "S:Blad2".into(),
                r#"T:[["tweede"]]"#.into(),
            ]
        );

        let d = tempfile::tempdir().unwrap();
        let ppt = d.path().join("sample.pps");
        let mut raw = Vec::new();
        flate2::read::GzDecoder::new(std::fs::File::open(fixture("sample.ppt.gz")).unwrap()).read_to_end(&mut raw).unwrap();
        std::fs::write(&ppt, raw).unwrap();
        let deck = render(&ppt, "pps").unwrap();
        assert_eq!(texts(&deck.blocks), vec!["S:Slide 1", "H:Met tekstvak", "P0:Losse tekst in een vak", "S:Slide 2", "H:Tweede", "P0:punt a", "P0:punt b"]);
        assert_eq!(crate::content::extract(&ppt, "pps").unwrap(), "Slide 1\nMet tekstvak\nLosse tekst in een vak\n\nSlide 2\nTweede\npunt a\npunt b\n");
    }
}
