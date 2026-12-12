//! `settings.toml` – saved instantly on every change from the Settings window.

use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

pub const ACCENTS: [(&str, &str); 5] = [("Amber", "#f2b35a"), ("Sky", "#8fc3ff"), ("Mint", "#7fd6a8"), ("Rose", "#f29bb3"), ("Lilac", "#b9a2f5")];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// e.g. `["Ctrl", "Space"]`; `["Ctrl", "Ctrl"]` means double-tap Ctrl.
    pub hotkey: Vec<String>,
    /// `dark` | `light` | `system`
    pub theme: String,
    pub accent: String,
    /// `compact` | `comfortable` | `roomy`
    pub density: String,
    pub fuzzy: bool,
    /// Words wrapped in slashes are regular expressions (`/inv.*\.pdf$/`).
    pub regex: bool,
    pub recency: bool,
    pub preview: bool,
    pub clear_on_close: bool,
    /// Ask before running a program that came from the internet or sits on a network share.
    pub confirm_run: bool,
    /// Look for a new release on GitHub now and then, and offer it in the launcher.
    pub check_updates: bool,
    /// Hidden (not in the Settings window, only written when on): `disable_updates = true`
    /// in settings.toml turns updates off completely, for machines where IT handles them.
    /// Seek then neither checks nor installs, and the Settings window can't undo it.
    #[serde(skip_serializing_if = "is_false")]
    pub disable_updates: bool,
    /// Result grouping: `none` | `folder` | `type` | `size`.
    pub group: String,
    /// Logo: launcher header, tray and window icon (PNG or ICO, copied next to
    /// settings.toml); empty = Seek's own.
    pub icon: String,
    /// Name in the launcher header; empty = "Seek".
    pub brand_name: String,
    /// Last colour chosen with the custom swatch (kept when a preset accent is picked); empty = none.
    pub custom_accent: String,
    pub index: IndexSettings,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct IndexSettings {
    /// Folders to index. `~` is your home folder.
    pub roots: Vec<String>,
    /// Folder or file names (`node_modules`), alternatives (`bin/obj`),
    /// paths (`~/AppData/Local/Temp`) and wildcards (`*.tmp`).
    pub skip: Vec<String>,
    /// Search inside documents (PDF, DOCX, MD, code).
    pub contents: bool,
    /// Dotfiles and hidden/system folders.
    pub hidden: bool,
    /// Every drive other than the system drive, plus removable and network drives.
    pub external: bool,
    /// Folder for the index caches; empty = the default (`%LOCALAPPDATA%\SeekIndex`).
    pub dir: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            hotkey: vec!["Ctrl".into(), "Space".into()],
            theme: "dark".into(),
            accent: "#f2b35a".into(),
            density: "comfortable".into(),
            fuzzy: true,
            regex: true,
            recency: true,
            preview: true,
            clear_on_close: false,
            confirm_run: true,
            check_updates: true,
            disable_updates: false,
            group: "none".into(),
            icon: String::new(),
            brand_name: String::new(),
            custom_accent: String::new(),
            index: IndexSettings::default(),
        }
    }
}

impl Default for IndexSettings {
    fn default() -> Self {
        let temp = if cfg!(windows) {
            "~/AppData/Local/Temp"
        } else if cfg!(target_os = "macos") {
            "~/Library/Caches"
        } else {
            "~/.cache"
        };
        IndexSettings {
            roots: vec!["~".into()],
            // Key stores are left out by name as well: a launcher should not be the
            // quickest way to somebody's private keys. Only for new installs; a saved list is kept as is.
            skip: ["node_modules", "bin/obj", temp, "*.tmp", ".ssh", ".aws", "id_rsa*", "*.pem", "*.pfx", "*.kdbx"].map(String::from).to_vec(),
            contents: true,
            hidden: false,
            // Off by default: "index only what I picked" must not quietly include D:, network shares and USB sticks.
            external: false,
            dir: String::new(),
        }
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl Settings {
    /// Looking for and installing updates is allowed and switched on.
    pub fn updates_on(&self) -> bool {
        self.check_updates && !self.disable_updates
    }

    pub fn load(path: &Path) -> Settings {
        let mut s = match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
                log::warn!("settings.toml is invalid ({e}); using defaults");
                Settings::default()
            }),
            Err(_) => Settings::default(),
        };
        s.sanitize();
        s
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    }

    pub fn sanitize(&mut self) {
        if !matches!(self.theme.as_str(), "dark" | "light" | "system") {
            self.theme = "dark".into();
        }
        if !matches!(self.group.as_str(), "none" | "folder" | "type" | "size") {
            self.group = "none".into();
        }
        if !matches!(self.density.as_str(), "compact" | "comfortable" | "roomy") {
            self.density = "comfortable".into();
        }
        if !valid_hex(&self.accent) {
            self.accent = "#f2b35a".into();
        }
        if !valid_hex(&self.custom_accent) {
            self.custom_accent.clear();
        }
        self.brand_name = self.brand_name.trim().chars().take(60).collect();
        self.index.dir = self.index.dir.trim().to_string();
        // `.git` used to be a skip rule. It is built in now (one result per repository,
        // never entered), so a saved rule would only hide every repository.
        self.index.skip.retain(|r| !crate::rules::is_git(r.trim()));
        if !self.icon.is_empty() && !Path::new(&self.icon).is_file() {
            self.icon.clear();
        }
        if self.hotkey.is_empty() {
            self.hotkey = Settings::default().hotkey;
        }
    }

    /// Changes when anything that affects *what* is indexed changes.
    pub fn index_fingerprint(&self) -> u64 {
        let mut h = rustc_hash::FxHasher::default();
        self.index.roots.hash(&mut h);
        self.index.skip.hash(&mut h);
        self.index.hidden.hash(&mut h);
        self.index.external.hash(&mut h);
        crate::persist::FORMAT_VERSION.hash(&mut h);
        crate::rules::BUILT_IN_VERSION.hash(&mut h);
        h.finish()
    }
}

