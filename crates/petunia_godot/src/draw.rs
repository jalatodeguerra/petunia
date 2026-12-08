//! Draw-list building: the engine-independent part of rendering.
//!
//! Conventions match `petunia_bake::render` (core space is Y-up art pixels):
//! - `Sprite` pixel `(u, v)` of the original image sits at attachment-local `(u - px, py - v)`.
//! - `Sequence` cel pixel `(u, v)` sits at layer pixel `offset + (u, v)`, attachment-local
//!   `(x, -y)`. (`export_runtime` already folds raster tile origins into `offset`.)
//! - The attachment world matrix is `bone_world * local_transform`. Snapping rounds its origin
//!   half-up to a whole pixel, once per attachment, never the bones.
//!
//! Meshes and clipping (see [`build_draw_plan`]):
//! - A mesh draws as a triangle array: the skinned world vertices from
//!   `petunia_core::eval::skin_slot_mesh` (deform included) conjugated to Godot axes, with UVs in
//!   atlas page pixels (`uv * original_size - trim + rect origin`; the node divides by the page
//!   size). Snapping moves the whole mesh by the rounding offset of its attachment origin
//!   (`bone_world * local_transform`), the same "once per attachment, never the bones" rule as
//!   sprites, so the mesh stays rigid.
//! - A clip group is a base slot and the clipping slots that follow it in draw order, the same
//!   rule as `petunia_bake::render`: a clipping slot draws only where its base drew, and a
//!   clipping slot whose base is not visible draws nothing.
//!
//! After conjugation with `F = diag(1, -1)` both cases become "the image's top-left corner at
//! `(-px, -py)` (sprite) or `offset` (cel) in a Y-down local space", so a quad is a plain
//! rectangle `trim + that corner` sized like the stored pixels, drawn under the converted
//! matrix.

use glam::{Affine3A, Vec2};
use petunia_core::eval::{PoseBuffer, skin_slot_mesh};
use petunia_core::math::{linear_2d, translation_2d};
use petunia_core::runtime::{CompiledAttachmentKind, CompiledRig};
use petunia_core::skeleton::BlendMode;

use crate::atlas::Atlas;
use crate::convert::{Xf2, to_godot_2d, to_godot_2d_point};

/// One textured rectangle: draw `src` (page pixels) into `dst` (local units) under `xf`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct DrawQuad {
    pub page: usize,
    /// Atlas region index drawn.
    pub region: u32,
    /// Index of the slot's active attachment.
    pub attachment: u16,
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

/// A skinned triangle mesh, already in this node's local Godot space (Y down).
#[derive(Clone, PartialEq, Debug)]
pub struct DrawMesh {
    pub page: usize,
    pub slot: u16,
    /// Attachment index in the (skinned) rig.
    pub attachment: u16,
    pub points: Vec<[f32; 2]>,
    /// Texture coordinates in atlas page pixels, one per point.
    pub uvs: Vec<[f32; 2]>,
    /// Triangle corner indices into `points`.
    pub indices: Vec<i32>,
    /// Straight-alpha sRGB modulate; alpha includes group opacity.
    pub color: [f32; 4],
    pub blend: BlendMode,
}

#[derive(Clone, PartialEq, Debug)]
pub enum DrawPrim {
    Quad(DrawQuad),
    Mesh(DrawMesh),
}

impl DrawPrim {
    pub fn slot(&self) -> u16 {
        match self {
            DrawPrim::Quad(q) => q.slot,
            DrawPrim::Mesh(m) => m.slot,
        }
    }
    pub fn page(&self) -> usize {
        match self {
            DrawPrim::Quad(q) => q.page,
            DrawPrim::Mesh(m) => m.page,
        }
    }
}

