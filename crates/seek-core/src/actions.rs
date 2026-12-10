//! Open, reveal in folder.

use std::io;

/// Open a file, folder, shortcut or app with its default handler.
pub fn open(target: &str) -> io::Result<()> {
    imp::open(target)
}

/// Show the item selected in Explorer / Finder.
pub fn reveal(path: &str) -> io::Result<()> {
    imp::reveal(path)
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
        let target = target.to_string();
        // ShellExecute wants an STA thread with COM initialised; give it its own.
        std::thread::spawn(move || {
            let verb = wide("open");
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
            if code > 32 { Ok(()) } else { Err(io::Error::other(format!("ShellExecute failed ({code})"))) }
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
    pub fn reveal(path: &str) -> io::Result<()> {
        std::process::Command::new("open").arg("-R").arg(path).spawn().map(|_| ())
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
    pub fn reveal(path: &str) -> io::Result<()> {
        let dir = std::path::Path::new(path).parent().map(|p| p.to_path_buf()).unwrap_or_default();
        std::process::Command::new("xdg-open").arg(dir).spawn().map(|_| ())
    }
}
