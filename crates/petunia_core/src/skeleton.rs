//! Skeleton, bones, slots, skins, attachments, cels and constraints.
//! See design doc section 5.

use std::collections::{BTreeMap, BTreeSet};

use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::id::*;
pub use crate::math::{InheritMode, LocalTransform, SkeletonKind, Transform2D};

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
        }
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
}

impl Slot {
    pub fn new(name: impl Into<String>, bone: BoneId) -> Self {
        Self {
            name: name.into(),
            bone,
            default_attachment: None,
            color: [1.0; 4],
            blend_mode: BlendMode::Normal,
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
