// No console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod hotkey;
mod update;
#[cfg(windows)]
mod win;

/// mimalloc hands freed memory back to the OS far better than the default heap
/// after the document index rebuilds (measured: flat ~180 MB instead of creeping
/// to ~580 MB over a 20,000-search soak test), and it is faster.
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

use parking_lot::Mutex;
use seek_core::preview::{Details, QuickLook};
use seek_core::settings::display_path;
use seek_core::{Engine, Kind, Paths, Scope, SearchResponse, Settings, Status};
use serde::Serialize;
use std::sync::Arc;
use tauri::menu::{MenuBuilder, MenuEvent};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

const LAUNCHER: &str = "launcher";
const SETTINGS: &str = "settings";
/// Transparent window around the 860 px panel, leaving room for its soft shadow.
/// This is the default size; the user can resize the panel (`resize_launcher`).
const WIN_W: f64 = 1020.0;
const WIN_H: f64 = 800.0;
/// Bounds for a resized launcher window (logical px), so the panel stays usable.
const WIN_MIN: (f64, f64) = (780.0, 600.0);
const WIN_MAX: (f64, f64) = (3840.0, 2160.0);
/// Panel's top edge inside the window (see `.panel { top }` in launcher.css).
const PANEL_TOP: f64 = 40.0;
const RESULT_LIMIT: usize = 100;

struct AppState {
    engine: Arc<Engine>,
    /// The one file Quick Look may load through the `seekfile` protocol (media,
    /// PDFs). Replaced on every Quick Look, so nothing accumulates.
    ql_file: Mutex<Option<String>>,
    /// Newest Quick Look request: older ones skip their work.
    ql_gen: std::sync::atomic::AtomicU64,
    shortcut: Mutex<Option<Shortcut>>,
    #[cfg(windows)]
    double_tap: Mutex<Option<win::DoubleTap>>,
    /// A newer release found by the update check.
    update: Mutex<Option<update::Available>>,
    /// An update is being downloaded and installed.
    updating: std::sync::atomic::AtomicBool,
    /// When the update check last ran (`None`: not yet; the first one runs shortly after start).
    update_checked: Mutex<Option<std::time::Instant>>,
    /// An update check is running.
    update_checking: std::sync::atomic::AtomicBool,
    /// Why the last update check failed (`None`: it worked or none ran yet).
    update_error: Mutex<Option<String>>,
    /// This process was started by an update (shown once in the launcher).
    just_updated: bool,
    /// Launcher window size (logical px) as the user last resized it.
    launcher_size: Mutex<(f64, f64)>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StateView {
    settings: Settings,
    settings_file: String,
    /// Folder holding the index caches, full path (not shortened to ~).
    index_dir: String,
    /// Where the index goes when "Store index in" is reset.
    default_index_dir: String,
    status: Status,
    platform: &'static str,
    /// Starts at login (read from the OS start-up list, not from settings.toml).
    autostart: bool,
    version: &'static str,
    /// Switches fixed by the administrator's policy.toml; the Settings window shows them as such.
    locked: Vec<&'static str>,
    /// Skip rules from the policy, which can't be removed.
    locked_skip: Vec<String>,
}

fn state_view(engine: &Engine) -> StateView {
    StateView {
        settings: engine.settings(),
        settings_file: display_path(&engine.paths().settings_file.to_string_lossy()),
        index_dir: engine.index_dir().to_string_lossy().into_owned(),
        default_index_dir: engine.paths().index_cache.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        status: engine.status(),
        platform: std::env::consts::OS,
        autostart: autostart::is_enabled(),
        version: env!("CARGO_PKG_VERSION"),
        locked: engine.policy().locked(),
        locked_skip: engine.policy().skip().to_vec(),
    }
}

// ───────────────────────────── launcher window ─────────────────────────────

fn launcher(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window(LAUNCHER)
}

/// Centre on the monitor under the mouse, panel 9% from the top (72 px of 800 in the design).
fn place(app: &AppHandle, w: &WebviewWindow) {
    let cursor = app.cursor_position().ok();
    let monitors = w.available_monitors().unwrap_or_default();
    let monitor = cursor
        .and_then(|c| {
            monitors.iter().find(|m| {
                let (p, s) = (m.position(), m.size());
                c.x >= p.x as f64 && c.x < (p.x + s.width as i32) as f64 && c.y >= p.y as f64 && c.y < (p.y + s.height as i32) as f64
            })
        })
        .cloned()
        .or_else(|| w.primary_monitor().ok().flatten());
    let Some(m) = monitor else { return };
    let scale = m.scale_factor();
    let (p, s) = (m.position(), m.size());
    // A resized launcher never grows past the monitor it opens on.
    let (want_w, want_h) = *app.state::<AppState>().launcher_size.lock();
    let top = s.height as f64 * 0.09 - PANEL_TOP * scale;
    let win_w = want_w.min(s.width as f64 / scale);
    let win_h = want_h.min((s.height as f64 - top.max(0.0)) / scale);
    let x = p.x as f64 + (s.width as f64 - win_w * scale) / 2.0;
    let y = p.y as f64 + top;
    let _ = w.set_position(PhysicalPosition::new(x.round() as i32, y.max(p.y as f64).round() as i32));
    let _ = w.set_size(LogicalSize::new(win_w, win_h));
}

fn show_launcher(app: &AppHandle) {
    let Some(w) = launcher(app) else { return };
    place(app, &w);
    let _ = w.show();
    let _ = w.set_focus();
    #[cfg(windows)]
    if let Ok(hwnd) = w.hwnd() {
        let raw = hwnd.0 as windows_sys::Win32::Foundation::HWND;
        win::force_foreground(raw);
    }
    let _ = w.emit("seek://shown", ());
    recheck_update_if_stale(app);
}

fn hide_launcher(app: &AppHandle) {
    if let Some(w) = launcher(app) {
        if w.is_visible().unwrap_or(false) {
            let _ = w.hide();
            let _ = w.emit("seek://hidden", ());
        }
    }
}

fn toggle_launcher(app: &AppHandle) {
    let visible = launcher(app).and_then(|w| Some(w.is_visible().ok()? && w.is_focused().ok()?)).unwrap_or(false);
    if visible {
        hide_launcher(app);
    } else {
        show_launcher(app);
    }
}

fn open_settings_window(app: &AppHandle) {
    hide_launcher(app);
    if let Some(w) = app.get_webview_window(SETTINGS) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let built = WebviewWindowBuilder::new(app, SETTINGS, WebviewUrl::App("settings.html".into()))
        .title("Seek settings")
        .inner_size(1280.0, 800.0)
        .min_inner_size(720.0, 560.0)
        .center()
        .background_color(tauri::window::Color(0x12, 0x11, 0x0f, 0xff))
        .build();
    match built {
        Ok(w) => {
            // Dark title bar for the (always dark) settings page. Set it on the native window
            // only: the builder's `.theme()` also sets WebView2's profile-wide
            // PreferredColorScheme, which every webview shares, so the launcher's
            // "Follow system" theme would be stuck on dark once Settings had been opened.
            let _ = w.set_theme(Some(tauri::Theme::Dark));
            if let Some(icon) = custom_icon(app) {
                let _ = w.set_icon(icon);
            }
        }
        Err(e) => log::error!("settings window: {e}"),
    }
}

// ───────────────────────────── custom icon ─────────────────────────────

/// The icon chosen in Settings, if any and readable.
fn custom_icon(app: &AppHandle) -> Option<tauri::image::Image<'static>> {
    let path = app.state::<AppState>().engine.settings().icon;
    if path.is_empty() {
        return None;
    }
    load_icon(std::path::Path::new(&path)).map_err(|e| log::warn!("icon {path}: {e}")).ok()
}

