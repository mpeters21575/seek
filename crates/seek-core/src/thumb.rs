//! Thumbnails from the Windows shell, for files Seek can't read itself.
//!
//! Explorer shows a picture for HEIC, RAW, PSD, video and anything else that has
//! a thumbnail handler installed. This asks the same handlers, so Seek previews
//! what Explorer previews, without a decoder of its own for each format.
//!
//! Those handlers are other people's code running on files from anywhere. The app
//! therefore never calls [`shell_thumbnail`] itself: it starts a short-lived copy
//! of itself that does (see `Engine::set_thumbnailer`), so a handler that crashes
//! or hangs on a bad file takes that copy down, not Seek.

/// Longest side asked for; also the most a picture from the helper may claim.
pub const SIZE: u32 = 320;
const HEAD: usize = 54;

/// File types worth starting the helper for. Not every file without a preview:
/// most have no thumbnail, and each try costs a process.
pub fn worth_asking(ext_lower: &str) -> bool {
    matches!(
        ext_lower,
        // Pictures the web view can't draw, or that were too big to send whole.
        "heic" | "heif" | "tif" | "tiff" | "psd" | "psb" | "jxl" | "dds" | "tga" | "hdr" | "exr" | "jp2" | "wdp" | "jxr" | "raw" | "cr2" | "cr3" | "nef" | "arw" | "dng" | "orf" | "rw2" | "raf" | "pef" | "srw" | "png" | "jpg" | "jpeg" | "jfif" | "gif" | "webp" | "bmp" | "avif"
        // Video: a frame.
        | "mp4" | "m4v" | "mov" | "mkv" | "avi" | "wmv" | "webm" | "mpg" | "mpeg" | "flv" | "3gp" | "mts" | "m2ts" | "ts" | "ogv"
        // Drawings and models, when their program installed a handler.
        | "dwg" | "dxf" | "ai" | "eps" | "indd" | "xcf" | "skp" | "stl" | "3mf" | "obj" | "fbx" | "glb" | "gltf" | "blend" | "f3d" | "step" | "stp" | "vsd" | "vsdx" | "xps" | "oxps" | "epub" | "djvu"
    )
}

/// A 32-bit BMP file from top-down BGRA pixels. BMP because it needs no encoder
/// and the web view draws it.
pub fn bmp(width: u32, height: u32, bgra: &[u8]) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || width > SIZE || height > SIZE || bgra.len() != (width * height * 4) as usize {
        return None;
    }
    let mut out = Vec::with_capacity(HEAD + bgra.len());
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((HEAD + bgra.len()) as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(HEAD as u32).to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(-(height as i32)).to_le_bytes()); // negative: rows run top to bottom
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 24]);
    out.extend_from_slice(bgra);
    Some(out)
}

/// Is this exactly what [`bmp`] writes? The helper's output is checked before it
/// goes to the web view: a helper that was taken over must not get to hand over
/// anything but a small picture.
pub fn is_thumbnail(bytes: &[u8]) -> bool {
    let u32_at = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let i32_at = |at: usize| u32_at(at).map(|v| v as i32);
    let (Some(len), Some(data), Some(head), Some(w), Some(h)) = (u32_at(2), u32_at(10), u32_at(14), i32_at(18), i32_at(22)) else { return false };
    let dims_ok = w > 0 && h < 0 && w as u32 <= SIZE && h.unsigned_abs() <= SIZE;
    bytes.starts_with(b"BM")
        && u32_at(6) == Some(0)
        && data as usize == HEAD
        && head == 40
        && dims_ok
        && bytes[26..30] == [1, 0, 32, 0]
        && bytes[30..HEAD].iter().all(|&b| b == 0)
        && len as usize == bytes.len()
        && bytes.len() == HEAD + (w as usize) * (h.unsigned_abs() as usize) * 4
}

/// The shell's thumbnail for `path` as a BMP file, or `None`: no handler for this
/// type, the file is damaged, or this is not Windows. Only real thumbnails, never
/// the file type's icon. Call it in the helper process only (see the module text).
pub fn shell_thumbnail(path: &str) -> Option<Vec<u8>> {
    imp::shell_thumbnail(path)
}

#[cfg(not(windows))]
mod imp {
    pub fn shell_thumbnail(_path: &str) -> Option<Vec<u8>> {
        None
    }
}

#[cfg(windows)]
mod imp {
    use super::SIZE;
    use std::ffi::c_void;
    use windows_sys::core::GUID;
    use windows_sys::Win32::Foundation::SIZE as Size;
    use windows_sys::Win32::Graphics::Gdi::{DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS};
    use windows_sys::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    use windows_sys::Win32::UI::Shell::SHCreateItemFromParsingName;

