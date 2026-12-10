//! Parallel filesystem walk.
//!
//! Every directory is listed on a rayon worker; sub-directories fan out as
//! parallel tasks, so SSDs are saturated with concurrent queries. On Windows
//! listing uses `FindFirstFileExW(FindExInfoBasic, FIND_FIRST_EX_LARGE_FETCH)`,
//! which returns name, attributes and modified time in the same call, with no
//! per-file `stat`.

use crate::index::Index;
use crate::rules::Rules;
use crate::types::Kind;
use rayon::prelude::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub struct RawEntry {
    pub name: String,
    pub is_dir: bool,
    pub mtime: i64,
    /// Bytes, files only.
    pub size: u64,
    pub hidden: bool,
    /// Symlink or junction: listed, never followed (avoids cycles and duplicates).
    pub link: bool,
}

pub struct Node {
    pub entries: Vec<RawEntry>,
    /// `(position in entries, subtree)` for each folder walked.
    pub children: Vec<(u32, Node)>,
}

pub struct WalkCtx<'a> {
    pub rules: &'a Rules,
    pub progress: &'a AtomicUsize,
    pub cancel: &'a AtomicBool,
}

pub fn join(dir: &str, name: &str) -> String {
    let mut s = String::with_capacity(dir.len() + 1 + name.len());
    s.push_str(dir);
    if !dir.ends_with(['/', '\\']) {
        s.push(std::path::MAIN_SEPARATOR);
    }
    s.push_str(name);
    s
}

pub fn walk(dir: &str, ctx: &WalkCtx) -> Node {
    let mut entries = Vec::new();
    list_dir(dir, &mut entries);
    entries.retain(|e| {
        !ctx.rules.skip_name(&e.name, e.hidden) && !(e.is_dir && ctx.rules.skip_dir_path(&join(dir, &e.name)))
    });
    ctx.progress.fetch_add(entries.len(), Ordering::Relaxed);
    if ctx.cancel.load(Ordering::Relaxed) {
        return Node { entries, children: Vec::new() };
    }
    let subdirs: Vec<(u32, String)> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.is_dir && !e.link)
        .map(|(i, e)| (i as u32, join(dir, &e.name)))
        .collect();
    let children = subdirs.into_par_iter().map(|(i, p)| (i, walk(&p, ctx))).collect();
    Node { entries, children }
}

/// Append a walked subtree below `parent`, depth-first so parents precede children.
pub fn flatten(node: Node, parent: u32, idx: &mut Index) {
    let base = idx.len() as u32;
    for e in &node.entries {
        let kind = if e.is_dir { Kind::Folder } else { Kind::File };
        idx.push_sized(&e.name, parent, kind, e.mtime, e.size, e.hidden, false);
    }
    for (i, child) in node.children {
        flatten(child, base + i, idx);
    }
}

pub fn count(node: &Node) -> (usize, usize) {
    let mut n = node.entries.len();
    let mut bytes: usize = node.entries.iter().map(|e| e.name.len()).sum();
    for (_, c) in &node.children {
        let (a, b) = count(c);
        n += a;
        bytes += b;
    }
    (n, bytes)
}

#[cfg(not(windows))]
pub fn list_dir(dir: &str, out: &mut Vec<RawEntry>) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else { return false };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        let (mtime, size) = e.metadata().map(|m| (crate::types::system_time_to_unix(m.modified()), if m.is_dir() { 0 } else { m.len() })).unwrap_or((0, 0));
        out.push(RawEntry { hidden: name.starts_with('.'), is_dir: ft.is_dir(), link: ft.is_symlink(), mtime, size, name });
    }
    true
}

#[cfg(windows)]
pub fn list_dir(dir: &str, out: &mut Vec<RawEntry>) -> bool {
    win::list_dir(dir, out)
}

#[cfg(windows)]
pub mod win {
    use super::RawEntry;
    use windows_sys::Win32::Foundation::{FILETIME, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, FILE_ATTRIBUTE_DIRECTORY,
        FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM, FIND_FIRST_EX_LARGE_FETCH, WIN32_FIND_DATAW,
    };

    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

    pub fn filetime_to_unix(ft: FILETIME) -> i64 {
        let t = ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64;
        if t == 0 {
            return 0;
        }
        (t / 10_000_000) as i64 - 11_644_473_600
    }

