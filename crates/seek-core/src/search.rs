//! Query parsing and parallel, cancellable matching over an [`Index`].
//!
//! Per entry, in order of cost:
//! 1. flags/scope check (1 byte),
//! 2. character-bitmask subset test (1 AND + compare) – rejects most entries,
//! 3. nucleo fuzzy score on the name only,
//! 4. rare extras (ancestor terms, path terms) only for multi-word or `a/b` queries.
//!
//! A word like `.pdf` is an extension filter, not a name term (see [`ParsedQuery::exts`]).
//! `-backup` leaves out everything with "backup" in its name or folder; `/inv.*\.pdf$/` is a
//! regular expression on the name (only with the setting on).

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
        Term { lower: text.to_lowercase(), atom: Atom::new(text, CaseMatching::Ignore, Normalization::Smart, kind, false), mask: crate::index::query_mask(text) }
    }
}

/// `invoice 2026` → two terms; `finance/inv` → path filter `finance` + term `inv`;
/// `report .pdf .docx` → term `report`, only files whose extension starts with pdf or docx.
pub struct ParsedQuery {
    pub terms: Vec<Term>,
    /// Lowercase, `/`-separated fragments the folder path must contain.
    pub path_terms: Vec<String>,
    /// Extension filters, lowercase, without the dot (`.pdf` → `pdf`). A file matches if its
    /// extension starts with any of them (`.doc` also finds `.docx`). Alone, without other
    /// words, they also match dotfiles and dot-folders by name (`.git` → `.gitignore`, `.git/`).
    pub exts: Vec<String>,
    /// Bitmask of each extension filter, for the prefilter.
    ext_masks: Vec<u64>,
    /// Lowercase words that must not appear in the name or any folder above it (`-backup`).
    pub excludes: Vec<String>,
    /// Regular expressions the name must match (`/inv.*\.pdf$/`), case-insensitive.
    /// Wildcard words (`cert*.pfx`) are stored here too, see [`wildcard`].
    pub regexes: Vec<regex::Regex>,
    /// Bitmask of the letters in the wildcard words, for the prefilter.
    wild_mask: u64,
    /// Wildcards the name must not match (`-cert*.pfx`).
    pub not_regexes: Vec<regex::Regex>,
    /// A regular expression that doesn't compile: nothing matches until it is fixed.
    pub bad_regex: bool,
    pub fuzzy: bool,
}

/// Compiled size cap: a hostile pattern can't make a huge automaton (the regex crate runs
/// in linear time, so matching itself can't blow up).
const REGEX_SIZE: usize = 1 << 20;

fn build_regex(pattern: &str) -> Result<regex::Regex, regex::Error> {
    regex::RegexBuilder::new(pattern).case_insensitive(true).size_limit(REGEX_SIZE).build()
}

/// `cert*.pfx` as a regular expression: `*` is any text, `?` one character. Found anywhere
/// in the name, like every other word. `None`: only stars, which matches everything.
fn wildcard(word: &str) -> Option<Result<regex::Regex, regex::Error>> {
    let w = word.trim_matches('*');
    let any: Vec<String> = w.split('*').map(|s| s.split('?').map(regex::escape).collect::<Vec<_>>().join(".")).collect();
    (!w.is_empty()).then(|| build_regex(&any.join(".*")))
}

/// `.pdf`, `.tar`, `.7z`: a dot followed by 1–10 letters or digits.
fn ext_token(tok: &str) -> Option<String> {
    let e = tok.strip_prefix('.')?;
    (!e.is_empty() && e.len() <= 10 && e.chars().all(|c| c.is_ascii_alphanumeric())).then(|| e.to_ascii_lowercase())
}

/// Extension of a name, without the dot ("" for none; a leading dot is not an extension).
pub fn ext_of(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 => &name[i + 1..],
        _ => "",
    }
}

/// Bonus when the extension matches a filter exactly (`.doc` ranks report.doc above report.docx).
const EXT_EXACT: i32 = 10;

