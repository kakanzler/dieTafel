//! The tray icon, drawn at runtime: a small blackboard with a red,
//! white-bordered stroke (the app's default pen). Drawing it in code keeps
//! the build free of a resource compiler and makes it crisp at any DPI.

use std::sync::atomic::{AtomicPtr, Ordering::Relaxed};

use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform,
};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, GetSystemMetrics, LoadIconW, HICON, ICONINFO, IDI_APPLICATION,
    SM_CXSMICON,
};

static ICON: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());

/// The tray icon, created once and kept for the life of the process.
pub fn tray_icon() -> HICON {
    let cached = ICON.load(Relaxed);
    if !cached.is_null() {
        return HICON(cached);
    }
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 256) as u32;
    let icon = build(size).unwrap_or_else(|| unsafe {
        LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
    });
    ICON.store(icon.0, Relaxed);
    icon
}

fn paint(r: u8, g: u8, b: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(Color::from_rgba8(r, g, b, 255));
    p.anti_alias = true;
    p
}

fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

fn draw(size: u32) -> Option<Pixmap> {
    let mut pm = Pixmap::new(size, size)?;
    let s = size as f32;
    let id = Transform::identity();

    // Wooden frame, then the green board inside it.
    let frame = rounded_rect(0.5, s * 0.1, s - 1.0, s * 0.8, s * 0.12)?;
    pm.fill_path(&frame, &paint(0x8B, 0x5A, 0x2B), FillRule::Winding, id, None);
    let inset = (s * 0.1).max(1.5);
    let board = Rect::from_xywh(inset, s * 0.1 + inset, s - 2.0 * inset, s * 0.8 - 2.0 * inset)?;
    pm.fill_rect(board, &paint(0x1F, 0x5E, 0x3B), id, None);

    // A wavy red stroke with a white border, as the app draws it.
    let mut pb = PathBuilder::new();
    pb.move_to(s * 0.22, s * 0.62);
    pb.cubic_to(s * 0.35, s * 0.25, s * 0.5, s * 0.75, s * 0.78, s * 0.36);
    let path = pb.finish()?;
    let core = (s * 0.1).max(1.5);
    let border = (s * 0.055).max(1.0);
    for (p, w) in [(paint(0xFF, 0xFF, 0xFF), core + 2.0 * border), (paint(0xE5, 0x1A, 0x1A), core)] {
        let st = Stroke { width: w, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
        pm.stroke_path(&path, &p, &st, id, None);
    }
    Some(pm)
}

fn build(size: u32) -> Option<HICON> {
    let pm = draw(size)?;
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let color = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        // Icons take straight (not premultiplied) alpha in BGRA order.
        let out = std::slice::from_raw_parts_mut(bits as *mut u8, (size * size * 4) as usize);
        for (px, o) in pm.pixels().iter().zip(out.chunks_exact_mut(4)) {
            let c = px.demultiply();
            o.copy_from_slice(&[c.blue(), c.green(), c.red(), c.alpha()]);
        }
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, None);
        let info = ICONINFO { fIcon: true.into(), hbmMask: mask, hbmColor: color, ..Default::default() };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(color);
        let _ = DeleteObject(mask);
        icon
    }
}
