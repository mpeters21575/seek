//! Query parsing and parallel, cancellable matching over an [`Index`].
//!
//! Per entry, in order of cost:
//! 1. flags/scope check (1 byte),
//! 2. character-bitmask subset test (1 AND + compare) – rejects most entries,
//! 3. nucleo fuzzy score on the name only,
//! 4. rare extras (ancestor terms, path terms) only for multi-word or `a/b` queries.

use crate::index::{Index, Meta, F_DELETED, F_HIDDEN, F_ROOT, NO_PARENT};
use crate::types::{Kind, Scope};
use nucleo_matcher::pattern::{Atom, AtomKind, CaseMatching, Normalization};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use rayon::prelude::*;
use std::sync::atomic::{AtomicU64, Ordering};

pub struct Term {
    pub lower: String,
    pub atom: Atom,
    pub mask: u64,
}

impl Term {
    pub fn new(text: &str, fuzzy: bool) -> Term {
        let kind = if fuzzy { AtomKind::Fuzzy } else { AtomKind::Substring };
        Term {
            lower: text.to_lowercase(),
            atom: Atom::new(text, CaseMatching::Ignore, Normalization::Smart, kind, false),
            mask: crate::index::query_mask(text),
        }
    }
}

/// `invoice 2026` → two terms; `finance/inv` → path filter `finance` + term `inv`.
pub struct ParsedQuery {
    pub terms: Vec<Term>,
    /// Lowercase, `/`-separated fragments the folder path must contain.
    pub path_terms: Vec<String>,
    pub fuzzy: bool,
}

impl ParsedQuery {
    pub fn parse(q: &str, fuzzy: bool) -> ParsedQuery {
        let mut terms = Vec::new();
        let mut path_terms = Vec::new();
        for tok in q.split_whitespace() {
            if tok.contains(['/', '\\']) {
                let norm = tok.replace('\\', "/").to_lowercase();
                let (dir, last) = norm.rsplit_once('/').unwrap_or(("", norm.as_str()));
                let dir = dir.trim_matches('/');
                if !dir.is_empty() {
                    path_terms.push(dir.to_string());
                }
                if !last.is_empty() {
                    terms.push(Term::new(last, fuzzy));
                }
            } else {
                terms.push(Term::new(tok, fuzzy));
            }
        }
        ParsedQuery { terms, path_terms, fuzzy }
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty() && self.path_terms.is_empty()
    }

    /// Can results for `self` be computed by filtering the results of `prev`?
    /// True when only the last term grew (`inv` → `invo`): every match of the
    /// longer term is also a match of the shorter one.
    pub fn refines(&self, prev: &ParsedQuery) -> bool {
        if self.fuzzy != prev.fuzzy || self.path_terms != prev.path_terms || self.terms.len() != prev.terms.len() || self.terms.is_empty() {
            return false;
        }
        let n = self.terms.len();
        self.terms[..n - 1].iter().zip(&prev.terms[..n - 1]).all(|(a, b)| a.lower == b.lower) && self.terms[n - 1].lower.starts_with(&prev.terms[n - 1].lower)
    }

    pub fn key(&self) -> String {
        let mut k: Vec<&str> = self.terms.iter().map(|t| t.lower.as_str()).collect();
        k.extend(self.path_terms.iter().map(|s| s.as_str()));
        k.join("\u{1f}")
    }
}

pub fn matcher() -> Matcher {
    let mut cfg = Config::DEFAULT;
    cfg.prefer_prefix = true;
    Matcher::new(cfg)
}

pub struct SearchOpts<'a> {
    pub scope: Scope,
    /// Entries modified at or after this time count as "Recent".
    pub recent_cutoff: i64,
    pub now: i64,
    /// Restrict to these ids (incremental typing).
    pub candidates: Option<&'a [u32]>,
    /// Number of best results to keep.
    pub k: usize,
}

pub struct RawResults {
    pub total: usize,
    /// `(score, id)` best first.
    pub top: Vec<(i32, u32)>,
    /// Every matching id, for refining the next keystroke.
    pub ids: Vec<u32>,
}

const CHUNK: usize = 16 * 1024;

/// Per-chunk result: (match count, best hits, all matching ids).
type ChunkOut = (usize, Vec<(i32, u32)>, Vec<u32>);

// Ranking weights. Fuzzy scores for a 3–6 letter query land around 50–150.
const EXACT_BONUS: i32 = 60;
const PREFIX_BONUS: i32 = 30;
const ANCESTOR_TERM: i32 = 6;
const FOLDER_BONUS: i32 = 3;
const DEPTH_PENALTY: i32 = 2;
const HIDDEN_PENALTY: i32 = 8;