    const IID_ISHELLITEMIMAGEFACTORY: GUID = GUID { data1: 0xbcc18b79, data2: 0xba16, data3: 0x442f, data4: [0x80, 0xc4, 0x8a, 0x59, 0xc3, 0x0c, 0x46, 0x3b] };
    /// Fit inside the size asked for; fail rather than fall back to the type's icon.
    const SIIGBF_THUMBNAILONLY: i32 = 0x8;

    /// `IShellItemImageFactory`: `IUnknown`, then `GetImage`. windows-sys has the
    /// functions but not the COM interfaces, and this is the only one needed.
    #[repr(C)]
    struct Vtbl {
        query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        get_image: unsafe extern "system" fn(*mut c_void, Size, i32, *mut *mut c_void) -> i32,
    }

    pub fn shell_thumbnail(path: &str) -> Option<Vec<u8>> {
        let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
        // SAFETY: plain Win32 calls with NUL-terminated strings and out-pointers to
        // locals. `factory` is a COM object: its first field is the vtable pointer,
        // laid out as `Vtbl`, and it is released exactly once. The bitmap is deleted
        // and the screen DC released on every path.
        unsafe {
            CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
            let mut factory: *mut c_void = std::ptr::null_mut();
            if SHCreateItemFromParsingName(wide.as_ptr(), std::ptr::null_mut(), &IID_ISHELLITEMIMAGEFACTORY, &mut factory) < 0 || factory.is_null() {
                return None;
            }
            let vtbl = *(factory as *const *const Vtbl);
            let mut hbm: *mut c_void = std::ptr::null_mut();
            let hr = ((*vtbl).get_image)(factory, Size { cx: SIZE as i32, cy: SIZE as i32 }, SIIGBF_THUMBNAILONLY, &mut hbm);
            ((*vtbl).release)(factory);
            if hr < 0 || hbm.is_null() {
                return None;
            }
            let mut bm: BITMAP = std::mem::zeroed();
            let got = GetObjectW(hbm, std::mem::size_of::<BITMAP>() as i32, &mut bm as *mut BITMAP as *mut c_void);
            let (w, h) = (bm.bmWidth, bm.bmHeight.abs());
            let mut out = None;
            if got != 0 && w > 0 && h > 0 && w as u32 <= SIZE && h as u32 <= SIZE {
                let mut info: BITMAPINFO = std::mem::zeroed();
                info.bmiHeader =
                    BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
                let mut pixels = vec![0u8; (w * h * 4) as usize];
                let dc = GetDC(std::ptr::null_mut());
                let rows = GetDIBits(dc, hbm, 0, h as u32, pixels.as_mut_ptr() as *mut c_void, &mut info, DIB_RGB_COLORS);
                ReleaseDC(std::ptr::null_mut(), dc);
                if rows == h {
                    out = super::bmp(w as u32, h as u32, &pixels);
                }
            }
            DeleteObject(hbm);
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bmp_roundtrip_and_limits() {
        let px = vec![7u8; 3 * 2 * 4];
        let b = bmp(3, 2, &px).unwrap();
        assert!(is_thumbnail(&b));
        assert_eq!(b.len(), 54 + 24);
        assert_eq!(bmp(0, 2, &[]), None);
        assert_eq!(bmp(3, 2, &px[1..]), None, "pixels must match the size");
        assert_eq!(bmp(SIZE + 1, 1, &vec![0; (SIZE as usize + 1) * 4]), None);
        assert!(worth_asking("heic") && worth_asking("mkv") && !worth_asking("exe") && !worth_asking("txt"));
    }

    #[test]
    fn only_a_small_picture_passes() {
        let good = bmp(4, 4, &[0u8; 64]).unwrap();
        for bad in [&b""[..], b"BM", b"<html><script>alert(1)</script></html>", &good[..good.len() - 1], &[&good[..], &[0u8][..]].concat()] {
            assert!(!is_thumbnail(bad));
        }
        // Any header field changed: refused (a bigger size, a colour table, compression).
        for i in 0..54 {
            let mut b = good.clone();
            b[i] ^= 0x40;
            assert!(!is_thumbnail(&b), "byte {i}");
        }
        let mut svg = good.clone();
        svg[54..58].copy_from_slice(b"<svg");
        assert!(is_thumbnail(&svg), "pixels are just pixels");
    }
}