/// Reads a PNG or ICO as RGBA. An ICO may hold its pictures as PNGs in any colour type
/// (RGB, palette, grey); Tauri's decoder only takes RGBA ones, so PNG pictures are decoded
/// here and only BMP-based ICOs are left to Tauri. Of an ICO's pictures the largest is used.
fn load_icon(path: &std::path::Path) -> Result<tauri::image::Image<'static>, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let (w, h, rgba) = decode_icon(&bytes)
        .map_err(|e| e.to_string())?
        .map_or_else(|| tauri::image::Image::from_bytes(&bytes).map(|i| (i.width(), i.height(), i.rgba().to_vec())).map_err(|e| e.to_string()), Ok)?;
    Ok(tauri::image::Image::new_owned(rgba, w, h))
}

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
/// Larger pictures are refused: an icon never needs them, and they would only cost memory.
const MAX_ICON_SIDE: u32 = 1024;

/// `Ok(None)`: an ICO whose largest picture is a BMP (Tauri handles those).
fn decode_icon(bytes: &[u8]) -> Result<Option<(u32, u32, Vec<u8>)>, String> {
    if bytes.starts_with(PNG_SIGNATURE) {
        return decode_png(bytes).map(Some);
    }
    if bytes.len() < 6 || bytes[..4] != [0, 0, 1, 0] {
        return Err("not a PNG or ICO file".into());
    }
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    let side = |b: u8| if b == 0 { 256 } else { b as u32 };
    let best = (0..count)
        .filter_map(|i| bytes.get(6 + i * 16..6 + i * 16 + 16))
        .map(|e| {
            let len = u32::from_le_bytes([e[8], e[9], e[10], e[11]]) as usize;
            let at = u32::from_le_bytes([e[12], e[13], e[14], e[15]]) as usize;
            (side(e[0]) * side(e[1]), at, len)
        })
        .filter(|&(_, at, len)| at.checked_add(len).is_some_and(|end| end <= bytes.len()))
        .max_by_key(|&(area, ..)| area)
        .ok_or("the ICO file holds no pictures")?;
    let data = &bytes[best.1..best.1 + best.2];
    if data.starts_with(PNG_SIGNATURE) {
        decode_png(data).map(Some)
    } else {
        Ok(None)
    }
}

/// Any PNG (grey, palette, RGB, with or without alpha, 1–16 bits) as 8-bit RGBA.
fn decode_png(data: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(data));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = dec.read_info().map_err(|e| e.to_string())?;
    let (w, h) = (reader.info().width, reader.info().height);
    if w == 0 || h == 0 || w > MAX_ICON_SIDE || h > MAX_ICON_SIDE {
        return Err(format!("the picture is {w}×{h}; use one of at most {MAX_ICON_SIDE}×{MAX_ICON_SIDE}"));
    }
    let mut buf = vec![0; reader.output_buffer_size().ok_or("picture too large")?];
    let frame = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    buf.truncate(frame.buffer_size());
    let px = (w * h) as usize;
    let rgba = match frame.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => buf.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err("unexpected palette picture".into()),
    };
    if rgba.len() != px * 4 {
        return Err("the picture is damaged".into());
    }
    Ok((w, h, rgba))
}

/// Put the chosen icon (or Seek's own) on the tray and every open window.
fn apply_icon(app: &AppHandle) {
    let Some(icon) = custom_icon(app).or_else(|| app.default_window_icon().cloned()) else { return };
    if let Some(tray) = app.tray_by_id("seek") {
        let _ = tray.set_icon(Some(icon.clone()));
    }
    for w in app.webview_windows().values() {
        let _ = w.set_icon(icon.clone());
    }
}

// ───────────────────────────── hotkey ─────────────────────────────

