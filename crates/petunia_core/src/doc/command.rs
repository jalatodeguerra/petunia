//! Data-oriented commands with exact inverses. See design doc section 7.
//!
//! Rules: primitives touch one thing and fail while references remain;
//! compound edits are explicit `Transaction`s; values are absolute; non-finite
//! numbers are rejected; `apply` never mints IDs or reads the clock/RNG.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{AssetRef, Document, ProjectSettings, RasterImage, TileCoord, TileData};
use crate::clip::{AnimationClip, KeyValue, TrackTarget};
use crate::id::*;
use crate::skeleton::{Attachment, Bone, Cel, Constraint, InheritMode, LayerNode, LocalTransform, Skeleton, Skin, Slot};
use crate::time::Ticks;

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum Command {
    /// Atomic group. On error, already-applied inverses run in reverse and the error is returned.
    Transaction { label: String, ops: Vec<Command> },

    // Project
    SetProjectSettings { settings: ProjectSettings },
    /// Upsert (`Some`) or remove (`None`) an asset reference. Remove fails while referenced.
    SetAsset { id: AssetId, asset: Option<AssetRef> },

    // Skeletons. `AddSkeleton` carries the whole skeleton (kind is fixed at creation).
    AddSkeleton { id: SkeletonId, skeleton: Skeleton },
    /// Fails while a clip targets the skeleton.
    RemoveSkeleton { id: SkeletonId },
    SetSkeletonSettings { skeleton: SkeletonId, name: String, pixels_per_unit: f32 },

    // Bones
    AddBone { skeleton: SkeletonId, id: BoneId, bone: Bone },
    /// Fails while a slot, child bone, constraint or track uses the bone.
    RemoveBone { skeleton: SkeletonId, bone: BoneId },
    SetBoneRest { skeleton: SkeletonId, bone: BoneId, rest: LocalTransform },
    SetBoneLength { skeleton: SkeletonId, bone: BoneId, length: f32 },
    SetInheritMode { skeleton: SkeletonId, bone: BoneId, mode: InheritMode },
    RenameBone { skeleton: SkeletonId, bone: BoneId, name: String },
    SetBoneEditorColor { skeleton: SkeletonId, bone: BoneId, color: Option<[u8; 3]> },
    SetBoneCollections { skeleton: SkeletonId, bone: BoneId, collections: BTreeSet<String> },
    /// Topology only; "keep world transform" is an extra `SetBoneRest` in the same transaction.
    ReparentBone { skeleton: SkeletonId, bone: BoneId, new_parent: BoneId },

    // Slots and attachments
    /// Inserts the slot into the layer tree under `parent` (`None` = top level) at `index`.
    AddSlot { skeleton: SkeletonId, id: SlotId, slot: Slot, parent: Option<LayerGroupId>, index: u32 },
    /// Fails while a track targets the slot or a skin holds attachments for it.
    RemoveSlot { skeleton: SkeletonId, slot: SlotId },
    RenameSlot { skeleton: SkeletonId, slot: SlotId, name: String },
    SetSlotDefaultAttachment { skeleton: SkeletonId, slot: SlotId, attachment: Option<AttachmentId> },
    SetSlotColor { skeleton: SkeletonId, slot: SlotId, color: [f32; 4] },
    SetSlotBlendMode { skeleton: SkeletonId, slot: SlotId, blend_mode: crate::skeleton::BlendMode },

    // Layer tree (setup draw order and groups)
    /// Reorder or regroup. Fails if it would put a group inside itself.
    MoveLayerNode { skeleton: SkeletonId, node: LayerNode, parent: Option<LayerGroupId>, index: u32 },
    AddLayerGroup { skeleton: SkeletonId, id: LayerGroupId, name: String, parent: Option<LayerGroupId>, index: u32 },
    /// Fails while not empty.
    RemoveLayerGroup { skeleton: SkeletonId, group: LayerGroupId },
    SetLayerGroup { skeleton: SkeletonId, group: LayerGroupId, name: String, opacity: f32 },

    // Skins
    AddSkin { skeleton: SkeletonId, id: SkinId, skin: Skin },
    /// Fails for the default skin.
    RemoveSkin { skeleton: SkeletonId, skin: SkinId },
    /// Upsert or remove one attachment payload.
    SetAttachment { skeleton: SkeletonId, skin: SkinId, slot: SlotId, attachment: AttachmentId, payload: Option<Attachment> },
    /// Upsert or remove one cel of a `Sequence` attachment. Remove fails while keyed.
    SetCel { skeleton: SkeletonId, skin: SkinId, slot: SlotId, attachment: AttachmentId, cel: CelId, payload: Option<Cel> },

    // Constraints
    /// Also appends to `constraint_order`.
    AddConstraint { skeleton: SkeletonId, id: ConstraintId, constraint: Constraint },
    /// Fails while a track targets the constraint.
    RemoveConstraint { skeleton: SkeletonId, constraint: ConstraintId },
    SetConstraint { skeleton: SkeletonId, constraint: ConstraintId, value: Constraint },
    SetConstraintOrder { skeleton: SkeletonId, order: Vec<ConstraintId> },

    // Clips and keys
    /// Carries the whole clip (normally with no tracks).
    AddClip { id: ClipId, clip: AnimationClip },
    RemoveClip { id: ClipId },
    SetClipSettings { clip: ClipId, name: String, duration: Ticks, fps_hint: f32, looping: bool },
    /// Upsert at the key's time; creates the track if missing.
    SetKeyframe { clip: ClipId, target: TrackTarget, key: KeyValue },
    /// Removes the track too when its last key goes.
    RemoveKeyframe { clip: ClipId, target: TrackTarget, time: Ticks },
    /// Removes the track and its keys; the inverse restores them.
    RemoveTrack { clip: ClipId, target: TrackTarget },
    /// Restores a whole track (inverse of `RemoveTrack`).
    SetTrack { clip: ClipId, target: TrackTarget, track: crate::clip::Track },

    // Raster
    /// Upsert or remove a whole image.
    SetImage { image: ImageId, payload: Option<RasterImage> },
    /// `None` removes a tile. The image must exist.
    SetTiles { image: ImageId, tiles: Vec<(TileCoord, Option<TileData>)> },
}

