//! Viewport camera math: pan, zoom around the cursor, pixel-mode zoom steps.
//!
//! World is Y-up; screen is Y-down. `scale` is screen pixels per world unit.

use glam::Vec2;

pub const MIN_SCALE: f32 = 0.02;
pub const MAX_SCALE: f32 = 256.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera2D {
    /// World point shown at the center of the viewport.
    pub center: Vec2,
    pub scale: f32,
}

impl Default for Camera2D {
    fn default() -> Self {
        Self {
            center: Vec2::ZERO,
            scale: 2.0,
        }
    }
}

impl Camera2D {
    /// `view_center` is the screen position of the viewport rect's center.
    pub fn world_to_screen(&self, w: Vec2, view_center: Vec2) -> Vec2 {
        view_center + (w - self.center) * Vec2::new(self.scale, -self.scale)
    }

    pub fn screen_to_world(&self, s: Vec2, view_center: Vec2) -> Vec2 {
        self.center + (s - view_center) * Vec2::new(1.0, -1.0) / self.scale
    }

    /// Drag the world with the mouse: the point under the cursor stays under it.
    pub fn pan_by_screen(&mut self, delta_px: Vec2) {
        self.center -= delta_px * Vec2::new(1.0, -1.0) / self.scale;
    }

    /// Set `scale`, keeping the world point under `cursor` fixed on screen.
    pub fn set_scale_around(&mut self, new_scale: f32, cursor: Vec2, view_center: Vec2) {
        let new_scale = new_scale.clamp(MIN_SCALE, MAX_SCALE);
        let anchor = self.screen_to_world(cursor, view_center);
        self.scale = new_scale;
        // Solve center so that anchor maps back to `cursor`.
        self.center = anchor - (cursor - view_center) * Vec2::new(1.0, -1.0) / new_scale;
    }

    /// Smooth zoom (wheel `amount` in notches, positive = zoom in).
    pub fn zoom_at(&mut self, amount: f32, cursor: Vec2, view_center: Vec2) {
        self.set_scale_around(self.scale * (1.12f32).powf(amount), cursor, view_center);
    }

    /// Pixel mode: whole-number zoom, one step per wheel notch (sign of `amount`).
    pub fn zoom_step_pixel(&mut self, amount: f32, cursor: Vec2, view_center: Vec2) {
        let cur = self.scale.round().max(1.0);
        let next = if amount > 0.0 {
            cur + 1.0
        } else if amount < 0.0 {
            (cur - 1.0).max(1.0)
        } else {
            cur
        };
        self.set_scale_around(next, cursor, view_center);
    }

    /// Round the zoom to a whole number (used when pixel mode is switched on).
    pub fn snap_to_integer(&mut self, view_center: Vec2) {
        self.set_scale_around(self.scale.round().max(1.0), view_center, view_center);
    }

    /// Frame a world-space rectangle in a viewport of `size` pixels.
    pub fn frame(&mut self, min: Vec2, max: Vec2, size: Vec2, pixel_mode: bool) {
        self.center = (min + max) * 0.5;
        let extent = (max - min).max(Vec2::splat(1.0)) * 1.25;
        let mut s = (size.x / extent.x).min(size.y / extent.y);
        if !s.is_finite() || s <= 0.0 {
            s = 1.0;
        }
        if pixel_mode {
            s = s.floor().max(1.0);
        }
        self.scale = s.clamp(MIN_SCALE, MAX_SCALE);
    }
}

/// Add `amount` wheel notches to `acc` and return the whole notches to apply
/// (trackpads send many small deltas; one zoom level per full notch).
pub fn take_notches(acc: &mut f32, amount: f32) -> i32 {
    if !amount.is_finite() {
        return 0;
    }
    *acc += amount;
    let whole = acc.trunc();
    *acc -= whole;
    whole as i32
}