fn apply_hotkey(app: &AppHandle, combo: &[String]) -> Result<(), String> {
    let state = app.state::<AppState>();
    let parsed = hotkey::parse(combo)?;
    let gs = app.global_shortcut();
    let mut current = state.shortcut.lock();
    if let Some(old) = current.take() {
        let _ = gs.unregister(old);
    }
    #[cfg(windows)]
    {
        state.double_tap.lock().take();
    }
    match parsed {
        hotkey::Hotkey::Shortcut(s) => {
            gs.register(s).map_err(|_| "That combination is already used by another app — try another".to_string())?;
            *current = Some(s);
            Ok(())
        }
        hotkey::Hotkey::DoubleTapCtrl => {
            #[cfg(windows)]
            {
                let handle = app.clone();
                let tap = win::DoubleTap::start(move || {
                    let h = handle.clone();
                    let _ = handle.run_on_main_thread(move || toggle_launcher(&h));
                })
                .ok_or("Could not listen for Ctrl taps")?;
                *state.double_tap.lock() = Some(tap);
                Ok(())
            }
            #[cfg(not(windows))]
            {
                Err("Double-tap Ctrl is available on Windows".into())
            }
        }
    }
}

// ───────────────────────────── commands ─────────────────────────────

#[tauri::command]
async fn search(state: State<'_, AppState>, q: String, scope: Scope) -> Result<Option<SearchResponse>, String> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.search(&q, scope, RESULT_LIMIT)).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn details(state: State<'_, AppState>, path: String, kind: Kind) -> Result<Details, String> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.details(&path, kind)).await.map_err(|e| e.to_string())
}

/// Full-size view for Space. Media is loaded by the web view from disk through the
/// `seekfile` protocol, which serves only the file last opened here.
#[tauri::command]
async fn quick_look(app: AppHandle, state: State<'_, AppState>, path: String, kind: Kind) -> Result<QuickLook, String> {
    use std::sync::atomic::Ordering;
    let gen = state.ql_gen.fetch_add(1, Ordering::SeqCst) + 1;
    let p = path.clone();
    let h = app.clone();
    let ql = tauri::async_runtime::spawn_blocking(move || {
        // Superseded while waiting for a thread: skip the (possibly heavy) work.
        if h.state::<AppState>().ql_gen.load(Ordering::SeqCst) != gen {
            return QuickLook::None { badge: String::new() };
        }
        // A repository (its `.git` result or its folder) opens the git view.
        if let Some(view) = h.state::<AppState>().engine.git_view(&p, kind) {
            return QuickLook::Git { view };
        }
        seek_core::preview::quick_look(&p, kind)
    })
    .await
    .map_err(|e| e.to_string())?;
    if state.ql_gen.load(Ordering::SeqCst) == gen {
        *state.ql_file.lock() = matches!(ql, QuickLook::Media { .. }).then_some(path);
    }
    Ok(ql)
}

/// Largest piece served per request; video and audio ask for ranges, so a 4 GB
/// film is never read whole.
const QL_CHUNK: u64 = 4 * 1024 * 1024;

/// `seekfile://localhost/<encoded path>` (on Windows `http://seekfile.localhost/…`).
fn serve_ql_file(app: &AppHandle, req: &tauri::http::Request<Vec<u8>>) -> tauri::http::Response<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    use tauri::http::{header, Response, StatusCode};
    let fail = |code: StatusCode| Response::builder().status(code).body(Vec::new()).unwrap_or_default();
    let raw = req.uri().path().trim_start_matches('/');
    let Ok(path) = percent_encoding::percent_decode_str(raw).decode_utf8() else { return fail(StatusCode::BAD_REQUEST) };
    let allowed = app.state::<AppState>().ql_file.lock().clone();
    if allowed.as_deref() != Some(path.as_ref()) {
        return fail(StatusCode::FORBIDDEN);
    }
    let Ok(mut f) = std::fs::File::open(path.as_ref()) else { return fail(StatusCode::NOT_FOUND) };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "pdf" => "application/pdf",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "ogv" => "video/ogg",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" | "aac" => "audio/aac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        _ => "application/octet-stream",
    };
    let range = req.headers().get(header::RANGE).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("bytes=")).and_then(|r| {
        let (a, b) = r.split_once('-')?;
        match (a.trim(), b.trim()) {
            ("", n) => n.parse::<u64>().ok().map(|n| (len.saturating_sub(n), len.saturating_sub(1))), // last n bytes
            (a, "") => a.parse().ok().map(|a: u64| (a, len.saturating_sub(1))),
            (a, b) => Some((a.parse().ok()?, b.parse::<u64>().ok()?.min(len.saturating_sub(1)))),
        }
    });
    let builder = Response::builder().header(header::CONTENT_TYPE, mime).header(header::ACCEPT_RANGES, "bytes").header(header::CACHE_CONTROL, "no-store");
    match range {
        Some((start, _)) if start >= len => {
            builder.status(StatusCode::RANGE_NOT_SATISFIABLE).header(header::CONTENT_RANGE, format!("bytes */{len}")).body(Vec::new()).unwrap_or_default()
        }
        Some((start, end)) if start <= end => {
            let end = end.min(start + QL_CHUNK - 1);
            let mut buf = Vec::with_capacity((end - start + 1) as usize);
            if f.seek(SeekFrom::Start(start)).is_err() || f.take(end - start + 1).read_to_end(&mut buf).is_err() {
                return fail(StatusCode::INTERNAL_SERVER_ERROR);
            }
            builder.status(StatusCode::PARTIAL_CONTENT).header(header::CONTENT_RANGE, format!("bytes {start}-{}/{len}", start + buf.len() as u64 - 1)).body(buf).unwrap_or_default()
        }
        _ if len > 64 * 1024 * 1024 && !matches!(ext.as_str(), "pdf") => {
            // Media without a range request: start them off with the first piece.
            let mut buf = Vec::new();
            if f.take(QL_CHUNK).read_to_end(&mut buf).is_err() {
                return fail(StatusCode::INTERNAL_SERVER_ERROR);
            }
            builder.status(StatusCode::PARTIAL_CONTENT).header(header::CONTENT_RANGE, format!("bytes 0-{}/{len}", buf.len().max(1) - 1)).body(buf).unwrap_or_default()
        }
        _ => {
            let mut buf = Vec::with_capacity(len.min(256 * 1024 * 1024) as usize);
            if f.take(256 * 1024 * 1024).read_to_end(&mut buf).is_err() {
                return fail(StatusCode::INTERNAL_SERVER_ERROR);
            }
            builder.status(StatusCode::OK).body(buf).unwrap_or_default()
        }
    }
}

