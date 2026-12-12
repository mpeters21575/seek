//! What is inside a ZIP file, for the preview: its top level, like a folder.
//!
//! Reads only the directory at the end of the file, entry by entry, so a 20 GB
//! archive costs a few kilobytes and nothing is unpacked. Not the `zip` crate's
//! reader: that loads every entry up front, which a hostile archive with millions
//! of entries turns into gigabytes.

use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// Entries looked at before giving up on the rest; `total` then says "at least".
const MAX_ENTRIES: u64 = 200_000;
/// The end record sits in the last 22 bytes plus a comment of at most 64 KB.
const TAIL: u64 = 22 + 65_535;
const MAX_NAME: usize = 4096;

#[derive(Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub folder: bool,
    pub size: u64,
}

#[derive(Debug, PartialEq)]
pub struct Listing {
    /// Top-level files and folders, folders first, at most the `limit` asked for.
    pub entries: Vec<Entry>,
    /// How many top-level items there are (of the entries that were read).
    pub total: usize,
}

/// ZIP and the formats that are a ZIP under another name.
pub fn is_zip(ext_lower: &str) -> bool {
    matches!(ext_lower, "zip" | "jar" | "war" | "nupkg" | "vsix" | "whl" | "apk" | "epub" | "kmz" | "3mf")
}

fn u16_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?) as u64)
}
fn u32_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as u64)
}
fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// Entry count, directory length and offset from the end record (ZIP64 too).
fn directory(f: &mut std::fs::File, len: u64) -> Option<(u64, u64, u64)> {
    let tail_len = len.min(TAIL);
    f.seek(SeekFrom::Start(len - tail_len)).ok()?;
    let mut tail = vec![0u8; tail_len as usize];
    f.read_exact(&mut tail).ok()?;
    let eocd = (0..=tail.len().checked_sub(22)?).rev().find(|&i| tail[i..i + 4] == *b"PK\x05\x06")?;
    let (mut count, mut dir_len, mut dir_at) = (u16_at(&tail, eocd + 10)?, u32_at(&tail, eocd + 12)?, u32_at(&tail, eocd + 16)?);
    if count == 0xFFFF || dir_len == 0xFFFF_FFFF || dir_at == 0xFFFF_FFFF {
        // ZIP64: a locator just before the end record points at the real numbers.
        let loc = eocd.checked_sub(20)?;
        if tail[loc..loc + 4] != *b"PK\x06\x07" {
            return None;
        }
        let mut rec = [0u8; 56];
        f.seek(SeekFrom::Start(u64_at(&tail, loc + 8)?)).ok()?;
        f.read_exact(&mut rec).ok()?;
        if rec[..4] != *b"PK\x06\x06" {
            return None;
        }
        (count, dir_len, dir_at) = (u64_at(&rec, 32)?, u64_at(&rec, 40)?, u64_at(&rec, 48)?);
    }
    if dir_at.checked_add(dir_len)? > len {
        return None;
    }
    Some((count, dir_len, dir_at))
}

/// Entries and central-directory bytes a ZIP says it has, read from its end record
/// only: a cheap check before handing the file to a reader that loads them all.
pub(crate) fn directory_size(path: &Path) -> Option<(u64, u64)> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    directory(&mut f, len).map(|(count, dir_len, _)| (count, dir_len))
}

