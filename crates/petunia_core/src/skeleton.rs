//! Skeleton, bones, slots, skins, attachments, cels and constraints.
//! See design doc section 5.

use std::collections::{BTreeMap, BTreeSet};

use glam::{Affine2, Vec2};
use serde::{Deserialize, Serialize};

use crate::id::*;
pub use crate::math::{InheritMode, LocalTransform, SkeletonKind, Transform2D};
use crate::math::{WorldBonePose, affine2_of, compose_root, compose_world};

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Skeleton {
    pub name: String,
    /// Fixed at creation.
    pub kind: SkeletonKind,
    /// Export/runtime scale only. Stored data stays in art pixels (2D) or meters (3D).
    pub pixels_per_unit: f32,
    pub root_bone: BoneId,
    pub bones: BTreeMap<BoneId, Bone>,
    pub slots: BTreeMap<SlotId, Slot>,
    /// Layer tree, back to front. Every slot appears in it exactly once.
    /// The setup draw order is this tree flattened depth-first.
    pub layers: Vec<LayerNode>,
    #[serde(default)]
    pub layer_groups: BTreeMap<LayerGroupId, LayerGroup>,
    pub skins: BTreeMap<SkinId, Skin>,
    pub default_skin: SkinId,
    pub constraints: BTreeMap<ConstraintId, Constraint>,
    /// Explicit evaluation order for constraints and IK.
    pub constraint_order: Vec<ConstraintId>,
    /// Named event definitions with default payloads (P2). An `EventKey` fires by name and
    /// carries its own payload; the definition is the default the editor offers.
    #[serde(default)]
    pub events: BTreeMap<EventId, EventDef>,
}

/// Default payload of a named event (`Skeleton::events`).
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct EventDef {
    pub name: String,
    #[serde(default)]
    pub int: i32,
    #[serde(default)]
    pub float: f32,
    #[serde(default)]
    pub string: String,
}

impl EventDef {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }
}

impl Skeleton {
    /// A new 2D skeleton with a root bone at the origin and an empty default skin.
    pub fn new_2d(name: impl Into<String>, root_bone: BoneId, default_skin: SkinId) -> Self {
        let mut bones = BTreeMap::new();
        bones.insert(
            root_bone,
            Bone::new_2d("root", None, Transform2D::IDENTITY, 0.0),
        );
        let mut skins = BTreeMap::new();
        skins.insert(
            default_skin,
            Skin {
                name: "default".into(),
                attachments: BTreeMap::new(),
            },
        );
        Self {
            name: name.into(),
            kind: SkeletonKind::D2,
            pixels_per_unit: 1.0,
            root_bone,
            bones,
            slots: BTreeMap::new(),
            layers: Vec::new(),
            layer_groups: BTreeMap::new(),
            skins,
            default_skin,
            constraints: BTreeMap::new(),
            constraint_order: Vec::new(),
            events: BTreeMap::new(),
        }
    }

    /// World poses of every bone in the setup (rest) pose, with unit skeleton scale.
    /// Bones on a broken parent chain (cycle, missing parent) are left out.
    pub fn rest_world_poses(&self) -> BTreeMap<BoneId, WorldBonePose> {
        fn go(
            sk: &Skeleton,
            id: BoneId,
            depth: usize,
            memo: &mut BTreeMap<BoneId, WorldBonePose>,
        ) -> Option<WorldBonePose> {
            if let Some(w) = memo.get(&id) {
                return Some(*w);
            }
            if depth > sk.bones.len() {
                return None;
            }
            let b = sk.bones.get(&id)?;
            let LocalTransform::D2(rest) = &b.rest;
            let w = match b.parent {
                None => compose_root(rest, Vec2::ONE),
                Some(p) => {
                    let parent = go(sk, p, depth + 1, memo)?;
                    compose_world(&parent, rest, b.inherit_mode, Vec2::ONE)
                }
            };
            memo.insert(id, w);
            Some(w)
        }
        let mut memo = BTreeMap::new();
        for id in self.bones.keys() {
            go(self, *id, 0, &mut memo);
        }
        memo
    }

