//! `runtime_format::v2`: the P2 runtime transfer format, and the one every writer uses.
//!
//! Changes from v1 (everything not listed is identical and reuses the v1 types):
//! - Slots gain `clip` and `clip_base`: the clip group's base slot index (see
//!   `CompiledSlot::clip_base`). Both default to "not clipping" when absent.
//! - Attachments are `{slot, transform, kind}` with a nested `kind` object (v1 flattens it) and
//!   two new kinds: `mesh` and `hitbox`.
//!   A `mesh` carries `region`, `vertices`/`uvs` (`[x, y]` pairs; vertices are attachment-local art
//!   pixels, Y up; uvs are normalized to the region with `v` down), `indices`, `hull`, and for a
//!   weighted mesh `bind_bones` (rig bone index per bind entry), `bind_mats` (six floats per
//!   entry, column-major `[a, b, c, d, tx, ty]` of `InverseBind * SlotBoneWorldAtBind`) and
//!   `weights` (one `[[bind_entry, weight], ...]` list per vertex, at most 8 entries, summing to
//!   1). An unweighted mesh has empty `bind_bones`, `bind_mats` and `weights` and follows the slot
//!   bone. The skinning formula is documented on [`crate::eval::skin_mesh`].
//!   A `hitbox` is a named polygon in slot-bone space; runtimes never draw it.
//! - The rig gains `events`: named event definitions with default payloads.
//! - Clips gain `deform_tracks`: dense per-vertex offsets per `(slot, mesh attachment)`.
//!
//! Loaders reject unknown major versions. [`super::load_json`] reads both v1 and v2.

use glam::{Affine2, Vec2};
use serde::{Deserialize, Serialize};

use super::v1::{self, bad, key_from, key_to, xf_to};
pub use super::v1::{
    Atlas, AtlasPage, AtlasRegion, AttachmentTrack, Blend, Bone, BoneTrack, CelTrack, ColorTrack,
    Constraint, Event, FlagsTrack, FormatError, Inherit, Key, ScalarTrack, Xform,
};
use crate::runtime as rt;
use crate::runtime::*;

pub const MAJOR: u16 = 2;
pub const MINOR: u16 = 0;

