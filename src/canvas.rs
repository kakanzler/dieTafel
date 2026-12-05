//! Stroke rendering with tiny-skia.
//!
//! Buffers are premultiplied BGRA (the layout a 32bpp DIB uses). tiny-skia
//! works in premultiplied RGBA, so colours are handed to it with red and blue
//! swapped; the bytes it writes are then already in DIB order.

use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, PixmapMut, Stroke, Transform};

/// Width of the coloured core of a line, in physical pixels.
const CORE_WIDTH: f32 = 4.0;
/// Width of the border on each side of the core.
const BORDER_WIDTH: f32 = 2.0;

/// (core, border) as RGB.
const PALETTE: [([u8; 3], [u8; 3]); 5] = [
    ([0xE5, 0x1A, 0x1A], [0xFF, 0xFF, 0xFF]), // red, white border
    ([0x1E, 0x5B, 0xFF], [0xFF, 0xFF, 0xFF]), // blue, white border
    ([0xFF, 0xD8, 0x00], [0x00, 0x00, 0x00]), // yellow, black border
    ([0xFF, 0xFF, 0xFF], [0x00, 0x00, 0x00]), // white, black border
    ([0x00, 0x00, 0x00], [0xFF, 0xFF, 0xFF]), // black, white border
];

pub struct Canvas {
    pub width: u32,
    pub height: u32,
    /// Committed strokes.
    base: Vec<u8>,
    /// Points of the stroke being drawn, in canvas coordinates.
    stroke: Vec<(f32, f32)>,
    color: usize,
}

impl Canvas {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            base: vec![0; width as usize * height as usize * 4],
            stroke: Vec::new(),
            color: 0,
        }
    }

    /// Change size, dropping everything drawn. The colour is kept.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        self.base = vec![0; width as usize * height as usize * 4];
        self.stroke.clear();
    }

    pub fn next_color(&mut self) {
        self.color = (self.color + 1) % PALETTE.len();
    }

    pub fn clear(&mut self) {
        self.base.fill(0);
        self.stroke.clear();
    }

    pub fn is_drawing(&self) -> bool {
        !self.stroke.is_empty()
    }

    pub fn begin(&mut self, x: f32, y: f32) {
        self.stroke.clear();
        self.stroke.push((x, y));
    }

    pub fn extend(&mut self, x: f32, y: f32) {
        if self.stroke.is_empty() {
            return;
        }
        if let Some(&(lx, ly)) = self.stroke.last() {
            if (lx - x).abs() < 0.5 && (ly - y).abs() < 0.5 {
                return;
            }
        }
        self.stroke.push((x, y));
    }

    /// Bake the current stroke into the committed layer.
    pub fn end(&mut self) {
        if self.stroke.is_empty() {
            return;
        }
        let (w, h) = (self.width, self.height);
        if let Some(mut pm) = PixmapMut::from_bytes(&mut self.base, w, h) {
            draw_stroke(&mut pm, &self.stroke, self.color);
        }
        self.stroke.clear();
    }

    /// Compose committed strokes plus the in-progress one into `out`
    /// (must be width*height*4 bytes).
    pub fn compose(&self, out: &mut [u8]) {
        out.copy_from_slice(&self.base);
        if self.stroke.is_empty() {
            return;
        }
        if let Some(mut pm) = PixmapMut::from_bytes(out, self.width, self.height) {
            draw_stroke(&mut pm, &self.stroke, self.color);
        }
    }
}

/// tiny-skia colour from RGB, with R and B swapped for BGRA output.
fn bgra(rgb: [u8; 3]) -> Color {
    Color::from_rgba8(rgb[2], rgb[1], rgb[0], 255)
}

fn paint(rgb: [u8; 3]) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(bgra(rgb));
    p.anti_alias = true;
    p
}

fn draw_stroke(pm: &mut PixmapMut, pts: &[(f32, f32)], color: usize) {
    let (core, border) = PALETTE[color];
    let outer_w = CORE_WIDTH + 2.0 * BORDER_WIDTH;

    if pts.len() == 1 {
        // A click without movement: draw a dot.
        let (x, y) = pts[0];
        for (rgb, w) in [(border, outer_w), (core, CORE_WIDTH)] {
            if let Some(path) = PathBuilder::from_circle(x, y, w / 2.0) {
                pm.fill_path(&path, &paint(rgb), FillRule::Winding, Transform::identity(), None);
            }
        }
        return;
    }

    let mut pb = PathBuilder::new();
    pb.move_to(pts[0].0, pts[0].1);
    for &(x, y) in &pts[1..] {
        pb.line_to(x, y);
    }
    let Some(path) = pb.finish() else { return };

    for (rgb, w) in [(border, outer_w), (core, CORE_WIDTH)] {
        let stroke = Stroke {
            width: w,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &paint(rgb), &stroke, Transform::identity(), None);
    }
}
