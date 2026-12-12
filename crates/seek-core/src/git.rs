//! A read-only look at a git repository, for the preview pane and Quick Look.
//!
//! Loaded for one selected item at a time, never while typing. Everything under `.git` is
//! untrusted input: a repository can come from a download, a USB stick or a share. So every
//! read is bounded, only regular files are opened, a `gitdir:` pointer may not lead outside
//! the indexed root it was found in, and `git` itself is started without a shell, with the
//! settings that could run a program or reach the network switched off.

use crate::settings::starts_with_path;
use serde::Serialize;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

const HEAD_BYTES: u64 = 256;
const POINTER_BYTES: u64 = 4 * 1024;
const CONFIG_BYTES: u64 = 64 * 1024;
const REFLOG_TAIL: u64 = 8 * 1024;
/// Reflog entries in the preview pane.
pub const RECENT: usize = 4;
/// Commits in Quick Look.
pub const LOG_COMMITS: usize = 100;
const LOG_BYTES: usize = 512 * 1024;
const GIT_TIMEOUT: Duration = Duration::from_secs(2);
/// Lanes drawn side by side; history wider than this loses its outermost edges, not its commits.
const MAX_LANES: usize = 12;
const TEXT_CHARS: usize = 200;

// ───────────────────────────── where the repository data is ─────────────────────────────

/// The folders that hold a repository's data.
#[derive(Debug, PartialEq)]
pub struct Repo {
    /// `HEAD` and `logs/HEAD` live here (per worktree).
    pub git_dir: PathBuf,
    /// `config` lives here; differs from `git_dir` only for a linked worktree.
    pub common_dir: PathBuf,
}

#[derive(Debug, PartialEq)]
pub enum Located {
    Repo(Repo),
    /// A `gitdir:` pointer that leads out of the indexed root (or to another machine).
    Outside,
    /// Not there, damaged, or not a repository.
    NotARepo,
}

/// Find the repository data for a `.git` entry, which is a folder or, in submodules and
/// worktrees, a small file with `gitdir: <path>`. Nothing outside `root` is ever opened.
pub fn locate(dot_git: &Path, root: &Path) -> Located {
    let Ok(md) = std::fs::symlink_metadata(dot_git) else { return Located::NotARepo };
    let git_dir = if md.is_dir() {
        dot_git.to_path_buf()
    } else if md.is_file() {
        let Some(target) = read_small(dot_git, POINTER_BYTES).and_then(|b| pointer_target(&b)) else { return Located::NotARepo };
        match resolve_inside(dot_git.parent().unwrap_or(Path::new("")), &target, root) {
            Some(p) => p,
            None => return Located::Outside,
        }
    } else {
        return Located::NotARepo;
    };
    if !is_regular(&git_dir.join("HEAD")) {
        return Located::NotARepo;
    }
    // A linked worktree keeps config and refs in the main repository, named by `commondir`.
    let common_dir = match read_small(&git_dir.join("commondir"), POINTER_BYTES).and_then(|b| first_line(&b)) {
        Some(rel) => match resolve_inside(&git_dir, &rel, root) {
            Some(p) => p,
            None => return Located::Outside,
        },
        None => git_dir.clone(),
    };
    Located::Repo(Repo { git_dir, common_dir })
}

/// The path after `gitdir:` in a pointer file.
fn pointer_target(bytes: &[u8]) -> Option<String> {
    let line = first_line(bytes)?;
    let rest = line.strip_prefix("gitdir:")?.trim();
    (!rest.is_empty()).then(|| rest.to_string())
}

fn first_line(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    let line = text.lines().next()?.trim();
    (!line.is_empty() && !line.contains('\0')).then(|| line.to_string())
}

/// `base` joined with `target`, with `.` and `..` worked out on paper. `None` unless the result
/// lies inside `root`, both as written and after links are followed.
fn resolve_inside(base: &Path, target: &str, root: &Path) -> Option<PathBuf> {
    let joined = normalize(&base.join(target))?;
    if !starts_with_path(&joined.to_string_lossy(), &root.to_string_lossy()) {
        return None;
    }
    // A link inside the root could still lead out of it.
    let (real, real_root) = (joined.canonicalize().ok()?, root.canonicalize().ok()?);
    starts_with_path(&real.to_string_lossy(), &real_root.to_string_lossy()).then_some(joined)
}

/// Remove `.` and `..` without touching the disk. `None` when `..` climbs above the top.
fn normalize(p: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    let mut depth = 0usize;
    for c in p.components() {
        match c {
            Component::Prefix(_) | Component::RootDir => out.push(c.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if depth == 0 {
                    return None;
                }
                depth -= 1;
                out.pop();
            }
            Component::Normal(s) => {
                depth += 1;
                out.push(s);
            }
        }
    }
    Some(out)
}

// ───────────────────────────── bounded file reads ─────────────────────────────

