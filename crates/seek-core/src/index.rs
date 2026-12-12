//! Compact, cache-friendly file index.
//!
//! Struct-of-arrays layout: the hot prefilter loop touches only `masks`
//! (8 bytes per entry, sequential), so a million files is an 8 MB linear scan
//! before any string is looked at. Paths are never stored: each entry keeps
//! its parent id, and full paths are rebuilt only for the ~100 results shown.

use crate::types::Kind;
use bytemuck::{Pod, Zeroable};
use rustc_hash::FxHasher;
use std::hash::{Hash, Hasher};

pub const NO_PARENT: u32 = u32::MAX;

pub const F_DELETED: u8 = 1;
pub const F_HIDDEN: u8 = 2;
pub const F_ASCII: u8 = 4;
pub const F_ROOT: u8 = 8;
/// Symlink or junction: listed, never descended into.
pub const F_LINK: u8 = 16;

/// 32 bytes, no padding, so the whole array can be written and read as raw bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Meta {
    pub mtime: i64,
    /// File size in bytes (0 for folders).
    pub size: u64,
    pub name_off: u32,
    pub parent: u32,
    pub name_len: u16,
    pub kind: u8,
    pub flags: u8,
    pub depth: u16,
    pub _pad: u16,
}

impl Meta {
    #[inline]
    pub fn kind(&self) -> Kind {
        Kind::from_u8(self.kind)
    }
    #[inline]
    pub fn is(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }
}

#[derive(Default)]
pub struct Index {
    pub(crate) meta: Vec<Meta>,
    pub(crate) masks: Vec<u64>,
    pub(crate) names: Vec<u8>,
    pub(crate) roots: Vec<u32>,
    pub(crate) deleted: usize,
    /// Bumped on every mutation; invalidates incremental-search caches.
    pub(crate) version: u64,
    /// (parent, name) → id, for resolving paths. Holds ids only (4 bytes a slot, where
    /// a map from hash to id took 16): the key is read back from the entry itself.
    lookup: hashbrown::HashTable<u32>,
    lookup_ready: bool,
}

/// Bitmask of which characters occur in a name (a–z, 0–9, `.`, `_`, `-`, other).
/// Names with non-ASCII characters get all bits so Unicode folding is never wrongly rejected.
pub fn char_mask(s: &str) -> u64 {
    let mut m = 0u64;
    for &b in s.as_bytes() {
        if b >= 0x80 {
            return u64::MAX;
        }
        m |= mask_bit(b);
    }
    m
}

/// Mask a query term must be a subset of. Non-ASCII query characters add nothing.
pub fn query_mask(s: &str) -> u64 {
    s.bytes().filter(|b| *b < 0x80).fold(0, |m, b| m | mask_bit(b))
}

#[inline]
fn mask_bit(b: u8) -> u64 {
    match b.to_ascii_lowercase() {
        c @ b'a'..=b'z' => 1 << (c - b'a'),
        c @ b'0'..=b'9' => 1 << (26 + (c - b'0')),
        b'.' => 1 << 36,
        b'_' => 1 << 37,
        b'-' => 1 << 38,
        b' ' => 0,
        _ => 1 << 39,
    }
}

/// Linux file systems are case-sensitive; Windows (NTFS) and macOS (APFS) are not.
const FOLD_CASE: bool = !cfg!(target_os = "linux");

fn name_key(parent: u32, name: &str) -> u64 {
    name_key_with(parent, name, FOLD_CASE)
}

fn name_key_with(parent: u32, name: &str, fold: bool) -> u64 {
    let mut h = FxHasher::default();
    parent.hash(&mut h);
    if !fold {
        h.write(name.as_bytes());
    } else if name.is_ascii() {
        for b in name.bytes() {
            h.write_u8(b.to_ascii_lowercase());
        }
    } else {
        for c in name.chars().flat_map(char::to_lowercase) {
            h.write_u32(c as u32);
        }
    }
    h.finish()
}

fn names_equal(a: &str, b: &str) -> bool {
    names_equal_with(a, b, FOLD_CASE)
}

fn names_equal_with(a: &str, b: &str, fold: bool) -> bool {
    if !fold {
        return a == b;
    }
    a.eq_ignore_ascii_case(b) || (!a.is_ascii() && a.to_lowercase() == b.to_lowercase())
}