/// Where Seek keeps its files.
#[derive(Clone, Debug)]
pub struct Paths {
    pub settings_file: PathBuf,
    pub history_file: PathBuf,
    pub index_cache: PathBuf,
    pub content_cache: PathBuf,
    /// See [`crate::policy`].
    pub policy_file: PathBuf,
}

impl Paths {
    /// Windows: `%APPDATA%\Seek\settings.toml`, cache in `%LOCALAPPDATA%\SeekIndex`
    /// (not `%LOCALAPPDATA%\Seek`: that is where the installer puts the program).
    /// macOS/Linux: `~/.config/seek/settings.toml`, cache in the OS cache folder.
    pub fn detect() -> Paths {
        let config = if cfg!(windows) { dirs::config_dir().unwrap_or_else(home).join("Seek") } else { home().join(".config").join("seek") };
        let cache_name = if cfg!(windows) { "SeekIndex" } else { "Seek" };
        let cache = dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join(cache_name);
        // Not under the user's profile: only an administrator may write here.
        let machine =
            if cfg!(windows) { PathBuf::from(std::env::var_os("ProgramData").unwrap_or_else(|| "C:\\ProgramData".into())).join("Seek") } else { PathBuf::from("/etc/seek") };
        Paths { policy_file: machine.join("policy.toml"), ..Paths::in_dirs(&config, &cache) }
    }

    pub fn in_dirs(config: &Path, cache: &Path) -> Paths {
        Paths {
            settings_file: config.join("settings.toml"),
            history_file: config.join("history.json"),
            index_cache: cache.join("index.bin"),
            content_cache: cache.join("content.bin"),
            policy_file: config.join("policy.toml"),
        }
    }
}

pub fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// `~` and `~/x` → absolute path, using the OS separator.
fn valid_hex(c: &str) -> bool {
    let hex = c.strip_prefix('#').unwrap_or("");
    hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit())
}

pub fn expand(p: &str) -> PathBuf {
    let p = p.trim();
    let rest = if p == "~" { Some("") } else { p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) };
    let path = match rest {
        Some(r) => home().join(r),
        None => PathBuf::from(p),
    };
    normalize(&path)
}

/// Use the platform separator and drop trailing separators (except on a root like `C:\`).
pub fn normalize(p: &Path) -> PathBuf {
    let mut s = p.to_string_lossy().into_owned();
    if cfg!(windows) {
        s = s.replace('/', "\\");
    }
    let sep = std::path::MAIN_SEPARATOR;
    while s.len() > 1 && s.ends_with(sep) && !s.ends_with(&format!(":{sep}")) {
        s.pop();
    }
    PathBuf::from(s)
}

/// Absolute path → `~\Documents\x` style for display.
pub fn display_path(p: &str) -> String {
    let h = home();
    let h = h.to_string_lossy();
    if !h.is_empty() && starts_with_path(p, &h) {
        let rest = &p[h.len()..];
        return format!("~{rest}");
    }
    p.to_string()
}

/// Case-insensitive on Windows and macOS, exact on Linux; respects separator boundaries.
pub fn starts_with_path(path: &str, prefix: &str) -> bool {
    if path.len() < prefix.len() || !path.is_char_boundary(prefix.len()) {
        return false;
    }
    let (head, tail) = path.split_at(prefix.len());
    let eq = if cfg!(target_os = "linux") { head == prefix } else { head.eq_ignore_ascii_case(prefix) || head.to_lowercase() == prefix.to_lowercase() };
    eq && (tail.is_empty() || tail.starts_with(['/', '\\']) || prefix.ends_with(['/', '\\']))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_toml() {
        let s = Settings::default();
        let text = toml::to_string_pretty(&s).unwrap();
        let back: Settings = toml::from_str(&text).unwrap();
        assert_eq!(s, back);
    }

    #[test]
    fn partial_file_fills_defaults() {
        let s: Settings = toml::from_str("theme = \"light\"\n[index]\nhidden = true\n").unwrap();
        assert_eq!(s.theme, "light");
        assert!(s.index.hidden);
        assert_eq!(s.index.roots, vec!["~".to_string()]);
    }

    #[test]
    fn disable_updates_is_hidden_until_set() {
        let text = toml::to_string_pretty(&Settings::default()).unwrap();
        assert!(!text.contains("disable_updates"), "not written while off");
        let s: Settings = toml::from_str("disable_updates = true\n").unwrap();
        assert!(s.disable_updates && s.check_updates && !s.updates_on());
        let back: Settings = toml::from_str(&toml::to_string_pretty(&s).unwrap()).unwrap();
        assert!(back.disable_updates, "kept when settings are saved again");
    }

    #[test]
    fn path_prefix_respects_boundaries() {
        assert!(starts_with_path("/a/bc/d", "/a/bc"));
        assert!(!starts_with_path("/a/bcd", "/a/bc"));
        assert!(starts_with_path("/a", "/"));
    }
}
