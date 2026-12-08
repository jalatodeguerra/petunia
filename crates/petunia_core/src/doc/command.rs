//! Data-oriented commands with exact inverses. See design doc section 7.
//!
//! Rules: primitives touch one thing and fail while references remain;
//! compound edits are explicit `Transaction`s; values are absolute; non-finite
//! numbers are rejected; `apply` never mints IDs or reads the clock/RNG.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{AssetRef, Document, ProjectSettings, RasterImage, TileCoord, TileData};
use crate::clip::{AnimationClip, KeyValue, TrackTarget};
use crate::id::*;
use crate::skeleton::{
    Attachment, Bone, BoneCollection, BoneMask, Cel, CelSource, Constraint, EventDef, InheritMode,
    LayerGroup, LayerNode, LocalTransform, MeshBind, Skeleton, Skin, Slot, VertexWeights,
};
use crate::time::Ticks;

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum Command {
    /// Atomic group. On error, already-applied inverses run in reverse and the error is returned.
    Transaction {
        label: String,
        ops: Vec<Command>,
    },

    // Project
    SetProjectSettings {
        settings: ProjectSettings,
    },
    /// Upsert (`Some`) or remove (`None`) an asset reference. Remove fails while referenced.
    SetAsset {
        id: AssetId,
        asset: Option<AssetRef>,
    },

    // Skeletons. `AddSkeleton` carries the whole skeleton (kind is fixed at creation).
    AddSkeleton {
        id: SkeletonId,
        skeleton: Skeleton,
    },
    /// Fails while a clip targets the skeleton.
    RemoveSkeleton {
        id: SkeletonId,
    },
    SetSkeletonSettings {
        skeleton: SkeletonId,
        name: String,
        pixels_per_unit: f32,
    },

    // Bones
    AddBone {
        skeleton: SkeletonId,
        id: BoneId,
        bone: Bone,
    },
    /// Fails while a slot, child bone, constraint or track uses the bone.
    RemoveBone {
        skeleton: SkeletonId,
        bone: BoneId,
    },
    SetBoneRest {
        skeleton: SkeletonId,
        bone: BoneId,
        rest: LocalTransform,
    },
    SetBoneLength {
        skeleton: SkeletonId,
        bone: BoneId,
        length: f32,
    },
    SetInheritMode {
        skeleton: SkeletonId,
        bone: BoneId,
        mode: InheritMode,
    },
    RenameBone {
        skeleton: SkeletonId,
        bone: BoneId,
        name: String,
    },
    SetBoneEditorColor {
        skeleton: SkeletonId,
        bone: BoneId,
        color: Option<[u8; 3]>,
    },
    SetBoneCollections {
        skeleton: SkeletonId,
        bone: BoneId,
        collections: BTreeSet<String>,
    },
    /// Topology only; "keep world transform" is an extra `SetBoneRest` in the same transaction.
    ReparentBone {
        skeleton: SkeletonId,
        bone: BoneId,
        new_parent: BoneId,
    },

    // Slots and attachments
    /// Inserts the slot into the layer tree under `parent` (`None` = top level) at `index`.
    AddSlot {
        skeleton: SkeletonId,
        id: SlotId,
        slot: Slot,
        parent: Option<LayerGroupId>,
        index: u32,
    },
    /// Fails while a track targets the slot or a skin holds attachments for it.
    RemoveSlot {
        skeleton: SkeletonId,
        slot: SlotId,
    },
    RenameSlot {
        skeleton: SkeletonId,
        slot: SlotId,
        name: String,
    },
    SetSlotDefaultAttachment {
        skeleton: SkeletonId,
        slot: SlotId,
        attachment: Option<AttachmentId>,
    },
    SetSlotColor {
        skeleton: SkeletonId,
        slot: SlotId,
        color: [f32; 4],
    },
    SetSlotBlendMode {
        skeleton: SkeletonId,
        slot: SlotId,
        blend_mode: crate::skeleton::BlendMode,
    },
    /// Clip the slot to its base layer (see `Slot::clip_to_below`). Rejected when the result
    /// would leave a clipping layer without a non-clipping layer below it in its group; the
    /// bottom-most layer of a group therefore cannot clip. `AddSlot`, `RemoveSlot` and
    /// `MoveLayerNode` are rejected on the same ground (clear the flag first, in a transaction).
    SetSlotClip {
        skeleton: SkeletonId,
        slot: SlotId,
        clip_to_below: bool,
    },

    // Layer tree (setup draw order and groups)
    /// Reorder or regroup. Fails if it would put a group inside itself.
    MoveLayerNode {
        skeleton: SkeletonId,
        node: LayerNode,
        parent: Option<LayerGroupId>,
        index: u32,
    },
    AddLayerGroup {
        skeleton: SkeletonId,
        id: LayerGroupId,
        name: String,
        parent: Option<LayerGroupId>,
        index: u32,
    },
    /// Fails while not empty.
    RemoveLayerGroup {
        skeleton: SkeletonId,
        group: LayerGroupId,
    },
    SetLayerGroup {
        skeleton: SkeletonId,
        group: LayerGroupId,
        name: String,
        opacity: f32,
    },

    // Skins
    AddSkin {
        skeleton: SkeletonId,
        id: SkinId,
        skin: Skin,
    },
    /// Fails for the default skin.
    RemoveSkin {
        skeleton: SkeletonId,
        skin: SkinId,
    },
    /// Upsert or remove one attachment payload.
    SetAttachment {
        skeleton: SkeletonId,
        skin: SkinId,
        slot: SlotId,
        attachment: AttachmentId,
        payload: Option<Attachment>,
    },
    /// Set the bone weights of some vertices of a `Mesh` attachment: one stroke or one
    /// automatic-weights run is one command holding only the vertices it changed. Weights are
    /// normalized on apply (sorted by bone, merged, zero weights dropped, summing to 1). Every
    /// bone must exist and have an inverse bind matrix in the mesh's bind pose (see
    /// `SetMeshBind`). On an unweighted mesh the first `SetWeights` makes it weighted: untouched
    /// vertices get an empty entry and keep following the slot bone. The inverse holds the
    /// previous weights of the same vertices.
    SetWeights {
        skeleton: SkeletonId,
        skin: SkinId,
        slot: SlotId,
        attachment: AttachmentId,
        changes: Vec<(u32, VertexWeights)>,
    },
    /// Set or clear the bind pose of a `Mesh` attachment (inverse bind matrices per influencing
    /// bone, captured at bind time and kept apart from bone `rest`). Fails when it would leave
    /// a weighted bone without an inverse bind matrix. `Skeleton::bind_at_rest` captures one
    /// from the current rest pose.
    SetMeshBind {
        skeleton: SkeletonId,
        skin: SkinId,
        slot: SlotId,
        attachment: AttachmentId,
        bind: Option<MeshBind>,
    },
    /// Upsert or remove one cel of a `Sequence` attachment. Remove fails while keyed.
    SetCel {
        skeleton: SkeletonId,
        skin: SkinId,
        slot: SlotId,
        attachment: AttachmentId,
        cel: CelId,
        payload: Option<Cel>,
    },

    // Constraints
    /// Also appends to `constraint_order`.
    AddConstraint {
        skeleton: SkeletonId,
        id: ConstraintId,
        constraint: Constraint,
    },
    /// Fails while a track targets the constraint.
    RemoveConstraint {
        skeleton: SkeletonId,
        constraint: ConstraintId,
    },
    SetConstraint {
        skeleton: SkeletonId,
        constraint: ConstraintId,
        value: Constraint,
    },
    SetConstraintOrder {
        skeleton: SkeletonId,
        order: Vec<ConstraintId>,
    },

    // Bone masks (P2). A mask is only referenced at runtime (`ClipSample::mask`), so removing
    // one never fails on references.
    /// Add a named bone mask. Names must be unique and non-empty in a skeleton, and every bone
    /// must exist.
    AddBoneMask {
        skeleton: SkeletonId,
        id: BoneMaskId,
        mask: BoneMask,
    },
    RemoveBoneMask {
        skeleton: SkeletonId,
        id: BoneMaskId,
    },
    SetBoneMask {
        skeleton: SkeletonId,
        id: BoneMaskId,
        mask: BoneMask,
    },

    // Bone collections (P2): the skeleton's ordered list of names with a default visibility.
    // `Bone::collections` holds membership (`SetBoneCollections`).
    /// Insert a collection at `index` (`<=` the list length). Names are unique and non-empty.
    AddBoneCollection {
        skeleton: SkeletonId,
        index: u32,
        collection: BoneCollection,
    },
    /// Remove a collection. Fails while a bone is a member.
    RemoveBoneCollection {
        skeleton: SkeletonId,
        name: String,
    },
    /// Rename a collection and every bone's membership with it.
    RenameBoneCollection {
        skeleton: SkeletonId,
        name: String,
        new_name: String,
    },
    SetBoneCollectionVisible {
        skeleton: SkeletonId,
        name: String,
        visible: bool,
    },

    // Events
    /// Add a named event definition. Names must be unique and non-empty in a skeleton.
    AddEvent {
        skeleton: SkeletonId,
        id: EventId,
        def: EventDef,
    },
    /// Remove a definition. Event keys fire by name, so existing keys are not affected.
    RemoveEvent {
        skeleton: SkeletonId,
        id: EventId,
    },
    SetEvent {
        skeleton: SkeletonId,
        id: EventId,
        def: EventDef,
    },

    // Clips and keys
    /// Carries the whole clip (normally with no tracks).
    AddClip {
        id: ClipId,
        clip: AnimationClip,
    },
    RemoveClip {
        id: ClipId,
    },
    SetClipSettings {
        clip: ClipId,
        name: String,
        duration: Ticks,
        fps_hint: f32,
        looping: bool,
    },
    /// Upsert at the key's time; creates the track if missing.
    SetKeyframe {
        clip: ClipId,
        target: TrackTarget,
        key: KeyValue,
    },
    /// Removes the track too when its last key goes.
    RemoveKeyframe {
        clip: ClipId,
        target: TrackTarget,
        time: Ticks,
    },
    /// Removes the track and its keys; the inverse restores them.
    RemoveTrack {
        clip: ClipId,
        target: TrackTarget,
    },
    /// Restores a whole track (inverse of `RemoveTrack`).
    SetTrack {
        clip: ClipId,
        target: TrackTarget,
        track: crate::clip::Track,
    },

    // Raster
    /// Upsert or remove a whole image.
    SetImage {
        image: ImageId,
        payload: Option<RasterImage>,
    },
    /// `None` removes a tile. The image must exist.
    SetTiles {
        image: ImageId,
        tiles: Vec<(TileCoord, Option<TileData>)>,
    },

    // Raw restore commands (appended). They skip the structural checks so that the
    // inverse of a repair (which turns an invalid state into a valid one) can put the
    // invalid state back. Editors never emit them; `validate::repair_all` and the
    // inverses of `RemoveTrack`/`SetTrack` do.
    /// Put a track back (`Some`) or remove it (`None`) without validation.
    RestoreTrack {
        clip: ClipId,
        target: TrackTarget,
        track: Option<crate::clip::Track>,
    },
    /// Replace the top-level layer list and every group's children. `groups` must hold
    /// exactly the skeleton's existing groups.
    RestoreLayerTree {
        skeleton: SkeletonId,
        layers: Vec<LayerNode>,
        groups: std::collections::BTreeMap<LayerGroupId, Vec<LayerNode>>,
    },
    /// Replace `constraint_order` without the permutation check.
    RestoreConstraintOrder {
        skeleton: SkeletonId,
        order: Vec<ConstraintId>,
    },
    // Every inverse that `apply` returns is made of these raw restores (or of simple
    // setters that cannot fail on the state they undo), so undo and transaction
    // rollback work even when the document holds invalid data (load never refuses).
    // Each sets exactly the prior value, or removes the entry (`None`), and its own
    // inverse is another restore.
    RestoreProjectSettings {
        settings: ProjectSettings,
    },
    RestoreAsset {
        id: AssetId,
        asset: Option<AssetRef>,
    },
    RestoreSkeleton {
        id: SkeletonId,
        skeleton: Option<Skeleton>,
    },
    RestoreSkeletonSettings {
        skeleton: SkeletonId,
        name: String,
        pixels_per_unit: f32,
    },
    /// Put a whole bone back (`Some`, replacing any) or remove it (`None`).
    RestoreBone {
        skeleton: SkeletonId,
        id: BoneId,
        bone: Option<Bone>,
    },
    /// Slot map entry only; the layer tree is restored by `RestoreLayers`.
    RestoreSlot {
        skeleton: SkeletonId,
        id: SlotId,
        slot: Option<Slot>,
    },
    /// Replace the top-level layer list and the whole group map (names, opacity, children).
    RestoreLayers {
        skeleton: SkeletonId,
        layers: Vec<LayerNode>,
        groups: std::collections::BTreeMap<LayerGroupId, LayerGroup>,
    },
    RestoreSkin {
        skeleton: SkeletonId,
        id: SkinId,
        skin: Option<Skin>,
    },
    RestoreAttachment {
        skeleton: SkeletonId,
        skin: SkinId,
        slot: SlotId,
        attachment: AttachmentId,
        payload: Option<Attachment>,
    },
    /// The attachment must exist and be a `Sequence`.
    RestoreCel {
        skeleton: SkeletonId,
        skin: SkinId,
        slot: SlotId,
        attachment: AttachmentId,
        cel: CelId,
        payload: Option<Cel>,
    },
    /// Put a bone mask back (`Some`) or remove it (`None`) without validation.
    RestoreBoneMask {
        skeleton: SkeletonId,
        id: BoneMaskId,
        mask: Option<BoneMask>,
    },
    /// Replace the skeleton's bone collection list without validation.
    RestoreBoneCollections {
        skeleton: SkeletonId,
        collections: Vec<BoneCollection>,
    },
    /// Constraint map entry only; `RestoreConstraintOrder` restores the order.
    RestoreConstraint {
        skeleton: SkeletonId,
        id: ConstraintId,
        constraint: Option<Constraint>,
    },
    /// Put an event definition back (`Some`) or remove it (`None`).
    RestoreEvent {
        skeleton: SkeletonId,
        id: EventId,
        def: Option<EventDef>,
    },
    RestoreClip {
        id: ClipId,
        clip: Option<AnimationClip>,
    },
    RestoreClipSettings {
        clip: ClipId,
        name: String,
        duration: Ticks,
        fps_hint: f32,
        looping: bool,
    },
    /// Put one key back (`Some`, creating the track if missing) or remove the key at
    /// `time` (`None`, leaving the track in place even when it ends up empty).
    RestoreKey {
        clip: ClipId,
        target: TrackTarget,
        time: Ticks,
        key: Option<KeyValue>,
    },
    RestoreImage {
        image: ImageId,
        payload: Option<RasterImage>,
    },
    RestoreTiles {
        image: ImageId,
        tiles: Vec<(TileCoord, Option<TileData>)>,
    },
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
    InTransaction {
        index: usize,
        error: Box<CommandError>,
    },
    /// Reverting already-applied ops failed, so the document may be partly changed.
    /// Raw restores make this unreachable for states produced by `apply`.
    RollbackFailed(String),
}

