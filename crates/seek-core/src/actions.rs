//! Open, reveal in folder, open with, rename, move to the Recycle Bin.

use std::io;

/// Open a file, folder, shortcut or app with its default handler.
pub fn open(target: &str) -> io::Result<()> {
    imp::open(target)
}

/// Show the item selected in Explorer / Finder.
pub fn reveal(path: &str) -> io::Result<()> {
    imp::reveal(path)
}

/// Windows' "Open with" chooser for a file. Other systems have no such dialog.
pub fn open_with(path: &str) -> io::Result<()> {
    imp::open_with(path)
}

/// Move to the Recycle Bin / Trash (undoable), never a permanent delete.
pub fn recycle(path: &str) -> io::Result<()> {
    check_item_path(path)?;
    imp::recycle(path)
}

/// File types that run code when opened.
const RUNS_CODE: &[&str] =
    &["exe", "msi", "msix", "appx", "com", "scr", "pif", "bat", "cmd", "ps1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "jar", "lnk", "url", "reg", "cpl", "msc"];

/// Why opening `path` deserves a question first: it runs code *and* comes from
/// outside this PC. A launcher makes starting the wrong file one keystroke, and
/// "invoice.pdf.exe" in Downloads looks like any other result. Programs installed
/// on a local disk are never questioned.
pub fn run_warning(path: &str) -> Option<&'static str> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())?;
    if !RUNS_CODE.contains(&ext.as_str()) {
        return None;
    }
    if imp::from_internet(path) {
        Some("This program was downloaded from the internet.")
    } else if crate::drives::is_remote(path) {
        Some("This program is on a network share.")
    } else if dirs::download_dir().is_some_and(|d| crate::settings::starts_with_path(path, &d.to_string_lossy())) {
        Some("This program is in your Downloads folder.")
    } else {
        None
    }
}

/// Is this `Zone.Identifier` text the internet or the restricted zone?
#[cfg_attr(not(windows), allow(dead_code))]
fn internet_zone(text: &str) -> bool {
    text.lines().filter_map(|l| l.trim().strip_prefix("ZoneId=")).any(|z| z.trim().parse::<u32>().is_ok_and(|z| z >= 3))
}

/// Paths for destructive actions come from the web view: only a full path to an
/// item inside a folder (no drive root, no wildcards, which the Windows shell
/// would expand).
fn check_item_path(path: &str) -> io::Result<()> {
    let p = std::path::Path::new(path);
    let ok = p.is_absolute() && p.parent().is_some() && p.file_name().is_some() && !path.contains(['*', '?']);
    if ok {
        Ok(())
    } else {
        Err(io::Error::new(io::ErrorKind::InvalidInput, "Not a file or folder path"))
    }
}

/// Rename in place (same folder). Returns the new full path. Refuses to overwrite.
pub fn rename(path: &str, new_name: &str) -> io::Result<String> {
    check_item_path(path)?;
    let new_name = new_name.trim();
    if let Some(why) = invalid_name(new_name) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, why));
    }
    let old = std::path::Path::new(path);
    let parent = old.parent().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Cannot rename a drive"))?;
    let new = parent.join(new_name);
    // Case-only renames ("report" → "Report") are the same file on Windows and macOS.
    let same_file = new.to_string_lossy().to_lowercase() == path.to_lowercase();
    if !same_file && std::fs::symlink_metadata(&new).is_ok() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("\"{new_name}\" already exists")));
    }
    std::fs::rename(old, &new)?;
    Ok(new.to_string_lossy().into_owned())
}