    /// A bind pose captured from the current rest pose: the slot bone's world matrix and the
    /// inverse world matrix of every bone in `bones` (bones unknown to the skeleton are skipped).
    pub fn bind_at_rest(
        &self,
        slot_bone: BoneId,
        bones: impl IntoIterator<Item = BoneId>,
    ) -> MeshBind {
        let world = self.rest_world_poses();
        let at = |b: &BoneId| world.get(b).map(|w| affine2_of(&w.affine));
        MeshBind {
            slot_bone_world: at(&slot_bone).unwrap_or(Affine2::IDENTITY),
            inverse_binds: bones
                .into_iter()
                .filter_map(|b| at(&b).map(|m| (b, m.inverse())))
                .collect(),
        }
    }

    /// For every clipping slot, the slot it clips to: the nearest non-clipping layer below it
    /// in the same group. Slots without a base (an invalid state) are left out.
    pub fn clip_bases(&self) -> BTreeMap<SlotId, SlotId> {
        fn scan(
            nodes: &[LayerNode],
            sk: &Skeleton,
            out: &mut BTreeMap<SlotId, SlotId>,
            depth: usize,
        ) {
            if depth > sk.layer_groups.len() + 1 {
                return;
            }
            let mut base: Option<SlotId> = None;
            for n in nodes {
                match n {
                    LayerNode::Layer(s) => match sk.slots.get(s) {
                        Some(slot) if slot.clip_to_below => {
                            if let Some(b) = base {
                                out.insert(*s, b);
                            }
                        }
                        _ => base = Some(*s),
                    },
                    LayerNode::Group(g) => {
                        // A group breaks the clip chain: a layer above it has no base.
                        base = None;
                        if let Some(grp) = sk.layer_groups.get(g) {
                            scan(&grp.children, sk, out, depth + 1);
                        }
                    }
                }
            }
        }
        let mut out = BTreeMap::new();
        scan(&self.layers, self, &mut out, 0);
        out
    }

    /// Slots whose `clip_to_below` has no base: no non-clipping layer below them in their
    /// group (design doc invariant 10). Layers only; nested groups are not layers.
    pub fn invalid_clip_slots(&self) -> Vec<SlotId> {
        self.scan_clip_flags(false)
    }

    /// The slots whose flag to clear to make every clip flag valid, changing as few as possible:
    /// clearing the bottom-most invalid layer turns it into the base of the clipping layers above.
    pub fn clip_flags_to_clear(&self) -> Vec<SlotId> {
        self.scan_clip_flags(true)
    }

    fn scan_clip_flags(&self, repair: bool) -> Vec<SlotId> {
        fn scan(
            nodes: &[LayerNode],
            sk: &Skeleton,
            repair: bool,
            out: &mut Vec<SlotId>,
            depth: usize,
        ) {
            if depth > sk.layer_groups.len() + 1 {
                return;
            }
            let mut has_base = false;
            for n in nodes {
                match n {
                    LayerNode::Layer(s) => match sk.slots.get(s) {
                        Some(slot) if slot.clip_to_below => {
                            if !has_base {
                                out.push(*s);
                                // Once cleared, it is the base of the layers above it.
                                has_base = repair;
                            }
                        }
                        _ => has_base = true,
                    },
                    LayerNode::Group(g) => {
                        // A group breaks the clip chain: a layer above it has no base.
                        has_base = false;
                        if let Some(grp) = sk.layer_groups.get(g) {
                            scan(&grp.children, sk, repair, out, depth + 1);
                        }
                    }
                }
            }
        }
        let mut out = Vec::new();
        scan(&self.layers, self, repair, &mut out, 0);
        out
    }

    /// Children of `bone`, derived from `parent` and ordered by name then ID.
    pub fn children(&self, bone: BoneId) -> Vec<BoneId> {
        let mut c: Vec<(&str, BoneId)> = self
            .bones
            .iter()
            .filter(|(_, b)| b.parent == Some(bone))
            .map(|(id, b)| (b.name.as_str(), *id))
            .collect();
        c.sort();
        c.into_iter().map(|(_, id)| id).collect()
    }