/// Opens the item, or returns why it wants a yes first (a program from the internet
/// or a share) without opening anything; call again with `confirmed` after the yes.
#[tauri::command]
async fn open_item(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    name: String,
    kind: Kind,
    reveal: bool,
    confirmed: Option<bool>,
) -> Result<Option<&'static str>, String> {
    let engine = state.engine.clone();
    let ask = !reveal && confirmed != Some(true);
    // Decided here, not in the web view: nothing runs before the question is answered.
    let warning = tauri::async_runtime::spawn_blocking(move || {
        if let Some(why) = ask.then(|| engine.run_warning(&path, kind)).flatten() {
            return Ok(Some(why));
        }
        engine.open(&path, &name, kind, reveal).map(|_| None)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    if warning.is_none() {
        let h = app.clone();
        let _ = app.run_on_main_thread(move || hide_launcher(&h));
    }
    Ok(warning)
}

#[tauri::command]
async fn open_with(state: State<'_, AppState>, path: String) -> Result<(), String> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.open_with(&path)).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
}

/// Returns the new path.
#[tauri::command]
async fn rename_item(state: State<'_, AppState>, path: String, name: String) -> Result<String, String> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.rename(&path, &name)).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
}

#[tauri::command]
async fn recycle_item(state: State<'_, AppState>, path: String) -> Result<(), String> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.recycle(&path)).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
}

#[tauri::command]
async fn copy_path(path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || arboard::Clipboard::new().and_then(|mut c| c.set_text(path)).map_err(|e| e.to_string())).await.map_err(|e| e.to_string())?
}

/// "light" or "dark": the OS app theme, read from the launcher's native window (which never
/// has a theme of its own). The page can't rely on `prefers-color-scheme`: WebView2 shares
/// one PreferredColorScheme across all webviews, and Tauri sets it to dark when the
/// Settings window is given its dark title bar.
fn system_theme_of(app: &AppHandle) -> &'static str {
    match launcher(app).and_then(|w| w.theme().ok()) {
        Some(tauri::Theme::Light) => "light",
        _ => "dark",
    }
}

#[tauri::command]
async fn system_theme(app: AppHandle) -> &'static str {
    system_theme_of(&app)
}

#[tauri::command]
async fn hide(app: AppHandle) {
    hide_launcher(&app);
}

/// The panel's resize grips: set the launcher window to `width` × `height` (logical px),
/// keeping it centred horizontally where it is. Also remembered for the next `place`.
#[tauri::command]
async fn resize_launcher(app: AppHandle, state: State<'_, AppState>, width: f64, height: f64) -> Result<(), String> {
    if !width.is_finite() || !height.is_finite() {
        return Err("bad size".into());
    }
    let (width, height) = (width.clamp(WIN_MIN.0, WIN_MAX.0), height.clamp(WIN_MIN.1, WIN_MAX.1));
    *state.launcher_size.lock() = (width, height);
    let Some(w) = launcher(&app) else { return Ok(()) };
    if !w.is_visible().unwrap_or(false) {
        return Ok(()); // placed and sized on the next show
    }
    let (Ok(pos), Ok(old), Ok(scale)) = (w.outer_position(), w.outer_size(), w.scale_factor()) else { return Ok(()) };
    let new_w = width * scale;
    let x = pos.x as f64 + (old.width as f64 - new_w) / 2.0;
    let _ = w.set_position(PhysicalPosition::new(x.round() as i32, pos.y));
    let _ = w.set_size(LogicalSize::new(width, height));
    Ok(())
}

// Async on purpose: building a window inside a synchronous command deadlocks
// WebView2 on Windows (tauri-apps/tauri#4121): the window appears but stays blank.
#[tauri::command]
async fn open_settings(app: AppHandle) {
    open_settings_window(&app);
}

#[tauri::command]
async fn close_settings(app: AppHandle) {
    if let Some(w) = app.get_webview_window(SETTINGS) {
        let _ = w.close();
    }
    show_launcher(&app);
}

// Reads the registry (autostart): off the UI thread.
#[tauri::command]
async fn get_state(state: State<'_, AppState>) -> Result<StateView, String> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || state_view(&engine)).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn set_settings(app: AppHandle, state: State<'_, AppState>, settings: Settings) -> Result<StateView, String> {
    let engine = state.engine.clone();
    let old = engine.settings();
    let mut settings = settings;
    // Only settings.toml itself can switch this; the Settings window never does.
    settings.disable_updates = old.disable_updates;
    let mut hotkey_error = None;
    if settings.hotkey != old.hotkey {
        let (tx, rx) = std::sync::mpsc::channel();
        let (h, combo) = (app.clone(), settings.hotkey.clone());
        app.run_on_main_thread(move || {
            let _ = tx.send(apply_hotkey(&h, &combo));
        })
        .map_err(|e| e.to_string())?;
        if let Err(e) = rx.recv().map_err(|e| e.to_string()).and_then(|r| r) {
            let (h, combo) = (app.clone(), old.hotkey.clone());
            let _ = app.run_on_main_thread(move || {
                let _ = apply_hotkey(&h, &combo);
            });
            settings.hotkey = old.hotkey.clone();
            hotkey_error = Some(e);
        }
    }
    let saved =
        tauri::async_runtime::spawn_blocking(move || engine.update_settings(settings)).await.map_err(|e| e.to_string())?.map_err(|e| format!("Could not save settings: {e}"))?;
    if saved.icon != old.icon {
        let h = app.clone();
        let _ = app.run_on_main_thread(move || apply_icon(&h));
    }
    let _ = app.emit("seek://settings", &saved);
    match hotkey_error {
        Some(e) => Err(e),
        None => Ok(state_view(&state.engine)),
    }
}

#[tauri::command]
async fn pick_folder(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let picked =
        tauri::async_runtime::spawn_blocking(move || app.dialog().file().set_title("Add folder or drive to index").blocking_pick_folder()).await.map_err(|e| e.to_string())?;
    Ok(picked.and_then(|p| p.into_path().ok()).map(|p| display_path(&p.to_string_lossy())))
}

