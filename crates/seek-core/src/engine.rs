//! The engine: owns the index and keeps it fresh; answers searches.
//!
//! Startup: load the on-disk cache (searchable within ~100 ms), then rescan in the
//! background and swap atomically. A filesystem watcher (ReadDirectoryChangesW on
//! Windows) applies changes within ~250 ms. Searches run on a dedicated thread
//! pool; every new keystroke cancels the previous search mid-flight.

use crate::apps::{self, App};
use crate::content::{self, ContentIndex, Doc};
use crate::history::History;
use crate::index::{Index, Meta, F_DELETED, F_HIDDEN, F_ROOT, NO_PARENT};
use crate::policy::Policy;
use crate::preview::{self, Details};
use crate::rules::{self, Rules};
use crate::search::{self, ParsedQuery, SearchOpts};
use crate::settings::{self, display_path, Paths, Settings};
use crate::types::{system_time_to_unix, unix_now, Kind, Scope};
use crate::{actions, drives, format, persist, walk};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use notify::{RecursiveMode, Watcher};
use parking_lot::{Mutex, RwLock};
use rayon::prelude::*;
use rustc_hash::FxHashSet;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Serialize)]
pub struct Hit {
    pub path: String,
    pub name: String,
    pub dir: String,
    pub kind: Kind,
    pub ext: String,
    /// Highlighted character ranges in `name`, `[start, end)` in Unicode scalar values.
    pub hl: Vec<[u32; 2]>,
    /// Found by text inside the document rather than by name.
    pub content: bool,
    /// Bytes (files only; 0 for folders and apps). Used to group results by size.
    pub size: u64,
    /// Every matching file with the same name and size, this one first. Empty when
    /// there is only one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub copies: Vec<Location>,
    /// The entry itself is hidden (dotfile, or hidden/system attribute). A normal file
    /// inside a hidden folder is not, the same as in Explorer.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// A `.git` entry, shown as its repository: `repo`, or `submodule` when `.git` is a
    /// pointer file. Known from the index alone; nothing is read for a result row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git: Option<&'static str>,
}

/// One location of a file that exists more than once.
#[derive(Clone, Debug, Serialize)]
pub struct Location {
    pub path: String,
    pub dir: String,
    pub modified: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct SearchResponse {
    pub total: usize,
    pub hits: Vec<Hit>,
    /// Results that stand for more than one copy of a file.
    pub dup_sets: usize,
    pub micros: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Status {
    pub indexed: usize,
    pub scanning: bool,
    /// Entries listed so far by the scan that is running (0 when none runs).
    pub scanned: usize,
    pub watching: bool,
    pub content_docs: usize,
    /// Documents not searchable by content because there are more than Seek reads
    /// (the least recently changed ones). 0 when everything fits.
    pub content_left_out: usize,
    pub content_building: bool,
    pub apps: usize,
    pub last_scan_ms: u64,
    /// The last scan was incremental (only changed folders were listed again).
    pub last_scan_quick: bool,
    pub memory_mb: f64,
    pub roots: Vec<String>,
    /// Indexed only because "External and network drives" is on (shown under that switch).
    pub drives: Vec<String>,
}

enum Cmd {
    Paths(Vec<PathBuf>),
    /// `true`: list every folder again; `false`: only folders that changed.
    Rescan(bool, Net),
    Content,
    Shutdown(Sender<()>),
}

struct Last {
    q: ParsedQuery,
    scope: Scope,
    version: u64,
    ids: Arc<Vec<u32>>,
}

enum Src {
    Entry(u32),
    App(usize),
    Doc(u32),
    Hist(String, Kind),
}

struct Cand {
    score: i32,
    src: Src,
    path: String,
}

/// What a scan does with network shares (see [`drives::is_remote`]).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Net {
    /// Keep what the index has; list a share only if it was never listed with these settings.
    Keep,
    /// List the shares whose weekly scan is due.
    Due,
    /// List every share again ("Full re-index", or what to index changed).
    All,
}

/// How often a network share is listed again: about weekly, at a random hour so
/// the clients of one file server don't all come at once.
#[cfg(not(test))]
const NET_RESCAN: (i64, i64) = (7 * 86_400, 2 * 86_400);
#[cfg(test)]
const NET_RESCAN: (i64, i64) = (3600, 1);
/// How often to check whether a share is due (the first check comes later after start-up).
const NET_CHECK: Duration = Duration::from_secs(3600);

/// When each network root was last listed, and with which index settings. Kept in
/// the index folder next to the index, which holds what was found.
#[derive(Default, Clone)]
struct NetScans(rustc_hash::FxHashMap<String, NetScan>);

#[derive(Clone, Copy, Debug, PartialEq)]
struct NetScan {
    scanned: i64,
    due: i64,
    fingerprint: u64,
}

/// A number that differs between clients and runs (no `rand` dependency needed).
fn jitter(range: i64) -> i64 {
    use std::hash::{BuildHasher, Hash, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    std::time::SystemTime::now().hash(&mut h);
    std::process::id().hash(&mut h);
    (h.finish() % range.max(1) as u64) as i64
}

impl NetScans {
    fn load(path: &Path) -> NetScans {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        NetScans(
            text.lines()
                .filter_map(|l| {
                    let mut f = l.splitn(4, '\t');
                    let scan = NetScan { scanned: f.next()?.parse().ok()?, due: f.next()?.parse().ok()?, fingerprint: f.next()?.parse().ok()? };
                    Some((f.next()?.to_string(), scan))
                })
                .collect(),
        )
    }

    fn save(&self, path: &Path) {
        let text: String = self.0.iter().map(|(p, n)| format!("{}\t{}\t{}\t{p}\n", n.scanned, n.due, n.fingerprint)).collect();
        let tmp = path.with_extension("txt.tmp");
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, path)) {
            log::warn!("could not save {}: {e}", path.display());
        }
    }

    /// Listed before with these settings (so the index has it).
    fn known(&self, root: &str, fp: u64) -> bool {
        self.0.get(root).is_some_and(|n| n.fingerprint == fp)
    }

    fn due(&self, root: &str, fp: u64, now: i64) -> bool {
        self.0.get(root).is_none_or(|n| n.fingerprint != fp || n.due <= now)
    }

    fn record(&mut self, root: &str, fp: u64, now: i64) {
        let (every, spread) = NET_RESCAN;
        self.0.insert(root.to_string(), NetScan { scanned: now, due: now + every + jitter(spread), fingerprint: fp });
    }
}

const INDEX_FILE: &str = "index.bin";
const NET_FILE: &str = "network.txt";
const CONTENT_FILE: &str = "content.bin";
/// The finished document index, written by the worker process and mapped by the
/// app. A mapped file can't be replaced, so every build writes a new one,
/// `content-<number>.idx`, and the older ones are deleted once nothing uses them.
const CONTENT_INDEX_PREFIX: &str = "content-";
/// Documents the reader process died or hung on, as `mtime<TAB>path`: not read again
/// until they change.
const SKIP_DOCS_FILE: &str = "skip-documents.txt";

/// After the reader process died or hung: add the documents it was reading to the
/// skip list, so the next build gets past them instead of failing on them again.
fn skip_unfinished(list: &Path, log: &Path, skip_file: &Path) {
    let bad = content::unfinished(log);
    let Some(listed) = content::read_doc_list(list) else { return };
    let mut skip = content::read_doc_list(skip_file).unwrap_or_default();
    for d in listed.into_iter().filter(|d| bad.contains(&d.path)) {
        log::warn!("skipping {} from now on: the document reader stopped on it", d.path);
        skip.push(d);
    }
    if let Err(e) = content::write_doc_list(&skip, skip_file) {
        log::warn!("could not save {}: {e}", skip_file.display());
    }
}
const CONTENT_INDEX_EXT: &str = "idx";
/// The single file of versions before 0.7, which is no longer read.
const OLD_CONTENT_INDEX_FILE: &str = "content.idx";

/// Document index files in `dir`, oldest first.
fn content_index_files(dir: &Path) -> Vec<(u64, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut found: Vec<(u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let n = path.file_name()?.to_str()?.strip_prefix(CONTENT_INDEX_PREFIX)?.strip_suffix(CONTENT_INDEX_EXT)?.strip_suffix('.')?.parse().ok()?;
            Some((n, path))
        })
        .collect();
    found.sort();
    found
}