    /// True if `bone` is `ancestor` or a descendant of it. Cycle-safe.
    pub fn is_descendant_or_self(&self, bone: BoneId, ancestor: BoneId) -> bool {
        let mut cur = Some(bone);
        let mut steps = 0usize;
        while let Some(b) = cur {
            if b == ancestor {
                return true;
            }
            steps += 1;
            if steps > self.bones.len() {
                return false;
            }
            cur = self.bones.get(&b).and_then(|b| b.parent);
        }
        false
    }

    /// Setup draw order (back to front): the layer tree flattened depth-first.
    /// Cycle-safe: a group already visited is skipped.
    pub fn draw_order(&self) -> Vec<SlotId> {
        self.flatten_layers().into_iter().map(|(s, _)| s).collect()
    }

    /// Flattened layer tree with each slot's `group_alpha` (product of its groups' opacities).
    pub fn flatten_layers(&self) -> Vec<(SlotId, f32)> {
        fn walk(
            sk: &Skeleton,
            nodes: &[LayerNode],
            alpha: f32,
            seen: &mut BTreeSet<LayerGroupId>,
            out: &mut Vec<(SlotId, f32)>,
        ) {
            for n in nodes {
                match *n {
                    LayerNode::Layer(s) => out.push((s, alpha)),
                    LayerNode::Group(g) => {
                        if !seen.insert(g) {
                            continue;
                        }
                        if let Some(group) = sk.layer_groups.get(&g) {
                            walk(sk, &group.children, alpha * group.opacity, seen, out);
                        }
                    }
                }
            }
        }
        let mut out = Vec::with_capacity(self.slots.len());
        walk(self, &self.layers, 1.0, &mut BTreeSet::new(), &mut out);
        out
    }

    /// Children list of `parent` (`None` = top level).
    pub fn layer_children(&self, parent: Option<LayerGroupId>) -> Option<&Vec<LayerNode>> {
        match parent {
            None => Some(&self.layers),
            Some(g) => self.layer_groups.get(&g).map(|g| &g.children),
        }
    }

    /// Attachment payload for `(slot, attachment)` in `skin`, falling back to the default skin.
    pub fn attachment(
        &self,
        skin: SkinId,
        slot: SlotId,
        attachment: AttachmentId,
    ) -> Option<&Attachment> {
        self.skins
            .get(&skin)
            .and_then(|s| s.attachments.get(&(slot, attachment)))
            .or_else(|| {
                self.skins
                    .get(&self.default_skin)
                    .and_then(|s| s.attachments.get(&(slot, attachment)))
            })
    }
}

/// A node of the layer tree: a layer (slot) or a group.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
pub enum LayerNode {
    Layer(SlotId),
    Group(LayerGroupId),
}

/// Editor-side layer folder. Runtimes see only the flattened order and `group_alpha`.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct LayerGroup {
    pub name: String,
    /// Multiplies into every layer inside at render time. Not keyable yet.
    pub opacity: f32,
    /// Back to front.
    pub children: Vec<LayerNode>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Bone {
    pub name: String,
    pub parent: Option<BoneId>,
    /// Setup pose. Animation keys are relative to this.
    pub rest: LocalTransform,
    pub length: f32,
    #[serde(default)]
    pub inherit_mode: InheritMode,
    /// Shared meaning only. Visibility, lock, collapse and selection are per-user.
    #[serde(default)]
    pub editor_color: Option<[u8; 3]>,
    #[serde(default)]
    pub collections: BTreeSet<String>,
}