/// Choose a PNG or ICO file; it is copied next to settings.toml (so moving or deleting the
/// original doesn't break it) and the copy's path is returned. `None`: cancelled.
#[tauri::command]
async fn pick_icon(app: AppHandle, state: State<'_, AppState>) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let dir = state.engine.paths().settings_file.parent().map(|p| p.to_path_buf()).ok_or("no settings folder")?;
    let h = app.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || h.dialog().file().set_title("Choose an icon for Seek").add_filter("Icon", &["png", "ico"]).blocking_pick_file())
        .await
        .map_err(|e| e.to_string())?;
    let Some(src) = picked.and_then(|p| p.into_path().ok()) else { return Ok(None) };
    let check = src.clone();
    tauri::async_runtime::spawn_blocking(move || load_icon(&check)).await.map_err(|e| e.to_string())?.map_err(|e| format!("This file can't be used as an icon: {e}"))?;
    let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("png").to_ascii_lowercase();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // A new name each time, so a window that cached the old file picks up the new one.
    for old in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        if old.file_name().to_string_lossy().starts_with("custom-icon-") {
            let _ = std::fs::remove_file(old.path());
        }
    }
    let dest = dir.join(format!("custom-icon-{}.{ext}", seek_core::types::unix_now()));
    std::fs::copy(&src, &dest).map_err(|e| format!("Could not copy the icon: {e}"))?;
    Ok(Some(dest.to_string_lossy().into_owned()))
}

/// The chosen icon as a data URL for the Settings preview (`None`: Seek's own icon).
#[tauri::command]
async fn icon_data(state: State<'_, AppState>) -> Result<Option<String>, String> {
    let path = state.engine.settings().icon;
    if path.is_empty() {
        return Ok(None);
    }
    tauri::async_runtime::spawn_blocking(move || {
        let bytes = std::fs::read(&path).ok()?;
        let mime = if path.to_ascii_lowercase().ends_with(".ico") { "image/x-icon" } else { "image/png" };
        use base64::Engine as _;
        Some(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn open_index_folder(state: State<'_, AppState>) -> Result<(), String> {
    let dir = state.engine.index_dir();
    tauri::async_runtime::spawn_blocking(move || {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        seek_core::actions::open(&dir.to_string_lossy()).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// `true` once, in the first launcher after an update ("Updated to Seek x.y.z").
#[tauri::command]
async fn just_updated(state: State<'_, AppState>) -> Result<bool, String> {
    Ok(state.just_updated)
}

/// Returns whether Seek now starts at login.
#[tauri::command]
async fn set_autostart(enabled: bool) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || autostart::set(enabled).map_err(|e| format!("Could not change start-up setting: {e}"))).await.map_err(|e| e.to_string())?
}

/// `full == false`: list only folders that changed since the last scan.
#[tauri::command]
async fn rescan(state: State<'_, AppState>, full: Option<bool>) -> Result<(), String> {
    state.engine.request_rescan(full.unwrap_or(false));
    Ok(())
}

// ───────────────────────────── updates ─────────────────────────────

/// First check shortly after start (not during login rush), then every few hours.
const UPDATE_FIRST_CHECK: std::time::Duration = std::time::Duration::from_secs(30);
const UPDATE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(6 * 3600);
/// Opening the launcher checks again in the background when the last check is older than this.
const UPDATE_RECHECK_ON_SHOW: std::time::Duration = std::time::Duration::from_secs(3600);

fn start_update_checks(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        update::clean_up();
        std::thread::sleep(UPDATE_FIRST_CHECK);
        loop {
            check_for_update(&app, false);
            std::thread::sleep(UPDATE_INTERVAL);
        }
    });
}

/// One update check (blocking), unless a check is already running or updates are off:
/// `disable_updates` always wins; "Check for updates" off only stops the automatic checks
/// (`manual`: the Check now button in Settings).
fn check_for_update(app: &AppHandle, manual: bool) {
    use std::sync::atomic::Ordering;
    let state = app.state::<AppState>();
    let settings = state.engine.settings();
    let allowed = if manual { !settings.disable_updates } else { settings.updates_on() };
    if !allowed || state.update_checking.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = app.emit("seek://update-status", update_status(app));
    match update::check() {
        Ok(found) => {
            *state.update_error.lock() = None;
            set_update(app, found);
        }
        Err(e) => {
            log::info!("update check: {e}");
            *state.update_error.lock() = Some(e);
        }
    }
    // Failed checks count too, so an offline PC doesn't retry on every open.
    *state.update_checked.lock() = Some(std::time::Instant::now());
    state.update_checking.store(false, Ordering::SeqCst);
    let _ = app.emit("seek://update-status", update_status(app));
}

/// What the Updates section in Settings shows.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateStatus {
    version: &'static str,
    /// `disable_updates = true` in settings.toml: no checks, no installs.
    disabled: bool,
    checking: bool,
    /// Seconds since the last check; `None`: none yet.
    checked_secs_ago: Option<u64>,
    available: Option<update::Available>,
    /// Why the last check failed.
    error: Option<String>,
    installing: bool,
}

fn update_status(app: &AppHandle) -> UpdateStatus {
    use std::sync::atomic::Ordering;
    let state = app.state::<AppState>();
    let checked_secs_ago = state.update_checked.lock().map(|t| t.elapsed().as_secs());
    let available = state.update.lock().clone();
    let error = state.update_error.lock().clone();
    UpdateStatus {
        version: env!("CARGO_PKG_VERSION"),
        disabled: state.engine.settings().disable_updates,
        checking: state.update_checking.load(Ordering::SeqCst),
        checked_secs_ago,
        available,
        error,
        installing: state.updating.load(Ordering::SeqCst),
    }
}

#[tauri::command]
async fn get_update_status(app: AppHandle) -> Result<UpdateStatus, String> {
    Ok(update_status(&app))
}

/// "Check now" in Settings; works with "Check for updates" off, not with `disable_updates`.
#[tauri::command]
async fn check_updates_now(app: AppHandle) -> Result<UpdateStatus, String> {
    let h = app.clone();
    tauri::async_runtime::spawn_blocking(move || check_for_update(&h, true)).await.map_err(|e| e.to_string())?;
    Ok(update_status(&app))
}

/// The links in Settings → Updates & about. Only these fixed pages: the web view never
/// gets to open an address of its choosing.
#[tauri::command]
async fn open_link(app: AppHandle, which: String) -> Result<(), String> {
    let url = match which.as_str() {
        "author" => "https://github.com/mpeters21575".to_string(),
        "project" => "https://github.com/mpeters21575/seek".to_string(),
        "releases" => app.state::<AppState>().update.lock().as_ref().map_or_else(|| update::RELEASES.to_string(), |a| a.url.clone()),
        _ => return Err("unknown link".into()),
    };
    tauri::async_runtime::spawn_blocking(move || seek_core::actions::open(&url)).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
}

/// On opening the launcher: check again in the background if the last check is over an hour old
/// (the 6-hourly check alone would leave a release unseen for hours).
fn recheck_update_if_stale(app: &AppHandle) {
    let stale = app.state::<AppState>().update_checked.lock().is_some_and(|t| t.elapsed() >= UPDATE_RECHECK_ON_SHOW);
    if stale {
        let app = app.clone();
        std::thread::spawn(move || check_for_update(&app, false));
    }
}

fn set_update(app: &AppHandle, found: Option<update::Available>) {
    let state = app.state::<AppState>();
    let changed = state.update.lock().as_ref().map(|a| a.version.clone()) != found.as_ref().map(|a| a.version.clone());
    if !changed {
        return;
    }
    if let Some(a) = &found {
        log::info!("Seek {} is available", a.version);
    }
    *state.update.lock() = found.clone();
    let _ = app.emit("seek://update", &found);
    let h = app.clone();
    let label = found.map(|a| a.version);
    let _ = app.run_on_main_thread(move || {
        if let (Some(tray), Ok(menu)) = (h.tray_by_id("seek"), tray_menu(&h, label.as_deref())) {
            let _ = tray.set_menu(Some(menu));
        }
    });
}

/// The release found by the update check, if any (the launcher asks on start).
#[tauri::command]
async fn update_info(state: State<'_, AppState>) -> Result<Option<update::Available>, String> {
    Ok(state.update.lock().clone())
}

/// Download the new version, swap it in, start it and quit. Where swapping is not
/// possible (not Windows) the release page opens instead.
#[tauri::command]
async fn install_update(app: AppHandle) -> Result<(), String> {
    run_update(app).await
}

async fn run_update(app: AppHandle) -> Result<(), String> {
    use std::sync::atomic::Ordering;
    let state = app.state::<AppState>();
    if state.engine.settings().disable_updates {
        return Err("Updates are turned off on this computer (disable_updates in settings.toml)".into());
    }
    let Some(avail) = state.update.lock().clone() else { return Err("No update available".into()) };
    if !avail.can_install {
        let url = avail.url.clone();
        return tauri::async_runtime::spawn_blocking(move || seek_core::actions::open(&url)).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string());
    }
    if state.updating.swap(true, Ordering::SeqCst) {
        return Ok(()); // already running
    }
    let h = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let mut last = u64::MAX;
        let exe = update::install(&avail, |got, total| {
            let pct = got * 100 / total.max(1);
            if pct != last {
                last = pct;
                let _ = h.emit("seek://update-progress", pct);
            }
        })?;
        update::relaunch(&exe)
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r);
    match result {
        Ok(()) => {
            log::info!("updated; handing over to the new version");
            let h = app.clone();
            let _ = app.run_on_main_thread(move || {
                h.state::<AppState>().engine.shutdown();
                h.exit(0);
            });
            Ok(())
        }
        Err(e) => {
            log::error!("update failed: {e}");
            state.updating.store(false, Ordering::SeqCst);
            let _ = app.emit("seek://update-status", update_status(&app));
            Err(e)
        }
    }
}

