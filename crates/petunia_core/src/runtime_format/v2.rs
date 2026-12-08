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
//! - Constraints gain `fabrik` (`chain` of bone indices root to tip, `target`, `iterations`,
//!   `tolerance`, `mix`, `stretch`) and `transform` (`bones`, `target`, `mix` and `offset` as six
//!   floats in the order rotate, x, y, scale x, scale y, shear y, and `local`).
//! - The rig gains `masks`: named bone masks as the sorted bone indices they cover, descendants
//!   already resolved. Runtimes select one per sample (`ClipSample::mask`).
//! - Clips gain `constraint_channel_tracks`: keyed `fabrik`/`transform` mix channels. (`mix` of a
//!   `fabrik` constraint may also appear in `ik_mix_tracks`, which is what the writer emits.)
//!
//! - (2.2) The rig gains `default_skin` (name, `"default"` when absent) and `skins`: every other
//!   skin as the attachments it replaces (`{attachment, transform, kind}`, `attachment` being an
//!   index into the rig's attachments, which are the default skin's payloads). A slot's
//!   attachment index means the same `(slot, placeholder)` pair in every skin; a placeholder only
//!   some skin has appears in `attachments` as an empty `sequence`.
//! - (2.2) The file gains `ids`, the hot-reload ID table: for bones, slots, attachments,
//!   constraints, skins, masks, events and clips, the stable 16-hex ID of each dense index.
//!   Every list is either absent/empty or exactly as long as the thing it names. A runtime that
//!   reloads a file maps an old index to the new one through the shared ID (see
//!   [`IdTable::remap`]). `bone_ids` is the old bone-only form and is still written next to it.
//!
//! All additions default to empty, so files from before them still load.
//!
//! Loaders reject unknown major versions. [`super::load_json`] reads both v1 and v2.

use glam::{Affine2, Vec2};
use serde::{Deserialize, Serialize};

use super::v1::{self, bad, key_from, key_to, xf_from, xf_to};
pub use super::v1::{
    Atlas, AtlasPage, AtlasRegion, AttachmentTrack, Blend, Bone, BoneTrack, CelTrack, ColorTrack,
    Event, FlagsTrack, FormatError, Inherit, Key, ScalarTrack, Xform,
};
use crate::clip::ConstraintChannel;
use crate::runtime as rt;
use crate::runtime::*;

pub const MAJOR: u16 = 2;
pub const MINOR: u16 = 2;

/// Most influences a vertex may carry in a file (the compile-time cap's upper bound).
const MAX_VERTEX_INFLUENCES: usize = rt::MAX_INFLUENCES as usize;

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct RuntimeFile {
    /// `(major, minor)`.
    pub format_version: (u16, u16),
    pub rig: Rig,
    pub clips: Vec<Clip>,
    pub atlas: Atlas,
    /// `BoneId` table (16-hex strings) for hot reload; index = bone index. Superseded by `ids`.
    #[serde(default)]
    pub bone_ids: Option<Vec<String>>,
    /// Hot-reload ID table (2.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ids: Option<IdTable>,
}

/// Stable IDs (16 lowercase hex digits, non-zero) of every dense index, for hot reload. A list
/// is empty when the writer did not provide it, otherwise as long as what it names.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct IdTable {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bones: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<String>,
    /// The attachment placeholder ID per attachment index (the slot is `attachments[i].slot`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constraints: Vec<String>,
    /// Skins other than the default, matching `rig.skins`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skins: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub masks: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clips: Vec<String>,
}

pub fn id_to_hex(id: u64) -> String {
    format!("{id:016x}")
}

/// Parse a 16-hex-digit non-zero ID.
pub fn id_from_hex(s: &str) -> Option<u64> {
    if s.len() != 16
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    u64::from_str_radix(s, 16).ok().filter(|v| *v != 0)
}

