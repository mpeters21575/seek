//! "External and network drives": every drive except the system drive.

/// Roots to add when the "External and network drives" option is on.
pub fn external_roots() -> Vec<String> {
    imp::external_roots()
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};

    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_REMOTE: u32 = 4;

    pub fn external_roots() -> Vec<String> {
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()).to_ascii_uppercase();
        // SAFETY: no arguments; returns a bitmask of drive letters.
        let mask = unsafe { GetLogicalDrives() };
        let mut out = Vec::new();
        for i in 0..26u32 {
            if mask & (1 << i) == 0 {
                continue;
            }
            let letter = (b'A' + i as u8) as char;
            if format!("{letter}:") == system {
                continue;
            }
            let root = format!("{letter}:\\");
            let wide: Vec<u16> = root.encode_utf16().chain(Some(0)).collect();
            // SAFETY: NUL-terminated wide string.
            let kind = unsafe { GetDriveTypeW(wide.as_ptr()) };
            if matches!(kind, DRIVE_REMOVABLE | DRIVE_FIXED | DRIVE_REMOTE) && std::path::Path::new(&root).exists() {
                out.push(root);
            }
        }
        out
    }
}

#[cfg(target_os = "macos")]
mod imp {
    pub fn external_roots() -> Vec<String> {
        let Ok(rd) = std::fs::read_dir("/Volumes") else { return Vec::new() };
        rd.flatten()
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false)) // the boot volume is a symlink to /
            .map(|e| e.path().to_string_lossy().into_owned())
            .collect()
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    pub fn external_roots() -> Vec<String> {
        let user = std::env::var("USER").unwrap_or_default();
        let mut out = Vec::new();
        for base in [format!("/media/{user}"), format!("/run/media/{user}"), "/mnt".to_string()] {
            if let Ok(rd) = std::fs::read_dir(&base) {
                out.extend(rd.flatten().filter(|e| e.path().is_dir()).map(|e| e.path().to_string_lossy().into_owned()));
            }
        }
        out
    }
}
