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
}

const HALF_LIFE_DAYS: f64 = 14.0;
const MAX_ITEMS: usize = 2000;

fn key(path: &str) -> String {
    if cfg!(target_os = "linux") { path.to_string() } else { path.to_lowercase() }
}

impl History {
    pub fn load(file: &Path) -> History {
        let items: Vec<Item> = std::fs::read(file).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
        History { file: file.to_path_buf(), items: items.into_iter().map(|i| (key(&i.path), i)).collect() }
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

    /// Best first.
    pub fn top(&self, now: i64) -> Vec<Item> {
        let mut v: Vec<Item> = self.items.values().cloned().collect();
        v.sort_by(|a, b| Self::frecency(&b.rec, now).total_cmp(&Self::frecency(&a.rec, now)));
        v
    }

    pub fn snapshot(&self) -> (PathBuf, Vec<u8>) {
        let v: Vec<&Item> = self.items.values().collect();
        (self.file.clone(), serde_json::to_vec(&v).unwrap_or_default())
    }

    pub fn save_bytes(file: &Path, data: &[u8]) {
        if let Some(d) = file.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let tmp = file.with_extension("json.tmp");
        if std::fs::write(&tmp, data).is_ok() {
            let _ = std::fs::rename(&tmp, file);
        }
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
        assert_eq!(h.top(now)[0].path, "/b");
        assert!(h.bonus("/b", now) > 0);
        assert_eq!(h.bonus("/zzz", now), 0);
        let (f, d) = h.snapshot();
        History::save_bytes(&f, &d);
        assert_eq!(History::load(&f).top(now).len(), 2);
    }
}
