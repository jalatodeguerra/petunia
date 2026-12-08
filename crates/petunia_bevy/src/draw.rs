//! Engine-independent geometry: what to draw for a pose, in skeleton space.
//!
//! Bevy uses identity axes (design doc section 3), so core's Y-up world space is Bevy's 2D world
//! space and the output here needs no conversion. Conventions match `petunia_bake::render`:
//! - `Sprite` pixel `(u, v)` of the original image sits at attachment-local `(u - px, py - v)`.
//! - `Sequence` cel pixel `(u, v)` sits at attachment-local `(offset.x + u, -(offset.y + v))`.
//!   (`export_runtime` already folds raster tile origins into `offset`.)
//! - The attachment world matrix is `bone_world * local_transform`. Pixel snapping rounds its
//!   origin half-up to a whole pixel once per attachment (a skinned mesh moves as a whole by the
//!   same offset); bones are never snapped.

use glam::{Affine3A, Vec2, Vec3A};
use petunia_core::eval::{PoseBuffer, skin_slot_mesh};
use petunia_core::runtime::{CompiledAttachmentKind, CompiledRig};
use petunia_core::skeleton::BlendMode;

use crate::asset::Atlas;

/// Round half-up, the shared pixel-snap rule.
pub fn round_half_up(v: f32) -> f32 {
    (v + 0.5).floor()
}

/// One slot's triangles in skeleton space, with atlas-page UVs (origin top-left).
#[derive(Clone, PartialEq, Debug, Default)]
pub struct DrawSlot {
    pub slot: u16,
    pub page: usize,
    pub positions: Vec<Vec2>,
    /// Normalised page coordinates (`0..1`, V down), one per position.
    pub uvs: Vec<Vec2>,
    pub indices: Vec<u32>,
    /// Straight-alpha sRGB; alpha includes the layer-group opacity.
    pub color: [f32; 4],
    pub blend: BlendMode,
    /// For a clipping slot, the slot whose coverage masks it.
    pub clip_base: Option<u16>,
}

/// Page size lookup: `None` while the page image is not loaded.
pub type PageSize<'a> = &'a dyn Fn(usize) -> Option<[u32; 2]>;

/// What geometry building reads: the rig, the evaluated pose and the atlas.
#[derive(Clone, Copy)]
pub struct DrawContext<'a> {
    pub rig: &'a CompiledRig,
    pub pose: &'a PoseBuffer,
    pub atlas: &'a Atlas,
    /// Round attachment origins to whole pixels (half-up).
    pub snap: bool,
    pub page_size: PageSize<'a>,
}

