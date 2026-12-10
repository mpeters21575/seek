//! On-disk index cache: raw arrays, so loading 1M entries is one read plus one
//! UTF-8 check (about 100 ms). Search works immediately at startup while a fresh scan
//! runs in the background.

use crate::index::{Index, Meta, F_DELETED, NO_PARENT};
use std::io::Write;
use std::path::Path;

const MAGIC: &[u8; 8] = b"SEEKIDX\0";
pub const FORMAT_VERSION: u32 = 3; // 3: F_LINK flag

pub fn save_index(path: &Path, idx: &Index, fingerprint: u64) -> std::io::Result<()> {
    let compact;
    let idx = if idx.deleted() > 0 {
        compact = idx.compacted();
        &compact
    } else {
        idx
    };
    let (meta, masks, names) = idx.parts();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("bin.tmp");
    {
        let mut f = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&tmp)?);
        f.write_all(MAGIC)?;
        f.write_all(&FORMAT_VERSION.to_le_bytes())?;
        f.write_all(&fingerprint.to_le_bytes())?;
        f.write_all(&(meta.len() as u64).to_le_bytes())?;
        f.write_all(&(names.len() as u64).to_le_bytes())?;
        f.write_all(bytemuck::cast_slice(meta))?;
        f.write_all(bytemuck::cast_slice(masks))?;
        f.write_all(names)?;
        f.flush()?;
    }
    std::fs::rename(&tmp, path)
}

pub fn load_index(path: &Path, fingerprint: u64) -> Option<Index> {
    let data = std::fs::read(path).ok()?;
    let mut r = Reader { d: &data, p: 0 };
    if r.take(8)? != MAGIC || r.u32()? != FORMAT_VERSION || r.u64()? != fingerprint {
        return None;
    }
    let n = r.u64()? as usize;
    let names_len = r.u64()? as usize;
    let meta: Vec<Meta> = bytemuck::pod_collect_to_vec(r.take(n.checked_mul(std::mem::size_of::<Meta>())?)?);
    let masks: Vec<u64> = bytemuck::pod_collect_to_vec(r.take(n.checked_mul(8)?)?);
    let names = r.take(names_len)?.to_vec();
    let text = std::str::from_utf8(&names).ok()?;
    for (i, m) in meta.iter().enumerate() {
        let (a, b) = (m.name_off as usize, m.name_off as usize + m.name_len as usize);
        let parent_ok = m.parent == NO_PARENT || (m.parent as usize) < i;
        if b > names.len() || !text.is_char_boundary(a) || !text.is_char_boundary(b) || !parent_ok || m.flags & F_DELETED != 0 {
            return None;
        }
    }
    Some(Index::from_parts(meta, masks, names))
}

pub(crate) struct Reader<'a> {
    pub d: &'a [u8],
    pub p: usize,
}

impl<'a> Reader<'a> {
    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.d.get(self.p..self.p.checked_add(n)?)?;
        self.p += n;
        Some(s)
    }
    pub fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    pub fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    pub fn i64(&mut self) -> Option<i64> {
        Some(self.u64()? as i64)
    }
    pub fn varint(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let b = *self.d.get(self.p)?;
            self.p += 1;
            v |= ((b & 0x7f) as u64) << shift;
            if b < 0x80 {
                return Some(v);
            }
        }
        None
    }
    pub fn str(&mut self) -> Option<&'a str> {
        let n = self.varint()? as usize;
        std::str::from_utf8(self.take(n)?).ok()
    }
}

pub(crate) fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

pub(crate) fn put_str(out: &mut Vec<u8>, s: &str) {
    put_varint(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Kind;

    #[test]
    fn roundtrip() {
        let mut idx = Index::new();
        let r = idx.push("/root", NO_PARENT, Kind::Folder, 1, false, true);
        let a = idx.push("café", r, Kind::Folder, 2, false, false);
        idx.push("gone.txt", a, Kind::File, 3, false, false);
        idx.push("Invoice.pdf", a, Kind::File, 4, true, false);
        idx.finish();
        idx.remove(2);
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("i.bin");
        save_index(&p, &idx, 7).unwrap();
        assert!(load_index(&p, 8).is_none());
        let back = load_index(&p, 7).unwrap();
        assert_eq!(back.len(), 3);
        assert_eq!(back.name(2), "Invoice.pdf");
        assert_eq!(back.meta(2).mtime, 4);
        assert_eq!(back.live(), 2);
    }

    #[test]
    fn varints() {
        let mut v = Vec::new();
        for n in [0u64, 127, 128, 300, u32::MAX as u64] {
            put_varint(&mut v, n);
        }
        let mut r = Reader { d: &v, p: 0 };
        for n in [0u64, 127, 128, 300, u32::MAX as u64] {
            assert_eq!(r.varint(), Some(n));
        }
    }
}
