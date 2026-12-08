//! Clip groups: the coverage of a base slot, rasterised on the CPU.
//!
//! A clipping slot (`clip_to_below`) is drawn only where its base slot drew, with its alpha
//! multiplied by the base's coverage there. The base is rasterised once per frame into a small
//! single-channel mask (one texel per art pixel by default, sampled at pixel centres exactly like
//! `petunia_bake::render` does); the clipping slots then sample it by skeleton-space position in
//! their fragment shader. This works for sprites, cels and skinned meshes alike.

use glam::Vec2;

use crate::draw::DrawSlot;

/// Largest mask edge in texels; bigger bases are not masked (the clip layer is hidden).
pub const MAX_MASK_EDGE: u32 = 4096;

/// Coverage of one base slot over a skeleton-space pixel grid.
#[derive(Clone, PartialEq, Debug)]
pub struct Coverage {
    /// Skeleton-space x of the left edge of texel column 0.
    pub left: f32,
    /// Skeleton-space y of the top edge of texel row 0 (rows go down, i.e. towards `-y`).
    pub top: f32,
    pub width: u32,
    pub height: u32,
    /// Texels per skeleton unit (`1` means one texel per art pixel).
    pub scale: u32,
    /// `width * height` coverage values, row 0 on top.
    pub data: Vec<u8>,
}

impl Coverage {
    /// Coverage at a skeleton-space point (`0` outside the mask).
    pub fn sample(&self, p: Vec2) -> f32 {
        let fx = (p.x - self.left) * self.scale as f32;
        let fy = (self.top - p.y) * self.scale as f32;
        if fx < 0.0 || fy < 0.0 {
            return 0.0;
        }
        let (x, y) = (fx as u32, fy as u32);
        if x >= self.width || y >= self.height {
            return 0.0;
        }
        self.data[(y * self.width + x) as usize] as f32 / 255.0
    }
}

/// Rasterise `base` into a coverage mask. `alpha_at(page, x, y)` is the page texel alpha
/// (`0..=255`); `page_size` the page size in texels. Returns `None` when nothing is covered or
/// the base is too large.
pub fn rasterize_coverage(
    base: &DrawSlot,
    page_size: [u32; 2],
    alpha_at: &dyn Fn(u32, u32) -> u8,
    scale: u32,
) -> Option<Coverage> {
    let scale = scale.max(1);
    let (mut min, mut max) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
    for p in &base.positions {
        min = min.min(*p);
        max = max.max(*p);
    }
    if !(min.is_finite() && max.is_finite()) || min.x > max.x {
        return None;
    }
    let sc = scale as f32;
    let left = min.x.floor();
    let top = max.y.ceil();
    let width = ((max.x.ceil() - left) * sc) as u32;
    let height = ((top - min.y.floor()) * sc) as u32;
    if width == 0 || height == 0 || width > MAX_MASK_EDGE || height > MAX_MASK_EDGE {
        return None;
    }
    let mut data = vec![0u8; width as usize * height as usize];
    let (pw, ph) = (page_size[0] as f32, page_size[1] as f32);
    let base_alpha = base.color[3];
    let mut any = false;
    for tri in base.indices.as_chunks::<3>().0 {
        let (Some(&p0), Some(&p1), Some(&p2)) = (
            base.positions.get(tri[0] as usize),
            base.positions.get(tri[1] as usize),
            base.positions.get(tri[2] as usize),
        ) else {
            continue;
        };
        let (u0, u1, u2) = (
            base.uvs[tri[0] as usize],
            base.uvs[tri[1] as usize],
            base.uvs[tri[2] as usize],
        );
        // Counter-clockwise (y up) so that every edge function is positive inside.
        let area2 = (p1 - p0).perp_dot(p2 - p0);
        if area2.abs() < 1e-12 || !area2.is_finite() {
            continue;
        }
        let ((a, ua), (b, ub), (c, uc)) = if area2 > 0.0 {
            ((p0, u0), (p1, u1), (p2, u2))
        } else {
            ((p0, u0), (p2, u2), (p1, u1))
        };
        let area2 = area2.abs();
        let edge =
            |s: Vec2, t: Vec2, p: Vec2| (t.x - s.x) * (p.y - s.y) - (t.y - s.y) * (p.x - s.x);
        // Top-left fill rule (y up: left edges run down, top edges run left), so a pixel centre
        // exactly on a shared or outer edge is drawn once, like the baker's half-open texels.
        let top_left = |s: Vec2, t: Vec2| t.y < s.y || (t.y == s.y && t.x < s.x);
        let (tl_bc, tl_ca, tl_ab) = (top_left(b, c), top_left(c, a), top_left(a, b));
        const EPS: f32 = 1e-5;
        let ok = |e: f32, tl: bool| e > EPS || (e >= -EPS && tl);
        let tmin = a.min(b).min(c);
        let tmax = a.max(b).max(c);
        let x0 = (((tmin.x - left) * sc).floor() as i64 - 1).max(0);
        let x1 = (((tmax.x - left) * sc).ceil() as i64 + 1).min(width as i64);
        let y0 = (((top - tmax.y) * sc).floor() as i64 - 1).max(0);
        let y1 = (((top - tmin.y) * sc).ceil() as i64 + 1).min(height as i64);
        for y in y0..y1 {
            for x in x0..x1 {
                let p = Vec2::new(left + (x as f32 + 0.5) / sc, top - (y as f32 + 0.5) / sc);
                let (e0, e1, e2) = (edge(b, c, p), edge(c, a, p), edge(a, b, p));
                if !(ok(e0, tl_bc) && ok(e1, tl_ca) && ok(e2, tl_ab)) {
                    continue;
                }
                let uv = (ua * e0 + ub * e1 + uc * e2) / area2;
                let tx = ((uv.x * pw).floor().max(0.0) as u32).min(page_size[0] - 1);
                let ty = ((uv.y * ph).floor().max(0.0) as u32).min(page_size[1] - 1);
                let al = alpha_at(tx, ty);
                if al == 0 {
                    continue;
                }
                let v = (al as f32 * base_alpha).round() as u8;
                let cell = &mut data[y as usize * width as usize + x as usize];
                if v > *cell {
                    *cell = v;
                    any = true;
                }
            }
        }
    }
    any.then_some(Coverage {
        left,
        top,
        width,
        height,
        scale,
        data,
    })
}