impl ParsedQuery {
    /// `regex`: words wrapped in slashes are regular expressions (otherwise `/docs/` is a folder).
    pub fn parse(q: &str, fuzzy: bool, regex: bool) -> ParsedQuery {
        let mut terms = Vec::new();
        let mut path_terms = Vec::new();
        let mut exts: Vec<String> = Vec::new();
        let (mut excludes, mut regexes, mut not_regexes, mut bad_regex, mut wild_mask) = (Vec::new(), Vec::new(), Vec::new(), false, 0);
        let is_wild = |w: &str| w.contains(['*', '?']);
        for tok in q.split_whitespace() {
            if regex && tok.len() > 2 && tok.starts_with('/') && tok.ends_with('/') {
                match build_regex(&tok[1..tok.len() - 1]) {
                    Ok(r) => regexes.push(r),
                    Err(_) => bad_regex = true,
                }
                continue;
            }
            if let Some(w) = tok.strip_prefix('-').filter(|w| !w.is_empty()) {
                match is_wild(w).then(|| wildcard(w)) {
                    None => excludes.push(w.to_lowercase()),
                    Some(Some(Ok(r))) => not_regexes.push(r),
                    Some(Some(Err(_))) => bad_regex = true,
                    Some(None) => {}
                }
                continue;
            }
            // `a+b*.pdf`: every part must match. Only with text on both sides, so `c++` is one word.
            let parts: Vec<&str> = tok.split('+').collect();
            for part in if parts.iter().all(|p| !p.is_empty()) { parts } else { vec![tok] } {
                let (dir, last) = if let Some(e) = ext_token(part) {
                    if !exts.contains(&e) {
                        exts.push(e);
                    }
                    continue;
                } else if part.contains(['/', '\\']) {
                    let norm = part.replace('\\', "/");
                    let (dir, last) = norm.rsplit_once('/').unwrap_or(("", norm.as_str()));
                    (dir.trim_matches('/').to_lowercase(), last.to_string())
                } else {
                    (String::new(), part.to_string())
                };
                if !dir.is_empty() {
                    path_terms.push(dir);
                }
                match is_wild(&last).then(|| wildcard(&last)) {
                    None if !last.is_empty() => terms.push(Term::new(&last, fuzzy)),
                    Some(Some(Ok(r))) => {
                        regexes.push(r);
                        wild_mask |= crate::index::query_mask(&last.replace(['*', '?'], ""));
                    }
                    Some(Some(Err(_))) => bad_regex = true,
                    _ => {}
                }
            }
        }
        let ext_masks = exts.iter().map(|e| crate::index::query_mask(e)).collect();
        ParsedQuery { terms, path_terms, exts, ext_masks, excludes, regexes, wild_mask, not_regexes, bad_regex, fuzzy }
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
            && self.path_terms.is_empty()
            && self.exts.is_empty()
            && self.excludes.is_empty()
            && self.regexes.is_empty()
            && self.not_regexes.is_empty()
            && !self.bad_regex
    }

    /// Passes the regular expressions? (Always, without any.)
    pub fn regex_ok(&self, name: &str) -> bool {
        regexes_ok(self, &self.regexes, &self.not_regexes, name)
    }

    /// Contains `path` an excluded word? For results outside the index (apps, history, documents).
    pub fn excluded(&self, path: &str) -> bool {
        !self.excludes.is_empty() && {
            let p = path.to_lowercase();
            self.excludes.iter().any(|e| p.contains(e.as_str()))
        }
    }

    fn same_filters(&self, prev: &ParsedQuery) -> bool {
        let same = |a: &[regex::Regex], b: &[regex::Regex]| a.iter().map(|r| r.as_str()).eq(b.iter().map(|r| r.as_str()));
        self.excludes == prev.excludes && self.bad_regex == prev.bad_regex && same(&self.regexes, &prev.regexes) && same(&self.not_regexes, &prev.not_regexes)
    }

    /// Passes the extension filters? `is_file`: folders and apps have no extension to match.
    /// Returns the bonus to add (exact extension), or `None` if filtered out.
    pub fn ext_filter(&self, name: &str, is_file: bool) -> Option<i32> {
        if self.exts.is_empty() {
            return Some(0);
        }
        if is_file {
            let ext = ext_of(name);
            if let Some(e) = self.exts.iter().find(|e| starts_with_ci(ext, e)) {
                return Some(if ext.len() == e.len() { EXT_EXACT } else { 0 });
            }
        }
        // Only extension words: `.git` should still find `.gitignore` and the `.git` folder.
        let dotfile = self.terms.is_empty() && self.path_terms.is_empty() && name.starts_with('.') && self.exts.iter().any(|e| starts_with_ci(&name[1..], e));
        dotfile.then_some(0)
    }