impl Bone {
    pub fn new_2d(
        name: impl Into<String>,
        parent: Option<BoneId>,
        rest: Transform2D,
        length: f32,
    ) -> Self {
        Self {
            name: name.into(),
            parent,
            rest: LocalTransform::D2(rest),
            length,
            inherit_mode: InheritMode::Normal,
            editor_color: None,
            collections: BTreeSet::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum BlendMode {
    #[default]
    Normal,
    Additive,
    Multiply,
    Screen,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Slot {
    pub name: String,
    pub bone: BoneId,
    pub default_attachment: Option<AttachmentId>,
    /// sRGB, straight alpha. Alpha doubles as layer opacity.
    pub color: [f32; 4],
    #[serde(default)]
    pub blend_mode: BlendMode,
    /// When true, the slot is drawn only where its base layer has alpha. The base is the
    /// nearest non-clipping layer below it in the same group; consecutive clipping layers
    /// share one base. Set with `SetSlotClip`; not keyable.
    #[serde(default)]
    pub clip_to_below: bool,
}

impl Slot {
    pub fn new(name: impl Into<String>, bone: BoneId) -> Self {
        Self {
            name: name.into(),
            bone,
            default_attachment: None,
            color: [1.0; 4],
            blend_mode: BlendMode::Normal,
            clip_to_below: false,
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Skin {
    pub name: String,
    /// `(slot, attachment placeholder)` -> payload for this skin.
    pub attachments: BTreeMap<(SlotId, AttachmentId), Attachment>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum Attachment {
    /// Single image or sub-rect attached to a bone.
    Sprite {
        asset: AssetId,
        /// x, y, w, h in image pixels (origin top-left, Y down).
        region: Option<[u32; 4]>,
        /// Image pixels; half-pixels allowed.
        pivot: Vec2,
        local_transform: Transform2D,
        import: Option<ImportSource>,
    },
    /// A 2D layer's cels (Aseprite-style). A `TrackTarget::Cel` track keys which cel shows.
    Sequence {
        cels: BTreeMap<CelId, Cel>,
        local_transform: Transform2D,
        import: Option<ImportSource>,
    },
    /// P2: a textured triangle mesh, optionally skinned to several bones.
    ///
    /// Coordinates: `vertices` are attachment-local art pixels, Y up, like a `Sprite`'s local
    /// space (a sprite image pixel `(u, v)` sits at `(u - pivot.x, pivot.y - v)`);
    /// `local_transform` and then the slot bone carry them into world space. `uvs` are
    /// normalized to the image region (`asset` + `region`), origin top-left with `v` down, so
    /// `(0, 0)` is the region's top-left pixel corner and `(1, 1)` its bottom-right.
    Mesh {
        asset: AssetId,
        /// x, y, w, h in image pixels (origin top-left, Y down); `None` = the whole image.
        region: Option<[u32; 4]>,
        /// Setup (rest) vertices, attachment-local art pixels, Y up.
        vertices: Vec<Vec2>,
        /// One per vertex, normalized to the region, `v` down.
        uvs: Vec<Vec2>,
        /// Triangle list: three vertex indices per triangle.
        indices: Vec<u32>,
        /// Spine-style hull: the first `hull` vertices form the outline polygon in order
        /// (so `hull` is also the hull edge count). `0` = no outline.
        hull: u32,
        /// Empty = unweighted: the mesh follows the slot bone rigidly. Otherwise exactly one
        /// entry per vertex; an entry with no influences also follows the slot bone.
        #[serde(default)]
        weights: Vec<VertexWeights>,
        /// Bind pose for the weights, captured when the mesh was bound. Kept apart from bone
        /// `rest`, so re-posing the rig does not move a bound mesh. Set with `SetMeshBind`.
        #[serde(default)]
        bind: Option<MeshBind>,
        local_transform: Transform2D,
        import: Option<ImportSource>,
    },
    /// P2: a named collision polygon for gameplay. Never rendered by runtimes. `points` are in
    /// slot-bone space (art pixels, Y up), so the shape follows the slot's bone.
    Hitbox {
        name: String,
        points: Vec<Vec2>,
        import: Option<ImportSource>,
    },
}

/// Bone influences of one mesh vertex. Canonical form: sorted by `BoneId` with unique bones,
/// no zero weights, weights summing to 1 (an empty list is allowed and follows the slot bone).
/// Every command that writes weights canonicalizes with [`VertexWeights::normalized`].
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct VertexWeights(pub Vec<(BoneId, f32)>);

/// Tolerance used when checking that weights sum to 1.
pub const WEIGHT_SUM_TOLERANCE: f32 = 1e-4;

impl VertexWeights {
    /// Canonical form: duplicate bones merged, non-positive and non-finite weights dropped,
    /// sorted by `BoneId`, scaled to sum to 1. An all-zero list becomes empty.
    ///
    /// Idempotent: a list that is already [`canonical`](Self::is_canonical) is returned as is,
    /// so re-normalizing never perturbs the stored bits.
    pub fn normalized(&self) -> VertexWeights {
        if self.is_canonical() {
            return self.clone();
        }
        let mut merged: BTreeMap<BoneId, f32> = BTreeMap::new();
        for (b, w) in &self.0 {
            if w.is_finite() && *w > 0.0 {
                *merged.entry(*b).or_insert(0.0) += *w;
            }
        }
        let sum: f32 = merged.values().sum();
        if !(sum.is_finite() && sum > 0.0) {
            return VertexWeights(Vec::new());
        }
        VertexWeights(merged.into_iter().map(|(b, w)| (b, w / sum)).collect())
    }

    /// Already canonical (up to [`WEIGHT_SUM_TOLERANCE`] on the sum).
    pub fn is_canonical(&self) -> bool {
        if self.0.is_empty() {
            return true;
        }
        let sorted = self.0.windows(2).all(|w| w[0].0 < w[1].0);
        let positive = self.0.iter().all(|(_, w)| w.is_finite() && *w > 0.0);
        let sum: f32 = self.0.iter().map(|(_, w)| *w).sum();
        sorted && positive && (sum - 1.0).abs() <= WEIGHT_SUM_TOLERANCE
    }

    pub fn bones(&self) -> impl Iterator<Item = BoneId> + '_ {
        self.0.iter().map(|(b, _)| *b)
    }
}

/// A mesh's bind pose: the world matrices at the moment the mesh was bound to its bones.
/// Skinning uses `World_i * inverse_binds[i] * slot_bone_world * local_transform * vertex`,
/// so the bone `rest` pose can be edited afterwards without disturbing a bound mesh.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct MeshBind {
    /// World matrix of the slot's bone at bind time; with the attachment's `local_transform`
    /// it maps setup vertices to bind-time world space.
    pub slot_bone_world: Affine2,
    /// Inverse world matrix at bind time of every influencing bone.
    pub inverse_binds: BTreeMap<BoneId, Affine2>,
}

/// One drawing of a layer.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Cel {
    pub source: CelSource,
    /// Top-left of the cel in layer pixels.
    pub offset: Vec2,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum CelSource {
    /// Imported or external image region. `frame` is the source frame, for live reload.
    Asset {
        asset: AssetId,
        region: Option<[u32; 4]>,
        frame: Option<u32>,
    },
    /// Pixels drawn in Petunia, stored as tiles in `Document::images`.
    Raster(ImageId),
}

/// Where an imported attachment came from, for live reload.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ImportSource {
    pub file: AssetId,
    pub layer_path: Vec<String>,
    pub frame: Option<u32>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum Constraint {
    /// Analytic two-bone IK.
    TwoBoneIk {
        name: String,
        parent_bone: BoneId,
        child_bone: BoneId,
        target_bone: BoneId,
        mix: f32,
        softness: f32,
        bend_positive: bool,
        compress: bool,
        stretch: bool,
    },
}

impl Constraint {
    pub fn name(&self) -> &str {
        match self {
            Constraint::TwoBoneIk { name, .. } => name,
        }
    }
    /// Every bone this constraint references.
    pub fn bones(&self) -> Vec<BoneId> {
        match self {
            Constraint::TwoBoneIk {
                parent_bone,
                child_bone,
                target_bone,
                ..
            } => {
                vec![*parent_bone, *child_bone, *target_bone]
            }
        }
    }
}
