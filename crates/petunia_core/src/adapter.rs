//! Runtime boundary conversions by conjugation with a fixed axis matrix `F`
//! (`M' = F*M*F`, `t' = F*t`). See design doc sections 3 and 8.
//!
//! Engine conventions never leak into core: each runtime converts final world
//! matrices at its output boundary through these helpers.

use glam::{Affine3A, Mat3, Mat3A, Vec2, Vec3, Vec3A};

use crate::eval::PoseBuffer;
use crate::math::{Transform2D, WorldBonePose};
use crate::runtime::CompiledRig;

/// An engine the core output is converted for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Bevy,
    Godot2D,
    Godot3D,
    Unity3D,
    Unity2D,
}

impl Target {
    /// The axis matrix `F` (its own inverse).
    pub fn axis_matrix(self) -> Mat3 {
        match self {
            Target::Bevy | Target::Godot3D => Mat3::IDENTITY,
            Target::Godot2D => Mat3::from_diagonal(Vec3::new(1.0, -1.0, 1.0)),
            Target::Unity3D => Mat3::from_diagonal(Vec3::new(-1.0, 1.0, 1.0)),
            Target::Unity2D => Mat3::from_diagonal(Vec3::new(1.0, 1.0, -1.0)),
        }
    }

    /// Whether triangle winding must be flipped after conversion.
    pub fn flips_winding(self) -> bool {
        matches!(self, Target::Unity3D)
    }
}

/// `M' = F * M * F`, `t' = F * t`.
pub fn conjugate(m: &Affine3A, f: Mat3) -> Affine3A {
    let fa = Mat3A::from(f);
    Affine3A {
        matrix3: fa * m.matrix3 * fa,
        translation: Vec3A::from(f * Vec3::from(m.translation)),
    }
}

/// Conjugate a world pose. The determinant is preserved, so `flipped` survives.
pub fn conjugate_pose(p: &WorldBonePose, f: Mat3) -> WorldBonePose {
    WorldBonePose {
        affine: conjugate(&p.affine, f),
        flipped: p.flipped,
    }
}

/// Closed form of conjugation by `diag(1, -1)` on 2D parameters: negates
/// `y`, `rotation`, `shear_x` and `shear_y`; scales are unchanged.
pub fn godot_2d_params(t: &Transform2D) -> Transform2D {
    Transform2D {
        x: t.x,
        y: -t.y,
        rotation: -t.rotation,
        scale_x: t.scale_x,
        scale_y: t.scale_y,
        shear_x: -t.shear_x,
        shear_y: -t.shear_y,
    }
}

/// Godot `Transform2D` expressed as origin, rotation, scale and skew.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct GodotTransform2D {
    pub origin: Vec2,
    pub rotation: f32,
    pub scale: Vec2,
    pub skew: f32,
}

/// Spine-style `(θ, σx, σy)` to Godot: `rotation = θ + σx`, `skew = σy − σx`.
/// Feed it parameters that are already Godot-converted (see [`godot_2d_params`]).
pub fn spine_to_godot_transform2d(t: &Transform2D) -> GodotTransform2D {
    GodotTransform2D {
        origin: Vec2::new(t.x, t.y),
        rotation: t.rotation + t.shear_x,
        scale: Vec2::new(t.scale_x, t.scale_y),
        skew: t.shear_y - t.shear_x,
    }
}

/// Convert a point/vector in core space to the target.
pub fn convert_vec2(v: Vec2, target: Target) -> Vec2 {
    let f = target.axis_matrix();
    Vec2::new(f.x_axis.x * v.x, f.y_axis.y * v.y)
}

/// Relative tolerance used by golden tests: `|a-b| <= 1e-5 * max(1, |a|)`.
pub fn approx_eq(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1e-5 * a.abs().max(1.0)
}

/// One drawable slot in adapter output.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SlotDraw {
    pub slot: u16,
    pub attachment: u16,
    pub cel: i32,
    /// Bone world matrix converted for the target.
    pub world: Affine3A,
    /// sRGB straight alpha; alpha includes the layer-group opacity.
    pub color: [f32; 4],
    pub flip_winding: bool,
}

/// Slots with an active attachment, back to front, converted for `target`.
pub fn collect_draws(
    rig: &CompiledRig,
    pose: &PoseBuffer,
    target: Target,
    out: &mut Vec<SlotDraw>,
) {
    out.clear();
    let f = target.axis_matrix();
    for &s in &pose.draw_order {
        let si = s as usize;
        let Some(att) = pose.attachments[si] else {
            continue;
        };
        let slot = &rig.slots[si];
        let w = &pose.world[slot.bone as usize];
        let mut color = pose.colors[si];
        color[3] *= slot.group_alpha;
        out.push(SlotDraw {
            slot: s,
            attachment: att,
            cel: pose.cels[si],
            world: conjugate(&w.affine, f),
            color,
            flip_winding: w.flipped ^ target.flips_winding(),
        });
    }
}
