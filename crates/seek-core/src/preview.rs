//! What the right-hand pane shows for the selected result.
//!
//! Loaded on demand for one item at a time, so it costs nothing while typing.

use crate::content;
use crate::types::Kind;
use base64::Engine as _;
use serde::Serialize;
use std::io::Read;
use std::path::Path;

#[derive(Serialize, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Preview {
    None,
    Image { src: String },
    Text { text: String },
    Folder { children: Vec<Child> },
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Child {
    pub name: String,
    pub folder: bool,
}

#[derive(Serialize, Debug)]
pub struct Details {
    pub badge: String,
    pub kind_label: String,
    pub size: String,
    pub modified: String,
    pub preview: Preview,
    /// The preview was skipped because a newer selection superseded this one;
    /// the UI must not cache this result.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stale: bool,
    /// The preview is a page of a document (PDF, Word, RTF): the UI draws it as a sheet of
    /// paper instead of as raw text.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub paper: bool,
    /// Branch, remote and recent activity, when the item is a git repository.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git: Option<crate::git::Summary>,
}

/// Previews that parse a whole document (slow for large files).
pub fn heavy_preview(path: &str) -> bool {
    let name = Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    is_document(&ext_upper(&name).to_lowercase())
}

/// PDF, RTF, OpenDocument and every Word, Excel and PowerPoint format, old and new.
fn is_document(ext_lower: &str) -> bool {
    matches!(ext_lower, "pdf" | "rtf") || content::office_family(ext_lower).is_some() || crate::legacy::format(ext_lower).is_some()
}

/// Documents whose preview reads as a page of text: PDF, RTF and every Word format.
/// Not spreadsheets and slides, whose text is cells and bullet points.
pub fn is_page(path: &str) -> bool {
    let name = Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = ext_upper(&name).to_lowercase();
    matches!(ext.as_str(), "pdf" | "rtf") || doc_layout(&ext) == Some("docx")
}

/// How the launcher lays out an Office document: `docx` (pages), `xlsx` (sheets) or `pptx` (slides).
fn doc_layout(ext_lower: &str) -> Option<&'static str> {
    crate::office::base_format(ext_lower).or_else(|| {
        Some(match crate::legacy::format(ext_lower)? {
            "doc" => "docx",
            "xls" => "xlsx",
            _ => "pptx",
        })
    })
}

const MAX_IMAGE: u64 = 8 * 1024 * 1024;
const TEXT_BYTES: usize = 12 * 1024;
const TEXT_LINES: usize = 60;
const FOLDER_CHILDREN: usize = 14;

pub fn ext_upper(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => name[i + 1..].to_uppercase(),
        _ => String::new(),
    }
}

fn image_mime(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "png" => "image/png",
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        "avif" => "image/avif",
        _ => return None,
    })
}