    /// Cheap reject before `ext_filter`: the name lacks a character of every extension filter.
    #[inline]
    #[allow(clippy::manual_contains)] // a subset test per filter, not equality
    fn ext_mask_ok(&self, mask: u64) -> bool {
        self.ext_masks.is_empty() || self.ext_masks.iter().any(|&m| mask & m == m)
    }

    /// Can results for `self` be computed by filtering the results of `prev`?
    /// True when only the last term grew (`inv` → `invo`): every match of the
    /// longer term is also a match of the shorter one.
    /// An extension filter that grows (`.pd` → `.pdf`) also narrows, as long as the set of
    /// filters keeps its size (a second filter widens the OR) and terms are unchanged.
    pub fn refines(&self, prev: &ParsedQuery) -> bool {
        if !self.same_filters(prev) || self.fuzzy != prev.fuzzy || self.path_terms != prev.path_terms || self.terms.len() != prev.terms.len() || self.exts.len() != prev.exts.len()
        {
            return false;
        }
        // Dotfile matching only applies without terms; switching between the two is not a refinement.
        if self.terms.is_empty() != prev.terms.is_empty() || (self.terms.is_empty() && self.exts.is_empty()) {
            return false;
        }
        let exts_ok = self.exts.iter().zip(&prev.exts).all(|(a, b)| a.starts_with(b.as_str()));
        if self.terms.is_empty() {
            return exts_ok;
        }
        let n = self.terms.len();
        let terms_ok = self.terms[..n - 1].iter().zip(&prev.terms[..n - 1]).all(|(a, b)| a.lower == b.lower) && self.terms[n - 1].lower.starts_with(&prev.terms[n - 1].lower);
        // Only one of the two may have changed: the last word typed.
        terms_ok && exts_ok && (self.exts == prev.exts || self.terms.iter().zip(&prev.terms).all(|(a, b)| a.lower == b.lower))
    }

