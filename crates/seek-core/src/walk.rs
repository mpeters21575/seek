//! Parallel filesystem walk.
//!
//! Every directory is listed on a rayon worker; sub-directories fan out as
//! parallel tasks, so SSDs are saturated with concurrent queries. On Windows
//! listing uses `FindFirstFileExW(FindExInfoBasic, FIND_FIRST_EX_LARGE_FETCH)`,
//! which returns name, attributes and modified time in the same call, with no
//! per-file `stat`.

use crate::index::{Index, Meta, F_DELETED, F_HIDDEN, F_LINK, NO_PARENT};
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

impl RawEntry {
    /// Walk into it? Not links (cycles, duplicates) and not `.git` (one result per repository).
    #[inline]
    fn enter(&self) -> bool {
        self.is_dir && !self.link && !crate::rules::is_git(&self.name)
    }
}

pub struct Node {
    pub entries: Vec<RawEntry>,
    /// `(position in entries, subtree)` for each folder walked.
    pub children: Vec<(u32, Node)>,
    /// The folder's own modified time, read from the folder itself (quick scans only).
    /// Replaces the time its parent's listing reported, which NTFS may update lazily.
    pub mtime: Option<i64>,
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
    entries.retain(|e| !ctx.rules.skip_name(&e.name, e.hidden) && !(e.is_dir && ctx.rules.skip_dir_path(&join(dir, &e.name))));
    ctx.progress.fetch_add(entries.len(), Ordering::Relaxed);
    if ctx.cancel.load(Ordering::Relaxed) {
        return Node { entries, children: Vec::new(), mtime: None };
    }
    let subdirs: Vec<(u32, String)> = entries.iter().enumerate().filter(|(_, e)| e.enter()).map(|(i, e)| (i as u32, join(dir, &e.name))).collect();
    let children = subdirs.into_par_iter().map(|(i, p)| (i, walk(&p, ctx))).collect();
    Node { entries, children, mtime: None }
}

// ───────────────────────────── quick (incremental) walk ─────────────────────────────
//
// Adding, removing or renaming an entry updates its folder's modified time (NTFS, ReFS,
// APFS, ext4, btrfs). A quick walk reads each folder's own modified time (one cheap call,
// no listing) and lists it again only if that time differs from the index; otherwise its
// entries are taken from the index as they are. Unchanged sub-folders are still checked,
// because a change deep down does not touch the times of the folders above it.
//
// What it cannot see: a file whose contents changed while Seek was not watching keeps its
// old size and date (its folder's time does not change). The live watcher catches those
// while Seek runs, and the full scan at start-up or "Full re-index" catches the rest.

/// What the previous index knew, copied so the walk holds no lock on the live index.
pub struct Prior {
    meta: Vec<Meta>,
    names: Vec<u8>,
    /// Children of entry `i` are `kids[start[i]..start[i + 1]]` (live entries only).
    start: Vec<u32>,
    kids: Vec<u32>,
    roots: Vec<(String, u32)>,
    /// Folder times at or after this (unix seconds) are not trusted: times have one-second
    /// resolution here, so a change in the same second as the last scan would look unchanged.
    trust_before: i64,
}

impl Prior {
    /// `last_scan_start`: unix time when the scan that built `idx` started.
    pub fn new(idx: &Index, last_scan_start: i64) -> Prior {
        let n = idx.meta.len();
        let live = |m: &Meta| m.flags & F_DELETED == 0 && m.parent != NO_PARENT;
        let mut start = vec![0u32; n + 1];
        for m in idx.meta.iter().filter(|m| live(m)) {
            start[m.parent as usize + 1] += 1;
        }
        for i in 0..n {
            start[i + 1] += start[i];
        }
        let mut fill = start.clone();
        let mut kids = vec![0u32; start[n] as usize];
        for (id, m) in idx.meta.iter().enumerate().filter(|(_, m)| live(m)) {
            let slot = &mut fill[m.parent as usize];
            kids[*slot as usize] = id as u32;
            *slot += 1;
        }
        let roots = idx.roots.iter().map(|&r| (idx.name(r).to_string(), r)).collect();
        Prior { meta: idx.meta.clone(), names: idx.names.clone(), start, kids, roots, trust_before: last_scan_start - 2 }
    }

    fn children(&self, id: u32) -> &[u32] {
        &self.kids[self.start[id as usize] as usize..self.start[id as usize + 1] as usize]
    }

    fn name(&self, id: u32) -> &str {
        let m = &self.meta[id as usize];
        std::str::from_utf8(&self.names[m.name_off as usize..m.name_off as usize + m.name_len as usize]).unwrap_or("")
    }