impl core::fmt::Display for CommandError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            CommandError::NotFound(s) => write!(f, "not found: {s}"),
            CommandError::AlreadyExists(s) => write!(f, "already exists: {s}"),
            CommandError::StillReferenced(s) => write!(f, "still referenced: {s}"),
            CommandError::NonFinite(s) => write!(f, "non-finite value: {s}"),
            CommandError::Invalid(s) => write!(f, "invalid: {s}"),
            CommandError::InTransaction { index, error } => {
                write!(f, "transaction op {index}: {error}")
            }
            CommandError::RollbackFailed(s) => write!(f, "rollback failed: {s}"),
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

// ---------------------------------------------------------------------------
// apply
// ---------------------------------------------------------------------------

type Res<T> = Result<T, CommandError>;

fn fin(v: f32, what: &str) -> Res<()> {
    if v.is_finite() {
        Ok(())
    } else {
        Err(CommandError::NonFinite(what.into()))
    }
}

fn invalid<T>(msg: impl Into<String>) -> Res<T> {
    Err(CommandError::Invalid(msg.into()))
}

fn not_found<T>(msg: impl Into<String>) -> Res<T> {
    Err(CommandError::NotFound(msg.into()))
}

/// Map a validation message to the right error kind.
fn problem_err(msg: String) -> CommandError {
    if msg.contains("non-finite") {
        CommandError::NonFinite(msg)
    } else {
        CommandError::Invalid(msg)
    }
}

fn check_event_def(sk: &Skeleton, this: Option<EventId>, def: &EventDef) -> Res<()> {
    fin(def.float, "event float")?;
    if def.name.is_empty() {
        return invalid("event name is empty");
    }
    if sk
        .events
        .iter()
        .any(|(id, e)| Some(*id) != this && e.name == def.name)
    {
        return Err(CommandError::AlreadyExists(format!("event {:?}", def.name)));
    }
    Ok(())
}

fn check_mask(sk: &Skeleton, this: Option<BoneMaskId>, mask: &BoneMask) -> Res<()> {
    if mask.name.is_empty() {
        return invalid("bone mask name is empty");
    }
    if sk
        .masks
        .iter()
        .any(|(id, m)| Some(*id) != this && m.name == mask.name)
    {
        return Err(CommandError::AlreadyExists(format!(
            "bone mask {:?}",
            mask.name
        )));
    }
    if let Some(b) = mask.bones.iter().find(|b| !sk.bones.contains_key(b)) {
        return not_found(format!("bone {b}"));
    }
    Ok(())
}

/// `new` is a usable collection name: non-empty and not taken by another collection
/// (`this` is the position being renamed, if any).
fn check_collection_name(sk: &Skeleton, this: Option<usize>, new: &str) -> Res<()> {
    if new.is_empty() {
        return invalid("bone collection name is empty");
    }
    if sk
        .bone_collections
        .iter()
        .enumerate()
        .any(|(i, c)| Some(i) != this && c.name == new)
    {
        return Err(CommandError::AlreadyExists(format!(
            "bone collection {new:?}"
        )));
    }
    Ok(())
}

fn upsert_key<T>(
    keys: &mut Vec<crate::clip::Keyframe<T>>,
    k: crate::clip::Keyframe<T>,
) -> Option<crate::clip::Keyframe<T>> {
    match keys.binary_search_by_key(&k.time, |x| x.time) {
        Ok(i) => Some(std::mem::replace(&mut keys[i], k)),
        Err(i) => {
            keys.insert(i, k);
            None
        }
    }
}

/// Upsert one key. `Err` if the key kind does not match the track kind.
fn track_upsert(track: &mut crate::clip::Track, key: KeyValue) -> Result<Option<KeyValue>, ()> {
    macro_rules! arm {
        ($($v:ident),*) => {
            match (track, key) {
                $((crate::clip::Track::$v(keys), KeyValue::$v(k)) => Ok(upsert_key(keys, k).map(KeyValue::$v)),)*
                _ => Err(()),
            }
        };
    }
    arm!(
        Scalar, Color, Attachment, Cel, Flags, DrawOrder, Events, Deform
    )
}

fn track_remove(track: &mut crate::clip::Track, time: Ticks) -> Option<KeyValue> {
    macro_rules! arm {
        ($($v:ident),*) => {
            match track {
                $(crate::clip::Track::$v(keys) => {
                    keys.iter().position(|k| k.time == time).map(|i| KeyValue::$v(keys.remove(i)))
                })*
            }
        };
    }
    arm!(
        Scalar, Color, Attachment, Cel, Flags, DrawOrder, Events, Deform
    )
}

fn track_from_key(key: KeyValue) -> crate::clip::Track {
    use crate::clip::Track as T;
    match key {
        KeyValue::Scalar(k) => T::Scalar(vec![k]),
        KeyValue::Color(k) => T::Color(vec![k]),
        KeyValue::Attachment(k) => T::Attachment(vec![k]),
        KeyValue::Cel(k) => T::Cel(vec![k]),
        KeyValue::Flags(k) => T::Flags(vec![k]),
        KeyValue::DrawOrder(k) => T::DrawOrder(vec![k]),
        KeyValue::Events(k) => T::Events(vec![k]),
        KeyValue::Deform(k) => T::Deform(vec![k]),
    }
}

fn draw_order_mentions(track: &crate::clip::Track, slot: SlotId) -> bool {
    matches!(track, crate::clip::Track::DrawOrder(keys) if keys.iter().any(|k| k.value.iter().any(|(s, _)| *s == slot)))
}

fn cel_keys(track: &crate::clip::Track) -> impl Iterator<Item = CelId> + '_ {
    let keys: &[crate::clip::Keyframe<Option<CelId>>] = if let crate::clip::Track::Cel(k) = track {
        k
    } else {
        &[]
    };
    keys.iter().filter_map(|k| k.value)
}

/// True if `sk` has an invalid clip slot that was not in `before` (compares the set of slot
/// IDs, not counts, so swapping one invalid slot for another is still rejected).
fn gained_invalid_clip(sk: &Skeleton, before: &[SlotId]) -> bool {
    sk.invalid_clip_slots().iter().any(|s| !before.contains(s))
}

fn find_node(sk: &Skeleton, node: LayerNode) -> Option<(Option<LayerGroupId>, usize)> {
    if let Some(i) = sk.layers.iter().position(|n| *n == node) {
        return Some((None, i));
    }
    sk.layer_groups.iter().find_map(|(g, grp)| {
        grp.children
            .iter()
            .position(|n| *n == node)
            .map(|i| (Some(*g), i))
    })
}

fn list_mut(sk: &mut Skeleton, parent: Option<LayerGroupId>) -> &mut Vec<LayerNode> {
    match parent {
        None => &mut sk.layers,
        Some(g) => &mut sk.layer_groups.get_mut(&g).expect("group checked").children,
    }
}

/// True if `candidate` is `g` or lies inside `g`'s subtree.
fn group_contains(sk: &Skeleton, g: LayerGroupId, candidate: LayerGroupId) -> bool {
    let mut stack = vec![g];
    let mut seen = BTreeSet::new();
    while let Some(cur) = stack.pop() {
        if cur == candidate {
            return true;
        }
        if !seen.insert(cur) {
            continue;
        }
        if let Some(grp) = sk.layer_groups.get(&cur) {
            for n in &grp.children {
                if let LayerNode::Group(c) = n {
                    stack.push(*c);
                }
            }
        }
    }
    false
}

fn put<K: Ord, V>(m: &mut std::collections::BTreeMap<K, V>, k: K, v: Option<V>) -> Option<V> {
    match v {
        Some(v) => m.insert(k, v),
        None => m.remove(&k),
    }
}