const WORKER_FLAG: &str = "--content-worker";
/// One document taking longer than this means the reader is stuck (the largest
/// documents it reads take well under a minute).
const WORKER_STALL: std::time::Duration = std::time::Duration::from_secs(5 * 60);
const THUMB_FLAG: &str = "--thumbnail";
/// A thumbnail handler that takes longer than this on one file is stuck.
const THUMB_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(4);
/// More than the largest thumbnail (320 x 320 x 4 bytes plus a header).
const THUMB_MAX_BYTES: u64 = 512 * 1024;

/// Ask the Windows shell for a file's thumbnail in a child process (this same exe
/// with [`THUMB_FLAG`]), which writes it to its standard output. The shell's
/// thumbnail handlers are third-party code reading a file from anywhere: one that
/// crashes or hangs ends the child, never Seek. Killed after [`THUMB_TIMEOUT`].
fn thumbnailer(path: &str) -> Option<Vec<u8>> {
    use std::io::Read;
    let exe = std::env::current_exe().ok()?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg(THUMB_FLAG).arg(path).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().ok()?;
    let mut out = child.stdout.take()?;
    let (done, wait) = std::sync::mpsc::channel::<()>();
    std::thread::scope(|s| {
        // Killing the child closes the pipe, which ends the read below.
        let watchdog = s.spawn(move || {
            let in_time = wait.recv_timeout(THUMB_TIMEOUT).is_ok();
            if !in_time {
                let _ = child.kill();
            }
            in_time && child.wait().is_ok_and(|status| status.success())
        });
        let mut bytes = Vec::new();
        let read = out.by_ref().take(THUMB_MAX_BYTES).read_to_end(&mut bytes).is_ok();
        drop(out);
        let _ = done.send(());
        (watchdog.join().unwrap_or(false) && read).then_some(bytes)
    })
}