/// Why `name` can't be a file name, if it can't (Windows rules, which are the strictest).
pub fn invalid_name(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        return Some("Name is empty");
    }
    if name == "." || name == ".." {
        return Some("Not a valid name");
    }
    if name.chars().any(|c| matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*') || (c as u32) < 32) {
        return Some("A name can't contain \\ / : * ? \" < > |");
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Some("A name can't end with a dot or space");
    }
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit() && stem.as_bytes()[3] != b'0');
    if reserved {
        return Some("That name is reserved by Windows");
    }
    None
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    pub fn open(target: &str) -> io::Result<()> {
        shell_execute("open", target)
    }

    /// Browsers and mail programs mark what they save with a `Zone.Identifier`
    /// stream; zone 3 and up is the internet. Capped: the stream is a few lines.
    pub fn from_internet(path: &str) -> bool {
        use std::io::Read;
        let Ok(f) = std::fs::File::open(format!("{path}:Zone.Identifier")) else { return false };
        let mut text = String::new();
        let _ = f.take(4096).read_to_string(&mut text);
        super::internet_zone(&text)
    }

    pub fn open_with(path: &str) -> io::Result<()> {
        shell_execute("openas", path)
    }

    pub fn recycle(path: &str) -> io::Result<()> {
        use windows_sys::Win32::UI::Shell::{SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, FO_DELETE, SHFILEOPSTRUCTW};
        // The list of paths ends with an extra NUL.
        let mut from: Vec<u16> = path.encode_utf16().collect();
        from.extend([0, 0]);
        let mut op = SHFILEOPSTRUCTW {
            hwnd: std::ptr::null_mut(),
            wFunc: FO_DELETE,
            pFrom: from.as_ptr(),
            pTo: std::ptr::null(),
            // WANTNUKEWARNING: on a drive without a Recycle Bin, ask before deleting for good.
            fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOF_WANTNUKEWARNING) as u16,
            fAnyOperationsAborted: 0,
            hNameMappings: std::ptr::null_mut(),
            lpszProgressTitle: std::ptr::null(),
        };
        // SAFETY: `from` is double-NUL terminated and outlives the call.
        let code = unsafe { SHFileOperationW(&mut op) };
        if code != 0 {
            return Err(io::Error::other(format!("Could not move to the Recycle Bin (error {code})")));
        }
        if op.fAnyOperationsAborted != 0 {
            return Err(io::Error::other("Moving to the Recycle Bin was cancelled"));
        }
        Ok(())
    }

    fn shell_execute(verb: &str, target: &str) -> io::Result<()> {
        let (verb, target) = (verb.to_string(), target.to_string());
        // ShellExecute wants an STA thread with COM initialised; give it its own.
        std::thread::spawn(move || {
            let verb = wide(&verb);
            let file = wide(&target);
            // SAFETY: valid NUL-terminated wide strings; COM is initialised and torn down on this thread.
            let code = unsafe {
                let hr = CoInitializeEx(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32);
                let h = ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
                if hr >= 0 {
                    CoUninitialize();
                }
                h as isize
            };
            if code > 32 {
                Ok(())
            } else {
                Err(io::Error::other(format!("ShellExecute failed ({code})")))
            }
        })
        .join()
        .unwrap_or_else(|_| Err(io::Error::other("open panicked")))
    }

    pub fn reveal(path: &str) -> io::Result<()> {
        if path.starts_with("shell:") {
            return open("shell:AppsFolder");
        }
        std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{path}\"")).spawn().map(|_| ())
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::io;
    pub fn open(target: &str) -> io::Result<()> {
        std::process::Command::new("open").arg(target).spawn().map(|_| ())
    }
    /// Only Windows marks downloads in a way worth reading here.
    pub fn from_internet(_path: &str) -> bool {
        false
    }
    pub fn reveal(path: &str) -> io::Result<()> {
        std::process::Command::new("open").arg("-R").arg(path).spawn().map(|_| ())
    }
    pub fn open_with(_path: &str) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "Open with is only available on Windows"))
    }
    pub fn recycle(path: &str) -> io::Result<()> {
        // Finder's "Move to Trash" (keeps Put Back). The path goes in as an argument, not as script text.
        let out = std::process::Command::new("osascript")
            .args(["-e", "on run argv", "-e", "tell application \"Finder\" to delete (POSIX file (item 1 of argv) as alias)", "-e", "end run", path])
            .output()?;
        if out.status.success() {
            Ok(())
        } else {
            Err(io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string()))
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use std::io;
    pub fn open(target: &str) -> io::Result<()> {
        if target.ends_with(".desktop") {
            return std::process::Command::new("gio").args(["launch", target]).spawn().map(|_| ());
        }
        std::process::Command::new("xdg-open").arg(target).spawn().map(|_| ())
    }
    /// Only Windows marks downloads in a way worth reading here.
    pub fn from_internet(_path: &str) -> bool {
        false
    }
    pub fn reveal(path: &str) -> io::Result<()> {
        let dir = std::path::Path::new(path).parent().map(|p| p.to_path_buf()).unwrap_or_default();
        std::process::Command::new("xdg-open").arg(dir).spawn().map(|_| ())
    }
    pub fn open_with(_path: &str) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "Open with is only available on Windows"))
    }
    pub fn recycle(path: &str) -> io::Result<()> {
        let out = std::process::Command::new("gio").arg("trash").arg(path).output()?;
        if out.status.success() {
            Ok(())
        } else {
            Err(io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destructive_actions_need_an_item_path() {
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        for bad in [root, "relative/file.txt", "/tmp/*.txt", "C:\\data\\?"] {
            assert!(check_item_path(bad).is_err(), "{bad}");
        }
        let ok = if cfg!(windows) { "C:\\data\\a.txt" } else { "/tmp/a.txt" };
        assert!(check_item_path(ok).is_ok());
    }

    #[test]
    fn only_programs_from_elsewhere_are_questioned() {
        let d = tempfile::tempdir().unwrap();
        let share = d.path().join("share").to_string_lossy().into_owned();
        crate::drives::test_remote::add(&share);
        let on_share = |n: &str| format!("{share}/{n}");
        assert_eq!(run_warning(&on_share("setup.EXE")), Some("This program is on a network share."));
        assert_eq!(run_warning(&on_share("invoice.pdf.scr")), Some("This program is on a network share."));
        for harmless in ["report.pdf", "notes.txt", "exe", "archive.exe.zip", "no extension"] {
            assert_eq!(run_warning(&on_share(harmless)), None, "{harmless}");
        }
        let local = d.path().join("local/tool.exe");
        assert_eq!(run_warning(&local.to_string_lossy()), None, "a program on this PC");
        if let Some(dl) = dirs::download_dir() {
            assert_eq!(run_warning(&dl.join("x.msi").to_string_lossy()), Some("This program is in your Downloads folder."));
        }
    }

    #[test]
    fn zone_identifier() {
        assert!(internet_zone("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.com/a.exe\r\n"));
        assert!(internet_zone("ZoneId = 4".replace(" = ", "=").as_str()));
        for not in ["", "[ZoneTransfer]\nZoneId=0\n", "ZoneId=2", "ZoneId=abc", "ZoneId=99999999999999999999", "\0\0ZoneId"] {
            assert!(!internet_zone(not), "{not:?}");
        }
    }

    #[test]
    fn names_follow_windows_rules() {
        for ok in ["report.pdf", "Q3 notes", ".gitignore", "COM0.txt", "console.log", "a.b.c"] {
            assert_eq!(invalid_name(ok), None, "{ok}");
        }
        for bad in ["", ".", "..", "a/b", "a\\b", "what?", "x:y", "trailing.", "trailing ", "CON", "nul.txt", "com1", "LPT9.doc"] {
            assert!(invalid_name(bad).is_some(), "{bad:?}");
        }
    }

    #[test]
    fn rename_in_place_and_refuse_overwrite() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a.txt");
        std::fs::write(&a, "1").unwrap();
        std::fs::write(d.path().join("taken.txt"), "2").unwrap();
        let a = a.to_string_lossy().into_owned();
        assert_eq!(rename(&a, "taken.txt").unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert!(rename(&a, "bad/name").is_err());
        let new = rename(&a, "  b.txt ").unwrap();
        assert!(new.ends_with("b.txt") && std::path::Path::new(&new).is_file());
        assert!(!std::path::Path::new(&a).exists());
        // Changing only the case is allowed.
        let upper = rename(&new, "B.txt").unwrap();
        assert!(std::path::Path::new(&upper).is_file());
    }
}