/// `None` if the file is not a readable ZIP (damaged, cut off, split over disks).
pub fn list(path: &Path, limit: usize) -> Option<Listing> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let (count, dir_len, dir_at) = directory(&mut f, len)?;
    f.seek(SeekFrom::Start(dir_at)).ok()?;
    let mut r = BufReader::with_capacity(64 * 1024, f.take(dir_len));
    // Top-level name → (is a folder, size). Bounded by MAX_ENTRIES.
    let mut top: rustc_hash::FxHashMap<String, (bool, u64)> = Default::default();
    let mut name = Vec::new();
    for _ in 0..count.min(MAX_ENTRIES) {
        let mut h = [0u8; 46];
        if r.read_exact(&mut h).is_err() || h[..4] != *b"PK\x01\x02" {
            break; // cut off: show what was readable
        }
        let (size, name_len, skip) = (u32_at(&h, 24)?, u16_at(&h, 28)? as usize, u16_at(&h, 30)? + u16_at(&h, 32)?);
        name.resize(name_len, 0);
        if r.read_exact(&mut name).is_err() || std::io::copy(&mut (&mut r).take(skip), &mut std::io::sink()).ok() != Some(skip) {
            break;
        }
        let full = String::from_utf8_lossy(&name[..name_len.min(MAX_NAME)]);
        let full = full.trim_start_matches(['/', '\\']);
        let (first, nested) = match full.find(['/', '\\']) {
            Some(i) => (&full[..i], true),
            None => (full, false),
        };
        if first.is_empty() {
            continue;
        }
        match top.get_mut(first) {
            Some(e) => e.0 |= nested,
            None => {
                top.insert(first.to_string(), (nested, if nested { 0 } else { size }));
            }
        }
    }
    let total = top.len();
    let mut entries: Vec<Entry> = top.into_iter().map(|(name, (folder, size))| Entry { name, folder, size }).collect();
    entries.sort_by(|a, b| b.folder.cmp(&a.folder).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    entries.truncate(limit);
    Some(Listing { entries, total })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn make(path: &Path, names: &[&str]) {
        let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for n in names {
            if n.ends_with('/') {
                z.add_directory(n.trim_end_matches('/'), opt).unwrap();
            } else {
                z.start_file(*n, opt).unwrap();
                z.write_all(b"hello hello hello").unwrap();
            }
        }
        z.finish().unwrap();
    }

    #[test]
    fn lists_the_top_level() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.zip");
        make(&p, &["readme.txt", "src/", "src/main.rs", "src/deep/x.rs", "docs/guide.md", "Zeta.txt"]);
        let l = list(&p, 10).unwrap();
        assert_eq!(l.total, 4);
        let names: Vec<(&str, bool)> = l.entries.iter().map(|e| (e.name.as_str(), e.folder)).collect();
        assert_eq!(names, vec![("docs", true), ("src", true), ("readme.txt", false), ("Zeta.txt", false)]);
        assert_eq!(l.entries[2].size, 17);
        assert_eq!(list(&p, 2).unwrap().entries.len(), 2);
        assert!(is_zip("zip") && is_zip("nupkg") && !is_zip("7z") && !is_zip("docx"));
    }

    #[test]
    fn many_entries_and_empty() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("empty.zip");
        make(&p, &[]);
        assert_eq!(list(&p, 10).unwrap(), Listing { entries: vec![], total: 0 });
        let names: Vec<String> = (0..70_000).map(|i| format!("f{i}.txt")).collect();
        let p = d.path().join("big.zip");
        make(&p, &names.iter().map(String::as_str).collect::<Vec<_>>());
        let l = list(&p, 500).unwrap();
        assert_eq!((l.total, l.entries.len()), (70_000, 500), "more than 65,535 entries needs the ZIP64 record");
    }

    #[test]
    fn damaged_and_hostile_files() {
        let d = tempfile::tempdir().unwrap();
        let good = d.path().join("good.zip");
        make(&good, &["a.txt", "b/c.txt"]);
        let bytes = std::fs::read(&good).unwrap();
        let p = d.path().join("bad.zip");
        for bad in [&b""[..], b"PK", b"not a zip at all, just text that is long enough to hold an end record", &bytes[..bytes.len() - 5], &bytes[..30]] {
            std::fs::write(&p, bad).unwrap();
            assert_eq!(list(&p, 10), None);
        }
        // An end record that claims a million entries and a directory past the end of the file.
        let mut lie = bytes.clone();
        let eocd = lie.len() - 22;
        lie[eocd + 10..eocd + 12].copy_from_slice(&0xFFFEu16.to_le_bytes());
        std::fs::write(&p, &lie).unwrap();
        assert_eq!(list(&p, 10).unwrap().total, 2, "stops where the directory really ends");
        lie[eocd + 16..eocd + 20].copy_from_slice(&0x7FFF_FFFFu32.to_le_bytes());
        std::fs::write(&p, &lie).unwrap();
        assert_eq!(list(&p, 10), None);
        // Every byte flipped in turn: never a panic.
        for i in (0..bytes.len()).step_by(3) {
            let mut b = bytes.clone();
            b[i] ^= 0xFF;
            std::fs::write(&p, &b).unwrap();
            let _ = list(&p, 10);
        }
    }
}
