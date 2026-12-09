//! Meshes in the ViewModel: skinned vertices, the edit and weight overlays, hitboxes and the
//! mesh panel's state.
//!
//! Skinning choice: meshes are skinned on the CPU with the core's `skin_mesh` (the same code
//! the runtimes use, so what the editor shows is what a game shows, influence cap included) and
//! the ViewModel carries world-space vertex arrays. The webview just uploads them; a GPU
//! skinning path can replace this later without changing the document or the wire.

use glam::{Mat2, Vec2};
use petunia_core::eval::skin_mesh;
use petunia_core::id::{AttachmentId, SlotId};
use petunia_core::math::{WorldBonePose, linear_2d};
use petunia_core::runtime::{CompiledAttachmentKind, CompiledRig, compile_rig};
use petunia_core::skeleton::{Attachment, BlendMode, Skeleton};
use serde::Serialize;

use crate::anim::EditorMode;
use crate::animate::PoseFrame;
use crate::editor::Editor;
use crate::mesh_edit::{BrushSettings, MeshMode};

/// World-space vertices of one skinned mesh plus the linear part of the local-to-world map of
/// each vertex (skinning is affine in the local position, so a world delta maps back exactly).
#[derive(Clone, Debug)]
pub struct Skinned {
    pub positions: Vec<Vec2>,
    pub jac: Vec<Mat2>,
}

/// A compiled rig and the bone world matrices of one pose, to skin meshes with.
pub struct SkinCtx {
    rig: CompiledRig,
    world: Vec<WorldBonePose>,
}

impl SkinCtx {
    pub fn new(sk: &Skeleton, frame: &PoseFrame) -> Option<Self> {
        let rig = compile_rig(sk).ok()?;
        let ids = rig.ids.as_ref()?;
        let world = ids
            .bones
            .iter()
            .map(|b| {
                frame
                    .world
                    .get(b)
                    .copied()
                    .unwrap_or(WorldBonePose::IDENTITY)
            })
            .collect();
        Some(Self { rig, world })
    }

    /// Skin the mesh attachment `(slot, att)` with deform offsets `deform` (empty = none).
    pub fn skin(&self, slot: SlotId, att: AttachmentId, deform: &[Vec2]) -> Option<Skinned> {
        let ids = self.rig.ids.as_ref()?;
        let si = ids.slots.iter().position(|s| *s == slot)?;
        let ai = ids.attachments.iter().position(|a| *a == (slot, att))?;
        let ca = self.rig.attachments.get(ai)?;
        let CompiledAttachmentKind::Mesh(m) = &ca.kind else {
            return None;
        };
        let bone = self.rig.slots.get(si)?.bone as usize;
        let mut positions = Vec::new();
        skin_mesh(
            m,
            &ca.local_transform,
            bone,
            deform,
            &self.world,
            &mut positions,
        );
        let lt = ca.local_transform.linear();
        let lin = |b: usize| {
            self.world
                .get(b)
                .map_or(Mat2::IDENTITY, |w| linear_2d(&w.affine))
        };
        let jac = (0..m.vertices.len())
            .map(|i| {
                if !m.is_weighted() {
                    return lin(bone) * lt;
                }
                let mut acc = Mat2::ZERO;
                for inf in m.influences(i) {
                    let b = inf.bind as usize;
                    if let (Some(bb), Some(bm)) = (m.bind_bones.get(b), m.bind_mats.get(b)) {
                        acc += (lin(*bb as usize) * bm.matrix2 * lt) * inf.weight;
                    }
                }
                acc
            })
            .collect();
        Some(Skinned { positions, jac })
    }
}

impl Editor {
    /// Deform offsets currently shown for `(slot, att)`: the evaluated deform track in Animate
    /// mode, with un-keyed pending edits on top; empty in Setup mode.
    pub fn display_deform(&self, frame: &PoseFrame, slot: SlotId, att: AttachmentId) -> Vec<Vec2> {
        if self.mode != EditorMode::Animate {
            return Vec::new();
        }
        if let Some(p) = &self.mesh.pending
            && p.slot == slot
            && p.att == att
            && Some(p.clip) == self.active_clip_id()
            && p.time == self.playhead_ticks()
        {
            return p.offsets.clone();
        }
        frame.deform.get(&slot).cloned().unwrap_or_default()
    }