impl IdTable {
    /// For each index of `old`, the index of the entry with the same ID in `new` (`None` when
    /// the ID is gone or not valid). This is the remap a runtime applies to live state, for
    /// example `new_bone = IdTable::remap(&old.bones, &new.bones)[old_bone]`.
    pub fn remap(old: &[String], new: &[String]) -> Vec<Option<u16>> {
        let by_id: std::collections::BTreeMap<&str, u16> = new
            .iter()
            .enumerate()
            .take(u16::MAX as usize + 1)
            .map(|(i, id)| (id.as_str(), i as u16))
            .collect();
        old.iter()
            .map(|id| by_id.get(id.as_str()).copied())
            .collect()
    }

    /// Like [`IdTable::remap`] for attachments. An attachment placeholder ID is only unique
    /// within its slot, so entries are matched on the `(slot ID, attachment ID)` pair; the slot
    /// of each attachment index comes from the rig (`CompiledAttachment::slot`). An entry whose
    /// slot ID or attachment ID is missing from its table maps to `None`.
    pub fn remap_attachments(
        old: &IdTable,
        old_rig: &CompiledRig,
        new: &IdTable,
        new_rig: &CompiledRig,
    ) -> Vec<Option<u16>> {
        let pair = |t: &IdTable, rig: &CompiledRig, i: usize| -> Option<(String, String)> {
            let att = t.attachments.get(i)?;
            let slot = t.slots.get(rig.attachments.get(i)?.slot as usize)?;
            Some((slot.clone(), att.clone()))
        };
        let by_pair: std::collections::BTreeMap<(String, String), u16> =
            (0..new.attachments.len().min(u16::MAX as usize + 1))
                .filter_map(|i| Some((pair(new, new_rig, i)?, i as u16)))
                .collect();
        (0..old.attachments.len())
            .map(|i| pair(old, old_rig, i).and_then(|p| by_pair.get(&p).copied()))
            .collect()
    }

    fn check(&self, rig: &CompiledRig, clips: usize) -> Result<(), FormatError> {
        let lists: [(&str, &Vec<String>, usize); 8] = [
            ("bones", &self.bones, rig.bones.len()),
            ("slots", &self.slots, rig.slots.len()),
            ("attachments", &self.attachments, rig.attachments.len()),
            ("constraints", &self.constraints, rig.constraints.len()),
            ("skins", &self.skins, rig.skins.len()),
            ("masks", &self.masks, rig.masks.len()),
            ("events", &self.events, rig.events.len()),
            ("clips", &self.clips, clips),
        ];
        for (what, list, n) in lists {
            if list.is_empty() {
                continue;
            }
            if list.len() != n {
                return bad(format!("ids.{what} length does not match the {what} count"));
            }
            let mut seen = std::collections::BTreeSet::new();
            for (i, id) in list.iter().enumerate() {
                // An attachment ID is slot-local: the same placeholder may be used in two slots.
                let scope = if what == "attachments" {
                    rig.attachments.get(i).map_or(0, |a| a.slot as usize)
                } else {
                    0
                };
                match id_from_hex(id) {
                    Some(v) if seen.insert((scope, v)) => {}
                    Some(_) => return bad(format!("ids.{what} lists an ID twice")),
                    None => return bad(format!("ids.{what} has a malformed ID")),
                }
            }
        }
        Ok(())
    }
}

/// The ID table of a rig that has one (`compile_rig` output), plus the clips' IDs when given
/// (one per clip, or empty). `None` for rigs loaded from a file without IDs.
pub fn id_table(rig: &CompiledRig, clip_ids: &[u64]) -> Option<IdTable> {
    let ids = rig.ids.as_ref()?;
    let hex = |v: &[u64]| v.iter().map(|i| id_to_hex(*i)).collect::<Vec<_>>();
    Some(IdTable {
        bones: hex(&ids.bones.iter().map(|b| b.0.get()).collect::<Vec<_>>()),
        slots: hex(&ids.slots.iter().map(|b| b.0.get()).collect::<Vec<_>>()),
        attachments: hex(&ids
            .attachments
            .iter()
            .map(|(_, a)| a.0.get())
            .collect::<Vec<_>>()),
        constraints: hex(&ids
            .constraints
            .iter()
            .map(|b| b.0.get())
            .collect::<Vec<_>>()),
        skins: hex(&ids.skins.iter().map(|b| b.0.get()).collect::<Vec<_>>()),
        masks: hex(&ids.masks.iter().map(|b| b.0.get()).collect::<Vec<_>>()),
        events: hex(&ids.events.iter().map(|b| b.0.get()).collect::<Vec<_>>()),
        clips: hex(clip_ids),
    })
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub masks: Vec<MaskDef>,
    /// Name of the default skin; `"default"` when absent.
    #[serde(default = "default_skin_name", skip_serializing_if = "is_default_skin")]
    pub default_skin: String,
    /// Skins other than the default.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skins: Vec<SkinDef>,
}

