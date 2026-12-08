//! Compiled runtime rig and clips: dense `u16` indices in depth-first
//! pre-order, no editor metadata. See design doc section 8.

use std::collections::BTreeMap;

use glam::{Affine2, Affine3A, Vec2};
use serde::{Deserialize, Serialize};

use crate::clip::{
    AnimationClip, ConstraintChannel, HandleKind, IkFlags, Keyframe, Track, TrackTarget,
};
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
    /// Draw only where the base slot has alpha (see `Slot::clip_to_below`).
    pub clip_to_below: bool,
    /// Index of the base slot of a clip group (the nearest non-clipping slot below, in the same
    /// layer group). `Some` exactly when `clip_to_below` is set. Always less than this slot's
    /// index in the setup draw order, and the clip group is contiguous in it.
    pub clip_base: Option<u16>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct CompiledCel {
    /// Atlas region index. Linked cels share one region. [`CompiledCel::EMPTY_REGION`] marks a
    /// cel that shows nothing (a skin that lacks a cel its attachment's other skins have).
    pub region: u32,
    pub offset: Vec2,
}

impl CompiledCel {
    /// `region` of a cel that draws nothing.
    pub const EMPTY_REGION: u32 = u32::MAX;
    /// A cel that draws nothing.
    pub const EMPTY: CompiledCel = CompiledCel {
        region: Self::EMPTY_REGION,
        offset: Vec2::ZERO,
    };
}

/// One influence of a mesh vertex: an entry of the mesh's bind list and its weight.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct MeshWeight {
    /// Index into [`CompiledMesh::bind_bones`] / [`CompiledMesh::bind_mats`].
    pub bind: u16,
    pub weight: f32,
}

/// A compiled mesh. See [`crate::eval::skin_mesh`] for the skinning formula.
#[derive(Clone, PartialEq, Debug)]
pub struct CompiledMesh {
    /// Atlas region index of the texture the `uvs` are normalized to.
    pub region: u32,
    /// Setup vertices, attachment-local art pixels, Y up.
    pub vertices: Vec<Vec2>,
    /// Normalized to the region, origin top-left, `v` down.
    pub uvs: Vec<Vec2>,
    pub indices: Vec<u32>,
    /// The first `hull` vertices form the outline.
    pub hull: u32,
    /// Rig bone index of each bind entry. Empty for an unweighted mesh.
    pub bind_bones: Vec<u16>,
    /// `InverseBind_i * slot_bone_world_at_bind` per bind entry: setup-attachment-space to
    /// bone-local space at bind time.
    pub bind_mats: Vec<Affine2>,
    /// `vertices.len() + 1` offsets into `weights` (CSR), or empty for an unweighted mesh.
    pub weight_start: Vec<u32>,
    /// Influences, at most the compile-time cap per vertex, summing to 1 per vertex.
    pub weights: Vec<MeshWeight>,
}