pub fn details(path: &str, kind: Kind, with_preview: bool) -> Details {
    let name = Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if kind == Kind::App {
        return Details {
            badge: "APP".into(),
            kind_label: kind.label().into(),
            size: "—".into(),
            modified: "—".into(),
            preview: Preview::None,
            stale: false,
            paper: false,
            git: None,
        };
    }
    let md = std::fs::metadata(path).ok();
    let modified = md.as_ref().map(|m| crate::format::modified(crate::types::system_time_to_unix(m.modified()))).unwrap_or_else(|| "—".into());
    if kind == Kind::Folder || md.as_ref().is_some_and(|m| m.is_dir()) {
        let mut children = Vec::new();
        let mut n = 0usize;
        if let Ok(rd) = std::fs::read_dir(path) {
            for e in rd.flatten() {
                n += 1;
                if with_preview && children.len() < 400 {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if !name.starts_with('.') {
                        children.push(Child { folder: e.file_type().map(|t| t.is_dir()).unwrap_or(false), name });
                    }
                }
            }
        }
        children.sort_by(|a, b| b.folder.cmp(&a.folder).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        children.truncate(FOLDER_CHILDREN);
        let preview = if with_preview && !children.is_empty() { Preview::Folder { children } } else { Preview::None };
        return Details { badge: "/".into(), kind_label: Kind::Folder.label().into(), size: crate::format::items(n), modified, preview, stale: false, paper: false, git: None };
    }
    let ext = ext_upper(&name);
    let len = md.as_ref().map(|m| m.len()).unwrap_or(0);
    Details {
        badge: if ext.is_empty() { "·".into() } else { ext.clone() },
        kind_label: kind.label().into(),
        size: if md.is_some() { crate::format::size(len) } else { "—".into() },
        modified,
        preview: if with_preview && md.is_some() { file_preview(path, &ext.to_lowercase(), len) } else { Preview::None },
        stale: false,
        paper: false,
        git: None,
    }
}

fn file_preview(path: &str, ext: &str, len: u64) -> Preview {
    if let Some(mime) = image_mime(ext) {
        if len == 0 || len > MAX_IMAGE {
            return Preview::None;
        }
        return match std::fs::read(path) {
            Ok(bytes) => Preview::Image { src: format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)) },
            Err(_) => Preview::None,
        };
    }
    if crate::archive::is_zip(ext) {
        return match crate::archive::list(Path::new(path), FOLDER_CHILDREN) {
            Some(l) if !l.entries.is_empty() => Preview::Folder { children: l.entries.into_iter().map(|e| Child { name: e.name, folder: e.folder }).collect() },
            _ => Preview::None,
        };
    }
    if is_document(ext) {
        if len > 40 * 1024 * 1024 {
            return Preview::None;
        }
        // The pane shows ~60 lines: for PDFs, read the first pages only.
        let text = if ext == "pdf" { content::pdf_first_pages(Path::new(path), 3) } else { content::extract(Path::new(path), ext) };
        return match text {
            Some(text) => text_preview(&collapse_blank_lines(&text)),
            None => Preview::None,
        };
    }
    let Ok(f) = std::fs::File::open(path) else { return Preview::None };
    let mut buf = Vec::with_capacity(TEXT_BYTES);
    if f.take(TEXT_BYTES as u64).read_to_end(&mut buf).is_err() {
        return Preview::None;
    }
    match content::decode_text(&buf, true) {
        Some(text) => text_preview(&text),
        None => Preview::None,
    }
}

// ───────────────────────────── Quick Look ─────────────────────────────

/// Full-size view of one item (Space in the launcher).
#[derive(Serialize, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum QuickLook {
    /// Nothing to show; the UI shows the badge text instead.
    None {
        badge: String,
    },
    /// Whole text, up to [`QL_TEXT_BYTES`]. `mono` for code and plain text, not for prose from documents.
    Text {
        text: String,
        truncated: bool,
        mono: bool,
    },
    /// Rendered by the web view itself from the file: `image`, `pdf`, `video` or `audio`.
    Media {
        media: &'static str,
    },
    Folder {
        children: Vec<QlChild>,
        total: usize,
    },
    /// A git repository: summary and the newest commits (see [`crate::git`]).
    Git {
        #[serde(flatten)]
        view: crate::git::View,
    },
    /// Word, Excel or PowerPoint with its structure (see [`crate::office`] and [`crate::legacy`]).
    Doc {
        blocks: Vec<crate::office::Block>,
        truncated: bool,
        /// Layout: `docx` (pages), `xlsx` (sheets) or `pptx` (slides), whatever the extension.
        format: &'static str,
    },
}

#[derive(Serialize, Debug, PartialEq)]
pub struct QlChild {
    pub name: String,
    pub folder: bool,
    pub size: String,
}

const QL_TEXT_BYTES: usize = 1024 * 1024;
const QL_CHILDREN: usize = 500;

pub fn media_kind(ext_lower: &str) -> Option<&'static str> {
    Some(match ext_lower {
        e if image_mime(e).is_some() => "image",
        "pdf" => "pdf",
        "mp4" | "m4v" | "webm" | "mov" | "ogv" => "video",
        "mp3" | "wav" | "m4a" | "aac" | "ogg" | "oga" | "opus" | "flac" => "audio",
        _ => return None,
    })
}