pub(crate) fn scope_allows(m: &Meta, scope: Scope, recent_cutoff: i64) -> bool {
    match scope {
        Scope::All => true,
        Scope::File => m.kind == Kind::File as u8,
        Scope::Folder => m.kind == Kind::Folder as u8,
        Scope::Recent => m.mtime >= recent_cutoff,
        Scope::App => false,
    }
}

fn contains_ci(hay: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if hay.is_ascii() && needle_lower.is_ascii() {
        let n = needle_lower.as_bytes();
        hay.len() >= n.len() && hay.as_bytes().windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
    } else {
        hay.to_lowercase().contains(needle_lower)
    }
}

fn starts_with_ci(hay: &str, prefix_lower: &str) -> bool {
    let p = prefix_lower.as_bytes();
    if hay.is_ascii() {
        hay.len() >= p.len() && hay.as_bytes()[..p.len()].eq_ignore_ascii_case(p)
    } else {
        hay.to_lowercase().starts_with(prefix_lower)
    }
}

/// Name without extension, for exact-match ranking (`invoice` ≙ `Invoice.pdf`).
pub fn stem(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    }
}

/// Exact/prefix bonus for single-term queries.
pub fn name_bonus(name: &str, q: &ParsedQuery) -> i32 {
    if q.terms.len() != 1 {
        return 0;
    }
    let t = &q.terms[0].lower;
    if stem(name).len() == t.len() && starts_with_ci(stem(name), t) || name.len() == t.len() && starts_with_ci(name, t) {
        EXACT_BONUS
    } else if starts_with_ci(name, t) {
        PREFIX_BONUS
    } else {
        0
    }
}

pub fn recency_bonus(mtime: i64, now: i64) -> i32 {
    let age = now - mtime;
    if mtime <= 0 || age < 0 {
        0
    } else if age < 86_400 {
        8
    } else if age < 7 * 86_400 {
        4
    } else {
        0
    }
}

impl Index {
    fn ancestor_contains(&self, mut p: u32, needle_lower: &str) -> bool {
        while p != NO_PARENT {
            if contains_ci(self.name(p), needle_lower) {
                return true;
            }
            p = self.meta[p as usize].parent;
        }
        false
    }

    fn dir_matches(&self, id: u32, path_terms: &[String]) -> bool {
        let dir = self.dir(id).replace('\\', "/").to_lowercase();
        path_terms.iter().all(|t| dir.contains(t.as_str()))
    }

    #[inline]
    fn score_one(&self, id: u32, q: &ParsedQuery, o: &SearchOpts, m: &mut Matcher, buf: &mut Vec<char>) -> Option<i32> {
        let meta = &self.meta[id as usize];
        if meta.flags & (F_DELETED | F_ROOT) != 0 || !scope_allows(meta, o.scope, o.recent_cutoff) {
            return None;
        }
        let mask = self.masks[id as usize];
        if !q.terms.is_empty() && !q.terms.iter().any(|t| mask & t.mask == t.mask) {
            return None;
        }
        let name = self.name(id);
        let mut total = 0i32;
        let mut on_name = 0;
        {
            let hay = Utf32Str::new(name, buf);
            for t in &q.terms {
                if mask & t.mask == t.mask {
                    if let Some(s) = t.atom.score(hay, m) {
                        total += s as i32;
                        on_name += 1;
                        continue;
                    }
                }
                if q.terms.len() > 1 && self.ancestor_contains(meta.parent, &t.lower) {
                    total += ANCESTOR_TERM;
                    continue;
                }
                return None;
            }
        }
        if !q.terms.is_empty() && on_name == 0 {
            return None;
        }
        if !q.path_terms.is_empty() && !self.dir_matches(id, &q.path_terms) {
            return None;
        }
        total += name_bonus(name, q);
        if meta.kind == Kind::Folder as u8 {
            total += FOLDER_BONUS;
        }
        total -= DEPTH_PENALTY * (meta.depth.min(16) as i32);
        total += recency_bonus(meta.mtime, o.now);
        if meta.flags & F_HIDDEN != 0 {
            total -= HIDDEN_PENALTY;
        }
        Some(total)
    }

