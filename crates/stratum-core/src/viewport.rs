//! Viewport math: pan, pointer-anchored zoom and zoom-to-fit.
//!
//! The mapping from world (canvas) to screen coordinates is
//! `screen = world * zoom + offset`.

pub const MIN_ZOOM: f64 = 0.02;
pub const MAX_ZOOM: f64 = 256.0;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vec2 {
    pub x: f64,
    pub y: f64,
}

impl Vec2 {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Size {
    pub w: f64,
    pub h: f64,
}

impl Size {
    pub const fn new(w: f64, h: f64) -> Self {
        Self { w, h }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    /// Screen-space translation applied after scaling.
    pub offset: Vec2,
    pub zoom: f64,
}

impl Default for Viewport {
    fn default() -> Self {
        Self { offset: Vec2::default(), zoom: 1.0 }
    }
}

fn clamp_zoom(z: f64) -> f64 {
    z.clamp(MIN_ZOOM, MAX_ZOOM)
}

impl Viewport {
    /// Translates the viewport by a screen-space delta.
    pub fn pan(&mut self, delta: Vec2) {
        self.offset.x += delta.x;
        self.offset.y += delta.y;
    }

    /// Multiplies zoom by `factor` (result clamped to [0.02, 256]) keeping the
    /// world point under `pointer_screen` fixed on screen. Non-finite or
    /// non-positive factors are ignored.
    pub fn zoom_at(&mut self, pointer_screen: Point, factor: f64) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let new_zoom = clamp_zoom(self.zoom * factor);
        let wx = (pointer_screen.x - self.offset.x) / self.zoom;
        let wy = (pointer_screen.y - self.offset.y) / self.zoom;
        self.offset.x = pointer_screen.x - wx * new_zoom;
        self.offset.y = pointer_screen.y - wy * new_zoom;
        self.zoom = new_zoom;
    }

    /// Returns a viewport in which `bounds` is fully visible and centred on a
    /// screen of the given size. Zoom is clamped to [0.02, 256].
    pub fn fit(bounds: Rect, screen: Size) -> Viewport {
        let zx = if bounds.w > 0.0 { screen.w / bounds.w } else { f64::INFINITY };
        let zy = if bounds.h > 0.0 { screen.h / bounds.h } else { f64::INFINITY };
        let z = zx.min(zy);
        let zoom = if z.is_finite() { clamp_zoom(z) } else { 1.0 };
        let cx = bounds.x + bounds.w / 2.0;
        let cy = bounds.y + bounds.h / 2.0;
        Viewport {
            offset: Vec2::new(screen.w / 2.0 - cx * zoom, screen.h / 2.0 - cy * zoom),
            zoom,
        }
    }

    pub fn world_to_screen(&self, p: Point) -> Point {
        Point::new(p.x * self.zoom + self.offset.x, p.y * self.zoom + self.offset.y)
    }

    pub fn screen_to_world(&self, p: Point) -> Point {
        Point::new((p.x - self.offset.x) / self.zoom, (p.y - self.offset.y) / self.zoom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pan_translates() {
        let mut v = Viewport::default();
        v.pan(Vec2::new(10.0, -5.0));
        assert_eq!(v.offset, Vec2::new(10.0, -5.0));
    }

    #[test]
    fn zoom_keeps_pointer_fixed_and_clamps() {
        let mut v = Viewport { offset: Vec2::new(30.0, 40.0), zoom: 2.0 };
        let p = Point::new(100.0, 80.0);
        let before = v.screen_to_world(p);
        v.zoom_at(p, 1.5);
        let after = v.screen_to_world(p);
        assert!((before.x - after.x).abs() < 1e-9 && (before.y - after.y).abs() < 1e-9);
        v.zoom_at(p, 1e9);
        assert_eq!(v.zoom, MAX_ZOOM);
        v.zoom_at(p, 1e-12);
        assert_eq!(v.zoom, MIN_ZOOM);
    }

    #[test]
    fn fit_contains_bounds() {
        let b = Rect::new(-100.0, 50.0, 400.0, 200.0);
        let s = Size::new(800.0, 600.0);
        let v = Viewport::fit(b, s);
        let tl = v.world_to_screen(Point::new(b.x, b.y));
        let br = v.world_to_screen(Point::new(b.x + b.w, b.y + b.h));
        assert!(tl.x >= -1e-9 && tl.y >= -1e-9);
        assert!(br.x <= s.w + 1e-9 && br.y <= s.h + 1e-9);
    }
}