    /// Skinned world positions and Jacobians of the target mesh (or of the active hitbox's
    /// points) in the current pose.
    pub fn target_skinned(&self) -> Option<Skinned> {
        let sk = self.skeleton()?;
        let frame = self.pose_frame();
        if let Some(id) = self.mesh.hitbox {
            let slot = self.mesh_target_slot()?;
            let Attachment::Hitbox { points, .. } =
                sk.attachment(self.edit_skin_of(sk), slot, id)?
            else {
                return None;
            };
            let w = frame.world.get(&sk.slots.get(&slot)?.bone)?;
            let lin = linear_2d(&w.affine);
            let m = petunia_core::math::affine2_of(&w.affine);
            return Some(Skinned {
                positions: points.iter().map(|p| m.transform_point2(*p)).collect(),
                jac: vec![lin; points.len()],
            });
        }
        let t = self.mesh_target()?;
        let ctx = SkinCtx::new(sk, &frame)?;
        let deform = self.display_deform(&frame, t.slot, t.att);
        ctx.skin(t.slot, t.att, &deform)
    }

    pub fn mesh_world_positions(&self, slot: SlotId, deform: &[Vec2]) -> Option<Vec<Vec2>> {
        let sk = self.skeleton()?;
        let frame = self.pose_frame();
        let att = self.current_attachment(slot)?;
        let ctx = SkinCtx::new(sk, &frame)?;
        let d = if deform.is_empty() {
            self.display_deform(&frame, slot, att)
        } else {
            deform.to_vec()
        };
        ctx.skin(slot, att, &d).map(|s| s.positions)
    }
}

// ------------------------------------------------------------------ wire types

/// One textured mesh to draw. `positions` are world-space `x, y` pairs.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshGeom {
    pub slot: String,
    pub image: String,
    pub positions: Vec<f32>,
    /// Normalized to the whole image (`v` from the top).
    pub uvs: Vec<f32>,
    pub indices: Vec<u32>,
    pub opacity: f32,
    pub color: [f32; 3],
    pub blend: &'static str,
    /// Draw position among the sprites: the mesh draws between sprite `order - 1` and `order`.
    pub order: f32,
}

