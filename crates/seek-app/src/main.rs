// No console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod hotkey;
#[cfg(windows)]
mod win;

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
const WIN_W: f64 = 1020.0;
const WIN_H: f64 = 800.0;
/// Panel's top edge inside the window (see `.panel { top }` in launcher.css).
const PANEL_TOP: f64 = 40.0;
const RESULT_LIMIT: usize = 100;

struct AppState {
    engine: Arc<Engine>,
    shortcut: Mutex<Option<Shortcut>>,
    #[cfg(windows)]
    double_tap: Mutex<Option<win::DoubleTap>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StateView {
    settings: Settings,
    settings_file: String,
    status: Status,
    platform: &'static str,
    /// Starts at login (read from the OS start-up list, not from settings.toml).
    autostart: bool,
}

fn state_view(engine: &Engine) -> StateView {
    StateView {
        settings: engine.settings(),
        settings_file: display_path(&engine.paths().settings_file.to_string_lossy()),
        status: engine.status(),
        platform: std::env::consts::OS,
        autostart: autostart::is_enabled(),
    }
}

// ───────────────────────────── launcher window ─────────────────────────────

fn launcher(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window(LAUNCHER)
}

/// Centre on the monitor under the mouse, panel 12% from the top (as in the design).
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
    let x = p.x as f64 + (s.width as f64 - WIN_W * scale) / 2.0;
    let y = p.y as f64 + s.height as f64 * 0.12 - PANEL_TOP * scale;
    let _ = w.set_position(PhysicalPosition::new(x.round() as i32, y.max(p.y as f64).round() as i32));
    let _ = w.set_size(LogicalSize::new(WIN_W, WIN_H));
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
        .min_inner_size(1080.0, 720.0)
        .center()
        .theme(Some(tauri::Theme::Dark))
        .background_color(tauri::window::Color(0x12, 0x11, 0x0f, 0xff))
        .build();
    if let Err(e) = built {
        log::error!("settings window: {e}");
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

/// Full-size view for Space. Media is loaded by the web view straight from disk,
/// so only that one file is added to the asset protocol's allow list.
#[tauri::command]
async fn quick_look(app: AppHandle, path: String, kind: Kind) -> Result<QuickLook, String> {
    let p = path.clone();
    let ql = tauri::async_runtime::spawn_blocking(move || seek_core::preview::quick_look(&p, kind)).await.map_err(|e| e.to_string())?;
    if matches!(ql, QuickLook::Media { .. }) {
        app.asset_protocol_scope().allow_file(&path).map_err(|e| e.to_string())?;
    }
    Ok(ql)
}

#[tauri::command]
async fn open_item(app: AppHandle, state: State<'_, AppState>, path: String, name: String, kind: Kind, reveal: bool) -> Result<(), String> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.open(&path, &name, kind, reveal)).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
    let h = app.clone();
    let _ = app.run_on_main_thread(move || hide_launcher(&h));
    Ok(())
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
fn copy_path(path: String) -> Result<(), String> {
    arboard::Clipboard::new().and_then(|mut c| c.set_text(path)).map_err(|e| e.to_string())
}

#[tauri::command]
fn hide(app: AppHandle) {
    hide_launcher(&app);
}

#[tauri::command]
fn open_settings(app: AppHandle) {
    open_settings_window(&app);
}

#[tauri::command]
fn close_settings(app: AppHandle) {
    if let Some(w) = app.get_webview_window(SETTINGS) {
        let _ = w.close();
    }
    show_launcher(&app);
}

#[tauri::command]
fn get_state(state: State<'_, AppState>) -> StateView {
    state_view(&state.engine)
}

#[tauri::command]
async fn set_settings(app: AppHandle, state: State<'_, AppState>, settings: Settings) -> Result<StateView, String> {
    let engine = state.engine.clone();
    let old = engine.settings();
    let mut settings = settings;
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
    let saved = tauri::async_runtime::spawn_blocking(move || engine.update_settings(settings)).await.map_err(|e| e.to_string())?.map_err(|e| format!("Could not save settings: {e}"))?;
    let _ = app.emit("seek://settings", &saved);
    match hotkey_error {
        Some(e) => Err(e),
        None => Ok(state_view(&state.engine)),
    }
}

#[tauri::command]
async fn pick_folder(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let picked = tauri::async_runtime::spawn_blocking(move || app.dialog().file().set_title("Add folder or drive to index").blocking_pick_folder()).await.map_err(|e| e.to_string())?;
    Ok(picked.and_then(|p| p.into_path().ok()).map(|p| display_path(&p.to_string_lossy())))
}

/// Returns whether Seek now starts at login.
#[tauri::command]
fn set_autostart(enabled: bool) -> Result<bool, String> {
    autostart::set(enabled).map_err(|e| format!("Could not change start-up setting: {e}"))
}

#[tauri::command]
fn rescan(state: State<'_, AppState>) {
    state.engine.request_rescan();
}

// ───────────────────────────── app ─────────────────────────────

fn on_menu(app: &AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
        "open" => show_launcher(app),
        "settings" => open_settings_window(app),
        "rescan" => app.state::<AppState>().engine.request_rescan(),
        "quit" => {
            app.state::<AppState>().engine.shutdown();
            app.exit(0);
        }
        _ => {}
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    // Malformed PDFs make the PDF parser panic; those are caught and skipped, so keep the
    // log quiet about them. Every other panic is still reported.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !seek_core::content::in_pdf_parser() {
            default_hook(info);
        }
    }));
    let start_hidden = std::env::args().any(|a| a == "--hidden");

    tauri::Builder::default()
        // Must be first: a second launch just summons the running instance.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_launcher(app)))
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
        .setup(move |app| {
            let engine = Engine::new(Paths::detect());
            let handle = app.handle().clone();
            engine.on_status(move |s| {
                let _ = handle.emit("seek://status", s);
            });
            engine.start();
            let combo = engine.settings().hotkey;
            app.manage(AppState {
                engine,
                shortcut: Mutex::new(None),
                #[cfg(windows)]
                double_tap: Mutex::new(None),
            });
            if let Err(e) = apply_hotkey(app.handle(), &combo) {
                log::warn!("hotkey {combo:?}: {e}; falling back to Ctrl+Space");
                let _ = apply_hotkey(app.handle(), &Settings::default().hotkey);
            }

            let menu = MenuBuilder::new(app).text("open", "Open Seek").text("settings", "Settings…").text("rescan", "Re-index now").separator().text("quit", "Quit Seek").build()?;
            let mut tray = TrayIconBuilder::with_id("seek").tooltip("Seek").menu(&menu).show_menu_on_left_click(false).on_menu_event(on_menu).on_tray_icon_event(|tray, event| {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                    show_launcher(tray.app_handle());
                }
            });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;

            if !start_hidden {
                show_launcher(app.handle());
            }
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::Focused(false) if window.label() == LAUNCHER => hide_launcher(window.app_handle()),
            WindowEvent::CloseRequested { api, .. } if window.label() == LAUNCHER => {
                api.prevent_close();
                hide_launcher(window.app_handle());
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![search, details, quick_look, open_item, open_with, rename_item, recycle_item, copy_path, hide, open_settings, close_settings, get_state, set_settings, pick_folder, set_autostart, rescan])
        .build(tauri::generate_context!())
        .expect("failed to start Seek")
        .run(|app, event| {
            if let tauri::RunEvent::ExitRequested { api, code, .. } = event {
                // Closing the settings window must not quit the launcher; only "Quit Seek" does.
                if code.is_none() {
                    api.prevent_exit();
                } else if let Some(state) = app.try_state::<AppState>() {
                    state.engine.shutdown();
                }
            }
        });
}
