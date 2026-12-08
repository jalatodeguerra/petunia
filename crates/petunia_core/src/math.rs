//! 2D transform math: local matrices, relative keys, inherit modes, flip,
//! and world-to-local decomposition. See design doc section 4.
//!
//! Conventions: right-handed, Y-up, angles in radians, positive rotation is
//! counter-clockwise around +Z. A bone's local +X points along its length.

use glam::{Affine2, Affine3A, Mat2, Vec2, Vec3A};
use serde::{Deserialize, Serialize};

/// Below this, determinants and lengths are treated as degenerate.
pub const EPS: f32 = 1e-6;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum SkeletonKind {
    D2,
    D3,
}

/// 2D local transform. Angles in radians (not quaternions) so multi-turn spins work.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Transform2D {
    pub x: f32,
    pub y: f32,
    pub rotation: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub shear_x: f32,
    pub shear_y: f32,
}

impl Default for Transform2D {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform2D {
    pub const IDENTITY: Transform2D = Transform2D {
        x: 0.0,
        y: 0.0,
        rotation: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        shear_x: 0.0,
        shear_y: 0.0,
    };

    pub fn from_xy(x: f32, y: f32) -> Self {
        Self {
            x,
            y,
            ..Self::IDENTITY
        }
    }

    /// All seven fields are finite.
    pub fn is_finite(&self) -> bool {
        [
            self.x,
            self.y,
            self.rotation,
            self.scale_x,
            self.scale_y,
            self.shear_x,
            self.shear_y,
        ]
        .iter()
        .all(|v| v.is_finite())
    }

    /// The 2x2 linear part:
    /// `[[sx cos(θ+σx), -sy sin(θ+σy)], [sx sin(θ+σx), sy cos(θ+σy)]]` (row-major).
    pub fn linear(&self) -> Mat2 {
        let (sa, ca) = sin_cos(self.rotation + self.shear_x);
        let (sb, cb) = sin_cos(self.rotation + self.shear_y);
        Mat2::from_cols(
            Vec2::new(self.scale_x * ca, self.scale_x * sa),
            Vec2::new(-self.scale_y * sb, self.scale_y * cb),
        )
    }

    /// Local matrix embedded in `Affine3A` (Z axis = (0,0,1), translation (x,y,0)).
    pub fn to_affine(&self) -> Affine3A {
        affine_from_2d(self.linear(), Vec2::new(self.x, self.y))
    }

    /// `det = sx * sy * cos(σy - σx)`.
    pub fn determinant(&self) -> f32 {
        self.scale_x * self.scale_y * cos(self.shear_y - self.shear_x)
    }

    /// Apply an animation key relative to this rest pose: translation,
    /// rotation and shear add; scale multiplies.
    pub fn apply_relative(&self, key: &Transform2D) -> Transform2D {
        Transform2D {
            x: self.x + key.x,
            y: self.y + key.y,
            rotation: self.rotation + key.rotation,
            scale_x: self.scale_x * key.scale_x,
            scale_y: self.scale_y * key.scale_y,
            shear_x: self.shear_x + key.shear_x,
            shear_y: self.shear_y + key.shear_y,
        }
    }
}

/// A bone's local transform, split by skeleton kind. Only `D2` exists in P0;
/// `D3(Transform3D)` is appended in P4.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum LocalTransform {
    D2(Transform2D),
}