fn default_skin_name() -> String {
    "default".into()
}
fn is_default_skin(s: &String) -> bool {
    s == "default"
}

/// A skin: the attachments it replaces.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct SkinDef {
    pub name: String,
    pub attachments: Vec<SkinAttachmentDef>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct SkinAttachmentDef {
    /// Index into the rig's attachments; the replacement belongs to the same slot.
    pub attachment: u16,
    pub transform: Xform,
    pub kind: AttachmentKind,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Constraint {
    TwoBoneIk {
        name: String,
        parent: u16,
        child: u16,
        target: u16,
        mix: f32,
        softness: f32,
        bend_positive: bool,
        compress: bool,
        stretch: bool,
    },
    Fabrik {
        name: String,
        /// Bone indices, root to tip; each the parent of the next.
        chain: Vec<u16>,
        target: u16,
        iterations: u32,
        tolerance: f32,
        mix: f32,
        #[serde(default)]
        stretch: bool,
    },
    Transform {
        name: String,
        bones: Vec<u16>,
        target: u16,
        /// Rotate, x, y, scale x, scale y, shear y.
        mix: [f32; 6],
        offset: [f32; 6],
        #[serde(default)]
        local: bool,
    },
}

/// A bone mask: the bones it covers, sorted and unique, descendants already included.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct MaskDef {
    pub name: String,
    pub bones: Vec<u16>,
}

/// A keyable constraint mix channel.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Mix,
    Rotate,
    X,
    Y,
    ScaleX,
    ScaleY,
    ShearY,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ChannelTrack {
    pub constraint: u16,
    pub channel: Channel,
    pub keys: Vec<Key<f32>>,
}

fn channel_to(c: ConstraintChannel) -> Channel {
    match c {
        ConstraintChannel::Mix => Channel::Mix,
        ConstraintChannel::Rotate => Channel::Rotate,
        ConstraintChannel::X => Channel::X,
        ConstraintChannel::Y => Channel::Y,
        ConstraintChannel::ScaleX => Channel::ScaleX,
        ConstraintChannel::ScaleY => Channel::ScaleY,
        ConstraintChannel::ShearY => Channel::ShearY,
    }
}

fn channel_from(c: Channel) -> ConstraintChannel {
    match c {
        Channel::Mix => ConstraintChannel::Mix,
        Channel::Rotate => ConstraintChannel::Rotate,
        Channel::X => ConstraintChannel::X,
        Channel::Y => ConstraintChannel::Y,
        Channel::ScaleX => ConstraintChannel::ScaleX,
        Channel::ScaleY => ConstraintChannel::ScaleY,
        Channel::ShearY => ConstraintChannel::ShearY,
    }
}

fn constraint_to(c: &CompiledConstraint) -> Constraint {
    match c {
        CompiledConstraint::TwoBoneIk {
            name,
            parent,
            child,
            target,
            mix,
            softness,
            flags,
        } => Constraint::TwoBoneIk {
            name: name.clone(),
            parent: *parent,
            child: *child,
            target: *target,
            mix: *mix,
            softness: *softness,
            bend_positive: flags.bend_positive,
            compress: flags.compress,
            stretch: flags.stretch,
        },
        CompiledConstraint::Fabrik {
            name,
            chain,
            target,
            iterations,
            tolerance,
            mix,
            stretch,
        } => Constraint::Fabrik {
            name: name.clone(),
            chain: chain.clone(),
            target: *target,
            iterations: *iterations,
            tolerance: *tolerance,
            mix: *mix,
            stretch: *stretch,
        },
        CompiledConstraint::Transform {
            name,
            bones,
            target,
            mix,
            offset,
            local,
        } => Constraint::Transform {
            name: name.clone(),
            bones: bones.clone(),
            target: *target,
            mix: *mix,
            offset: *offset,
            local: *local,
        },
    }
}