/// One step of the draw plan, back to front.
#[derive(Clone, PartialEq, Debug)]
pub enum DrawUnit {
    /// Consecutive unclipped slots.
    Run(Vec<DrawPrim>),
    /// A clip group: `layers` draw only where `base` drew. Never empty.
    Group {
        base: DrawPrim,
        layers: Vec<DrawPrim>,
    },
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct DrawPlan {
    pub units: Vec<DrawUnit>,
}

impl DrawPlan {
    /// Every primitive in draw order (bases before their layers).
    pub fn prims(&self) -> impl Iterator<Item = &DrawPrim> {
        self.units.iter().flat_map(|u| match u {
            DrawUnit::Run(v) => v.iter().collect::<Vec<_>>(),
            DrawUnit::Group { base, layers } => std::iter::once(base).chain(layers).collect(),
        })
    }
}

/// Draw index of unit `i` of `n` under the node's canvas item: the last unit gets `-1`, so all
/// units sort below the node's child CanvasItems, which Godot numbers from 0 in tree order.
pub fn unit_draw_index(i: usize, n: usize) -> i32 {
    i32::try_from(i as i128 - n as i128).unwrap_or(i32::MIN)
}

pub fn round_half_up(v: f32) -> f32 {
    (v + 0.5).floor()
}

/// The primitive a slot draws in this pose, if it is visible.
fn slot_prim(
    rig: &CompiledRig,
    pose: &PoseBuffer,
    atlas: &Atlas,
    snap: bool,
    slot: u16,
    scratch: &mut Vec<Vec2>,
) -> Option<DrawPrim> {
    let s = slot as usize;
    let att_idx = pose.attachments.get(s).copied().flatten()?;
    let (att, cslot) = (rig.attachments.get(att_idx as usize)?, rig.slots.get(s)?);
    let color = pose.colors.get(s).copied().unwrap_or(cslot.color);
    let alpha = color[3].clamp(0.0, 1.0) * cslot.group_alpha.clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return None;
    }
    let rgba = [color[0], color[1], color[2], alpha];
    let bone = pose.world.get(cslot.bone as usize)?;
    let mut a: Affine3A = bone.affine * att.local_transform.to_affine();
    let origin_before = a.translation;
    if snap {
        a.translation.x = round_half_up(a.translation.x);
        a.translation.y = round_half_up(a.translation.y);
    }
    debug_assert!(linear_2d(&a).is_finite() && translation_2d(&a).is_finite());
    // Image top-left in attachment-local (Y-down) space, and the atlas region.
    let (region_idx, corner) = match &att.kind {
        CompiledAttachmentKind::Sprite { region, pivot } => (*region, [-pivot.x, -pivot.y]),
        CompiledAttachmentKind::Sequence { cels } => {
            let c = pose.cels.get(s).copied().unwrap_or(-1);
            let cel = usize::try_from(c).ok().and_then(|c| cels.get(c))?;
            (cel.region, [cel.offset.x, cel.offset.y])
        }
        CompiledAttachmentKind::Mesh(mesh) => {
            let region = atlas.region(mesh.region)?;
            skin_slot_mesh(rig, pose, slot, scratch)?;
            let off = if snap {
                Vec2::new(
                    a.translation.x - origin_before.x,
                    a.translation.y - origin_before.y,
                )
            } else {
                Vec2::ZERO
            };
            // uv * original - trim, then to the page.
            let [rx, ry, _, _] = region.rect;
            let (ow, oh) = (region.original[0] as f32, region.original[1] as f32);
            let uvs = mesh
                .uvs
                .iter()
                .map(|uv| {
                    [
                        rx as f32 + uv.x * ow - region.trim[0] as f32,
                        ry as f32 + uv.y * oh - region.trim[1] as f32,
                    ]
                })
                .collect();
            return Some(DrawPrim::Mesh(DrawMesh {
                page: region.page,
                slot,
                attachment: att_idx,
                points: scratch
                    .iter()
                    .map(|v| to_godot_2d_point(*v + off))
                    .collect(),
                uvs,
                indices: mesh.indices.iter().map(|i| *i as i32).collect(),
                color: rgba,
                blend: cslot.blend_mode,
            }));
        }
        CompiledAttachmentKind::Hitbox { .. } => return None,
    };
    let region = atlas.region(region_idx)?;
    let [rx, ry, rw, rh] = region.rect;
    Some(DrawPrim::Quad(DrawQuad {
        page: region.page,
        region: region_idx,
        attachment: att_idx,
        dst: [
            corner[0] + region.trim[0] as f32,
            corner[1] + region.trim[1] as f32,
            rw as f32,
            rh as f32,
        ],
        src: [rx as f32, ry as f32, rw as f32, rh as f32],
        xf: to_godot_2d(&a),
        color: rgba,
        slot,
        blend: cslot.blend_mode,
    }))
}

