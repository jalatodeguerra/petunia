//! Draw-list building: the engine-independent part of rendering.
//!
//! Conventions match `petunia_bake::render` (core space is Y-up art pixels):
//! - `Sprite` pixel `(u, v)` of the original image sits at attachment-local `(u - px, py - v)`.
//! - `Sequence` cel pixel `(u, v)` sits at layer pixel `offset + (u, v)`, attachment-local
//!   `(x, -y)`. (`export_runtime` already folds raster tile origins into `offset`.)
//! - The attachment world matrix is `bone_world * local_transform`. Snapping rounds its origin
//!   half-up to a whole pixel, once per attachment, never the bones.
//!
//! After conjugation with `F = diag(1, -1)` both cases become "the image's top-left corner at
//! `(-px, -py)` (sprite) or `offset` (cel) in a Y-down local space", so a quad is a plain
//! rectangle `trim + that corner` sized like the stored pixels, drawn under the converted
//! matrix.

use glam::Affine3A;
use petunia_core::eval::PoseBuffer;
use petunia_core::math::{linear_2d, translation_2d};
use petunia_core::runtime::{CompiledAttachmentKind, CompiledRig};
use petunia_core::skeleton::BlendMode;

use crate::atlas::Atlas;
use crate::convert::{Xf2, to_godot_2d};

/// One textured rectangle: draw `src` (page pixels) into `dst` (local units) under `xf`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct DrawQuad {
    pub page: usize,
    /// `[x, y, w, h]` in attachment-local Godot space.
    pub dst: [f32; 4],
    /// `[x, y, w, h]` in page pixels.
    pub src: [f32; 4],
    pub xf: Xf2,
    /// Straight-alpha sRGB modulate; alpha includes group opacity.
    pub color: [f32; 4],
    pub slot: u16,
    /// Not applied by the Godot node (see the crate docs), kept for other consumers.
    pub blend: BlendMode,
}

pub fn round_half_up(v: f32) -> f32 {
    (v + 0.5).floor()
}

/// Rebuild `out` from the pose: slots back to front, skipping empty or fully transparent ones.
pub fn build_draw_list(
    rig: &CompiledRig,
    pose: &PoseBuffer,
    atlas: &Atlas,
    snap: bool,
    out: &mut Vec<DrawQuad>,
) {
    out.clear();
    for &slot in &pose.draw_order {
        let s = slot as usize;
        let Some(att_idx) = pose.attachments.get(s).copied().flatten() else {
            continue;
        };
        let (Some(att), Some(cslot)) = (rig.attachments.get(att_idx as usize), rig.slots.get(s))
        else {
            continue;
        };
        let color = pose.colors.get(s).copied().unwrap_or(cslot.color);
        let alpha = color[3].clamp(0.0, 1.0) * cslot.group_alpha.clamp(0.0, 1.0);
        if alpha <= 0.0 {
            continue;
        }
        // Image top-left in attachment-local (Y-down) space, and the atlas region.
        let (region_idx, corner) = match &att.kind {
            CompiledAttachmentKind::Sprite { region, pivot } => (*region, [-pivot.x, -pivot.y]),
            CompiledAttachmentKind::Sequence { cels } => {
                let c = pose.cels.get(s).copied().unwrap_or(-1);
                let Some(cel) = usize::try_from(c).ok().and_then(|c| cels.get(c)) else {
                    continue;
                };
                (cel.region, [cel.offset.x, cel.offset.y])
            }
            // TODO(P2 Godot PR): draw skinned meshes (`petunia_core::eval::skin_slot_mesh`) and
            // clip groups. Hitboxes are never drawn.
            CompiledAttachmentKind::Mesh(_) | CompiledAttachmentKind::Hitbox { .. } => continue,
        };
        let Some(region) = atlas.region(region_idx) else {
            continue;
        };
        let Some(bone) = pose.world.get(cslot.bone as usize) else {
            continue;
        };
        let mut a: Affine3A = bone.affine * att.local_transform.to_affine();
        if snap {
            a.translation.x = round_half_up(a.translation.x);
            a.translation.y = round_half_up(a.translation.y);
        }
        debug_assert!(linear_2d(&a).is_finite() && translation_2d(&a).is_finite());
        let [rx, ry, rw, rh] = region.rect;
        out.push(DrawQuad {
            page: region.page,
            dst: [
                corner[0] + region.trim[0] as f32,
                corner[1] + region.trim[1] as f32,
                rw as f32,
                rh as f32,
            ],
            src: [rx as f32, ry as f32, rw as f32, rh as f32],
            xf: to_godot_2d(&a),
            color: [color[0], color[1], color[2], alpha],
            slot,
            blend: cslot.blend_mode,
        });
    }
}

/// Bone world transform for Godot 2D (no snapping), for attaching nodes to bones.
pub fn bone_transform(pose: &PoseBuffer, bone: usize) -> Option<Xf2> {
    pose.world.get(bone).map(|w| to_godot_2d(&w.affine))
}
