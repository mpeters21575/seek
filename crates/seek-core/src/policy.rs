//! `policy.toml` – settings an administrator fixes for every user of a computer.
//!
//! Lives where only an administrator can write (`%ProgramData%\Seek\policy.toml`,
//! `/etc/seek/policy.toml`), so it can be rolled out to many PCs and a user can't
//! undo it. Every key is optional; a key that is absent leaves the user's choice alone.
//!
//! ```toml
//! disable_updates = true     # IT rolls out new versions
//! confirm_run = true         # always ask before running a downloaded program
//! [index]
//! contents = false           # never read inside documents
//! external = false           # never index other drives and shares
//! skip = ["Finance", "*.pst"] # always left out, on top of the user's own list
//! ```

use crate::settings::Settings;
use serde::Deserialize;
use std::io::Read;
use std::path::Path;

/// A policy is a few lines; anything bigger is not one.
const MAX_BYTES: u64 = 64 * 1024;
const MAX_SKIP: usize = 200;

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Policy {
    pub disable_updates: Option<bool>,
    pub check_updates: Option<bool>,
    pub confirm_run: Option<bool>,
    pub index: IndexPolicy,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct IndexPolicy {
    pub contents: Option<bool>,
    pub hidden: Option<bool>,
    pub external: Option<bool>,
    /// Added to the user's list, never replacing it.
    pub skip: Vec<String>,
}

impl Policy {
    /// No file means no policy. A file that can't be read as a policy is reported
    /// and ignored: Seek must still start on a PC with a typo in it.
    pub fn load(path: &Path) -> Policy {
        let Ok(f) = std::fs::File::open(path) else { return Policy::default() };
        let mut text = String::new();
        if f.take(MAX_BYTES + 1).read_to_string(&mut text).is_err() || text.len() as u64 > MAX_BYTES {
            log::error!("{} is not a text file of at most {MAX_BYTES} bytes; no policy applied", path.display());
            return Policy::default();
        }
        match toml::from_str::<Policy>(&text) {
            Ok(mut p) => {
                p.index.skip.truncate(MAX_SKIP);
                log::info!("policy from {}: {} settings fixed", path.display(), p.locked().len());
                p
            }
            Err(e) => {
                log::error!("{} is invalid ({e}); no policy applied", path.display());
                Policy::default()
            }
        }
    }

    /// Overwrite what the policy fixes; leave the rest.
    pub fn apply(&self, s: &mut Settings) {
        let set = |to: &mut bool, from: Option<bool>| {
            if let Some(v) = from {
                *to = v;
            }
        };
        set(&mut s.disable_updates, self.disable_updates);
        set(&mut s.check_updates, self.check_updates);
        set(&mut s.confirm_run, self.confirm_run);
        set(&mut s.index.contents, self.index.contents);
        set(&mut s.index.hidden, self.index.hidden);
        set(&mut s.index.external, self.index.external);
        for rule in self.index.skip.iter().map(|r| r.trim()).filter(|r| !r.is_empty()) {
            if !s.index.skip.iter().any(|have| have.trim().eq_ignore_ascii_case(rule)) {
                s.index.skip.push(rule.to_string());
            }
        }
    }

    /// What to save as the user's own settings: `s` with every key the policy fixes
    /// put back to `own` (the user's file), and without the policy's skip rules the
    /// user didn't have. Lifting the policy then brings back the user's choices.
    pub fn unapply(&self, s: &mut Settings, own: &Settings) {
        let keep = |to: &mut bool, own: bool, fixed: Option<bool>| {
            if fixed.is_some() {
                *to = own;
            }
        };
        keep(&mut s.disable_updates, own.disable_updates, self.disable_updates);
        keep(&mut s.check_updates, own.check_updates, self.check_updates);
        keep(&mut s.confirm_run, own.confirm_run, self.confirm_run);
        keep(&mut s.index.contents, own.index.contents, self.index.contents);
        keep(&mut s.index.hidden, own.index.hidden, self.index.hidden);
        keep(&mut s.index.external, own.index.external, self.index.external);
        let has = |list: &[String], rule: &str| list.iter().any(|r| r.trim().eq_ignore_ascii_case(rule.trim()));
        s.index.skip.retain(|r| !has(&self.index.skip, r) || has(&own.index.skip, r));
    }

    /// Names of the switches the Settings window must show as fixed.
    pub fn locked(&self) -> Vec<&'static str> {
        [
            ("disable_updates", self.disable_updates),
            ("check_updates", self.check_updates),
            ("confirm_run", self.confirm_run),
            ("contents", self.index.contents),
            ("hidden", self.index.hidden),
            ("external", self.index.external),
        ]
        .into_iter()
        .filter_map(|(name, v)| v.map(|_| name))
        .collect()
    }

    /// Skip rules the user can't remove.
    pub fn skip(&self) -> &[String] {
        &self.index.skip
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixes_only_what_it_names() {
        let p: Policy = toml::from_str("confirm_run = true\n[index]\ncontents = false\nskip = [\"Finance\", \"*.TMP\", \" \"]\n").unwrap();
        let mut s = Settings { confirm_run: false, ..Settings::default() };
        s.index.hidden = true;
        let before = s.index.skip.len();
        p.apply(&mut s);
        assert!(s.confirm_run && !s.index.contents);
        assert!(s.index.hidden, "not named: the user's choice stays");
        assert_eq!(s.index.skip.len(), before + 1, "Finance added, *.tmp already there, blank dropped");
        assert_eq!(p.locked(), vec!["confirm_run", "contents"]);
        p.apply(&mut s);
        assert_eq!(s.index.skip.len(), before + 1, "applying twice adds nothing");
    }

    #[test]
    fn the_users_file_keeps_the_users_choices() {
        let p: Policy = toml::from_str("disable_updates = true\n[index]\ncontents = false\nskip = [\"Finance\", \"Mine\"]\n").unwrap();
        let own =
            Settings { disable_updates: false, index: crate::settings::IndexSettings { contents: true, skip: vec!["mine".into()], ..Default::default() }, ..Settings::default() };
        let mut shown = own.clone();
        p.apply(&mut shown);
        shown.theme = "light".into(); // the one thing the user changed
        let mut saved = shown.clone();
        p.unapply(&mut saved, &own);
        assert!(!saved.disable_updates && saved.index.contents);
        assert_eq!(saved.index.skip, vec!["mine".to_string()]);
        assert_eq!(saved.theme, "light");
    }

    #[test]
    fn bad_files_mean_no_policy() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("policy.toml");
        assert_eq!(Policy::load(&f), Policy::default(), "missing");
        for bad in [&b"confirm_run = \"yes\""[..], b"\xff\xfe\x00binary", b"[index\nskip = 3", b"index = 7"] {
            std::fs::write(&f, bad).unwrap();
            assert_eq!(Policy::load(&f), Policy::default(), "{:?}", String::from_utf8_lossy(bad));
        }
        std::fs::write(&f, format!("# {}\nconfirm_run = true\n", "x".repeat(MAX_BYTES as usize))).unwrap();
        assert_eq!(Policy::load(&f), Policy::default(), "too big");
        std::fs::write(&f, format!("[index]\nskip = [{}]\n", (0..500).map(|i| format!("\"r{i}\"")).collect::<Vec<_>>().join(","))).unwrap();
        assert_eq!(Policy::load(&f).skip().len(), MAX_SKIP);
        std::fs::write(&f, "unknown_key = 1\ndisable_updates = true\n").unwrap();
        assert_eq!(Policy::load(&f).disable_updates, Some(true), "unknown keys from a newer version are ignored");
    }
}
