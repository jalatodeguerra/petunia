//! Matrix conversion from core (Y-up) to Godot 2D (Y-down), as plain f32 arrays.

use glam::Affine3A;
use petunia_core::adapter::{Target, conjugate};
use petunia_core::math::{linear_2d, translation_2d};

/// A 2D affine transform with Godot `Transform2D` layout: `x` and `y` are the basis columns,
/// `o` is the origin.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Xf2 {
    pub x: [f32; 2],
    pub y: [f32; 2],
    pub o: [f32; 2],
}

impl Xf2 {
    pub const IDENTITY: Xf2 = Xf2 {
        x: [1.0, 0.0],
        y: [0.0, 1.0],
        o: [0.0, 0.0],
    };

    /// Map a point.
    pub fn apply(&self, p: [f32; 2]) -> [f32; 2] {
        [
            self.x[0] * p[0] + self.y[0] * p[1] + self.o[0],
            self.x[1] * p[0] + self.y[1] * p[1] + self.o[1],
        ]
    }

    pub fn determinant(&self) -> f32 {
        self.x[0] * self.y[1] - self.x[1] * self.y[0]
    }

    /// Inverse, or `None` for a singular matrix.
    pub fn inverse(&self) -> Option<Xf2> {
        let det = self.determinant();
        if !det.is_finite() || det.abs() < 1e-12 {
            return None;
        }
        let inv = 1.0 / det;
        let x = [self.y[1] * inv, -self.x[1] * inv];
        let y = [-self.y[0] * inv, self.x[0] * inv];
        let o = [
            -(x[0] * self.o[0] + y[0] * self.o[1]),
            -(x[1] * self.o[0] + y[1] * self.o[1]),
        ];
        Some(Xf2 { x, y, o })
    }
}

/// Convert a core world matrix for Godot 2D: `M' = F * M * F` with `F = diag(1, -1)`.
pub fn to_godot_2d(m: &Affine3A) -> Xf2 {
    let g = conjugate(m, Target::Godot2D.axis_matrix());
    let l = linear_2d(&g);
    let t = translation_2d(&g);
    Xf2 {
        x: [l.x_axis.x, l.x_axis.y],
        y: [l.y_axis.x, l.y_axis.y],
        o: [t.x, t.y],
    }
}

/// Convert a core point or vector for Godot 2D: `t' = F * t`, i.e. negate y.
pub fn to_godot_2d_point(v: glam::Vec2) -> [f32; 2] {
    [v.x, -v.y]
}

/// Back from Godot axes to core: the conjugation is its own inverse.
pub fn from_godot_2d_point(p: [f32; 2]) -> [f32; 2] {
    [p[0], -p[1]]
}

/// A Godot-space matrix converted back to core space as `[a, b, c, d, tx, ty]` (x axis, y axis,
/// translation), the layout of `petunia_core::conformance::Frame::bone_world`.
pub fn to_core_mat6(m: &Xf2) -> [f32; 6] {
    [m.x[0], -m.x[1], -m.y[0], m.y[1], m.o[0], -m.o[1]]
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Mat2, Vec2};
    use petunia_core::math::affine_from_2d;

    #[test]
    fn conjugation_negates_y_and_rotation() {
        let (s, c) = 0.5f32.sin_cos();
        let m = affine_from_2d(
            Mat2::from_cols(Vec2::new(c, s), Vec2::new(-s, c)),
            Vec2::new(3.0, 4.0),
        );
        let g = to_godot_2d(&m);
        assert_eq!(g.o, [3.0, -4.0]);
        // Rotation by -0.5: x axis is (cos, -sin).
        assert!((g.x[0] - c).abs() < 1e-6 && (g.x[1] + s).abs() < 1e-6);
        assert!(g.determinant() > 0.0);
    }

    #[test]
    fn inverse_round_trips() {
        let x = Xf2 {
            x: [2.0, 1.0],
            y: [-1.0, 3.0],
            o: [5.0, -7.0],
        };
        let i = x.inverse().unwrap();
        let p = x.apply([1.5, -2.0]);
        let q = i.apply(p);
        assert!((q[0] - 1.5).abs() < 1e-5 && (q[1] + 2.0).abs() < 1e-5);
        assert!(
            Xf2 {
                x: [0.0; 2],
                y: [0.0; 2],
                o: [0.0; 2]
            }
            .inverse()
            .is_none()
        );
    }
}