impl CompiledMesh {
    pub fn is_weighted(&self) -> bool {
        !self.weight_start.is_empty()
    }
    /// Influences of vertex `v` (empty slice for an unweighted mesh).
    pub fn influences(&self, v: usize) -> &[MeshWeight] {
        match (self.weight_start.get(v), self.weight_start.get(v + 1)) {
            (Some(a), Some(b)) => &self.weights[*a as usize..*b as usize],
            _ => &[],
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum CompiledAttachmentKind {
    Sprite {
        region: u32,
        pivot: Vec2,
    },
    Sequence {
        cels: Vec<CompiledCel>,
    },
    Mesh(Box<CompiledMesh>),
    /// Gameplay collision polygon in slot-bone space. Never drawn.
    Hitbox {
        name: String,
        points: Vec<Vec2>,
    },
}

/// A named event definition with its default payload.
#[derive(Clone, PartialEq, Debug)]
pub struct CompiledEventDef {
    pub name: String,
    pub int: i32,
    pub float: f32,
    pub string: String,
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
    /// FABRIK chain. `chain` holds rig bone indices, root to tip, each the parent of the next.
    Fabrik {
        name: String,
        chain: Vec<u16>,
        target: u16,
        iterations: u32,
        tolerance: f32,
        mix: f32,
        stretch: bool,
    },
    /// Transform constraint. `mix` and `offset` are in `TransformChannels` order
    /// (rotation, x, y, scale x, scale y, shear y).
    Transform {
        name: String,
        bones: Vec<u16>,
        target: u16,
        mix: [f32; 6],
        offset: [f32; 6],
        local: bool,
    },
}

/// Largest FABRIK pass count a runtime accepts (same as `skeleton::MAX_FABRIK_ITERATIONS`).
pub const MAX_FABRIK_ITERATIONS: u32 = 256;

impl CompiledConstraint {
    pub fn name(&self) -> &str {
        match self {
            CompiledConstraint::TwoBoneIk { name, .. }
            | CompiledConstraint::Fabrik { name, .. }
            | CompiledConstraint::Transform { name, .. } => name,
        }
    }

    /// Rig bone indices this constraint writes to.
    pub fn driven_bones(&self) -> Vec<u16> {
        match self {
            CompiledConstraint::TwoBoneIk { parent, child, .. } => vec![*parent, *child],
            CompiledConstraint::Fabrik { chain, .. } => chain.clone(),
            CompiledConstraint::Transform { bones, .. } => bones.clone(),
        }
    }

    pub fn target(&self) -> u16 {
        match self {
            CompiledConstraint::TwoBoneIk { target, .. }
            | CompiledConstraint::Fabrik { target, .. }
            | CompiledConstraint::Transform { target, .. } => *target,
        }
    }
}

/// A resolved bone mask: which bones a masked [`crate::eval::ClipSample`] may affect. Built by
/// [`CompiledBoneMask::new`], which also derives the slots and constraints it covers.
#[derive(Clone, PartialEq, Debug)]
pub struct CompiledBoneMask {
    pub name: String,
    /// One flag per rig bone (descendants already included).
    pub bones: Vec<bool>,
    /// A slot is covered when its bone is.
    pub slots: Vec<bool>,
    /// A constraint is covered when every bone it drives is.
    pub constraints: Vec<bool>,
}

impl CompiledBoneMask {
    /// `bones` is one flag per rig bone; slots and constraints are derived from `rig`.
    pub fn new(name: String, bones: Vec<bool>, rig: &CompiledRig) -> Self {
        let covered = |b: u16| bones.get(b as usize).copied().unwrap_or(false);
        let slots = rig.slots.iter().map(|s| covered(s.bone)).collect();
        let constraints = rig
            .constraints
            .iter()
            .map(|c| c.driven_bones().into_iter().all(covered))
            .collect();
        Self {
            name,
            bones,
            slots,
            constraints,
        }
    }
}

/// A non-default skin: the attachments it replaces. Anything it does not list shows the default
/// skin's attachment, like `Skeleton::attachment`. Entries are sorted by `attachment` and unique.
///
/// Attachment indices are the same in every skin (they identify a `(slot, placeholder)` pair), so
/// clips, pose buffers and instance state stay valid when the skin changes. Only the payload
/// behind an index changes: see [`CompiledRig::with_skins`].
#[derive(Clone, PartialEq, Debug)]
pub struct CompiledSkin {
    pub name: String,
    pub attachments: Vec<SkinAttachment>,
}

/// One replaced attachment of a [`CompiledSkin`]. `attachment` indexes [`CompiledRig::attachments`];
/// `payload.slot` must equal that attachment's slot.
#[derive(Clone, PartialEq, Debug)]
pub struct SkinAttachment {
    pub attachment: u16,
    pub payload: CompiledAttachment,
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
    /// In `BoneMaskId` order, matching `CompiledRig::masks`.
    pub masks: Vec<BoneMaskId>,
    /// In `EventId` order, matching `CompiledRig::events`.
    pub events: Vec<EventId>,
    /// Matching `CompiledRig::skins` (the default skin is not listed there).
    pub skins: Vec<SkinId>,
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
    /// Event definitions, in `EventId` order.
    pub events: Vec<CompiledEventDef>,
    /// Bone masks, in `BoneMaskId` order. `ClipSample::mask` indexes this list.
    pub masks: Vec<CompiledBoneMask>,
    /// Skins other than the default one, in `SkinId` order. `attachments` holds the default
    /// skin's payloads (an empty `Sequence` where only another skin has an attachment).
    pub skins: Vec<CompiledSkin>,
    /// Name of the default skin.
    pub default_skin: String,
    pub ids: Option<RigIds>,
}

impl CompiledRig {
    pub fn bone_index(&self, name: &str) -> Option<u16> {
        self.bone_lookup.get(name).copied()
    }
    pub fn slot_index(&self, name: &str) -> Option<u16> {
        self.slot_lookup.get(name).copied()
    }
    /// Index of the first bone mask with this name, for `ClipSample::with_mask`.
    pub fn mask_index(&self, name: &str) -> Option<u16> {
        self.masks
            .iter()
            .position(|m| m.name == name)
            .map(|i| i as u16)
    }
    /// Index into [`CompiledRig::skins`] of the skin called `name`.
    pub fn skin_index(&self, name: &str) -> Option<u16> {
        self.skins
            .iter()
            .position(|s| s.name == name)
            .map(|i| i as u16)
    }

    /// A copy of this rig showing the given skins layered over the default one, later skins
    /// winning (`&[]` = the default skin). Indices outside `skins` are ignored. Everything but
    /// the attachment payloads (and the skin list, which is kept) is unchanged, so a pose or
    /// clip made for this rig stays valid; rebuild the `PoseBuffer` (deform capacity follows the
    /// meshes).
    pub fn with_skins(&self, layers: &[u16]) -> CompiledRig {
        let mut out = self.clone();
        for &l in layers {
            let Some(skin) = self.skins.get(l as usize) else {
                continue;
            };
            for e in &skin.attachments {
                if let Some(a) = out.attachments.get_mut(e.attachment as usize) {
                    *a = e.payload.clone();
                }
            }
        }
        out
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
    /// A mesh attachment is malformed (index out of range, uv count, ...).
    InvalidMesh {
        slot: SlotId,
        attachment: AttachmentId,
        reason: String,
    },
    /// A mesh weight references a bone the skeleton does not have.
    MeshDanglingBone {
        slot: SlotId,
        attachment: AttachmentId,
        bone: BoneId,
    },
    /// A weighted bone has no inverse bind matrix.
    MeshMissingBind {
        slot: SlotId,
        attachment: AttachmentId,
        bone: BoneId,
    },
    /// A slot clips to the layer below but has no non-clipping layer below it in its group.
    ClipWithoutBase(SlotId),
    /// A deform key does not hold one offset per vertex of its mesh.
    DeformLength(String),
    /// A constraint breaks an invariant (chain not a parent chain, target inside the chain,
    /// bad iteration count, ...).
    ConstraintInvalid {
        constraint: ConstraintId,
        reason: String,
    },
    /// A bone mask lists a bone the skeleton does not have.
    MaskDanglingBone {
        mask: BoneMaskId,
        bone: BoneId,
    },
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

/// Default cap on bone influences per mesh vertex.
pub const DEFAULT_MAX_INFLUENCES: u8 = 4;
/// Largest supported cap on bone influences per mesh vertex.
pub const MAX_INFLUENCES: u8 = 8;
/// A vertex that loses more than this fraction of its weight to the influence cap is reported.
pub const INFLUENCE_LOSS_WARN: f32 = 0.01;

/// Options for [`compile_rig_with`].
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CompileOptions {
    /// Bone influences kept per mesh vertex (the largest weights), `1..=8`; default 4.
    pub max_influences: u8,
}

impl Default for CompileOptions {
    fn default() -> Self {
        Self {
            max_influences: DEFAULT_MAX_INFLUENCES,
        }
    }
}

/// Something worth telling the user about a successful compile.
#[derive(Clone, PartialEq, Debug)]
pub enum CompileWarning {
    /// A vertex lost more than [`INFLUENCE_LOSS_WARN`] of its weight to the influence cap.
    InfluencesTruncated {
        slot: SlotId,
        attachment: AttachmentId,
        vertex: u32,
        /// Fraction of the (normalized) weight that was dropped before renormalizing.
        lost: f32,
    },
}

/// Validate the structural invariants the compiler needs and lower a skeleton
/// to a [`CompiledRig`]. Attachment payloads come from the default skin.
/// Mesh influences are capped at [`DEFAULT_MAX_INFLUENCES`]; see [`compile_rig_with`].
#[cfg(feature = "authoring")]
pub fn compile_rig(sk: &Skeleton) -> Result<CompiledRig, CompileError> {
    compile_rig_with(sk, &CompileOptions::default()).map(|(rig, _)| rig)
}

/// Like [`compile_rig`], with options, also returning the compile warnings.
///
/// Meshes: weights are canonicalized and capped at `opts.max_influences` per vertex (the largest
/// kept, ties broken by bone order, then renormalized); every vertex that lost more than 1% is
/// reported. A weighted vertex with no influence follows the slot bone.
#[cfg(feature = "authoring")]
pub fn compile_rig_with(
    sk: &Skeleton,
    opts: &CompileOptions,
) -> Result<(CompiledRig, Vec<CompileWarning>), CompileError> {
    use std::collections::{BTreeMap, BTreeSet};
    let mut warnings: Vec<CompileWarning> = Vec::new();
    let max_inf = opts.max_influences.clamp(1, MAX_INFLUENCES) as usize;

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

    let clip_bases = sk.clip_bases();
    if let Some(s) = sk.invalid_clip_slots().first() {
        return Err(CompileError::ClipWithoutBase(*s));
    }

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
    // Lower one attachment payload. Regions are numbered in first-use order across calls.
    let mut lower = |slot: SlotId,
                     aid: AttachmentId,
                     att: &Attachment|
     -> Result<(CompiledAttachment, Vec<CelId>), CompileError> {
        let slot_bone_dense = index[&sk.slots[&slot].bone];
        let lowered = match att {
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
            Attachment::Mesh {
                asset,
                region,
                vertices,
                uvs,
                indices,
                hull,
                weights,
                bind,
                local_transform,
                ..
            } => {
                if let Some(reason) = crate::doc::validate::attachment_problem(att) {
                    return Err(CompileError::InvalidMesh {
                        slot,
                        attachment: aid,
                        reason,
                    });
                }
                let mut mesh = CompiledMesh {
                    region: region_for(CelSource::Asset {
                        asset: *asset,
                        region: *region,
                        frame: None,
                    }),
                    vertices: vertices.clone(),
                    uvs: uvs.clone(),
                    indices: indices.clone(),
                    hull: *hull,
                    bind_bones: Vec::new(),
                    bind_mats: Vec::new(),
                    weight_start: Vec::new(),
                    weights: Vec::new(),
                };
                if !weights.is_empty() {
                    // Bind entries are added on first use, in vertex order.
                    // Keyed by (dense bone, rigid): the rigid identity entry of the slot bone (for
                    // vertices without influences) is distinct from a real bind entry of that
                    // same bone, whose matrix is `inverse_bind * slot_bone_world`.
                    let mut bind_slot: BTreeMap<(u16, bool), u16> = BTreeMap::new();
                    mesh.weight_start.push(0);
                    for (vi, w) in weights.iter().enumerate() {
                        let mut kept: Vec<(BoneId, f32)> = w.normalized().0;
                        for (b, _) in &kept {
                            if !sk.bones.contains_key(b) {
                                return Err(CompileError::MeshDanglingBone {
                                    slot,
                                    attachment: aid,
                                    bone: *b,
                                });
                            }
                        }
                        if kept.len() > max_inf {
                            // Largest first; ties by bone id (kept is sorted by id, sort is stable).
                            kept.sort_by(|a, b| b.1.total_cmp(&a.1));
                            let dropped: f32 = kept[max_inf..].iter().map(|(_, w)| *w).sum();
                            kept.truncate(max_inf);
                            if dropped > INFLUENCE_LOSS_WARN {
                                warnings.push(CompileWarning::InfluencesTruncated {
                                    slot,
                                    attachment: aid,
                                    vertex: vi as u32,
                                    lost: dropped,
                                });
                            }
                            let sum: f32 = kept.iter().map(|(_, w)| *w).sum();
                            for e in &mut kept {
                                e.1 /= sum;
                            }
                            kept.sort_by_key(|(b, _)| *b);
                        }
                        if kept.is_empty() {
                            // Unbound vertex: follows the slot bone with an identity bind.
                            let e =
                                *bind_slot.entry((slot_bone_dense, true)).or_insert_with(|| {
                                    mesh.bind_bones.push(slot_bone_dense);
                                    mesh.bind_mats.push(Affine2::IDENTITY);
                                    (mesh.bind_bones.len() - 1) as u16
                                });
                            mesh.weights.push(MeshWeight {
                                bind: e,
                                weight: 1.0,
                            });
                        }
                        for (b, wt) in kept {
                            let Some(inv) = bind
                                .as_ref()
                                .and_then(|bd| bd.inverse_binds.get(&b).map(|m| (bd, m)))
                            else {
                                return Err(CompileError::MeshMissingBind {
                                    slot,
                                    attachment: aid,
                                    bone: b,
                                });
                            };
                            let dense = index[&b];
                            let e = *bind_slot.entry((dense, false)).or_insert_with(|| {
                                mesh.bind_bones.push(dense);
                                mesh.bind_mats.push(*inv.1 * inv.0.slot_bone_world);
                                (mesh.bind_bones.len() - 1) as u16
                            });
                            mesh.weights.push(MeshWeight {
                                bind: e,
                                weight: wt,
                            });
                        }
                        mesh.weight_start.push(mesh.weights.len() as u32);
                    }
                }
                (
                    CompiledAttachmentKind::Mesh(Box::new(mesh)),
                    *local_transform,
                    Vec::new(),
                )
            }
            Attachment::Hitbox { name, points, .. } => {
                if let Some(reason) = crate::doc::validate::attachment_problem(att) {
                    return Err(CompileError::InvalidMesh {
                        slot,
                        attachment: aid,
                        reason,
                    });
                }
                (
                    CompiledAttachmentKind::Hitbox {
                        name: name.clone(),
                        points: points.clone(),
                    },
                    Transform2D::IDENTITY,
                    Vec::new(),
                )
            }
        };
        let (kind, tf, cels) = lowered;
        finite(tf.is_finite(), || "attachment transform".into())?;
        Ok((
            CompiledAttachment {
                slot: slot_index[&slot],
                local_transform: tf,
                kind,
            },
            cels,
        ))
    };
    for (key, att) in keyed {
        let (slot, aid) = *key;
        let (compiled, cels) = lower(slot, aid, att)?;
        att_index.insert((slot, aid), attachments.len() as u16);
        attachments.push(compiled);
        att_ids.push((slot, aid));
        cel_ids.push(cels);
    }
    // Other skins: placeholders only they have get an empty base attachment (the default skin
    // shows nothing there) after the default skin's, then each skin's entries become overrides.
    let mut skin_ids: Vec<SkinId> = Vec::new();
    let mut skins: Vec<CompiledSkin> = Vec::new();
    /// A skin's replaced attachments before their cels are put in canonical order.
    type LoweredSkin = (String, Vec<(u16, CompiledAttachment, Vec<CelId>)>);
    let mut lowered_skins: Vec<LoweredSkin> = Vec::new();
    let cel_ids_default = cel_ids.clone();
    let mut extra: Vec<(&(SlotId, AttachmentId), &Attachment)> = sk
        .skins
        .iter()
        .filter(|(id, _)| **id != sk.default_skin)
        .flat_map(|(_, s)| s.attachments.iter())
        .filter(|((s, a), _)| slot_index.contains_key(s) && !att_index.contains_key(&(*s, *a)))
        .collect();
    extra.sort_by_key(|((s, a), _)| (slot_index[s], *a));
    extra.dedup_by_key(|((s, a), _)| (*s, *a));
    for ((slot, aid), _) in extra {
        if attachments.len() >= u16::MAX as usize {
            return Err(CompileError::TooMany("attachments"));
        }
        att_index.insert((*slot, *aid), attachments.len() as u16);
        attachments.push(CompiledAttachment {
            slot: slot_index[slot],
            local_transform: Transform2D::IDENTITY,
            kind: CompiledAttachmentKind::Sequence { cels: Vec::new() },
        });
        att_ids.push((*slot, *aid));
        cel_ids.push(Vec::new());
    }
    for (sid, other) in sk.skins.iter().filter(|(id, _)| **id != sk.default_skin) {
        if skins.len() >= u16::MAX as usize {
            return Err(CompileError::TooMany("skins"));
        }
        let mut entries: Vec<(u16, CompiledAttachment, Vec<CelId>)> = Vec::new();
        for ((slot, aid), att) in &other.attachments {
            let Some(&ai) = att_index.get(&(*slot, *aid)) else {
                continue; // a slot that no longer exists
            };
            let (payload, ids) = lower(*slot, *aid, att)?;
            // Canonical cel order of this attachment index: the default skin's cels first,
            // then the cels only other skins have.
            if matches!(payload.kind, CompiledAttachmentKind::Sequence { .. }) {
                for c in &ids {
                    if !cel_ids[ai as usize].contains(c) {
                        cel_ids[ai as usize].push(*c);
                    }
                }
            }
            entries.push((ai, payload, ids));
        }
        skin_ids.push(*sid);
        lowered_skins.push((other.name.clone(), entries));
    }
    // Every skin's sequence is laid out in the canonical order, so a cel key means the same cel
    // whichever skin is active. A cel a skin lacks falls back to the default skin's cel with
    // that ID, or to an empty cel.
    for (name, entries) in lowered_skins {
        let mut out: Vec<SkinAttachment> = Vec::new();
        for (ai, mut payload, ids) in entries {
            if let CompiledAttachmentKind::Sequence { cels } = &mut payload.kind {
                let canon = &cel_ids[ai as usize];
                let default_cels = match &attachments[ai as usize].kind {
                    CompiledAttachmentKind::Sequence { cels } => cels.as_slice(),
                    _ => &[],
                };
                let own = core::mem::take(cels);
                *cels = canon
                    .iter()
                    .map(|c| {
                        if let Some(i) = ids.iter().position(|x| x == c) {
                            own[i].clone()
                        } else if let Some(dc) = cel_ids_default
                            .get(ai as usize)
                            .and_then(|d| d.iter().position(|x| x == c))
                            .and_then(|i| default_cels.get(i))
                        {
                            dc.clone()
                        } else {
                            CompiledCel::EMPTY
                        }
                    })
                    .collect();
            }
            out.push(SkinAttachment {
                attachment: ai,
                payload,
            });
        }
        out.sort_by_key(|e| e.attachment);
        skins.push(CompiledSkin {
            name,
            attachments: out,
        });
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
                clip_to_below: s.clip_to_below,
                clip_base: clip_bases.get(id).map(|b| slot_index[b]),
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
        // The IK arm reports its own, more specific errors.
        if !matches!(c, Constraint::TwoBoneIk { .. }) {
            if let Some(reason) = crate::doc::validate::constraint_problem(sk, c) {
                return Err(CompileError::ConstraintInvalid {
                    constraint: *cid,
                    reason,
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
            Constraint::Fabrik {
                name,
                chain,
                target_bone,
                iterations,
                tolerance,
                mix,
                stretch,
            } => constraints.push(CompiledConstraint::Fabrik {
                name: name.clone(),
                chain: chain.iter().map(|b| index[b]).collect(),
                target: index[target_bone],
                iterations: *iterations,
                tolerance: *tolerance,
                mix: *mix,
                stretch: *stretch,
            }),
            Constraint::Transform {
                name,
                bones: driven,
                target_bone,
                mix,
                offset,
                local,
            } => constraints.push(CompiledConstraint::Transform {
                name: name.clone(),
                bones: driven.iter().map(|b| index[b]).collect(),
                target: index[target_bone],
                mix: mix.to_array(),
                offset: offset.to_array(),
                local: *local,
            }),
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
        masks: Vec::new(),
        skins,
        default_skin: skin.name.clone(),
        events: sk
            .events
            .values()
            .map(|e| CompiledEventDef {
                name: e.name.clone(),
                int: e.int,
                float: e.float,
                string: e.string.clone(),
            })
            .collect(),
        ids: Some(RigIds {
            bones: order,
            slots: flat.iter().map(|(s, _)| *s).collect(),
            attachments: att_ids,
            cels: cel_ids,
            constraints: sk.constraint_order.clone(),
            masks: sk.masks.keys().copied().collect(),
            events: sk.events.keys().copied().collect(),
            skins: skin_ids,
        }),
    };
    // Masks need the finished slots and constraints to derive what they cover.
    let masks = sk
        .masks
        .iter()
        .map(|(mid, m)| {
            if let Some(b) = m.bones.iter().find(|b| !sk.bones.contains_key(b)) {
                return Err(CompileError::MaskDanglingBone {
                    mask: *mid,
                    bone: *b,
                });
            }
            let covered = m.resolve(sk);
            let flags = rig_bone_order(&rig)
                .iter()
                .map(|b| covered.contains(b))
                .collect();
            Ok(CompiledBoneMask::new(m.name.clone(), flags, &rig))
        })
        .collect::<Result<Vec<_>, CompileError>>()?;
    rig.masks = masks;
    rig.rebuild_lookups();
    Ok((rig, warnings))
}

#[cfg(feature = "authoring")]
fn rig_bone_order(rig: &CompiledRig) -> &[BoneId] {
    rig.ids.as_ref().map(|i| i.bones.as_slice()).unwrap_or(&[])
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

/// Per-vertex offsets of the mesh attachment `attachment` (an index into `CompiledRig::attachments`).
#[derive(Clone, PartialEq, Debug)]
pub struct DeformTrack {
    pub slot: u16,
    pub attachment: u16,
    /// One offset per mesh vertex in every key.
    pub keys: Vec<Keyframe<Vec<Vec2>>>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ConstraintScalarTrack {
    pub constraint: u16,
    pub keys: Vec<Keyframe<f32>>,
}

/// A keyed mix channel of a constraint (see `TrackTarget::ConstraintMix`).
#[derive(Clone, PartialEq, Debug)]
pub struct ConstraintChannelTrack {
    pub constraint: u16,
    pub channel: ConstraintChannel,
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
    pub deform_tracks: Vec<DeformTrack>,
    pub ik_mix_tracks: Vec<ConstraintScalarTrack>,
    pub ik_softness_tracks: Vec<ConstraintScalarTrack>,
    pub ik_flags_tracks: Vec<ConstraintFlagsTrack>,
    /// Keyed `Fabrik`/`Transform` mix channels. The compiler routes `ConstraintChannel::Mix` to
    /// `ik_mix_tracks`, but the evaluator accepts it here too.
    pub constraint_channel_tracks: Vec<ConstraintChannelTrack>,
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
    // Constraint tracks must match the constraint kind: `IkMix` and `IkSoftness` drive only a
    // two-bone IK, `IkFlags` a two-bone IK or the stretch flag of a FABRIK chain, and
    // `ConstraintMix` the channels the constraint has.
    let cons_kind = |id: &ConstraintId, ok: fn(&CompiledConstraint) -> bool| {
        let i = cons(id)? as usize;
        if rig.constraints.get(i).is_some_and(ok) {
            Ok(i as u16)
        } else {
            Err(CompileError::UnknownTarget(format!("{id:?}")))
        }
    };
    let is_ik = |c: &CompiledConstraint| matches!(c, CompiledConstraint::TwoBoneIk { .. });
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
            Track::Deform(k) => {
                keys_sorted(k) && keys_finite(k, |v| v.iter().all(|p| p.is_finite()))
            }
        };
        if !ok {
            return Err(match track {
                Track::Scalar(k) if keys_sorted(k) => {
                    CompileError::NonFinite(format!("{target:?}"))
                }
                Track::Color(k) if keys_sorted(k) => CompileError::NonFinite(format!("{target:?}")),
                Track::Deform(k) if keys_sorted(k) => {
                    CompileError::NonFinite(format!("{target:?}"))
                }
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
                    constraint: cons_kind(c, is_ik)?,
                    keys: norm_keys(keys),
                })
            }
            (TrackTarget::IkSoftness(c), Track::Scalar(keys)) => {
                out.ik_softness_tracks.push(ConstraintScalarTrack {
                    constraint: cons_kind(c, is_ik)?,
                    keys: norm_keys(keys),
                })
            }
            (TrackTarget::ConstraintMix(c, ConstraintChannel::Mix), Track::Scalar(keys)) => {
                out.ik_mix_tracks.push(ConstraintScalarTrack {
                    constraint: cons_kind(c, |c| matches!(c, CompiledConstraint::Fabrik { .. }))?,
                    keys: norm_keys(keys),
                })
            }
            (TrackTarget::ConstraintMix(c, channel), Track::Scalar(keys)) => {
                out.constraint_channel_tracks.push(ConstraintChannelTrack {
                    constraint: cons_kind(c, |c| {
                        matches!(c, CompiledConstraint::Transform { .. })
                    })?,
                    channel: *channel,
                    keys: norm_keys(keys),
                })
            }
            (TrackTarget::IkFlags(c), Track::Flags(keys)) => {
                out.ik_flags_tracks.push(ConstraintFlagsTrack {
                    constraint: cons_kind(c, |c| {
                        matches!(
                            c,
                            CompiledConstraint::TwoBoneIk { .. }
                                | CompiledConstraint::Fabrik { .. }
                        )
                    })?,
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
                // The attachment may live only on a slot the rig does not have.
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
            (TrackTarget::Deform(s, a), Track::Deform(keys)) => {
                let si = slot(s)?;
                let Some(ai) = ids
                    .attachments
                    .iter()
                    .position(|(sl, at)| sl == s && at == a)
                else {
                    continue;
                };
                // The mesh may come from any skin; the keys must fit at least one of them
                // (the evaluator ignores offsets that do not fit the active mesh).
                let meshes: Vec<&CompiledMesh> = core::iter::once(&rig.attachments[ai])
                    .chain(
                        rig.skins
                            .iter()
                            .flat_map(|sk| &sk.attachments)
                            .filter(|e| e.attachment as usize == ai)
                            .map(|e| &e.payload),
                    )
                    .filter_map(|att| match &att.kind {
                        CompiledAttachmentKind::Mesh(m) => Some(&**m),
                        _ => None,
                    })
                    .collect();
                if meshes.is_empty() {
                    // A skin-only placeholder whose default payload is the empty stand-in has
                    // no mesh in any skin only if the track is bogus.
                    return Err(CompileError::DeformLength(format!(
                        "{target:?} does not target a mesh"
                    )));
                }
                if keys
                    .iter()
                    .any(|k| !meshes.iter().any(|m| m.vertices.len() == k.value.len()))
                {
                    return Err(CompileError::DeformLength(format!("{target:?}")));
                }
                out.deform_tracks.push(DeformTrack {
                    slot: si,
                    attachment: ai as u16,
                    keys: norm_keys(keys),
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
    /// World-space vertices per slot, filled by [`PoseSnapshot::from_pose_skinned`]: one list per
    /// slot, empty unless the slot's active attachment is a mesh.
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

    /// Like [`PoseSnapshot::from_pose`], also with the skinned world-space vertices of every
    /// slot whose active attachment is a mesh.
    pub fn from_pose_skinned(rig: &CompiledRig, pose: &crate::eval::PoseBuffer) -> Self {
        let mut snap = Self::from_pose(pose);
        snap.deformed_vertices = Some(
            (0..rig.slots.len())
                .map(|s| {
                    let mut v = Vec::new();
                    crate::eval::skin_slot_mesh(rig, pose, s as u16, &mut v);
                    v
                })
                .collect(),
        );
        snap
    }
}