/// A real file: not a folder, link, pipe or device, any of which could hang or mislead a read.
fn is_regular(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file())
}

/// At most `cap` bytes from the start of a regular file.
fn read_small(p: &Path, cap: u64) -> Option<Vec<u8>> {
    if !is_regular(p) {
        return None;
    }
    let mut buf = Vec::new();
    std::fs::File::open(p).ok()?.take(cap).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// At most `cap` bytes from the end of a regular file, starting at a line start.
fn read_tail(p: &Path, cap: u64) -> Option<Vec<u8>> {
    if !is_regular(p) {
        return None;
    }
    let mut f = std::fs::File::open(p).ok()?;
    let len = f.metadata().ok()?.len();
    let from = len.saturating_sub(cap);
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut buf = Vec::new();
    f.take(cap).read_to_end(&mut buf).ok()?;
    if from > 0 {
        // The first line is cut off somewhere in the middle.
        let nl = buf.iter().position(|&b| b == b'\n').map_or(buf.len(), |i| i + 1);
        buf.drain(..nl);
    }
    Some(buf)
}

/// Text for the UI: no control characters, bounded length.
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(TEXT_CHARS).collect::<String>().trim().to_string()
}

// ───────────────────────────── summary from plain files ─────────────────────────────

#[derive(Serialize, Debug, Default, PartialEq)]
pub struct Summary {
    /// Branch name, or the short commit id when HEAD is detached.
    pub branch: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub detached: bool,
    /// `host/owner/repo`; empty when there is no remote.
    pub remote: String,
    /// When the newest commit the reflog knows was made ("Today, 09:12"); empty when the
    /// reflog has none, as right after a clone.
    pub last_commit: String,
    #[serde(skip)]
    pub last_commit_time: i64,
    /// Newest first.
    pub recent: Vec<Entry>,
    /// Why there is nothing to show, when there isn't.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

const OUTSIDE: &str = "Repository data is outside the indexed folders";

/// One line of history: from the reflog, or a commit from `git log`.
#[derive(Serialize, Debug, Default, PartialEq, Clone)]
pub struct Entry {
    pub hash: String,
    #[serde(skip)]
    pub time: i64,
    /// `time` as the UI shows it.
    pub when: String,
    pub author: String,
    pub message: String,
}

/// Branch, remote and the newest reflog entries (at most `entries`), from three small reads.
pub fn summary(repo: &Repo, entries: usize) -> Summary {
    let (branch, detached) = read_small(&repo.git_dir.join("HEAD"), HEAD_BYTES).map(|b| parse_head(&b)).unwrap_or_default();
    let config = read_small(&repo.common_dir.join("config"), CONFIG_BYTES).unwrap_or_default();
    let remote = remote_url(&String::from_utf8_lossy(&config)).map(|u| remote_display(&u)).unwrap_or_default();
    let log = read_tail(&repo.git_dir.join("logs").join("HEAD"), REFLOG_TAIL).unwrap_or_default();
    let all = parse_reflog(&log);
    let last_commit_time = all.iter().find(|e| e.message.starts_with("commit")).map_or(0, |e| e.time);
    let last_commit = if last_commit_time > 0 { crate::format::modified(last_commit_time) } else { String::new() };
    Summary { branch, detached, remote, last_commit, last_commit_time, recent: all.into_iter().take(entries).collect(), note: String::new() }
}

/// For the preview pane: the summary of the repository behind a `.git` entry. `None` when
/// it is not a repository.
pub fn brief(dot_git: &Path, root: &Path) -> Option<Summary> {
    match locate(dot_git, root) {
        Located::Repo(repo) => Some(summary(&repo, RECENT)),
        Located::Outside => Some(Summary { note: OUTSIDE.into(), ..Summary::default() }),
        Located::NotARepo => None,
    }
}

/// What Quick Look shows for a repository.
#[derive(Serialize, Debug, Default, PartialEq)]
pub struct View {
    pub branch: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub detached: bool,
    pub remote: String,
    pub last_commit: String,
    pub commits: Vec<Commit>,
    /// Commits in the current branch, when git could count them.
    pub total: Option<usize>,
    /// `commits` come from `git log` and have lanes; otherwise they are reflog entries in a row.
    pub graph: bool,
    /// Shown in the footer: why this is not the full graph.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// For Quick Look: the commit graph from `git log`, or the reflog as a plain timeline when git
/// is missing or must not be run. `on_share`: a network folder, where git is never started
/// (it would read the whole history over the network).
pub fn view(dot_git: &Path, root: &Path, on_share: bool) -> Option<View> {
    let repo = match locate(dot_git, root) {
        Located::Repo(repo) => repo,
        Located::Outside => return Some(View { note: OUTSIDE.into(), ..View::default() }),
        Located::NotARepo => return None,
    };
    let s = summary(&repo, LOG_COMMITS);
    let mut v = View { branch: s.branch, detached: s.detached, remote: s.remote, last_commit: s.last_commit, ..View::default() };
    let why_not = if on_share {
        "On a network folder Seek shows recent activity only, not the commit graph"
    } else if fetches_on_demand(&repo) {
        "This repository downloads history on demand, so Seek shows recent activity only"
    } else {
        match dot_git.parent().map(|worktree| history(worktree, LOG_COMMITS)) {
            Some(Ok(h)) => {
                v.last_commit = h.commits.first().map(|c| c.entry.when.clone()).unwrap_or(v.last_commit);
                (v.commits, v.total, v.graph) = (h.commits, h.total, true);
                return Some(v);
            }
            Some(Err(LogError::NoGit)) => "Git is not installed: showing recent activity instead of the commit graph",
            _ => "Git could not read this repository: showing recent activity instead of the commit graph",
        }
    };
    v.note = why_not.into();
    v.commits = s.recent.into_iter().map(|entry| Commit { entry, ..Commit::default() }).collect();
    Some(v)
}

/// `ref: refs/heads/main` → (`main`, false); a bare commit id → (its first 7 characters, true).
fn parse_head(bytes: &[u8]) -> (String, bool) {
    let Some(line) = first_line(bytes) else { return (String::new(), false) };
    if let Some(r) = line.strip_prefix("ref:") {
        let r = r.trim();
        return (clean(r.strip_prefix("refs/heads/").unwrap_or(r)), false);
    }
    if line.len() >= 7 && line.chars().all(|c| c.is_ascii_hexdigit()) {
        return (line[..7].to_string(), true);
    }
    (String::new(), false)
}

/// The URL of `origin`, or of the first remote when there is no `origin`.
fn remote_url(config: &str) -> Option<String> {
    let mut section: Option<String> = None;
    let mut first = None;
    for line in config.lines() {
        let line = line.trim();
        if let Some(head) = line.strip_prefix('[') {
            section = head.strip_prefix("remote \"").and_then(|r| r.split('"').next()).map(str::to_string);
        } else if let (Some(name), Some((key, value))) = (&section, line.split_once('=')) {
            if key.trim().eq_ignore_ascii_case("url") {
                let url = value.trim().trim_matches('"').to_string();
                if name == "origin" {
                    return Some(url);
                }
                first.get_or_insert(url);
            }
        }
    }
    first
}

/// `https://user:token@github.com/owner/repo.git` → `github.com/owner/repo`. Sign-in details
/// are never shown; a remote that is a folder on this PC shows as `local`.
pub fn remote_display(url: &str) -> String {
    let url = url.trim();
    let rest = match url.split_once("://") {
        Some(("file", _)) => return "local".into(),
        Some((_, rest)) => rest.to_string(),
        // `git@host:owner/repo`, but not `C:\folder` or `/folder`.
        None => match url.split_once(':') {
            Some((host, path)) if host.len() > 1 && !host.contains(['/', '\\']) && !path.starts_with('\\') => format!("{host}/{}", path.trim_start_matches('/')),
            _ => return "local".into(),
        },
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest.as_str(), ""));
    let host = host.rsplit('@').next().unwrap_or(host);
    // Keep an IPv6 address whole; otherwise drop the port.
    let host = if host.starts_with('[') { host } else { host.split(':').next().unwrap_or(host) };
    let path = path.split(['?', '#']).next().unwrap_or("").trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    clean(&if path.is_empty() { host.to_string() } else { format!("{host}/{path}") })
}

/// Reflog lines, newest first: `<old> <new> <name> <<email>> <time> <zone>\t<message>`.
/// Lines that don't fit are skipped.
fn parse_reflog(bytes: &[u8]) -> Vec<Entry> {
    let text = String::from_utf8_lossy(bytes);
    let mut out: Vec<Entry> = text.lines().filter_map(reflog_line).collect();
    out.reverse();
    out
}

fn reflog_line(line: &str) -> Option<Entry> {
    let (head, message) = line.split_once('\t').unwrap_or((line, ""));
    let mut parts = head.splitn(3, ' ');
    let (_old, new, who) = (parts.next()?, parts.next()?, parts.next()?);
    if new.len() < 7 || !new.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let (name, after) = who.rsplit_once('>').map(|(a, b)| (a.split('<').next().unwrap_or(""), b))?;
    let time: i64 = after.split_whitespace().next()?.parse().ok()?;
    Some(Entry { hash: new[..7].to_string(), time, when: crate::format::modified(time), author: clean(name), message: clean(message) })
}

// ───────────────────────────── history from `git log` ─────────────────────────────

/// A commit placed on the lane graph.
#[derive(Serialize, Debug, Default, PartialEq)]
pub struct Commit {
    #[serde(flatten)]
    pub entry: Entry,
    /// Branch and tag names on this commit.
    pub refs: Vec<RefName>,
    /// More than one parent.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub merge: bool,
    /// Column of the dot.
    pub lane: u8,
    /// A line comes into the dot from above.
    pub top: bool,
    /// Other lanes that end in this dot (branches that started here).
    pub joins: Vec<u8>,
    /// Lanes the parents continue in, below the dot.
    pub outs: Vec<u8>,
    /// Lanes that pass this row untouched.
    pub pass: Vec<u8>,
    #[serde(skip)]
    parents: Vec<String>,
    #[serde(skip)]
    full: String,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct RefName {
    pub name: String,
    /// `head` (the checked-out branch), `remote`, `tag` or `branch`.
    pub kind: &'static str,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct History {
    pub commits: Vec<Commit>,
    /// Commits reachable from HEAD; `None` when counting failed or took too long.
    pub total: Option<usize>,
}

#[derive(Debug, PartialEq)]
pub enum LogError {
    /// No `git` program on PATH.
    NoGit,
    /// git ran but gave nothing usable (not a repository for it, refused, timed out).
    Failed,
}

/// Fields are split by 0x1f and commits by 0x1e, which cannot occur in a subject line.
const LOG_FORMAT: &str = "--format=%H%x1f%P%x1f%D%x1f%an%x1f%at%x1f%s%x1e";

/// The newest commits of every branch, with lanes. `worktree` is the folder that holds `.git`.
pub fn history(worktree: &Path, limit: usize) -> Result<History, LogError> {
    let git = find_git().ok_or(LogError::NoGit)?;
    let n = format!("-n{limit}");
    let out = run_git(&git, worktree, &["log", "--no-show-signature", "--no-color", "--date-order", &n, LOG_FORMAT, "HEAD", "--branches", "--remotes"], LOG_BYTES)
        .ok_or(LogError::Failed)?;
    let mut commits = parse_log(&out, limit);
    if commits.is_empty() {
        return Err(LogError::Failed);
    }
    assign_lanes(&mut commits);
    let total = run_git(&git, worktree, &["rev-list", "--count", "HEAD"], 32).and_then(|b| String::from_utf8_lossy(&b).trim().parse().ok());
    Ok(History { commits, total })
}

/// A repository set up to fetch missing objects on demand could make `git log` go to the
/// network. Newer git obeys `GIT_NO_LAZY_FETCH`; for older versions the caller checks this
/// and shows the reflog instead.
pub fn fetches_on_demand(repo: &Repo) -> bool {
    read_small(&repo.common_dir.join("config"), CONFIG_BYTES).is_some_and(|c| {
        let text = String::from_utf8_lossy(&c).to_ascii_lowercase();
        text.contains("promisor") || text.contains("partialclone")
    })
}

/// `git` from PATH. Only absolute PATH entries count, so a repository can't supply its own.
fn find_git() -> Option<PathBuf> {
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    std::env::split_paths(&std::env::var_os("PATH")?).filter(|d| d.is_absolute()).map(|d| d.join(name)).find(|p| p.is_file())
}

/// Run git in `dir` and return what it printed, at most `cap` bytes and within [`GIT_TIMEOUT`].
/// No shell, no window, no prompt, and nothing a repository's own config could turn into a
/// program run or a network call.
fn run_git(git: &Path, dir: &Path, args: &[&str], cap: usize) -> Option<Vec<u8>> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(git);
    cmd.args(["--no-pager", "-c", "log.showSignature=false", "-c", "core.fsmonitor=false", "-c", "core.quotePath=false", "-C"]).arg(dir).args(args);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_CONFIG", "GIT_EXTERNAL_DIFF", "GIT_SSH", "GIT_SSH_COMMAND", "GIT_ASKPASS", "GIT_PAGER", "PAGER"] {
        cmd.env_remove(var);
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0").env("GIT_OPTIONAL_LOCKS", "0").env("GIT_NO_LAZY_FETCH", "1").env("LC_ALL", "C");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = crossbeam_channel::bounded(1);
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        // One byte more than allowed tells "exactly full" from "cut off".
        let _ = (&mut stdout).take(cap as u64 + 1).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    let started = Instant::now();
    let out = rx.recv_timeout(GIT_TIMEOUT).ok();
    // Either it is done, or it is too slow or printed too much: stop it in every case.
    let finished_alone = out.as_ref().is_some_and(|b| b.len() <= cap) && wait_until(&mut child, started + GIT_TIMEOUT);
    if !finished_alone {
        let _ = child.kill();
    }
    let status = child.wait().ok();
    let mut out = out?;
    if out.len() > cap {
        // Cut off: keep what is complete. The caller parses whole records only.
        out.truncate(cap);
        return Some(out);
    }
    (finished_alone && status.is_some_and(|s| s.success())).then_some(out)
}

/// True when the program ended by itself before `deadline`.
fn wait_until(child: &mut std::process::Child, deadline: Instant) -> bool {
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => return false,
        }
    }
}

