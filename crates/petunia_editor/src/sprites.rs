//! Sprites for the viewport: the current drawing of every visible slot, as a
//! textured rectangle with a world matrix, in draw order.
//!
//! Space: an attachment's local space is the bone's space, +X along the bone,
//! Y up. A sprite image has its origin top-left with Y down, so a pivot at
//! `(px, py)` puts the image's left edge at `-px` and its top edge at `+py`.

use glam::Affine3A;
use petunia_core::id::AssetId;
use petunia_core::skeleton::{Attachment, BlendMode, CelSource};
use serde::Serialize;

use crate::animate::PoseFrame;
use crate::editor::Editor;

/// One quad to draw. The image is fetched by `image` (an asset ID) from the `petunia` URI scheme.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpriteView {
    /// Slot ID; stable while the layer exists (the renderer reuses its mesh).
    pub slot: String,
    /// Asset ID of the image file.
    pub image: String,
    /// `[a, b, c, d, tx, ty]`: the world matrix of the attachment space (`x' = a x + c y + tx`).
    pub matrix: [f32; 6],
    /// `[x0, y0, x1, y1]` of the quad in attachment space (Y up): left, bottom, right, top.
    pub rect: [f32; 4],
    /// `[u0, v0, u1, v1]` into the image, V from the top of the image downwards.
    pub uv: [f32; 4],
    /// Slot alpha times the product of the group opacities.
    pub opacity: f32,
    /// Slot tint (sRGB).
    pub color: [f32; 3],
    pub blend: &'static str,
    /// Slot ID of the layer this one is clipped to (drawn only where that layer has alpha).
    pub clip_base: Option<String>,
    /// Set for drawn cels: `image` is `raster:<id>` and the pixels come from the paint tile
    /// payloads (`paint_wire`), not from the `petunia` URI scheme. `rect` and `uv` cover the
    /// image's tile-aligned extent.
    pub raster: Option<RasterSprite>,
}

/// A drawn cel's texture key.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterSprite {
    /// Image id (hex).
    pub id: String,
    /// The texture cache is stale when this changes (undo, redo, open).
    pub epoch: u32,
    /// Where the cel's top-left is in attachment space (`[offset.x, -offset.y]`), so the
    /// viewport can place the texture from its own tile extent.
    pub origin: [f32; 2],
}

fn blend_name(b: BlendMode) -> &'static str {
    match b {
        BlendMode::Normal => "normal",
        BlendMode::Additive => "additive",
        BlendMode::Multiply => "multiply",
        BlendMode::Screen => "screen",
    }
}

fn affine_row(a: &Affine3A) -> [f32; 6] {
    [
        a.matrix3.x_axis.x,
        a.matrix3.x_axis.y,
        a.matrix3.y_axis.x,
        a.matrix3.y_axis.y,
        a.translation.x,
        a.translation.y,
    ]
}

/// Sprites back to front for the pose frame. Slots without an attachment, with a missing
/// image, an empty cel or zero opacity are skipped.
pub fn build_sprites(ed: &Editor, frame: &PoseFrame) -> Vec<SpriteView> {
    let Some(sk) = ed.skeleton() else {
        return Vec::new();
    };
    let dir = ed.path.as_deref();
    let mut out = Vec::new();
    // Layers hidden in the layers list (per-user view state) are not drawn in the viewport.
    let hidden = crate::layers::layer_flags(sk, &ed.view_state).hidden;
    let skin = ed.view_skin(sk);
    let clip_bases = sk.clip_bases();
    for (slot_id, group_alpha) in crate::events::layer_order(sk, frame) {
        if hidden.contains(&slot_id) {
            continue;
        }
        let Some(slot) = sk.slots.get(&slot_id) else {
            continue;
        };
        let Some(Some(att_id)) = frame.attachment.get(&slot_id).copied() else {
            continue;
        };
        let Some(att) = sk.attachment(skin, slot_id, att_id) else {
            continue;
        };
        let Some(bone) = frame.world.get(&slot.bone) else {
            continue;
        };
        let color = frame.color.get(&slot_id).copied().unwrap_or(slot.color);
        let opacity = color[3] * group_alpha;
        if opacity <= 0.0 {
            continue;
        }
        // (image, region within it, rect in attachment space, local transform)
        let (asset, region, local, offset, pivot): (AssetId, Option<[u32; 4]>, _, _, _) = match att
        {
            Attachment::Sprite {
                asset,
                region,
                pivot,
                local_transform,
                ..
            } => (*asset, *region, *local_transform, None, Some(*pivot)),
            Attachment::Sequence {
                cels,
                local_transform,
                ..
            } => {
                let Some(Some(cel_id)) = frame.cel.get(&slot_id).copied() else {
                    continue;
                };
                let Some(cel) = cels.get(&cel_id) else {
                    continue;
                };
                match &cel.source {
                    CelSource::Asset { asset, region, .. } => {
                        (*asset, *region, *local_transform, Some(cel.offset), None)
                    }
                    // Drawn cels: pixels live in `Document::images` (see `paint_mode`).
                    CelSource::Raster(img) => {
                        let world =
                            crate::paint_mode::layer_matrix_override(ed, slot_id, bone.affine)
                                .unwrap_or(bone.affine * local_transform.to_affine());
                        if let Some(sv) = crate::paint_mode::raster_sprite_view(
                            ed,
                            *img,
                            cel.offset,
                            slot_id.to_string(),
                            affine_row(&world),
                            opacity,
                            [color[0], color[1], color[2]],
                            blend_name(slot.blend_mode),
                        ) {
                            out.push(SpriteView {
                                clip_base: clip_bases.get(&slot_id).map(|b| b.to_string()),
                                ..sv
                            });
                        }
                        continue;
                    }
                }
            }
            // TODO(P2 editor PR): draw skinned meshes in the viewport; hitboxes get a gizmo.
            Attachment::Mesh { .. } | Attachment::Hitbox { .. } => continue,
        };
        let Some((iw, ih)) = ed.images.size(&ed.doc, dir, asset) else {
            continue;
        };
        let [rx, ry, rw, rh] = region.unwrap_or([0, 0, iw, ih]);
        if rw == 0 || rh == 0 || rx.saturating_add(rw) > iw || ry.saturating_add(rh) > ih {
            continue;
        }
        let (w, h) = (rw as f32, rh as f32);
        let rect = match (pivot, offset) {
            (Some(p), _) => [-p.x, p.y - h, w - p.x, p.y],
            (None, Some(o)) => [o.x, -(o.y + h), o.x + w, -o.y],
            (None, None) => [0.0, -h, w, 0.0],
        };
        let world = crate::paint_mode::layer_matrix_override(ed, slot_id, bone.affine)
            .unwrap_or(bone.affine * local.to_affine());
        out.push(SpriteView {
            slot: slot_id.to_string(),
            image: asset.to_string(),
            matrix: affine_row(&world),
            rect,
            uv: [
                rx as f32 / iw as f32,
                ry as f32 / ih as f32,
                (rx + rw) as f32 / iw as f32,
                (ry + rh) as f32 / ih as f32,
            ],
            opacity,
            color: [color[0], color[1], color[2]],
            blend: blend_name(slot.blend_mode),
            clip_base: clip_bases.get(&slot_id).map(|b| b.to_string()),
            raster: None,
        });
    }
    out
}
