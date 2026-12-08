//! Clip groups: the coverage of a base slot, rasterised on the CPU.
//!
//! A clipping slot (`clip_to_below`) is drawn only where its base slot drew, with its alpha
//! multiplied by the base's coverage there. The base is rasterised once per frame into a small
//! single-channel mask (one texel per art pixel by default, sampled at pixel centres exactly like
//! `petunia_bake::render` does); the clipping slots then sample it by skeleton-space position in
//! their fragment shader. This works for sprites, cels and skinned meshes alike.

use glam::{DVec2, Vec2};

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

impl Default for Coverage {
    fn default() -> Self {
        Self::empty()
    }
}

impl Coverage {
    /// A mask with no texels (a reusable buffer for [`rasterize_coverage_into`]).
    pub fn empty() -> Self {
        Self {
            left: 0.0,
            top: 0.0,
            width: 0,
            height: 0,
            scale: 1,
            data: Vec::new(),
        }
    }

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
    let mut out = Coverage::empty();
    rasterize_coverage_into(base, page_size, alpha_at, scale, &mut out).then_some(out)
}

/// Like [`rasterize_coverage`], reusing `out`'s buffer. Returns `false` (leaving `out`
/// unspecified) when nothing is covered or the base is too large.
pub fn rasterize_coverage_into(
    base: &DrawSlot,
    page_size: [u32; 2],
    alpha_at: &dyn Fn(u32, u32) -> u8,
    scale: u32,
    out: &mut Coverage,
) -> bool {
    let scale = scale.max(1);
    let (mut min, mut max) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
    for p in &base.positions {
        min = min.min(*p);
        max = max.max(*p);
    }
    if !(min.is_finite() && max.is_finite()) || min.x > max.x {
        return false;
    }
    let sc = scale as f32;
    let left = min.x.floor();
    let top = max.y.ceil();
    let width = ((max.x.ceil() - left) * sc) as u32;
    let height = ((top - min.y.floor()) * sc) as u32;
    if width == 0 || height == 0 || width > MAX_MASK_EDGE || height > MAX_MASK_EDGE {
        return false;
    }
    out.data.clear();
    out.data.resize(width as usize * height as usize, 0);
    let data = &mut out.data;
    let (pw, ph) = (page_size[0] as f64, page_size[1] as f64);
    let base_alpha = base.color[3];
    let mut any = false;
    let (left64, top64, sc64) = (left as f64, top as f64, sc as f64);
    let d = |p: Vec2| DVec2::new(p.x as f64, p.y as f64);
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
        let (a, mut b, mut c) = (d(p0), d(p1), d(p2));
        let (ua, mut ub, mut uc) = (d(u0), d(u1), d(u2));
        // Counter-clockwise (y up) so that every edge function is positive inside.
        let mut area = edge(a, b, c);
        if !area.is_finite() || area.abs() < 1e-12 {
            continue;
        }
        if area < 0.0 {
            std::mem::swap(&mut b, &mut c);
            std::mem::swap(&mut ub, &mut uc);
            area = -area;
        }
        let (own_ab, own_bc, own_ca) = (edge_owns(a, b), edge_owns(b, c), edge_owns(c, a));
        let tmin = a.min(b).min(c);
        let tmax = a.max(b).max(c);
        let x0 = (((tmin.x - left64) * sc64).floor() as i64 - 1).max(0);
        let x1 = (((tmax.x - left64) * sc64).ceil() as i64 + 1).min(width as i64);
        let y0 = (((top64 - tmax.y) * sc64).floor() as i64 - 1).max(0);
        let y1 = (((top64 - tmin.y) * sc64).ceil() as i64 + 1).min(height as i64);
        for y in y0..y1 {
            for x in x0..x1 {
                let p = DVec2::new(
                    left64 + (x as f64 + 0.5) / sc64,
                    top64 - (y as f64 + 0.5) / sc64,
                );
                let (e_bc, e_ca, e_ab) = (edge(b, c, p), edge(c, a, p), edge(a, b, p));
                let inside = |e: f64, own: bool| e > 0.0 || (e == 0.0 && own);
                if !(inside(e_bc, own_bc) && inside(e_ca, own_ca) && inside(e_ab, own_ab)) {
                    continue;
                }
                let uv = (ua * e_bc + ub * e_ca + uc * e_ab) / area;
                let tx = (uv.x * pw).floor().clamp(0.0, (page_size[0] - 1) as f64) as u32;
                let ty = (uv.y * ph).floor().clamp(0.0, (page_size[1] - 1) as f64) as u32;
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
    out.left = left;
    out.top = top;
    out.width = width;
    out.height = height;
    out.scale = scale;
    any
}

/// Signed edge function of `p` against the edge `a -> b` (positive on the left).
fn edge(a: DVec2, b: DVec2, p: DVec2) -> f64 {
    (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
}

/// The baker's fill rule (`petunia_bake::render::edge_owns`) for a counter-clockwise triangle in
/// Y-up space: a pixel centre exactly on an edge belongs to the triangle only for edges pointing
/// down, or flat edges pointing right, so a shared edge draws exactly once.
fn edge_owns(a: DVec2, b: DVec2) -> bool {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    dy < 0.0 || (dy == 0.0 && dx > 0.0)
}