pub fn quick_look(path: &str, kind: Kind) -> QuickLook {
    let none = |badge: &str| QuickLook::None { badge: badge.to_string() };
    if kind == Kind::App {
        return none("APP");
    }
    let Ok(md) = std::fs::metadata(path) else { return none("—") };
    if md.is_dir() {
        let mut children: Vec<QlChild> = Vec::new();
        let mut total = 0;
        if let Ok(rd) = std::fs::read_dir(path) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    continue;
                }
                total += 1;
                if children.len() < QL_CHILDREN * 4 {
                    let folder = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                    let size = if folder { String::new() } else { e.metadata().map(|m| crate::format::size(m.len())).unwrap_or_default() };
                    children.push(QlChild { name, folder, size });
                }
            }
        }
        children.sort_by(|a, b| b.folder.cmp(&a.folder).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        children.truncate(QL_CHILDREN);
        return QuickLook::Folder { children, total };
    }
    let name = Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = ext_upper(&name);
    let lower = ext.to_lowercase();
    if let Some(media) = media_kind(&lower) {
        return QuickLook::Media { media };
    }
    if crate::archive::is_zip(&lower) {
        return match crate::archive::list(Path::new(path), QL_CHILDREN) {
            Some(l) => {
                let children =
                    l.entries.into_iter().map(|e| QlChild { size: if e.folder { String::new() } else { crate::format::size(e.size) }, name: e.name, folder: e.folder }).collect();
                QuickLook::Folder { children, total: l.total }
            }
            None => none(&ext),
        };
    }
    if let Some(format) = doc_layout(&lower).filter(|_| md.len() <= 100 * 1024 * 1024) {
        let doc = if crate::office::base_format(&lower).is_some() { crate::office::render(Path::new(path), &lower) } else { crate::legacy::render(Path::new(path), &lower) };
        if let Some(doc) = doc.filter(|d| !d.blocks.is_empty()) {
            return QuickLook::Doc { blocks: doc.blocks, truncated: doc.truncated, format };
        }
    }
    if lower != "pdf" && is_document(&lower) {
        return match content::extract(Path::new(path), &lower) {
            Some(text) => ql_text(collapse_blank_lines_all(&text), false),
            None => none(&ext),
        };
    }
    let Ok(f) = std::fs::File::open(path) else { return none(&ext) };
    let mut buf = Vec::new();
    if f.take(QL_TEXT_BYTES as u64 + 1).read_to_end(&mut buf).is_err() {
        return none(&ext);
    }
    let truncated = buf.len() > QL_TEXT_BYTES;
    buf.truncate(QL_TEXT_BYTES);
    match content::decode_text(&buf, true) {
        Some(text) if !text.trim().is_empty() => QuickLook::Text { text: text.replace('\t', "    "), truncated, mono: true },
        _ => none(if ext.is_empty() { "·" } else { &ext }),
    }
}