    pub fn key(&self) -> String {
        let mut k: Vec<&str> = self.terms.iter().map(|t| t.lower.as_str()).collect();
        k.extend(self.path_terms.iter().map(|s| s.as_str()));
        let exts: Vec<String> = self.exts.iter().map(|e| format!(".{e}")).collect();
        k.extend(exts.iter().map(|s| s.as_str()));
        let excl: Vec<String> = self.excludes.iter().map(|e| format!("-{e}")).collect();
        k.extend(excl.iter().map(|s| s.as_str()));
        let mut res: Vec<String> = self.regexes.iter().map(|r| format!("/{}/", r.as_str())).collect();
        res.extend(self.not_regexes.iter().map(|r| format!("-/{}/", r.as_str())));
        k.extend(res.iter().map(|s| s.as_str()));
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

/// `own`, `not`: this thread's copies of `q.regexes` and `q.not_regexes` (a shared `Regex`
/// makes threads wait on its cache).
fn regexes_ok(q: &ParsedQuery, own: &[regex::Regex], not: &[regex::Regex], name: &str) -> bool {
    !q.bad_regex && own.iter().all(|r| r.is_match(name)) && !not.iter().any(|r| r.is_match(name))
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
    fn score_one(&self, id: u32, q: &ParsedQuery, o: &SearchOpts, m: &mut Matcher, buf: &mut Vec<char>, res: &(Vec<regex::Regex>, Vec<regex::Regex>)) -> Option<i32> {
        let meta = &self.meta[id as usize];
        if meta.flags & (F_DELETED | F_ROOT) != 0 || !scope_allows(meta, o.scope, o.recent_cutoff) {
            return None;
        }
        let mask = self.masks[id as usize];
        if !q.terms.is_empty() && !q.terms.iter().any(|t| mask & t.mask == t.mask) {
            return None;
        }
        if !q.ext_mask_ok(mask) || mask & q.wild_mask != q.wild_mask {
            return None;
        }
        let name = self.name(id);
        let mut total = q.ext_filter(name, meta.kind == Kind::File as u8)?;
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
        if !regexes_ok(q, &res.0, &res.1, name) || q.excludes.iter().any(|e| contains_ci(name, e) || self.ancestor_contains(meta.parent, e)) {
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
                || (matcher(), Vec::<char>::new(), (q.regexes.clone(), q.not_regexes.clone())),
                |(m, buf, res), ci| {
                    if cancel.load(Ordering::Relaxed) != gen {
                        return None;
                    }
                    let lo = ci * CHUNK;
                    let hi = (lo + CHUNK).min(n_items);
                    let mut top: Vec<(i32, u32)> = Vec::new();
                    let mut ids: Vec<u32> = Vec::new();
                    let mut visit = |id: u32| {
                        if let Some(s) = self.score_one(id, q, o, m, buf, res) {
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
    for r in &q.regexes {
        for f in r.find_iter(name) {
            let start = name[..f.start()].chars().count() as u32;
            out.extend(start..start + f.as_str().chars().count() as u32);
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Score a name that is not in the index (apps, history) the same way.
/// `is_file`: see [`ParsedQuery::ext_filter`].
pub fn score_name(name: &str, q: &ParsedQuery, is_file: bool, m: &mut Matcher) -> Option<i32> {
    if q.terms.is_empty() && q.regexes.is_empty() || !q.regex_ok(name) || q.excluded(name) {
        return None;
    }
    let ext_bonus = q.ext_filter(name, is_file)?;
    let mut buf = Vec::new();
    let hay = Utf32Str::new(name, &mut buf);
    let mut total = 0i32;
    for t in &q.terms {
        total += t.atom.score(hay, m)? as i32;
    }
    Some(total + name_bonus(name, q) + ext_bonus)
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
        let q = ParsedQuery::parse(q, fuzzy, true);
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
    fn extension_filter() {
        let mut idx = idx();
        let r = idx.roots[0];
        idx.push("Invoice-2026-12.docx", r, Kind::File, 0, false, false);
        idx.push("Invoice old.doc", r, Kind::File, 0, false, false);
        idx.push(".gitignore", r, Kind::File, 0, true, false);
        idx.push(".git", r, Kind::Folder, 0, true, false);
        idx.push("notes.pdf", r, Kind::Folder, 0, false, false); // a folder, not a PDF
        idx.finish();
        let sorted = |q: &str| {
            let mut v = run(&idx, q, Scope::All, true);
            v.sort();
            v
        };
        // Words plus an extension: only those files.
        assert_eq!(sorted("inv .pdf"), vec!["Invisible files guide.pdf", "Invoice-2026-11.pdf"]);
        // Upper case, and a prefix: `.DOC` finds .doc and .docx, exact first.
        assert_eq!(run(&idx, "invoice .DOC", Scope::All, true), vec!["Invoice old.doc", "Invoice-2026-12.docx"]);
        // Several extensions: either one.
        assert_eq!(sorted("inv .md .xlsx"), vec!["Inventory.xlsx", "invite-list.md"]);
        // Only an extension: every such file, no folders named like it.
        assert_eq!(sorted(".pdf"), vec!["Invisible files guide.pdf", "Invoice-2026-11.pdf"]);
        // Only a dot-word: dotfiles and dot-folders still show up by name.
        assert_eq!(sorted(".git"), vec![".git", ".gitignore"]);
        // A dot inside a word is still a name search.
        assert!(run(&idx, "list.md", Scope::All, true).contains(&"invite-list.md".to_string()));
        // Typing the extension on narrows incrementally; adding a second one does not.
        let p = |q: &str| ParsedQuery::parse(q, true, true);
        assert!(p("inv .pdf").refines(&p("inv .pd")));
        assert!(p(".pdf").refines(&p(".p")));
        assert!(!p("inv .pdf .md").refines(&p("inv .pdf")));
        assert!(!p("inv .pdf").refines(&p("inv")));
        assert!(!p("invo .pdf").refines(&p("inv .pd")));
    }

    #[test]
    fn exclude_and_regex() {
        let mut idx = idx();
        let docs = 1; // "Documents", see idx()
        let bak = idx.push("backup", docs, Kind::Folder, 0, false, false);
        idx.push("Invoice-2026-11.pdf", bak, Kind::File, 0, false, false);
        idx.finish();
        let sorted = |q: &str| {
            let mut v = run(&idx, q, Scope::All, true);
            v.sort();
            v
        };
        // The copy in the backup folder is left out, by its folder name; so are names.
        assert!(sorted("invoice .pdf").len() == 2 && sorted("invoice .pdf -backup") == vec!["Invoice-2026-11.pdf"]);
        assert!(!sorted("inv -LIST").contains(&"invite-list.md".to_string()));
        // An exclude alone still searches (everything but that).
        assert!(!sorted("-inv").iter().any(|n| n.to_lowercase().contains("inv")));
        // A regular expression on the name, case-insensitive; with other words too.
        assert_eq!(sorted(r"/^inv.*\.pdf$/"), vec!["Invisible files guide.pdf", "Invoice-2026-11.pdf", "Invoice-2026-11.pdf"]);
        assert_eq!(sorted(r"guide /\.PDF$/"), vec!["Invisible files guide.pdf"]);
        // A broken one finds nothing (rather than everything); without the setting it is a folder search.
        assert!(sorted("/inv(/").is_empty());
        let q = ParsedQuery::parse("/docs/", true, false);
        assert!(q.regexes.is_empty() && q.path_terms == vec!["docs"]);
        // Highlight follows the regex match.
        let mut m = matcher();
        assert_eq!(to_ranges(&highlight_name("Invoice.pdf", &ParsedQuery::parse("/voi/", true, true), &mut m)), vec![[2, 5]]);
        // Changing an exclude or regex is never a refinement of the previous results.
        let p = |q: &str| ParsedQuery::parse(q, true, true);
        assert!(!p("inv -backup").refines(&p("inv -back")));
        assert!(!p("inv /a/").refines(&p("inv")));
        assert!(p("invo -backup").refines(&p("inv -backup")));
        // Wildcards: `*` and `?`, anywhere in the name; `+` joins parts that must all match.
        assert_eq!(sorted("INV*.pdf"), vec!["Invisible files guide.pdf", "Invoice-2026-11.pdf", "Invoice-2026-11.pdf"]);
        assert_eq!(sorted("guide+inv*.pdf"), vec!["Invisible files guide.pdf"]);
        assert_eq!(sorted("inv -*guide*"), sorted("inv -guide"));
        assert_eq!(sorted("Invoice-2026-1?.pdf").len(), 2);
        assert!(sorted("inv[*").is_empty() && sorted("*") == sorted(""));
        assert!(p("c++").terms.len() == 1 && p("a+b").terms.len() == 2 && p("a+b").regexes.is_empty());
        assert!(!p("inv*a").refines(&p("inv*")) && !p("inv -a*b").refines(&p("inv -a*")));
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
        let q1 = ParsedQuery::parse("in", true, true);
        let o = SearchOpts { scope: Scope::All, recent_cutoff: 0, now: 0, candidates: None, k: 50 };
        let r1 = i.search(&q1, &o, &cancel, 1).unwrap();
        let q2 = ParsedQuery::parse("invo", true, true);
        assert!(q2.refines(&q1));
        let refined = i.search(&q2, &SearchOpts { candidates: Some(&r1.ids), ..o }, &cancel, 1).unwrap();
        let full = i.search(&q2, &SearchOpts { candidates: None, ..o }, &cancel, 1).unwrap();
        assert_eq!(refined.top, full.top);
        assert!(!ParsedQuery::parse("in x", true, true).refines(&q1));
    }

    #[test]
    fn cancelled_search_returns_none() {
        let q = ParsedQuery::parse("inv", true, true);
        let o = SearchOpts { scope: Scope::All, recent_cutoff: 0, now: 0, candidates: None, k: 50 };
        assert!(idx().search(&q, &o, &AtomicU64::new(2), 1).is_none());
    }

    #[test]
    fn highlight_ranges() {
        let q = ParsedQuery::parse("inv", true, true);
        let mut m = matcher();
        let h = highlight_name("Invoice.pdf", &q, &mut m);
        assert_eq!(to_ranges(&h), vec![[0, 3]]);
    }
}
