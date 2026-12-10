//! "External and network drives": every drive except the system drive.

/// Roots to add when the "External and network drives" option is on.
pub fn external_roots() -> Vec<String> {
    imp::external_roots()
}

/// Whether `path` is on a network share (a mapped drive, a `\\server\share`
/// path, or an NFS/SMB mount). Network roots are indexed by name only, about once
/// a week, and never watched: a file server shared by many people must not get a
/// full listing and every document from each of them.
pub fn is_remote(path: &str) -> bool {
    #[cfg(test)]
    if test_remote::get().iter().any(|p| path.starts_with(p.as_str())) {
        return true;
    }
    imp::is_remote(path)
}

#[cfg(test)]
pub(crate) mod test_remote {
    static PREFIXES: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(Vec::new());
    /// Treat paths under `prefix` as network paths (tests only).
    pub fn add(prefix: &str) {
        PREFIXES.lock().push(prefix.to_string());
    }
    pub fn get() -> Vec<String> {
        PREFIXES.lock().clone()
    }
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

    pub fn is_remote(path: &str) -> bool {
        let p = path.strip_prefix(r"\\?\").unwrap_or(path);
        if p.get(..4).is_some_and(|h| h.eq_ignore_ascii_case(r"UNC\")) {
            return true;
        }
        if path.starts_with(r"\\") && !path.starts_with(r"\\?\") && !path.starts_with(r"\\.\") {
            return true; // \\server\share
        }
        let b = p.as_bytes();
        if b.len() < 2 || b[1] != b':' || !b[0].is_ascii_alphabetic() {
            return false;
        }
        let root: Vec<u16> = format!("{}:\\", b[0] as char).encode_utf16().chain(Some(0)).collect();
        // SAFETY: NUL-terminated wide string.
        unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_REMOTE }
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

    pub fn is_remote(_path: &str) -> bool {
        false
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

    /// File system of the mount holding `path`, from /proc/mounts.
    pub fn is_remote(path: &str) -> bool {
        let Ok(mounts) = std::fs::read_to_string("/proc/mounts") else { return false };
        let mut best: Option<(usize, bool)> = None;
        for line in mounts.lines() {
            let mut f = line.split_whitespace();
            let (Some(_), Some(at), Some(fs)) = (f.next(), f.next(), f.next()) else { continue };
            let at = at.replace("\\040", " ");
            let inside = path == at || at == "/" || path.strip_prefix(at.as_str()).is_some_and(|r| r.starts_with('/'));
            if inside && best.is_none_or(|(n, _)| at.len() >= n) {
                let remote = matches!(fs, "nfs" | "nfs4" | "cifs" | "smb3" | "smbfs" | "ncpfs" | "afs" | "9p" | "fuse.sshfs" | "davfs" | "fuse.rclone");
                best = Some((at.len(), remote));
            }
        }
        best.is_some_and(|(_, r)| r)
    }
}
