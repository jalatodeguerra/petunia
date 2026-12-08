//! Pixel selections: a binary mask over a bounding box, used to clip every tool.

use glam::IVec2;

/// Integer rectangle in cel pixel coordinates: `x..x + w`, `y..y + h`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct PixelRect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl PixelRect {
    pub fn new(x: i32, y: i32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    /// The rectangle spanned by two corner pixels, both inclusive, in any order.
    pub fn from_corners(a: IVec2, b: IVec2) -> Self {
        let min = a.min(b);
        let max = a.max(b);
        Self {
            x: min.x,
            y: min.y,
            w: (max.x as i64 - min.x as i64 + 1) as u32,
            h: (max.y as i64 - min.y as i64 + 1) as u32,
        }
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x
            && y >= self.y
            && (x as i64) < self.x as i64 + self.w as i64
            && (y as i64) < self.y as i64 + self.h as i64
    }

    pub fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }
}

/// A set of selected pixels.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Selection {
    bounds: PixelRect,
    /// Row-major over `bounds`.
    bits: Vec<bool>,
}

impl Selection {
    /// Longest side of a polygon box [`Self::lasso`] accepts.
    pub const MAX_SIDE: u32 = 16384;

    pub fn empty() -> Self {
        Self::default()
    }

    /// Every pixel of `r`.
    pub fn rect(r: PixelRect) -> Self {
        Self {
            bounds: r,
            bits: vec![true; r.w as usize * r.h as usize],
        }
    }

    /// Pixels whose centre lies inside the polygon (even-odd rule). Points are in pixel
    /// coordinates, where pixel `(i, j)` covers `[i, i + 1) x [j, j + 1)`.
    ///
    /// Returns `None` if the polygon's bounding box is wider or taller than
    /// [`Self::MAX_SIDE`] pixels (fewer than three points give an empty selection).
    pub fn lasso(points: &[IVec2]) -> Option<Self> {
        if points.len() < 3 {
            return Some(Self::empty());
        }
        let min = points
            .iter()
            .copied()
            .reduce(IVec2::min)
            .expect("non-empty");
        let max = points
            .iter()
            .copied()
            .reduce(IVec2::max)
            .expect("non-empty");
        let bounds = PixelRect::from_corners(min, max);
        if bounds.w > Self::MAX_SIDE || bounds.h > Self::MAX_SIDE {
            return None;
        }
        let mut bits = vec![false; bounds.w as usize * bounds.h as usize];
        for row in 0..bounds.h as i32 {
            let cy = (min.y + row) as f64 + 0.5;
            // Crossings of the scanline through the pixel centres.
            let mut xs: Vec<f64> = Vec::new();
            for i in 0..points.len() {
                let a = points[i];
                let b = points[(i + 1) % points.len()];
                let (ay, by) = (a.y as f64, b.y as f64);
                if (ay <= cy) != (by <= cy) {
                    let t = (cy - ay) / (by - ay);
                    xs.push(a.x as f64 + t * (b.x - a.x) as f64);
                }
            }
            xs.sort_by(|a, b| a.total_cmp(b));
            for pair in xs.chunks_exact(2) {
                for col in 0..bounds.w as i32 {
                    let cx = (min.x + col) as f64 + 0.5;
                    if cx >= pair[0] && cx < pair[1] {
                        bits[row as usize * bounds.w as usize + col as usize] = true;
                    }
                }
            }
        }
        Some(Self { bounds, bits }.trimmed())
    }

    /// Build from a predicate over a rectangle.
    pub fn from_fn(r: PixelRect, mut f: impl FnMut(i32, i32) -> bool) -> Self {
        let mut bits = Vec::with_capacity(r.w as usize * r.h as usize);
        for y in 0..r.h as i32 {
            for x in 0..r.w as i32 {
                bits.push(f(r.x + x, r.y + y));
            }
        }
        Self { bounds: r, bits }.trimmed()
    }

    pub fn bounds(&self) -> PixelRect {
        self.bounds
    }

    pub fn is_empty(&self) -> bool {
        !self.bits.iter().any(|b| *b)
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        self.bounds.contains(x, y)
            && self.bits[(y - self.bounds.y) as usize * self.bounds.w as usize
                + (x - self.bounds.x) as usize]
    }

    /// Selected pixels in row-major order.
    pub fn pixels(&self) -> impl Iterator<Item = IVec2> + '_ {
        let b = self.bounds;
        self.bits
            .iter()
            .enumerate()
            .filter(|(_, on)| **on)
            .map(move |(i, _)| {
                IVec2::new(
                    b.x + (i % b.w as usize) as i32,
                    b.y + (i / b.w as usize) as i32,
                )
            })
    }

    pub fn translated(&self, d: IVec2) -> Self {
        let mut s = self.clone();
        s.bounds.x += d.x;
        s.bounds.y += d.y;
        s
    }

    pub fn union(&self, other: &Self) -> Self {
        self.combine(other, |a, b| a || b)
    }

    pub fn intersect(&self, other: &Self) -> Self {
        self.combine(other, |a, b| a && b)
    }

    pub fn subtract(&self, other: &Self) -> Self {
        self.combine(other, |a, b| a && !b)
    }

    fn combine(&self, other: &Self, f: impl Fn(bool, bool) -> bool) -> Self {
        let (a, b) = (self.bounds, other.bounds);
        if a.is_empty() {
            return Self::from_fn(b, |x, y| f(false, other.contains(x, y)));
        }
        if b.is_empty() {
            return Self::from_fn(a, |x, y| f(self.contains(x, y), false));
        }
        let x0 = a.x.min(b.x);
        let y0 = a.y.min(b.y);
        let x1 = (a.x as i64 + a.w as i64).max(b.x as i64 + b.w as i64) as i32;
        let y1 = (a.y as i64 + a.h as i64).max(b.y as i64 + b.h as i64) as i32;
        let r = PixelRect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32);
        Self::from_fn(r, |x, y| f(self.contains(x, y), other.contains(x, y)))
    }

    /// Shrink the bounds to the selected pixels.
    fn trimmed(self) -> Self {
        let mut min = IVec2::MAX;
        let mut max = IVec2::MIN;
        for p in self.pixels() {
            min = min.min(p);
            max = max.max(p);
        }
        if min.x > max.x {
            return Self::empty();
        }
        let r = PixelRect::from_corners(min, max);
        if r == self.bounds {
            return self;
        }
        let bits = (0..r.h as i32)
            .flat_map(|y| (0..r.w as i32).map(move |x| (x, y)))
            .map(|(x, y)| self.contains(r.x + x, r.y + y))
            .collect();
        Self { bounds: r, bits }
    }
}