    pub fn root(&self, path: &str) -> Option<u32> {
        self.roots.iter().find(|(p, _)| p == path).map(|&(_, id)| id)
    }

    pub fn roots(&self) -> impl Iterator<Item = &str> {
        self.roots.iter().map(|(p, _)| p.as_str())
    }

    pub fn mtime(&self, id: u32) -> i64 {
        self.meta[id as usize].mtime
    }
}

/// The subtree below `id` exactly as the previous index has it, without touching
/// the disk (network shares between their weekly scans, or while offline).
pub fn from_prior(id: u32, ctx: &WalkCtx, prior: &Prior) -> Node {
    let mut entries = Vec::new();
    let mut subdirs = Vec::new();
    for &k in prior.children(id) {
        let m = &prior.meta[k as usize];
        let is_dir = m.kind() == Kind::Folder;
        if is_dir && !m.is(F_LINK) && !crate::rules::is_git(prior.name(k)) {
            subdirs.push((entries.len() as u32, k));
        }
        entries.push(RawEntry { name: prior.name(k).to_string(), is_dir, mtime: m.mtime, size: m.size, hidden: m.is(F_HIDDEN), link: m.is(F_LINK) });
    }
    ctx.progress.fetch_add(entries.len(), Ordering::Relaxed);
    let children = subdirs.into_iter().map(|(i, k)| (i, from_prior(k, ctx, prior))).collect();
    Node { entries, children, mtime: None }
}

/// Incremental walk of `dir`; `old` is its id in `prior` (None: new folder, list everything).
pub fn walk_quick(dir: &str, old: Option<u32>, ctx: &WalkCtx, prior: &Prior) -> Node {
    let now = dir_mtime(dir);
    let reuse = old.filter(|&id| now != 0 && now < prior.trust_before && prior.meta[id as usize].mtime == now);
    let mut entries = Vec::new();
    let mut olds: Vec<Option<u32>> = Vec::new();
    if let Some(id) = reuse {
        for &k in prior.children(id) {
            let m = &prior.meta[k as usize];
            let is_dir = m.kind() == Kind::Folder;
            entries.push(RawEntry { name: prior.name(k).to_string(), is_dir, mtime: m.mtime, size: m.size, hidden: m.is(F_HIDDEN), link: m.is(F_LINK) });
            olds.push(Some(k));
        }
    } else {
        list_dir(dir, &mut entries);
        let known: rustc_hash::FxHashMap<&str, u32> = old.map(|id| prior.children(id).iter().map(|&k| (prior.name(k), k)).collect()).unwrap_or_default();
        olds = entries.iter().map(|e| known.get(e.name.as_str()).copied()).collect();
    }
    let keep: Vec<bool> = entries.iter().map(|e| !ctx.rules.skip_name(&e.name, e.hidden) && !(e.is_dir && ctx.rules.skip_dir_path(&join(dir, &e.name)))).collect();
    let kept_olds: Vec<Option<u32>> = olds.into_iter().zip(&keep).filter(|(_, &k)| k).map(|(o, _)| o).collect();
    let mut keep_it = keep.into_iter();
    entries.retain(|_| keep_it.next().unwrap_or(false));
    ctx.progress.fetch_add(entries.len(), Ordering::Relaxed);
    if ctx.cancel.load(Ordering::Relaxed) {
        return Node { entries, children: Vec::new(), mtime: Some(now) };
    }
    let subdirs: Vec<(u32, String, Option<u32>)> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.enter())
        .map(|(i, e)| (i as u32, join(dir, &e.name), kept_olds[i].filter(|&k| prior.meta[k as usize].kind() == Kind::Folder)))
        .collect();
    let children = subdirs.into_par_iter().map(|(i, p, o)| (i, walk_quick(&p, o, ctx, prior))).collect();
    Node { entries, children, mtime: (now != 0).then_some(now) }
}

/// A folder's own modified time (unix seconds), 0 if it can't be read.
#[cfg(not(windows))]
pub fn dir_mtime(dir: &str) -> i64 {
    std::fs::symlink_metadata(dir).map(|m| crate::types::system_time_to_unix(m.modified())).unwrap_or(0)
}

#[cfg(windows)]
pub fn dir_mtime(dir: &str) -> i64 {
    win::dir_mtime(dir)
}

/// Whether adding or removing an entry reliably updates folder times on this volume.
/// FAT and exFAT drives (USB sticks, SD cards) don't, so they always get a full walk.
#[cfg(not(windows))]
pub fn dir_mtime_reliable(_root: &str) -> bool {
    true
}

