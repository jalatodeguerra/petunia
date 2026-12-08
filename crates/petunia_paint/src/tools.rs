//! Pixel-art tools over a [`Canvas`]: pencil (with pixel-perfect mode), line, rectangle,
//! ellipse, eraser, flood fill, colour picker and selection move/copy.
//!
//! Coordinates are integer cel pixels. Every write goes through the canvas, so a selection mask
//! on the canvas clips all tools.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use glam::IVec2;

use crate::color::Rgba;
use crate::selection::{PixelRect, Selection};
use crate::session::Canvas;

/// What a tool puts down.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ink {
    /// Composite this colour over the pixel (replaces it when opaque).
    Color(Rgba),
    /// Make pixels fully transparent.
    Erase,
}

fn apply_ink(canvas: &mut Canvas<'_>, p: IVec2, ink: Ink) {
    match ink {
        Ink::Color(c) => canvas.blend(p.x, p.y, c),
        Ink::Erase => canvas.erase(p.x, p.y),
    }
}

/// Pixels covered by a square stamp of `size` centred (as far as possible) on `p`.
fn stamp_pixels(p: IVec2, size: u32, out: &mut BTreeSet<(i32, i32)>) {
    let size = size.max(1) as i32;
    let o = p - IVec2::splat((size - 1) / 2);
    for dy in 0..size {
        for dx in 0..size {
            out.insert((o.y + dy, o.x + dx));
        }
    }
}

/// Draw each pixel of `points` once (stamped to `size`), so overlapping stamps never composite
/// twice.
pub fn draw_pixels(canvas: &mut Canvas<'_>, points: &[IVec2], size: u32, ink: Ink) {
    let mut set = BTreeSet::new();
    for p in points {
        stamp_pixels(*p, size, &mut set);
    }
    for (y, x) in set {
        apply_ink(canvas, IVec2::new(x, y), ink);
    }
}

// ---------------------------------------------------------------------------------- geometry

/// Bresenham line from `a` to `b`, both endpoints included.
pub fn bresenham(a: IVec2, b: IVec2) -> Vec<IVec2> {
    let (mut x, mut y) = (a.x as i64, a.y as i64);
    let (x1, y1) = (b.x as i64, b.y as i64);
    let dx = (x1 - x).abs();
    let dy = -(y1 - y).abs();
    let sx = if x < x1 { 1 } else { -1 };
    let sy = if y < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    let mut out = Vec::with_capacity(dx.max(-dy) as usize + 1);
    loop {
        out.push(IVec2::new(x as i32, y as i32));
        if x == x1 && y == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x += sx;
        }
        if e2 <= dx {
            err += dx;
            y += sy;
        }
    }
    out
}

/// Outline pixels of the rectangle spanned by corner pixels `a` and `b` (inclusive).
pub fn rect_outline(a: IVec2, b: IVec2) -> Vec<IVec2> {
    let r = PixelRect::from_corners(a, b);
    let (x0, y0) = (r.x, r.y);
    let (x1, y1) = (r.x + r.w as i32 - 1, r.y + r.h as i32 - 1);
    let mut out = Vec::new();
    for x in x0..=x1 {
        out.push(IVec2::new(x, y0));
        if y1 != y0 {
            out.push(IVec2::new(x, y1));
        }
    }
    for y in y0 + 1..y1 {
        out.push(IVec2::new(x0, y));
        if x1 != x0 {
            out.push(IVec2::new(x1, y));
        }
    }
    out
}

/// Every pixel of the rectangle spanned by corner pixels `a` and `b` (inclusive).
pub fn rect_filled(a: IVec2, b: IVec2) -> Vec<IVec2> {
    let r = PixelRect::from_corners(a, b);
    let mut out = Vec::with_capacity(r.w as usize * r.h as usize);
    for y in r.y..r.y + r.h as i32 {
        for x in r.x..r.x + r.w as i32 {
            out.push(IVec2::new(x, y));
        }
    }
    out
}

/// Largest side (in pixels) of the box an ellipse may be computed for.
pub const MAX_SHAPE_SIDE: u32 = 16384;

/// Largest number of pixels a filled ellipse may cover.
pub const MAX_SHAPE_PIXELS: u64 = 1 << 24;