/// Snapshot of the layer tree, the payload of `RestoreLayers`.
fn layers_of(
    sk: &Skeleton,
) -> (
    Vec<LayerNode>,
    std::collections::BTreeMap<LayerGroupId, LayerGroup>,
) {
    (sk.layers.clone(), sk.layer_groups.clone())
}

fn restore_layers(skeleton: SkeletonId, sk: &Skeleton) -> Command {
    let (layers, groups) = layers_of(sk);
    Command::RestoreLayers {
        skeleton,
        layers,
        groups,
    }
}

/// Put a `restore_layers` snapshot back in place (used to undo a rejected edit).
fn put_back_layers(sk: &mut Skeleton, before: Command) {
    if let Command::RestoreLayers { layers, groups, .. } = before {
        sk.layers = layers;
        sk.layer_groups = groups;
    }
}

fn dirty_parent(d: &mut DirtySet, sk: SkeletonId, parent: Option<LayerGroupId>) {
    if let Some(g) = parent {
        d.layer_groups.insert((sk, g));
    }
}

impl Document {
    fn sk(&self, id: SkeletonId) -> Res<&Skeleton> {
        self.skeletons
            .get(&id)
            .ok_or_else(|| CommandError::NotFound(format!("skeleton {id}")))
    }

    fn sk_mut(&mut self, id: SkeletonId) -> Res<&mut Skeleton> {
        self.skeletons
            .get_mut(&id)
            .ok_or_else(|| CommandError::NotFound(format!("skeleton {id}")))
    }

    fn clips_of(&self, sk: SkeletonId) -> impl Iterator<Item = (&ClipId, &AnimationClip)> {
        self.clips.iter().filter(move |(_, c)| c.skeleton == sk)
    }

    /// Cels keyed by any cel track of `(slot, attachment)` in clips of `sk`.
    fn keyed_cels(&self, sk: SkeletonId, slot: SlotId, att: AttachmentId) -> BTreeSet<CelId> {
        let target = TrackTarget::Cel(slot, att);
        self.clips_of(sk)
            .filter_map(|(_, c)| c.tracks.get(&target))
            .flat_map(cel_keys)
            .collect()
    }

    /// An error if replacing a `Sequence` payload (`old`) by `new` in `skin` drops a keyed cel.
    fn check_cels_unkeyed(
        &self,
        sk_id: SkeletonId,
        skin: SkinId,
        slot: SlotId,
        att: AttachmentId,
        old: Option<&Attachment>,
        new: Option<&Attachment>,
    ) -> Res<()> {
        let Some(Attachment::Sequence { cels: old_cels, .. }) = old else {
            return Ok(());
        };
        let keyed = self.keyed_cels(sk_id, slot, att);
        if keyed.is_empty() {
            return Ok(());
        }
        let sk = self.sk(sk_id)?;
        for cel in old_cels.keys() {
            let kept =
                matches!(new, Some(Attachment::Sequence { cels, .. }) if cels.contains_key(cel));
            let elsewhere = sk.skins.iter().any(|(sid, s)| {
                *sid != skin
                    && matches!(s.attachments.get(&(slot, att)), Some(Attachment::Sequence { cels, .. }) if cels.contains_key(cel))
            });
            if keyed.contains(cel) && !kept && !elsewhere {
                return Err(CommandError::StillReferenced(format!(
                    "cel {cel} is keyed by a cel track"
                )));
            }
        }
        Ok(())
    }

    /// Bone-dependent checks of a mesh payload against `sk` (weighted bones exist and have a bind
    /// pose). Returns the payload with its weights canonicalized. Non-meshes pass through.
    fn check_mesh_payload(&self, sk: &Skeleton, slot: SlotId, a: Attachment) -> Res<Attachment> {
        let mut a = a;
        if let Attachment::Mesh { weights, bind, .. } = &mut a {
            for w in weights.iter_mut() {
                *w = w.normalized();
            }
            let mut used: BTreeSet<BoneId> = BTreeSet::new();
            for w in weights.iter() {
                used.extend(w.bones());
            }
            for b in &used {
                if !sk.bones.contains_key(b) {
                    return not_found(format!("bone {b} used by mesh weights"));
                }
                if !bind
                    .as_ref()
                    .is_some_and(|x| x.inverse_binds.contains_key(b))
                {
                    return invalid(format!("mesh has no inverse bind matrix for bone {b}"));
                }
            }
            if let Some(b) = bind {
                if let Some(m) = b.inverse_binds.keys().find(|k| !sk.bones.contains_key(k)) {
                    return not_found(format!("bind pose bone {m}"));
                }
            }
            let _ = slot;
        }
        Ok(a)
    }

    /// An error if replacing the payload at `(slot, att)` in `skin` by `new` would leave a deform
    /// track with keys that do not fit the mesh vertex counts (or no mesh at all).
    fn check_deform_compat(
        &self,
        sk_id: SkeletonId,
        skin: SkinId,
        slot: SlotId,
        att: AttachmentId,
        new: Option<&Attachment>,
    ) -> Res<()> {
        let target = TrackTarget::Deform(slot, att);
        let tracks: Vec<&crate::clip::Track> = self
            .clips_of(sk_id)
            .filter_map(|(_, c)| c.tracks.get(&target))
            .collect();
        if tracks.is_empty() {
            return Ok(());
        }
        let sk = self.sk(sk_id)?;
        let mut counts: BTreeSet<usize> = sk
            .skins
            .iter()
            .filter(|(sid, _)| **sid != skin)
            .filter_map(|(_, s)| match s.attachments.get(&(slot, att)) {
                Some(Attachment::Mesh { vertices, .. }) => Some(vertices.len()),
                _ => None,
            })
            .collect();
        if let Some(Attachment::Mesh { vertices, .. }) = new {
            counts.insert(vertices.len());
        }
        for t in tracks {
            let crate::clip::Track::Deform(keys) = t else {
                continue;
            };
            if counts.is_empty()
                || keys
                    .iter()
                    .any(|k| counts.iter().any(|c| *c != k.value.len()))
            {
                return Err(CommandError::StillReferenced(format!(
                    "attachment {att} of slot {slot} is keyed by a deform track"
                )));
            }
        }
        Ok(())
    }

    fn check_assets_exist(&self, a: &Attachment) -> Res<()> {
        for asset in super::validate::attachment_assets(a) {
            if !self.assets.contains_key(&asset) {
                return not_found(format!("asset {asset}"));
            }
        }
        Ok(())
    }

    /// IDs of `sk` that already exist in another skeleton.
    fn id_collision(&self, sk: &Skeleton) -> Option<String> {
        for other in self.skeletons.values() {
            if let Some(b) = sk.bones.keys().find(|b| other.bones.contains_key(b)) {
                return Some(format!("bone {b}"));
            }
            if let Some(b) = sk.slots.keys().find(|b| other.slots.contains_key(b)) {
                return Some(format!("slot {b}"));
            }
            if let Some(b) = sk.skins.keys().find(|b| other.skins.contains_key(b)) {
                return Some(format!("skin {b}"));
            }
            if let Some(b) = sk
                .constraints
                .keys()
                .find(|b| other.constraints.contains_key(b))
            {
                return Some(format!("constraint {b}"));
            }
            if let Some(b) = sk
                .layer_groups
                .keys()
                .find(|b| other.layer_groups.contains_key(b))
            {
                return Some(format!("layer group {b}"));
            }
            if let Some(b) = sk.masks.keys().find(|b| other.masks.contains_key(b)) {
                return Some(format!("bone mask {b}"));
            }
        }
        None
    }

    /// Validate a clip's tracks against its skeleton.
    fn check_clip_tracks(&self, clip: &AnimationClip) -> Res<()> {
        fin(clip.fps_hint, "fps_hint")?;
        if clip.duration < Ticks::ZERO {
            return invalid("negative clip duration");
        }
        let sk = self.sk(clip.skeleton)?;
        for (target, track) in &clip.tracks {
            self.check_track(sk, target, track)?;
        }
        Ok(())
    }

    fn check_track(
        &self,
        sk: &Skeleton,
        target: &TrackTarget,
        track: &crate::clip::Track,
    ) -> Res<()> {
        use super::validate::*;
        if !target_exists(sk, target) {
            return not_found(format!("track target {target:?}"));
        }
        if track.value_kind() != target.value_kind() {
            return invalid(format!(
                "track kind {:?} does not match target {target:?}",
                track.value_kind()
            ));
        }
        if track.is_empty() {
            return invalid("empty track");
        }
        if !track_finite(track) {
            return Err(CommandError::NonFinite(format!("track {target:?}")));
        }
        if !track_sorted_unique(track) {
            return invalid(format!(
                "keys of {target:?} are not sorted with unique times"
            ));
        }
        if let (TrackTarget::Deform(slot, att), crate::clip::Track::Deform(keys)) = (target, track)
        {
            if let Some(m) = deform_fit_problem(sk, *slot, *att, keys.iter().map(|k| k.value.len()))
            {
                return invalid(m);
            }
        }
        Ok(())
    }

    /// Apply a command, returning its exact inverse and what it touched.
    /// On error the document is unchanged.
    pub fn apply(&mut self, cmd: Command) -> Result<AppliedCommand, CommandError> {
        match cmd {
            Command::Transaction { label, ops } => {
                let mut inverses: Vec<Command> = Vec::with_capacity(ops.len());
                let mut dirty = DirtySet::default();
                for (index, op) in ops.into_iter().enumerate() {
                    match self.apply(op) {
                        Ok(a) => {
                            inverses.push(a.inverse);
                            dirty.merge(a.dirty);
                        }
                        Err(error) => {
                            for inv in inverses.into_iter().rev() {
                                if let Err(e) = self.apply(inv) {
                                    return Err(CommandError::RollbackFailed(format!(
                                        "{e} (while undoing after op {index}: {error})"
                                    )));
                                }
                            }
                            return Err(CommandError::InTransaction {
                                index,
                                error: Box::new(error),
                            });
                        }
                    }
                }
                inverses.reverse();
                Ok(AppliedCommand {
                    inverse: Command::Transaction {
                        label,
                        ops: inverses,
                    },
                    dirty,
                })
            }
            other => self.apply_one(other),
        }
    }