#[cfg(windows)]
pub fn dir_mtime_reliable(root: &str) -> bool {
    win::fs_name(root).is_some_and(|fs| fs.eq_ignore_ascii_case("NTFS") || fs.eq_ignore_ascii_case("ReFS"))
}

/// Append a walked subtree below `parent`, depth-first so parents precede children.
pub fn flatten(node: Node, parent: u32, idx: &mut Index) {
    let base = idx.len() as u32;
    for e in &node.entries {
        let kind = if e.is_dir { Kind::Folder } else { Kind::File };
        let id = idx.push_sized(&e.name, parent, kind, e.mtime, e.size, e.hidden, false);
        if e.link {
            idx.meta[id as usize].flags |= F_LINK;
        }
    }
    for (i, child) in node.children {
        if let Some(t) = child.mtime {
            idx.meta[(base + i) as usize].mtime = t;
        }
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
        FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_ATTRIBUTE_SYSTEM, FIND_FIRST_EX_LARGE_FETCH, WIN32_FIND_DATAW,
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
            if unc.starts_with(r"?\") {
                dir.to_string()
            } else {
                format!(r"\\?\UNC\{unc}")
            }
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

    fn wide(p: &str) -> Vec<u16> {
        let s = if let Some(unc) = p.strip_prefix(r"\\") {
            if unc.starts_with(r"?\") {
                p.to_string()
            } else {
                format!(r"\\?\UNC\{unc}")
            }
        } else {
            format!(r"\\?\{p}")
        };
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// The folder's own last-write time, without opening it (no handle, no listing).
    pub fn dir_mtime(dir: &str) -> i64 {
        use windows_sys::Win32::Storage::FileSystem::{GetFileAttributesExW, GetFileExInfoStandard, WIN32_FILE_ATTRIBUTE_DATA};
        let path = wide(dir);
        // SAFETY: `path` is NUL-terminated and `data` is a valid out-buffer of the right type.
        unsafe {
            let mut data: WIN32_FILE_ATTRIBUTE_DATA = std::mem::zeroed();
            if GetFileAttributesExW(path.as_ptr(), GetFileExInfoStandard, &mut data as *mut _ as *mut core::ffi::c_void) == 0 {
                return 0;
            }
            filetime_to_unix(data.ftLastWriteTime)
        }
    }

    /// File system name of the volume holding `path` ("NTFS", "FAT32", "exFAT", "ReFS"…).
    pub fn fs_name(path: &str) -> Option<String> {
        use windows_sys::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};
        let p: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let mut vol = [0u16; 1024];
        let mut fs = [0u16; 64];
        // SAFETY: buffers are valid and their lengths are passed.
        unsafe {
            if GetVolumePathNameW(p.as_ptr(), vol.as_mut_ptr(), vol.len() as u32) == 0 {
                return None;
            }
            if GetVolumeInformationW(vol.as_ptr(), std::ptr::null_mut(), 0, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), fs.as_mut_ptr(), fs.len() as u32) == 0
            {
                return None;
            }
        }
        let len = fs.iter().position(|&c| c == 0).unwrap_or(fs.len());
        Some(String::from_utf16_lossy(&fs[..len]))
    }

    pub fn cloud_only(path: &str) -> bool {
        use windows_sys::Win32::Storage::FileSystem::{GetFileAttributesW, INVALID_FILE_ATTRIBUTES};
        const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
        const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x4_0000;
        const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
        let p = wide(path);
        // SAFETY: NUL-terminated wide string.
        let a = unsafe { GetFileAttributesW(p.as_ptr()) };
        a != INVALID_FILE_ATTRIBUTES && a & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS) != 0
    }

    /// Hidden/system attribute for a single path (used for live updates).
    pub fn is_hidden(path: &str) -> bool {
        use std::os::windows::fs::MetadataExt;
        std::fs::symlink_metadata(path).map(|m| m.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0).unwrap_or(false)
    }
}

/// An online-only file (OneDrive, SharePoint and other cloud sync folders): its
/// contents are not on this computer, and reading them would download the file.
/// Checks the attributes only, which never downloads anything.
#[cfg(windows)]
pub fn cloud_only(path: &std::path::Path) -> bool {
    win::cloud_only(&path.to_string_lossy())
}