/// Files a document reader left behind when it was stopped halfway (its list of
/// documents, a half-written index). Only at start: later one may be in use.
fn drop_content_leftovers(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("content") && (name.ends_with(".idx.tmp") || name.ends_with(".list")) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Delete every document index file except `keep`. One that a search still has
/// mapped stays (Windows refuses) and goes the next time.
fn drop_old_content_indexes(dir: &Path, keep: Option<&Path>) {
    let _ = std::fs::remove_file(dir.join(OLD_CONTENT_INDEX_FILE));
    for (_, path) in content_index_files(dir) {
        if Some(path.as_path()) != keep {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Runs the document reader in another process: (document list, text cache,
/// output index, cancel flag) → success. See [`Engine::set_content_worker`].
pub type ContentWorker = dyn Fn(&Path, &Path, &Path, &AtomicBool) -> bool + Send + Sync;

/// Gets the shell's thumbnail for a file from a helper process: path → what
/// [`crate::thumb::shell_thumbnail`] returned there. See [`Engine::set_thumbnailer`].
pub type Thumbnailer = dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync;

fn index_dir_for(paths: &Paths, s: &Settings) -> PathBuf {
    if s.index.dir.is_empty() {
        paths.index_cache.parent().map(Path::to_path_buf).unwrap_or_default()
    } else {
        settings::expand(&s.index.dir)
    }
}

/// Make sure Seek can keep its index in `dir` (creates it, writes a probe file).
fn check_index_dir(dir: &Path) -> std::io::Result<()> {
    if !dir.is_absolute() {
        return Err(std::io::Error::other("use a full path, such as D:\\SeekIndex"));
    }
    std::fs::create_dir_all(dir)?;
    let probe = dir.join(".seek-write-test");
    std::fs::write(&probe, b"")?;
    std::fs::remove_file(&probe)
}

/// Move the cache files to a new folder (rename, or copy + delete across drives).
/// Nothing is rebuilt: the index in memory is unchanged, only where it is saved.
fn move_caches(from: &Path, to: &Path) {
    let content_indexes = content_index_files(from);
    let names =
        [INDEX_FILE, CONTENT_FILE, NET_FILE].map(std::ffi::OsString::from).into_iter().chain(content_indexes.iter().filter_map(|(_, p)| p.file_name().map(|n| n.to_os_string())));
    for name in names {
        let (a, b) = (from.join(&name), to.join(&name));
        if !a.is_file() || a == b {
            continue;
        }
        if std::fs::rename(&a, &b).is_err() {
            match std::fs::copy(&a, &b) {
                Ok(_) => {
                    let _ = std::fs::remove_file(&a);
                }
                Err(e) => log::warn!("could not move {} to {}: {e}", a.display(), b.display()),
            }
        }
    }
}

const APP_BONUS: i32 = 25;
const CONTENT_SCORE: i32 = 20;
const TOP_K: usize = 300;

type Listener = Box<dyn Fn(&Status) + Send + Sync>;

pub struct Engine {
    paths: Paths,
    settings: RwLock<Settings>,
    policy: Policy,
    index: RwLock<Index>,
    apps: RwLock<Arc<Vec<App>>>,
    content: RwLock<Option<Arc<ContentIndex>>>,
    history: Mutex<History>,
    gen: AtomicU64,
    last: Mutex<Option<Last>>,
    status: Mutex<Status>,
    listener: RwLock<Option<Listener>>,
    tx: Sender<Cmd>,
    rx: Mutex<Option<Receiver<Cmd>>>,
    search_pool: rayon::ThreadPool,
    index_pool: rayon::ThreadPool,
    content_cancel: Mutex<Arc<AtomicBool>>,
    stopping: AtomicBool,
    /// Bumped by every `details` call: a queued document preview that is no longer
    /// the latest selection is skipped instead of parsed.
    details_gen: AtomicU64,
    /// At most one whole-document preview extraction runs at a time.
    heavy_preview: Mutex<()>,
    /// When the scan that built the current index started (unix seconds; 0 = none yet)
    /// and the index settings it used. A quick re-index needs both.
    scan_started: AtomicI64,
    scan_fingerprint: AtomicU64,
    /// Set by shutdown, or when a scan with other settings or a full re-index is asked
    /// for: the running scan stops early and is thrown away. Cleared when a scan starts.
    scan_cancel: AtomicBool,
    me: std::sync::Weak<Engine>,
    content_worker: RwLock<Option<Arc<ContentWorker>>>,
    thumbnailer: RwLock<Option<Arc<Thumbnailer>>>,
    /// Whether history paths outside the index still exist, checked off the search
    /// path (a disconnected network drive can block `exists()` for seconds).
    exists_cache: Mutex<rustc_hash::FxHashMap<String, (bool, Instant)>>,
    /// Network roots: when each was last listed (loaded by `start`).
    net_scans: Mutex<NetScans>,
}

/// Fold files with the same name (ignoring case) and the same size into one result:
/// the best-ranked copy stands for the group, the others follow it in rank order.
/// Returns the groups and how many candidates were folded away.
#[derive(Default)]
struct Applied {
    /// Entries added, removed or replaced.
    structure: bool,
    /// Only modified times or sizes changed.
    meta: bool,
    /// A document the content index reads was added or modified.
    docs: bool,
}

fn group_copies(cands: Vec<Cand>, idx: &Index) -> (Vec<Vec<Cand>>, usize) {
    let mut groups: Vec<Vec<Cand>> = Vec::with_capacity(cands.len());
    let mut by_key: rustc_hash::FxHashMap<(String, u64), usize> = rustc_hash::FxHashMap::default();
    let mut merged = 0;
    for c in cands {
        let file = match &c.src {
            Src::Entry(id) => {
                let meta = idx.meta(*id);
                // Not `.git` pointer files: two submodules are not copies of each other.
                (meta.kind() == Kind::File && !rules::is_git(idx.name(*id))).then_some(meta.size)
            }
            Src::Doc(_) | Src::Hist(_, Kind::File) => idx.find_path(&c.path).map(|id| idx.meta(id).size),
            _ => None,
        }
        .filter(|&size| size > 0); // empty files (__init__.py, .gitkeep) are not copies of each other
        let Some(size) = file else {
            groups.push(vec![c]);
            continue;
        };
        let key = (file_name(&c.path).to_lowercase(), size);
        match by_key.get(&key) {
            Some(&g) => {
                groups[g].push(c);
                merged += 1;
            }
            None => {
                by_key.insert(key, groups.len());
                groups.push(vec![c]);
            }
        }
    }
    (groups, merged)
}

fn copy_of(path: &str, idx: &Index) -> Location {
    let mtime = idx.find_path(path).map_or(0, |id| idx.meta(id).mtime);
    Location { path: path.to_string(), dir: display_path(parent_of(path)), modified: format::modified(mtime) }
}

/// A `.git` entry stands for its repository: it is shown under the repository folder's name
/// with the label GIT. Returns what kind of repository entry it is.
fn as_repo(path: &str, name: &mut String, ext: &mut String, kind: Kind) -> Option<&'static str> {
    if kind == Kind::App || !rules::is_git(name) {
        return None;
    }
    let repo = parent_of(path);
    let folder = file_name(repo);
    *name = if folder.is_empty() { display_path(repo) } else { folder.to_string() };
    *ext = "GIT".into();
    Some(if kind == Kind::Folder { "repo" } else { "submodule" })
}

#[inline]
fn size_hidden(m: &Meta) -> (u64, bool) {
    (m.size, m.is(F_HIDDEN))
}

fn lower_key(p: &str) -> String {
    if cfg!(target_os = "linux") {
        p.to_string()
    } else {
        p.to_lowercase()
    }
}

fn file_name(p: &str) -> &str {
    p.rsplit(['/', '\\']).next().unwrap_or(p)
}

/// Would the content index read this file?
fn is_doc(name: &str) -> bool {
    name.rfind('.').is_some_and(|i| content::indexable(&name[i + 1..].to_ascii_lowercase()))
}

/// Wait after the last document change before refreshing the content index.
#[cfg(not(test))]
const CONTENT_REFRESH_DELAY: Duration = Duration::from_secs(20);
#[cfg(not(test))]
const CONTENT_MIN_INTERVAL: Duration = Duration::from_secs(180);
#[cfg(test)]
const CONTENT_MIN_INTERVAL: Duration = Duration::from_secs(1);
#[cfg(test)]
const CONTENT_REFRESH_DELAY: Duration = Duration::from_secs(1);

fn parent_of(p: &str) -> &str {
    match p.rfind(['/', '\\']) {
        Some(0) => &p[..1],
        Some(i) => &p[..i],
        None => "",
    }
}

/// Configured roots, expanded, existing, external drives added, nested roots removed.
pub fn resolve_roots(s: &Settings) -> Vec<String> {
    let mut v: Vec<String> = s
        .index
        .roots
        .iter()
        .map(|r| settings::expand(r))
        .filter(|p| p.is_dir())
        // Watcher events report real paths; resolve symlinked roots (e.g. /var → /private/var) on Unix.
        .map(|p| if cfg!(unix) { std::fs::canonicalize(&p).unwrap_or(p) } else { p })
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    if s.index.external {
        v.extend(drives::external_roots().into_iter().map(|r| settings::normalize(Path::new(&r)).to_string_lossy().into_owned()));
    }
    v.sort_by_key(|r| r.len());
    let mut out: Vec<String> = Vec::new();
    for r in v {
        if !out.iter().any(|o| settings::starts_with_path(&r, o)) {
            out.push(r);
        }
    }
    out
}

/// Would the settings index `root` if it were reachable? (A share that is offline
/// is kept in the index only while the settings still ask for it.)
fn root_allowed(s: &Settings, root: &str) -> bool {
    let named = s.index.roots.iter().any(|r| {
        let p = settings::normalize(&settings::expand(r)).to_string_lossy().into_owned();
        p == root || settings::starts_with_path(root, &p)
    });
    named || (s.index.external && root.len() <= 3 && root.as_bytes().get(1) == Some(&b':'))
}

/// The resolved roots that are there only because of the external-drives switch.
fn external_only(s: &Settings, roots: &[String]) -> Vec<String> {
    if !s.index.external {
        return Vec::new();
    }
    let mut own = s.clone();
    own.index.external = false;
    let own = resolve_roots(&own);
    roots.iter().filter(|r| !own.contains(r)).map(|r| display_path(r)).collect()
}

impl Engine {
    pub fn new(paths: Paths) -> Arc<Engine> {
        let policy = Policy::load(&paths.policy_file);
        let mut settings = Settings::load(&paths.settings_file);
        policy.apply(&mut settings);
        let history = History::load(&paths.history_file);
        let (tx, rx) = crossbeam_channel::unbounded();
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        Arc::new_cyclic(|me| Engine {
            me: me.clone(),
            content_worker: RwLock::new(None),
            thumbnailer: RwLock::new(None),
            settings: RwLock::new(settings),
            policy,
            index: RwLock::new(Index::new()),
            apps: RwLock::new(Arc::new(Vec::new())),
            content: RwLock::new(None),
            history: Mutex::new(history),
            gen: AtomicU64::new(0),
            last: Mutex::new(None),
            status: Mutex::new(Status::default()),
            listener: RwLock::new(None),
            tx,
            rx: Mutex::new(Some(rx)),
            search_pool: rayon::ThreadPoolBuilder::new().num_threads(cores).thread_name(|i| format!("seek-search-{i}")).build().expect("search pool"),
            index_pool: rayon::ThreadPoolBuilder::new()
                .num_threads(cores.clamp(2, 16))
                .stack_size(16 << 20)
                .thread_name(|i| format!("seek-index-{i}"))
                .build()
                .expect("index pool"),
            content_cancel: Mutex::new(Arc::new(AtomicBool::new(false))),
            stopping: AtomicBool::new(false),
            details_gen: AtomicU64::new(0),
            heavy_preview: Mutex::new(()),
            scan_started: AtomicI64::new(0),
            scan_fingerprint: AtomicU64::new(0),
            scan_cancel: AtomicBool::new(false),
            exists_cache: Mutex::new(rustc_hash::FxHashMap::default()),
            net_scans: Mutex::new(NetScans::default()),
            paths,
        })
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    /// Folder holding index.bin and content.bin: Settings → "Store index in", or the default.
    pub fn index_dir(&self) -> PathBuf {
        index_dir_for(&self.paths, &self.settings.read())
    }

    fn index_cache(&self) -> PathBuf {
        self.index_dir().join(INDEX_FILE)
    }

    /// Read documents in a separate process (the app passes one that starts
    /// itself with a worker flag). Without one, documents are read on a thread.
    pub fn set_content_worker(&self, worker: Arc<ContentWorker>) {
        *self.content_worker.write() = Some(worker);
    }

    /// Show the Windows shell's thumbnail for files Seek has no preview of its own
    /// for. The app passes a function that asks a helper process, so the shell's
    /// thumbnail handlers never run inside Seek. Without one, those files show no picture.
    pub fn set_thumbnailer(&self, thumbnailer: Arc<Thumbnailer>) {
        *self.thumbnailer.write() = Some(thumbnailer);
    }

    fn content_cache(&self) -> PathBuf {
        self.index_dir().join(CONTENT_FILE)
    }

    /// Called from engine threads whenever [`Status`] changes.
    pub fn on_status(&self, f: impl Fn(&Status) + Send + Sync + 'static) {
        *self.listener.write() = Some(Box::new(f));
    }

    pub fn status(&self) -> Status {
        self.status.lock().clone()
    }

    fn set_status(&self, f: impl FnOnce(&mut Status)) {
        let snapshot = {
            let mut s = self.status.lock();
            f(&mut s);
            s.clone()
        };
        if let Some(l) = self.listener.read().as_ref() {
            l(&snapshot);
        }
    }

    fn refresh_counts(&self) {
        let (indexed, mem) = {
            let idx = self.index.read();
            (idx.live(), idx.memory_bytes())
        };
        let content = self.content.read().clone();
        let (docs, cmem) = content.map_or((0, 0), |c| (c.len(), c.memory_bytes()));
        self.set_status(|s| {
            s.indexed = indexed;
            s.content_docs = docs;
            s.memory_mb = ((mem + cmem) as f64 / 1_048_576.0 * 10.0).round() / 10.0;
        });
    }

    /// Load the cache and start background threads. Returns quickly.
    pub fn start(self: &Arc<Self>) {
        let fp = self.settings.read().index_fingerprint();
        let t = Instant::now();
        let loaded = persist::load_index(&self.index_cache(), fp);
        // Without the index the record of which shares were listed means nothing.
        if loaded.is_some() {
            *self.net_scans.lock() = NetScans::load(&self.index_dir().join(NET_FILE));
        }
        if let Some(mut idx) = loaded {
            idx.build_lookup();
            log::info!("loaded {} cached entries in {:?}", idx.live(), t.elapsed());
            *self.index.write() = idx;
            if self.settings.read().index.contents {
                // Searchable inside documents right away; the refresh follows.
                // The newest file that opens; a build that died halfway leaves none behind
                // (it writes under another name first), a damaged one is skipped.
                let dir = self.index_dir();
                drop_content_leftovers(&dir);
                let newest = content_index_files(&dir).into_iter().rev().find_map(|(_, path)| Some((ContentIndex::load(&path)?, path)));
                drop_old_content_indexes(&dir, newest.as_ref().map(|(_, p)| p.as_path()));
                if let Some((ci, _)) = newest {
                    *self.content.write() = Some(Arc::new(ci));
                }
            }
            self.refresh_counts();
            self.spawn_content_build();
        }
        let me = self.clone();
        std::thread::Builder::new().name("seek-apps".into()).spawn(move || me.apps_loop()).expect("apps thread");
        let me = self.clone();
        let rx = self.rx.lock().take().expect("start() called twice");
        std::thread::Builder::new()
            .name("seek-indexer".into())
            .stack_size(16 << 20)
            .spawn(move || {
                // A bug must not silently end indexing for the rest of the session:
                // restart the loop (with a full scan) after a panic.
                let mut restarts = 0;
                loop {
                    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| me.indexer_loop(&rx))) {
                        Ok(()) => return,
                        Err(_) if restarts < 5 && !me.stopping.load(Ordering::Relaxed) => {
                            restarts += 1;
                            log::error!("indexer crashed; restarting ({restarts})");
                            me.set_status(|s| s.scanning = false);
                            std::thread::sleep(Duration::from_secs(2));
                        }
                        Err(_) if me.stopping.load(Ordering::Relaxed) => return,
                        Err(_) => {
                            log::error!("indexer crashed too often; live updates are off until the next re-index");
                            me.set_status(|s| {
                                s.scanning = false;
                                s.watching = false;
                            });
                            // Otherwise "Re-index now" and every later request would go
                            // unanswered for the rest of the session.
                            if !me.wait_for_rescan(&rx) {
                                return;
                            }
                            restarts = 0;
                        }
                    }
                }
            })
            .expect("indexer thread");
    }

    /// Save state and stop background work (waits up to 3 s).
    pub fn shutdown(&self) {
        if self.stopping.swap(true, Ordering::SeqCst) {
            return; // already done (Quit, then the Exit event)
        }
        self.scan_cancel.store(true, Ordering::SeqCst);
        self.content_cancel.lock().store(true, Ordering::SeqCst);
        let (tx, rx) = crossbeam_channel::bounded(1);
        if self.tx.send(Cmd::Shutdown(tx)).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(3));
        }
    }

    pub fn settings(&self) -> Settings {
        self.settings.read().clone()
    }

    /// What the administrator fixed for this computer.
    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    /// Save and apply settings. Re-indexes only if what-to-index changed.
    /// If saving fails nothing changes, so the running app always matches the file.
    pub fn update_settings(&self, mut new: Settings) -> std::io::Result<Settings> {
        new.sanitize();
        self.policy.apply(&mut new);
        let (old_dir, new_dir) = (self.index_dir(), index_dir_for(&self.paths, &new));
        if new_dir != old_dir {
            check_index_dir(&new_dir).map_err(|e| std::io::Error::other(format!("can't store the index in {}: {e}", new_dir.display())))?;
        }
        // Save and swap under one lock, so two quick changes can't leave the file
        // and the running app different.
        let old = {
            let mut cur = self.settings.write();
            // The file keeps the user's own choices; the policy is applied again at load.
            let mut own = new.clone();
            self.policy.unapply(&mut own, &Settings::load(&self.paths.settings_file));
            own.save(&self.paths.settings_file)?;
            std::mem::replace(&mut *cur, new.clone())
        };
        if new_dir != old_dir {
            move_caches(&old_dir, &new_dir);
        }
        if old.index_fingerprint() != new.index_fingerprint() {
            // A scan still listing the old locations (a slow network share can take
            // minutes) must not hold up the new ones.
            self.scan_cancel.store(true, Ordering::SeqCst);
            let _ = self.tx.send(Cmd::Rescan(true, Net::All));
        } else if old.index.contents != new.index.contents {
            let _ = self.tx.send(Cmd::Content);
        }
        Ok(new)
    }

    /// Re-index. `full == false` lists only folders that changed since the last scan
    /// (falls back to a full scan when there is no earlier scan to compare with).
    /// A full re-index also lists network shares again; a quick one leaves them.
    /// A full re-index also restarts a scan that is already running, so it can't be
    /// stuck behind one that hangs on an unreachable drive.
    pub fn request_rescan(&self, full: bool) {
        if full {
            self.scan_cancel.store(true, Ordering::SeqCst);
        }
        let _ = self.tx.send(Cmd::Rescan(full, if full { Net::All } else { Net::Keep }));
    }

    // ───────────────────────────── search ─────────────────────────────

    /// Search; `None` means a newer search started before this one finished.
    pub fn search(&self, text: &str, scope: Scope, limit: usize) -> Option<SearchResponse> {
        let t0 = Instant::now();
        let gen = self.gen.fetch_add(1, Ordering::SeqCst) + 1;
        let (fuzzy, regex, recency, contents) = {
            let s = self.settings.read();
            (s.fuzzy, s.regex, s.recency, s.index.contents)
        };
        let q = ParsedQuery::parse(text, fuzzy, regex);
        let now = unix_now();
        let cutoff = format::start_of_yesterday();
        if q.is_empty() {
            return Some(self.browse(scope, limit, now, cutoff, recency, t0));
        }

        let idx = self.index.read();
        let apps = self.apps.read().clone();
        let mut cands: Vec<Cand> = Vec::new();
        let mut total = 0usize;

        if scope != Scope::App {
            let prev = {
                let last = self.last.lock();
                last.as_ref().filter(|l| l.scope == scope && l.version == idx.version() && q.refines(&l.q)).map(|l| l.ids.clone())
            };
            let opts = SearchOpts { scope, recent_cutoff: cutoff, now, candidates: prev.as_deref().map(|v| v.as_slice()), k: TOP_K };
            let raw = self.search_pool.install(|| idx.search(&q, &opts, &self.gen, gen))?;
            total += raw.total;
            cands.extend(raw.top.iter().map(|&(score, id)| Cand { score, src: Src::Entry(id), path: idx.path(id) }));
            *self.last.lock() = Some(Last { q: ParsedQuery::parse(text, fuzzy, regex), scope, version: idx.version(), ids: Arc::new(raw.ids) });
        }

        let mut m = search::matcher();
        if matches!(scope, Scope::All | Scope::App) && q.path_terms.is_empty() && q.exts.is_empty() {
            for (i, a) in apps.iter().enumerate() {
                if a.may_match(&q) && !q.excluded(&a.target) {
                    if let Some(s) = search::score_name(&a.name, &q, false, &mut m) {
                        total += 1;
                        cands.push(Cand { score: s + APP_BONUS, src: Src::App(i), path: a.target.clone() });
                    }
                }
            }
        }

        let mut seen: FxHashSet<String> = cands.iter().map(|c| lower_key(&c.path)).collect();
        let content_index = if contents && matches!(scope, Scope::All | Scope::File | Scope::Recent) && q.path_terms.is_empty() { self.content.read().clone() } else { None };
        if let Some(ci) = &content_index {
            let terms: Vec<String> = q.terms.iter().filter_map(|t| content::content_term(&t.lower)).collect();
            if !terms.is_empty() && terms.len() == q.terms.len() {
                let (n, docs) = ci.query(&terms, 200);
                let shown = docs.len();
                for d in docs {
                    let (path, mtime) = (ci.doc_path(d), ci.doc_mtime(d));
                    if (scope == Scope::Recent && mtime < cutoff)
                        || seen.contains(&lower_key(path))
                        || q.ext_filter(file_name(path), true).is_none()
                        || q.excluded(path)
                        || !q.regex_ok(file_name(path))
                        || idx.find_path(path).is_none()
                    {
                        continue;
                    }
                    total += 1;
                    seen.insert(lower_key(path));
                    cands.push(Cand { score: CONTENT_SCORE + search::recency_bonus(mtime, now), src: Src::Doc(d), path: path.to_string() });
                }
                total += n - shown;
            }
        }

        let mut unknown: Vec<String> = Vec::new();
        if recency {
            let h = self.history.lock();
            for c in &mut cands {
                c.score += h.bonus(&c.path, now);
            }
            for item in h.top(now, 400) {
                let fits = match scope {
                    Scope::All => true,
                    Scope::File => item.kind == Kind::File,
                    Scope::Folder => item.kind == Kind::Folder,
                    Scope::App => item.kind == Kind::App,
                    Scope::Recent => item.rec.last >= cutoff,
                };
                if !fits || seen.contains(&lower_key(&item.path)) || !q.path_terms.is_empty() || q.excluded(&item.path) {
                    continue;
                }
                if let Some(s) = search::score_name(&item.name, &q, item.kind == Kind::File, &mut m) {
                    if self.still_there(&item, &idx, &apps, &mut unknown) {
                        total += 1;
                        seen.insert(lower_key(&item.path));
                        cands.push(Cand { score: s + h.bonus(&item.path, now), path: item.path.clone(), src: Src::Hist(item.name, item.kind) });
                    }
                }
            }
        }

        cands.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| file_name(&a.path).len().cmp(&file_name(&b.path).len())));
        let (mut groups, merged) = group_copies(cands, &idx);
        total = total.saturating_sub(merged);
        let dup_sets = groups.iter().filter(|g| g.len() > 1).count();
        groups.truncate(limit);
        let hits = groups
            .into_iter()
            .map(|mut g| {
                let copies = if g.len() > 1 { g.iter().map(|c| copy_of(&c.path, &idx)).collect() } else { Vec::new() };
                let mut hit = self.make_hit(g.swap_remove(0), &idx, &apps, content_index.as_deref(), &q, &mut m);
                hit.copies = copies;
                hit
            })
            .collect();
        drop(idx);
        self.check_exists_later(unknown);
        if self.gen.load(Ordering::SeqCst) != gen {
            return None;
        }
        Some(SearchResponse { total, hits, dup_sets, micros: t0.elapsed().as_micros() as u64 })
    }

    fn make_hit(&self, c: Cand, idx: &Index, apps: &[App], ci: Option<&ContentIndex>, q: &ParsedQuery, m: &mut nucleo_matcher::Matcher) -> Hit {
        // One lookup gives both: size and the hidden flag come from the same entry.
        let (size, hidden) = match &c.src {
            Src::Entry(id) => size_hidden(idx.meta(*id)),
            Src::App(_) | Src::Hist(_, Kind::App) => (0, false),
            _ => idx.find_path(&c.path).map_or((0, false), |id| size_hidden(idx.meta(id))),
        };
        let (name, dir, kind, content) = match &c.src {
            Src::Entry(id) => (idx.name(*id).to_string(), display_path(&idx.dir(*id)), idx.meta(*id).kind(), false),
            Src::App(i) => (apps[*i].name.clone(), display_path(&apps[*i].dir), Kind::App, false),
            Src::Doc(d) => {
                let p = ci.expect("doc hit without content index").doc_path(*d);
                (file_name(p).to_string(), display_path(parent_of(p)), Kind::File, true)
            }
            Src::Hist(name, kind) => {
                let dir = if *kind == Kind::App { apps.iter().find(|a| a.target == c.path).map(|a| a.dir.clone()).unwrap_or_default() } else { display_path(parent_of(&c.path)) };
                (name.clone(), dir, *kind, false)
            }
        };
        let ext = match kind {
            Kind::Folder => String::new(),
            Kind::App => "APP".into(),
            Kind::File => preview::ext_upper(&name),
        };
        let (mut name, mut ext) = (name, ext);
        let git = as_repo(&c.path, &mut name, &mut ext, kind);
        // The match was on ".git", which is not the name shown.
        let hl = if git.is_some() { Vec::new() } else { search::to_ranges(&search::highlight_name(&name, q, m)) };
        Hit { path: c.path, name, dir, kind, ext, hl, content, size, copies: Vec::new(), hidden, git }
    }

    /// Empty query: things you opened recently, then recently modified files.
    fn browse(&self, scope: Scope, limit: usize, now: i64, cutoff: i64, recency: bool, t0: Instant) -> SearchResponse {
        let apps = self.apps.read().clone();
        let mut hits: Vec<Hit> = Vec::new();
        let mut seen: FxHashSet<String> = FxHashSet::default();
        let mut total = 0;
        if scope == Scope::App {
            let h = self.history.lock();
            let mut list: Vec<(i32, &App)> = apps.iter().map(|a| (if recency { h.bonus(&a.target, now) } else { 0 }, a)).collect();
            list.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase())));
            total = list.len();
            hits.extend(list.into_iter().take(limit).map(|(_, a)| Hit {
                path: a.target.clone(),
                name: a.name.clone(),
                dir: display_path(&a.dir),
                kind: Kind::App,
                ext: "APP".into(),
                hl: Vec::new(),
                content: false,
                size: 0,
                copies: Vec::new(),
                hidden: false,
                git: None,
            }));
            return SearchResponse { total, hits, dup_sets: 0, micros: t0.elapsed().as_micros() as u64 };
        }
        let idx = self.index.read();
        let mut unknown: Vec<String> = Vec::new();
        if recency {
            let h = self.history.lock();
            for item in h.top(now, 20) {
                let fits = match scope {
                    Scope::All => true,
                    Scope::File => item.kind == Kind::File,
                    Scope::Folder => item.kind == Kind::Folder,
                    Scope::Recent => item.rec.last >= cutoff,
                    Scope::App => false,
                };
                if fits && self.still_there(&item, &idx, &apps, &mut unknown) {
                    seen.insert(lower_key(&item.path));
                    let dir = if item.kind == Kind::App {
                        apps.iter().find(|a| a.target == item.path).map(|a| a.dir.clone()).unwrap_or_default()
                    } else {
                        display_path(parent_of(&item.path))
                    };
                    let ext = match item.kind {
                        Kind::Folder => String::new(),
                        Kind::App => "APP".into(),
                        Kind::File => preview::ext_upper(&item.name),
                    };
                    let (size, hidden) = if item.kind == Kind::App { (0, false) } else { idx.find_path(&item.path).map_or((0, false), |id| size_hidden(idx.meta(id))) };
                    let (mut name, mut ext) = (item.name, ext);
                    let git = as_repo(&item.path, &mut name, &mut ext, item.kind);
                    hits.push(Hit { path: item.path, name, dir, kind: item.kind, ext, hl: Vec::new(), content: false, size, copies: Vec::new(), hidden, git });
                    total += 1;
                }
            }
        }
        let (n, ids) = idx.recent(scope, cutoff, limit);
        total += n;
        for id in ids {
            if hits.len() >= limit {
                break;
            }
            let path = idx.path(id);
            if seen.contains(&lower_key(&path)) {
                total -= 1;
                continue;
            }
            let name = idx.name(id).to_string();
            let kind = idx.meta(id).kind();
            let ext = if kind == Kind::Folder { String::new() } else { preview::ext_upper(&name) };
            let (size, hidden) = size_hidden(idx.meta(id));
            let (mut name, mut ext) = (name, ext);
            let git = as_repo(&path, &mut name, &mut ext, kind);
            hits.push(Hit { dir: display_path(parent_of(&path)), path, name, kind, ext, hl: Vec::new(), content: false, size, copies: Vec::new(), hidden, git });
        }
        drop(idx);
        self.check_exists_later(unknown);
        SearchResponse { total, hits, dup_sets: 0, micros: t0.elapsed().as_micros() as u64 }
    }

    /// Whether a history item can still be shown, without touching the disk: indexed
    /// paths are known; others use the last background check (assumed present until
    /// checked; unknown ones are collected for [`check_exists_later`](Self::check_exists_later)).
    fn still_there(&self, item: &crate::history::Item, idx: &Index, apps: &[App], unknown: &mut Vec<String>) -> bool {
        if item.kind == Kind::App {
            return apps.iter().any(|a| a.target == item.path);
        }
        if idx.find_path(&item.path).is_some() {
            return true;
        }
        match self.exists_cache.lock().get(&item.path) {
            Some(&(there, at)) if at.elapsed() < Duration::from_secs(300) => there,
            cached => {
                unknown.push(item.path.clone());
                cached.is_none_or(|c| c.0)
            }
        }
    }

    fn check_exists_later(&self, paths: Vec<String>) {
        if paths.is_empty() {
            return;
        }
        // Mark as checked now so the next keystrokes don't queue them again.
        {
            let mut c = self.exists_cache.lock();
            if c.len() > 4096 {
                c.clear();
            }
            for p in &paths {
                let prev = c.get(p).is_none_or(|e| e.0);
                c.insert(p.clone(), (prev, Instant::now()));
            }
        }
        let Some(me) = self.me.upgrade() else { return };
        let _ = std::thread::Builder::new().name("seek-exists".into()).spawn(move || {
            for p in paths {
                let there = Path::new(&p).exists();
                me.exists_cache.lock().insert(p, (there, Instant::now()));
            }
        });
    }

    /// Right-hand pane: kind, size, modified and a preview.
    /// The `.git` entry behind a selection (the entry itself, or a folder that holds one) and
    /// the indexed root above it. From the index alone; the lock is released before any read.
    fn repo_of(&self, path: &str, kind: Kind) -> Option<(PathBuf, PathBuf)> {
        if kind == Kind::App {
            return None;
        }
        let dot_git = if rules::is_git(file_name(path)) {
            path.to_string()
        } else if kind == Kind::Folder {
            walk::join(path, ".git")
        } else {
            return None;
        };
        let idx = self.index.read();
        let mut id = idx.find_path(&dot_git)?;
        while !idx.meta(id).is(F_ROOT) {
            id = idx.meta(id).parent;
            if id == NO_PARENT {
                return None;
            }
        }
        Some((PathBuf::from(dot_git), PathBuf::from(idx.path(id))))
    }

    /// Quick Look for a git repository: the `.git` result or the repository's folder.
    /// `None` for everything else.
    pub fn git_view(&self, path: &str, kind: Kind) -> Option<crate::git::View> {
        let (dot_git, root) = self.repo_of(path, kind)?;
        crate::git::view(&dot_git, &root, drives::is_remote(path))
    }

    pub fn details(&self, path: &str, kind: Kind) -> Details {
        if let Some((dot_git, root)) = self.repo_of(path, kind) {
            if let Some(git) = crate::git::brief(&dot_git, &root) {
                self.details_gen.fetch_add(1, Ordering::SeqCst);
                // The `.git` result shows the repository only: Seek never lists what is inside.
                let mut d = if rules::is_git(file_name(path)) {
                    let modified = std::fs::symlink_metadata(path).map_or_else(|_| "—".into(), |m| format::modified(system_time_to_unix(m.modified())));
                    Details { badge: "GIT".into(), kind_label: String::new(), size: "—".into(), modified, preview: preview::Preview::None, stale: false, paper: false, git: None }
                } else {
                    preview::details(path, kind, self.settings.read().preview)
                };
                d.kind_label = "Git repository".into();
                d.git = Some(git);
                return d;
            }
        }
        let gen = self.details_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let with_preview = self.settings.read().preview;
        if !(with_preview && kind == Kind::File && preview::heavy_preview(path)) {
            let d = preview::details(path, kind, with_preview);
            return if with_preview && kind == Kind::File { self.with_thumbnail(d, path, gen) } else { d };
        }
        let _one_at_a_time = self.heavy_preview.lock();
        if self.details_gen.load(Ordering::SeqCst) != gen {
            // The user has moved on while this waited: give kind, size and date only.
            let mut d = preview::details(path, kind, false);
            d.stale = true;
            return d;
        }
        let paper = preview::is_page(path);
        // A PDF: the real first page as Windows draws it, when a thumbnail handler is
        // installed. It looks like the document; extracted text has no layout.
        if paper && search::ext_of(file_name(path)).eq_ignore_ascii_case("pdf") {
            if let Some(page) = self.thumbnail(path) {
                let mut d = preview::details(path, kind, false);
                d.preview = page;
                d.paper = true;
                return d;
            }
        }
        let mut d = preview::details(path, kind, true);
        d.paper = paper && matches!(d.preview, preview::Preview::Text { .. });
        d
    }

    /// Fill an empty preview with the shell's thumbnail, for the file types that
    /// may have one. One helper at a time, and none for a selection already left.
    fn with_thumbnail(&self, mut d: Details, path: &str, gen: u64) -> Details {
        let ext = search::ext_of(file_name(path)).to_ascii_lowercase();
        if d.preview != preview::Preview::None || !crate::thumb::worth_asking(&ext) || self.thumbnailer.read().is_none() {
            return d;
        }
        let _one_at_a_time = self.heavy_preview.lock();
        if self.details_gen.load(Ordering::SeqCst) != gen {
            d.stale = true;
            return d;
        }
        if let Some(picture) = self.thumbnail(path) {
            d.preview = picture;
        }
        d
    }

    /// The shell's thumbnail of a file, from the helper process. The caller holds the
    /// heavy-preview lock, so one helper runs at a time.
    fn thumbnail(&self, path: &str) -> Option<preview::Preview> {
        let thumbnailer = self.thumbnailer.read().clone()?;
        // Online-only: a thumbnail would download the file.
        if walk::cloud_only(Path::new(path)) {
            return None;
        }
        let bmp = thumbnailer(path).filter(|b| crate::thumb::is_thumbnail(b))?;
        use base64::Engine as _;
        Some(preview::Preview::Image { src: format!("data:image/bmp;base64,{}", base64::engine::general_purpose::STANDARD.encode(bmp)) })
    }

    /// Open (or reveal) and remember it for "Rank by recent use".
    pub fn open(&self, path: &str, name: &str, kind: Kind, reveal: bool) -> std::io::Result<()> {
        if reveal {
            actions::reveal(path)?;
        } else {
            actions::open(path)?;
        }
        let snap = {
            let mut h = self.history.lock();
            h.record(path, name, kind, unix_now());
            h.snapshot()
        };
        std::thread::spawn(move || snap.save());
        Ok(())
    }

    /// Why opening `path` should be confirmed first, if it should: it would run a
    /// program that came from somewhere else. `None` when the user switched the
    /// question off. Reads the disk; call it off the UI thread.
    pub fn run_warning(&self, path: &str, kind: Kind) -> Option<&'static str> {
        if kind != Kind::File || !self.settings.read().confirm_run {
            return None;
        }
        actions::run_warning(path)
    }

    pub fn open_with(&self, path: &str) -> std::io::Result<()> {
        actions::open_with(path)
    }

    /// Rename a file or folder in place. The index is updated right away, so the
    /// next search shows the new name without waiting for the file watcher.
    pub fn rename(&self, path: &str, new_name: &str) -> std::io::Result<String> {
        let new = actions::rename(path, new_name)?;
        if new.to_lowercase() == path.to_lowercase() && new != path {
            // Case-only rename: the old spelling still "exists" on Windows and macOS,
            // so drop the entry and add only the new spelling (the old one, checked
            // too, would bring the old name back).
            {
                let mut idx = self.index.write();
                if let Some(id) = idx.find_path(path) {
                    idx.remove(id);
                    idx.bump_version();
                }
            }
            self.after_file_op(&[&new]);
            self.forget(path);
        } else {
            self.after_file_op(&[path, &new]);
        }
        Ok(new)
    }

    /// Move to the Recycle Bin / Trash, then drop it from the index and history.
    pub fn recycle(&self, path: &str) -> std::io::Result<()> {
        actions::recycle(path)?;
        self.after_file_op(&[path]);
        Ok(())
    }

    fn after_file_op(&self, paths: &[&str]) {
        let batch = paths.iter().map(PathBuf::from).collect();
        // The watcher sees the same change too and schedules the content refresh.
        self.apply_changes(batch);
        self.forget(paths[0]);
    }

    fn forget(&self, path: &str) {
        let snap = {
            let mut h = self.history.lock();
            h.forget(path);
            h.snapshot()
        };
        std::thread::spawn(move || snap.save());
    }

    // ───────────────────────────── background ─────────────────────────────

    fn apps_loop(self: Arc<Self>) {
        loop {
            let fast = apps::discover_fast();
            *self.apps.write() = Arc::new(fast.clone());
            self.set_status(|s| s.apps = fast.len());
            let slow = apps::discover_slow(&fast);
            if !slow.is_empty() {
                let mut all = fast;
                all.extend(slow);
                all.sort_by_key(|a| a.name.to_lowercase());
                let n = all.len();
                *self.apps.write() = Arc::new(all);
                self.set_status(|s| s.apps = n);
            }
            for _ in 0..(30 * 60 / 5) {
                std::thread::sleep(Duration::from_secs(5));
                if self.stopping.load(Ordering::Relaxed) {
                    return;
                }
            }
        }
    }

    fn make_watcher(&self, roots: &[String]) -> Option<notify::RecommendedWatcher> {
        let tx = self.tx.clone();
        let mut w = notify::recommended_watcher(move |res: notify::Result<notify::Event>| match res {
            Ok(ev) if ev.need_rescan() => {
                let _ = tx.send(Cmd::Rescan(true, Net::Keep));
            }
            Ok(mut ev) if !matches!(ev.kind, notify::EventKind::Access(_)) => {
                // Every git command writes below `.git`. Those paths are never indexed, so
                // drop them here, before they wake the indexer.
                ev.paths.retain(|p| !rules::inside_git(p));
                if !ev.paths.is_empty() {
                    let _ = tx.send(Cmd::Paths(ev.paths));
                }
            }
            Ok(_) => {}
            Err(e) => log::warn!("watcher: {e}"),
        })
        .ok()?;
        let mut any = false;
        // Not network shares: a recursive watch there is an open change request on the
        // file server per client. Shares are listed again weekly instead.
        for r in roots.iter().filter(|r| !drives::is_remote(r)) {
            match w.watch(Path::new(r), RecursiveMode::Recursive) {
                Ok(()) => any = true,
                Err(e) => log::warn!("cannot watch {r}: {e}"),
            }
        }
        any.then_some(w)
    }

    fn indexer_loop(self: &Arc<Self>, rx: &Receiver<Cmd>) {
        let mut watcher: Option<notify::RecommendedWatcher> = None;
        // Some((full, network shares)) when a scan is due.
        let mut need_scan: Option<(bool, Net)> = Some((true, Net::Keep));
        let merge = |cur: Option<(bool, Net)>, full: bool, net: Net| Some(cur.map_or((full, net), |(f, n)| (f || full, n.max(net))));
        // First check for due network shares a random while after start-up, not at login.
        let mut next_net_check = Instant::now() + Duration::from_secs(600 + jitter(3600) as u64);
        let mut pending: FxHashSet<PathBuf> = FxHashSet::default();
        let mut first_pending = Instant::now();
        let mut last_event = Instant::now();
        let mut dirty = false;
        let mut meta_dirty = false;
        let mut last_save = Instant::now();
        let mut last_compact_check = Instant::now();
        let mut last_content_build: Option<Instant> = None;
        // Drives are probed on their own thread: a disconnected network drive can
        // block for seconds, and this thread must keep applying file changes.
        let mut drives_seen = drives::external_roots();
        let drives_rx = self.watch_drives(drives_seen.clone());
        // Set when the watcher saw a document added or changed; the content index is refreshed once things settle.
        let mut docs_changed_at: Option<Instant> = None;

        loop {
            if let (Some((full, net)), false) = (need_scan, self.stopping.load(Ordering::Relaxed)) {
                need_scan = None;
                // Say so before resolving the roots: probing a disconnected network drive
                // can take many seconds, and the switch must not look like it did nothing.
                self.set_status(|s| {
                    s.scanning = true;
                    s.scanned = 0;
                });
                let settings = self.settings();
                let roots = resolve_roots(&settings);
                // Watch first so nothing that changes during the scan is missed.
                drop(watcher.take());
                watcher = self.make_watcher(&roots);
                let watching = watcher.is_some();
                let drives = external_only(&settings, &roots);
                self.set_status(|s| {
                    s.watching = watching;
                    s.roots = roots.iter().map(|r| display_path(r)).collect();
                    s.drives = drives;
                });
                if !self.full_scan(&settings, &roots, full, net) {
                    // Stopped by shutdown, or replaced by a newer request that is already
                    // queued and is picked up next.
                    continue;
                }
                self.save_index();
                dirty = false;
                meta_dirty = false;
                last_save = Instant::now();
                docs_changed_at = None;
                self.spawn_content_build();
            }

            let timeout = if pending.is_empty() { Duration::from_secs(5) } else { Duration::from_millis(100) };
            match rx.recv_timeout(timeout) {
                Ok(Cmd::Paths(ps)) => {
                    if pending.is_empty() {
                        first_pending = Instant::now();
                    }
                    pending.extend(ps);
                    last_event = Instant::now();
                }
                Ok(Cmd::Rescan(full, net)) => need_scan = merge(need_scan, full, net),
                Ok(Cmd::Content) => self.spawn_content_build(),
                Ok(Cmd::Shutdown(ack)) => {
                    if dirty || meta_dirty {
                        self.save_index();
                    }
                    let _ = ack.send(());
                    return;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }

            if !pending.is_empty() && (last_event.elapsed() >= Duration::from_millis(250) || first_pending.elapsed() >= Duration::from_secs(2)) {
                let batch = std::mem::take(&mut pending);
                let applied = self.apply_changes(batch);
                dirty |= applied.structure;
                meta_dirty |= applied.meta;
                if applied.docs {
                    docs_changed_at = Some(Instant::now());
                }
            }
            // Documents: wait until edits settle, and rebuild at most every few minutes
            // (someone saving source files all day must not cause constant rebuilds).
            if docs_changed_at.is_some_and(|t| t.elapsed() >= CONTENT_REFRESH_DELAY)
                && last_content_build.is_none_or(|t| t.elapsed() >= CONTENT_MIN_INTERVAL)
                && !self.status.lock().content_building
            {
                docs_changed_at = None;
                if self.settings.read().index.contents {
                    last_content_build = Some(Instant::now());
                    self.spawn_content_build();
                }
            }
            // Save new/removed entries within 2 minutes; times and sizes alone only
            // every half hour (a growing log file would otherwise rewrite the whole
            // index every 2 minutes, all day).
            if (dirty && last_save.elapsed() >= Duration::from_secs(120)) || (meta_dirty && last_save.elapsed() >= Duration::from_secs(1800)) {
                self.save_index();
                dirty = false;
                meta_dirty = false;
                last_save = Instant::now();
            }
            if let Ok(now) = drives_rx.try_recv() {
                if now != drives_seen {
                    drives_seen = now;
                    // New roots are walked in full, the rest only where folders changed.
                    // Network shares that come and go (VPN) keep what the index has.
                    need_scan = merge(need_scan, false, Net::Keep);
                }
            }
            if Instant::now() >= next_net_check {
                next_net_check = Instant::now() + NET_CHECK;
                let fp = self.settings.read().index_fingerprint();
                let now = unix_now();
                let due = {
                    let net = self.net_scans.lock();
                    self.index.read().root_names().any(|r| drives::is_remote(r) && net.due(r, fp, now))
                };
                if due {
                    need_scan = merge(need_scan, false, Net::Due);
                }
            }
            if last_compact_check.elapsed() >= Duration::from_secs(10) {
                last_compact_check = Instant::now();
                let due = {
                    let idx = self.index.read();
                    idx.deleted() > 50_000 && idx.deleted() > idx.len() / 4
                };
                if due {
                    self.compact();
                }
            }
        }
    }

    /// After the indexer gave up: answer only shutdown until a re-index is asked for.
    /// Returns true to start the indexer again, false to stop.
    fn wait_for_rescan(&self, rx: &Receiver<Cmd>) -> bool {
        loop {
            match rx.recv() {
                Ok(Cmd::Rescan(..)) => return !self.stopping.load(Ordering::Relaxed),
                Ok(Cmd::Shutdown(ack)) => {
                    let _ = ack.send(());
                    return false;
                }
                Ok(Cmd::Paths(_) | Cmd::Content) => {}
                Err(_) => return false,
            }
        }
    }

    fn save_index(&self) {
        let fp = self.settings.read().index_fingerprint();
        if let Err(e) = persist::save_index(&self.index_cache(), &self.index.read(), fp) {
            log::warn!("could not save index cache: {e}");
        }
    }

    /// Sends the list of external drives whenever it may have changed (every 10 s).
    fn watch_drives(&self, mut seen: Vec<String>) -> Receiver<Vec<String>> {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let me = self.me.clone();
        let _ = std::thread::Builder::new().name("seek-drives".into()).spawn(move || loop {
            for _ in 0..10 {
                std::thread::sleep(Duration::from_secs(1));
                match me.upgrade() {
                    Some(e) if !e.stopping.load(Ordering::Relaxed) => {}
                    _ => return,
                }
            }
            let Some(e) = me.upgrade() else { return };
            if !e.settings.read().index.external {
                continue;
            }
            drop(e);
            let now = drives::external_roots();
            if now != seen {
                seen = now.clone();
                if tx.try_send(now).is_err() && tx.is_empty() {
                    return; // receiver gone
                }
            }
        });
        rx
    }

    /// Returns false if stopped by shutdown (the old index is kept).
    fn full_scan(&self, s: &Settings, roots: &[String], full: bool, net: Net) -> bool {
        // Clear first, then check: a shutdown sets `stopping` before `scan_cancel`, so it
        // is either seen here or cancels this scan.
        self.scan_cancel.store(false, Ordering::SeqCst);
        if self.stopping.load(Ordering::SeqCst) {
            self.set_status(|st| st.scanning = false);
            return false;
        }
        let t0 = Instant::now();
        let started = unix_now();
        let fp = s.index_fingerprint();
        let last_start = self.scan_started.load(Ordering::SeqCst);
        // Quick only when the index came from a scan in this session with the same settings.
        let prior = (!full && last_start != 0 && self.scan_fingerprint.load(Ordering::SeqCst) == fp && !self.index.read().is_empty())
            .then(|| walk::Prior::new(&self.index.read(), last_start));
        let quick = prior.is_some();
        // Network shares: take them from the index unless they are due (or never listed
        // with these settings). Shares that are offline (VPN off) are kept as well.
        let mut net_scans = self.net_scans.lock().clone();
        let now = unix_now();
        let index_has = |r: &str| self.index.read().root_names().any(|x| x == r);
        let keep = |r: &str| match net {
            Net::Keep => net_scans.known(r, fp),
            Net::Due => !net_scans.due(r, fp, now),
            Net::All => false,
        };
        let mut plan: Vec<(String, bool)> = roots.iter().map(|r| (r.clone(), drives::is_remote(r) && keep(r) && index_has(r))).collect();
        let offline: Vec<String> = self
            .index
            .read()
            .root_names()
            .filter(|r| !roots.iter().any(|x| x == r) && drives::is_remote(r) && net_scans.known(r, fp) && root_allowed(s, r))
            .map(str::to_string)
            .collect();
        plan.extend(offline.into_iter().map(|r| (r, true)));
        // Shares to take from the index, and shares that may fall back to it below.
        let kept = plan.iter().any(|(r, k)| *k || (drives::is_remote(r) && index_has(r))).then(|| match &prior {
            Some(_) => None,
            None => Some(walk::Prior::new(&self.index.read(), 0)),
        });
        let kept: Option<&walk::Prior> = match &kept {
            Some(Some(p)) => Some(p),
            Some(None) => prior.as_ref(),
            None => None,
        };
        let rules = Rules::new(&s.index.skip, s.index.hidden);
        let progress = AtomicUsize::new(0);
        let cancel = &self.scan_cancel;
        let done = AtomicBool::new(false);
        // Ends the progress thread even if the walk panics (else the scope would wait forever).
        struct Done<'a>(&'a AtomicBool);
        impl Drop for Done<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        self.set_status(|st| st.scanning = true);
        let had_index = !self.index.read().is_empty();
        let fell_back = Mutex::new(Vec::<String>::new());
        let nodes: Vec<(String, i64, walk::Node)> = std::thread::scope(|sc| {
            sc.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(250));
                    let n = progress.load(Ordering::Relaxed);
                    self.set_status(|st| {
                        st.scanned = n;
                        if !had_index {
                            st.indexed = n;
                        }
                    });
                }
            });
            let _done = Done(&done);
            let ctx = walk::WalkCtx { rules: &rules, progress: &progress, cancel };
            let out = self.index_pool.install(|| {
                plan.par_iter()
                    .map(|(r, keep)| {
                        if let Some((p, id)) = kept.filter(|_| *keep).and_then(|p| Some((p, p.root(r)?))) {
                            return (r.clone(), p.mtime(id), walk::from_prior(id, &ctx, p));
                        }
                        let mtime = std::fs::metadata(r).map(|m| system_time_to_unix(m.modified())).unwrap_or(0);
                        let node = match &prior {
                            Some(p) if walk::dir_mtime_reliable(r) => walk::walk_quick(r, p.root(r), &ctx, p),
                            _ => walk::walk(r, &ctx),
                        };
                        // A share that answers but lists nothing (VPN dropping, access denied)
                        // keeps its previous listing instead of vanishing from search.
                        if node.entries.is_empty() && drives::is_remote(r) {
                            if let Some((p, id)) = kept.and_then(|p| Some((p, p.root(r)?))) {
                                fell_back.lock().push(r.clone());
                                return (r.clone(), p.mtime(id), walk::from_prior(id, &ctx, p));
                            }
                        }
                        (r.clone(), node.mtime.unwrap_or(mtime), node)
                    })
                    .collect()
            });
            out
        });
        if cancel.load(Ordering::SeqCst) {
            self.set_status(|st| st.scanning = false);
            return false;
        }
        // Network shares that were listed now (and could be: an unreachable share
        // lists nothing, and is tried again at the next scan).
        let fell_back = fell_back.into_inner();
        let listed: Vec<&str> = plan
            .iter()
            .zip(&nodes)
            .filter(|((r, keep), (_, _, node))| !keep && drives::is_remote(r) && !node.entries.is_empty() && !fell_back.contains(r))
            .map(|((r, _), _)| r.as_str())
            .collect();
        if !listed.is_empty() {
            for r in &listed {
                net_scans.record(r, fp, started);
            }
            log::info!("listed network shares: {}", listed.join(", "));
            net_scans.save(&self.index_dir().join(NET_FILE));
            *self.net_scans.lock() = net_scans;
        }
        let (n, bytes) = nodes.iter().fold((roots.len(), roots.iter().map(|r| r.len()).sum::<usize>()), |(n, b), (_, _, node)| {
            let (a, c) = walk::count(node);
            (n + a, b + c)
        });
        let mut idx = Index::with_capacity(n, bytes);
        for (r, mtime, node) in nodes {
            let rid = idx.push(&r, NO_PARENT, Kind::Folder, mtime, false, true);
            walk::flatten(node, rid, &mut idx);
        }
        idx.finish();
        idx.build_lookup();
        {
            let mut cur = self.index.write();
            idx.version = cur.version + 1;
            *cur = idx;
        }
        drop(prior);
        self.scan_started.store(started, Ordering::SeqCst);
        self.scan_fingerprint.store(fp, Ordering::SeqCst);
        *self.last.lock() = None;
        let ms = t0.elapsed().as_millis() as u64;
        log::info!("indexed {n} entries in {ms} ms ({})", if quick { "quick" } else { "full" });
        self.set_status(|st| {
            st.scanning = false;
            st.last_scan_ms = ms;
            st.last_scan_quick = quick;
        });
        self.refresh_counts();
        true
    }

    /// Re-check changed paths against the filesystem. Ids are always looked up
    /// again under the write lock: a full scan may have swapped the index in between
    /// (this also runs on the UI thread after rename/recycle).
    fn apply_changes(&self, batch: FxHashSet<PathBuf>) -> Applied {
        let s = self.settings();
        let rules = Rules::new(&s.index.skip, s.index.hidden);
        // Not below `.git`, however the path got here (watcher, rename, recycle).
        let mut paths: Vec<String> = batch.into_iter().filter(|p| !rules::inside_git(p)).map(|p| settings::normalize(&p).to_string_lossy().into_owned()).collect();
        paths.sort_by_key(|p| p.matches(['/', '\\']).count()); // parents before children
        paths.dedup();
        let mut out = Applied::default();
        let recent_cutoff = format::start_of_yesterday();
        // Lowest deleted folder per index version; swept once at the end.
        let mut sweep: Option<(u64, u32)> = None;
        let sweep_now = |idx: &mut Index, sweep: &mut Option<(u64, u32)>| {
            if let Some((v, from)) = sweep.take() {
                if v == idx.version() || idx.version() > v {
                    idx.sweep_deleted(from.min(idx.len() as u32));
                }
            }
        };
        for p in paths {
            let md = std::fs::symlink_metadata(&p).ok();
            let mut idx = self.index.write();
            let existing = idx.find_path(&p);
            match (md, existing) {
                (None, Some(id)) => {
                    if !idx.meta(id).is(F_ROOT) {
                        if let Some(folder) = idx.remove_deferred(id) {
                            sweep = Some((idx.version(), sweep.map_or(folder, |(_, f)| f.min(folder))));
                        }
                        idx.bump_version();
                        out.structure = true;
                    }
                }
                (Some(md), Some(id)) => {
                    let was_dir = idx.meta(id).kind() == Kind::Folder;
                    if was_dir == md.is_dir() {
                        let mtime = system_time_to_unix(md.modified());
                        let size = if was_dir { 0 } else { md.len() };
                        let old = *idx.meta(id);
                        if old.mtime != mtime || old.size != size {
                            if !was_dir && old.mtime != mtime && is_doc(file_name(&p)) {
                                out.docs = true;
                            }
                            idx.set_mtime(id, mtime);
                            idx.set_size(id, size);
                            out.meta = true;
                            // Only "Recent" depends on mtime: a file that just became
                            // recent must not be missed by a refined search.
                            if old.mtime < recent_cutoff && mtime >= recent_cutoff {
                                idx.bump_version();
                                out.structure = true;
                            }
                        }
                    } else {
                        if let Some(folder) = idx.remove_deferred(id) {
                            sweep = Some((idx.version(), sweep.map_or(folder, |(_, f)| f.min(folder))));
                        }
                        sweep_now(&mut idx, &mut sweep);
                        idx.bump_version();
                        drop(idx);
                        out.docs |= self.add_path(&p, &md, &rules) && (md.is_dir() || is_doc(file_name(&p)));
                        out.structure = true;
                    }
                }
                (Some(md), None) => {
                    sweep_now(&mut idx, &mut sweep);
                    drop(idx);
                    if self.add_path(&p, &md, &rules) {
                        out.structure = true;
                        // A new folder may contain documents too.
                        out.docs |= md.is_dir() || is_doc(file_name(&p));
                    }
                }
                (None, None) => {}
            }
        }
        if sweep.is_some() {
            sweep_now(&mut self.index.write(), &mut sweep);
        }
        if out.structure {
            *self.last.lock() = None;
        }
        if out.structure || out.meta {
            self.refresh_counts();
        }
        out
    }

    fn add_path(&self, p: &str, md: &std::fs::Metadata, rules: &Rules) -> bool {
        let name = file_name(p).to_string();
        if self.index.read().find_path(parent_of(p)).is_none() {
            return false;
        }
        let hidden = walk::path_is_hidden(p, &name);
        let is_dir = md.is_dir();
        if rules.skip_name(&name, hidden) || (is_dir && rules.skip_dir_path(p)) {
            return false;
        }
        let node = if is_dir && !md.file_type().is_symlink() {
            let (progress, cancel) = (AtomicUsize::new(0), AtomicBool::new(false));
            let ctx = walk::WalkCtx { rules, progress: &progress, cancel: &cancel };
            Some(self.index_pool.install(|| walk::walk(p, &ctx)))
        } else {
            None
        };
        let mut idx = self.index.write();
        // Look the parent up again: the index may have been replaced meanwhile.
        let Some(parent) = idx.find_path(parent_of(p)) else { return false };
        if idx.find_path(p).is_some() {
            return false;
        }
        let kind = if is_dir { Kind::Folder } else { Kind::File };
        let id = idx.push_sized(&name, parent, kind, system_time_to_unix(md.modified()), if is_dir { 0 } else { md.len() }, hidden, false);
        if let Some(node) = node {
            // On the index pool's large stacks: very deep trees recurse deeply.
            let idx = &mut *idx;
            self.index_pool.install(|| walk::flatten(node, id, idx));
        }
        idx.bump_version();
        true
    }

    /// Drop deleted entries in memory (no rescan).
    fn compact(&self) {
        let fresh = {
            let idx = self.index.read();
            let mut c = idx.compacted();
            c.build_lookup();
            c.version = idx.version() + 1;
            c
        };
        {
            let mut cur = self.index.write();
            if cur.version() + 1 != fresh.version {
                return; // changed meanwhile; try again next time
            }
            *cur = fresh;
        }
        *self.last.lock() = None;
        self.refresh_counts();
    }

    fn spawn_content_build(self: &Arc<Self>) {
        if !self.settings.read().index.contents {
            // Stop any build still running, or it would install its result anyway.
            self.content_cancel.lock().store(true, Ordering::SeqCst);
            *self.content.write() = None;
            self.set_status(|s| (s.content_building, s.content_left_out) = (false, 0));
            self.refresh_counts();
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut cur = self.content_cancel.lock();
            cur.store(true, Ordering::SeqCst);
            *cur = cancel.clone();
        }
        let skip: FxHashSet<(String, i64)> = content::read_doc_list(&self.index_dir().join(SKIP_DOCS_FILE)).unwrap_or_default().into_iter().map(|d| (d.path, d.mtime)).collect();
        let (files, left_out) = {
            let idx = self.index.read();
            // Never read documents on network shares: every client would pull every
            // document from the file server. Their names are still indexed.
            let remote: Vec<String> = idx.root_names().filter(|r| drives::is_remote(r)).map(str::to_string).collect();
            let mut files = Vec::new();
            let left_out = content::newest_docs(
                (0..idx.len() as u32).filter(|&id| {
                    let m = idx.meta(id);
                    m.kind() == Kind::File && m.flags & (F_DELETED | F_ROOT) == 0 && is_doc(idx.name(id))
                }),
                |id| idx.meta(id).mtime,
                |id| {
                    let path = idx.path(id);
                    let mtime = idx.meta(id).mtime;
                    if !content::secret(&path) && !remote.iter().any(|r| settings::starts_with_path(&path, r)) && !skip.contains(&(path.clone(), mtime)) {
                        files.push(Doc { path, mtime });
                    }
                },
            );
            (files, left_out)
        };
        self.set_status(|s| s.content_left_out = left_out);
        let me = self.clone();
        let cache = self.content_cache();
        let dir = self.index_dir();
        // A name no earlier file has: the one in use is mapped and can't be written over.
        let number = content_index_files(&dir).last().map_or(0, |(n, _)| n + 1).max(unix_now().max(0) as u64);
        let out = dir.join(format!("{CONTENT_INDEX_PREFIX}{number}.{CONTENT_INDEX_EXT}"));
        let worker = self.content_worker.read().clone();
        std::thread::Builder::new()
            .name("seek-content".into())
            .spawn(move || {
                me.set_status(|s| s.content_building = true);
                let t = Instant::now();
                let built = match worker {
                    // Separate process: its memory is gone when it exits.
                    Some(run) => {
                        let list = out.with_extension("list");
                        let ok = content::write_doc_list(&files, &list).is_ok() && {
                            drop(files);
                            run(&list, &cache, &out, &cancel)
                        };
                        let log = content::reading_log(&list);
                        if !ok && !cancel.load(Ordering::SeqCst) {
                            skip_unfinished(&list, &log, &dir.join(SKIP_DOCS_FILE));
                        }
                        let _ = std::fs::remove_file(&list);
                        let _ = std::fs::remove_file(&log);
                        let loaded = if ok && !cancel.load(Ordering::SeqCst) { ContentIndex::load(&out) } else { None };
                        if loaded.is_some() {
                            loaded
                        } else {
                            let _ = std::fs::remove_file(&out);
                            if !cancel.load(Ordering::SeqCst) {
                                log::error!("the document reader process failed; keeping the previous document index");
                            }
                            None
                        }
                    }
                    None => {
                        let progress = AtomicUsize::new(0);
                        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| content::build_index(files, &cache, &cancel, &progress)));
                        built.unwrap_or_else(|_| {
                            log::error!("building the document index failed; search inside documents is off until the next rescan");
                            None
                        })
                    }
                };
                if let Some(ci) = built {
                    log::info!("content index: {} documents in {:?}", ci.len(), t.elapsed());
                    // Hold the lock while checking, so a cancel can't slip in between.
                    let installed = {
                        let mut slot = me.content.write();
                        if cancel.load(Ordering::SeqCst) {
                            drop(ci); // unmapped, so its file can be deleted below
                            false
                        } else {
                            *slot = Some(Arc::new(ci));
                            true
                        }
                    };
                    // After the lock: deleting files is disk work. A cancelled build's
                    // file goes too; whatever is installed has another name.
                    if out.is_file() {
                        if installed {
                            drop_old_content_indexes(&dir, Some(&out));
                        } else {
                            let _ = std::fs::remove_file(&out);
                        }
                    }
                }
                if !cancel.load(Ordering::SeqCst) {
                    me.set_status(|s| s.content_building = false);
                }
                me.refresh_counts();
            })
            .expect("content thread");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_for(e: &Engine, f: impl Fn(&Status) -> bool) {
        let t = Instant::now();
        while !f(&e.status()) {
            assert!(t.elapsed() < Duration::from_secs(20), "timed out: {:?}", e.status());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn external_drives_off_by_default_and_reported_apart() {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = Settings::default();
        assert!(!s.index.external, "only the chosen locations by default");
        s.index.roots = vec![tmp.path().to_string_lossy().into()];
        let own = resolve_roots(&s);
        assert!(external_only(&s, &own).is_empty());
        s.index.external = true;
        let mut roots = own.clone();
        roots.push("/somewhere/else".into());
        assert_eq!(external_only(&s, &roots), vec!["/somewhere/else".to_string()]);
    }

    #[test]
    fn secrets_stay_out_of_the_document_index_and_policy_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let docs = tmp.path().join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(docs.join("notes.md"), "quetzal meeting notes").unwrap();
        std::fs::write(docs.join("passwords.txt"), "quetzal hunter2secret").unwrap();
        std::fs::write(docs.join("prod.env"), "API_KEY=quetzal").unwrap();
        let paths = Paths::in_dirs(&tmp.path().join("cfg"), &tmp.path().join("cache"));
        let mut s = Settings::default();
        s.index.roots = vec![docs.to_string_lossy().into()];
        s.confirm_run = false;
        s.save(&paths.settings_file).unwrap();
        std::fs::write(&paths.policy_file, "confirm_run = true\n[index]\nskip = [\"Finance\"]\n").unwrap();

        let e = Engine::new(paths);
        e.start();
        wait_for(&e, |s| !s.scanning && s.indexed >= 3 && s.content_docs >= 1 && !s.content_building);
        let r = e.search("quetzal", Scope::File, 10).unwrap();
        let read: Vec<&str> = r.hits.iter().filter(|h| h.content).map(|h| h.name.as_str()).collect();
        assert_eq!(read, vec!["notes.md"], "the password files are not read");
        assert_eq!(e.status().content_docs, 1);
        assert!(e.search("passwords", Scope::All, 10).unwrap().hits.iter().any(|h| h.name == "passwords.txt"), "still found by name");

        // The policy beats settings.toml at start and the Settings window later.
        assert!(e.settings().confirm_run);
        let mut mine = e.settings();
        mine.confirm_run = false;
        mine.index.skip.retain(|r| r != "Finance");
        let saved = e.update_settings(mine).unwrap();
        assert!(saved.confirm_run && saved.index.skip.iter().any(|r| r == "Finance"));
        assert_eq!(e.policy().locked(), vec!["confirm_run"]);
    }

    #[test]
    fn shell_thumbnails_fill_empty_previews_only() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::in_dirs(&tmp.path().join("cfg"), &tmp.path().join("cache"));
        let e = Engine::new(paths);
        let file = |name: &str, bytes: &[u8]| {
            let p = tmp.path().join(name);
            std::fs::write(&p, bytes).unwrap();
            p.to_string_lossy().into_owned()
        };
        let (photo, notes, tool, fake) = (file("photo.HEIC", b"\0\0\0 ftypheic"), file("notes.txt", b"hello"), file("tool.exe", b"MZ\0\0"), file("fake.psd", b"\0\x01\x02"));
        let picture = |d: &Details| matches!(&d.preview, preview::Preview::Image { src } if src.starts_with("data:image/bmp;base64,"));
        assert!(!picture(&e.details(&photo, Kind::File)), "no helper: no picture");

        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        e.set_thumbnailer(Arc::new(move |p: &str| {
            log.lock().push(file_name(p).to_string());
            // A helper that answers with something that is not a thumbnail.
            if p.ends_with("fake.psd") {
                return Some(b"<svg onload=alert(1)>".to_vec());
            }
            crate::thumb::bmp(2, 2, &[9u8; 16])
        }));
        assert!(picture(&e.details(&photo, Kind::File)));
        assert!(matches!(e.details(&notes, Kind::File).preview, preview::Preview::Text { .. }), "Seek's own preview stays");
        assert_eq!(e.details(&tool, Kind::File).preview, preview::Preview::None);
        assert_eq!(e.details(&fake, Kind::File).preview, preview::Preview::None, "anything but a small bitmap is dropped");
        assert_eq!(*asked.lock(), vec!["photo.HEIC", "fake.psd"], "only asked where a thumbnail is likely");

        // A PDF shows its real first page when the helper has one, as a sheet of paper.
        let pdf = file("letter.pdf", &content::tests::make_pdf(&["Dear reader, the okapi report is attached."]));
        let d = e.details(&pdf, Kind::File);
        assert!(picture(&d) && d.paper);
        // No thumbnail (no handler installed, or rubbish from the helper): the text, still as paper.
        for answer in [None, Some(b"not a bitmap".to_vec())] {
            e.set_thumbnailer(Arc::new(move |_: &str| answer.clone()));
            let d = e.details(&pdf, Kind::File);
            assert!(matches!(&d.preview, preview::Preview::Text { text } if text.contains("okapi")) && d.paper, "{d:?}");
        }
        // Plain text is not a page, and a damaged PDF has nothing to draw.
        assert!(!e.details(&notes, Kind::File).paper);
        let broken = e.details(&file("broken.pdf", b"%PDF-1.4 nothing"), Kind::File);
        assert!(broken.preview == preview::Preview::None && !broken.paper);
        assert!(preview::is_page("a.DOCX") && preview::is_page("a.rtf") && !preview::is_page("a.xlsx") && !preview::is_page("a.pptx") && !preview::is_page("a.md"));
    }

    #[test]
    fn document_index_files_replace_each_other() {
        let tmp = tempfile::tempdir().unwrap();
        let docs = tmp.path().join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(docs.join("one.md"), "okapi first").unwrap();
        let paths = Paths::in_dirs(&tmp.path().join("cfg"), &tmp.path().join("cache"));
        let mut s = Settings::default();
        s.index.roots = vec![docs.to_string_lossy().into()];
        s.save(&paths.settings_file).unwrap();
        let cache_dir = tmp.path().join("cache");
        let files = || content_index_files(&cache_dir).into_iter().map(|(_, p)| p).collect::<Vec<_>>();
        let worker: Arc<ContentWorker> = Arc::new(|list: &Path, cache: &Path, out: &Path, _: &AtomicBool| content::run_worker(list, cache, out));
        let finds = |e: &Engine, word: &str| e.search(word, Scope::File, 10).unwrap().hits.iter().filter(|h| h.content).map(|h| h.name.clone()).collect::<Vec<_>>();

        let e = Engine::new(paths.clone());
        e.set_content_worker(worker.clone());
        e.start();
        wait_for(&e, |s| !s.scanning && s.content_docs == 1 && !s.content_building);
        let first = files();
        assert_eq!(first.len(), 1, "{first:?}");
        assert_eq!(finds(&e, "okapi"), vec!["one.md"]);

        // A second build writes a new file and removes the one before it.
        std::fs::write(docs.join("two.md"), "okapi second").unwrap();
        e.request_rescan(true);
        wait_for(&e, |s| !s.scanning && s.content_docs == 2 && !s.content_building);
        let t = Instant::now();
        while files().len() != 1 && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let second = files();
        assert_eq!(second.len(), 1, "{second:?}");
        assert_ne!(first, second);
        e.shutdown();
        drop(e);

        // The next start finds it among leftovers: an old-format file, a newer file
        // that is damaged, a half-written one.
        std::fs::write(cache_dir.join(OLD_CONTENT_INDEX_FILE), b"old").unwrap();
        std::fs::write(cache_dir.join("content-99999999999999.idx"), b"SEEKCIX\0 damaged").unwrap();
        std::fs::write(cache_dir.join("content-5.idx.tmp"), b"half").unwrap();
        std::fs::write(cache_dir.join("content-5.list"), b"1\t/x").unwrap();
        let e = Engine::new(paths);
        e.start();
        assert_eq!(e.status().content_docs, 2, "searchable right away, before anything is read again");
        let mut left: Vec<String> = std::fs::read_dir(&cache_dir)
            .unwrap()
            .flatten()
            .map(|f| f.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("content") && n != CONTENT_FILE)
            .collect();
        left.sort();
        assert_eq!(left, vec![second[0].file_name().unwrap().to_string_lossy().into_owned()]);
        e.shutdown();
    }

    #[test]
    fn documents_the_reader_died_on_are_skipped() {
        let d = tempfile::tempdir().unwrap();
        let (list, skip) = (d.path().join("c.list"), d.path().join(SKIP_DOCS_FILE));
        let docs = vec![Doc { path: "/a.pdf".into(), mtime: 1 }, Doc { path: "/b.pdf".into(), mtime: 2 }, Doc { path: "/c.pdf".into(), mtime: 3 }];
        content::write_doc_list(&docs, &list).unwrap();
        let log = content::reading_log(&list);
        // a.pdf finished, b.pdf was open when the process died, c.pdf never started.
        std::fs::write(&log, "+/a.pdf\n+/b.pdf\n-/a.pdf\n").unwrap();
        assert_eq!(content::unfinished(&log), vec!["/b.pdf".to_string()]);
        skip_unfinished(&list, &log, &skip);
        let skipped = content::read_doc_list(&skip).unwrap();
        assert_eq!(skipped.iter().map(|d| (d.path.as_str(), d.mtime)).collect::<Vec<_>>(), vec![("/b.pdf", 2)]);
    }

    #[test]
    fn network_shares_by_name_only_and_not_rescanned_until_due() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap(); // macOS: roots are canonical, /var is /private/var
        let (local, share) = (base.join("local"), base.join("share"));
        std::fs::create_dir_all(&local).unwrap();
        std::fs::create_dir_all(share.join("Projects")).unwrap();
        std::fs::write(local.join("mine.md"), "zanzibar local notes").unwrap();
        std::fs::write(share.join("Projects/theirs.md"), "zanzibar server notes").unwrap();
        let share_s = share.to_string_lossy().into_owned();
        drives::test_remote::add(&share_s);
        let paths = Paths::in_dirs(&tmp.path().join("cfg"), &tmp.path().join("cache"));
        let mut s = Settings::default();
        s.index.roots = vec![local.to_string_lossy().into(), share_s.clone()];
        s.save(&paths.settings_file).unwrap();

        let e = Engine::new(paths.clone());
        e.start();
        wait_for(&e, |s| !s.scanning && s.indexed >= 3 && s.content_docs >= 1 && !s.content_building);
        // Names on the share are found; its documents are not read.
        let r = e.search("theirs", Scope::All, 10).unwrap();
        assert!(r.hits.iter().any(|h| h.name == "theirs.md"), "{:?}", r.hits);
        let r = e.search("zanzibar", Scope::File, 10).unwrap();
        let read: Vec<&str> = r.hits.iter().filter(|h| h.content).map(|h| h.name.as_str()).collect();
        assert_eq!(read, vec!["mine.md"]);
        assert_eq!(e.status().content_docs, 1);
        let net = NetScans::load(&e.index_dir().join(NET_FILE));
        assert!(net.known(&share_s, s.index_fingerprint()), "share listing recorded");

        // A new file on the share: no watcher there, and a quick re-index keeps the
        // share as it was (as does a drive or VPN coming back).
        std::fs::write(share.join("Projects/later.txt"), "x").unwrap();
        std::fs::write(local.join("local-later.txt"), "x").unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        e.request_rescan(false);
        std::thread::sleep(Duration::from_millis(300));
        wait_for(&e, |s| !s.scanning);
        let found = |q: &str| e.search(q, Scope::All, 10).unwrap().hits.iter().any(|h| h.name.starts_with(q));
        assert!(found("local-later"));
        assert!(!found("later"), "share not listed again before it is due");
        // Offline (VPN off): what the index has from the share stays searchable.
        let away = tmp.path().join("share-away");
        std::fs::rename(&share, &away).unwrap();
        e.request_rescan(false);
        std::thread::sleep(Duration::from_millis(300));
        wait_for(&e, |s| !s.scanning);
        assert!(found("theirs"), "offline share kept");
        // Also by "Full re-index", the button pressed when something looks wrong.
        e.request_rescan(true);
        std::thread::sleep(Duration::from_millis(300));
        wait_for(&e, |s| !s.scanning);
        assert!(found("theirs"), "offline share kept by a full re-index");
        std::fs::rename(&away, &share).unwrap();
        // Reachable but not listable (access denied): the previous listing stays.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&share, std::fs::Permissions::from_mode(0o000)).unwrap();
            e.request_rescan(true);
            std::thread::sleep(Duration::from_millis(300));
            wait_for(&e, |s| !s.scanning);
            std::fs::set_permissions(&share, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(found("theirs"), "unlistable share kept");
        }

        // After a restart the share comes from the saved index, not from the server.
        e.shutdown();
        let e = Engine::new(paths.clone());
        e.start();
        std::thread::sleep(Duration::from_millis(300));
        wait_for(&e, |s| !s.scanning && s.indexed >= 3);
        let found = |q: &str| e.search(q, Scope::All, 10).unwrap().hits.iter().any(|h| h.name.starts_with(q));
        assert!(found("theirs") && !found("later"));

        // "Full re-index" lists it again.
        e.request_rescan(true);
        let t = Instant::now();
        while !found("later") {
            assert!(t.elapsed() < Duration::from_secs(20), "full re-index did not list the share");
            std::thread::sleep(Duration::from_millis(50));
        }
        e.shutdown();
    }

    #[test]
    fn a_cancelled_scan_does_not_block_later_rescans() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("first.txt"), "x").unwrap();
        let paths = Paths::in_dirs(&tmp.path().join("cfg"), &tmp.path().join("cache"));
        let mut s = Settings::default();
        s.index.roots = vec![root.to_string_lossy().into()];
        s.save(&paths.settings_file).unwrap();
        let e = Engine::new(paths);
        e.start();
        wait_for(&e, |s| !s.scanning && s.indexed >= 1);

        // A full re-index while nothing runs leaves the cancel flag set; the scan it
        // asks for must still run, and so must a quick one after it.
        std::fs::write(root.join("second.txt"), "x").unwrap();
        e.request_rescan(true);
        wait_for(&e, |s| !s.scanning && s.indexed >= 2);
        assert!(e.search("second", Scope::All, 10).unwrap().hits.iter().any(|h| h.name == "second.txt"));
        e.scan_cancel.store(true, Ordering::SeqCst);
        std::fs::write(root.join("third.txt"), "x").unwrap();
        e.request_rescan(false);
        wait_for(&e, |s| !s.scanning && s.indexed >= 3);

        // Changing what to index cancels and re-runs; the new location is listed.
        let more = tmp.path().join("more");
        std::fs::create_dir_all(&more).unwrap();
        std::fs::write(more.join("added.txt"), "x").unwrap();
        let mut s2 = e.settings();
        s2.index.roots.push(more.to_string_lossy().into());
        e.update_settings(s2).unwrap();
        wait_for(&e, |s| !s.scanning && s.roots.len() == 2 && s.indexed >= 4);
        assert!(e.search("added", Scope::All, 10).unwrap().hits.iter().any(|h| h.name == "added.txt"));
        e.shutdown();
    }

    #[test]
    fn net_scans_roundtrip_and_due() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join(NET_FILE);
        let mut n = NetScans::default();
        n.record(r"\\server\share", 7, 1000);
        n.save(&f);
        let n = NetScans::load(&f);
        assert!(n.known(r"\\server\share", 7) && !n.known(r"\\server\share", 8));
        assert!(!n.due(r"\\server\share", 7, 1000 + NET_RESCAN.0 - 1));
        assert!(n.due(r"\\server\share", 7, 1000 + NET_RESCAN.0 + NET_RESCAN.1));
        assert!(n.due(r"\\server\share", 8, 1001), "other settings: list again");
        assert!(n.due(r"\\other\share", 7, 1001), "never listed");
    }

    /// A folder that looks like a repository to Seek (no git program needed).
    fn fake_repo(dir: &Path) {
        std::fs::create_dir_all(dir.join(".git/objects/ab")).unwrap();
        std::fs::create_dir_all(dir.join(".git/logs")).unwrap();
        std::fs::write(dir.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(dir.join(".git/config"), "[remote \"origin\"]\n\turl = git@github.com:acme/zeppelin.git\n").unwrap();
        std::fs::write(dir.join(".git/objects/ab/zeppelin-object"), b"x").unwrap();
        std::fs::write(dir.join(".git/zeppelin-index"), b"x").unwrap();
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        std::fs::write(dir.join(".git/logs/HEAD"), format!("{a} {b} Jo <jo@example.org> 1700000000 +0000\tcommit: Lift off\n")).unwrap();
    }

    #[test]
    fn a_repository_is_one_result_and_its_contents_are_never_indexed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("files"); // macOS: /var is a link to /private/var
        fake_repo(&root.join("zeppelin"));
        std::fs::write(root.join("zeppelin/zeppelin-readme.md"), "x").unwrap();
        // A submodule: `.git` is a pointer file.
        std::fs::create_dir_all(root.join("zeppelin/lib")).unwrap();
        fake_repo(&root.join("elsewhere"));
        std::fs::rename(root.join("elsewhere/.git"), root.join("zeppelin/.git/modules-lib")).unwrap();
        std::fs::write(root.join("zeppelin/lib/.git"), "gitdir: ../.git/modules-lib\n").unwrap();
        let paths = Paths::in_dirs(&tmp.path().join("cfg"), &tmp.path().join("cache"));
        // Settings saved by an older version: `.git` is still a skip rule, hidden files are off.
        let mut old = Settings::default();
        old.index.roots = vec![root.to_string_lossy().into()];
        old.index.skip = vec!["node_modules".into(), ".git".into()];
        old.index.external = false;
        old.save(&paths.settings_file).unwrap();
        let e = Engine::new(paths);
        assert_eq!(e.settings().index.skip, vec!["node_modules"]);
        e.start();
        // zeppelin, its .git, the readme, lib, lib/.git, elsewhere.
        wait_for(&e, |s| !s.scanning && s.indexed >= 6);
        assert_eq!(e.status().indexed, 6, "something below .git was indexed");

        // Nothing inside `.git` can be found, by name or by path.
        for q in ["zeppelin-object", "zeppelin-index", "HEAD", "objects", "modules-lib", ".git/config"] {
            let r = e.search(q, Scope::All, 50).unwrap();
            assert!(r.hits.iter().all(|h| h.kind == Kind::App), "{q}: {:?}", r.hits);
        }

        // `.git` is found although hidden files are off, and shows as its repository.
        let r = e.search(".git", Scope::All, 50).unwrap();
        let repo = r.hits.iter().find(|h| h.git == Some("repo")).unwrap_or_else(|| panic!("{:?}", r.hits));
        assert_eq!((repo.name.as_str(), repo.ext.as_str(), repo.kind), ("zeppelin", "GIT", Kind::Folder));
        assert!(repo.dir.ends_with("zeppelin") && repo.path.ends_with(".git") && repo.hl.is_empty());
        let sub = r.hits.iter().find(|h| h.git == Some("submodule")).unwrap();
        assert_eq!((sub.name.as_str(), sub.kind), ("lib", Kind::File));
        assert!(sub.copies.is_empty());
        let json = serde_json::to_value(&e.search("readme", Scope::All, 50).unwrap().hits).unwrap();
        assert!(json[0].get("git").is_none());

        // The preview pane: for the `.git` result and for the repository's folder.
        for (path, kind) in [(repo.path.clone(), Kind::Folder), (root.join("zeppelin").to_string_lossy().into_owned(), Kind::Folder)] {
            let d = e.details(&path, kind);
            let git = d.git.unwrap_or_else(|| panic!("no git details for {path}"));
            assert_eq!(d.kind_label, "Git repository");
            assert_eq!((git.branch.as_str(), git.remote.as_str(), git.recent.len()), ("main", "github.com/acme/zeppelin", 1));
        }
        // The `.git` result never lists what is inside.
        assert_eq!(e.details(&repo.path, Kind::Folder).preview, preview::Preview::None);
        let d = e.details(&sub.path, Kind::File);
        assert_eq!(d.git.unwrap().branch, "main");
        assert!(e.details(&root.join("zeppelin/lib").to_string_lossy(), Kind::Folder).git.is_some());
        assert!(e.details(&root.join("zeppelin/zeppelin-readme.md").to_string_lossy(), Kind::File).git.is_none());
        let v = e.git_view(&repo.path, Kind::Folder).unwrap();
        assert_eq!(v.branch, "main");

        // Live changes below `.git` (every git command makes them) are not picked up...
        std::fs::write(root.join("zeppelin/.git/zeppelin-lock"), b"x").unwrap();
        std::fs::create_dir_all(root.join("zeppelin/.git/refs/zeppelin-refs")).unwrap();
        // ...while one next to it is.
        std::fs::write(root.join("zeppelin/zeppelin-new.txt"), b"x").unwrap();
        let t = Instant::now();
        while !e.search("zeppelin-new", Scope::All, 10).unwrap().hits.iter().any(|h| h.name == "zeppelin-new.txt") {
            assert!(t.elapsed() < Duration::from_secs(15), "watcher never saw the new file");
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(e.status().indexed, 7);
        // The direct route (rename and recycle use it) refuses them too.
        e.apply_changes([root.join("zeppelin/.git/zeppelin-lock"), root.join("zeppelin/.git/refs")].into_iter().collect());
        assert_eq!(e.status().indexed, 7);

        // A new repository appearing later is one entry as well.
        fake_repo(&root.join("zeppelin2"));
        let t = Instant::now();
        while !e.search(".git", Scope::All, 50).unwrap().hits.iter().any(|h| h.name == "zeppelin2") {
            assert!(t.elapsed() < Duration::from_secs(15), "watcher never saw the new repository");
            std::thread::sleep(Duration::from_millis(100));
        }
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(e.status().indexed, 9, "{:?}", e.search("zeppelin", Scope::All, 50).unwrap().hits);

        // A full re-index gives the same answer.
        e.request_rescan(true);
        std::thread::sleep(Duration::from_millis(300));
        wait_for(&e, |s| !s.scanning && s.indexed == 9);
    }

    #[test]
    fn hits_say_when_the_entry_itself_is_hidden() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("files");
        std::fs::create_dir_all(root.join(".vault")).unwrap();
        std::fs::write(root.join(".zebracache"), b"x").unwrap();
        std::fs::write(root.join(".vault/zebra-inside.txt"), b"x").unwrap();
        std::fs::write(root.join("zebra-plain.txt"), b"x").unwrap();
        let paths = Paths::in_dirs(&tmp.path().join("cfg"), &tmp.path().join("cache"));
        let mut s = Settings::default();
        s.index.roots = vec![root.to_string_lossy().into()];
        s.index.external = false;
        s.index.hidden = true;
        s.save(&paths.settings_file).unwrap();
        let e = Engine::new(paths);
        e.start();
        wait_for(&e, |s| !s.scanning && s.indexed >= 4);

        let r = e.search("zebra", Scope::All, 50).unwrap();
        let hidden = |name: &str| r.hits.iter().find(|h| h.name == name).unwrap_or_else(|| panic!("{name} not in {:?}", r.hits)).hidden;
        assert!(hidden(".zebracache"));
        assert!(!hidden("zebra-plain.txt"));
        // Only the entry's own flag counts: a normal file in a hidden folder is not marked.
        assert!(!hidden("zebra-inside.txt"));
        let folder = e.search("vault", Scope::All, 50).unwrap();
        assert!(folder.hits.iter().any(|h| h.name == ".vault" && h.hidden));

        // The field is left out when false, so normal results stay as small as before.
        let json = serde_json::to_value(&r.hits).unwrap();
        for h in json.as_array().unwrap() {
            assert_eq!(h.get("hidden").is_some(), h["name"] == ".zebracache", "{h}");
        }
    }

    #[test]
    fn end_to_end() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("files");
        std::fs::create_dir_all(root.join("Finance/2026")).unwrap();
        std::fs::write(root.join("Finance/2026/Invoice-2026-11.pdf"), b"%PDF").unwrap();
        std::fs::write(root.join("Inventory.xlsx"), b"x").unwrap();
        std::fs::write(root.join("notes.md"), "the quarterly budget for acme").unwrap();
        // Copies: same name (any case) and size fold into one result; another size does not.
        for d in ["Copies/a", "Copies/b", "Copies/c"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("Copies/a/Twinfile.txt"), b"same").unwrap();
        std::fs::write(root.join("Copies/b/twinfile.TXT"), b"same").unwrap();
        std::fs::write(root.join("Copies/c/Twinfile.txt"), b"different").unwrap();
        let paths = Paths::in_dirs(&tmp.path().join("cfg"), &tmp.path().join("cache"));
        let mut s = Settings::default();
        s.index.roots = vec![root.to_string_lossy().into()];
        s.index.external = false;
        s.save(&paths.settings_file).unwrap();

        let e = Engine::new(paths.clone());
        e.start();
        wait_for(&e, |s| !s.scanning && s.indexed >= 12 && s.content_docs >= 1);

        let r = e.search("inv", Scope::All, 50).unwrap();
        let names: Vec<&str> = r.hits.iter().map(|h| h.name.as_str()).collect();
        assert!(names.contains(&"Invoice-2026-11.pdf"), "{names:?}");
        assert!(names.contains(&"Inventory.xlsx"));
        let inv = r.hits.iter().find(|h| h.name == "Invoice-2026-11.pdf").unwrap();
        assert_eq!(inv.ext, "PDF");
        assert_eq!(inv.hl, vec![[0, 3]]);
        assert!(inv.dir.ends_with("2026"));
        assert_eq!(inv.size, 4);

        let r = e.search("twinfile", Scope::All, 50).unwrap();
        let twins: Vec<&Hit> = r.hits.iter().filter(|h| h.name.eq_ignore_ascii_case("twinfile.txt")).collect();
        assert_eq!(twins.len(), 2, "{:?}", r.hits);
        assert_eq!(r.dup_sets, 1);
        assert_eq!(r.total, 2);
        let pair = twins.iter().find(|h| h.size == 4).unwrap();
        assert_eq!(pair.copies.len(), 2);
        assert_eq!(pair.copies[0].path, pair.path);
        assert!(twins.iter().find(|h| h.size == 9).unwrap().copies.is_empty());

        // Typing more letters refines the previous result set.
        let r = e.search("invoi", Scope::All, 50).unwrap();
        let files: Vec<&str> = r.hits.iter().filter(|h| h.kind != Kind::App).map(|h| h.name.as_str()).collect();
        assert_eq!(files, vec!["Invoice-2026-11.pdf"]);

        // Text inside documents.
        let r = e.search("budget", Scope::File, 50).unwrap();
        assert_eq!(r.hits.len(), 1);
        assert!(r.hits[0].content);

        // Live updates from the watcher.
        std::fs::write(root.join("brand-new-report.txt"), b"x").unwrap();
        let t = Instant::now();
        loop {
            let r = e.search("brandnew", Scope::All, 10).unwrap();
            if r.hits.iter().any(|h| h.name == "brand-new-report.txt") {
                break;
            }
            assert!(t.elapsed() < Duration::from_secs(15), "watcher never saw the new file");
            std::thread::sleep(Duration::from_millis(100));
        }
        std::fs::remove_file(root.join("brand-new-report.txt")).unwrap();
        let t = Instant::now();
        while e.search("brandnew", Scope::All, 10).unwrap().hits.iter().any(|h| h.name == "brand-new-report.txt") {
            assert!(t.elapsed() < Duration::from_secs(15), "watcher never saw the delete");
            std::thread::sleep(Duration::from_millis(100));
        }

        // A document written after startup becomes searchable by its text.
        std::fs::write(root.join("later.md"), "notes about the zanzibar offsite").unwrap();
        let t = Instant::now();
        while !e.search("zanzibar", Scope::File, 10).unwrap().hits.iter().any(|h| h.name == "later.md" && h.content) {
            assert!(t.elapsed() < Duration::from_secs(20), "content index never picked up the new document");
            std::thread::sleep(Duration::from_millis(100));
        }

        // Rename shows up in the very next search (no waiting for the watcher).
        // Paths come from search results, exactly as the launcher passes them.
        let names = |q: &str| e.search(q, Scope::File, 10).unwrap().hits.into_iter().map(|h| h.name).collect::<Vec<_>>();
        let path_of = |q: &str, name: &str| e.search(q, Scope::File, 10).unwrap().hits.into_iter().find(|h| h.name == name).unwrap().path;
        let renamed = e.rename(&path_of("inventory", "Inventory.xlsx"), "Stocklist.xlsx").unwrap();
        assert!(names("stocklist").contains(&"Stocklist.xlsx".to_string()), "{:?}", names("xlsx"));
        assert!(!names("inventory").contains(&"Inventory.xlsx".to_string()));
        e.rename(&renamed, "stockLIST.xlsx").unwrap(); // case only
        assert!(names("stocklist").contains(&"stockLIST.xlsx".to_string()), "{:?}", names("stocklist"));

        // "Re-index now" (quick): finds what changed, keeps the rest.
        std::fs::create_dir_all(root.join("Quick/inner")).unwrap();
        std::fs::write(root.join("Quick/inner/quickfind-zz.txt"), b"x").unwrap();
        e.request_rescan(false);
        let t = Instant::now();
        loop {
            let st = e.status();
            if !st.scanning && st.last_scan_quick && names("quickfind").contains(&"quickfind-zz.txt".to_string()) {
                break;
            }
            assert!(t.elapsed() < Duration::from_secs(15), "quick re-index never finished: {st:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(names("invoice").contains(&"Invoice-2026-11.pdf".to_string()));

        // "Store index in": the cache files move to the new folder; a relative path is refused.
        let old_dir = e.index_dir();
        assert!(old_dir.join(INDEX_FILE).is_file());
        let moved = tmp.path().join("moved-index");
        let mut s2 = e.settings();
        s2.index.dir = "relative/dir".into();
        assert!(e.update_settings(s2.clone()).is_err());
        assert_eq!(e.index_dir(), old_dir);
        s2.index.dir = moved.to_string_lossy().into();
        e.update_settings(s2).unwrap();
        assert_eq!(e.index_dir(), moved);
        assert!(moved.join(INDEX_FILE).is_file() && !old_dir.join(INDEX_FILE).exists());
        assert!(names("invoice").contains(&"Invoice-2026-11.pdf".to_string()), "search still works after the move");

        // Details / preview pane.
        let d = e.details(&inv.path, Kind::File);
        assert_eq!((d.badge.as_str(), d.size.as_str(), d.kind_label.as_str()), ("PDF", "4 bytes", "Document"));
        assert!(!d.stale);

        // A document preview waiting behind another one is skipped once a newer selection arrives.
        let guard = e.heavy_preview.lock();
        let before = e.details_gen.load(Ordering::SeqCst);
        let e1 = e.clone();
        let p1 = inv.path.clone();
        let waiting = std::thread::spawn(move || e1.details(&p1, Kind::File));
        while e.details_gen.load(Ordering::SeqCst) == before {
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = e.details(&root.join("notes.md").to_string_lossy(), Kind::File); // newer selection
        drop(guard);
        let skipped = waiting.join().unwrap();
        assert!(skipped.stale);
        assert_eq!(skipped.size, "4 bytes");

        // A settings change that cannot be saved is not applied either.
        let before = e.settings();
        let mut wanted = before.clone();
        wanted.index.hidden = !before.index.hidden;
        let file = e.paths().settings_file.clone();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap(); // a folder where the file should be: saving fails
        assert!(e.update_settings(wanted).is_err());
        assert_eq!(e.settings(), before);
        std::fs::remove_dir(&file).unwrap();
        before.save(&file).unwrap();

        // Settings persist, and the cache makes the next start instant.
        e.shutdown();
        let e2 = Engine::new(paths);
        e2.start();
        assert!(e2.search("invoice", Scope::File, 10).unwrap().hits.iter().any(|h| h.name == "Invoice-2026-11.pdf"));
        e2.shutdown();
    }
}
