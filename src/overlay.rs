//! Click-through, topmost layered window covering the whole virtual screen.

use std::ffi::c_void;

use windows::core::{w, Result};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
    HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetSystemMetrics, RegisterClassW, SetWindowPos, ShowWindow,
    UpdateLayeredWindow, HWND_TOPMOST, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::canvas::Canvas;

pub struct Overlay {
    hwnd: HWND,
    /// Top-left of the virtual screen, in physical screen coordinates.
    pub origin: POINT,
    mem_dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u8,
    len: usize,
    pub canvas: Canvas,
    pub visible: bool,
}

unsafe extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    DefWindowProcW(hwnd, msg, wp, lp)
}

fn virtual_screen() -> (POINT, u32, u32) {
    unsafe {
        let origin = POINT {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
        };
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1) as u32;
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1) as u32;
        (origin, w, h)
    }
}

impl Overlay {
    pub fn new(instance: HINSTANCE) -> Result<Self> {
        unsafe {
            let class = w!("dieTafelOverlay");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(overlay_proc),
                hInstance: instance,
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassW(&wc);

            let (origin, w, h) = virtual_screen();
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class,
                w!("dieTafel"),
                WS_POPUP,
                origin.x,
                origin.y,
                w as i32,
                h as i32,
                None,
                None,
                instance,
                None,
            )?;

            let mut ov = Overlay {
                hwnd,
                origin,
                mem_dc: HDC::default(),
                bitmap: HBITMAP::default(),
                old_obj: HGDIOBJ::default(),
                bits: std::ptr::null_mut(),
                len: 0,
                canvas: Canvas::new(w, h),
                visible: false,
            };
            ov.create_surface()?;
            Ok(ov)
        }
    }

    fn create_surface(&mut self) -> Result<()> {
        unsafe {
            let (w, h) = (self.canvas.width, self.canvas.height);
            let screen = GetDC(None);
            self.mem_dc = CreateCompatibleDC(screen);
            ReleaseDC(None, screen);

            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32), // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            self.bitmap = CreateDIBSection(self.mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;
            self.old_obj = SelectObject(self.mem_dc, self.bitmap);
            self.bits = bits.cast();
            self.len = w as usize * h as usize * 4;
        }
        Ok(())
    }

    fn destroy_surface(&mut self) {
        unsafe {
            if !self.mem_dc.is_invalid() {
                SelectObject(self.mem_dc, self.old_obj);
                let _ = DeleteObject(self.bitmap);
                let _ = DeleteDC(self.mem_dc);
            }
        }
        self.mem_dc = HDC::default();
        self.bits = std::ptr::null_mut();
        self.len = 0;
    }

    /// Re-read the virtual screen geometry (monitor added/removed, resolution
    /// change). Drawings are discarded.
    pub fn refit(&mut self) -> Result<()> {
        let (origin, w, h) = virtual_screen();
        self.destroy_surface();
        self.origin = origin;
        self.canvas.resize(w, h);
        self.create_surface()?;
        if self.visible {
            self.present();
        }
        Ok(())
    }

    /// Compose the canvas into the DIB and push it to the screen.
    pub fn present(&mut self) {
        if self.bits.is_null() {
            return;
        }
        // SAFETY: `bits` points at the DIB section's pixel memory of `len`
        // bytes, owned by `bitmap`, which lives until destroy_surface.
        let out = unsafe { std::slice::from_raw_parts_mut(self.bits, self.len) };
        self.canvas.compose(out);

        let size = SIZE { cx: self.canvas.width as i32, cy: self.canvas.height as i32 };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            let _ = UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&self.origin),
                Some(&size),
                self.mem_dc,
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }

    pub fn show(&mut self) {
        if self.visible {
            return;
        }
        self.canvas.clear();
        self.visible = true;
        self.present();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE
                    | windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                    | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE,
            );
        }
    }

    pub fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        self.canvas.clear();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        // Push an empty frame so the next show never flashes old strokes.
        self.present();
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        self.destroy_surface();
    }
}
