//! 2D transform math: local matrices, relative keys, inherit modes, flip,
//! and world-to-local decomposition. See design doc section 4.
//!
//! Conventions: right-handed, Y-up, angles in radians, positive rotation is
//! counter-clockwise around +Z. A bone's local +X points along its length.

use glam::{Affine3A, Mat2, Vec2, Vec3A};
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
    pub const IDENTITY: Transform2D =
        Transform2D { x: 0.0, y: 0.0, rotation: 0.0, scale_x: 1.0, scale_y: 1.0, shear_x: 0.0, shear_y: 0.0 };

    pub fn from_xy(x: f32, y: f32) -> Self {
        Self { x, y, ..Self::IDENTITY }
    }

    /// All seven fields are finite.
    pub fn is_finite(&self) -> bool {
        [self.x, self.y, self.rotation, self.scale_x, self.scale_y, self.shear_x, self.shear_y]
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
    pub const IDENTITY: WorldBonePose = WorldBonePose { affine: Affine3A::IDENTITY, flipped: false };

    pub fn from_affine(affine: Affine3A) -> Self {
        Self { affine, flipped: affine.matrix3.determinant() < 0.0 }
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

pub fn translation_2d(a: &Affine3A) -> Vec2 {
    Vec2::new(a.translation.x, a.translation.y)
}

/// Inverse of [`Transform2D::linear`]. See design doc section 4,
/// "World-to-Local Decomposition". Always returns `scale_x >= 0` and
/// `shear_x == 0`; reflection lands in a negative `scale_y`.
pub fn decompose_2d(m: Mat2) -> Transform2D {
    todo!("math agent: decompose_2d {m:?}")
}

/// The parent linear part a bone inherits under `mode`, including the
/// `skeleton_scale` factor-out/re-apply rule for non-`Normal` modes.
pub fn inherited_linear(parent_linear: Mat2, mode: InheritMode, skeleton_scale: Vec2) -> Mat2 {
    todo!("math agent: inherited_linear {parent_linear:?} {mode:?} {skeleton_scale:?}")
}

/// Compose a child's world pose from its parent's world pose, its local
/// transform and inherit mode.
pub fn compose_world(parent: &WorldBonePose, local: &Transform2D, mode: InheritMode, skeleton_scale: Vec2) -> WorldBonePose {
    todo!("math agent: compose_world {parent:?} {local:?} {mode:?} {skeleton_scale:?}")
}

/// World pose of a root bone: `diag(skeleton_scale) * local`.
pub fn compose_root(local: &Transform2D, skeleton_scale: Vec2) -> WorldBonePose {
    todo!("math agent: compose_root {local:?} {skeleton_scale:?}")
}

/// Inverse of [`compose_world`]: the local transform that yields `desired`
/// world matrix under `parent`/`mode`. `None` if a guarded inverse is degenerate.
pub fn world_to_local(parent: &WorldBonePose, desired: &Affine3A, mode: InheritMode, skeleton_scale: Vec2) -> Option<Transform2D> {
    todo!("math agent: world_to_local {parent:?} {desired:?} {mode:?} {skeleton_scale:?}")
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