    /// `\\?\` long-path form so paths over 260 characters still work.
    fn search_pattern(dir: &str) -> Vec<u16> {
        let mut s = if let Some(unc) = dir.strip_prefix(r"\\") {
            if unc.starts_with(r"?\") { dir.to_string() } else { format!(r"\\?\UNC\{unc}") }
        } else {
            format!(r"\\?\{dir}")
        };
        if !s.ends_with('\\') {
            s.push('\\');
        }
        s.push('*');
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn list_dir(dir: &str, out: &mut Vec<RawEntry>) -> bool {
        let pattern = search_pattern(dir);
        // SAFETY: plain Win32 calls; `data` is a valid out-buffer and the handle is closed below.
        unsafe {
            let mut data: WIN32_FIND_DATAW = std::mem::zeroed();
            let h = FindFirstFileExW(
                pattern.as_ptr(),
                FindExInfoBasic,
                &mut data as *mut _ as *mut core::ffi::c_void,
                FindExSearchNameMatch,
                std::ptr::null(),
                FIND_FIRST_EX_LARGE_FETCH,
            );
            if h == INVALID_HANDLE_VALUE {
                return false;
            }
            loop {
                let len = data.cFileName.iter().position(|&c| c == 0).unwrap_or(data.cFileName.len());
                let name = &data.cFileName[..len];
                let dot = name == [b'.' as u16] || name == [b'.' as u16, b'.' as u16];
                if !dot {
                    let attrs = data.dwFileAttributes;
                    let reparse = attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0;
                    let link = reparse && matches!(data.dwReserved0, IO_REPARSE_TAG_MOUNT_POINT | IO_REPARSE_TAG_SYMLINK);
                    let name = String::from_utf16_lossy(name);
                    let is_dir = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
                    out.push(RawEntry {
                        hidden: attrs & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0 || name.starts_with('.'),
                        is_dir,
                        link,
                        mtime: filetime_to_unix(data.ftLastWriteTime),
                        size: if is_dir { 0 } else { ((data.nFileSizeHigh as u64) << 32) | data.nFileSizeLow as u64 },
                        name,
                    });
                }
                if FindNextFileW(h, &mut data) == 0 {
                    break;
                }
            }
            FindClose(h);
        }
        true
    }

    /// Hidden/system attribute for a single path (used for live updates).
    pub fn is_hidden(path: &str) -> bool {
        use std::os::windows::fs::MetadataExt;
        std::fs::symlink_metadata(path).map(|m| m.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0).unwrap_or(false)
    }
}

/// Hidden check for one path, platform-aware.
pub fn path_is_hidden(path: &str, name: &str) -> bool {
    #[cfg(windows)]
    {
        name.starts_with('.') || win::is_hidden(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        name.starts_with('.')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_and_flattens() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
        std::fs::write(root.join("a/b/Invoice.pdf"), b"x").unwrap();
        std::fs::write(root.join("a/.secret"), b"x").unwrap();
        std::fs::write(root.join("top.txt"), b"x").unwrap();

        let rules = Rules::new(&["node_modules".into()], false);
        let (p, c) = (AtomicUsize::new(0), AtomicBool::new(false));
        let ctx = WalkCtx { rules: &rules, progress: &p, cancel: &c };
        let root_s = root.to_string_lossy().into_owned();
        let node = walk(&root_s, &ctx);
        let mut idx = Index::new();
        let r = idx.push(&root_s, crate::index::NO_PARENT, Kind::Folder, 0, false, true);
        flatten(node, r, &mut idx);
        idx.finish();
        let mut names: Vec<&str> = (1..idx.len() as u32).map(|i| idx.name(i)).collect();
        names.sort();
        assert_eq!(names, vec!["Invoice.pdf", "a", "b", "top.txt"]);
        let id = (0..idx.len() as u32).find(|&i| idx.name(i) == "Invoice.pdf").unwrap();
        assert!(idx.path(id).ends_with(&format!("a{0}b{0}Invoice.pdf", std::path::MAIN_SEPARATOR)));
        assert!(idx.meta(id).mtime > 0);
        assert_eq!(idx.meta(id).size, 1);
    }
}