/// Whole records only; a record cut off at the output limit is dropped.
fn parse_log(bytes: &[u8], limit: usize) -> Vec<Commit> {
    let text = String::from_utf8_lossy(bytes);
    let complete = text.rfind('\u{1e}').map_or("", |i| &text[..i]);
    complete.split('\u{1e}').filter_map(log_record).take(limit).collect()
}

fn log_record(rec: &str) -> Option<Commit> {
    let mut f = rec.trim_start_matches(['\n', '\r']).split('\u{1f}');
    let (hash, parents, refs, author, time, subject) = (f.next()?, f.next()?, f.next()?, f.next()?, f.next()?, f.next()?);
    if hash.len() < 7 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let parents: Vec<String> = parents.split_whitespace().map(str::to_string).collect();
    let time = time.trim().parse().unwrap_or(0);
    Some(Commit {
        entry: Entry { hash: hash[..7].to_string(), time, when: crate::format::modified(time), author: clean(author), message: clean(subject) },
        refs: parse_refs(refs),
        merge: parents.len() > 1,
        parents,
        full: hash.to_string(),
        ..Commit::default()
    })
}

/// `HEAD -> main, origin/main, tag: v1.0` → named, typed labels. `origin/HEAD` is left out.
fn parse_refs(decoration: &str) -> Vec<RefName> {
    let mut out = Vec::new();
    for raw in decoration.split(',').map(str::trim).filter(|r| !r.is_empty()).take(8) {
        let (name, kind) = if let Some(b) = raw.strip_prefix("HEAD -> ") {
            (b, "head")
        } else if raw == "HEAD" {
            ("HEAD", "head")
        } else if let Some(t) = raw.strip_prefix("tag: ") {
            (t, "tag")
        } else if raw.ends_with("/HEAD") {
            continue;
        } else if raw.contains('/') {
            // Good enough for a label: a local branch named `feature/x` also gets the remote look.
            (raw, "remote")
        } else {
            (raw, "branch")
        };
        out.push(RefName { name: clean(name), kind });
    }
    out
}