    /// Parallel search. Returns `None` if a newer query superseded this one.
    pub fn search(&self, q: &ParsedQuery, o: &SearchOpts, cancel: &AtomicU64, gen: u64) -> Option<RawResults> {
        let n_items = o.candidates.map_or(self.meta.len(), |c| c.len());
        let n_chunks = n_items.div_ceil(CHUNK);
        let k = o.k.max(1);

        let parts: Vec<Option<ChunkOut>> = (0..n_chunks)
            .into_par_iter()
            .map_init(
                || (matcher(), Vec::<char>::new()),
                |(m, buf), ci| {
                    if cancel.load(Ordering::Relaxed) != gen {
                        return None;
                    }
                    let lo = ci * CHUNK;
                    let hi = (lo + CHUNK).min(n_items);
                    let mut top: Vec<(i32, u32)> = Vec::new();
                    let mut ids: Vec<u32> = Vec::new();
                    let mut visit = |id: u32| {
                        if let Some(s) = self.score_one(id, q, o, m, buf) {
                            ids.push(id);
                            top.push((s, id));
                            if top.len() >= k * 4 {
                                keep_best(&mut top, k, self);
                            }
                        }
                    };
                    match o.candidates {
                        Some(c) => c[lo..hi].iter().for_each(|&id| visit(id)),
                        None => (lo as u32..hi as u32).for_each(&mut visit),
                    }
                    keep_best(&mut top, k, self);
                    Some((ids.len(), top, ids))
                },
            )
            .collect();

        let mut total = 0;
        let mut top = Vec::new();
        let mut ids = Vec::new();
        for p in parts {
            let (t, tp, i) = p?;
            total += t;
            top.extend(tp);
            ids.extend(i);
        }
        keep_best(&mut top, k, self);
        sort_hits(&mut top, self);
        Some(RawResults { total, top, ids })
    }

    /// Most recently modified entries (empty query).
    pub fn recent(&self, scope: Scope, recent_cutoff: i64, k: usize) -> (usize, Vec<u32>) {
        let scope = if scope == Scope::Recent { Scope::All } else { scope };
        let mut found: Vec<(i64, u32)> = (0..self.meta.len() as u32)
            .into_par_iter()
            .filter(|&id| {
                let m = &self.meta[id as usize];
                m.flags & (F_DELETED | F_ROOT | F_HIDDEN) == 0 && m.mtime >= recent_cutoff && scope_allows(m, scope, recent_cutoff)
            })
            .map(|id| (self.meta[id as usize].mtime, id))
            .collect();
        let total = found.len();
        if found.len() > k {
            found.select_nth_unstable_by(k - 1, |a, b| b.0.cmp(&a.0));
            found.truncate(k);
        }
        found.sort_unstable_by_key(|f| std::cmp::Reverse(f.0));
        (total, found.into_iter().map(|(_, id)| id).collect())
    }

    /// Character positions in the name to highlight.
    pub fn highlight(&self, id: u32, q: &ParsedQuery, m: &mut Matcher) -> Vec<u32> {
        highlight_name(self.name(id), q, m)
    }
}