fn truncate(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

impl Index {
    pub fn new() -> Index {
        Index::default()
    }

    pub fn with_capacity(entries: usize, name_bytes: usize) -> Index {
        Index { meta: Vec::with_capacity(entries), masks: Vec::with_capacity(entries), names: Vec::with_capacity(name_bytes), ..Index::default() }
    }

    pub(crate) fn from_parts(meta: Vec<Meta>, masks: Vec<u64>, names: Vec<u8>) -> Index {
        let mut idx = Index { meta, masks, names, ..Index::default() };
        idx.finish();
        idx
    }

    /// Recompute derived state after a bulk build or load.
    pub fn finish(&mut self) {
        self.roots = (0..self.meta.len() as u32).filter(|&i| self.meta[i as usize].is(F_ROOT) && !self.meta[i as usize].is(F_DELETED)).collect();
        self.deleted = self.meta.iter().filter(|m| m.is(F_DELETED)).count();
        self.version += 1;
    }

    /// Total entries including deleted ones.
    #[inline]
    pub fn len(&self) -> usize {
        self.meta.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.meta.is_empty()
    }

    /// Entries that would show up in search.
    pub fn live(&self) -> usize {
        self.meta.len() - self.deleted - self.roots.len()
    }

    pub fn deleted(&self) -> usize {
        self.deleted
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    /// Full paths of the indexed roots.
    pub fn root_names(&self) -> impl Iterator<Item = &str> {
        self.roots.iter().filter(|&&r| !self.meta(r).is(F_DELETED)).map(|&r| self.name(r))
    }

    pub fn memory_bytes(&self) -> usize {
        self.meta.capacity() * std::mem::size_of::<Meta>() + self.masks.capacity() * 8 + self.names.capacity() + self.lookup.capacity() * 5
    }

    #[inline]
    pub fn meta(&self, id: u32) -> &Meta {
        &self.meta[id as usize]
    }

    #[inline]
    pub fn name(&self, id: u32) -> &str {
        let m = &self.meta[id as usize];
        let bytes = &self.names[m.name_off as usize..m.name_off as usize + m.name_len as usize];
        // SAFETY: `names` only ever receives bytes from `&str` values (push) or is
        // validated as UTF-8 with in-bounds, char-aligned offsets on load.
        unsafe { std::str::from_utf8_unchecked(bytes) }
    }

    pub fn push(&mut self, name: &str, parent: u32, kind: Kind, mtime: i64, hidden: bool, root: bool) -> u32 {
        self.push_sized(name, parent, kind, mtime, 0, hidden, root)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_sized(&mut self, name: &str, parent: u32, kind: Kind, mtime: i64, size: u64, hidden: bool, root: bool) -> u32 {
        let id = self.meta.len() as u32;
        let name = truncate(name, u16::MAX as usize);
        let depth = if parent == NO_PARENT { 0 } else { self.meta[parent as usize].depth.saturating_add(1) };
        let mut flags = 0;
        if hidden {
            flags |= F_HIDDEN;
        }
        if name.is_ascii() {
            flags |= F_ASCII;
        }
        if root {
            flags |= F_ROOT;
            self.roots.push(id);
        }
        self.meta.push(Meta { mtime, size, name_off: self.names.len() as u32, parent, name_len: name.len() as u16, kind: kind as u8, flags, depth, _pad: 0 });
        self.masks.push(char_mask(name));
        self.names.extend_from_slice(name.as_bytes());
        if self.lookup_ready && parent != NO_PARENT {
            self.lookup_insert(id);
        }
        id
    }

    pub fn bump_version(&mut self) {
        self.version += 1;
    }

    /// Full path, rebuilt from the parent chain.
    pub fn path(&self, id: u32) -> String {
        let mut chain = [0u32; 64];
        let mut n = 0;
        let mut cur = id;
        let mut long: Vec<u32> = Vec::new();
        while cur != NO_PARENT {
            if n < chain.len() {
                chain[n] = cur;
            } else {
                if long.is_empty() {
                    long.extend_from_slice(&chain);
                }
                long.push(cur);
            }
            n += 1;
            cur = self.meta[cur as usize].parent;
        }
        let ids: &[u32] = if long.is_empty() { &chain[..n] } else { &long };
        let mut s = String::with_capacity(96);
        for (i, &c) in ids.iter().rev().enumerate() {
            if i > 0 && !s.ends_with(['/', '\\']) {
                s.push(std::path::MAIN_SEPARATOR);
            }
            s.push_str(self.name(c));
        }
        s
    }

    /// Path of the containing folder ("" for roots).
    pub fn dir(&self, id: u32) -> String {
        match self.meta[id as usize].parent {
            NO_PARENT => String::new(),
            p => self.path(p),
        }
    }

    pub fn build_lookup(&mut self) {
        self.lookup = hashbrown::HashTable::with_capacity(self.meta.len() - self.deleted.min(self.meta.len()));
        for id in 0..self.meta.len() as u32 {
            let m = &self.meta[id as usize];
            if m.parent != NO_PARENT && !m.is(F_DELETED) {
                self.lookup_insert(id);
            }
        }
        self.lookup_ready = true;
    }

    /// Add `id` under its (parent, name), replacing an older entry with the same
    /// parent and name (a file that was deleted and created again).
    fn lookup_insert(&mut self, id: u32) {
        let Index { lookup, meta, names, .. } = self;
        let name_of = |i: u32| {
            let m = &meta[i as usize];
            // SAFETY: as in `name`: `names` holds only whole `&str` values at these offsets.
            unsafe { std::str::from_utf8_unchecked(&names[m.name_off as usize..m.name_off as usize + m.name_len as usize]) }
        };
        let key_of = |i: &u32| name_key(meta[*i as usize].parent, name_of(*i));
        let (parent, name) = (meta[id as usize].parent, name_of(id));
        match lookup.entry(name_key(parent, name), |&o| meta[o as usize].parent == parent && names_equal(name_of(o), name), key_of) {
            hashbrown::hash_table::Entry::Occupied(mut e) => *e.get_mut() = id,
            hashbrown::hash_table::Entry::Vacant(v) => {
                v.insert(id);
            }
        }
    }

    pub fn find_child(&self, parent: u32, name: &str) -> Option<u32> {
        let id = *self.lookup.find(name_key(parent, name), |&o| self.meta[o as usize].parent == parent && names_equal(self.name(o), name))?;
        (!self.meta[id as usize].is(F_DELETED)).then_some(id)
    }

    /// Resolve an absolute path to an entry id (needs [`build_lookup`](Self::build_lookup)).
    pub fn find_path(&self, path: &str) -> Option<u32> {
        let root = self
            .roots
            .iter()
            .copied()
            .filter(|&r| !self.meta[r as usize].is(F_DELETED) && crate::settings::starts_with_path(path, self.name(r)))
            .max_by_key(|&r| self.meta[r as usize].name_len)?;
        let rest = &path[self.name(root).len()..];
        let mut cur = root;
        for comp in rest.split(['/', '\\']).filter(|c| !c.is_empty()) {
            cur = self.find_child(cur, comp)?;
        }
        Some(cur)
    }

    pub fn set_mtime(&mut self, id: u32, mtime: i64) {
        self.meta[id as usize].mtime = mtime;
    }

    pub fn set_size(&mut self, id: u32, size: u64) {
        self.meta[id as usize].size = size;
    }

    /// Delete an entry without yet marking what is below it: call
    /// [`sweep_deleted`](Self::sweep_deleted) after a batch, so removing many folders
    /// costs one pass instead of one pass each. Children of a deleted folder are
    /// already unreachable by path.
    pub fn remove_deferred(&mut self, id: u32) -> Option<u32> {
        let i = id as usize;
        if self.meta[i].is(F_DELETED) {
            return None;
        }
        self.meta[i].flags |= F_DELETED;
        self.deleted += 1;
        if self.meta[i].is(F_ROOT) {
            self.roots.retain(|&r| r != id);
        }
        (self.meta[i].kind() == Kind::Folder).then_some(id)
    }

    /// Mark everything below deleted folders with ids from `from` on.
    pub fn sweep_deleted(&mut self, from: u32) {
        // Children always have larger ids than their parent: one forward pass.
        for j in from as usize + 1..self.meta.len() {
            let p = self.meta[j].parent;
            if p != NO_PARENT && self.meta[p as usize].is(F_DELETED) && !self.meta[j].is(F_DELETED) {
                self.meta[j].flags |= F_DELETED;
                self.deleted += 1;
            }
        }
    }

    /// Delete an entry and, for folders, everything below it.
    pub fn remove(&mut self, id: u32) {
        let i = id as usize;
        if self.meta[i].is(F_DELETED) {
            return;
        }
        self.meta[i].flags |= F_DELETED;
        self.deleted += 1;
        if self.meta[i].kind() == Kind::Folder {
            // Children always have larger ids than their parent, so one forward pass
            // marks the whole subtree.
            for j in i + 1..self.meta.len() {
                let p = self.meta[j].parent;
                if p != NO_PARENT && self.meta[p as usize].is(F_DELETED) && !self.meta[j].is(F_DELETED) {
                    self.meta[j].flags |= F_DELETED;
                    self.deleted += 1;
                }
            }
        }
        if self.meta[i].is(F_ROOT) {
            self.roots.retain(|&r| r != id);
        }
    }

    /// Copy without deleted entries (used before saving).
    pub fn compacted(&self) -> Index {
        let mut remap = vec![NO_PARENT; self.meta.len()];
        let live = self.meta.len() - self.deleted;
        let mut out = Index::with_capacity(live, self.names.len());
        for id in 0..self.meta.len() {
            let m = self.meta[id];
            if m.is(F_DELETED) {
                continue;
            }
            let parent = if m.parent == NO_PARENT { NO_PARENT } else { remap[m.parent as usize] };
            remap[id] = out.meta.len() as u32;
            let name = self.name(id as u32);
            out.meta.push(Meta { name_off: out.names.len() as u32, parent, ..m });
            out.masks.push(self.masks[id]);
            out.names.extend_from_slice(name.as_bytes());
        }
        out.finish();
        out
    }

    pub(crate) fn parts(&self) -> (&[Meta], &[u64], &[u8]) {
        (&self.meta, &self.masks, &self.names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Index {
        let mut idx = Index::new();
        let root = idx.push("/home/u", NO_PARENT, Kind::Folder, 0, false, true);
        let docs = idx.push("Documents", root, Kind::Folder, 0, false, false);
        idx.push("Invoice.pdf", docs, Kind::File, 0, false, false);
        let sub = idx.push("Finance", docs, Kind::Folder, 0, false, false);
        idx.push("taxes.xlsx", sub, Kind::File, 0, false, false);
        idx.finish();
        idx.build_lookup();
        idx
    }

    #[test]
    fn paths_and_lookup() {
        let idx = sample();
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(idx.path(2), format!("/home/u{sep}Documents{sep}Invoice.pdf"));
        assert_eq!(idx.find_path("/home/u/Documents/Invoice.pdf"), Some(2));
        let other_case = idx.find_path("/home/u/Documents/invoice.PDF");
        assert_eq!(other_case, if FOLD_CASE { Some(2) } else { None });
        assert_eq!(idx.find_path("/home/u/Documents/Finance/taxes.xlsx"), Some(4));
        assert_eq!(idx.find_path("/home/u/nope"), None);
        assert_eq!(idx.find_path("/home/u"), Some(0));
    }

    #[test]
    fn lookup_replaces_recreated_names_and_grows() {
        let mut idx = sample();
        // Deleted and created again: the path resolves to the new entry.
        idx.remove(2);
        assert_eq!(idx.find_path("/home/u/Documents/Invoice.pdf"), None);
        let again = idx.push("Invoice.pdf", 1, Kind::File, 0, false, false);
        assert_eq!(idx.find_path("/home/u/Documents/Invoice.pdf"), Some(again));
        // Far past the built capacity: the table rehashes from the entries themselves.
        let ids: Vec<u32> = (0..5000).map(|i| idx.push(&format!("f{i}.txt"), 3, Kind::File, 0, false, false)).collect();
        for (i, id) in ids.iter().enumerate() {
            assert_eq!(idx.find_child(3, &format!("f{i}.txt")), Some(*id));
        }
        assert_eq!(idx.find_child(1, "f7.txt"), None, "same name under another folder");
        assert_eq!(idx.find_path("/home/u/Documents/Finance/taxes.xlsx"), Some(4));
    }

    #[test]
    fn remove_subtree_and_compact() {
        let mut idx = sample();
        idx.remove(1);
        assert_eq!(idx.live(), 0);
        let c = idx.compacted();
        assert_eq!(c.len(), 1);
        let mut idx = sample();
        idx.remove(3);
        let c = idx.compacted();
        assert_eq!(c.len(), 3);
        assert_eq!(c.name(2), "Invoice.pdf");
        assert_eq!(c.meta(2).parent, 1);
    }

    #[test]
    fn name_matching_follows_file_system_case_rules() {
        // Case-sensitive (Linux): README and readme are different files.
        assert_ne!(name_key_with(1, "README", false), name_key_with(1, "readme", false));
        assert!(!names_equal_with("README", "readme", false));
        assert!(names_equal_with("README", "README", false));
        // Case-insensitive (Windows, macOS): the same file.
        assert_eq!(name_key_with(1, "README", true), name_key_with(1, "readme", true));
        assert_eq!(name_key_with(1, "Café", true), name_key_with(1, "CAFÉ", true));
        assert!(names_equal_with("Café", "CAFÉ", true));
    }

    #[test]
    fn masks() {
        assert_eq!(char_mask("ab") & query_mask("ba"), query_mask("ab"));
        assert_ne!(char_mask("abc") & query_mask("z"), query_mask("z"));
        assert_eq!(char_mask("café"), u64::MAX);
        assert_eq!(query_mask("Inv"), query_mask("inv"));
    }
}