/// Validate a constraint against the (already validated) bones. A chain must be a parent chain,
/// and a target must not move with what the constraint drives.
fn constraint_from(
    c: &Constraint,
    bones: &[CompiledBone],
) -> Result<CompiledConstraint, FormatError> {
    let nb = bones.len();
    let inside = |target: u16, root: u16| {
        target >= root && (target as usize) < bones[root as usize].subtree_end as usize
    };
    match c {
        Constraint::TwoBoneIk {
            name,
            parent,
            child,
            target,
            mix,
            softness,
            bend_positive,
            compress,
            stretch,
        } => v1::constraint_from_v1(
            &v1::Constraint::TwoBoneIk {
                name: name.clone(),
                parent: *parent,
                child: *child,
                target: *target,
                mix: *mix,
                softness: *softness,
                bend_positive: *bend_positive,
                compress: *compress,
                stretch: *stretch,
            },
            bones,
        ),
        Constraint::Fabrik {
            name,
            chain,
            target,
            iterations,
            tolerance,
            mix,
            stretch,
        } => {
            if chain.is_empty() || chain.iter().chain([target]).any(|b| *b as usize >= nb) {
                return bad("fabrik: empty chain or a bone index out of range");
            }
            if chain
                .windows(2)
                .any(|w| bones[w[1] as usize].parent != Some(w[0]))
            {
                return bad("fabrik: chain is not a parent chain");
            }
            if inside(*target, chain[0]) {
                return bad("fabrik: target is part of the chain");
            }
            if *iterations == 0 || *iterations > MAX_FABRIK_ITERATIONS {
                return bad("fabrik: iterations out of range");
            }
            if !mix.is_finite() || !tolerance.is_finite() || *tolerance < 0.0 {
                return bad("fabrik: mix or tolerance is not a finite non-negative number");
            }
            Ok(CompiledConstraint::Fabrik {
                name: name.clone(),
                chain: chain.clone(),
                target: *target,
                iterations: *iterations,
                tolerance: *tolerance,
                mix: *mix,
                stretch: *stretch,
            })
        }
        Constraint::Transform {
            name,
            bones: driven,
            target,
            mix,
            offset,
            local,
        } => {
            if driven.is_empty() || driven.iter().chain([target]).any(|b| *b as usize >= nb) {
                return bad("transform constraint: no bones or a bone index out of range");
            }
            let mut seen = std::collections::BTreeSet::new();
            if !driven.iter().all(|b| seen.insert(*b)) {
                return bad("transform constraint: a bone is listed twice");
            }
            if driven.iter().any(|b| inside(*target, *b)) {
                return bad("transform constraint: target is a constrained bone or below one");
            }
            if !mix.iter().chain(offset).all(|v| v.is_finite()) {
                return bad("transform constraint: non-finite value");
            }
            Ok(CompiledConstraint::Transform {
                name: name.clone(),
                bones: driven.clone(),
                target: *target,
                mix: *mix,
                offset: *offset,
                local: *local,
            })
        }
    }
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constraint_channel_tracks: Vec<ChannelTrack>,
    /// Sparse `[slot, offset]` lists.
    pub draw_order: Vec<Key<Vec<[i32; 2]>>>,
    pub events: Vec<Event>,
}

// ------------------------------------------------------------ conversions

fn v2(v: Vec2) -> [f32; 2] {
    v.to_array()
}

