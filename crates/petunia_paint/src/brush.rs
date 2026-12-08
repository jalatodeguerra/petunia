//! Brush engine: stroke sampling (spacing, pressure, falloff) independent of what is painted.
//!
//! A [`BrushEngine`] turns stroke input points into [`Dab`]s and hands each to a
//! [`BrushTarget`]. The raster target ([`RasterBrush`]) paints pixels; a weight-painting target can
//! implement the same trait to paint per-vertex weights with the same feel.

use glam::{IVec2, Vec2};
use serde::{Deserialize, Serialize};

use crate::color::Rgba;
use crate::session::Canvas;

/// One sample of pen or mouse input. `pos` is in cel pixel coordinates, where pixel `(i, j)` covers
/// `[i, i + 1) x [j, j + 1)`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct StrokePoint {
    pub pos: Vec2,
    /// `0..=1`. Use `1.0` for a mouse.
    pub pressure: f32,
    pub tilt: Option<Vec2>,
}

impl StrokePoint {
    pub fn new(pos: Vec2) -> Self {
        Self {
            pos,
            pressure: 1.0,
            tilt: None,
        }
    }

    pub fn with_pressure(pos: Vec2, pressure: f32) -> Self {
        Self {
            pos,
            pressure,
            tilt: None,
        }
    }
}

/// How coverage drops from the centre to the edge of a dab. `t` runs from `0` (centre) to `1`
/// (edge); the result is the coverage in `[0, 1]`.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum Falloff {
    /// Full coverage inside the radius, none outside (aliased edge).
    Hard,
    Linear,
    /// Smoothstep.
    Smooth,
    /// `(1 - t)^p`.
    Power(f32),
}

impl Falloff {
    pub fn eval(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Falloff::Hard => 1.0,
            Falloff::Linear => 1.0 - t,
            Falloff::Smooth => 1.0 - t * t * (3.0 - 2.0 * t),
            Falloff::Power(p) => (1.0 - t).powf(p.max(0.0)),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct BrushParams {
    /// Diameter in pixels at full pressure.
    pub size: f32,
    /// Distance between dabs as a fraction of the dab diameter.
    pub spacing: f32,
    /// Fraction of the radius (`0..=1`) that is at full coverage before the falloff starts.
    pub hardness: f32,
    pub falloff: Falloff,
    /// Opacity of one dab at full pressure, `0..=1`.
    pub opacity: f32,
    /// How much pressure scales the size, `0` (none) to `1` (size follows pressure).
    pub pressure_size: f32,
    /// How much pressure scales the opacity, `0..=1`.
    pub pressure_opacity: f32,
    /// Pressure response curve exponent: `pressure.powf(gamma)`. `1` is linear.
    pub pressure_gamma: f32,
}

impl Default for BrushParams {
    fn default() -> Self {
        Self {
            size: 8.0,
            spacing: 0.15,
            hardness: 0.0,
            falloff: Falloff::Smooth,
            opacity: 1.0,
            pressure_size: 0.0,
            pressure_opacity: 0.0,
            pressure_gamma: 1.0,
        }
    }
}

impl BrushParams {
    fn shaped_pressure(&self, pressure: f32) -> f32 {
        pressure.clamp(0.0, 1.0).powf(self.pressure_gamma.max(0.01))
    }

    /// Build the dab for one input sample.
    pub fn dab_at(&self, p: &StrokePoint) -> Dab {
        let pr = self.shaped_pressure(p.pressure);
        let size_scale = 1.0 + (pr - 1.0) * self.pressure_size.clamp(0.0, 1.0);
        let opacity_scale = 1.0 + (pr - 1.0) * self.pressure_opacity.clamp(0.0, 1.0);
        Dab {
            pos: p.pos,
            radius: (self.size * size_scale * 0.5).max(0.0),
            opacity: (self.opacity * opacity_scale).clamp(0.0, 1.0),
            hardness: self.hardness.clamp(0.0, 1.0),
            falloff: self.falloff,
            tilt: p.tilt,
        }
    }
}

/// One stamp of the brush.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Dab {
    pub pos: Vec2,
    pub radius: f32,
    pub opacity: f32,
    pub hardness: f32,
    pub falloff: Falloff,
    pub tilt: Option<Vec2>,
}

impl Dab {
    /// Coverage in `[0, opacity]` at `p`, in the same coordinates as `pos`.
    pub fn coverage_at(&self, p: Vec2) -> f32 {
        if !(p.is_finite() && self.pos.is_finite() && self.radius.is_finite()) || self.radius <= 0.0
        {
            return 0.0;
        }
        let t = p.distance(self.pos) / self.radius;
        if t > 1.0 {
            return 0.0;
        }
        let c = if t <= self.hardness {
            1.0
        } else {
            self.falloff
                .eval((t - self.hardness) / (1.0 - self.hardness).max(1e-6))
        };
        c * self.opacity
    }