/// Fill `out` with the geometry of `slot`, or return `false` if it has nothing to draw (no
/// attachment, a hitbox, a fully transparent slot, an empty cel, a missing region or page).
pub fn build_slot(
    cx: &DrawContext<'_>,
    slot: u16,
    scratch: &mut Vec<Vec2>,
    out: &mut DrawSlot,
) -> bool {
    let DrawContext {
        rig,
        pose,
        atlas,
        snap,
        page_size,
    } = *cx;
    out.positions.clear();
    out.uvs.clear();
    out.indices.clear();
    let s = slot as usize;
    let Some(att_idx) = pose.attachments.get(s).copied().flatten() else {
        return false;
    };
    let (Some(att), Some(cslot)) = (rig.attachments.get(att_idx as usize), rig.slots.get(s)) else {
        return false;
    };
    let color = pose.colors.get(s).copied().unwrap_or(cslot.color);
    let alpha = color[3].clamp(0.0, 1.0) * cslot.group_alpha.clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return false;
    }
    let Some(bone) = pose.world.get(cslot.bone as usize) else {
        return false;
    };
    let unsnapped: Affine3A = bone.affine * att.local_transform.to_affine();
    let mut a = unsnapped;
    if snap {
        a.translation.x = round_half_up(a.translation.x);
        a.translation.y = round_half_up(a.translation.y);
    }
    if !(a.matrix3.is_finite() && a.translation.is_finite()) {
        return false;
    }
    let world = |p: Vec2| -> Vec2 {
        let w = a.transform_point3a(Vec3A::new(p.x, p.y, 0.0));
        Vec2::new(w.x, w.y)
    };
    let (region_idx, corner) = match &att.kind {
        CompiledAttachmentKind::Sprite { region, pivot } => {
            (*region, Vec2::new(-pivot.x, -pivot.y))
        }
        CompiledAttachmentKind::Sequence { cels } => {
            let c = pose.cels.get(s).copied().unwrap_or(-1);
            let Some(cel) = usize::try_from(c).ok().and_then(|c| cels.get(c)) else {
                return false;
            };
            (cel.region, cel.offset)
        }
        CompiledAttachmentKind::Mesh(mesh) => {
            let Some(region) = atlas.region(mesh.region) else {
                return false;
            };
            let Some([pw, ph]) = page_size(region.page) else {
                return false;
            };
            if skin_slot_mesh(rig, pose, slot, scratch).is_none() || scratch.len() != mesh.uvs.len()
            {
                return false;
            }
            if mesh.indices.iter().any(|&i| i as usize >= scratch.len()) {
                return false;
            }
            // The snapped attachment origin moves the whole mesh by one offset.
            let delta = Vec2::new(
                a.translation.x - unsnapped.translation.x,
                a.translation.y - unsnapped.translation.y,
            );
            let [rx, ry, _, _] = region.rect;
            let (ow, oh) = (region.original[0] as f32, region.original[1] as f32);
            out.positions.extend(scratch.iter().map(|p| *p + delta));
            // Mesh UVs are normalised over the original (untrimmed) image.
            out.uvs.extend(mesh.uvs.iter().map(|uv| {
                Vec2::new(
                    (rx as f32 + uv.x * ow - region.trim[0] as f32) / pw as f32,
                    (ry as f32 + uv.y * oh - region.trim[1] as f32) / ph as f32,
                )
            }));
            out.indices.extend_from_slice(&mesh.indices);
            return finish(out, slot, region.page, color, alpha, cslot);
        }
        CompiledAttachmentKind::Hitbox { .. } => return false,
    };
    let Some(region) = atlas.region(region_idx) else {
        return false;
    };
    let Some([pw, ph]) = page_size(region.page) else {
        return false;
    };
    let [rx, ry, rw, rh] = region.rect;
    // Top-left of the stored pixels in the image's Y-down pixel frame; pixel (u, v) of the
    // image is at local `(corner.x + u, -(corner.y + v))`.
    let x0 = corner.x + region.trim[0] as f32;
    let y0 = corner.y + region.trim[1] as f32;
    let (w, h) = (rw as f32, rh as f32);
    for (dx, dy) in [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)] {
        out.positions.push(world(Vec2::new(x0 + dx, -(y0 + dy))));
        out.uvs.push(Vec2::new(
            (rx as f32 + dx) / pw as f32,
            (ry as f32 + dy) / ph as f32,
        ));
    }
    out.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    finish(out, slot, region.page, color, alpha, cslot)
}

fn finish(
    out: &mut DrawSlot,
    slot: u16,
    page: usize,
    color: [f32; 4],
    alpha: f32,
    cslot: &petunia_core::runtime::CompiledSlot,
) -> bool {
    out.slot = slot;
    out.page = page;
    out.color = [color[0], color[1], color[2], alpha];
    out.blend = cslot.blend_mode;
    out.clip_base = if cslot.clip_to_below {
        cslot.clip_base
    } else {
        None
    };
    true
}

/// Every drawable slot, back to front (reusing `out`'s allocations where it can).
pub fn build_draw_list(
    rig: &CompiledRig,
    pose: &PoseBuffer,
    atlas: &Atlas,
    snap: bool,
    page_size: PageSize<'_>,
    out: &mut Vec<DrawSlot>,
) {
    build_draw_list_with(rig, pose, atlas, snap, page_size, out, &mut Vec::new());
}

/// [`build_draw_list`] with a caller-owned skinning scratch buffer (no per-call allocation once
/// `out` and `scratch` have grown).
pub fn build_draw_list_with(
    rig: &CompiledRig,
    pose: &PoseBuffer,
    atlas: &Atlas,
    snap: bool,
    page_size: PageSize<'_>,
    out: &mut Vec<DrawSlot>,
    scratch: &mut Vec<Vec2>,
) {
    let cx = DrawContext {
        rig,
        pose,
        atlas,
        snap,
        page_size,
    };
    // Entries of `out` double as a pool: each is rebuilt in place, keeping its buffers.
    let mut n = 0;
    for &slot in &pose.draw_order {
        if n == out.len() {
            out.push(DrawSlot::default());
        }
        if build_slot(&cx, slot, scratch, &mut out[n]) {
            n += 1;
        }
    }
    out.truncate(n);
}

/// For each item of a draw list, whether it may draw: always for a normal slot, and for a
/// clipping slot only if it directly follows its base (or other clipping slots of the same base)
/// in the list, like `petunia_bake::render`. Anything else in between ends the group.
pub fn clip_groups_valid(list: &[DrawSlot], out: &mut Vec<bool>) {
    out.clear();
    let mut live_base: Option<u16> = None;
    for (i, d) in list.iter().enumerate() {
        match d.clip_base {
            None => {
                live_base = list
                    .get(i + 1)
                    .and_then(|n| (n.clip_base == Some(d.slot)).then_some(d.slot));
                out.push(true);
            }
            Some(b) => out.push(live_base == Some(b)),
        }
    }
}