#[derive(Clone, PartialEq, Debug)]
pub struct AppliedCommand {
    pub inverse: Command,
    pub dirty: DirtySet,
}

#[derive(Clone, PartialEq, Debug)]
pub enum CommandError {
    NotFound(String),
    AlreadyExists(String),
    StillReferenced(String),
    NonFinite(String),
    Invalid(String),
    /// A transaction failed at op `index`; the document was rolled back.
    InTransaction { index: usize, error: Box<CommandError> },
}

impl core::fmt::Display for CommandError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            CommandError::NotFound(s) => write!(f, "not found: {s}"),
            CommandError::AlreadyExists(s) => write!(f, "already exists: {s}"),
            CommandError::StillReferenced(s) => write!(f, "still referenced: {s}"),
            CommandError::NonFinite(s) => write!(f, "non-finite value: {s}"),
            CommandError::Invalid(s) => write!(f, "invalid: {s}"),
            CommandError::InTransaction { index, error } => write!(f, "transaction op {index}: {error}"),
        }
    }
}

impl std::error::Error for CommandError {}

/// What a command touched, so editor sync systems update only those entities.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct DirtySet {
    pub bones: BTreeSet<(SkeletonId, BoneId)>,
    pub slots: BTreeSet<(SkeletonId, SlotId)>,
    pub layer_groups: BTreeSet<(SkeletonId, LayerGroupId)>,
    pub skeletons: BTreeSet<SkeletonId>,
    pub constraints: BTreeSet<(SkeletonId, ConstraintId)>,
    pub skins: BTreeSet<(SkeletonId, SkinId)>,
    pub clips: BTreeSet<ClipId>,
    pub assets: BTreeSet<AssetId>,
    pub images: BTreeSet<ImageId>,
    pub settings: bool,
    pub structure_changed: bool,
}

impl DirtySet {
    pub fn merge(&mut self, o: DirtySet) {
        self.bones.extend(o.bones);
        self.slots.extend(o.slots);
        self.layer_groups.extend(o.layer_groups);
        self.skeletons.extend(o.skeletons);
        self.constraints.extend(o.constraints);
        self.skins.extend(o.skins);
        self.clips.extend(o.clips);
        self.assets.extend(o.assets);
        self.images.extend(o.images);
        self.settings |= o.settings;
        self.structure_changed |= o.structure_changed;
    }
    pub fn is_empty(&self) -> bool {
        *self == DirtySet::default()
    }
}

impl Document {
    /// Apply a command, returning its exact inverse and what it touched.
    /// On error the document is unchanged.
    pub fn apply(&mut self, cmd: Command) -> Result<AppliedCommand, CommandError> {
        todo!("doc agent: Document::apply {cmd:?}")
    }
}