impl LocalTransform {
    pub fn kind(&self) -> SkeletonKind {
        match self {
            LocalTransform::D2(_) => SkeletonKind::D2,
        }
    }
    pub fn as_2d(&self) -> Option<&Transform2D> {
        match self {
            LocalTransform::D2(t) => Some(t),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum InheritMode {
    #[default]
    Normal,
    OnlyTranslation,
    NoRotationOrReflection,
    NoScale,
    NoScaleOrReflection,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldBonePose {
    pub affine: Affine3A,
    /// `det(world linear part) < 0`. Never "count of negative scales".
    pub flipped: bool,
}

impl WorldBonePose {
    pub const IDENTITY: WorldBonePose = WorldBonePose {
        affine: Affine3A::IDENTITY,
        flipped: false,
    };

    pub fn from_affine(affine: Affine3A) -> Self {
        Self {
            affine,
            flipped: affine.matrix3.determinant() < 0.0,
        }
    }
}

/// Embed a 2x2 linear part and a translation into `Affine3A`.
pub fn affine_from_2d(linear: Mat2, translation: Vec2) -> Affine3A {
    let mut a = Affine3A::IDENTITY;
    a.matrix3.x_axis = Vec3A::new(linear.x_axis.x, linear.x_axis.y, 0.0);
    a.matrix3.y_axis = Vec3A::new(linear.y_axis.x, linear.y_axis.y, 0.0);
    a.translation = Vec3A::new(translation.x, translation.y, 0.0);
    a
}

/// The 2x2 linear part of an affine (XY block).
pub fn linear_2d(a: &Affine3A) -> Mat2 {
    Mat2::from_cols(
        Vec2::new(a.matrix3.x_axis.x, a.matrix3.x_axis.y),
        Vec2::new(a.matrix3.y_axis.x, a.matrix3.y_axis.y),
    )
}

/// The XY block of an affine as an `Affine2`.
pub fn affine2_of(a: &Affine3A) -> Affine2 {
    Affine2::from_mat2_translation(linear_2d(a), translation_2d(a))
}

pub fn translation_2d(a: &Affine3A) -> Vec2 {
    Vec2::new(a.translation.x, a.translation.y)
}

/// Inverse of [`Transform2D::linear`]. See design doc section 4,
/// "World-to-Local Decomposition". Always returns `scale_x >= 0` and
/// `shear_x == 0`; reflection lands in a negative `scale_y`. Translation is
/// left at zero.
///
/// With columns `(a, c)` and `(b, d)` and `det = a*d - b*c`:
/// `scale_x = |(a, c)|`, `rotation = atan2(c, a)`,
/// `scale_y = sign(det) * |(b, d)|`, and `shear_y` is the angle left over in
/// the second column, wrapped to `(-π, π]`. Degenerate input keeps the
/// rotation and zeroes the lost axis.
pub fn decompose_2d(m: Mat2) -> Transform2D {
    let (a, c) = (m.x_axis.x, m.x_axis.y);
    let (b, d) = (m.y_axis.x, m.y_axis.y);
    let sx = (a * a + c * c).sqrt();
    let ylen = (b * b + d * d).sqrt();
    if sx < EPS {
        // x axis lost: rotation comes from the y axis (shear 0 convention).
        if ylen < EPS {
            return Transform2D {
                scale_x: 0.0,
                scale_y: 0.0,
                ..Transform2D::IDENTITY
            };
        }
        return Transform2D {
            rotation: atan2(-b, d),
            scale_x: 0.0,
            scale_y: ylen,
            ..Transform2D::IDENTITY
        };
    }
    let rotation = atan2(c, a);
    if ylen < EPS {
        return Transform2D {
            rotation,
            scale_x: sx,
            scale_y: 0.0,
            ..Transform2D::IDENTITY
        };
    }
    let det = a * d - b * c;
    let s = if det < 0.0 { -1.0 } else { 1.0 };
    let shear_y = wrap_angle(atan2(-b * s, d * s) - rotation);
    Transform2D {
        x: 0.0,
        y: 0.0,
        rotation,
        scale_x: sx,
        scale_y: s * ylen,
        shear_x: 0.0,
        shear_y,
    }
}

fn rot_mat(a: f32) -> Mat2 {
    let (s, c) = sin_cos(a);
    Mat2::from_cols(Vec2::new(c, s), Vec2::new(-s, c))
}

/// Rotation of a matrix's x axis (falls back to the y axis when x is lost).
fn axis_rotation(q: Mat2) -> f32 {
    if q.x_axis.length_squared() >= EPS * EPS {
        atan2(q.x_axis.y, q.x_axis.x)
    } else if q.y_axis.length_squared() >= EPS * EPS {
        atan2(-q.y_axis.x, q.y_axis.y)
    } else {
        0.0
    }
}

fn safe_recip(v: f32) -> f32 {
    if v.abs() < EPS { 1.0 } else { 1.0 / v }
}

/// The parent linear part a bone inherits under `mode`, including the
/// `skeleton_scale` factor-out/re-apply rule for non-`Normal` modes.
///
/// Write `S = diag(skeleton_scale)` and let `P` be the parent's world linear
/// part. For every mode other than `Normal` first factor the instance flip out
/// of the parent, `Q = S⁻¹ P`, strip `Q` according to the mode, and finally
/// multiply `S` back in on the left. With `θ = atan2(Q.x_axis)` (the rotation
/// of `Q`'s x column) and `R(a)` the counter-clockwise rotation matrix:
///
/// | mode | result |
/// | --- | --- |
/// | `Normal` | `P` (no factoring) |
/// | `OnlyTranslation` | `S` |
/// | `NoRotationOrReflection` | `S * K`, `K = R(-θ) Q`, with `K`'s second row negated when `det K < 0`. `K` is upper triangular: only scale and shear remain |
/// | `NoScale` | `S * R(θ) * diag(1, sign det Q)`: rotation and reflection, unit orthonormal axes |
/// | `NoScaleOrReflection` | `S * R(θ)` |
///
/// The bone's world linear part is this matrix times the bone's local linear
/// part. The world translation always comes from the full parent matrix.
pub fn inherited_linear(parent_linear: Mat2, mode: InheritMode, skeleton_scale: Vec2) -> Mat2 {
    if mode == InheritMode::Normal {
        return parent_linear;
    }
    let s = Mat2::from_diagonal(skeleton_scale);
    let s_inv = Mat2::from_diagonal(Vec2::new(
        safe_recip(skeleton_scale.x),
        safe_recip(skeleton_scale.y),
    ));
    let q = s_inv * parent_linear;
    let stripped = match mode {
        InheritMode::Normal => q,
        InheritMode::OnlyTranslation => Mat2::IDENTITY,
        InheritMode::NoRotationOrReflection => {
            let mut k = rot_mat(-axis_rotation(q)) * q;
            if k.determinant() < 0.0 {
                k = Mat2::from_diagonal(Vec2::new(1.0, -1.0)) * k;
            }
            k
        }
        InheritMode::NoScale => {
            let r = rot_mat(axis_rotation(q));
            if q.determinant() < 0.0 {
                r * Mat2::from_diagonal(Vec2::new(1.0, -1.0))
            } else {
                r
            }
        }
        InheritMode::NoScaleOrReflection => rot_mat(axis_rotation(q)),
    };
    s * stripped
}

fn pose_from(lin: Mat2, t: Vec2) -> WorldBonePose {
    WorldBonePose {
        affine: affine_from_2d(lin, t),
        flipped: lin.determinant() < 0.0,
    }
}

/// Compose a child's world pose from its parent's world pose, its local
/// transform and inherit mode: `linear = inherited_linear(..) * local.linear()`,
/// `translation = parent_affine * (x, y)`.
pub fn compose_world(
    parent: &WorldBonePose,
    local: &Transform2D,
    mode: InheritMode,
    skeleton_scale: Vec2,
) -> WorldBonePose {
    let lin = inherited_linear(linear_2d(&parent.affine), mode, skeleton_scale) * local.linear();
    let t = parent
        .affine
        .transform_point3a(Vec3A::new(local.x, local.y, 0.0));
    pose_from(lin, Vec2::new(t.x, t.y))
}

/// World pose of a root bone: `diag(skeleton_scale) * local`.
pub fn compose_root(local: &Transform2D, skeleton_scale: Vec2) -> WorldBonePose {
    let s = Mat2::from_diagonal(skeleton_scale);
    pose_from(s * local.linear(), s * Vec2::new(local.x, local.y))
}

fn guarded_inverse(m: Mat2) -> Option<Mat2> {
    let det = m.determinant();
    if !det.is_finite() || det.abs() < EPS {
        None
    } else {
        Some(m.inverse())
    }
}

/// Inverse of [`compose_world`]: the local transform that yields `desired`
/// world matrix under `parent`/`mode`. `None` if a guarded inverse is degenerate.
///
/// `local translation = inverse(parent_linear) * (desired_t - parent_t)`,
/// `local linear = decompose_2d(inverse(inherited_linear) * desired_linear)`.
pub fn world_to_local(
    parent: &WorldBonePose,
    desired: &Affine3A,
    mode: InheritMode,
    skeleton_scale: Vec2,
) -> Option<Transform2D> {
    let pl = guarded_inverse(linear_2d(&parent.affine))?;
    let pm = guarded_inverse(inherited_linear(
        linear_2d(&parent.affine),
        mode,
        skeleton_scale,
    ))?;
    let t = pl * (translation_2d(desired) - translation_2d(&parent.affine));
    let mut out = decompose_2d(pm * linear_2d(desired));
    out.x = t.x;
    out.y = t.y;
    Some(out)
}

/// Inverse of [`compose_root`].
pub fn world_to_local_root(desired: &Affine3A, skeleton_scale: Vec2) -> Option<Transform2D> {
    let s = guarded_inverse(Mat2::from_diagonal(skeleton_scale))?;
    let t = s * translation_2d(desired);
    let mut out = decompose_2d(s * linear_2d(desired));
    out.x = t.x;
    out.y = t.y;
    Some(out)
}

/// Wrap an angle to `(-π, π]`.
pub fn wrap_angle(a: f32) -> f32 {
    use core::f32::consts::{PI, TAU};
    let mut r = a % TAU;
    if r <= -PI {
        r += TAU;
    } else if r > PI {
        r -= TAU;
    }
    r
}

// --- trig, optionally through libm for cross-machine determinism ---

#[inline]
pub fn sin_cos(a: f32) -> (f32, f32) {
    #[cfg(feature = "libm")]
    {
        (libm::sinf(a), libm::cosf(a))
    }
    #[cfg(not(feature = "libm"))]
    {
        a.sin_cos()
    }
}

#[inline]
pub fn cos(a: f32) -> f32 {
    sin_cos(a).1
}

#[inline]
pub fn atan2(y: f32, x: f32) -> f32 {
    #[cfg(feature = "libm")]
    {
        libm::atan2f(y, x)
    }
    #[cfg(not(feature = "libm"))]
    {
        y.atan2(x)
    }
}