/// Give every commit a column, newest first, the way `git log --graph` does: a commit sits in
/// the lane that was waiting for it, its first parent continues there, other parents open or
/// join other lanes.
fn assign_lanes(commits: &mut [Commit]) {
    // What each lane is waiting for: the full id of the next commit to appear in it.
    let mut lanes: Vec<Option<String>> = Vec::new();
    for c in commits.iter_mut() {
        let waiting: Vec<usize> = lanes.iter().enumerate().filter(|(_, l)| l.as_deref() == Some(c.full.as_str())).map(|(i, _)| i).collect();
        // No lane left for a new branch tip: its dot is drawn over the last lane and it gets no
        // lines of its own, so the lanes that are there stay correct.
        let (lane, own) = match waiting.first().copied().or_else(|| free_lane(&mut lanes)) {
            Some(lane) => (lane, true),
            None => (MAX_LANES - 1, false),
        };
        c.top = !waiting.is_empty();
        c.joins = waiting.iter().skip(1).map(|&i| i as u8).collect();
        for &i in &waiting {
            lanes[i] = None;
        }
        c.pass = lanes.iter().enumerate().filter(|(i, l)| !(own && *i == lane) && l.is_some()).map(|(i, _)| i as u8).collect();
        for (n, parent) in c.parents.iter().enumerate() {
            // The first parent continues in this lane, even when another lane waits for it
            // too: the two meet at the parent. Other parents join a waiting lane or open one.
            let target = if n == 0 && own {
                Some(lane)
            } else {
                lanes.iter().position(|l| l.as_deref() == Some(parent.as_str())).or_else(|| if own { free_lane(&mut lanes) } else { None })
            };
            if let Some(i) = target {
                lanes[i] = Some(parent.clone());
                if !c.outs.contains(&(i as u8)) {
                    c.outs.push(i as u8);
                }
            }
        }
        c.lane = lane as u8;
    }
}