/// Rebuild `out` from the pose: slots back to front, skipping empty or fully transparent ones,
/// with clip groups gathered. `scratch` is reused between calls.
pub fn build_draw_plan(
    rig: &CompiledRig,
    pose: &PoseBuffer,
    atlas: &Atlas,
    snap: bool,
    out: &mut DrawPlan,
) {
    out.units.clear();
    let mut scratch = Vec::new();
    let mut run: Vec<DrawPrim> = Vec::new();
    // The open group: its base (not yet pushed) and the layers collected so far.
    let mut open: Option<(DrawPrim, Vec<DrawPrim>)> = None;
    let close = |open: &mut Option<(DrawPrim, Vec<DrawPrim>)>,
                 run: &mut Vec<DrawPrim>,
                 units: &mut Vec<DrawUnit>| {
        match open.take() {
            Some((base, layers)) if layers.is_empty() => run.push(base),
            Some((base, layers)) => {
                if !run.is_empty() {
                    units.push(DrawUnit::Run(std::mem::take(run)));
                }
                units.push(DrawUnit::Group { base, layers });
            }
            None => {}
        }
    };
    for &slot in &pose.draw_order {
        let Some(prim) = slot_prim(rig, pose, atlas, snap, slot, &mut scratch) else {
            continue;
        };
        match rig.slots.get(slot as usize).and_then(|s| s.clip_base) {
            None => {
                close(&mut open, &mut run, &mut out.units);
                open = Some((prim, Vec::new()));
            }
            Some(base) => match &mut open {
                Some((b, layers)) if b.slot() == base => layers.push(prim),
                // A clipping slot with no visible base right before it draws nothing.
                _ => {}
            },
        }
    }
    close(&mut open, &mut run, &mut out.units);
    if !run.is_empty() {
        out.units.push(DrawUnit::Run(run));
    }
}

/// Every visible sprite or cel quad, back to front (meshes and clipping are in
/// [`build_draw_plan`]; this is what the pixel-parity tests against `petunia_bake` use).
pub fn build_draw_list(
    rig: &CompiledRig,
    pose: &PoseBuffer,
    atlas: &Atlas,
    snap: bool,
    out: &mut Vec<DrawQuad>,
) {
    out.clear();
    let mut scratch = Vec::new();
    for &slot in &pose.draw_order {
        if let Some(DrawPrim::Quad(q)) = slot_prim(rig, pose, atlas, snap, slot, &mut scratch) {
            out.push(q);
        }
    }
}

/// Bone world transform for Godot 2D (no snapping), for attaching nodes to bones.
pub fn bone_transform(pose: &PoseBuffer, bone: usize) -> Option<Xf2> {
    pose.world.get(bone).map(|w| to_godot_2d(&w.affine))
}

#[cfg(test)]
mod tests {
    use super::unit_draw_index;

    #[test]
    fn units_draw_below_the_nodes_children_in_order() {
        let n = 5;
        let idx: Vec<i32> = (0..n).map(|i| unit_draw_index(i, n)).collect();
        assert_eq!(idx, [-5, -4, -3, -2, -1]);
        assert!(idx.windows(2).all(|w| w[0] < w[1]), "back to front");
        assert!(idx.iter().all(|i| *i < 0), "below child items (0..)");
        assert_eq!(unit_draw_index(0, 1), -1);
        assert_eq!(unit_draw_index(0, usize::MAX), i32::MIN, "saturates");
    }
}