/// Outline pixels of the ellipse inscribed in the box spanned by corner pixels `a` and `b`
/// (inclusive), by the midpoint algorithm. `None` if a side of the box is longer than
/// [`MAX_SHAPE_SIDE`].
pub fn ellipse_outline(a: IVec2, b: IVec2) -> Option<Vec<IVec2>> {
    let r = PixelRect::from_corners(a, b);
    if r.w > MAX_SHAPE_SIDE || r.h > MAX_SHAPE_SIDE {
        return None;
    }
    let mut x0 = r.x as i64;
    let mut x1 = r.x as i64 + r.w as i64 - 1;
    let mut y0 = r.y as i64;
    let y1_in = r.y as i64 + r.h as i64 - 1;
    let wa = x1 - x0;
    let wb = y1_in - y0;
    let b1 = wb & 1;
    let mut dx = 4 * (1 - wa) * wb * wb;
    let mut dy = 4 * (b1 + 1) * wa * wa;
    let mut err = dx + dy + b1 * wa * wa;
    y0 += (wb + 1) / 2;
    let mut y1 = y0 - b1;
    let a8 = 8 * wa * wa;
    let b8 = 8 * wb * wb;
    let mut out = Vec::new();
    let mut plot = |x: i64, y: i64| out.push(IVec2::new(x as i32, y as i32));
    loop {
        plot(x1, y0);
        plot(x0, y0);
        plot(x0, y1);
        plot(x1, y1);
        let e2 = 2 * err;
        if e2 <= dy {
            y0 += 1;
            y1 -= 1;
            dy += a8;
            err += dy;
        }
        if e2 >= dx || 2 * err > dy {
            x0 += 1;
            x1 -= 1;
            dx += b8;
            err += dx;
        }
        if x0 > x1 {
            break;
        }
    }
    // Flat ellipses: finish the tips.
    while y0 - y1 < wb {
        plot(x0 - 1, y0);
        plot(x1 + 1, y0);
        y0 += 1;
        plot(x0 - 1, y1);
        plot(x1 + 1, y1);
        y1 -= 1;
    }
    Some(out)
}