    fn apply_one(&mut self, cmd: Command) -> Res<AppliedCommand> {
        use super::validate::{Severity, attachment_problem, constraint_problem, local_problem};
        let mut d = DirtySet::default();
        let inverse = match cmd {
            Command::Transaction { .. } => unreachable!("handled by apply"),

            // ---- project ----
            Command::SetProjectSettings { settings } => {
                fin(settings.default_fps, "default_fps")?;
                let old = std::mem::replace(&mut self.settings, settings);
                d.settings = true;
                Command::RestoreProjectSettings { settings: old }
            }
            Command::SetAsset { id, asset } => match asset {
                Some(a) => {
                    let old = self.assets.insert(id, a);
                    d.assets.insert(id);
                    d.structure_changed = old.is_none();
                    Command::RestoreAsset { id, asset: old }
                }
                None => {
                    let Some(old) = self.assets.get(&id).cloned() else {
                        return not_found(format!("asset {id}"));
                    };
                    let used = self.skeletons.values().any(|s| {
                        s.skins.values().any(|k| {
                            k.attachments
                                .values()
                                .any(|a| super::validate::attachment_assets(a).contains(&id))
                        })
                    });
                    if used {
                        return Err(CommandError::StillReferenced(format!("asset {id}")));
                    }
                    self.assets.remove(&id);
                    d.assets.insert(id);
                    d.structure_changed = true;
                    Command::RestoreAsset {
                        id,
                        asset: Some(old),
                    }
                }
            },

            // ---- skeletons ----
            Command::AddSkeleton { id, skeleton } => {
                if self.skeletons.contains_key(&id) {
                    return Err(CommandError::AlreadyExists(format!("skeleton {id}")));
                }
                if let Some(p) = super::validate::check_skeleton(id, &skeleton)
                    .into_iter()
                    .find(|p| p.severity == Severity::Error)
                {
                    return Err(problem_err(p.message));
                }
                if let Some(what) = self.id_collision(&skeleton) {
                    return Err(CommandError::AlreadyExists(what));
                }
                for skin in skeleton.skins.values() {
                    for a in skin.attachments.values() {
                        self.check_assets_exist(a)?;
                    }
                }
                self.skeletons.insert(id, skeleton);
                d.skeletons.insert(id);
                d.structure_changed = true;
                Command::RestoreSkeleton { id, skeleton: None }
            }
            Command::RemoveSkeleton { id } => {
                self.sk(id)?;
                if self.clips_of(id).next().is_some() {
                    return Err(CommandError::StillReferenced(format!(
                        "skeleton {id} is targeted by a clip"
                    )));
                }
                let skeleton = self.skeletons.remove(&id).expect("checked");
                d.skeletons.insert(id);
                d.structure_changed = true;
                Command::RestoreSkeleton {
                    id,
                    skeleton: Some(skeleton),
                }
            }
            Command::SetSkeletonSettings {
                skeleton,
                name,
                pixels_per_unit,
            } => {
                fin(pixels_per_unit, "pixels_per_unit")?;
                if pixels_per_unit <= 0.0 {
                    return invalid("pixels_per_unit must be positive");
                }
                let sk = self.sk_mut(skeleton)?;
                let old_name = std::mem::replace(&mut sk.name, name);
                let old_ppu = std::mem::replace(&mut sk.pixels_per_unit, pixels_per_unit);
                d.skeletons.insert(skeleton);
                Command::RestoreSkeletonSettings {
                    skeleton,
                    name: old_name,
                    pixels_per_unit: old_ppu,
                }
            }

            // ---- bones ----
            Command::AddBone { skeleton, id, bone } => {
                let sk = self.sk(skeleton)?;
                if self.skeletons.values().any(|s| s.bones.contains_key(&id)) {
                    return Err(CommandError::AlreadyExists(format!("bone {id}")));
                }
                match bone.parent {
                    None => return invalid("only the root bone has no parent"),
                    Some(p) if !sk.bones.contains_key(&p) => {
                        return not_found(format!("parent bone {p}"));
                    }
                    _ => {}
                }
                if let Some(m) = local_problem(&bone.rest, sk.kind) {
                    return Err(problem_err(m));
                }
                fin(bone.length, "bone length")?;
                self.sk_mut(skeleton)?.bones.insert(id, bone);
                d.bones.insert((skeleton, id));
                d.structure_changed = true;
                Command::RestoreBone {
                    skeleton,
                    id,
                    bone: None,
                }
            }
            Command::RemoveBone { skeleton, bone } => {
                let sk = self.sk(skeleton)?;
                if !sk.bones.contains_key(&bone) {
                    return not_found(format!("bone {bone}"));
                }
                if bone == sk.root_bone {
                    return invalid("cannot remove the root bone");
                }
                let refd = sk.slots.values().any(|s| s.bone == bone)
                    || sk.bones.values().any(|b| b.parent == Some(bone))
                    || sk.masks.values().any(|m| m.bones.contains(&bone))
                    || sk.constraints.values().any(|c| c.bones().contains(&bone))
                    || sk.skins.values().any(|k| {
                        k.attachments.values().any(|a| {
                            matches!(a, Attachment::Mesh { weights, bind, .. }
                                if weights.iter().any(|w| w.0.iter().any(|(b, _)| *b == bone))
                                    || bind.as_ref().is_some_and(|bd| bd.inverse_binds.contains_key(&bone)))
                        })
                    })
                    || self
                        .clips_of(skeleton)
                        .any(|(_, c)| c.tracks.keys().any(|t| t.bone() == Some(bone)));
                if refd {
                    return Err(CommandError::StillReferenced(format!("bone {bone}")));
                }
                let old = self.sk_mut(skeleton)?.bones.remove(&bone).expect("checked");
                d.bones.insert((skeleton, bone));
                d.structure_changed = true;
                Command::RestoreBone {
                    skeleton,
                    id: bone,
                    bone: Some(old),
                }
            }
            Command::SetBoneRest {
                skeleton,
                bone,
                rest,
            } => {
                let sk = self.sk_mut(skeleton)?;
                if let Some(m) = local_problem(&rest, sk.kind) {
                    return Err(problem_err(m));
                }
                let b = sk
                    .bones
                    .get_mut(&bone)
                    .ok_or_else(|| CommandError::NotFound(format!("bone {bone}")))?;
                let before = b.clone();
                b.rest = rest;
                d.bones.insert((skeleton, bone));
                Command::RestoreBone {
                    skeleton,
                    id: bone,
                    bone: Some(before),
                }
            }
            Command::SetBoneLength {
                skeleton,
                bone,
                length,
            } => {
                fin(length, "bone length")?;
                let b = self
                    .sk_mut(skeleton)?
                    .bones
                    .get_mut(&bone)
                    .ok_or_else(|| CommandError::NotFound(format!("bone {bone}")))?;
                let before = b.clone();
                b.length = length;
                d.bones.insert((skeleton, bone));
                Command::RestoreBone {
                    skeleton,
                    id: bone,
                    bone: Some(before),
                }
            }
            Command::SetInheritMode {
                skeleton,
                bone,
                mode,
            } => {
                let b = self
                    .sk_mut(skeleton)?
                    .bones
                    .get_mut(&bone)
                    .ok_or_else(|| CommandError::NotFound(format!("bone {bone}")))?;
                let old = std::mem::replace(&mut b.inherit_mode, mode);
                d.bones.insert((skeleton, bone));
                Command::SetInheritMode {
                    skeleton,
                    bone,
                    mode: old,
                }
            }
            Command::RenameBone {
                skeleton,
                bone,
                name,
            } => {
                let b = self
                    .sk_mut(skeleton)?
                    .bones
                    .get_mut(&bone)
                    .ok_or_else(|| CommandError::NotFound(format!("bone {bone}")))?;
                let old = std::mem::replace(&mut b.name, name);
                d.bones.insert((skeleton, bone));
                Command::RenameBone {
                    skeleton,
                    bone,
                    name: old,
                }
            }
            Command::SetBoneEditorColor {
                skeleton,
                bone,
                color,
            } => {
                let b = self
                    .sk_mut(skeleton)?
                    .bones
                    .get_mut(&bone)
                    .ok_or_else(|| CommandError::NotFound(format!("bone {bone}")))?;
                let old = std::mem::replace(&mut b.editor_color, color);
                d.bones.insert((skeleton, bone));
                Command::SetBoneEditorColor {
                    skeleton,
                    bone,
                    color: old,
                }
            }
            Command::SetBoneCollections {
                skeleton,
                bone,
                collections,
            } => {
                let sk = self.sk_mut(skeleton)?;
                if let Some(n) = collections
                    .iter()
                    .find(|n| !sk.bone_collections.iter().any(|c| &c.name == *n))
                {
                    return not_found(format!("bone collection {n:?}"));
                }
                let b = sk
                    .bones
                    .get_mut(&bone)
                    .ok_or_else(|| CommandError::NotFound(format!("bone {bone}")))?;
                let old = std::mem::replace(&mut b.collections, collections);
                d.bones.insert((skeleton, bone));
                Command::SetBoneCollections {
                    skeleton,
                    bone,
                    collections: old,
                }
            }
            Command::ReparentBone {
                skeleton,
                bone,
                new_parent,
            } => {
                let sk = self.sk_mut(skeleton)?;
                let Some(b) = sk.bones.get(&bone) else {
                    return not_found(format!("bone {bone}"));
                };
                if bone == sk.root_bone {
                    return invalid("cannot reparent the root bone");
                }
                let Some(old_parent) = b.parent else {
                    return invalid("bone has no parent to restore on undo");
                };
                if !sk.bones.contains_key(&new_parent) {
                    return not_found(format!("bone {new_parent}"));
                }
                if sk.is_descendant_or_self(new_parent, bone) {
                    return invalid("reparenting would create a parent cycle");
                }
                let before = sk.bones.get(&bone).expect("checked").clone();
                sk.bones.get_mut(&bone).expect("checked").parent = Some(new_parent);
                let bad = sk
                    .constraints
                    .values()
                    .find_map(|c| constraint_problem(sk, c));
                if let Some(m) = bad {
                    sk.bones.get_mut(&bone).expect("checked").parent = Some(old_parent);
                    return Err(problem_err(m));
                }
                d.bones.insert((skeleton, bone));
                d.structure_changed = true;
                Command::RestoreBone {
                    skeleton,
                    id: bone,
                    bone: Some(before),
                }
            }

            // ---- slots ----
            Command::AddSlot {
                skeleton,
                id,
                slot,
                parent,
                index,
            } => {
                let sk = self.sk(skeleton)?;
                if self.skeletons.values().any(|s| s.slots.contains_key(&id)) {
                    return Err(CommandError::AlreadyExists(format!("slot {id}")));
                }
                if !sk.bones.contains_key(&slot.bone) {
                    return not_found(format!("bone {}", slot.bone));
                }
                if slot.color.iter().any(|v| !v.is_finite()) {
                    return Err(CommandError::NonFinite("slot color".into()));
                }
                if let Some(g) = parent {
                    if !sk.layer_groups.contains_key(&g) {
                        return not_found(format!("layer group {g}"));
                    }
                }
                let sk = self.sk_mut(skeleton)?;
                let before = restore_layers(skeleton, sk);
                let bad_before = sk.invalid_clip_slots();
                sk.slots.insert(id, slot);
                let list = list_mut(sk, parent);
                let at = (index as usize).min(list.len());
                list.insert(at, LayerNode::Layer(id));
                if gained_invalid_clip(sk, &bad_before) {
                    sk.slots.remove(&id);
                    put_back_layers(sk, before);
                    return invalid("slot would clip without a non-clipping layer below it");
                }
                d.slots.insert((skeleton, id));
                dirty_parent(&mut d, skeleton, parent);
                d.structure_changed = true;
                Command::Transaction {
                    label: "Remove slot".into(),
                    ops: vec![
                        Command::RestoreSlot {
                            skeleton,
                            id,
                            slot: None,
                        },
                        before,
                    ],
                }
            }
            Command::RemoveSlot { skeleton, slot } => {
                let sk = self.sk(skeleton)?;
                if !sk.slots.contains_key(&slot) {
                    return not_found(format!("slot {slot}"));
                }
                let tracked = self.clips_of(skeleton).any(|(_, c)| {
                    c.tracks
                        .iter()
                        .any(|(t, tr)| t.slot() == Some(slot) || draw_order_mentions(tr, slot))
                });
                if tracked {
                    return Err(CommandError::StillReferenced(format!(
                        "slot {slot} is targeted by a track"
                    )));
                }
                if sk
                    .skins
                    .values()
                    .any(|s| s.attachments.keys().any(|(sl, _)| *sl == slot))
                {
                    return Err(CommandError::StillReferenced(format!(
                        "slot {slot} has skin attachments"
                    )));
                }
                let Some((parent, index)) = find_node(sk, LayerNode::Layer(slot)) else {
                    return invalid(format!("slot {slot} is missing from the layer tree"));
                };
                let sk = self.sk_mut(skeleton)?;
                let before = restore_layers(skeleton, sk);
                let bad_before = sk.invalid_clip_slots();
                list_mut(sk, parent).remove(index);
                let old = sk.slots.remove(&slot).expect("checked");
                if gained_invalid_clip(sk, &bad_before) {
                    sk.slots.insert(slot, old);
                    put_back_layers(sk, before);
                    return invalid("removing the slot leaves a clipping layer without a base");
                }
                d.slots.insert((skeleton, slot));
                dirty_parent(&mut d, skeleton, parent);
                d.structure_changed = true;
                Command::Transaction {
                    label: "Restore slot".into(),
                    ops: vec![
                        Command::RestoreSlot {
                            skeleton,
                            id: slot,
                            slot: Some(old),
                        },
                        before,
                    ],
                }
            }
            Command::RenameSlot {
                skeleton,
                slot,
                name,
            } => {
                let s = self
                    .sk_mut(skeleton)?
                    .slots
                    .get_mut(&slot)
                    .ok_or_else(|| CommandError::NotFound(format!("slot {slot}")))?;
                let old = std::mem::replace(&mut s.name, name);
                d.slots.insert((skeleton, slot));
                Command::RenameSlot {
                    skeleton,
                    slot,
                    name: old,
                }
            }
            Command::SetSlotDefaultAttachment {
                skeleton,
                slot,
                attachment,
            } => {
                let s = self
                    .sk_mut(skeleton)?
                    .slots
                    .get_mut(&slot)
                    .ok_or_else(|| CommandError::NotFound(format!("slot {slot}")))?;
                let old = std::mem::replace(&mut s.default_attachment, attachment);
                d.slots.insert((skeleton, slot));
                Command::SetSlotDefaultAttachment {
                    skeleton,
                    slot,
                    attachment: old,
                }
            }
            Command::SetSlotColor {
                skeleton,
                slot,
                color,
            } => {
                if color.iter().any(|v| !v.is_finite()) {
                    return Err(CommandError::NonFinite("slot color".into()));
                }
                let s = self
                    .sk_mut(skeleton)?
                    .slots
                    .get_mut(&slot)
                    .ok_or_else(|| CommandError::NotFound(format!("slot {slot}")))?;
                let before = s.clone();
                s.color = color;
                d.slots.insert((skeleton, slot));
                Command::RestoreSlot {
                    skeleton,
                    id: slot,
                    slot: Some(before),
                }
            }
            Command::SetSlotBlendMode {
                skeleton,
                slot,
                blend_mode,
            } => {
                let s = self
                    .sk_mut(skeleton)?
                    .slots
                    .get_mut(&slot)
                    .ok_or_else(|| CommandError::NotFound(format!("slot {slot}")))?;
                let old = std::mem::replace(&mut s.blend_mode, blend_mode);
                d.slots.insert((skeleton, slot));
                Command::SetSlotBlendMode {
                    skeleton,
                    slot,
                    blend_mode: old,
                }
            }

            Command::SetSlotClip {
                skeleton,
                slot,
                clip_to_below,
            } => {
                let sk = self.sk_mut(skeleton)?;
                let bad_before = sk.invalid_clip_slots();
                let s = sk
                    .slots
                    .get_mut(&slot)
                    .ok_or_else(|| CommandError::NotFound(format!("slot {slot}")))?;
                let before = s.clone();
                s.clip_to_below = clip_to_below;
                if clip_to_below && gained_invalid_clip(sk, &bad_before) {
                    sk.slots.insert(slot, before);
                    return invalid(
                        "a clipping layer needs a non-clipping layer below it in its group",
                    );
                }
                d.slots.insert((skeleton, slot));
                Command::RestoreSlot {
                    skeleton,
                    id: slot,
                    slot: Some(before),
                }
            }

            // ---- layer tree ----
            Command::MoveLayerNode {
                skeleton,
                node,
                parent,
                index,
            } => {
                let sk = self.sk_mut(skeleton)?;
                let Some((old_parent, old_index)) = find_node(sk, node) else {
                    return not_found(format!("layer node {node:?}"));
                };
                if let Some(p) = parent {
                    if !sk.layer_groups.contains_key(&p) {
                        return not_found(format!("layer group {p}"));
                    }
                    if let LayerNode::Group(g) = node {
                        if group_contains(sk, g, p) {
                            return invalid("a group cannot be moved inside itself");
                        }
                    }
                }
                let before = restore_layers(skeleton, sk);
                let bad_before = sk.invalid_clip_slots();
                list_mut(sk, old_parent).remove(old_index);
                let list = list_mut(sk, parent);
                let at = (index as usize).min(list.len());
                list.insert(at, node);
                if gained_invalid_clip(sk, &bad_before) {
                    put_back_layers(sk, before);
                    return invalid("the move leaves a clipping layer without a base");
                }
                match node {
                    LayerNode::Layer(s) => {
                        d.slots.insert((skeleton, s));
                    }
                    LayerNode::Group(g) => {
                        d.layer_groups.insert((skeleton, g));
                    }
                }
                dirty_parent(&mut d, skeleton, parent);
                dirty_parent(&mut d, skeleton, old_parent);
                d.structure_changed = true;
                before
            }
            Command::AddLayerGroup {
                skeleton,
                id,
                name,
                parent,
                index,
            } => {
                let sk = self.sk(skeleton)?;
                if self
                    .skeletons
                    .values()
                    .any(|s| s.layer_groups.contains_key(&id))
                {
                    return Err(CommandError::AlreadyExists(format!("layer group {id}")));
                }
                if let Some(p) = parent {
                    if !sk.layer_groups.contains_key(&p) {
                        return not_found(format!("layer group {p}"));
                    }
                }
                let sk = self.sk_mut(skeleton)?;
                let before = restore_layers(skeleton, sk);
                let bad_before = sk.invalid_clip_slots();
                sk.layer_groups.insert(
                    id,
                    LayerGroup {
                        name,
                        opacity: 1.0,
                        children: Vec::new(),
                    },
                );
                let list = list_mut(sk, parent);
                let at = (index as usize).min(list.len());
                list.insert(at, LayerNode::Group(id));
                if gained_invalid_clip(sk, &bad_before) {
                    sk.layer_groups.remove(&id);
                    put_back_layers(sk, before);
                    return invalid("the group would leave a clipping layer without a base");
                }
                d.layer_groups.insert((skeleton, id));
                dirty_parent(&mut d, skeleton, parent);
                d.structure_changed = true;
                before
            }
            Command::RemoveLayerGroup { skeleton, group } => {
                let sk = self.sk(skeleton)?;
                let Some(g) = sk.layer_groups.get(&group) else {
                    return not_found(format!("layer group {group}"));
                };
                if !g.children.is_empty() {
                    return Err(CommandError::StillReferenced(format!(
                        "layer group {group} is not empty"
                    )));
                }
                let Some((parent, index)) = find_node(sk, LayerNode::Group(group)) else {
                    return invalid(format!("group {group} is missing from the layer tree"));
                };
                let sk = self.sk_mut(skeleton)?;
                let before = restore_layers(skeleton, sk);
                let bad_before = sk.invalid_clip_slots();
                list_mut(sk, parent).remove(index);
                let old_group = sk.layer_groups.remove(&group).expect("checked");
                if gained_invalid_clip(sk, &bad_before) {
                    sk.layer_groups.insert(group, old_group);
                    put_back_layers(sk, before);
                    return invalid("removing the group leaves a clipping layer without a base");
                }
                d.layer_groups.insert((skeleton, group));
                dirty_parent(&mut d, skeleton, parent);
                d.structure_changed = true;
                before
            }
            Command::SetLayerGroup {
                skeleton,
                group,
                name,
                opacity,
            } => {
                fin(opacity, "group opacity")?;
                let sk = self.sk_mut(skeleton)?;
                let before = restore_layers(skeleton, sk);
                let g = sk
                    .layer_groups
                    .get_mut(&group)
                    .ok_or_else(|| CommandError::NotFound(format!("layer group {group}")))?;
                g.name = name;
                g.opacity = opacity;
                d.layer_groups.insert((skeleton, group));
                before
            }

            // ---- skins ----
            Command::AddSkin { skeleton, id, skin } => {
                let sk = self.sk(skeleton)?;
                if self.skeletons.values().any(|s| s.skins.contains_key(&id)) {
                    return Err(CommandError::AlreadyExists(format!("skin {id}")));
                }
                let mut skin = skin;
                for ((slot, _), a) in skin.attachments.iter_mut() {
                    if !sk.slots.contains_key(slot) {
                        return not_found(format!("slot {slot}"));
                    }
                    if let Some(m) = attachment_problem(a) {
                        return Err(problem_err(m));
                    }
                    self.check_assets_exist(a)?;
                    *a = self.check_mesh_payload(sk, *slot, a.clone())?;
                }
                self.sk_mut(skeleton)?.skins.insert(id, skin);
                d.skins.insert((skeleton, id));
                d.structure_changed = true;
                Command::RestoreSkin {
                    skeleton,
                    id,
                    skin: None,
                }
            }
            Command::RemoveSkin { skeleton, skin } => {
                let sk = self.sk(skeleton)?;
                if skin == sk.default_skin {
                    return invalid("the default skin cannot be removed");
                }
                let Some(s) = sk.skins.get(&skin) else {
                    return not_found(format!("skin {skin}"));
                };
                for ((slot, att), a) in &s.attachments {
                    self.check_cels_unkeyed(skeleton, skin, *slot, *att, Some(a), None)?;
                    self.check_deform_compat(skeleton, skin, *slot, *att, None)?;
                }
                let old = self.sk_mut(skeleton)?.skins.remove(&skin).expect("checked");
                d.skins.insert((skeleton, skin));
                d.structure_changed = true;
                Command::RestoreSkin {
                    skeleton,
                    id: skin,
                    skin: Some(old),
                }
            }
            Command::SetAttachment {
                skeleton,
                skin,
                slot,
                attachment,
                payload,
            } => {
                let sk = self.sk(skeleton)?;
                let Some(s) = sk.skins.get(&skin) else {
                    return not_found(format!("skin {skin}"));
                };
                if !sk.slots.contains_key(&slot) {
                    return not_found(format!("slot {slot}"));
                }
                let payload = match payload {
                    Some(p) => {
                        if let Some(m) = attachment_problem(&p) {
                            return Err(problem_err(m));
                        }
                        self.check_assets_exist(&p)?;
                        Some(self.check_mesh_payload(sk, slot, p)?)
                    }
                    None => None,
                };
                let old = s.attachments.get(&(slot, attachment));
                self.check_cels_unkeyed(skeleton, skin, slot, attachment, old, payload.as_ref())?;
                self.check_deform_compat(skeleton, skin, slot, attachment, payload.as_ref())?;
                let sk = self.sk_mut(skeleton)?;
                let atts = &mut sk.skins.get_mut(&skin).expect("checked").attachments;
                let old = match payload {
                    Some(p) => atts.insert((slot, attachment), p),
                    None => atts.remove(&(slot, attachment)),
                };
                d.skins.insert((skeleton, skin));
                d.slots.insert((skeleton, slot));
                Command::RestoreAttachment {
                    skeleton,
                    skin,
                    slot,
                    attachment,
                    payload: old,
                }
            }
            Command::SetWeights {
                skeleton,
                skin,
                slot,
                attachment,
                changes,
            } => {
                let sk = self.sk(skeleton)?;
                let Some(s) = sk.skins.get(&skin) else {
                    return not_found(format!("skin {skin}"));
                };
                let old_payload = s.attachments.get(&(slot, attachment)).cloned();
                let Some(Attachment::Mesh {
                    vertices,
                    weights,
                    bind,
                    ..
                }) = &old_payload
                else {
                    return not_found(format!("mesh attachment {attachment} of slot {slot}"));
                };
                // Later entries for the same vertex win.
                let mut norm: BTreeMap<u32, VertexWeights> = BTreeMap::new();
                for (v, w) in changes {
                    if v as usize >= vertices.len() {
                        return invalid(format!("vertex {v} is out of range"));
                    }
                    if w.0.iter().any(|(_, x)| !x.is_finite()) {
                        return Err(CommandError::NonFinite("vertex weight".into()));
                    }
                    if w.0.iter().any(|(_, x)| *x < 0.0) {
                        return invalid("negative vertex weight");
                    }
                    for b in w.bones() {
                        if !sk.bones.contains_key(&b) {
                            return not_found(format!("bone {b}"));
                        }
                        if !bind
                            .as_ref()
                            .is_some_and(|x| x.inverse_binds.contains_key(&b))
                        {
                            return invalid(format!(
                                "mesh has no inverse bind matrix for bone {b}; set its bind pose first"
                            ));
                        }
                    }
                    norm.insert(v, w.normalized());
                }
                let was_weighted = !weights.is_empty();
                let prev: Vec<(u32, VertexWeights)> = norm
                    .keys()
                    .map(|v| {
                        let w = weights.get(*v as usize).cloned().unwrap_or_default();
                        (*v, w)
                    })
                    .collect();
                // An empty change set touches nothing, weighted or not.
                let exact =
                    (was_weighted || prev.is_empty()) && prev.iter().all(|(_, w)| w.is_canonical());
                let sk = self.sk_mut(skeleton)?;
                let Some(Attachment::Mesh {
                    vertices, weights, ..
                }) = sk
                    .skins
                    .get_mut(&skin)
                    .expect("checked")
                    .attachments
                    .get_mut(&(slot, attachment))
                else {
                    unreachable!("checked")
                };
                if weights.is_empty() && !norm.is_empty() {
                    *weights = vec![VertexWeights::default(); vertices.len()];
                }
                for (v, w) in norm {
                    weights[v as usize] = w;
                }
                d.skins.insert((skeleton, skin));
                d.slots.insert((skeleton, slot));
                if exact {
                    Command::SetWeights {
                        skeleton,
                        skin,
                        slot,
                        attachment,
                        changes: prev,
                    }
                } else {
                    // Became weighted, or the previous weights were not canonical: restore the
                    // whole payload so the undo is exact.
                    Command::RestoreAttachment {
                        skeleton,
                        skin,
                        slot,
                        attachment,
                        payload: old_payload,
                    }
                }
            }
            Command::SetMeshBind {
                skeleton,
                skin,
                slot,
                attachment,
                bind,
            } => {
                let sk = self.sk(skeleton)?;
                let Some(s) = sk.skins.get(&skin) else {
                    return not_found(format!("skin {skin}"));
                };
                let old_payload = s.attachments.get(&(slot, attachment)).cloned();
                let Some(Attachment::Mesh { weights, .. }) = &old_payload else {
                    return not_found(format!("mesh attachment {attachment} of slot {slot}"));
                };
                if let Some(b) = &bind {
                    let finite = super::validate::bind_finite(b);
                    if !finite {
                        return Err(CommandError::NonFinite("mesh bind pose".into()));
                    }
                    if let Some(m) = b.inverse_binds.keys().find(|k| !sk.bones.contains_key(k)) {
                        return not_found(format!("bone {m}"));
                    }
                }
                for w in weights {
                    for b in w.bones() {
                        if !bind
                            .as_ref()
                            .is_some_and(|x| x.inverse_binds.contains_key(&b))
                        {
                            return invalid(format!(
                                "weighted bone {b} would have no inverse bind matrix"
                            ));
                        }
                    }
                }
                let sk = self.sk_mut(skeleton)?;
                let Some(Attachment::Mesh {
                    bind: slot_bind, ..
                }) = sk
                    .skins
                    .get_mut(&skin)
                    .expect("checked")
                    .attachments
                    .get_mut(&(slot, attachment))
                else {
                    unreachable!("checked")
                };
                *slot_bind = bind;
                d.skins.insert((skeleton, skin));
                d.slots.insert((skeleton, slot));
                Command::RestoreAttachment {
                    skeleton,
                    skin,
                    slot,
                    attachment,
                    payload: old_payload,
                }
            }
            Command::SetCel {
                skeleton,
                skin,
                slot,
                attachment,
                cel,
                payload,
            } => {
                let sk = self.sk(skeleton)?;
                let Some(s) = sk.skins.get(&skin) else {
                    return not_found(format!("skin {skin}"));
                };
                match s.attachments.get(&(slot, attachment)) {
                    None => return not_found(format!("attachment {attachment} of slot {slot}")),
                    Some(Attachment::Sequence { cels, .. }) => match &payload {
                        Some(c) => {
                            if !c.offset.is_finite() {
                                return Err(CommandError::NonFinite("cel offset".into()));
                            }
                            if let CelSource::Asset { asset, .. } = &c.source {
                                if !self.assets.contains_key(asset) {
                                    return not_found(format!("asset {asset}"));
                                }
                            }
                        }
                        None => {
                            if !cels.contains_key(&cel) {
                                return not_found(format!("cel {cel}"));
                            }
                            let elsewhere = sk.skins.iter().any(|(sid, o)| {
                                *sid != skin
                                    && matches!(o.attachments.get(&(slot, attachment)), Some(Attachment::Sequence { cels, .. }) if cels.contains_key(&cel))
                            });
                            if !elsewhere
                                && self.keyed_cels(skeleton, slot, attachment).contains(&cel)
                            {
                                return Err(CommandError::StillReferenced(format!(
                                    "cel {cel} is keyed by a cel track"
                                )));
                            }
                        }
                    },
                    Some(_) => return invalid("attachment is not a Sequence"),
                }
                let sk = self.sk_mut(skeleton)?;
                let Some(Attachment::Sequence { cels, .. }) = sk
                    .skins
                    .get_mut(&skin)
                    .expect("checked")
                    .attachments
                    .get_mut(&(slot, attachment))
                else {
                    unreachable!("checked")
                };
                let old = match payload {
                    Some(c) => cels.insert(cel, c),
                    None => cels.remove(&cel),
                };
                d.skins.insert((skeleton, skin));
                d.slots.insert((skeleton, slot));
                Command::RestoreCel {
                    skeleton,
                    skin,
                    slot,
                    attachment,
                    cel,
                    payload: old,
                }
            }

            // ---- constraints ----
            Command::AddConstraint {
                skeleton,
                id,
                constraint,
            } => {
                let sk = self.sk(skeleton)?;
                if self
                    .skeletons
                    .values()
                    .any(|s| s.constraints.contains_key(&id))
                {
                    return Err(CommandError::AlreadyExists(format!("constraint {id}")));
                }
                if let Some(m) = constraint_problem(sk, &constraint) {
                    return Err(problem_err(m));
                }
                let sk = self.sk_mut(skeleton)?;
                let old_order = sk.constraint_order.clone();
                sk.constraints.insert(id, constraint);
                sk.constraint_order.push(id);
                d.constraints.insert((skeleton, id));
                d.structure_changed = true;
                Command::Transaction {
                    label: "Remove constraint".into(),
                    ops: vec![
                        Command::RestoreConstraint {
                            skeleton,
                            id,
                            constraint: None,
                        },
                        Command::RestoreConstraintOrder {
                            skeleton,
                            order: old_order,
                        },
                    ],
                }
            }
            Command::RemoveConstraint {
                skeleton,
                constraint,
            } => {
                let sk = self.sk(skeleton)?;
                if !sk.constraints.contains_key(&constraint) {
                    return not_found(format!("constraint {constraint}"));
                }
                if self
                    .clips_of(skeleton)
                    .any(|(_, c)| c.tracks.keys().any(|t| t.constraint() == Some(constraint)))
                {
                    return Err(CommandError::StillReferenced(format!(
                        "constraint {constraint} is targeted by a track"
                    )));
                }
                let sk = self.sk_mut(skeleton)?;
                let old_order = sk.constraint_order.clone();
                sk.constraint_order.retain(|c| *c != constraint);
                let old = sk.constraints.remove(&constraint).expect("checked");
                d.constraints.insert((skeleton, constraint));
                d.structure_changed = true;
                Command::Transaction {
                    label: "Restore constraint".into(),
                    ops: vec![
                        Command::RestoreConstraint {
                            skeleton,
                            id: constraint,
                            constraint: Some(old),
                        },
                        Command::RestoreConstraintOrder {
                            skeleton,
                            order: old_order,
                        },
                    ],
                }
            }
            Command::SetConstraint {
                skeleton,
                constraint,
                value,
            } => {
                let sk = self.sk(skeleton)?;
                if !sk.constraints.contains_key(&constraint) {
                    return not_found(format!("constraint {constraint}"));
                }
                if let Some(m) = constraint_problem(sk, &value) {
                    return Err(problem_err(m));
                }
                // A track must still make sense for the new kind (e.g. a transform channel
                // track on a constraint that became a FABRIK chain).
                if self.clips_of(skeleton).any(|(_, c)| {
                    c.tracks.keys().any(|t| match t {
                        TrackTarget::ConstraintMix(id, ch) => {
                            *id == constraint && !value.has_channel(*ch)
                        }
                        _ => false,
                    })
                }) {
                    return Err(CommandError::StillReferenced(format!(
                        "constraint {constraint} is keyed on a channel the new constraint lacks"
                    )));
                }
                let old = self
                    .sk_mut(skeleton)?
                    .constraints
                    .insert(constraint, value)
                    .expect("checked");
                d.constraints.insert((skeleton, constraint));
                Command::RestoreConstraint {
                    skeleton,
                    id: constraint,
                    constraint: Some(old),
                }
            }
            Command::SetConstraintOrder { skeleton, order } => {
                let sk = self.sk_mut(skeleton)?;
                let set: BTreeSet<_> = order.iter().copied().collect();
                if order.len() != sk.constraints.len()
                    || set.len() != order.len()
                    || !sk.constraints.keys().all(|c| set.contains(c))
                {
                    return invalid("constraint order must be a permutation of the constraints");
                }
                let old = std::mem::replace(&mut sk.constraint_order, order);
                d.skeletons.insert(skeleton);
                for c in sk.constraints.keys() {
                    d.constraints.insert((skeleton, *c));
                }
                Command::RestoreConstraintOrder {
                    skeleton,
                    order: old,
                }
            }

            // ---- bone masks ----
            Command::AddBoneMask { skeleton, id, mask } => {
                let sk = self.sk(skeleton)?;
                if self.skeletons.values().any(|s| s.masks.contains_key(&id)) {
                    return Err(CommandError::AlreadyExists(format!("bone mask {id}")));
                }
                check_mask(sk, None, &mask)?;
                self.sk_mut(skeleton)?.masks.insert(id, mask);
                d.skeletons.insert(skeleton);
                d.structure_changed = true;
                Command::RestoreBoneMask {
                    skeleton,
                    id,
                    mask: None,
                }
            }
            Command::RemoveBoneMask { skeleton, id } => {
                let sk = self.sk_mut(skeleton)?;
                let Some(old) = sk.masks.remove(&id) else {
                    return not_found(format!("bone mask {id}"));
                };
                d.skeletons.insert(skeleton);
                d.structure_changed = true;
                Command::RestoreBoneMask {
                    skeleton,
                    id,
                    mask: Some(old),
                }
            }
            Command::SetBoneMask { skeleton, id, mask } => {
                let sk = self.sk(skeleton)?;
                if !sk.masks.contains_key(&id) {
                    return not_found(format!("bone mask {id}"));
                }
                check_mask(sk, Some(id), &mask)?;
                let old = self
                    .sk_mut(skeleton)?
                    .masks
                    .insert(id, mask)
                    .expect("checked");
                d.skeletons.insert(skeleton);
                d.structure_changed = true;
                Command::RestoreBoneMask {
                    skeleton,
                    id,
                    mask: Some(old),
                }
            }
            Command::RestoreBoneMask { skeleton, id, mask } => {
                let sk = self.sk_mut(skeleton)?;
                let old = put(&mut sk.masks, id, mask);
                d.skeletons.insert(skeleton);
                d.structure_changed = true;
                Command::RestoreBoneMask {
                    skeleton,
                    id,
                    mask: old,
                }
            }

            // ---- bone collections ----
            Command::AddBoneCollection {
                skeleton,
                index,
                collection,
            } => {
                let sk = self.sk_mut(skeleton)?;
                check_collection_name(sk, None, &collection.name)?;
                if index as usize > sk.bone_collections.len() {
                    return invalid("bone collection index is past the end of the list");
                }
                let old = sk.bone_collections.clone();
                sk.bone_collections.insert(index as usize, collection);
                d.skeletons.insert(skeleton);
                d.structure_changed = true;
                Command::RestoreBoneCollections {
                    skeleton,
                    collections: old,
                }
            }
            Command::RemoveBoneCollection { skeleton, name } => {
                let sk = self.sk_mut(skeleton)?;
                let Some(pos) = sk.bone_collections.iter().position(|c| c.name == name) else {
                    return not_found(format!("bone collection {name:?}"));
                };
                if sk.bones.values().any(|b| b.collections.contains(&name)) {
                    return Err(CommandError::StillReferenced(format!(
                        "bone collection {name:?} has member bones"
                    )));
                }
                let old = sk.bone_collections.clone();
                sk.bone_collections.remove(pos);
                d.skeletons.insert(skeleton);
                d.structure_changed = true;
                Command::RestoreBoneCollections {
                    skeleton,
                    collections: old,
                }
            }
            Command::RenameBoneCollection {
                skeleton,
                name,
                new_name,
            } => {
                let sk = self.sk_mut(skeleton)?;
                let Some(pos) = sk.bone_collections.iter().position(|c| c.name == name) else {
                    return not_found(format!("bone collection {name:?}"));
                };
                check_collection_name(sk, Some(pos), &new_name)?;
                let old = sk.bone_collections.clone();
                sk.bone_collections[pos].name = new_name.clone();
                // Membership follows the name; the inverse puts every touched bone back.
                let mut ops = vec![Command::RestoreBoneCollections {
                    skeleton,
                    collections: old,
                }];
                for (id, b) in sk.bones.iter_mut() {
                    if b.collections.contains(&name) {
                        ops.push(Command::SetBoneCollections {
                            skeleton,
                            bone: *id,
                            collections: b.collections.clone(),
                        });
                        b.collections.remove(&name);
                        b.collections.insert(new_name.clone());
                        d.bones.insert((skeleton, *id));
                    }
                }
                d.skeletons.insert(skeleton);
                d.structure_changed = true;
                Command::Transaction {
                    label: "Rename bone collection".into(),
                    ops,
                }
            }
            Command::SetBoneCollectionVisible {
                skeleton,
                name,
                visible,
            } => {
                let sk = self.sk_mut(skeleton)?;
                let Some(c) = sk.bone_collections.iter_mut().find(|c| c.name == name) else {
                    return not_found(format!("bone collection {name:?}"));
                };
                let old = std::mem::replace(&mut c.visible, visible);
                d.skeletons.insert(skeleton);
                Command::SetBoneCollectionVisible {
                    skeleton,
                    name,
                    visible: old,
                }
            }
            Command::RestoreBoneCollections {
                skeleton,
                collections,
            } => {
                let sk = self.sk_mut(skeleton)?;
                let old = std::mem::replace(&mut sk.bone_collections, collections);
                d.skeletons.insert(skeleton);
                d.structure_changed = true;
                Command::RestoreBoneCollections {
                    skeleton,
                    collections: old,
                }
            }

            // ---- events ----
            Command::AddEvent { skeleton, id, def } => {
                let sk = self.sk(skeleton)?;
                if self.skeletons.values().any(|s| s.events.contains_key(&id)) {
                    return Err(CommandError::AlreadyExists(format!("event {id}")));
                }
                check_event_def(sk, None, &def)?;
                self.sk_mut(skeleton)?.events.insert(id, def);
                d.skeletons.insert(skeleton);
                d.structure_changed = true;
                Command::RestoreEvent {
                    skeleton,
                    id,
                    def: None,
                }
            }
            Command::RemoveEvent { skeleton, id } => {
                let sk = self.sk_mut(skeleton)?;
                let Some(old) = sk.events.remove(&id) else {
                    return not_found(format!("event {id}"));
                };
                d.skeletons.insert(skeleton);
                d.structure_changed = true;
                Command::RestoreEvent {
                    skeleton,
                    id,
                    def: Some(old),
                }
            }
            Command::SetEvent { skeleton, id, def } => {
                let sk = self.sk(skeleton)?;
                if !sk.events.contains_key(&id) {
                    return not_found(format!("event {id}"));
                }
                check_event_def(sk, Some(id), &def)?;
                let old = self
                    .sk_mut(skeleton)?
                    .events
                    .insert(id, def)
                    .expect("checked");
                d.skeletons.insert(skeleton);
                d.structure_changed = true;
                Command::RestoreEvent {
                    skeleton,
                    id,
                    def: Some(old),
                }
            }
            Command::RestoreEvent { skeleton, id, def } => {
                let sk = self.sk_mut(skeleton)?;
                let old = put(&mut sk.events, id, def);
                d.skeletons.insert(skeleton);
                d.structure_changed = true;
                Command::RestoreEvent {
                    skeleton,
                    id,
                    def: old,
                }
            }

            // ---- clips and keys ----
            Command::AddClip { id, clip } => {
                if self.clips.contains_key(&id) {
                    return Err(CommandError::AlreadyExists(format!("clip {id}")));
                }
                self.check_clip_tracks(&clip)?;
                self.clips.insert(id, clip);
                d.clips.insert(id);
                d.structure_changed = true;
                Command::RestoreClip { id, clip: None }
            }
            Command::RemoveClip { id } => {
                let clip = self
                    .clips
                    .remove(&id)
                    .ok_or_else(|| CommandError::NotFound(format!("clip {id}")))?;
                d.clips.insert(id);
                d.structure_changed = true;
                Command::RestoreClip {
                    id,
                    clip: Some(clip),
                }
            }
            Command::SetClipSettings {
                clip,
                name,
                duration,
                fps_hint,
                looping,
            } => {
                fin(fps_hint, "fps_hint")?;
                if duration < Ticks::ZERO {
                    return invalid("negative clip duration");
                }
                let c = self
                    .clips
                    .get_mut(&clip)
                    .ok_or_else(|| CommandError::NotFound(format!("clip {clip}")))?;
                let old_name = std::mem::replace(&mut c.name, name);
                let old_duration = std::mem::replace(&mut c.duration, duration);
                let old_fps = std::mem::replace(&mut c.fps_hint, fps_hint);
                let old_loop = std::mem::replace(&mut c.looping, looping);
                d.clips.insert(clip);
                Command::RestoreClipSettings {
                    clip,
                    name: old_name,
                    duration: old_duration,
                    fps_hint: old_fps,
                    looping: old_loop,
                }
            }
            Command::SetKeyframe { clip, target, key } => {
                let c = self
                    .clips
                    .get(&clip)
                    .ok_or_else(|| CommandError::NotFound(format!("clip {clip}")))?;
                if key.value_kind() != target.value_kind() {
                    return invalid(format!(
                        "key kind {:?} does not match target {target:?}",
                        key.value_kind()
                    ));
                }
                if !super::validate::key_finite(&key) {
                    return Err(CommandError::NonFinite("keyframe".into()));
                }
                if !super::validate::target_exists(self.sk(c.skeleton)?, &target) {
                    return not_found(format!("track target {target:?}"));
                }
                if let (TrackTarget::Deform(slot, att), KeyValue::Deform(k)) = (&target, &key) {
                    if let Some(m) = super::validate::deform_fit_problem(
                        self.sk(c.skeleton)?,
                        *slot,
                        *att,
                        std::iter::once(k.value.len()),
                    ) {
                        return invalid(m);
                    }
                }
                if let Some(t) = c.tracks.get(&target) {
                    if !super::validate::track_sorted_unique(t)
                        || t.value_kind() != key.value_kind()
                    {
                        return invalid("existing track is invalid; repair it first");
                    }
                }
                let time = key.time();
                let c = self.clips.get_mut(&clip).expect("checked");
                let inverse = match c.tracks.get_mut(&target) {
                    Some(track) => Command::RestoreKey {
                        clip,
                        target: target.clone(),
                        time,
                        key: track_upsert(track, key).expect("kind checked"),
                    },
                    None => {
                        c.tracks.insert(target.clone(), track_from_key(key));
                        Command::RestoreTrack {
                            clip,
                            target: target.clone(),
                            track: None,
                        }
                    }
                };
                d.clips.insert(clip);
                inverse
            }
            Command::RemoveKeyframe { clip, target, time } => {
                let c = self
                    .clips
                    .get_mut(&clip)
                    .ok_or_else(|| CommandError::NotFound(format!("clip {clip}")))?;
                let Some(track) = c.tracks.get_mut(&target) else {
                    return not_found(format!("track {target:?}"));
                };
                if !super::validate::track_sorted_unique(track) {
                    return invalid("existing track is invalid; repair it first");
                }
                let Some(old) = track_remove(track, time) else {
                    return not_found(format!("key at {}", time.0));
                };
                d.clips.insert(clip);
                if track.is_empty() {
                    c.tracks.remove(&target);
                    Command::RestoreTrack {
                        clip,
                        target,
                        track: Some(track_from_key(old)),
                    }
                } else {
                    Command::RestoreKey {
                        clip,
                        target,
                        time,
                        key: Some(old),
                    }
                }
            }
            Command::RemoveTrack { clip, target } => {
                let c = self
                    .clips
                    .get_mut(&clip)
                    .ok_or_else(|| CommandError::NotFound(format!("clip {clip}")))?;
                let old = c
                    .tracks
                    .remove(&target)
                    .ok_or_else(|| CommandError::NotFound(format!("track {target:?}")))?;
                d.clips.insert(clip);
                Command::RestoreTrack {
                    clip,
                    target,
                    track: Some(old),
                }
            }
            Command::SetTrack {
                clip,
                target,
                track,
            } => {
                let c = self
                    .clips
                    .get(&clip)
                    .ok_or_else(|| CommandError::NotFound(format!("clip {clip}")))?;
                self.check_track(self.sk(c.skeleton)?, &target, &track)?;
                let c = self.clips.get_mut(&clip).expect("checked");
                let old = c.tracks.insert(target.clone(), track);
                d.clips.insert(clip);
                Command::RestoreTrack {
                    clip,
                    target,
                    track: old,
                }
            }
            Command::RestoreTrack {
                clip,
                target,
                track,
            } => {
                let c = self
                    .clips
                    .get_mut(&clip)
                    .ok_or_else(|| CommandError::NotFound(format!("clip {clip}")))?;
                let old = match track {
                    Some(t) => c.tracks.insert(target.clone(), t),
                    None => c.tracks.remove(&target),
                };
                d.clips.insert(clip);
                Command::RestoreTrack {
                    clip,
                    target,
                    track: old,
                }
            }

            // ---- raster ----
            Command::SetImage { image, payload } => match payload {
                Some(img) => {
                    if img.tiles.values().any(|t| !t.is_valid()) {
                        return invalid("tile has the wrong size");
                    }
                    let old = self.images.insert(image, img);
                    d.images.insert(image);
                    d.structure_changed = old.is_none();
                    Command::RestoreImage {
                        image,
                        payload: old,
                    }
                }
                None => {
                    if !self.images.contains_key(&image) {
                        return not_found(format!("image {image}"));
                    }
                    let used = self.skeletons.values().any(|s| {
                        s.skins.values().any(|k| {
                            k.attachments.values().any(|a| {
                                matches!(a, Attachment::Sequence { cels, .. }
                                    if cels.values().any(|c| c.source == CelSource::Raster(image)))
                            })
                        })
                    });
                    if used {
                        return Err(CommandError::StillReferenced(format!(
                            "image {image} is used by a raster cel"
                        )));
                    }
                    let old = self.images.remove(&image);
                    d.images.insert(image);
                    d.structure_changed = true;
                    Command::RestoreImage {
                        image,
                        payload: old,
                    }
                }
            },
            Command::SetTiles { image, tiles } => {
                let img = self
                    .images
                    .get_mut(&image)
                    .ok_or_else(|| CommandError::NotFound(format!("image {image}")))?;
                if tiles
                    .iter()
                    .any(|(_, t)| t.as_ref().is_some_and(|t| !t.is_valid()))
                {
                    return invalid("tile has the wrong size");
                }
                let coords: BTreeSet<TileCoord> = tiles.iter().map(|(c, _)| *c).collect();
                let prev: Vec<(TileCoord, Option<TileData>)> = coords
                    .into_iter()
                    .map(|c| (c, img.tiles.get(&c).cloned()))
                    .collect();
                for (c, t) in tiles {
                    match t {
                        Some(t) => {
                            img.tiles.insert(c, t);
                        }
                        None => {
                            img.tiles.remove(&c);
                        }
                    }
                }
                d.images.insert(image);
                Command::RestoreTiles { image, tiles: prev }
            }

            // ---- raw restores ----
            Command::RestoreLayerTree {
                skeleton,
                layers,
                groups,
            } => {
                let sk = self.sk_mut(skeleton)?;
                if groups.len() != sk.layer_groups.len()
                    || !groups.keys().all(|g| sk.layer_groups.contains_key(g))
                {
                    return invalid("RestoreLayerTree must list exactly the existing groups");
                }
                let old_layers = std::mem::replace(&mut sk.layers, layers);
                let mut old_groups = std::collections::BTreeMap::new();
                for (g, children) in groups {
                    let grp = sk.layer_groups.get_mut(&g).expect("checked");
                    old_groups.insert(g, std::mem::replace(&mut grp.children, children));
                    d.layer_groups.insert((skeleton, g));
                }
                for s in sk.slots.keys() {
                    d.slots.insert((skeleton, *s));
                }
                d.structure_changed = true;
                Command::RestoreLayerTree {
                    skeleton,
                    layers: old_layers,
                    groups: old_groups,
                }
            }
            Command::RestoreProjectSettings { settings } => {
                let old = std::mem::replace(&mut self.settings, settings);
                d.settings = true;
                Command::RestoreProjectSettings { settings: old }
            }
            Command::RestoreAsset { id, asset } => {
                let old = put(&mut self.assets, id, asset);
                d.assets.insert(id);
                d.structure_changed = true;
                Command::RestoreAsset { id, asset: old }
            }
            Command::RestoreSkeleton { id, skeleton } => {
                let old = put(&mut self.skeletons, id, skeleton);
                d.skeletons.insert(id);
                d.structure_changed = true;
                Command::RestoreSkeleton { id, skeleton: old }
            }
            Command::RestoreSkeletonSettings {
                skeleton,
                name,
                pixels_per_unit,
            } => {
                let sk = self.sk_mut(skeleton)?;
                let old_name = std::mem::replace(&mut sk.name, name);
                let old_ppu = std::mem::replace(&mut sk.pixels_per_unit, pixels_per_unit);
                d.skeletons.insert(skeleton);
                Command::RestoreSkeletonSettings {
                    skeleton,
                    name: old_name,
                    pixels_per_unit: old_ppu,
                }
            }
            Command::RestoreBone { skeleton, id, bone } => {
                let sk = self.sk_mut(skeleton)?;
                let old = put(&mut sk.bones, id, bone);
                d.bones.insert((skeleton, id));
                d.structure_changed = true;
                Command::RestoreBone {
                    skeleton,
                    id,
                    bone: old,
                }
            }
            Command::RestoreSlot { skeleton, id, slot } => {
                let sk = self.sk_mut(skeleton)?;
                let old = put(&mut sk.slots, id, slot);
                d.slots.insert((skeleton, id));
                d.structure_changed = true;
                Command::RestoreSlot {
                    skeleton,
                    id,
                    slot: old,
                }
            }
            Command::RestoreLayers {
                skeleton,
                layers,
                groups,
            } => {
                let sk = self.sk_mut(skeleton)?;
                for g in sk.layer_groups.keys().chain(groups.keys()) {
                    d.layer_groups.insert((skeleton, *g));
                }
                let old_layers = std::mem::replace(&mut sk.layers, layers);
                let old_groups = std::mem::replace(&mut sk.layer_groups, groups);
                for s in sk.slots.keys() {
                    d.slots.insert((skeleton, *s));
                }
                d.structure_changed = true;
                Command::RestoreLayers {
                    skeleton,
                    layers: old_layers,
                    groups: old_groups,
                }
            }
            Command::RestoreSkin { skeleton, id, skin } => {
                let sk = self.sk_mut(skeleton)?;
                let old = put(&mut sk.skins, id, skin);
                d.skins.insert((skeleton, id));
                d.structure_changed = true;
                Command::RestoreSkin {
                    skeleton,
                    id,
                    skin: old,
                }
            }
            Command::RestoreAttachment {
                skeleton,
                skin,
                slot,
                attachment,
                payload,
            } => {
                let s = self
                    .sk_mut(skeleton)?
                    .skins
                    .get_mut(&skin)
                    .ok_or_else(|| CommandError::NotFound(format!("skin {skin}")))?;
                let old = put(&mut s.attachments, (slot, attachment), payload);
                d.skins.insert((skeleton, skin));
                d.slots.insert((skeleton, slot));
                Command::RestoreAttachment {
                    skeleton,
                    skin,
                    slot,
                    attachment,
                    payload: old,
                }
            }
            Command::RestoreCel {
                skeleton,
                skin,
                slot,
                attachment,
                cel,
                payload,
            } => {
                let s = self
                    .sk_mut(skeleton)?
                    .skins
                    .get_mut(&skin)
                    .ok_or_else(|| CommandError::NotFound(format!("skin {skin}")))?;
                let Some(Attachment::Sequence { cels, .. }) =
                    s.attachments.get_mut(&(slot, attachment))
                else {
                    return not_found(format!("sequence attachment {attachment} of slot {slot}"));
                };
                let old = put(cels, cel, payload);
                d.skins.insert((skeleton, skin));
                d.slots.insert((skeleton, slot));
                Command::RestoreCel {
                    skeleton,
                    skin,
                    slot,
                    attachment,
                    cel,
                    payload: old,
                }
            }
            Command::RestoreConstraint {
                skeleton,
                id,
                constraint,
            } => {
                let sk = self.sk_mut(skeleton)?;
                let old = put(&mut sk.constraints, id, constraint);
                d.constraints.insert((skeleton, id));
                d.structure_changed = true;
                Command::RestoreConstraint {
                    skeleton,
                    id,
                    constraint: old,
                }
            }
            Command::RestoreClip { id, clip } => {
                let old = put(&mut self.clips, id, clip);
                d.clips.insert(id);
                d.structure_changed = true;
                Command::RestoreClip { id, clip: old }
            }
            Command::RestoreClipSettings {
                clip,
                name,
                duration,
                fps_hint,
                looping,
            } => {
                let c = self
                    .clips
                    .get_mut(&clip)
                    .ok_or_else(|| CommandError::NotFound(format!("clip {clip}")))?;
                let old_name = std::mem::replace(&mut c.name, name);
                let old_duration = std::mem::replace(&mut c.duration, duration);
                let old_fps = std::mem::replace(&mut c.fps_hint, fps_hint);
                let old_loop = std::mem::replace(&mut c.looping, looping);
                d.clips.insert(clip);
                Command::RestoreClipSettings {
                    clip,
                    name: old_name,
                    duration: old_duration,
                    fps_hint: old_fps,
                    looping: old_loop,
                }
            }
            Command::RestoreKey {
                clip,
                target,
                time,
                key,
            } => {
                let c = self
                    .clips
                    .get_mut(&clip)
                    .ok_or_else(|| CommandError::NotFound(format!("clip {clip}")))?;
                d.clips.insert(clip);
                match (c.tracks.get_mut(&target), key) {
                    (Some(track), Some(k)) => match track_upsert(track, k) {
                        Ok(old) => Command::RestoreKey {
                            clip,
                            target,
                            time,
                            key: old,
                        },
                        Err(()) => return invalid("key kind does not match the track"),
                    },
                    (Some(track), None) => Command::RestoreKey {
                        clip,
                        target,
                        time,
                        key: track_remove(track, time),
                    },
                    (None, Some(k)) => {
                        c.tracks.insert(target.clone(), track_from_key(k));
                        Command::RestoreTrack {
                            clip,
                            target,
                            track: None,
                        }
                    }
                    (None, None) => return not_found(format!("track {target:?}")),
                }
            }
            Command::RestoreImage { image, payload } => {
                let old = put(&mut self.images, image, payload);
                d.images.insert(image);
                d.structure_changed = true;
                Command::RestoreImage {
                    image,
                    payload: old,
                }
            }
            Command::RestoreTiles { image, tiles } => {
                let img = self
                    .images
                    .get_mut(&image)
                    .ok_or_else(|| CommandError::NotFound(format!("image {image}")))?;
                let coords: BTreeSet<TileCoord> = tiles.iter().map(|(c, _)| *c).collect();
                let prev = coords
                    .into_iter()
                    .map(|c| (c, img.tiles.get(&c).cloned()))
                    .collect();
                for (c, t) in tiles {
                    put(&mut img.tiles, c, t);
                }
                d.images.insert(image);
                Command::RestoreTiles { image, tiles: prev }
            }
            Command::RestoreConstraintOrder { skeleton, order } => {
                let sk = self.sk_mut(skeleton)?;
                let old = std::mem::replace(&mut sk.constraint_order, order);
                d.skeletons.insert(skeleton);
                Command::RestoreConstraintOrder {
                    skeleton,
                    order: old,
                }
            }
        };
        Ok(AppliedCommand { inverse, dirty: d })
    }
}