/// The first unused lane, adding one while there is room.
fn free_lane(lanes: &mut Vec<Option<String>>) -> Option<usize> {
    if let Some(i) = lanes.iter().position(|l| l.is_none()) {
        return Some(i);
    }
    (lanes.len() < MAX_LANES).then(|| {
        lanes.push(None);
        lanes.len() - 1
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn repo_at(dir: &Path) -> Repo {
        Repo { git_dir: dir.to_path_buf(), common_dir: dir.to_path_buf() }
    }

    fn fake_git_dir(dir: &Path) {
        fs::create_dir_all(dir.join("logs")).unwrap();
        fs::write(dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(dir.join("config"), "[core]\n\tbare = false\n[remote \"upstream\"]\n\turl = https://example.org/up/stream.git\n[remote \"origin\"]\n\turl = https://jane:s3cret@github.com/acme/widgets.git\n").unwrap();
        let z = "0".repeat(40);
        let (a, b, c) = ("a".repeat(40), "b".repeat(40), "c".repeat(40));
        let log = format!(
            "{z} {a} Jane Doe <jane@example.org> 1700000000 +0100\tclone: from github.com\n{a} {b} Jane Doe <jane@example.org> 1700000100 +0100\tcommit: Add the parser\n{b} {c} Jane Doe <jane@example.org> 1700000200 +0100\tcheckout: moving from main to topic\n"
        );
        fs::write(dir.join("logs/HEAD"), log).unwrap();
    }

    #[test]
    fn summary_from_plain_files() {
        let tmp = tempfile::tempdir().unwrap();
        let git = tmp.path().join("proj/.git");
        fake_git_dir(&git);
        assert_eq!(locate(&git, tmp.path()), Located::Repo(repo_at(&git)));
        let s = summary(&repo_at(&git), RECENT);
        assert_eq!((s.branch.as_str(), s.detached), ("main", false));
        // The sign-in details in the URL are not shown.
        assert_eq!(s.remote, "github.com/acme/widgets");
        assert_eq!(s.last_commit_time, 1700000100);
        assert_eq!(s.last_commit, crate::format::modified(1700000100));
        assert_eq!(s.recent.len(), 3);
        assert_eq!(s.recent[0].message, "checkout: moving from main to topic");
        let e = &s.recent[1];
        assert_eq!((e.hash.as_str(), e.time, e.author.as_str(), e.message.as_str()), ("bbbbbbb", 1700000100, "Jane Doe", "commit: Add the parser"));

        // Quick Look for a repository git can't read: the reflog as a plain list, with a note.
        let v = view(&git, tmp.path(), false).unwrap();
        assert!(!v.graph && !v.note.is_empty() && v.total.is_none());
        assert_eq!((v.branch.as_str(), v.commits.len()), ("main", 3));
        let v = view(&git, tmp.path(), true).unwrap();
        assert!(v.note.contains("network"));
        assert!(view(&tmp.path().join("nothing/.git"), tmp.path(), false).is_none());
    }

    #[test]
    fn remotes_show_as_host_owner_repo() {
        for (url, want) in [
            ("https://github.com/acme/widgets.git", "github.com/acme/widgets"),
            ("https://token@github.com/acme/widgets", "github.com/acme/widgets"),
            ("git@github.com:acme/widgets.git", "github.com/acme/widgets"),
            ("ssh://git@host.example:2222/team/app.git", "host.example/team/app"),
            ("https://dev.azure.com/org/project/_git/repo?x=1", "dev.azure.com/org/project/_git/repo"),
            ("/srv/git/app.git", "local"),
            (r"C:\repos\app", "local"),
            ("file:///srv/git/app.git", "local"),
            ("", "local"),
        ] {
            assert_eq!(remote_display(url), want, "{url}");
        }
    }

    #[test]
    fn detached_head_shows_the_short_id() {
        assert_eq!(parse_head(b"3f9a1c07d2e4b5a6978812345678901234567890\n"), ("3f9a1c0".into(), true));
        assert_eq!(parse_head(b"ref: refs/heads/feature/login\n"), ("feature/login".into(), false));
        assert_eq!(parse_head(b"\xff\xfe garbage"), (String::new(), false));
        assert_eq!(parse_head(b""), (String::new(), false));
    }

    #[test]
    fn pointer_file_is_followed_inside_the_root_only() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let real = root.join("main/.git/modules/lib");
        fake_git_dir(&real);
        let sub = root.join("main/lib");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join(".git"), "gitdir: ../.git/modules/lib\n").unwrap();
        assert_eq!(locate(&sub.join(".git"), &root), Located::Repo(repo_at(&root.join("main/.git/modules/lib"))));

        // The same pointer is refused when the indexed root is narrower than its target.
        assert_eq!(locate(&sub.join(".git"), &sub), Located::Outside);

        // Outside the root: by `..`, by an absolute path, by another machine.
        let outside = tmp.path().join("elsewhere/.git");
        fake_git_dir(&outside);
        for target in [
            "../../../elsewhere/.git".to_string(),
            outside.to_string_lossy().into_owned(),
            r"\\evil.example\share\repo.git".into(),
            "//evil.example/share/repo.git".into(),
            "../".repeat(60),
        ] {
            fs::write(sub.join(".git"), format!("gitdir: {target}\n")).unwrap();
            assert_eq!(locate(&sub.join(".git"), &root), Located::Outside, "{target}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_inside_the_root_cannot_lead_out_of_it() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let outside = tmp.path().join("elsewhere/.git");
        fake_git_dir(&outside);
        fs::create_dir_all(root.join("proj")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        fs::write(root.join("proj/.git"), "gitdir: ../link\n").unwrap();
        assert_eq!(locate(&root.join("proj/.git"), &root), Located::Outside);

        // HEAD itself as a link is not read either.
        let git = root.join("other/.git");
        fs::create_dir_all(&git).unwrap();
        std::os::unix::fs::symlink(outside.join("HEAD"), git.join("HEAD")).unwrap();
        assert_eq!(locate(&git, &root), Located::NotARepo);
    }

    #[test]
    fn damaged_pointer_and_git_files_do_not_panic() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dot = root.join(".git");
        let bad: Vec<Vec<u8>> = vec![
            Vec::new(),
            b"gitdir:".to_vec(),
            b"gitdir: \n".to_vec(),
            b"not a pointer".to_vec(),
            vec![0xff; 100],
            b"gitdir: a\0b".to_vec(),
            vec![b'x'; 5 * 1024 * 1024],
            format!("gitdir: {}", "a/".repeat(100_000)).into_bytes(),
        ];
        for b in bad {
            fs::write(&dot, &b).unwrap();
            assert!(matches!(locate(&dot, root), Located::NotARepo | Located::Outside), "{} bytes", b.len());
        }
        // A pointer to itself, and to a folder without HEAD.
        fs::write(&dot, "gitdir: .git\n").unwrap();
        assert_eq!(locate(&dot, root), Located::NotARepo);
        fs::write(&dot, "gitdir: .\n").unwrap();
        assert_eq!(locate(&dot, root), Located::NotARepo);
        assert_eq!(locate(&root.join("missing"), root), Located::NotARepo);

        // A repository whose files are rubbish gives an empty summary.
        fs::remove_file(&dot).unwrap();
        fs::create_dir_all(dot.join("logs")).unwrap();
        fs::write(dot.join("HEAD"), vec![0u8; 4096]).unwrap();
        fs::write(dot.join("config"), vec![b'['; 3 * 1024 * 1024]).unwrap();
        fs::write(dot.join("logs/HEAD"), vec![b'\t'; 3 * 1024 * 1024]).unwrap();
        assert_eq!(summary(&repo_at(&dot), RECENT), Summary::default());
        // `commondir` that climbs out is refused.
        fs::write(dot.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(dot.join("commondir"), "../../../..\n").unwrap();
        assert_eq!(locate(&dot, root), Located::Outside);
        assert_eq!(brief(&dot, root).unwrap().note, OUTSIDE);
        assert_eq!(view(&dot, root, false).unwrap().note, OUTSIDE);
    }

    #[test]
    fn only_the_end_of_a_long_reflog_is_read() {
        let tmp = tempfile::tempdir().unwrap();
        let git = tmp.path().join(".git");
        fake_git_dir(&git);
        let mut log = String::new();
        for i in 0..5000 {
            log.push_str(&format!("{:040x} {:040x} Bo <bo@example.org> {} +0000\tcommit: change {i}\n", i, i + 1, 1_600_000_000 + i));
        }
        fs::write(git.join("logs/HEAD"), log).unwrap();
        let s = summary(&repo_at(&git), RECENT);
        assert_eq!(s.recent.len(), RECENT);
        assert_eq!(s.recent[0].message, "commit: change 4999");
        assert_eq!(s.last_commit_time, 1_600_004_999);
    }

    fn commit(id: &str, parents: &[&str]) -> Commit {
        Commit { full: id.into(), parents: parents.iter().map(|p| p.to_string()).collect(), merge: parents.len() > 1, ..Commit::default() }
    }

    #[test]
    fn lanes_for_a_branch_and_a_merge() {
        // m merges topic (t1) into main (a2); both come from a1.
        let mut c = vec![commit("m", &["a2", "t1"]), commit("t1", &["a1"]), commit("a2", &["a1"]), commit("a1", &["a0"]), commit("a0", &[])];
        assign_lanes(&mut c);
        let lanes: Vec<u8> = c.iter().map(|c| c.lane).collect();
        assert_eq!(lanes, vec![0, 1, 0, 0, 0]);
        assert_eq!((c[0].top, c[0].outs.clone()), (false, vec![0, 1]));
        assert_eq!((c[1].top, c[1].pass.clone(), c[1].outs.clone()), (true, vec![0], vec![1]));
        assert_eq!((c[2].pass.clone(), c[2].outs.clone()), (vec![1], vec![0]));
        // Both lanes waited for a1: it sits in the first and the other one ends in it.
        assert_eq!((c[3].lane, c[3].top, c[3].joins.clone()), (0, true, vec![1]));
        assert!(c[4].outs.is_empty());
        assert_lines_connect(&c);
    }

    /// Every line that leaves a row at the bottom arrives at the top of the next row.
    fn assert_lines_connect(commits: &[Commit]) {
        let sorted = |mut v: Vec<u8>| {
            v.sort_unstable();
            v.dedup();
            v
        };
        for pair in commits.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            let bottom = sorted(a.pass.iter().chain(&a.outs).copied().collect());
            let top = sorted(b.pass.iter().chain(&b.joins).copied().chain(b.top.then_some(b.lane)).collect());
            assert_eq!(bottom, top, "between {} and {}", a.full, b.full);
        }
    }

    #[test]
    fn lines_connect_in_tangled_histories() {
        // Many shapes from a fixed pseudo-random sequence: each commit has 0 to 3 parents among
        // the commits after it, as in `git log` order.
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for _ in 0..200 {
            let n = 2 + next(40);
            let mut c: Vec<Commit> = (0..n)
                .map(|i| {
                    let later = n - i - 1;
                    let parents: Vec<String> = (0..next(4).min(later)).map(|_| format!("c{}", i + 1 + next(later))).collect();
                    let refs: Vec<&str> = parents.iter().map(String::as_str).collect();
                    commit(&format!("c{i}"), &refs)
                })
                .collect();
            assign_lanes(&mut c);
            assert_lines_connect(&c);
        }
    }

    #[test]
    fn lanes_stay_bounded_for_a_very_wide_history() {
        let parents: Vec<String> = (0..200).map(|i| format!("p{i}")).collect();
        let refs: Vec<&str> = parents.iter().map(String::as_str).collect();
        let mut c = vec![commit("octopus", &refs)];
        c.extend((0..200).map(|i| commit(&format!("p{i}"), &[])));
        assign_lanes(&mut c);
        assert!(c.iter().all(|c| (c.lane as usize) < MAX_LANES && c.outs.len() <= MAX_LANES && c.pass.len() <= MAX_LANES));
    }

    #[test]
    fn log_output_is_parsed_and_a_cut_off_record_is_dropped() {
        let rec = |h: &str, p: &str, d: &str, s: &str| format!("{h}\u{1f}{p}\u{1f}{d}\u{1f}Jane\u{1f}1700000000\u{1f}{s}\u{1e}\n");
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let mut out = rec(&a, &b, "HEAD -> main, origin/main, origin/HEAD, tag: v1.0, topic", "Add \u{7}things") + &rec(&b, "", "", "First");
        out.push_str(&format!("{}\u{1f}half a rec", "c".repeat(40)));
        let commits = parse_log(out.as_bytes(), 10);
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].entry.message, "Add things");
        let kinds: Vec<(&str, &str)> = commits[0].refs.iter().map(|r| (r.name.as_str(), r.kind)).collect();
        assert_eq!(kinds, vec![("main", "head"), ("origin/main", "remote"), ("v1.0", "tag"), ("topic", "branch")]);
        assert!(parse_log(b"\xff\xfe\x00rubbish", 10).is_empty());
        assert!(parse_log(&vec![0x1e; 100_000], 10).is_empty());
    }

    /// Needs the `git` program; skipped where there is none.
    #[test]
    fn history_from_a_real_repository() {
        let Some(git) = find_git() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let run = |args: &[&str]| {
            let ok = std::process::Command::new(&git)
                .args(["-c", "user.name=Test", "-c", "user.email=t@example.org", "-c", "init.defaultBranch=main", "-c", "commit.gpgsign=false", "-C"])
                .arg(dir)
                .args(args)
                .output()
                .unwrap();
            assert!(ok.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&ok.stderr));
        };
        run(&["init", "-q"]);
        // A repository that asks for a program to be run for signatures: it must not be run.
        let marker = dir.join("ran.txt");
        fs::write(dir.join(".git/config"), format!("[log]\n\tshowSignature = true\n[gpg]\n\tprogram = touch {}\n", marker.to_string_lossy().replace('\\', "/"))).unwrap();
        for i in 0..3 {
            fs::write(dir.join("f.txt"), format!("{i}")).unwrap();
            run(&["add", "."]);
            run(&["commit", "-q", "-m", &format!("change {i}")]);
        }
        let h = history(dir, 2).unwrap();
        assert_eq!(h.total, Some(3));
        assert_eq!(h.commits.len(), 2);
        assert_eq!(h.commits[0].entry.message, "change 2");
        assert_eq!(h.commits[0].refs[0], RefName { name: "main".into(), kind: "head" });
        assert_eq!((h.commits[0].lane, h.commits[1].top), (0, true));
        assert!(!marker.exists());
        let v = view(&dir.join(".git"), dir, false).unwrap();
        assert!(v.graph && v.note.is_empty());
        assert_eq!((v.branch.as_str(), v.total, v.commits.len()), ("main", Some(3), 3));

        // Not a repository: an error, not a hang or a panic.
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(history(empty.path(), 5), Err(LogError::Failed));
    }
}