#[cfg(not(windows))]
pub fn cloud_only(_path: &std::path::Path) -> bool {
    false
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

    fn set_mtime(p: &std::path::Path, secs: u64) {
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
        let mut o = std::fs::OpenOptions::new();
        #[cfg(windows)]
        {
            // A folder can only be opened with FILE_FLAG_BACKUP_SEMANTICS, and
            // setting its time needs FILE_WRITE_ATTRIBUTES.
            use std::os::windows::fs::OpenOptionsExt;
            o.access_mode(0x100).custom_flags(0x0200_0000);
        }
        #[cfg(not(windows))]
        o.read(true);
        o.open(p).unwrap_or_else(|e| panic!("open {}: {e}", p.display())).set_modified(t).unwrap();
    }

    fn build(root: &str, node: Node) -> Index {
        let mut idx = Index::new();
        let r = idx.push(root, NO_PARENT, Kind::Folder, 0, false, true);
        flatten(node, r, &mut idx);
        idx.finish();
        idx
    }

    fn names(idx: &Index) -> Vec<String> {
        let mut v: Vec<String> = (0..idx.len() as u32).filter(|&i| !idx.meta(i).is(crate::index::F_ROOT)).map(|i| idx.path(i)).collect();
        v.sort();
        v
    }

    #[test]
    fn quick_walk_relists_only_changed_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::create_dir_all(root.join("a/c/deep")).unwrap();
        std::fs::write(root.join("a/b/Invoice.pdf"), b"x").unwrap();
        std::fs::write(root.join("a/c/keep.txt"), b"x").unwrap();
        std::fs::write(root.join("a/c/deep/old.txt"), b"x").unwrap();
        set_mtime(root, 1_000_000);
        for d in ["a", "a/b", "a/c", "a/c/deep"] {
            set_mtime(&root.join(d), 1_000_000);
        }
        let rules = Rules::new(&[], false);
        let (p, c) = (AtomicUsize::new(0), AtomicBool::new(false));
        let ctx = WalkCtx { rules: &rules, progress: &p, cancel: &c };
        let root_s = root.to_string_lossy().into_owned();
        let idx = build(&root_s, walk(&root_s, &ctx));
        let prior = Prior::new(&idx, 2_000_000);

        // Nothing changed: same index, and no folder is listed again.
        let same = build(&root_s, walk_quick(&root_s, prior.root(&root_s), &ctx, &prior));
        assert_eq!(names(&same), names(&idx));

        // a/b gets a new file (its time changes); deep inside a/c a file is added (only
        // a/c/deep changes). a/c itself keeps its time, so it is taken from the index:
        // remove keep.txt behind its back to prove that it was not listed again.
        std::fs::write(root.join("a/b/new.md"), b"x").unwrap();
        set_mtime(&root.join("a/b"), 1_500_000);
        std::fs::write(root.join("a/c/deep/fresh.txt"), b"x").unwrap();
        set_mtime(&root.join("a/c/deep"), 1_500_000);
        std::fs::remove_file(root.join("a/c/keep.txt")).unwrap();
        set_mtime(&root.join("a/c"), 1_000_000);

        let quick = build(&root_s, walk_quick(&root_s, prior.root(&root_s), &ctx, &prior));
        let n = names(&quick);
        let has = |s: &str| n.iter().any(|p| p.ends_with(&s.replace('/', std::path::MAIN_SEPARATOR_STR)));
        assert!(has("a/b/new.md"), "{n:?}");
        assert!(has("a/c/deep/fresh.txt"), "{n:?}");
        assert!(has("a/c/keep.txt"), "a/c should have been reused: {n:?}");
        assert_eq!(n.len(), names(&idx).len() + 2);
        // The quick walk records each folder's own time.
        let b = (0..quick.len() as u32).find(|&i| quick.path(i).ends_with(&format!("a{}b", std::path::MAIN_SEPARATOR))).unwrap();
        assert_eq!(quick.meta(b).mtime, 1_500_000);

        // Once a/c's time changes, it is listed again and keep.txt is gone.
        set_mtime(&root.join("a/c"), 1_600_000);
        let again = build(&root_s, walk_quick(&root_s, prior.root(&root_s), &ctx, &prior));
        assert!(!names(&again).iter().any(|p| p.ends_with("keep.txt")));

        // Folder times from the last second(s) before the previous scan are not trusted.
        let recent = Prior::new(&idx, 1_000_001);
        std::fs::write(root.join("a/c/sneaky.txt"), b"x").unwrap();
        set_mtime(&root.join("a/c"), 1_000_000);
        let fresh = build(&root_s, walk_quick(&root_s, recent.root(&root_s), &ctx, &recent));
        assert!(names(&fresh).iter().any(|p| p.ends_with("sneaky.txt")));
    }
}
