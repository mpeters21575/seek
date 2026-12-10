//! Windows-only helpers: reliable focus stealing and the double-tap Ctrl hook.

use std::sync::mpsc;
use std::time::Duration;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, PostThreadMessageW,
    SetForegroundWindow, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, HC_ACTION, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN,
    WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

/// Windows only lets the foreground app hand out focus. When we are summoned by
/// the keyboard hook (not `RegisterHotKey`), borrow the foreground thread's input
/// queue for a moment so `SetForegroundWindow` is honoured. Must run on the UI thread.
pub fn force_foreground(hwnd: HWND) {
    // SAFETY: plain Win32 calls on a valid window handle owned by this thread.
    unsafe {
        let fg = GetForegroundWindow();
        if fg == hwnd {
            return;
        }
        let fg_thread = GetWindowThreadProcessId(fg, std::ptr::null_mut());
        let me = GetCurrentThreadId();
        if fg_thread != 0 && fg_thread != me {
            AttachThreadInput(me, fg_thread, 1);
            BringWindowToTop(hwnd);
            SetForegroundWindow(hwnd);
            AttachThreadInput(me, fg_thread, 0);
        } else {
            SetForegroundWindow(hwnd);
        }
    }
}

const VK_CONTROL: u32 = 0x11;
const VK_LCONTROL: u32 = 0xA2;
const VK_RCONTROL: u32 = 0xA3;
const TAP_MAX_MS: u32 = 300;
const GAP_MAX_MS: u32 = 400;

#[derive(Default)]
struct Tap {
    held: bool,
    clean: bool,
    down_at: u32,
    last_tap: Option<u32>,
}

thread_local! {
    static STATE: std::cell::RefCell<Tap> = std::cell::RefCell::new(Tap::default());
    static FIRE: std::cell::RefCell<Option<mpsc::Sender<()>>> = const { std::cell::RefCell::new(None) };
}

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for WH_KEYBOARD_LL, lparam points to a KBDLLHOOKSTRUCT.
        let kb = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        let msg = wparam as u32;
        let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        let ctrl = matches!(kb.vkCode, VK_CONTROL | VK_LCONTROL | VK_RCONTROL);
        let fire = STATE.with(|s| {
            let mut s = s.borrow_mut();
            if ctrl && down {
                if !s.held {
                    s.held = true;
                    s.clean = true;
                    s.down_at = kb.time;
                }
            } else if ctrl && up {
                s.held = false;
                if s.clean && kb.time.wrapping_sub(s.down_at) <= TAP_MAX_MS {
                    if s.last_tap.is_some_and(|t| kb.time.wrapping_sub(t) <= GAP_MAX_MS) {
                        s.last_tap = None;
                        return true;
                    }
                    s.last_tap = Some(kb.time);
                } else {
                    s.last_tap = None;
                }
            } else if down {
                // Ctrl+C etc. is not a tap.
                s.clean = false;
                s.last_tap = None;
            }
            false
        });
        if fire {
            FIRE.with(|f| {
                if let Some(tx) = f.borrow().as_ref() {
                    let _ = tx.send(());
                }
            });
        }
    }
    // SAFETY: always pass the event on; we only observe.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// A running keyboard hook; dropping it removes the hook.
pub struct DoubleTap {
    thread_id: u32,
}

impl DoubleTap {
    pub fn start(on_fire: impl Fn() + Send + 'static) -> Option<DoubleTap> {
        let (fire_tx, fire_rx) = mpsc::channel::<()>();
        let (id_tx, id_rx) = mpsc::channel::<Option<u32>>();
        std::thread::Builder::new()
            .name("seek-doubletap".into())
            .spawn(move || {
                FIRE.with(|f| *f.borrow_mut() = Some(fire_tx));
                // SAFETY: installs a low-level hook owned by this thread, which pumps messages until WM_QUIT.
                unsafe {
                    let h = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), GetModuleHandleW(std::ptr::null()), 0);
                    if h.is_null() {
                        let _ = id_tx.send(None);
                        return;
                    }
                    let _ = id_tx.send(Some(GetCurrentThreadId()));
                    let mut msg: MSG = std::mem::zeroed();
                    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    UnhookWindowsHookEx(h);
                }
            })
            .ok()?;
        let thread_id = id_rx.recv_timeout(Duration::from_secs(2)).ok().flatten()?;
        std::thread::spawn(move || {
            while fire_rx.recv().is_ok() {
                on_fire();
            }
        });
        Some(DoubleTap { thread_id })
    }
}

impl Drop for DoubleTap {
    fn drop(&mut self) {
        // SAFETY: posting WM_QUIT to our own hook thread.
        unsafe {
            PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
        }
    }
}