/// Read documents in a child process (this same exe with [`WORKER_FLAG`]), at
/// below-normal priority and without a window. Killed if the build is cancelled.
fn content_worker(list: &std::path::Path, cache: &std::path::Path, out: &std::path::Path, cancel: &std::sync::atomic::AtomicBool) -> bool {
    use std::sync::atomic::Ordering;
    let Ok(exe) = std::env::current_exe() else { return false };
    let mut cmd = std::process::Command::new(exe);
    cmd.arg(WORKER_FLAG).arg(list).arg(cache).arg(out).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }
    let Ok(mut child) = cmd.spawn() else {
        log::error!("could not start the document reader process");
        return false;
    };
    // The reader notes every document it starts and finishes: no note for this long
    // while a document is open means it is stuck on that document.
    let log = seek_core::content::reading_log(list);
    let (mut last_len, mut last_change) = (0, std::time::Instant::now());
    loop {
        let len = std::fs::metadata(&log).map_or(0, |m| m.len());
        if len != last_len {
            (last_len, last_change) = (len, std::time::Instant::now());
        }
        let stuck = last_change.elapsed() > WORKER_STALL && {
            last_change = std::time::Instant::now(); // building the index from the cache: look again later
            !seek_core::content::unfinished(&log).is_empty()
        };
        if stuck {
            log::error!("document reader process made no progress for {WORKER_STALL:?}; stopping it");
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    log::error!("document reader process exited with {status}");
                }
                return status.success();
            }
            Ok(None) if !stuck && !cancel.load(Ordering::SeqCst) => std::thread::sleep(std::time::Duration::from_millis(200)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

// ───────────────────────────── app ─────────────────────────────

/// Tray menu; with `update`, an "Update to Seek x.y.z" entry at the top.
fn tray_menu(app: &AppHandle, update: Option<&str>) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    let mut b = MenuBuilder::new(app);
    if let Some(v) = update {
        b = b.text("update", format!("Update to Seek {v}")).separator();
    }
    b.text("open", "Open Seek").text("settings", "Settings…").text("rescan", "Re-index now").separator().text("quit", "Quit Seek").build()
}

fn on_menu(app: &AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
        "open" => show_launcher(app),
        "settings" => open_settings_window(app),
        "rescan" => app.state::<AppState>().engine.request_rescan(false),
        "update" => {
            let h = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = run_update(h.clone()).await {
                    // The launcher shows the reason on its update notice.
                    let _ = h.emit("seek://update-error", e);
                    show_launcher(&h);
                }
            });
        }
        "quit" => {
            app.state::<AppState>().engine.shutdown();
            app.exit(0);
        }
        _ => {}
    }
}

/// Release builds have no console: log to `seek.log` next to the index cache
/// (`%LOCALAPPDATA%\\SeekIndex` on Windows), started fresh each run and capped.
fn init_log() {
    struct Capped(std::fs::File, u64);
    impl std::io::Write for Capped {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.1 >= 4 * 1024 * 1024 {
                return Ok(buf.len()); // full: drop further lines
            }
            self.1 += buf.len() as u64;
            self.0.write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.0.flush()
        }
    }
    let mut b = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"));
    if !cfg!(debug_assertions) {
        if let Some(dir) = Paths::detect().index_cache.parent() {
            let _ = std::fs::create_dir_all(dir);
            if let Ok(f) = std::fs::File::create(dir.join("seek.log")) {
                b.target(env_logger::Target::Pipe(Box::new(Capped(f, 0))));
            }
        }
    }
    b.init();
}