/// Every pixel of the ellipse inscribed in the box spanned by `a` and `b` (inclusive). `None` if
/// a side is longer than [`MAX_SHAPE_SIDE`] or the box holds more than [`MAX_SHAPE_PIXELS`].
pub fn ellipse_filled(a: IVec2, b: IVec2) -> Option<Vec<IVec2>> {
    let r = PixelRect::from_corners(a, b);
    if r.w as u64 * r.h as u64 > MAX_SHAPE_PIXELS {
        return None;
    }
    let outline = ellipse_outline(a, b)?;
    let mut spans: std::collections::BTreeMap<i32, (i32, i32)> = Default::default();
    for p in &outline {
        let e = spans.entry(p.y).or_insert((p.x, p.x));
        e.0 = e.0.min(p.x);
        e.1 = e.1.max(p.x);
    }
    let mut out = Vec::new();
    for (y, (lo, hi)) in spans {
        for x in lo..=hi {
            out.push(IVec2::new(x, y));
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------------------- shapes

/// Draw a Bresenham line.
pub fn line(canvas: &mut Canvas<'_>, a: IVec2, b: IVec2, ink: Ink, size: u32) {
    draw_pixels(canvas, &bresenham(a, b), size, ink);
}

/// Draw a rectangle between corner pixels `a` and `b` (inclusive).
pub fn rectangle(canvas: &mut Canvas<'_>, a: IVec2, b: IVec2, ink: Ink, size: u32, filled: bool) {
    let pts = if filled {
        rect_filled(a, b)
    } else {
        rect_outline(a, b)
    };
    draw_pixels(canvas, &pts, if filled { 1 } else { size }, ink);
}

/// Draw an ellipse inscribed in the box between corner pixels `a` and `b` (inclusive). Draws
/// nothing if the box is larger than the limits of [`ellipse_outline`] / [`ellipse_filled`].
pub fn ellipse(canvas: &mut Canvas<'_>, a: IVec2, b: IVec2, ink: Ink, size: u32, filled: bool) {
    let pts = if filled {
        ellipse_filled(a, b)
    } else {
        ellipse_outline(a, b)
    };
    let Some(pts) = pts else {
        return;
    };
    draw_pixels(canvas, &pts, if filled { 1 } else { size }, ink);
}

// ---------------------------------------------------------------------------------- pencil

/// True when `b` is the corner of an L: `a -> b` and `b -> c` are unit steps at right angles.
fn is_l_corner(a: IVec2, b: IVec2, c: IVec2) -> bool {
    let d1 = b - a;
    let d2 = c - b;
    d1.abs().element_sum() == 1 && d2.abs().element_sum() == 1 && d1.dot(d2) == 0
}

/// Remove the corner pixel of every L-shaped step from a connected path (Aseprite's
/// pixel-perfect filter). Consecutive duplicates are dropped first.
pub fn pixel_perfect(path: &[IVec2]) -> Vec<IVec2> {
    let mut out: Vec<IVec2> = Vec::with_capacity(path.len());
    for &p in path {
        if out.last() == Some(&p) {
            continue;
        }
        if out.len() >= 2 && is_l_corner(out[out.len() - 2], out[out.len() - 1], p) {
            out.pop();
        }
        out.push(p);
    }
    out
}

/// A freehand pencil stroke. Feed it the pixel under the pointer on every move; gaps are
/// bridged with Bresenham lines. In pixel-perfect mode (1 pixel wide only) L-shaped corners are
/// removed as the stroke goes, restoring the original pixel.
#[derive(Clone, Debug)]
pub struct PencilStroke {
    pub ink: Ink,
    pub size: u32,
    pub pixel_perfect: bool,
    last_input: Option<IVec2>,
    kept: Vec<IVec2>,
    /// How many times each pixel occurs in `kept`.
    kept_count: HashMap<IVec2, u32>,
    painted: BTreeSet<(i32, i32)>,
}

impl PencilStroke {
    pub fn new(ink: Ink, size: u32, pixel_perfect: bool) -> Self {
        Self {
            ink,
            size: size.max(1),
            pixel_perfect: pixel_perfect && size <= 1,
            last_input: None,
            kept: Vec::new(),
            kept_count: HashMap::new(),
            painted: BTreeSet::new(),
        }
    }

    /// The pixels the stroke currently consists of, in order.
    pub fn path(&self) -> &[IVec2] {
        &self.kept
    }

    pub fn add_point(&mut self, canvas: &mut Canvas<'_>, p: IVec2) {
        let pts = match self.last_input {
            Some(prev) => bresenham(prev, p).split_off(1),
            None => vec![p],
        };
        self.last_input = Some(p);
        for q in pts {
            self.push(canvas, q);
        }
    }

    fn push(&mut self, canvas: &mut Canvas<'_>, q: IVec2) {
        if self.kept.last() == Some(&q) {
            return;
        }
        let n = self.kept.len();
        if self.pixel_perfect && n >= 2 && is_l_corner(self.kept[n - 2], self.kept[n - 1], q) {
            let b = self.kept.pop().expect("n >= 2");
            let left = match self.kept_count.get_mut(&b) {
                Some(c) => {
                    *c -= 1;
                    *c
                }
                None => 0,
            };
            if left == 0 {
                self.kept_count.remove(&b);
                self.painted.remove(&(b.y, b.x));
                canvas.restore(b.x, b.y);
            }
        }
        self.kept.push(q);
        *self.kept_count.entry(q).or_insert(0) += 1;
        let mut set = BTreeSet::new();
        stamp_pixels(q, self.size, &mut set);
        for (y, x) in set {
            if self.painted.insert((y, x)) {
                apply_ink(canvas, IVec2::new(x, y), self.ink);
            }
        }
    }
}

// ---------------------------------------------------------------------------------- picker

/// The colour under pixel `p` (as edited so far).
pub fn pick_color(canvas: &Canvas<'_>, p: IVec2) -> Rgba {
    canvas.get(p.x, p.y)
}

// ---------------------------------------------------------------------------------- fill

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum FillMode {
    /// Only pixels connected to the start pixel.
    #[default]
    Contiguous,
    /// Every matching pixel in the bounds.
    Global,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Connectivity {
    #[default]
    Four,
    Eight,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FillOptions {
    pub mode: FillMode,
    pub connectivity: Connectivity,
    /// Largest per-channel difference (RGBA) from the start pixel that still matches.
    pub tolerance: u8,
    /// Fill never leaves this rectangle (the cel canvas), because the plane is unbounded.
    pub bounds: PixelRect,
}

impl FillOptions {
    pub fn new(bounds: PixelRect) -> Self {
        Self {
            mode: FillMode::Contiguous,
            connectivity: Connectivity::Four,
            tolerance: 0,
            bounds,
        }
    }
}

fn close(a: Rgba, b: Rgba, tol: u8) -> bool {
    if a[3] == 0 && b[3] == 0 {
        return true;
    }
    a.iter().zip(b.iter()).all(|(x, y)| x.abs_diff(*y) <= tol)
}

/// Flood fill from `start` with `color`. Pixels outside the canvas mask act as walls. Returns the
/// number of pixels filled.
///
/// The fill area is `opts.bounds` clamped to the extent of the canvas content (the tiles that
/// exist, tile aligned), the start pixel and the selection mask bounds, so memory and time scale
/// with that area rather than with a huge `bounds`.
pub fn flood_fill(canvas: &mut Canvas<'_>, start: IVec2, color: Rgba, opts: &FillOptions) -> usize {
    let b = clamp_fill_bounds(canvas, start, opts.bounds);
    if !b.contains(start.x, start.y) || !canvas.allows(start.x, start.y) {
        return 0;
    }
    let seed = canvas.get(start.x, start.y);
    let mut hit: Vec<IVec2> = Vec::new();
    match opts.mode {
        FillMode::Global => {
            for y in b.y..b.y + b.h as i32 {
                for x in b.x..b.x + b.w as i32 {
                    if canvas.allows(x, y) && close(canvas.get(x, y), seed, opts.tolerance) {
                        hit.push(IVec2::new(x, y));
                    }
                }
            }
        }
        FillMode::Contiguous => {
            let mut seen: HashSet<IVec2> = HashSet::new();
            let mut queue = VecDeque::new();
            seen.insert(start);
            queue.push_back(start);
            const N4: [IVec2; 4] = [
                IVec2::new(1, 0),
                IVec2::new(-1, 0),
                IVec2::new(0, 1),
                IVec2::new(0, -1),
            ];
            const N8: [IVec2; 4] = [
                IVec2::new(1, 1),
                IVec2::new(-1, 1),
                IVec2::new(1, -1),
                IVec2::new(-1, -1),
            ];
            while let Some(p) = queue.pop_front() {
                hit.push(p);
                let diag = if opts.connectivity == Connectivity::Eight {
                    &N8[..]
                } else {
                    &[]
                };
                for d in N4.iter().chain(diag) {
                    let q = p + *d;
                    if !b.contains(q.x, q.y) || !seen.insert(q) {
                        continue;
                    }
                    if canvas.allows(q.x, q.y) && close(canvas.get(q.x, q.y), seed, opts.tolerance)
                    {
                        queue.push_back(q);
                    }
                }
            }
        }
    }
    for p in &hit {
        canvas.put(p.x, p.y, color);
    }
    hit.len()
}

/// `bounds` intersected with the union of the canvas content extent, the start pixel and the
/// mask bounds.
fn clamp_fill_bounds(canvas: &Canvas<'_>, start: IVec2, bounds: PixelRect) -> PixelRect {
    let mut lo = start.as_i64vec2();
    let mut hi = lo + glam::I64Vec2::ONE;
    let mut grow = |r: PixelRect| {
        if r.is_empty() {
            return;
        }
        lo = lo.min(glam::I64Vec2::new(r.x as i64, r.y as i64));
        hi = hi.max(glam::I64Vec2::new(
            r.x as i64 + r.w as i64,
            r.y as i64 + r.h as i64,
        ));
    };
    if let Some(r) = canvas.content_extent() {
        grow(r);
    }
    if let Some(m) = canvas.mask() {
        grow(m.bounds());
    }
    let x0 = lo.x.max(bounds.x as i64);
    let y0 = lo.y.max(bounds.y as i64);
    let x1 = hi.x.min(bounds.x as i64 + bounds.w as i64);
    let y1 = hi.y.min(bounds.y as i64 + bounds.h as i64);
    if x1 <= x0 || y1 <= y0 {
        return PixelRect::default();
    }
    PixelRect::new(x0 as i32, y0 as i32, (x1 - x0) as u32, (y1 - y0) as u32)
}

// ---------------------------------------------------------------------------------- move / copy

/// Move (or copy) the pixels under `sel` by `offset`. The source is cleared when moving. Moved
/// pixels composite over what is at the destination, so transparent pixels leave it untouched.
/// Ignores the canvas mask (the selection is the source). Returns the selection at its new place.
pub fn move_selection(
    canvas: &mut Canvas<'_>,
    sel: &Selection,
    offset: IVec2,
    copy: bool,
) -> Selection {
    let lifted: Vec<(IVec2, Rgba)> = sel.pixels().map(|p| (p, canvas.get(p.x, p.y))).collect();
    if !copy {
        for (p, _) in &lifted {
            canvas.put_unmasked(p.x, p.y, [0; 4]);
        }
    }
    for (p, c) in lifted {
        let d = p + offset;
        canvas.blend_unmasked(d.x, d.y, c, 1.0);
    }
    sel.translated(offset)
}
