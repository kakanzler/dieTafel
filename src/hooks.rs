//! Low-level keyboard and mouse hooks.
//!
//! The callbacks run on the main thread while it pumps messages, and must
//! return quickly (LowLevelHooksTimeout). They only decide whether to swallow
//! an event and post a message to the main window; all real work happens in
//! the window procedure. State shared with the rest of the app is atomics, so
//! the hooks never touch the RefCell'd app state.

use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering::Relaxed};

use windows::core::Result;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_LCONTROL, VK_RCONTROL, VK_SHIFT, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, PostMessageW, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION, HHOOK,
    KBDLLHOOKSTRUCT, MSLLHOOKSTRUCT, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP, WM_KEYDOWN, WM_KEYUP,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

pub const MSG_SHOW: u32 = WM_APP + 1;
pub const MSG_HIDE: u32 = WM_APP + 2;
pub const MSG_CLEAR: u32 = WM_APP + 3;
pub const MSG_NEXT_COLOR: u32 = WM_APP + 4;
/// lParam = packed screen point (see `pack` / `unpack`).
pub const MSG_STROKE_BEGIN: u32 = WM_APP + 5;
pub const MSG_STROKE_MOVE: u32 = WM_APP + 6;
pub const MSG_STROKE_END: u32 = WM_APP + 7;

const VK_L: u32 = b'L' as u32;
const VK_P: u32 = b'P' as u32;

/// Main window that receives the posted messages.
static TARGET: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());
/// Whether the overlay is up. Set by the main thread.
pub static ACTIVE: AtomicBool = AtomicBool::new(false);
/// A left-button stroke is in progress (button down was swallowed).
static DRAWING: AtomicBool = AtomicBool::new(false);
/// Virtual-key code whose key-up must be swallowed because we swallowed its
/// key-down (0 = none).
static SWALLOW_UP: AtomicU32 = AtomicU32::new(0);

static KB_HOOK: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());
static MOUSE_HOOK: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());

fn key_down(vk: u16) -> bool {
    unsafe { GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0 }
}

fn post(msg: u32, lp: isize) {
    let hwnd = HWND(TARGET.load(Relaxed));
    unsafe {
        let _ = PostMessageW(hwnd, msg, WPARAM(0), LPARAM(lp));
    }
}

pub fn pack(x: i32, y: i32) -> isize {
    (((y as u32 as u64) << 32) | x as u32 as u64) as isize
}

pub fn unpack(lp: isize) -> (i32, i32) {
    let v = lp as u64;
    (v as u32 as i32, (v >> 32) as u32 as i32)
}

unsafe extern "system" fn keyboard_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let kb = &*(lp.0 as *const KBDLLHOOKSTRUCT);
        let vk = kb.vkCode;
        let msg = wp.0 as u32;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;

        if is_up && vk != 0 && SWALLOW_UP.load(Relaxed) == vk {
            SWALLOW_UP.store(0, Relaxed);
            return LRESULT(1);
        }

        if is_down {
            let active = ACTIVE.load(Relaxed);
            let rctrl = key_down(VK_RCONTROL.0);
            let action = match vk {
                VK_L if rctrl && key_down(VK_SHIFT.0) => active.then_some(MSG_HIDE),
                VK_L if rctrl => Some(MSG_SHOW),
                VK_P if rctrl && active => Some(MSG_CLEAR),
                v if v == VK_TAB.0 as u32 && active && key_down(VK_LCONTROL.0) => {
                    Some(MSG_NEXT_COLOR)
                }
                _ => None,
            };
            if let Some(m) = action {
                SWALLOW_UP.store(vk, Relaxed);
                post(m, 0);
                return LRESULT(1);
            }
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

unsafe extern "system" fn mouse_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && ACTIVE.load(Relaxed) {
        let ms = &*(lp.0 as *const MSLLHOOKSTRUCT);
        let pt = pack(ms.pt.x, ms.pt.y);
        match wp.0 as u32 {
            WM_LBUTTONDOWN if key_down(VK_LCONTROL.0) => {
                DRAWING.store(true, Relaxed);
                post(MSG_STROKE_BEGIN, pt);
                return LRESULT(1);
            }
            WM_MOUSEMOVE if DRAWING.load(Relaxed) => {
                // Let the move through so the cursor follows.
                post(MSG_STROKE_MOVE, pt);
            }
            WM_LBUTTONUP if DRAWING.load(Relaxed) => {
                DRAWING.store(false, Relaxed);
                post(MSG_STROKE_END, pt);
                return LRESULT(1);
            }
            _ => {}
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

pub fn install_keyboard(target: HWND, instance: HINSTANCE) -> Result<()> {
    TARGET.store(target.0, Relaxed);
    let h = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), instance, 0)? };
    KB_HOOK.store(h.0, Relaxed);
    Ok(())
}

/// The mouse hook is only installed while the overlay is up, so the rest of
/// the time no mouse event goes through this process at all.
pub fn install_mouse(instance: HINSTANCE) -> Result<()> {
    if !MOUSE_HOOK.load(Relaxed).is_null() {
        return Ok(());
    }
    let h = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), instance, 0)? };
    MOUSE_HOOK.store(h.0, Relaxed);
    Ok(())
}

pub fn uninstall_mouse() {
    let h = MOUSE_HOOK.swap(std::ptr::null_mut(), Relaxed);
    if !h.is_null() {
        unsafe {
            let _ = UnhookWindowsHookEx(HHOOK(h));
        }
    }
    DRAWING.store(false, Relaxed);
}

pub fn uninstall_all() {
    uninstall_mouse();
    let h = KB_HOOK.swap(std::ptr::null_mut(), Relaxed);
    if !h.is_null() {
        unsafe {
            let _ = UnhookWindowsHookEx(HHOOK(h));
        }
    }
}