pub fn highlight_name(name: &str, q: &ParsedQuery, m: &mut Matcher) -> Vec<u32> {
    let mut buf = Vec::new();
    let hay = Utf32Str::new(name, &mut buf);
    let mut out = Vec::new();
    for t in &q.terms {
        t.atom.indices(hay, m, &mut out);
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Score a name that is not in the index (apps, history) the same way.
pub fn score_name(name: &str, q: &ParsedQuery, m: &mut Matcher) -> Option<i32> {
    if q.terms.is_empty() {
        return None;
    }
    let mut buf = Vec::new();
    let hay = Utf32Str::new(name, &mut buf);
    let mut total = 0i32;
    for t in &q.terms {
        total += t.atom.score(hay, m)? as i32;
    }
    Some(total + name_bonus(name, q))
}

fn keep_best(v: &mut Vec<(i32, u32)>, k: usize, idx: &Index) {
    if v.len() > k {
        v.select_nth_unstable_by(k - 1, |a, b| cmp_hit(a, b, idx));
        v.truncate(k);
    }
}

fn sort_hits(v: &mut [(i32, u32)], idx: &Index) {
    v.sort_unstable_by(|a, b| cmp_hit(a, b, idx));
}

/// Higher score first; ties go to shorter names, then lower ids (stable).
fn cmp_hit(a: &(i32, u32), b: &(i32, u32), idx: &Index) -> std::cmp::Ordering {
    b.0.cmp(&a.0).then_with(|| idx.meta[a.1 as usize].name_len.cmp(&idx.meta[b.1 as usize].name_len)).then_with(|| a.1.cmp(&b.1))
}

/// Merge sorted char indices into `[start, end)` ranges.
pub fn to_ranges(indices: &[u32]) -> Vec<[u32; 2]> {
    let mut out: Vec<[u32; 2]> = Vec::new();
    for &i in indices {
        match out.last_mut() {
            Some(r) if r[1] == i => r[1] = i + 1,
            _ => out.push([i, i + 1]),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::NO_PARENT;

    fn idx() -> Index {
        let mut idx = Index::new();
        let r = idx.push("/u", NO_PARENT, Kind::Folder, 0, false, true);
        let docs = idx.push("Documents", r, Kind::Folder, 0, false, false);
        let fin = idx.push("Finance", docs, Kind::Folder, 0, false, false);
        idx.push("Invoice-2026-11.pdf", fin, Kind::File, 100, false, false); // 3
        idx.push("invoices", docs, Kind::Folder, 0, false, false); // 4
        idx.push("Inventory.xlsx", r, Kind::File, 0, false, false); // 5
        idx.push("invite-list.md", r, Kind::File, 0, false, false); // 6
        idx.push("Spotlight notes.txt", r, Kind::File, 0, false, false); // 7
        idx.push("Invisible files guide.pdf", docs, Kind::File, 0, false, false); // 8
        idx.push(".hidden-invoice", r, Kind::File, 0, true, false); // 9
        idx.finish();
        idx
    }

    fn run(idx: &Index, q: &str, scope: Scope, fuzzy: bool) -> Vec<String> {
        let q = ParsedQuery::parse(q, fuzzy);
        let o = SearchOpts { scope, recent_cutoff: 50, now: 200, candidates: None, k: 50 };
        let cancel = AtomicU64::new(1);
        let r = idx.search(&q, &o, &cancel, 1).unwrap();
        assert_eq!(r.total, r.ids.len());
        r.top.iter().map(|&(_, id)| idx.name(id).to_string()).collect()
    }

    #[test]
    fn design_example_inv() {
        let names = run(&idx(), "inv", Scope::All, true);
        assert!(names.contains(&"Invoice-2026-11.pdf".to_string()));
        assert!(names.contains(&"invoices".to_string()));
        assert!(!names.contains(&"Spotlight notes.txt".to_string()));
        // Exact/prefix matches beat mid-word ones.
        assert_ne!(names[0], "Invisible files guide.pdf".to_string());
    }

    #[test]
    fn fuzzy_toggle() {
        assert!(run(&idx(), "invc", Scope::All, true).contains(&"Invoice-2026-11.pdf".to_string()));
        assert!(run(&idx(), "invc", Scope::All, false).is_empty());
    }

    #[test]
    fn scopes() {
        assert_eq!(run(&idx(), "inv", Scope::Folder, true), vec!["invoices"]);
        assert_eq!(run(&idx(), "inv", Scope::Recent, true), vec!["Invoice-2026-11.pdf"]);
        assert!(run(&idx(), "inv", Scope::App, true).is_empty());
    }

    #[test]
    fn multi_term_uses_ancestors_and_paths() {
        assert_eq!(run(&idx(), "finance inv", Scope::All, true), vec!["Invoice-2026-11.pdf"]);
        assert_eq!(run(&idx(), "finance/inv", Scope::All, true), vec!["Invoice-2026-11.pdf"]);
        assert_eq!(run(&idx(), "documents/", Scope::File, true).len(), 2);
    }

    #[test]
    fn exact_name_ranks_first() {
        assert_eq!(run(&idx(), "invoices", Scope::All, true)[0], "invoices");
    }

    #[test]
    fn refinement_matches_full_search() {
        let i = idx();
        let cancel = AtomicU64::new(1);
        let q1 = ParsedQuery::parse("in", true);
        let o = SearchOpts { scope: Scope::All, recent_cutoff: 0, now: 0, candidates: None, k: 50 };
        let r1 = i.search(&q1, &o, &cancel, 1).unwrap();
        let q2 = ParsedQuery::parse("invo", true);
        assert!(q2.refines(&q1));
        let refined = i.search(&q2, &SearchOpts { candidates: Some(&r1.ids), ..o }, &cancel, 1).unwrap();
        let full = i.search(&q2, &SearchOpts { candidates: None, ..o }, &cancel, 1).unwrap();
        assert_eq!(refined.top, full.top);
        assert!(!ParsedQuery::parse("in x", true).refines(&q1));
    }

    #[test]
    fn cancelled_search_returns_none() {
        let q = ParsedQuery::parse("inv", true);
        let o = SearchOpts { scope: Scope::All, recent_cutoff: 0, now: 0, candidates: None, k: 50 };
        assert!(idx().search(&q, &o, &AtomicU64::new(2), 1).is_none());
    }

    #[test]
    fn highlight_ranges() {
        let q = ParsedQuery::parse("inv", true);
        let mut m = matcher();
        let h = highlight_name("Invoice.pdf", &q, &mut m);
        assert_eq!(to_ranges(&h), vec![[0, 3]]);
    }
}
