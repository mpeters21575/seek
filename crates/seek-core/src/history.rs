//! What you open, for "Rank by recent use" (frecency with a 14-day half-life).

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Rec {
    pub count: u32,
    pub last: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Item {
    pub path: String,
    pub name: String,
    pub kind: crate::Kind,
    #[serde(flatten)]
    pub rec: Rec,
}

pub struct History {
    file: PathBuf,
    items: FxHashMap<String, Item>,
    seq: u64,
    /// Sequence number of the last snapshot written.
    saved: std::sync::Arc<parking_lot::Mutex<u64>>,
}

/// History contents to write, off the caller's thread.
pub struct Snapshot {
    file: PathBuf,
    data: Vec<u8>,
    seq: u64,
    saved: std::sync::Arc<parking_lot::Mutex<u64>>,
}

impl Snapshot {
    /// Saves are serialized, and one older than the last one written is dropped,
    /// so concurrent opens can't interleave or go back in time.
    pub fn save(self) {
        let mut last = self.saved.lock();
        if self.seq <= *last {
            return;
        }
        *last = self.seq;
        if let Some(d) = self.file.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let tmp = self.file.with_extension("json.tmp");
        if std::fs::write(&tmp, &self.data).is_ok() {
            let _ = std::fs::rename(&tmp, &self.file);
        }
    }
}

const HALF_LIFE_DAYS: f64 = 14.0;
const MAX_ITEMS: usize = 2000;

fn key(path: &str) -> String {
    if cfg!(target_os = "linux") {
        path.to_string()
    } else {
        path.to_lowercase()
    }
}

impl History {
    pub fn load(file: &Path) -> History {
        let items: Vec<Item> = std::fs::read(file).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
        History { file: file.to_path_buf(), items: items.into_iter().map(|i| (key(&i.path), i)).collect(), seq: 0, saved: Default::default() }
    }

    pub fn frecency(rec: &Rec, now: i64) -> f64 {
        let days = ((now - rec.last).max(0) as f64) / 86_400.0;
        rec.count as f64 * 0.5f64.powf(days / HALF_LIFE_DAYS)
    }

    /// Ranking bonus: 0 for never-opened, up to 60 for daily favourites.
    pub fn bonus(&self, path: &str, now: i64) -> i32 {
        self.items.get(&key(path)).map_or(0, |i| (25.0 * (1.0 + Self::frecency(&i.rec, now)).ln()).min(60.0) as i32)
    }

    pub fn record(&mut self, path: &str, name: &str, kind: crate::Kind, now: i64) {
        let e = self.items.entry(key(path)).or_insert_with(|| Item { path: path.into(), name: name.into(), kind, rec: Rec { count: 0, last: now } });
        e.rec.count = e.rec.count.saturating_add(1);
        e.rec.last = now;
        if self.items.len() > MAX_ITEMS {
            let mut all: Vec<(f64, String)> = self.items.iter().map(|(k, i)| (Self::frecency(&i.rec, now), k.clone())).collect();
            all.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (_, k) in all.into_iter().take(self.items.len() - MAX_ITEMS) {
                self.items.remove(&k);
            }
        }
    }

    pub fn forget(&mut self, path: &str) {
        self.items.remove(&key(path));
    }

    /// The `n` best, best first. Scores are computed once per item (this runs on
    /// every keystroke) and only the chosen items are cloned.
    pub fn top(&self, now: i64, n: usize) -> Vec<Item> {
        let mut v: Vec<(f64, &Item)> = self.items.values().map(|i| (Self::frecency(&i.rec, now), i)).collect();
        if v.len() > n {
            v.select_nth_unstable_by(n, |a, b| b.0.total_cmp(&a.0));
            v.truncate(n);
        }
        v.sort_by(|a, b| b.0.total_cmp(&a.0));
        v.into_iter().map(|(_, i)| i.clone()).collect()
    }

    pub fn snapshot(&mut self) -> Snapshot {
        self.seq += 1;
        let v: Vec<&Item> = self.items.values().collect();
        Snapshot { file: self.file.clone(), data: serde_json::to_vec(&v).unwrap_or_default(), seq: self.seq, saved: self.saved.clone() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frecency_decays_and_ranks() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = History::load(&dir.path().join("h.json"));
        let now = 100 * 86_400;
        for _ in 0..5 {
            h.record("/a", "a", crate::Kind::File, now - 30 * 86_400);
        }
        h.record("/b", "b", crate::Kind::File, now);
        h.record("/b", "b", crate::Kind::File, now);
        assert_eq!(h.top(now, 10)[0].path, "/b");
        assert!(h.bonus("/b", now) > 0);
        assert_eq!(h.bonus("/zzz", now), 0);
        let f = h.file.clone();
        h.snapshot().save();
        assert_eq!(History::load(&f).top(now, 10).len(), 2);
    }
}
