//! Compiled runtime rig and clips: dense `u16` indices in depth-first
//! pre-order, no editor metadata. See design doc section 8.

use std::collections::BTreeMap;

use glam::{Affine3A, Vec2};
use serde::{Deserialize, Serialize};

use crate::clip::{AnimationClip, HandleKind, IkFlags, Keyframe, Track, TrackTarget};
use crate::id::*;
use crate::math::{InheritMode, Transform2D};
use crate::skeleton::BlendMode;
use crate::time::Ticks;

#[cfg(feature = "authoring")]
use crate::math::LocalTransform;
#[cfg(feature = "authoring")]
use crate::math::SkeletonKind;
#[cfg(feature = "authoring")]
use crate::skeleton::{Attachment, CelSource, Constraint, LayerNode, Skeleton};

#[derive(Clone, PartialEq, Debug)]
pub struct CompiledBone {
    pub name: String,
    /// Always less than this bone's own index.
    pub parent: Option<u16>,
    /// Exclusive end of this bone's subtree: `[index, subtree_end)` is contiguous.
    pub subtree_end: u16,
    pub rest: Transform2D,
    pub length: f32,
    pub inherit_mode: InheritMode,
}

#[derive(Clone, PartialEq, Debug)]
pub struct CompiledSlot {
    pub name: String,
    pub bone: u16,
    /// Index into [`CompiledRig::attachments`].
    pub default_attachment: Option<u16>,
    pub color: [f32; 4],
    pub blend_mode: BlendMode,
    /// Product of the opacities of the layer groups containing this slot.
    pub group_alpha: f32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct CompiledCel {
    /// Atlas region index. Linked cels share one region.
    pub region: u32,
    pub offset: Vec2,
}

#[derive(Clone, PartialEq, Debug)]
pub enum CompiledAttachmentKind {
    Sprite { region: u32, pivot: Vec2 },
    Sequence { cels: Vec<CompiledCel> },
}

#[derive(Clone, PartialEq, Debug)]
pub struct CompiledAttachment {
    pub slot: u16,
    pub local_transform: Transform2D,
    pub kind: CompiledAttachmentKind,
}

#[derive(Clone, PartialEq, Debug)]
pub enum CompiledConstraint {
    TwoBoneIk {
        name: String,
        parent: u16,
        child: u16,
        target: u16,
        mix: f32,
        softness: f32,
        flags: IkFlags,
    },
}

/// Stable-ID lookup tables used to compile clips. Present only on rigs built
/// by `compile_rig`; absent on rigs loaded from runtime files.
#[derive(Clone, PartialEq, Debug)]
pub struct RigIds {
    pub bones: Vec<BoneId>,
    pub slots: Vec<SlotId>,
    /// `(slot, attachment placeholder)` per compiled attachment.
    pub attachments: Vec<(SlotId, AttachmentId)>,
    /// Cel ids per compiled attachment (empty for sprites), in cel-index order.
    pub cels: Vec<Vec<CelId>>,
    /// In evaluation order.
    pub constraints: Vec<ConstraintId>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct CompiledRig {
    pub name: String,
    pub pixels_per_unit: f32,
    pub bones: Vec<CompiledBone>,
    pub slots: Vec<CompiledSlot>,
    pub attachments: Vec<CompiledAttachment>,
    /// Setup draw order, back to front, as slot indices.
    pub draw_order: Vec<u16>,
    /// In evaluation order.
    pub constraints: Vec<CompiledConstraint>,
    pub bone_lookup: BTreeMap<String, u16>,
    pub slot_lookup: BTreeMap<String, u16>,
    pub ids: Option<RigIds>,
}

impl CompiledRig {
    pub fn bone_index(&self, name: &str) -> Option<u16> {
        self.bone_lookup.get(name).copied()
    }
    pub fn slot_index(&self, name: &str) -> Option<u16> {
        self.slot_lookup.get(name).copied()
    }
    /// Rebuild the name lookup tables (first bone/slot with a name wins).
    pub fn rebuild_lookups(&mut self) {
        self.bone_lookup.clear();
        for (i, b) in self.bones.iter().enumerate() {
            self.bone_lookup.entry(b.name.clone()).or_insert(i as u16);
        }
        self.slot_lookup.clear();
        for (i, s) in self.slots.iter().enumerate() {
            self.slot_lookup.entry(s.name.clone()).or_insert(i as u16);
        }
    }
}

/// Why a rig or clip failed to compile.
#[derive(Clone, PartialEq, Debug)]
pub enum CompileError {
    MissingRoot(BoneId),
    RootHasParent(BoneId),
    MultipleRoots(BoneId),
    DanglingParent {
        bone: BoneId,
        parent: BoneId,
    },
    Cycle(BoneId),
    DanglingSlotBone {
        slot: SlotId,
        bone: BoneId,
    },
    LayerUnknownSlot(SlotId),
    LayerUnknownGroup(LayerGroupId),
    LayerSlotDuplicate(SlotId),
    LayerSlotMissing(SlotId),
    LayerGroupDuplicate(LayerGroupId),
    LayerGroupMissing(LayerGroupId),
    MissingDefaultSkin(SkinId),
    ConstraintDanglingBone {
        constraint: ConstraintId,
        bone: BoneId,
    },
    ConstraintOrder,
    IkChildNotChildOfParent(ConstraintId),
    IkTargetInsideChain(ConstraintId),
    KindMismatch(BoneId),
    ShearOutOfRange(BoneId),
    NonFinite(String),
    TooMany(&'static str),
    /// `compile_clip` on a rig that has no id tables.
    RigHasNoIds,
    UnknownTarget(String),
    TrackKindMismatch(String),
    /// A track's keys are not sorted by time with unique times.
    UnsortedKeys(String),
}

impl core::fmt::Display for CompileError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for CompileError {}

#[cfg(feature = "authoring")]
fn finite(ok: bool, what: impl FnOnce() -> String) -> Result<(), CompileError> {
    if ok {
        Ok(())
    } else {
        Err(CompileError::NonFinite(what()))
    }
}

/// Validate the structural invariants the compiler needs and lower a skeleton
/// to a [`CompiledRig`]. Attachment payloads come from the default skin.
#[cfg(feature = "authoring")]
pub fn compile_rig(sk: &Skeleton) -> Result<CompiledRig, CompileError> {
    use std::collections::{BTreeMap, BTreeSet};

    // --- kind, floats, shear ---
    finite(sk.pixels_per_unit.is_finite(), || "pixels_per_unit".into())?;
    for (id, b) in &sk.bones {
        if b.rest.kind() != sk.kind || sk.kind != SkeletonKind::D2 {
            return Err(CompileError::KindMismatch(*id));
        }
        let LocalTransform::D2(t) = &b.rest;
        finite(t.is_finite() && b.length.is_finite(), || {
            format!("bone {}", b.name)
        })?;
        if (t.shear_y - t.shear_x).abs() >= core::f32::consts::FRAC_PI_2 {
            return Err(CompileError::ShearOutOfRange(*id));
        }
    }
    // --- bone graph ---
    match sk.bones.get(&sk.root_bone) {
        None => return Err(CompileError::MissingRoot(sk.root_bone)),
        Some(b) if b.parent.is_some() => return Err(CompileError::RootHasParent(sk.root_bone)),
        _ => {}
    }
    let mut kids: BTreeMap<BoneId, Vec<(&str, BoneId)>> = BTreeMap::new();
    for (id, b) in &sk.bones {
        match b.parent {
            None if *id != sk.root_bone => return Err(CompileError::MultipleRoots(*id)),
            None => {}
            Some(p) => {
                if !sk.bones.contains_key(&p) {
                    return Err(CompileError::DanglingParent {
                        bone: *id,
                        parent: p,
                    });
                }
                kids.entry(p).or_default().push((b.name.as_str(), *id));
            }
        }
    }
    for v in kids.values_mut() {
        v.sort();
    }
    if sk.bones.len() > u16::MAX as usize {
        return Err(CompileError::TooMany("bones"));
    }
    // Iterative depth-first pre-order.
    let mut order: Vec<BoneId> = Vec::with_capacity(sk.bones.len());
    let mut stack: Vec<BoneId> = vec![sk.root_bone];
    while let Some(b) = stack.pop() {
        order.push(b);
        if let Some(k) = kids.get(&b) {
            for (_, c) in k.iter().rev() {
                stack.push(*c);
            }
        }
    }
    if order.len() != sk.bones.len() {
        let seen: BTreeSet<BoneId> = order.iter().copied().collect();
        let lost = sk
            .bones
            .keys()
            .find(|k| !seen.contains(k))
            .copied()
            .unwrap_or(sk.root_bone);
        return Err(CompileError::Cycle(lost));
    }
    let index: BTreeMap<BoneId, u16> = order
        .iter()
        .enumerate()
        .map(|(i, b)| (*b, i as u16))
        .collect();
    let mut bones: Vec<CompiledBone> = order
        .iter()
        .map(|id| {
            let b = &sk.bones[id];
            let LocalTransform::D2(rest) = b.rest;
            CompiledBone {
                name: b.name.clone(),
                parent: b.parent.map(|p| index[&p]),
                subtree_end: 0,
                rest,
                length: b.length,
                inherit_mode: b.inherit_mode,
            }
        })
        .collect();
    // subtree_end: scan backwards, each bone extends its parent's end.
    let n = bones.len();
    let mut ends: Vec<u16> = (1..=n as u32).map(|v| v as u16).collect();
    for i in (1..n).rev() {
        let p = bones[i].parent.expect("non-root has parent") as usize;
        debug_assert!(p < i);
        ends[p] = ends[p].max(ends[i]);
    }
    for (b, e) in bones.iter_mut().zip(ends) {
        b.subtree_end = e;
    }

    // --- slots and layer tree ---
    for (id, s) in &sk.slots {
        if !sk.bones.contains_key(&s.bone) {
            return Err(CompileError::DanglingSlotBone {
                slot: *id,
                bone: s.bone,
            });
        }
        finite(s.color.iter().all(|c| c.is_finite()), || {
            format!("slot {}", s.name)
        })?;
    }
    if sk.slots.len() > u16::MAX as usize {
        return Err(CompileError::TooMany("slots"));
    }
    let mut seen_slots: BTreeSet<SlotId> = BTreeSet::new();
    let mut seen_groups: BTreeSet<LayerGroupId> = BTreeSet::new();
    let mut flat: Vec<(SlotId, f32)> = Vec::new();
    // Iterative traversal keeping order: explicit stack of (nodes, cursor, alpha).
    let mut frames: Vec<(&[LayerNode], usize, f32)> = vec![(&sk.layers, 0, 1.0)];
    while let Some((nodes, cur, alpha)) = frames.pop() {
        if cur >= nodes.len() {
            continue;
        }
        frames.push((nodes, cur + 1, alpha));
        match nodes[cur] {
            LayerNode::Layer(s) => {
                if !sk.slots.contains_key(&s) {
                    return Err(CompileError::LayerUnknownSlot(s));
                }
                if !seen_slots.insert(s) {
                    return Err(CompileError::LayerSlotDuplicate(s));
                }
                flat.push((s, alpha));
            }
            LayerNode::Group(g) => {
                let Some(group) = sk.layer_groups.get(&g) else {
                    return Err(CompileError::LayerUnknownGroup(g));
                };
                finite(group.opacity.is_finite(), || {
                    format!("group {}", group.name)
                })?;
                if !seen_groups.insert(g) {
                    return Err(CompileError::LayerGroupDuplicate(g));
                }
                frames.push((&group.children, 0, alpha * group.opacity));
            }
        }
    }
    if let Some(s) = sk.slots.keys().find(|s| !seen_slots.contains(s)) {
        return Err(CompileError::LayerSlotMissing(*s));
    }
    if let Some(g) = sk.layer_groups.keys().find(|g| !seen_groups.contains(g)) {
        return Err(CompileError::LayerGroupMissing(*g));
    }
    // Dense slot index = setup draw order.
    let slot_index: BTreeMap<SlotId, u16> = flat
        .iter()
        .enumerate()
        .map(|(i, (s, _))| (*s, i as u16))
        .collect();

    // --- attachments (default skin) ---
    let Some(skin) = sk.skins.get(&sk.default_skin) else {
        return Err(CompileError::MissingDefaultSkin(sk.default_skin));
    };
    let mut regions: Vec<CelSource> = Vec::new();
    let mut region_for = |src: CelSource| -> u32 {
        if let Some(i) = regions.iter().position(|r| *r == src) {
            i as u32
        } else {
            regions.push(src);
            (regions.len() - 1) as u32
        }
    };
    let mut attachments: Vec<CompiledAttachment> = Vec::new();
    let mut att_ids: Vec<(SlotId, AttachmentId)> = Vec::new();
    let mut cel_ids: Vec<Vec<CelId>> = Vec::new();
    let mut att_index: BTreeMap<(SlotId, AttachmentId), u16> = BTreeMap::new();
    // Order by dense slot index then placeholder id, for stable output.
    let mut keyed: Vec<(&(SlotId, AttachmentId), &Attachment)> = skin
        .attachments
        .iter()
        .filter(|((s, _), _)| slot_index.contains_key(s))
        .collect();
    keyed.sort_by_key(|((s, a), _)| (slot_index[s], *a));
    if keyed.len() > u16::MAX as usize {
        return Err(CompileError::TooMany("attachments"));
    }
    for (key, att) in keyed {
        let (slot, aid) = *key;
        let (kind, tf, cels) = match att {
            Attachment::Sprite {
                asset,
                region,
                pivot,
                local_transform,
                ..
            } => (
                CompiledAttachmentKind::Sprite {
                    region: region_for(CelSource::Asset {
                        asset: *asset,
                        region: *region,
                        frame: None,
                    }),
                    pivot: *pivot,
                },
                *local_transform,
                Vec::new(),
            ),
            Attachment::Sequence {
                cels,
                local_transform,
                ..
            } => {
                let mut out = Vec::with_capacity(cels.len());
                let mut ids = Vec::with_capacity(cels.len());
                for (cid, cel) in cels {
                    // Linked cels (same source) share one region; the frame hint is not part of identity.
                    let src = match &cel.source {
                        CelSource::Asset { asset, region, .. } => CelSource::Asset {
                            asset: *asset,
                            region: *region,
                            frame: None,
                        },
                        other => other.clone(),
                    };
                    out.push(CompiledCel {
                        region: region_for(src),
                        offset: cel.offset,
                    });
                    ids.push(*cid);
                }
                (
                    CompiledAttachmentKind::Sequence { cels: out },
                    *local_transform,
                    ids,
                )
            }
        };
        finite(tf.is_finite(), || "attachment transform".into())?;
        att_index.insert((slot, aid), attachments.len() as u16);
        attachments.push(CompiledAttachment {
            slot: slot_index[&slot],
            local_transform: tf,
            kind,
        });
        att_ids.push((slot, aid));
        cel_ids.push(cels);
    }

    let slots: Vec<CompiledSlot> = flat
        .iter()
        .map(|(id, alpha)| {
            let s = &sk.slots[id];
            CompiledSlot {
                name: s.name.clone(),
                bone: index[&s.bone],
                default_attachment: s
                    .default_attachment
                    .and_then(|a| att_index.get(&(*id, a)).copied()),
                color: s.color,
                blend_mode: s.blend_mode,
                group_alpha: *alpha,
            }
        })
        .collect();

    // --- constraints ---
    if sk.constraint_order.len() != sk.constraints.len()
        || sk.constraint_order.iter().collect::<BTreeSet<_>>()
            != sk.constraints.keys().collect::<BTreeSet<_>>()
    {
        return Err(CompileError::ConstraintOrder);
    }
    let mut constraints = Vec::with_capacity(sk.constraint_order.len());
    for cid in &sk.constraint_order {
        let c = &sk.constraints[cid];
        for b in c.bones() {
            if !sk.bones.contains_key(&b) {
                return Err(CompileError::ConstraintDanglingBone {
                    constraint: *cid,
                    bone: b,
                });
            }
        }
        match c {
            Constraint::TwoBoneIk {
                name,
                parent_bone,
                child_bone,
                target_bone,
                mix,
                softness,
                bend_positive,
                compress,
                stretch,
            } => {
                finite(mix.is_finite() && softness.is_finite(), || {
                    format!("constraint {name}")
                })?;
                if sk.bones[child_bone].parent != Some(*parent_bone) {
                    return Err(CompileError::IkChildNotChildOfParent(*cid));
                }
                if sk.is_descendant_or_self(*target_bone, *parent_bone)
                    || sk.is_descendant_or_self(*target_bone, *child_bone)
                {
                    return Err(CompileError::IkTargetInsideChain(*cid));
                }
                constraints.push(CompiledConstraint::TwoBoneIk {
                    name: name.clone(),
                    parent: index[parent_bone],
                    child: index[child_bone],
                    target: index[target_bone],
                    mix: *mix,
                    softness: *softness,
                    flags: IkFlags {
                        bend_positive: *bend_positive,
                        compress: *compress,
                        stretch: *stretch,
                    },
                });
            }
        }
    }

    let draw_order: Vec<u16> = (0..slots.len() as u16).collect();
    let mut rig = CompiledRig {
        name: sk.name.clone(),
        pixels_per_unit: sk.pixels_per_unit,
        bones,
        slots,
        attachments,
        draw_order,
        constraints,
        bone_lookup: BTreeMap::new(),
        slot_lookup: BTreeMap::new(),
        ids: Some(RigIds {
            bones: order,
            slots: flat.iter().map(|(s, _)| *s).collect(),
            attachments: att_ids,
            cels: cel_ids,
            constraints: sk.constraint_order.clone(),
        }),
    };
    rig.rebuild_lookups();
    Ok(rig)
}

// ---------------------------------------------------------------- clips

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum BoneChannel {
    X,
    Y,
    Rotation,
    ScaleX,
    ScaleY,
    ShearX,
    ShearY,
}

#[derive(Clone, PartialEq, Debug)]
pub struct BoneTrack {
    pub bone: u16,
    pub channel: BoneChannel,
    /// Keys relative to the rest pose.
    pub keys: Vec<Keyframe<f32>>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct AttachmentTrack {
    pub slot: u16,
    pub keys: Vec<Keyframe<Option<u16>>>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ColorTrack {
    pub slot: u16,
    pub keys: Vec<Keyframe<[f32; 4]>>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct CelTrack {
    pub slot: u16,
    pub attachment: u16,
    /// Stepped cel index within the attachment; `-1` = empty.
    pub keys: Vec<Keyframe<i32>>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ConstraintScalarTrack {
    pub constraint: u16,
    pub keys: Vec<Keyframe<f32>>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ConstraintFlagsTrack {
    pub constraint: u16,
    pub keys: Vec<Keyframe<IkFlags>>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct CompiledEvent {
    pub time: Ticks,
    pub name: String,
    pub int: i32,
    pub float_bits: u32,
    pub string: String,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct CompiledClip {
    pub name: String,
    pub duration: Ticks,
    pub looping: bool,
    pub bone_tracks: Vec<BoneTrack>,
    pub attachment_tracks: Vec<AttachmentTrack>,
    pub color_tracks: Vec<ColorTrack>,
    pub cel_tracks: Vec<CelTrack>,
    pub ik_mix_tracks: Vec<ConstraintScalarTrack>,
    pub ik_softness_tracks: Vec<ConstraintScalarTrack>,
    pub ik_flags_tracks: Vec<ConstraintFlagsTrack>,
    /// Sparse `(slot, offset)` lists.
    pub draw_order: Vec<Keyframe<Vec<(u16, i32)>>>,
    /// Sorted by time.
    pub events: Vec<CompiledEvent>,
}

fn norm_keys<T: Clone>(keys: &[Keyframe<T>]) -> Vec<Keyframe<T>> {
    keys.iter()
        .map(|k| {
            let mut k = k.clone();
            // Handles are resolved by the editor; the kind is not a runtime concern.
            k.in_handle.kind = HandleKind::Free;
            k.out_handle.kind = HandleKind::Free;
            k
        })
        .collect()
}

fn map_keys<T, U>(keys: &[Keyframe<T>], f: impl Fn(&T) -> U) -> Vec<Keyframe<U>> {
    keys.iter()
        .map(|k| {
            let mut in_handle = k.in_handle;
            let mut out_handle = k.out_handle;
            in_handle.kind = HandleKind::Free;
            out_handle.kind = HandleKind::Free;
            Keyframe {
                time: k.time,
                value: f(&k.value),
                interp: k.interp,
                in_handle,
                out_handle,
            }
        })
        .collect()
}

/// Keys sorted by strictly increasing time (what the runtime loader requires).
fn keys_sorted<T>(keys: &[Keyframe<T>]) -> bool {
    keys.windows(2).all(|w| w[0].time < w[1].time)
}

fn keys_finite<T>(keys: &[Keyframe<T>], value: impl Fn(&T) -> bool) -> bool {
    keys.iter().all(|k| {
        value(&k.value)
            && k.in_handle.dt.is_finite()
            && k.in_handle.dv.is_finite()
            && k.out_handle.dt.is_finite()
            && k.out_handle.dv.is_finite()
    })
}

/// Lower an authoring clip onto a compiled rig. Keys stay relative to rest.
/// Tracks that name bones/slots/constraints the rig does not have are an error;
/// a cel key whose cel is missing from its layer compiles to `-1` (empty), and a cel
/// track whose attachment is not in the default skin is skipped. Keys must be sorted
/// by strictly increasing time and finite on every track kind, the same checks the
/// runtime loader applies, so the output always round-trips through the runtime file.
pub fn compile_clip(rig: &CompiledRig, clip: &AnimationClip) -> Result<CompiledClip, CompileError> {
    let ids = rig.ids.as_ref().ok_or(CompileError::RigHasNoIds)?;
    let bone = |id: &BoneId| {
        ids.bones
            .iter()
            .position(|b| b == id)
            .map(|i| i as u16)
            .ok_or_else(|| CompileError::UnknownTarget(format!("{id:?}")))
    };
    let slot = |id: &SlotId| {
        ids.slots
            .iter()
            .position(|b| b == id)
            .map(|i| i as u16)
            .ok_or_else(|| CompileError::UnknownTarget(format!("{id:?}")))
    };
    let cons = |id: &ConstraintId| {
        ids.constraints
            .iter()
            .position(|b| b == id)
            .map(|i| i as u16)
            .ok_or_else(|| CompileError::UnknownTarget(format!("{id:?}")))
    };
    let mut out = CompiledClip {
        name: clip.name.clone(),
        duration: clip.duration,
        looping: clip.looping,
        ..Default::default()
    };
    for (target, track) in &clip.tracks {
        let mismatch = || CompileError::TrackKindMismatch(format!("{target:?}"));
        if target.value_kind() != track.value_kind() {
            return Err(mismatch());
        }
        let ok = match track {
            Track::Scalar(k) => keys_sorted(k) && keys_finite(k, |v| v.is_finite()),
            Track::Color(k) => {
                keys_sorted(k) && keys_finite(k, |v| v.iter().all(|c| c.is_finite()))
            }
            Track::Attachment(k) => keys_sorted(k),
            Track::Cel(k) => keys_sorted(k),
            Track::Flags(k) => keys_sorted(k),
            Track::DrawOrder(k) => keys_sorted(k),
            // Events are sorted by time at compile; equal times are fine.
            Track::Events(_) => true,
        };
        if !ok {
            return Err(match track {
                Track::Scalar(k) if keys_sorted(k) => {
                    CompileError::NonFinite(format!("{target:?}"))
                }
                Track::Color(k) if keys_sorted(k) => CompileError::NonFinite(format!("{target:?}")),
                _ => CompileError::UnsortedKeys(format!("{target:?}")),
            });
        }
        match (target, track) {
            (_, Track::Scalar(keys)) if target.bone().is_some() => {
                let channel = match target {
                    TrackTarget::BoneX(_) => BoneChannel::X,
                    TrackTarget::BoneY(_) => BoneChannel::Y,
                    TrackTarget::BoneRotation(_) => BoneChannel::Rotation,
                    TrackTarget::BoneScaleX(_) => BoneChannel::ScaleX,
                    TrackTarget::BoneScaleY(_) => BoneChannel::ScaleY,
                    TrackTarget::BoneShearX(_) => BoneChannel::ShearX,
                    _ => BoneChannel::ShearY,
                };
                out.bone_tracks.push(BoneTrack {
                    bone: bone(&target.bone().expect("checked"))?,
                    channel,
                    keys: norm_keys(keys),
                });
            }
            (TrackTarget::IkMix(c), Track::Scalar(keys)) => {
                out.ik_mix_tracks.push(ConstraintScalarTrack {
                    constraint: cons(c)?,
                    keys: norm_keys(keys),
                })
            }
            (TrackTarget::IkSoftness(c), Track::Scalar(keys)) => {
                out.ik_softness_tracks.push(ConstraintScalarTrack {
                    constraint: cons(c)?,
                    keys: norm_keys(keys),
                })
            }
            (TrackTarget::IkFlags(c), Track::Flags(keys)) => {
                out.ik_flags_tracks.push(ConstraintFlagsTrack {
                    constraint: cons(c)?,
                    keys: norm_keys(keys),
                })
            }
            (TrackTarget::SlotColor(s), Track::Color(keys)) => out.color_tracks.push(ColorTrack {
                slot: slot(s)?,
                keys: norm_keys(keys),
            }),
            (TrackTarget::SlotAttachment(s), Track::Attachment(keys)) => {
                let si = slot(s)?;
                let keys = map_keys(keys, |v| {
                    v.and_then(|a| {
                        ids.attachments
                            .iter()
                            .position(|(sl, at)| sl == s && *at == a)
                            .map(|i| i as u16)
                    })
                });
                out.attachment_tracks
                    .push(AttachmentTrack { slot: si, keys });
            }
            (TrackTarget::Cel(s, a), Track::Cel(keys)) => {
                let si = slot(s)?;
                // The attachment may live only in a non-default skin, which the rig does
                // not carry: there is nothing to drive, so skip the track.
                let Some(ai) = ids
                    .attachments
                    .iter()
                    .position(|(sl, at)| sl == s && at == a)
                else {
                    continue;
                };
                let cels = &ids.cels[ai];
                let keys = map_keys(keys, |v| {
                    v.and_then(|c| cels.iter().position(|x| *x == c))
                        .map(|i| i as i32)
                        .unwrap_or(-1)
                });
                out.cel_tracks.push(CelTrack {
                    slot: si,
                    attachment: ai as u16,
                    keys,
                });
            }
            (TrackTarget::DrawOrder, Track::DrawOrder(keys)) => {
                out.draw_order = map_keys(keys, |v| {
                    v.iter()
                        .filter_map(|(s, off)| slot(s).ok().map(|i| (i, *off)))
                        .collect()
                });
            }
            (TrackTarget::Events, Track::Events(keys)) => {
                out.events = keys
                    .iter()
                    .map(|k| CompiledEvent {
                        time: k.time,
                        name: k.value.name.clone(),
                        int: k.value.int,
                        float_bits: k.value.float_bits,
                        string: k.value.string.clone(),
                    })
                    .collect();
                out.events.sort_by_key(|e| e.time);
            }
            _ => return Err(mismatch()),
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- snapshot

/// Serializable snapshot of an evaluated pose, for cross-runtime conformance.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct PoseSnapshot {
    pub world: Vec<Affine3A>,
    pub flipped: Vec<bool>,
    /// Active attachment index per slot.
    pub attachments: Vec<Option<u16>>,
    pub draw_order: Vec<u16>,
    /// Reserved for P2 meshes.
    #[serde(default)]
    pub deformed_vertices: Option<Vec<Vec<Vec2>>>,
}

impl PoseSnapshot {
    pub fn from_pose(pose: &crate::eval::PoseBuffer) -> Self {
        Self {
            world: pose.world.iter().map(|w| w.affine).collect(),
            flipped: pose.world.iter().map(|w| w.flipped).collect(),
            attachments: pose.attachments.clone(),
            draw_order: pose.draw_order.clone(),
            deformed_vertices: None,
        }
    }
}
