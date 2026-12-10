//! Installed applications.
//!
//! Windows: Start-menu shortcuts (all users + current user) found instantly,
//! then Microsoft Store/UWP apps from `Get-StartApps` in the background.

use serde::Deserialize;

#[derive(Clone, Debug)]
pub struct App {
    pub name: String,
    /// What to open: a `.lnk`, `.app`, `.desktop`, or `shell:AppsFolder\<AUMID>`.
    pub target: String,
    /// Shown under the name ("Start menu", "Microsoft Store", "/Applications").
    pub dir: String,
    pub(crate) mask: u64,
}

impl App {
    pub fn new(name: String, target: String, dir: String) -> App {
        let mask = crate::index::char_mask(&name);
        App { name, target, dir, mask }
    }

    pub(crate) fn may_match(&self, q: &crate::search::ParsedQuery) -> bool {
        q.terms.iter().all(|t| self.mask & t.mask == t.mask)
    }
}

/// Fast discovery (milliseconds).
pub fn discover_fast() -> Vec<App> {
    let mut apps = imp::fast();
    dedup(&mut apps);
    apps
}

/// Slow additions (Store apps on Windows; can take a second).
pub fn discover_slow(existing: &[App]) -> Vec<App> {
    let mut extra = imp::slow();
    extra.retain(|a| !existing.iter().any(|e| e.name.eq_ignore_ascii_case(&a.name)));
    extra
}

fn dedup(apps: &mut Vec<App>) {
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.dir.len().cmp(&b.dir.len())));
    apps.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name));
}

fn is_noise(name: &str) -> bool {
    let l = name.to_lowercase();
    ["uninstall", "readme", "release notes", "help and support", "documentation", "website"].iter().any(|n| l.contains(n))
}

#[derive(Deserialize)]
struct StartApp {
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "AppID")]
    app_id: String,
}

/// Parse `Get-StartApps | ConvertTo-Json` output (array, or a single object).
fn parse_start_apps(json: &str) -> Vec<App> {
    let list: Vec<StartApp> = serde_json::from_str::<Vec<StartApp>>(json).or_else(|_| serde_json::from_str::<StartApp>(json).map(|a| vec![a])).unwrap_or_default();
    list.into_iter()
        .filter(|a| a.app_id.contains('!') && !is_noise(&a.name))
        .map(|a| App::new(a.name, format!("shell:AppsFolder\\{}", a.app_id), "Microsoft Store".into()))
        .collect()
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn start_menus() -> Vec<PathBuf> {
        let mut v = Vec::new();
        if let Ok(pd) = std::env::var("ProgramData") {
            v.push(Path::new(&pd).join(r"Microsoft\Windows\Start Menu\Programs"));
        }
        if let Some(ad) = dirs::config_dir() {
            v.push(ad.join(r"Microsoft\Windows\Start Menu\Programs"));
        }
        v
    }

    fn scan(dir: &Path, base: &Path, out: &mut Vec<App>, depth: u32) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if depth < 4 {
                    scan(&p, base, out, depth + 1);
                }
                continue;
            }
            let ext = p.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
            if !matches!(ext.as_str(), "lnk" | "url" | "appref-ms") {
                continue;
            }
            let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            if name.is_empty() || is_noise(&name) {
                continue;
            }
            let rel = p.parent().and_then(|d| d.strip_prefix(base).ok()).map(|r| r.to_string_lossy().into_owned()).unwrap_or_default();
            let dir = if rel.is_empty() { "Start menu".to_string() } else { format!("Start menu\\{rel}") };
            out.push(App::new(name, p.to_string_lossy().into_owned(), dir));
        }
    }

    pub fn fast() -> Vec<App> {
        let mut out = Vec::new();
        for m in start_menus() {
            scan(&m, &m, &mut out, 0);
        }
        out
    }

    pub fn slow() -> Vec<App> {
        use std::io::Read;
        let Ok(mut child) = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-StartApps | ConvertTo-Json -Compress"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            return Vec::new();
        };
        // Read on another thread so a hung PowerShell can be killed after a minute
        // instead of blocking app discovery forever.
        let mut stdout = child.stdout.take();
        let reader = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(o) = stdout.as_mut() {
                let _ = o.take(16 * 1024 * 1024).read_to_end(&mut buf);
            }
            buf
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let ok = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.success(),
                Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(100)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
            }
        };
        let out = reader.join().unwrap_or_default();
        if ok {
            parse_start_apps(&String::from_utf8_lossy(&out))
        } else {
            Vec::new()
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;

    pub fn fast() -> Vec<App> {
        let home = crate::settings::home();
        let mut out = Vec::new();
        let dirs = ["/Applications".into(), "/Applications/Utilities".into(), "/System/Applications".into(), "/System/Applications/Utilities".into(), home.join("Applications")];
        for d in dirs {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().is_some_and(|x| x == "app") {
                    let name = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                    out.push(App::new(name, p.to_string_lossy().into_owned(), d.to_string_lossy().into_owned()));
                }
            }
        }
        let _ = parse_start_apps; // Windows-only source
        out
    }

    pub fn slow() -> Vec<App> {
        Vec::new()
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use super::*;

    pub fn fast() -> Vec<App> {
        let mut out = Vec::new();
        let home = crate::settings::home();
        for d in [std::path::PathBuf::from("/usr/share/applications"), home.join(".local/share/applications")] {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().is_none_or(|x| x != "desktop") {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&p) else { continue };
                if text.lines().any(|l| l.trim() == "NoDisplay=true") {
                    continue;
                }
                if let Some(name) = text.lines().find_map(|l| l.strip_prefix("Name=")) {
                    out.push(App::new(name.to_string(), p.to_string_lossy().into_owned(), "Applications".into()));
                }
            }
        }
        let _ = parse_start_apps;
        out
    }

    pub fn slow() -> Vec<App> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_get_start_apps() {
        let json = r#"[{"Name":"Calculator","AppID":"Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"},{"Name":"cmd","AppID":"{1AC14E77}\\cmd.exe"}]"#;
        let apps = parse_start_apps(json);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].target, "shell:AppsFolder\\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App");
        let one = parse_start_apps(r#"{"Name":"Photos","AppID":"Microsoft.Windows.Photos_8wekyb3d8bbwe!App"}"#);
        assert_eq!(one.len(), 1);
    }

    #[test]
    fn noise_filtered() {
        assert!(is_noise("Uninstall Foo"));
        assert!(!is_noise("Visual Studio Code"));
    }
}