/// Grid spacing in world units: the smallest 1/2/5 x 10^n step that is at
/// least `min_px` pixels wide on screen.
pub fn grid_step(scale: f32, min_px: f32) -> f32 {
    let want = (min_px / scale).max(1e-6);
    let mag = 10f32.powf(want.log10().floor());
    for m in [1.0, 2.0, 5.0, 10.0] {
        if mag * m >= want {
            return mag * m;
        }
    }
    mag * 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: Vec2 = Vec2::new(400.0, 300.0);

    #[test]
    fn roundtrip() {
        let cam = Camera2D {
            center: Vec2::new(10.0, -5.0),
            scale: 3.0,
        };
        let w = Vec2::new(7.0, 9.0);
        let back = cam.screen_to_world(cam.world_to_screen(w, C), C);
        assert!((back - w).length() < 1e-4);
        // Y up: larger world y is higher on screen (smaller screen y).
        assert!(
            cam.world_to_screen(Vec2::new(0.0, 10.0), C).y < cam.world_to_screen(Vec2::ZERO, C).y
        );
    }

    #[test]
    fn zoom_keeps_cursor_world_point() {
        let mut cam = Camera2D::default();
        let cursor = Vec2::new(123.0, 456.0);
        let before = cam.screen_to_world(cursor, C);
        for amt in [1.0, 3.0, -2.0, 0.5] {
            cam.zoom_at(amt, cursor, C);
            let after = cam.screen_to_world(cursor, C);
            assert!((after - before).length() < 1e-3, "{after:?} vs {before:?}");
        }
    }

    #[test]
    fn pixel_zoom_is_integer_and_invariant() {
        let mut cam = Camera2D {
            center: Vec2::ZERO,
            scale: 2.0,
        };
        let cursor = Vec2::new(50.0, 80.0);
        let before = cam.screen_to_world(cursor, C);
        for amt in [1.0, 1.0, -1.0, 1.0] {
            cam.zoom_step_pixel(amt, cursor, C);
            assert_eq!(cam.scale.fract(), 0.0);
            assert!((cam.screen_to_world(cursor, C) - before).length() < 1e-3);
        }
        assert_eq!(cam.scale, 4.0);
        for _ in 0..10 {
            cam.zoom_step_pixel(-1.0, cursor, C);
        }
        assert_eq!(cam.scale, 1.0);
    }

    #[test]
    fn pan_moves_world_with_mouse() {
        let mut cam = Camera2D::default();
        let w = Vec2::new(5.0, 5.0);
        let s0 = cam.world_to_screen(w, C);
        cam.pan_by_screen(Vec2::new(30.0, -10.0));
        let s1 = cam.world_to_screen(w, C);
        assert!((s1 - s0 - Vec2::new(30.0, -10.0)).length() < 1e-4);
    }

    #[test]
    fn wheel_notches_accumulate() {
        let mut acc = 0.0;
        assert_eq!(take_notches(&mut acc, 0.4), 0);
        assert_eq!(take_notches(&mut acc, 0.4), 0);
        assert_eq!(take_notches(&mut acc, 0.4), 1);
        assert_eq!(take_notches(&mut acc, -2.5), -2);
        assert_eq!(take_notches(&mut acc, f32::NAN), 0);
    }

    #[test]
    fn grid_steps() {
        assert_eq!(grid_step(1.0, 20.0), 20.0);
        assert_eq!(grid_step(10.0, 20.0), 2.0);
        assert_eq!(grid_step(100.0, 20.0), 0.2);
        assert!(grid_step(0.5, 20.0) * 0.5 >= 20.0);
    }

    #[test]
    fn frame_fits() {
        let mut cam = Camera2D::default();
        cam.frame(
            Vec2::new(-50.0, 0.0),
            Vec2::new(50.0, 100.0),
            Vec2::new(800.0, 600.0),
            true,
        );
        assert_eq!(cam.scale.fract(), 0.0);
        assert_eq!(cam.center, Vec2::new(0.0, 50.0));
    }
}