    /// Smallest and largest (inclusive) pixel touched by this dab.
    pub fn pixel_bounds(&self) -> (IVec2, IVec2) {
        let r = Vec2::splat(self.radius);
        // Pixel i has its centre at i + 0.5.
        let min = (self.pos - r - Vec2::splat(0.5)).ceil().as_ivec2();
        let max = (self.pos + r - Vec2::splat(0.5)).floor().as_ivec2();
        (min, max)
    }
}

/// Something a brush can paint on: pixels, mesh vertex weights, ...
pub trait BrushTarget {
    fn stamp(&mut self, dab: &Dab);
}

/// Turns input points into evenly spaced dabs. The result depends only on the input points, never
/// on timing.
#[derive(Clone, Debug)]
pub struct BrushEngine {
    params: BrushParams,
    last: Option<StrokePoint>,
    /// Distance still to travel before the next dab.
    next_in: f32,
}

impl BrushEngine {
    pub fn new(params: BrushParams) -> Self {
        Self {
            params,
            last: None,
            next_in: 0.0,
        }
    }

    pub fn params(&self) -> &BrushParams {
        &self.params
    }

    fn step_for(&self, p: &StrokePoint) -> f32 {
        let d = self.params.dab_at(p);
        (self.params.spacing.max(0.01) * d.radius * 2.0).max(0.1)
    }

    /// Feed the next input point; dabs are stamped on `target`. Points whose position or
    /// pressure is not finite are ignored (the stroke carries on from the last good point).
    pub fn add_point<T: BrushTarget>(&mut self, target: &mut T, mut p: StrokePoint) {
        if !p.pos.is_finite() || !p.pressure.is_finite() {
            return;
        }
        if p.tilt.is_some_and(|t| !t.is_finite()) {
            p.tilt = None;
        }
        let Some(last) = self.last else {
            target.stamp(&self.params.dab_at(&p));
            self.next_in = self.step_for(&p);
            self.last = Some(p);
            return;
        };
        let len = last.pos.distance(p.pos);
        let mut d = self.next_in;
        while d <= len {
            let t = if len > 0.0 { d / len } else { 1.0 };
            let s = StrokePoint {
                pos: last.pos.lerp(p.pos, t),
                pressure: last.pressure + (p.pressure - last.pressure) * t,
                tilt: match (last.tilt, p.tilt) {
                    (Some(a), Some(b)) => Some(a.lerp(b, t)),
                    (_, b) => b,
                },
            };
            target.stamp(&self.params.dab_at(&s));
            d += self.step_for(&s);
        }
        self.next_in = d - len;
        self.last = Some(p);
    }

    /// Stamp a whole polyline.
    pub fn stroke<T: BrushTarget>(&mut self, target: &mut T, points: &[StrokePoint]) {
        for p in points {
            self.add_point(target, *p);
        }
    }
}

/// Paints (or erases) pixels of a [`Canvas`]. Soft round brushes composite straight-alpha "over"
/// in sRGB space.
pub struct RasterBrush<'c, 'a> {
    pub canvas: &'c mut Canvas<'a>,
    pub color: Rgba,
    pub erase: bool,
}

impl<'c, 'a> RasterBrush<'c, 'a> {
    pub fn new(canvas: &'c mut Canvas<'a>, color: Rgba) -> Self {
        Self {
            canvas,
            color,
            erase: false,
        }
    }

    pub fn eraser(canvas: &'c mut Canvas<'a>) -> Self {
        Self {
            canvas,
            color: [0; 4],
            erase: true,
        }
    }
}

impl BrushTarget for RasterBrush<'_, '_> {
    fn stamp(&mut self, dab: &Dab) {
        let (min, max) = dab.pixel_bounds();
        for y in min.y..=max.y {
            for x in min.x..=max.x {
                let cov = dab.coverage_at(Vec2::new(x as f32 + 0.5, y as f32 + 0.5));
                if cov <= 0.0 {
                    continue;
                }
                if self.erase {
                    self.canvas.erase_amount(x, y, cov);
                } else {
                    self.canvas.blend_scaled(x, y, self.color, cov);
                }
            }
        }
    }
}