fn main() {
    // The document reader child process: do its work and exit, no window, no log file
    // (the app's own log must not be truncated).
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args.get(1).is_some_and(|a| a == WORKER_FLAG) && args.len() == 5 {
        std::panic::set_hook(Box::new(|_| {})); // parser panics are caught and skipped
        let ok = seek_core::content::run_worker(args[2].as_ref(), args[3].as_ref(), args[4].as_ref());
        std::process::exit(if ok { 0 } else { 1 });
    }
    if args.get(1).is_some_and(|a| a == THUMB_FLAG) && args.len() == 3 {
        use std::io::Write;
        let bmp = seek_core::thumb::shell_thumbnail(&args[2].to_string_lossy());
        let ok = bmp.is_some_and(|b| std::io::stdout().write_all(&b).is_ok());
        std::process::exit(if ok { 0 } else { 1 });
    }
    init_log();
    // Malformed PDFs make the PDF parser panic; those are caught and skipped, so keep the
    // log quiet about them. Every other panic is still reported.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !seek_core::content::in_pdf_parser() {
            default_hook(info);
        }
    }));
    let start_hidden = std::env::args().any(|a| a == "--hidden");
    // Started by an update: let the old version quit first, or the single-instance
    // check below would hand this launch to it.
    let after_update = args.iter().position(|a| a == update::AFTER_UPDATE).and_then(|i| args.get(i + 1)?.to_str()?.parse::<u32>().ok());
    if let Some(pid) = after_update {
        update::wait_for_exit(pid);
    }

    tauri::Builder::default()
        // Must be first: a second launch just summons the running instance.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // Login autostart launches with --hidden: that must not pop the launcher up.
            if !args.iter().any(|a| a == "--hidden") {
                show_launcher(app);
            }
        }))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _shortcut, event| {
                    if event.state() == ShortcutState::Pressed {
                        toggle_launcher(app);
                    }
                })
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .register_asynchronous_uri_scheme_protocol("seekfile", |ctx, req, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || responder.respond(serve_ql_file(&app, &req)));
        })
        .setup(move |app| {
            let engine = Engine::new(Paths::detect());
            let handle = app.handle().clone();
            engine.set_content_worker(Arc::new(content_worker));
            // Only Windows has shell thumbnails; elsewhere the helper would never have one.
            if cfg!(windows) {
                engine.set_thumbnailer(Arc::new(thumbnailer));
            }
            engine.on_status(move |s| {
                let _ = handle.emit("seek://status", s);
            });
            engine.start();
            let combo = engine.settings().hotkey;
            app.manage(AppState {
                engine,
                ql_file: Mutex::new(None),
                ql_gen: Default::default(),
                shortcut: Mutex::new(None),
                #[cfg(windows)]
                double_tap: Mutex::new(None),
                update: Mutex::new(None),
                updating: Default::default(),
                update_checked: Mutex::new(None),
                update_checking: Default::default(),
                update_error: Mutex::new(None),
                just_updated: after_update.is_some(),
                launcher_size: Mutex::new((WIN_W, WIN_H)),
            });
            if let Err(e) = apply_hotkey(app.handle(), &combo) {
                log::warn!("hotkey {combo:?}: {e}; falling back to Ctrl+Space");
                if let Err(e2) = apply_hotkey(app.handle(), &Settings::default().hotkey) {
                    // No way to summon Seek: say so instead of sitting silently in the tray.
                    log::error!("no hotkey could be registered: {e2}");
                    open_settings_window(app.handle());
                }
            }

            let menu = tray_menu(app.handle(), None)?;
            let mut tray = TrayIconBuilder::with_id("seek").tooltip("Seek").menu(&menu).show_menu_on_left_click(false).on_menu_event(on_menu).on_tray_icon_event(|tray, event| {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                    show_launcher(tray.app_handle());
                }
            });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            if !app.state::<AppState>().engine.settings().icon.is_empty() {
                apply_icon(app.handle());
            }

            if !start_hidden {
                show_launcher(app.handle());
            }
            start_update_checks(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::Focused(false) if window.label() == LAUNCHER => hide_launcher(window.app_handle()),
            // The OS switched light/dark (Settings' own forced dark theme is not a system change).
            WindowEvent::ThemeChanged(_) if window.label() == LAUNCHER => {
                let app = window.app_handle();
                let _ = app.emit("seek://system-theme", system_theme_of(app));
            }
            WindowEvent::CloseRequested { api, .. } if window.label() == LAUNCHER => {
                api.prevent_close();
                hide_launcher(window.app_handle());
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            search,
            details,
            quick_look,
            open_item,
            open_with,
            rename_item,
            recycle_item,
            copy_path,
            hide,
            system_theme,
            resize_launcher,
            open_settings,
            close_settings,
            get_state,
            set_settings,
            pick_folder,
            pick_icon,
            icon_data,
            open_index_folder,
            set_autostart,
            rescan,
            update_info,
            get_update_status,
            check_updates_now,
            open_link,
            install_update,
            just_updated
        ])
        .build(tauri::generate_context!())
        .expect("failed to start Seek")
        .run(|app, event| match event {
            tauri::RunEvent::ExitRequested { api, code, .. } => {
                // Closing the settings window must not quit the launcher; only "Quit Seek" does.
                if code.is_none() {
                    api.prevent_exit();
                } else if let Some(state) = app.try_state::<AppState>() {
                    state.engine.shutdown();
                }
            }
            // Log off, shutdown and installer upgrades end the process without
            // ExitRequested: save the index here (shutdown is a no-op the second time).
            tauri::RunEvent::Exit => {
                if let Some(state) = app.try_state::<AppState>() {
                    state.engine.shutdown();
                }
            }
            _ => {}
        });
}

#[cfg(test)]
mod icon_tests {
    use super::decode_icon;

    fn png(color: png::ColorType, w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(color);
        enc.set_depth(png::BitDepth::Eight);
        let per = match color {
            png::ColorType::Grayscale | png::ColorType::Indexed => 1,
            png::ColorType::GrayscaleAlpha => 2,
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
        };
        if color == png::ColorType::Indexed {
            enc.set_palette(vec![200, 10, 20, 0, 0, 255]);
        }
        let mut wr = enc.write_header().unwrap();
        wr.write_image_data(&vec![1; (w * h * per) as usize]).unwrap();
        wr.finish().unwrap();
        out
    }

    /// An ICO holding the given pictures, each `(side, data)`.
    fn ico(pics: &[(u8, Vec<u8>)]) -> Vec<u8> {
        let mut out = vec![0, 0, 1, 0, pics.len() as u8, 0];
        let mut at = 6 + 16 * pics.len();
        for (side, data) in pics {
            out.extend([*side, *side, 0, 0, 1, 0, 32, 0]);
            out.extend((data.len() as u32).to_le_bytes());
            out.extend((at as u32).to_le_bytes());
            at += data.len();
        }
        for (_, data) in pics {
            out.extend(data);
        }
        out
    }

    #[test]
    fn ico_with_non_rgba_pngs_decodes() {
        for color in [png::ColorType::Rgb, png::ColorType::Indexed, png::ColorType::Grayscale, png::ColorType::GrayscaleAlpha, png::ColorType::Rgba] {
            let file = ico(&[(16, png(color, 16, 16)), (48, png(color, 48, 48))]);
            let (w, h, rgba) = decode_icon(&file).unwrap_or_else(|e| panic!("{color:?}: {e}")).expect("PNG picture");
            assert_eq!((w, h), (48, 48), "{color:?}: the largest picture is used");
            assert_eq!(rgba.len(), 48 * 48 * 4);
            if color == png::ColorType::Indexed {
                assert_eq!(&rgba[..4], &[0, 0, 255, 255], "palette entry 1");
            }
        }
        let (w, _, _) = decode_icon(&png(png::ColorType::Rgb, 32, 32)).unwrap().unwrap();
        assert_eq!(w, 32, "a plain PNG works too");
    }

    #[test]
    fn bad_icons_are_refused_not_panicking() {
        assert!(decode_icon(b"hello").is_err());
        assert!(decode_icon(&[0, 0, 1, 0, 0, 0]).is_err(), "no pictures");
        let mut broken = ico(&[(16, png(png::ColorType::Rgb, 16, 16))]);
        broken.truncate(40);
        assert!(decode_icon(&broken).is_err(), "picture runs past the end");
        assert!(decode_icon(&png(png::ColorType::Rgb, 2000, 1)).is_err(), "too large");
        // A BMP picture is left to Tauri.
        assert!(decode_icon(&ico(&[(16, vec![40, 0, 0, 0])])).unwrap().is_none());
    }
}