/// Most influences a vertex may carry in a file (the compile-time cap's upper bound).
const MAX_VERTEX_INFLUENCES: usize = rt::MAX_INFLUENCES as usize;

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct RuntimeFile {
    /// `(major, minor)`.
    pub format_version: (u16, u16),
    pub rig: Rig,
    pub clips: Vec<Clip>,
    pub atlas: Atlas,
    /// `BoneId` table (16-hex strings) for hot reload; index = bone index.
    #[serde(default)]
    pub bone_ids: Option<Vec<String>>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Rig {
    pub name: String,
    pub pixels_per_unit: f32,
    pub bones: Vec<Bone>,
    pub slots: Vec<Slot>,
    pub attachments: Vec<Attachment>,
    /// Slot indices, back to front.
    pub draw_order: Vec<u16>,
    pub constraints: Vec<Constraint>,
    #[serde(default)]
    pub events: Vec<EventDef>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct EventDef {
    pub name: String,
    #[serde(default)]
    pub int: i32,
    #[serde(default)]
    pub float: f32,
    #[serde(default)]
    pub string: String,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Slot {
    pub name: String,
    pub bone: u16,
    pub default_attachment: Option<u16>,
    pub color: [f32; 4],
    pub blend: Blend,
    pub group_alpha: f32,
    /// Draw only where the base slot has alpha.
    #[serde(default)]
    pub clip: bool,
    /// Base slot index of the clip group; present exactly when `clip` is set.
    #[serde(default)]
    pub clip_base: Option<u16>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Attachment {
    pub slot: u16,
    pub transform: Xform,
    pub kind: AttachmentKind,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AttachmentKind {
    Sprite {
        region: u32,
        pivot: [f32; 2],
    },
    Sequence {
        cels: Vec<v1::Cel>,
    },
    Mesh {
        region: u32,
        vertices: Vec<[f32; 2]>,
        uvs: Vec<[f32; 2]>,
        indices: Vec<u32>,
        hull: u32,
        #[serde(default)]
        bind_bones: Vec<u16>,
        #[serde(default)]
        bind_mats: Vec<[f32; 6]>,
        #[serde(default)]
        weights: Vec<Vec<(u16, f32)>>,
    },
    Hitbox {
        name: String,
        points: Vec<[f32; 2]>,
    },
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct DeformTrack {
    pub slot: u16,
    /// Index into the rig's attachments; must be a mesh.
    pub attachment: u16,
    /// One `[x, y]` offset per mesh vertex in every key.
    pub keys: Vec<Key<Vec<[f32; 2]>>>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Clip {
    pub name: String,
    pub duration: i64,
    pub looping: bool,
    pub bone_tracks: Vec<BoneTrack>,
    pub attachment_tracks: Vec<AttachmentTrack>,
    pub color_tracks: Vec<ColorTrack>,
    pub cel_tracks: Vec<CelTrack>,
    #[serde(default)]
    pub deform_tracks: Vec<DeformTrack>,
    pub ik_mix_tracks: Vec<ScalarTrack>,
    pub ik_softness_tracks: Vec<ScalarTrack>,
    pub ik_flags_tracks: Vec<FlagsTrack>,
    /// Sparse `[slot, offset]` lists.
    pub draw_order: Vec<Key<Vec<[i32; 2]>>>,
    pub events: Vec<Event>,
}

// ------------------------------------------------------------ conversions

fn v2(v: Vec2) -> [f32; 2] {
    v.to_array()
}

pub fn rig_to_v2(rig: &CompiledRig) -> Rig {
    // Bones, constraints and the shared slot fields come from the v1 lowering.
    let base = v1::rig_to_v1(rig);
    Rig {
        name: base.name,
        pixels_per_unit: base.pixels_per_unit,
        bones: base.bones,
        slots: base
            .slots
            .into_iter()
            .zip(&rig.slots)
            .map(|(s, c)| Slot {
                name: s.name,
                bone: s.bone,
                default_attachment: s.default_attachment,
                color: s.color,
                blend: s.blend,
                group_alpha: s.group_alpha,
                clip: c.clip_to_below,
                clip_base: c.clip_base,
            })
            .collect(),
        attachments: rig
            .attachments
            .iter()
            .map(|a| Attachment {
                slot: a.slot,
                transform: xf_to(&a.local_transform),
                kind: match &a.kind {
                    CompiledAttachmentKind::Sprite { region, pivot } => AttachmentKind::Sprite {
                        region: *region,
                        pivot: pivot.to_array(),
                    },
                    CompiledAttachmentKind::Sequence { cels } => AttachmentKind::Sequence {
                        cels: cels
                            .iter()
                            .map(|c| v1::Cel {
                                region: c.region,
                                offset: c.offset.to_array(),
                            })
                            .collect(),
                    },
                    CompiledAttachmentKind::Mesh(m) => AttachmentKind::Mesh {
                        region: m.region,
                        vertices: m.vertices.iter().copied().map(v2).collect(),
                        uvs: m.uvs.iter().copied().map(v2).collect(),
                        indices: m.indices.clone(),
                        hull: m.hull,
                        bind_bones: m.bind_bones.clone(),
                        bind_mats: m.bind_mats.iter().map(|b| b.to_cols_array()).collect(),
                        weights: if m.is_weighted() {
                            (0..m.vertices.len())
                                .map(|i| {
                                    m.influences(i).iter().map(|w| (w.bind, w.weight)).collect()
                                })
                                .collect()
                        } else {
                            Vec::new()
                        },
                    },
                    CompiledAttachmentKind::Hitbox { name, points } => AttachmentKind::Hitbox {
                        name: name.clone(),
                        points: points.iter().copied().map(v2).collect(),
                    },
                },
            })
            .collect(),
        draw_order: base.draw_order,
        constraints: base.constraints,
        events: rig
            .events
            .iter()
            .map(|e| EventDef {
                name: e.name.clone(),
                int: e.int,
                float: e.float,
                string: e.string.clone(),
            })
            .collect(),
    }
}

fn finite2(v: &[f32; 2]) -> bool {
    v.iter().all(|c| c.is_finite())
}

#[allow(clippy::too_many_arguments)]
fn mesh_from_v2(
    nb: usize,
    vertices: &[[f32; 2]],
    uvs: &[[f32; 2]],
    indices: &[u32],
    hull: u32,
    bind_bones: &[u16],
    bind_mats: &[[f32; 6]],
    weights: &[Vec<(u16, f32)>],
    region: u32,
) -> Result<CompiledMesh, FormatError> {
    let n = vertices.len();
    if uvs.len() != n {
        return bad("mesh: uv count does not match the vertex count");
    }
    if !vertices.iter().chain(uvs).all(finite2) {
        return bad("mesh: non-finite vertex or uv");
    }
    if indices.len() % 3 != 0 || indices.iter().any(|i| *i as usize >= n) {
        return bad("mesh: triangle index out of range");
    }
    if hull as usize > n || (hull != 0 && hull < 3) {
        return bad("mesh: hull length out of range");
    }
    if bind_bones.len() != bind_mats.len() {
        return bad("mesh: bind_bones and bind_mats differ in length");
    }
    if bind_bones.iter().any(|b| *b as usize >= nb) {
        return bad("mesh: bind bone out of range");
    }
    if bind_mats.iter().any(|m| !m.iter().all(|c| c.is_finite())) {
        return bad("mesh: non-finite bind matrix");
    }
    let mut mesh = CompiledMesh {
        region,
        vertices: vertices.iter().map(|v| Vec2::from_array(*v)).collect(),
        uvs: uvs.iter().map(|v| Vec2::from_array(*v)).collect(),
        indices: indices.to_vec(),
        hull,
        bind_bones: bind_bones.to_vec(),
        bind_mats: bind_mats.iter().map(Affine2::from_cols_array).collect(),
        weight_start: Vec::new(),
        weights: Vec::new(),
    };
    if weights.is_empty() {
        if !bind_bones.is_empty() {
            return bad("mesh: bind data without weights");
        }
        return Ok(mesh);
    }
    if weights.len() != n {
        return bad("mesh: weight list count does not match the vertex count");
    }
    mesh.weight_start.push(0);
    for w in weights {
        if w.is_empty() || w.len() > MAX_VERTEX_INFLUENCES {
            return bad("mesh: a vertex must have 1 to 8 influences");
        }
        let mut sum = 0.0f32;
        for (b, x) in w {
            if *b as usize >= bind_bones.len() {
                return bad("mesh: influence references a missing bind entry");
            }
            if !x.is_finite() || *x < 0.0 {
                return bad("mesh: weight is negative or non-finite");
            }
            sum += *x;
            mesh.weights.push(MeshWeight {
                bind: *b,
                weight: *x,
            });
        }
        if (sum - 1.0).abs() > 1e-3 {
            return bad("mesh: a vertex's weights do not sum to 1");
        }
        mesh.weight_start.push(mesh.weights.len() as u32);
    }
    Ok(mesh)
}

/// Convert and validate. Bone order must be depth-first pre-order with `parent < child`.
pub fn rig_from_v2(r: &Rig) -> Result<CompiledRig, FormatError> {
    // Shared structure (bones, slots, draw order, constraints) goes through the v1 validator with
    // placeholder attachments of the right count and slots; the real ones replace them below.
    let shell = v1::Rig {
        name: r.name.clone(),
        pixels_per_unit: r.pixels_per_unit,
        bones: r.bones.clone(),
        slots: r
            .slots
            .iter()
            .map(|s| v1::Slot {
                name: s.name.clone(),
                bone: s.bone,
                default_attachment: s.default_attachment,
                color: s.color,
                blend: s.blend,
                group_alpha: s.group_alpha,
            })
            .collect(),
        attachments: r
            .attachments
            .iter()
            .map(|a| v1::Attachment {
                slot: a.slot,
                transform: a.transform.clone(),
                kind: v1::AttachmentKind::Sequence { cels: Vec::new() },
            })
            .collect(),
        draw_order: r.draw_order.clone(),
        constraints: r.constraints.clone(),
    };
    let mut rig = v1::rig_from_v1(&shell)?;
    let nb = rig.bones.len();
    let ns = rig.slots.len();
    for (i, (s, c)) in r.slots.iter().zip(rig.slots.iter_mut()).enumerate() {
        c.clip_to_below = s.clip;
        match (s.clip, s.clip_base) {
            (false, None) => {}
            (true, Some(b)) if (b as usize) < ns && b as usize != i => c.clip_base = Some(b),
            _ => return bad("slot: clip and clip_base disagree or are out of range"),
        }
    }
    // A clip group is contiguous in draw order: the base is a non-clipping slot drawn before the
    // clipping slot, and everything drawn between them clips to that same base.
    {
        let mut pos = vec![0usize; ns];
        for (p, &s) in rig.draw_order.iter().enumerate() {
            pos[s as usize] = p;
        }
        for (i, s) in r.slots.iter().enumerate() {
            let Some(b) = s.clip_base else { continue };
            let b = b as usize;
            if r.slots[b].clip || pos[b] >= pos[i] {
                return bad("slot: clip base must be a non-clipping slot drawn before the slot");
            }
            for &mid in &rig.draw_order[pos[b] + 1..pos[i]] {
                let m = &r.slots[mid as usize];
                if !m.clip || m.clip_base != Some(b as u16) {
                    return bad("slot: a clip group must be contiguous in draw order");
                }
            }
        }
    }
    for (a, c) in r.attachments.iter().zip(rig.attachments.iter_mut()) {
        c.kind = match &a.kind {
            AttachmentKind::Sprite { region, pivot } => {
                if !finite2(pivot) {
                    return bad("sprite: non-finite pivot");
                }
                CompiledAttachmentKind::Sprite {
                    region: *region,
                    pivot: Vec2::from_array(*pivot),
                }
            }
            AttachmentKind::Sequence { cels } => {
                if !cels.iter().all(|c| finite2(&c.offset)) {
                    return bad("sequence: non-finite cel offset");
                }
                CompiledAttachmentKind::Sequence {
                    cels: cels
                        .iter()
                        .map(|c| CompiledCel {
                            region: c.region,
                            offset: Vec2::from_array(c.offset),
                        })
                        .collect(),
                }
            }
            AttachmentKind::Mesh {
                region,
                vertices,
                uvs,
                indices,
                hull,
                bind_bones,
                bind_mats,
                weights,
            } => CompiledAttachmentKind::Mesh(Box::new(mesh_from_v2(
                nb, vertices, uvs, indices, *hull, bind_bones, bind_mats, weights, *region,
            )?)),
            AttachmentKind::Hitbox { name, points } => {
                if !points.iter().all(finite2) {
                    return bad("hitbox: non-finite point");
                }
                CompiledAttachmentKind::Hitbox {
                    name: name.clone(),
                    points: points.iter().map(|p| Vec2::from_array(*p)).collect(),
                }
            }
        };
    }
    rig.events = r
        .events
        .iter()
        .map(|e| {
            if !e.float.is_finite() {
                return bad("event: non-finite float");
            }
            Ok(CompiledEventDef {
                name: e.name.clone(),
                int: e.int,
                float: e.float,
                string: e.string.clone(),
            })
        })
        .collect::<Result<Vec<_>, FormatError>>()?;
    Ok(rig)
}

pub fn clip_to_v2(c: &CompiledClip) -> Clip {
    let b = v1::clip_to_v1(c);
    Clip {
        name: b.name,
        duration: b.duration,
        looping: b.looping,
        bone_tracks: b.bone_tracks,
        attachment_tracks: b.attachment_tracks,
        color_tracks: b.color_tracks,
        cel_tracks: b.cel_tracks,
        deform_tracks: c
            .deform_tracks
            .iter()
            .map(|t| DeformTrack {
                slot: t.slot,
                attachment: t.attachment,
                keys: t
                    .keys
                    .iter()
                    .map(|k| key_to(k, |v| v.iter().copied().map(v2).collect()))
                    .collect(),
            })
            .collect(),
        ik_mix_tracks: b.ik_mix_tracks,
        ik_softness_tracks: b.ik_softness_tracks,
        ik_flags_tracks: b.ik_flags_tracks,
        draw_order: b.draw_order,
        events: b.events,
    }
}

/// Convert and validate a clip against its rig's counts and meshes.
pub fn clip_from_v2(c: &Clip, rig: &CompiledRig) -> Result<CompiledClip, FormatError> {
    let shell = v1::Clip {
        name: c.name.clone(),
        duration: c.duration,
        looping: c.looping,
        bone_tracks: c.bone_tracks.clone(),
        attachment_tracks: c.attachment_tracks.clone(),
        color_tracks: c.color_tracks.clone(),
        cel_tracks: c.cel_tracks.clone(),
        ik_mix_tracks: c.ik_mix_tracks.clone(),
        ik_softness_tracks: c.ik_softness_tracks.clone(),
        ik_flags_tracks: c.ik_flags_tracks.clone(),
        draw_order: c.draw_order.clone(),
        events: c.events.clone(),
    };
    let mut out = v1::clip_from_v1(&shell, rig)?;
    for t in &c.deform_tracks {
        if t.slot as usize >= rig.slots.len() {
            return bad("deform track: slot out of range");
        }
        let Some(CompiledAttachmentKind::Mesh(mesh)) =
            rig.attachments.get(t.attachment as usize).map(|a| &a.kind)
        else {
            return bad("deform track: attachment is not a mesh");
        };
        if rig.attachments[t.attachment as usize].slot != t.slot {
            return bad("deform track: attachment does not belong to the slot");
        }
        if t.keys.windows(2).any(|w| w[0].time >= w[1].time) {
            return bad("deform track: keys must be sorted by time with unique times");
        }
        for k in &t.keys {
            if k.value.len() != mesh.vertices.len() {
                return bad("deform track: a key does not hold one offset per vertex");
            }
            if !k.value.iter().all(finite2) {
                return bad("deform track: non-finite offset");
            }
        }
        out.deform_tracks.push(rt::DeformTrack {
            slot: t.slot,
            attachment: t.attachment,
            keys: t
                .keys
                .iter()
                .map(|k| key_from(k, |v| v.iter().map(|p| Vec2::from_array(*p)).collect()))
                .collect(),
        });
    }
    Ok(out)
}

// ------------------------------------------------------------ file level

/// Build a file from a compiled rig and clips. `bone_ids` is filled from the
/// rig's id table when present and `with_bone_ids` is set.
pub fn to_runtime_file(
    rig: &CompiledRig,
    clips: &[CompiledClip],
    atlas: Atlas,
    with_bone_ids: bool,
) -> RuntimeFile {
    RuntimeFile {
        format_version: (MAJOR, MINOR),
        rig: rig_to_v2(rig),
        clips: clips.iter().map(clip_to_v2).collect(),
        atlas,
        bone_ids: if with_bone_ids {
            rig.ids.as_ref().map(|ids| {
                ids.bones
                    .iter()
                    .map(|b| format!("{:016x}", b.0.get()))
                    .collect()
            })
        } else {
            None
        },
    }
}

/// Validate and convert a whole file. Rejects other major versions.
pub fn from_runtime_file(f: &RuntimeFile) -> Result<(CompiledRig, Vec<CompiledClip>), FormatError> {
    if f.format_version.0 != MAJOR {
        return Err(FormatError::UnsupportedMajor {
            found: f.format_version.0,
            supported: MAJOR,
        });
    }
    let rig = rig_from_v2(&f.rig)?;
    let clips = f
        .clips
        .iter()
        .map(|c| clip_from_v2(c, &rig))
        .collect::<Result<Vec<_>, _>>()?;
    let nr = f.atlas.regions.len();
    for a in &rig.attachments {
        let regions: Vec<u32> = match &a.kind {
            CompiledAttachmentKind::Sprite { region, .. } => vec![*region],
            CompiledAttachmentKind::Sequence { cels } => cels.iter().map(|c| c.region).collect(),
            CompiledAttachmentKind::Mesh(m) => vec![m.region],
            CompiledAttachmentKind::Hitbox { .. } => Vec::new(),
        };
        if regions.iter().any(|r| *r as usize >= nr) {
            return bad("attachment references a missing atlas region");
        }
    }
    if f.atlas
        .regions
        .iter()
        .any(|r| r.page as usize >= f.atlas.pages.len())
    {
        return bad("atlas region references a missing page");
    }
    if let Some(ids) = &f.bone_ids {
        if ids.len() != rig.bones.len() {
            return bad("bone_ids length does not match the bone count");
        }
    }
    Ok((rig, clips))
}

/// Parse JSON text. Checks the major version before interpreting the rest.
pub fn parse_json(text: &str) -> Result<RuntimeFile, FormatError> {
    #[derive(Deserialize)]
    struct Probe {
        format_version: (u16, u16),
    }
    let probe: Probe = serde_json::from_str(text).map_err(|e| FormatError::Json(e.to_string()))?;
    if probe.format_version.0 != MAJOR {
        return Err(FormatError::UnsupportedMajor {
            found: probe.format_version.0,
            supported: MAJOR,
        });
    }
    serde_json::from_str(text).map_err(|e| FormatError::Json(e.to_string()))
}

pub fn to_json(f: &RuntimeFile) -> String {
    serde_json::to_string_pretty(f).expect("runtime file serializes")
}

/// Parse and validate in one step.
pub fn load_json(text: &str) -> Result<(CompiledRig, Vec<CompiledClip>), FormatError> {
    from_runtime_file(&parse_json(text)?)
}
