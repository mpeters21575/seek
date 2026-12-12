//! "Always skip" rules from settings.
//!
//! * `node_modules`, `.ssh`  – any file or folder with that name
//! * `bin/obj`               – alternatives: `bin` or `obj`
//! * `~/AppData/Local/Temp`  – a specific folder (absolute or `~`-relative)
//! * `*.tmp`, `~$*`          – wildcards (`*`, `?`) on the name

//!
//! Built in, not a setting: a `.git` entry is indexed as one result and never entered, so a
//! repository costs one entry instead of thousands (see [`is_git`]).

/// Raise when the built-in rules change, so existing indexes are scanned again in full.
pub const BUILT_IN_VERSION: u32 = 1;

/// The `.git` folder of a repository, or the `.git` pointer file of a submodule or worktree.
#[inline]
pub fn is_git(name: &str) -> bool {
    name.len() == 4 && name.eq_ignore_ascii_case(".git")
}

/// Below a `.git` entry (the entry itself is not). Such paths are never indexed.
pub fn inside_git(path: &std::path::Path) -> bool {
    let mut parts = path.components().rev();
    parts.next();
    parts.any(|c| c.as_os_str().to_str().is_some_and(is_git))
}

pub struct Rules {
    names: Vec<String>,
    globs: Vec<Vec<u8>>,
    prefixes: Vec<String>,
    include_hidden: bool,
}

impl Rules {
    pub fn new(skip: &[String], include_hidden: bool) -> Rules {
        let mut r = Rules { names: Vec::new(), globs: Vec::new(), prefixes: Vec::new(), include_hidden };
        for s in skip.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
            if s.contains(['*', '?']) {
                r.globs.push(s.to_ascii_lowercase().into_bytes());
            } else if s.starts_with('~') || std::path::Path::new(s).is_absolute() || s.starts_with('/') {
                r.prefixes.push(crate::settings::expand(s).to_string_lossy().into_owned());
            } else if s.contains(['/', '\\']) {
                r.names.extend(s.split(['/', '\\']).filter(|p| !p.is_empty()).map(str::to_string));
            } else {
                r.names.push(s.to_string());
            }
        }
        r
    }

    #[inline]
    pub fn skip_name(&self, name: &str, hidden: bool) -> bool {
        if is_git(name) {
            // Shown even when hidden files are off; only an explicit rule (from the
            // administrator's policy) leaves it out.
            return self.names.iter().any(|n| is_git(n));
        }
        (hidden && !self.include_hidden)
            || self.names.iter().any(|n| n.eq_ignore_ascii_case(name))
            || (!self.globs.is_empty() && {
                let lower = name.to_ascii_lowercase();
                self.globs.iter().any(|g| glob(g, lower.as_bytes()))
            })
    }

    pub fn skip_dir_path(&self, path: &str) -> bool {
        self.prefixes.iter().any(|p| crate::settings::starts_with_path(path, p))
    }
}

/// `*` and `?` wildcard match (iterative, no backtracking blow-up).
fn glob(p: &[u8], s: &[u8]) -> bool {
    let (mut pi, mut si) = (0, 0);
    let (mut star, mut mark) = (usize::MAX, 0);
    while si < s.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == s[si]) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = pi;
            pi += 1;
            mark = si;
        } else if star != usize::MAX {
            pi = star + 1;
            mark += 1;
            si = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules() {
        let r = Rules::new(&["node_modules".into(), "bin/obj".into(), "*.tmp".into(), "~/Temp".into()], false);
        assert!(r.skip_name("node_modules", false));
        assert!(r.skip_name("OBJ", false));
        assert!(r.skip_name("a.TMP", false));
        assert!(!r.skip_name("a.tmpx", false));
        assert!(r.skip_name("x", true));
        let home = crate::settings::home();
        let sep = std::path::MAIN_SEPARATOR;
        assert!(r.skip_dir_path(&format!("{}{sep}Temp{sep}x", home.display())));
        assert!(!r.skip_dir_path(&format!("{}{sep}Temporary", home.display())));
    }

    #[test]
    fn git_entry_is_built_in() {
        let r = Rules::new(&["*".into(), ".g*".into()], false);
        // Hidden and matched by wildcards, but still indexed.
        assert!(!r.skip_name(".git", true));
        assert!(!r.skip_name(".GIT", true));
        assert!(r.skip_name(".gitignore", true));
        assert!(Rules::new(&[".git".into()], true).skip_name(".git", true));
        use std::path::Path;
        assert!(inside_git(Path::new("/a/proj/.git/index.lock")));
        assert!(inside_git(Path::new("/a/proj/.git/objects/ab/cdef")));
        assert!(!inside_git(Path::new("/a/proj/.git")));
        assert!(!inside_git(Path::new("/a/proj/.github/workflows/ci.yml")));
        assert!(!inside_git(Path::new("/a/proj/src/main.rs")));
    }

    #[test]
    fn globs() {
        assert!(glob(b"*.tmp", b"x.tmp"));
        assert!(glob(b"~$*", b"~$doc.docx"));
        assert!(glob(b"a?c", b"abc"));
        assert!(!glob(b"a?c", b"ac"));
        assert!(glob(b"*", b""));
    }
}