/// Wireframe, vertices and heatmap of the mesh being edited or painted.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshOverlay {
    pub positions: Vec<f32>,
    pub indices: Vec<u32>,
    pub hull: u32,
    pub selected: Vec<u32>,
    /// Weight of the active bone per vertex, when painting weights.
    pub heat: Option<Vec<f32>>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HitboxView {
    pub id: String,
    pub slot: String,
    pub name: String,
    /// World-space `x, y` pairs.
    pub points: Vec<f32>,
    pub active: bool,
    pub selected: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HitboxItem {
    pub id: String,
    pub name: String,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetView {
    pub slot: String,
    pub name: String,
    /// `"sprite"`, `"cel"` (a layer with cels), `"mesh"`, `"hitbox"` or `"none"`.
    pub kind: &'static str,
    pub vertices: usize,
    pub triangles: usize,
    pub hull: u32,
    pub weighted: usize,
    pub bound_bones: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct GenView {
    pub detail: f32,
    pub density: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshUiView {
    pub mode: MeshMode,
    pub target: Option<TargetView>,
    pub generate: GenView,
    pub brush: BrushSettings,
    pub locked: Vec<String>,
    pub auto_selected_vertices: bool,
    pub auto_selected_bones: bool,
    pub show_hitboxes: bool,
    pub hitboxes: Vec<HitboxItem>,
    /// Points placed so far while drawing a hitbox.
    pub drawing: Option<usize>,
    pub selected_count: usize,
    pub heat_bone: Option<String>,
    /// A vertex operator or weight stroke is running.
    pub busy: bool,
    /// Selection rectangle in world space `[x0, y0, x1, y1]`.
    pub box_select: Option<[f32; 4]>,
    /// Weight brush circle `[x, y, radius]` in world space.
    pub cursor: Option<[f32; 3]>,
    /// Hitbox points being drawn (world `x, y` pairs).
    pub draw_points: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshViewModel {
    pub meshes: Vec<MeshGeom>,
    pub overlay: Option<MeshOverlay>,
    pub hitboxes: Vec<HitboxView>,
    pub ui: MeshUiView,
}

fn flat(v: &[Vec2]) -> Vec<f32> {
    v.iter().flat_map(|p| [p.x, p.y]).collect()
}

fn blend_name(b: BlendMode) -> &'static str {
    match b {
        BlendMode::Normal => "normal",
        BlendMode::Additive => "additive",
        BlendMode::Multiply => "multiply",
        BlendMode::Screen => "screen",
    }
}

/// Build the mesh part of the ViewModel for `frame`.
pub fn build_mesh_view(ed: &Editor, frame: &PoseFrame) -> MeshViewModel {
    let mut meshes = Vec::new();
    let mut hitboxes = Vec::new();
    let mut overlay = None;
    let mut ui_hitboxes = Vec::new();
    let mut target_view = None;
    let target = ed.mesh_target();
    let target_slot = ed.mesh_target_slot();
    let mut skinned_target: Option<Skinned> = None;
    if let Some(sk) = ed.skeleton() {
        let ctx = SkinCtx::new(sk, frame);
        let hidden = crate::layers::layer_flags(sk, &ed.view_state).hidden;
        let dir = ed.path.as_deref();
        let mut drawn_before = 0usize;
        for (slot_id, group_alpha) in sk.flatten_layers() {
            let Some(slot) = sk.slots.get(&slot_id) else {
                continue;
            };
            let att_id = frame.attachment.get(&slot_id).copied().flatten();
            let att = att_id.and_then(|a| sk.attachment(sk.default_skin, slot_id, a));
            match att {
                Some(Attachment::Sprite { .. } | Attachment::Sequence { .. }) => {
                    if !hidden.contains(&slot_id) {
                        drawn_before += 1;
                    }
                }
                Some(Attachment::Mesh {
                    asset,
                    region,
                    uvs,
                    indices,
                    ..
                }) if !hidden.contains(&slot_id) => {
                    let (Some(ctx), Some(a)) = (&ctx, att_id) else {
                        continue;
                    };
                    let deform = ed.display_deform(frame, slot_id, a);
                    let Some(s) = ctx.skin(slot_id, a, &deform) else {
                        continue;
                    };
                    if ed.mesh_target().is_some_and(|t| t.slot == slot_id) {
                        skinned_target = Some(s.clone());
                    }
                    let color = frame.color.get(&slot_id).copied().unwrap_or(slot.color);
                    let opacity = color[3] * group_alpha;
                    let Some((iw, ih)) = ed.images.size(&ed.doc, dir, *asset) else {
                        continue;
                    };
                    let [rx, ry, rw, rh] = region.unwrap_or([0, 0, iw, ih]);
                    let uv: Vec<f32> = uvs
                        .iter()
                        .flat_map(|u| {
                            [
                                (rx as f32 + u.x * rw as f32) / iw as f32,
                                (ry as f32 + u.y * rh as f32) / ih as f32,
                            ]
                        })
                        .collect();
                    if opacity > 0.0 {
                        meshes.push(MeshGeom {
                            slot: slot_id.to_string(),
                            image: asset.to_string(),
                            positions: flat(&s.positions),
                            uvs: uv,
                            indices: indices.clone(),
                            opacity,
                            color: [color[0], color[1], color[2]],
                            blend: blend_name(slot.blend_mode),
                            order: drawn_before as f32,
                        });
                    }
                }
                _ => {}
            }
            // Hitboxes of this slot (any attachment of the slot, drawn or not).
            let Some(w) = frame.world.get(&slot.bone) else {
                continue;
            };
            let m = petunia_core::math::affine2_of(&w.affine);
            for ((s, a), payload) in sk
                .skins
                .get(&sk.default_skin)
                .map(|s| s.attachments.iter())
                .into_iter()
                .flatten()
            {
                if *s != slot_id {
                    continue;
                }
                let Attachment::Hitbox { name, points, .. } = payload else {
                    continue;
                };
                let active = ed.mesh.hitbox == Some(*a) && target_slot == Some(slot_id);
                if target_slot == Some(slot_id) {
                    ui_hitboxes.push(HitboxItem {
                        id: a.to_string(),
                        name: name.clone(),
                        active,
                    });
                }
                if ed.mesh.show_hitboxes || active {
                    hitboxes.push(HitboxView {
                        id: a.to_string(),
                        slot: slot_id.to_string(),
                        name: name.clone(),
                        points: flat(
                            &points
                                .iter()
                                .map(|p| m.transform_point2(*p))
                                .collect::<Vec<_>>(),
                        ),
                        active,
                        selected: if active {
                            ed.mesh.selected.iter().copied().collect()
                        } else {
                            Vec::new()
                        },
                    });
                }
            }
        }
        // The target layer's description.
        if let Some(slot_id) = target_slot {
            let name = sk
                .slots
                .get(&slot_id)
                .map(|s| s.name.clone())
                .unwrap_or_default();
            let att = target.and_then(|t| ed.attachment_at(t));
            let mut tv = TargetView {
                slot: slot_id.to_string(),
                name,
                kind: "none",
                vertices: 0,
                triangles: 0,
                hull: 0,
                weighted: 0,
                bound_bones: 0,
            };
            match att {
                Some(Attachment::Sprite { .. }) => tv.kind = "sprite",
                Some(Attachment::Sequence { .. }) => tv.kind = "cel",
                Some(Attachment::Hitbox { .. }) => tv.kind = "hitbox",
                Some(Attachment::Mesh {
                    vertices,
                    indices,
                    hull,
                    weights,
                    bind,
                    ..
                }) => {
                    tv.kind = "mesh";
                    tv.vertices = vertices.len();
                    tv.triangles = indices.len() / 3;
                    tv.hull = *hull;
                    tv.weighted = weights.iter().filter(|w| !w.0.is_empty()).count();
                    tv.bound_bones = bind.as_ref().map_or(0, |b| b.inverse_binds.len());
                }
                None => {}
            }
            target_view = Some(tv);
        }
    }
    // Wireframe / heat overlay of the target mesh.
    let editing = ed.mesh.mode != MeshMode::Off;
    if editing
        && ed.mesh.hitbox.is_none()
        && let (Some((t, parts)), Some(s)) = (ed.target_mesh(), skinned_target.as_ref())
    {
        let heat = (ed.mesh.mode == MeshMode::Weights).then(|| {
            let bone = ed.selection.active;
            let slot_bone = ed
                .skeleton()
                .and_then(|sk| sk.slots.get(&t.slot))
                .map(|s| s.bone);
            (0..parts.vertices.len())
                .map(|i| match parts.weights.get(i) {
                    Some(w) if !w.0.is_empty() => {
                        w.0.iter()
                            .find(|(b, _)| Some(*b) == bone)
                            .map_or(0.0, |(_, x)| *x)
                    }
                    _ => f32::from(bone.is_some() && bone == slot_bone),
                })
                .collect::<Vec<f32>>()
        });
        overlay = Some(MeshOverlay {
            positions: flat(&s.positions),
            indices: parts.indices.clone(),
            hull: parts.hull,
            selected: ed.mesh.selected.iter().copied().collect(),
            heat,
        });
    }
    let heat_bone = (ed.mesh.mode == MeshMode::Weights)
        .then(|| {
            ed.selection
                .active
                .and_then(|b| ed.skeleton()?.bones.get(&b).map(|x| x.name.clone()))
        })
        .flatten();
    let ui = MeshUiView {
        mode: ed.mesh.mode,
        target: target_view,
        generate: GenView {
            detail: ed.mesh.generate.detail,
            density: ed.mesh.generate.density,
        },
        brush: ed.mesh.brush,
        locked: ed.mesh.locked.iter().map(ToString::to_string).collect(),
        auto_selected_vertices: ed.mesh.auto_selected_vertices,
        auto_selected_bones: ed.mesh.auto_selected_bones,
        show_hitboxes: ed.mesh.show_hitboxes,
        hitboxes: ui_hitboxes,
        drawing: ed.mesh.hitbox_draw.as_ref().map(|(_, p)| p.len()),
        selected_count: ed.mesh.selected.len(),
        heat_bone,
        busy: ed.mesh.modal.is_some() || ed.mesh.stroke.is_some(),
        box_select: match ed.mesh.drag {
            Some(crate::mesh_edit::Drag::Box { start, cur, .. }) => {
                Some([start.x, start.y, cur.x, cur.y])
            }
            _ => None,
        },
        cursor: (ed.mesh.mode == MeshMode::Weights && ed.mesh.pointer_in_viewport)
            .then_some(ed.mesh.cursor)
            .flatten()
            .map(|c| [c.x, c.y, ed.mesh.brush.size * 0.5]),
        draw_points: ed
            .mesh
            .hitbox_draw
            .as_ref()
            .map(|(_, p)| flat(p))
            .unwrap_or_default(),
    };
    MeshViewModel {
        meshes,
        overlay,
        hitboxes,
        ui,
    }
}
