#![windows_subsystem = "windows"]

//! dieTafel: draw on the Windows desktop.
//!
//! Right Ctrl+L        show the board
//! Right Ctrl+Shift+L  hide it (drawings are discarded)
//! Left Ctrl + drag    draw (other mouse input passes through)
//! Left Ctrl+Tab       next colour
//! Right Ctrl+P        clear everything

mod canvas;
mod hooks;
mod icon;
mod overlay;
mod tray;

use std::cell::RefCell;

use windows::core::{w, Result};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PostMessageW,
    PostQuitMessage, RegisterClassW, RegisterWindowMessageW, TranslateMessage, MSG, WM_APP,
    WM_CONTEXTMENU, WM_DESTROY, WM_DISPLAYCHANGE, WM_RBUTTONUP, WNDCLASSW, WS_EX_TOOLWINDOW,
    WS_OVERLAPPED,
};

use hooks::*;
use overlay::Overlay;

/// Posted to ourselves to redraw once after a burst of mouse moves.
const MSG_RENDER: u32 = WM_APP + 50;

struct App {
    instance: HINSTANCE,
    overlay: Overlay,
    render_pending: bool,
    taskbar_created: u32,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    // try_borrow: a message re-entering the window procedure while the app
    // is borrowed (e.g. a cross-thread SendMessage during SetWindowPos) is
    // skipped instead of panicking.
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

impl App {
    fn to_canvas(&self, lp: LPARAM) -> (f32, f32) {
        let (x, y) = unpack(lp.0);
        let o = self.overlay.origin;
        ((x - o.x) as f32, (y - o.y) as f32)
    }

    fn request_render(&mut self, hwnd: HWND) {
        if !self.render_pending {
            self.render_pending = true;
            unsafe {
                let _ = PostMessageW(hwnd, MSG_RENDER, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn set_active(&mut self, on: bool) {
        ACTIVE.store(on, std::sync::atomic::Ordering::Relaxed);
        if on {
            let _ = install_mouse(self.instance);
            self.overlay.show();
        } else {
            uninstall_mouse();
            self.overlay.hide();
        }
    }
}

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        MSG_SHOW => {
            with_app(|a| a.set_active(true));
        }
        MSG_HIDE => {
            with_app(|a| a.set_active(false));
        }
        MSG_CLEAR => {
            with_app(|a| {
                a.overlay.canvas.clear();
                a.overlay.present();
            });
        }
        MSG_NEXT_COLOR => {
            with_app(|a| a.overlay.canvas.next_color());
        }
        MSG_STROKE_BEGIN => {
            with_app(|a| {
                let (x, y) = a.to_canvas(lp);
                a.overlay.canvas.begin(x, y);
                a.request_render(hwnd);
            });
        }
        MSG_STROKE_MOVE => {
            with_app(|a| {
                let (x, y) = a.to_canvas(lp);
                a.overlay.canvas.extend(x, y);
                a.request_render(hwnd);
            });
        }
        MSG_STROKE_END => {
            with_app(|a| {
                let (x, y) = a.to_canvas(lp);
                a.overlay.canvas.extend(x, y);
                a.overlay.canvas.end();
                a.overlay.present();
            });
        }
        MSG_RENDER => {
            with_app(|a| {
                a.render_pending = false;
                if a.overlay.visible && a.overlay.canvas.is_drawing() {
                    a.overlay.present();
                }
            });
        }
        WM_DISPLAYCHANGE => {
            with_app(|a| {
                let _ = a.overlay.refit();
            });
        }
        tray::MSG_TRAY => {
            let event = (lp.0 & 0xFFFF) as u32;
            if (event == WM_RBUTTONUP || event == WM_CONTEXTMENU) && tray::menu(hwnd) {
                let _ = DestroyWindow(hwnd);
            }
        }
        WM_DESTROY => {
            hooks::uninstall_all();
            tray::remove(hwnd);
            PostQuitMessage(0);
        }
        _ => {
            // Explorer restarted: put the tray icon back.
            if with_app(|a| a.taskbar_created == msg) == Some(true) {
                tray::add(hwnd);
            }
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
    }
    LRESULT(0)
}

fn run() -> Result<()> {
    unsafe {
        // One instance per session. The handle is intentionally leaked; the
        // OS releases it when the process exits.
        let _mutex = CreateMutexW(None, true, w!("Local\\dieTafel.singleton"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(());
        }

        // Physical pixels everywhere, so hook coordinates match the bitmap.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let instance: HINSTANCE = GetModuleHandleW(None)?.into();

        let class = w!("dieTafelMain");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(main_proc),
            hInstance: instance,
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassW(&wc);
        // Hidden top-level window (never shown): message target for the
        // hooks and the tray icon.
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            w!("dieTafel"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            instance,
            None,
        )?;

        let overlay = Overlay::new(instance)?;
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        APP.with(|a| {
            *a.borrow_mut() = Some(App { instance, overlay, render_pending: false, taskbar_created })
        });

        tray::add(hwnd);
        install_keyboard(hwnd, instance)?;

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        APP.with(|a| a.borrow_mut().take());
    }
    Ok(())
}

fn main() {
    let _ = run();
}
