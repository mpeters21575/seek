//! "Start with Windows": launch Seek hidden in the tray at login.
//!
//! The operating system's own start-up list is the source of truth, so the toggle
//! in Settings also reflects changes made elsewhere (Task Manager → Startup apps).

use std::io;

/// Is Seek set to start at login (and not disabled by the user elsewhere)?
pub fn is_enabled() -> bool {
    imp::is_enabled()
}

/// Turn starting at login on or off. Returns the state afterwards.
pub fn set(enabled: bool) -> io::Result<bool> {
    let exe = std::env::current_exe()?;
    imp::set(enabled, &exe.to_string_lossy())?;
    Ok(is_enabled())
}

/// The command line registered for login: start hidden, the hotkey summons it.
fn command_line(exe: &str) -> String {
    format!("\"{exe}\" --hidden")
}

#[cfg(windows)]
mod imp {
    use std::io;
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegGetValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_BINARY, REG_DWORD, REG_OPTION_NON_VOLATILE,
        REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
    };

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    /// Where Task Manager → Startup apps records "Enabled"/"Disabled".
    const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    /// Our own key: remembers that the user switched autostart off, so reinstalling keeps it off.
    const OURS: &str = r"Software\Seek";
    const NAME: &str = "Seek";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn check(code: WIN32_ERROR) -> io::Result<()> {
        if code == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(code as i32))
        }
    }

    fn read(subkey: &str, name: &str, flags: u32) -> Option<Vec<u8>> {
        let (k, n) = (wide(subkey), wide(name));
        let mut len: u32 = 0;
        // SAFETY: valid NUL-terminated strings; a null buffer asks only for the size.
        let code = unsafe { RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), flags, std::ptr::null_mut(), std::ptr::null_mut(), &mut len) };
        if code != ERROR_SUCCESS {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        // SAFETY: `buf` holds `len` bytes, as the registry just reported.
        let code = unsafe { RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), flags, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len) };
        (code == ERROR_SUCCESS).then(|| {
            buf.truncate(len as usize);
            buf
        })
    }

    fn write(subkey: &str, name: &str, kind: u32, data: &[u8]) -> io::Result<()> {
        let (k, n) = (wide(subkey), wide(name));
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: creates or opens a key under HKCU; the handle is closed below.
        unsafe {
            check(RegCreateKeyExW(HKEY_CURRENT_USER, k.as_ptr(), 0, std::ptr::null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, std::ptr::null(), &mut key, std::ptr::null_mut()))?;
            let r = check(RegSetValueExW(key, n.as_ptr(), 0, kind, data.as_ptr(), data.len() as u32));
            RegCloseKey(key);
            r
        }
    }

    fn delete(subkey: &str, name: &str) -> io::Result<()> {
        let (k, n) = (wide(subkey), wide(name));
        // SAFETY: valid NUL-terminated strings.
        let code = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr()) };
        if code == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            check(code)
        }
    }

    pub fn is_enabled() -> bool {
        if read(RUN, NAME, RRF_RT_REG_SZ).is_none() {
            return false;
        }
        // Task Manager stores 12 bytes; an odd first byte (0x03) means "Disabled".
        !read(APPROVED, NAME, RRF_RT_REG_BINARY).is_some_and(|b| b.first().is_some_and(|f| f & 1 == 1))
    }

    pub fn set(enabled: bool, exe: &str) -> io::Result<()> {
        if enabled {
            let cmd: Vec<u8> = wide(&super::command_line(exe)).iter().flat_map(|c| c.to_le_bytes()).collect();
            write(RUN, NAME, REG_SZ, &cmd)?;
            // Undo a "Disabled" from Task Manager, which would otherwise win.
            let mut approved = [0u8; 12];
            approved[0] = 2;
            write(APPROVED, NAME, REG_BINARY, &approved)?;
            delete(OURS, "AutostartOff")
        } else {
            delete(RUN, NAME)?;
            write(OURS, "AutostartOff", REG_DWORD, &1u32.to_le_bytes())
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::io;
    use std::path::PathBuf;

    const LABEL: &str = "app.seek.launcher";

    fn plist() -> PathBuf {
        seek_core::settings::home().join("Library/LaunchAgents").join(format!("{LABEL}.plist"))
    }

    fn xml_escape(s: &str) -> String {
        s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
    }

    pub fn is_enabled() -> bool {
        plist().is_file()
    }

    pub fn set(enabled: bool, exe: &str) -> io::Result<()> {
        let p = plist();
        if !enabled {
            return match std::fs::remove_file(&p) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        std::fs::create_dir_all(p.parent().expect("LaunchAgents folder"))?;
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n  <key>Label</key><string>{LABEL}</string>\n  <key>ProgramArguments</key>\n  <array><string>{}</string><string>--hidden</string></array>\n  <key>RunAtLoad</key><true/>\n</dict>\n</plist>\n",
            xml_escape(exe)
        );
        std::fs::write(p, body)
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use std::io;
    use std::path::PathBuf;

    fn entry() -> PathBuf {
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| seek_core::settings::home().join(".config"));
        config.join("autostart/seek.desktop")
    }

    pub fn is_enabled() -> bool {
        std::fs::read_to_string(entry()).is_ok_and(|t| !t.lines().any(|l| l.trim() == "Hidden=true"))
    }

    pub fn set(enabled: bool, exe: &str) -> io::Result<()> {
        let p = entry();
        if !enabled {
            return match std::fs::remove_file(&p) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        std::fs::create_dir_all(p.parent().expect("autostart folder"))?;
        std::fs::write(p, format!("[Desktop Entry]\nType=Application\nName=Seek\nExec={}\nX-GNOME-Autostart-enabled=true\n", super::command_line(exe)))
    }
}

#[cfg(test)]
mod tests {
    /// Turns autostart on and off inside a temporary home folder, so the real
    /// login items of whoever runs the tests are never touched.
    #[cfg(unix)]
    #[test]
    fn toggles_in_a_temporary_home() {
        let tmp = tempfile::tempdir().unwrap();
        // SAFETY: this is the only test in this crate that reads or changes these variables.
        unsafe {
            std::env::set_var("HOME", tmp.path());
            std::env::set_var("XDG_CONFIG_HOME", tmp.path().join(".config"));
        }
        assert!(!super::is_enabled());
        assert!(super::set(true).unwrap());
        let written: Vec<_> = walk(tmp.path());
        assert_eq!(written.len(), 1, "{written:?}");
        let text = std::fs::read_to_string(&written[0]).unwrap();
        assert!(text.contains("--hidden"));
        assert!(!super::set(false).unwrap());
        assert!(walk(tmp.path()).is_empty());
        assert!(!super::set(false).unwrap(), "turning off twice is fine");
    }

    #[cfg(unix)]
    fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() {
                out.extend(walk(&e.path()))
            } else {
                out.push(e.path())
            }
        }
        out
    }

    #[test]
    fn command_line_quotes_the_path() {
        assert_eq!(super::command_line(r"C:\Users\Jane Doe\AppData\Local\Seek\Seek.exe"), r#""C:\Users\Jane Doe\AppData\Local\Seek\Seek.exe" --hidden"#);
    }
}