fn ql_text(text: String, mono: bool) -> QuickLook {
    if text.trim().is_empty() {
        return QuickLook::None { badge: "·".into() };
    }
    let truncated = text.len() > QL_TEXT_BYTES;
    let mut end = text.len().min(QL_TEXT_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    QuickLook::Text { text: text[..end].to_string(), truncated, mono }
}

/// Like [`collapse_blank_lines`] without the preview-size cap.
fn collapse_blank_lines_all(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut blank = 0;
    for line in s.lines() {
        let l = line.trim_end();
        if l.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(l);
        out.push('\n');
    }
    out
}

fn collapse_blank_lines(s: &str) -> String {
    let mut out = String::with_capacity(s.len().min(TEXT_BYTES));
    let mut blank = 0;
    for line in s.lines() {
        let l = line.trim_end();
        if l.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(l);
        out.push('\n');
        if out.len() > TEXT_BYTES {
            break;
        }
    }
    out
}

fn text_preview(text: &str) -> Preview {
    let mut out = String::new();
    for line in text.lines().take(TEXT_LINES) {
        let line: String = line.chars().take(200).collect::<String>().replace('\t', "    ");
        out.push_str(&line);
        out.push('\n');
    }
    let out = out.trim_end().to_string();
    if out.trim().is_empty() {
        Preview::None
    } else {
        Preview::Text { text: out }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews() {
        let d = tempfile::tempdir().unwrap();
        let t = d.path().join("notes.md");
        std::fs::write(&t, "# Title\n\nhello\tworld\n").unwrap();
        let det = details(t.to_str().unwrap(), Kind::File, true);
        assert_eq!(det.badge, "MD");
        assert_eq!(det.size, "21 bytes");
        assert_eq!(det.preview, Preview::Text { text: "# Title\n\nhello    world".into() });

        let bin = d.path().join("blob.bin");
        std::fs::write(&bin, [0u8, 1, 2, 0, 0, 0]).unwrap();
        assert_eq!(details(bin.to_str().unwrap(), Kind::File, true).preview, Preview::None);

        let img = d.path().join("a.png");
        std::fs::write(&img, [0x89, b'P', b'N', b'G']).unwrap();
        assert!(matches!(details(img.to_str().unwrap(), Kind::File, true).preview, Preview::Image { .. }));

        std::fs::create_dir(d.path().join("sub")).unwrap();
        let fd = details(d.path().to_str().unwrap(), Kind::Folder, true);
        assert_eq!(fd.badge, "/");
        assert_eq!(fd.size, "4 items");
        match fd.preview {
            Preview::Folder { children } => assert_eq!(children[0], Child { name: "sub".into(), folder: true }),
            p => panic!("{p:?}"),
        }
    }

    #[test]
    fn quick_look_kinds() {
        let d = tempfile::tempdir().unwrap();
        let code = d.path().join("main.rs");
        std::fs::write(&code, "fn main() {\n\tprintln!(\"hi\");\n}\n").unwrap();
        assert_eq!(quick_look(code.to_str().unwrap(), Kind::File), QuickLook::Text { text: "fn main() {\n    println!(\"hi\");\n}\n".into(), truncated: false, mono: true });

        let big = d.path().join("big.log");
        std::fs::write(&big, "x".repeat(QL_TEXT_BYTES + 10)).unwrap();
        assert!(matches!(quick_look(big.to_str().unwrap(), Kind::File), QuickLook::Text { truncated: true, .. }));

        for (f, m) in [("a.png", "image"), ("b.PDF", "pdf"), ("c.mp4", "video"), ("d.mp3", "audio")] {
            let p = d.path().join(f);
            std::fs::write(&p, b"x").unwrap();
            assert_eq!(quick_look(p.to_str().unwrap(), Kind::File), QuickLook::Media { media: m });
        }

        let bin = d.path().join("blob.bin");
        std::fs::write(&bin, [0u8, 1, 2]).unwrap();
        assert_eq!(quick_look(bin.to_str().unwrap(), Kind::File), QuickLook::None { badge: "BIN".into() });

        match quick_look(d.path().to_str().unwrap(), Kind::Folder) {
            QuickLook::Folder { children, total } => {
                assert_eq!(total, 7);
                assert_eq!(children.iter().find(|c| c.name == "main.rs").unwrap().size, "31 bytes");
            }
            q => panic!("{q:?}"),
        }
    }

    #[test]
    fn office_quick_look_layouts() {
        let fixture = |n: &str| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(n).to_string_lossy().into_owned();
        assert!(matches!(quick_look(&fixture("sample.doc"), Kind::File), QuickLook::Doc { format: "docx", .. }));
        assert!(matches!(quick_look(&fixture("sample.xls"), Kind::File), QuickLook::Doc { format: "xlsx", .. }));
        assert!(matches!(details(&fixture("sample.xls"), Kind::File, true).preview, Preview::Text { text } if text.contains("2026-12-10")));
        assert!(heavy_preview("a/b.PPTM") && heavy_preview("x.doc") && !heavy_preview("x.txt"));
    }

    #[test]
    fn ext() {
        assert_eq!(ext_upper("a.tar.gz"), "GZ");
        assert_eq!(ext_upper(".bashrc"), "");
        assert_eq!(ext_upper("README"), "");
    }
}