fn kind_to_v2(kind: &CompiledAttachmentKind) -> AttachmentKind {
    match kind {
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
                    .map(|i| m.influences(i).iter().map(|w| (w.bind, w.weight)).collect())
                    .collect()
            } else {
                Vec::new()
            },
        },
        CompiledAttachmentKind::Hitbox { name, points } => AttachmentKind::Hitbox {
            name: name.clone(),
            points: points.iter().copied().map(v2).collect(),
        },
    }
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
                kind: kind_to_v2(&a.kind),
            })
            .collect(),
        draw_order: base.draw_order,
        constraints: rig.constraints.iter().map(constraint_to).collect(),
        masks: rig
            .masks
            .iter()
            .map(|m| MaskDef {
                name: m.name.clone(),
                bones: m
                    .bones
                    .iter()
                    .enumerate()
                    .filter(|(_, on)| **on)
                    .map(|(i, _)| i as u16)
                    .collect(),
            })
            .collect(),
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
        default_skin: rig.default_skin.clone(),
        skins: rig
            .skins
            .iter()
            .map(|sk| SkinDef {
                name: sk.name.clone(),
                attachments: sk
                    .attachments
                    .iter()
                    .map(|e| SkinAttachmentDef {
                        attachment: e.attachment,
                        transform: xf_to(&e.payload.local_transform),
                        kind: kind_to_v2(&e.payload.kind),
                    })
                    .collect(),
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
fn kind_from_v2(kind: &AttachmentKind, nb: usize) -> Result<CompiledAttachmentKind, FormatError> {
    Ok(match kind {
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
    })
}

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
        constraints: Vec::new(),
    };
    let mut rig = v1::rig_from_v1(&shell)?;
    let nb = rig.bones.len();
    let ns = rig.slots.len();
    rig.constraints = r
        .constraints
        .iter()
        .map(|c| constraint_from(c, &rig.bones))
        .collect::<Result<Vec<_>, _>>()?;
    if r.masks.len() > u16::MAX as usize {
        return bad("too many bone masks");
    }
    let mut masks = Vec::with_capacity(r.masks.len());
    for m in &r.masks {
        let mut flags = vec![false; nb];
        for b in &m.bones {
            match flags.get_mut(*b as usize) {
                Some(f) if !*f => *f = true,
                Some(_) => return bad("bone mask: a bone is listed twice"),
                None => return bad("bone mask: bone index out of range"),
            }
        }
        masks.push((m.name.clone(), flags));
    }
    rig.masks = masks
        .into_iter()
        .map(|(name, flags)| CompiledBoneMask::new(name, flags, &rig))
        .collect();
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
        c.kind = kind_from_v2(&a.kind, nb)?;
    }
    rig.default_skin = r.default_skin.clone();
    let mut skins = Vec::with_capacity(r.skins.len());
    for sk in &r.skins {
        let mut entries: Vec<SkinAttachment> = Vec::with_capacity(sk.attachments.len());
        for e in &sk.attachments {
            let Some(base) = rig.attachments.get(e.attachment as usize) else {
                return bad("skin: attachment index out of range");
            };
            if entries.last().is_some_and(|p| p.attachment >= e.attachment) {
                return bad("skin: attachments must be sorted by index with no repeats");
            }
            let t = xf_from(&e.transform);
            if !t.is_finite() {
                return bad("skin: non-finite attachment transform");
            }
            entries.push(SkinAttachment {
                attachment: e.attachment,
                payload: CompiledAttachment {
                    slot: base.slot,
                    local_transform: t,
                    kind: kind_from_v2(&e.kind, nb)?,
                },
            });
        }
        skins.push(CompiledSkin {
            name: sk.name.clone(),
            attachments: entries,
        });
    }
    rig.skins = skins;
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
        constraint_channel_tracks: c
            .constraint_channel_tracks
            .iter()
            .map(|t| ChannelTrack {
                constraint: t.constraint,
                channel: channel_to(t.channel),
                keys: t.keys.iter().map(|k| key_to(k, |v| *v)).collect(),
            })
            .collect(),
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
        let Some(base) = rig.attachments.get(t.attachment as usize) else {
            return bad("deform track: attachment is not a mesh");
        };
        if base.slot != t.slot {
            return bad("deform track: attachment does not belong to the slot");
        }
        // The mesh may be the default skin's or any other skin's; keys must fit one of them.
        let meshes: Vec<&CompiledMesh> = core::iter::once(base)
            .chain(
                rig.skins
                    .iter()
                    .flat_map(|s| &s.attachments)
                    .filter(|e| e.attachment == t.attachment)
                    .map(|e| &e.payload),
            )
            .filter_map(|a| match &a.kind {
                CompiledAttachmentKind::Mesh(m) => Some(&**m),
                _ => None,
            })
            .collect();
        if meshes.is_empty() {
            return bad("deform track: attachment is not a mesh");
        }
        if t.keys.windows(2).any(|w| w[0].time >= w[1].time) {
            return bad("deform track: keys must be sorted by time with unique times");
        }
        for k in &t.keys {
            if !meshes.iter().any(|m| k.value.len() == m.vertices.len()) {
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
    for t in &c.constraint_channel_tracks {
        let Some(con) = rig.constraints.get(t.constraint as usize) else {
            return bad("constraint channel track: constraint out of range");
        };
        let channel = channel_from(t.channel);
        let fits = match con {
            CompiledConstraint::TwoBoneIk { .. } => false,
            CompiledConstraint::Fabrik { .. } => channel == ConstraintChannel::Mix,
            CompiledConstraint::Transform { .. } => channel != ConstraintChannel::Mix,
        };
        if !fits {
            return bad("constraint channel track: channel does not exist on the constraint");
        }
        v1::check_sorted(&t.keys, "constraint channel track")?;
        if t.keys.iter().any(|k| !k.value.is_finite()) {
            return bad("constraint channel track: non-finite value");
        }
        out.constraint_channel_tracks.push(ConstraintChannelTrack {
            constraint: t.constraint,
            channel,
            keys: t.keys.iter().map(|k| key_from(k, |v| *v)).collect(),
        });
    }
    Ok(out)
}

// ------------------------------------------------------------ file level

/// Build a file from a compiled rig and clips. When `with_bone_ids` is set and the rig has an
/// id table, the file carries it (`ids`, without clip IDs, plus the old `bone_ids`). Use
/// [`to_runtime_file_with_clip_ids`] to include the clips' IDs too.
pub fn to_runtime_file(
    rig: &CompiledRig,
    clips: &[CompiledClip],
    atlas: Atlas,
    with_bone_ids: bool,
) -> RuntimeFile {
    to_runtime_file_with_clip_ids(rig, clips, &[], atlas, with_bone_ids)
}

/// Like [`to_runtime_file`], with one stable clip ID (the raw `u64`) per clip, or none.
pub fn to_runtime_file_with_clip_ids(
    rig: &CompiledRig,
    clips: &[CompiledClip],
    clip_ids: &[u64],
    atlas: Atlas,
    with_ids: bool,
) -> RuntimeFile {
    let ids = if with_ids {
        id_table(
            rig,
            if clip_ids.len() == clips.len() {
                clip_ids
            } else {
                &[]
            },
        )
    } else {
        None
    };
    RuntimeFile {
        format_version: (MAJOR, MINOR),
        rig: rig_to_v2(rig),
        clips: clips.iter().map(clip_to_v2).collect(),
        atlas,
        bone_ids: ids.as_ref().map(|t| t.bones.clone()),
        ids,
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
    let payloads = rig.attachments.iter().map(|a| &a.kind).chain(
        rig.skins
            .iter()
            .flat_map(|s| &s.attachments)
            .map(|e| &e.payload.kind),
    );
    for kind in payloads {
        let regions: Vec<u32> = match kind {
            CompiledAttachmentKind::Sprite { region, .. } => vec![*region],
            CompiledAttachmentKind::Sequence { cels } => cels
                .iter()
                .map(|c| c.region)
                .filter(|r| *r != CompiledCel::EMPTY_REGION)
                .collect(),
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
    if let Some(ids) = &f.ids {
        ids.check(&rig, clips.len())?;
    }
    Ok((rig, clips))
}

#[cfg(feature = "runtime-json")]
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

#[cfg(feature = "runtime-json")]
pub fn to_json(f: &RuntimeFile) -> String {
    serde_json::to_string_pretty(f).expect("runtime file serializes")
}

#[cfg(feature = "runtime-json")]
/// Parse and validate in one step.
pub fn load_json(text: &str) -> Result<(CompiledRig, Vec<CompiledClip>), FormatError> {
    from_runtime_file(&parse_json(text)?)
}
