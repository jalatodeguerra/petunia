#![allow(dead_code)]
//! Shared fixtures for the rig tests.

use glam::Vec2;
use petunia_core::id::*;
use petunia_core::math::Transform2D;
use petunia_core::skeleton::*;

/// Deterministic xorshift PRNG.
pub struct Rng(pub u64);
impl Rng {
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    /// Uniform in [lo, hi).
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        let u = (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32;
        lo + (hi - lo) * u
    }
}

pub struct Builder {
    pub sk: Skeleton,
    pub ids: IdGen,
    pub root: BoneId,
}

impl Builder {
    pub fn new() -> Self {
        let mut ids = IdGen::seeded(7);
        let root: BoneId = ids.mint();
        let skin: SkinId = ids.mint();
        Builder {
            sk: Skeleton::new_2d("test", root, skin),
            ids,
            root,
        }
    }

    pub fn bone(&mut self, name: &str, parent: BoneId, rest: Transform2D, length: f32) -> BoneId {
        let id: BoneId = self.ids.mint();
        self.sk
            .bones
            .insert(id, Bone::new_2d(name, Some(parent), rest, length));
        id
    }

    pub fn bone_mode(
        &mut self,
        name: &str,
        parent: BoneId,
        rest: Transform2D,
        length: f32,
        mode: InheritMode,
    ) -> BoneId {
        let id = self.bone(name, parent, rest, length);
        self.sk.bones.get_mut(&id).unwrap().inherit_mode = mode;
        id
    }

    /// A slot appended to the top level of the layer tree with a sprite attachment.
    pub fn sprite_slot(&mut self, name: &str, bone: BoneId) -> (SlotId, AttachmentId) {
        let slot: SlotId = self.ids.mint();
        let att: AttachmentId = self.ids.mint();
        let mut s = Slot::new(name, bone);
        s.default_attachment = Some(att);
        self.sk.slots.insert(slot, s);
        self.sk.layers.push(LayerNode::Layer(slot));
        let asset: AssetId = self.ids.mint();
        let skin = self.sk.default_skin;
        self.sk.skins.get_mut(&skin).unwrap().attachments.insert(
            (slot, att),
            Attachment::Sprite {
                asset,
                region: Some([0, 0, 8, 8]),
                pivot: Vec2::new(4.0, 4.0),
                local_transform: Transform2D::IDENTITY,
                import: None,
            },
        );
        (slot, att)
    }

    /// A slot appended to the top level of the layer tree with a mesh attachment: `vertices`
    /// triangulated as a fan, uvs spread over the unit square.
    pub fn mesh_slot(
        &mut self,
        name: &str,
        bone: BoneId,
        vertices: Vec<Vec2>,
        weights: Vec<VertexWeights>,
        bind: Option<MeshBind>,
    ) -> (SlotId, AttachmentId) {
        let slot: SlotId = self.ids.mint();
        let att: AttachmentId = self.ids.mint();
        let mut s = Slot::new(name, bone);
        s.default_attachment = Some(att);
        self.sk.slots.insert(slot, s);
        self.sk.layers.push(LayerNode::Layer(slot));
        let asset: AssetId = self.ids.mint();
        let n = vertices.len() as u32;
        let uvs = (0..n)
            .map(|i| Vec2::new(i as f32 / n as f32, (i % 2) as f32))
            .collect();
        let indices = (1..n.saturating_sub(1))
            .flat_map(|i| [0, i, i + 1])
            .collect();
        let skin = self.sk.default_skin;
        self.sk.skins.get_mut(&skin).unwrap().attachments.insert(
            (slot, att),
            Attachment::Mesh {
                asset,
                region: None,
                vertices,
                uvs,
                indices,
                hull: n,
                weights,
                bind,
                local_transform: Transform2D::IDENTITY,
                import: None,
            },
        );
        (slot, att)
    }

    pub fn two_bone_ik(
        &mut self,
        parent: BoneId,
        child: BoneId,
        target: BoneId,
        bend_positive: bool,
    ) -> ConstraintId {
        let id: ConstraintId = self.ids.mint();
        self.sk.constraints.insert(
            id,
            Constraint::TwoBoneIk {
                name: "ik".into(),
                parent_bone: parent,
                child_bone: child,
                target_bone: target,
                mix: 1.0,
                softness: 0.0,
                bend_positive,
                compress: false,
                stretch: false,
            },
        );
        self.sk.constraint_order.push(id);
        id
    }
}

pub fn t(x: f32, y: f32) -> Transform2D {
    Transform2D::from_xy(x, y)
}

pub fn approx(a: f32, b: f32, tol: f32) -> bool {
    (a - b).abs() <= tol * a.abs().max(b.abs()).max(1.0)
}

pub fn assert_close(a: f32, b: f32, tol: f32, what: &str) {
    assert!(approx(a, b, tol), "{what}: {a} vs {b}");
}

pub fn assert_affine_close(a: &glam::Affine3A, b: &glam::Affine3A, tol: f32, what: &str) {
    let (am, bm) = (a.to_cols_array(), b.to_cols_array());
    for i in 0..12 {
        assert!(
            approx(am[i], bm[i], tol),
            "{what}: element {i}: {am:?} vs {bm:?}"
        );
    }
}

// ---- hand-built compiled rig, for tests that do not need `authoring` ----

use petunia_core::math::InheritMode as Im;
use petunia_core::runtime::{CompiledBone, CompiledRig};
use std::collections::BTreeMap;

pub fn mini_rig(bones: &[(&str, Option<u16>, Transform2D, f32)]) -> CompiledRig {
    let n = bones.len();
    let mut cb: Vec<CompiledBone> = bones
        .iter()
        .enumerate()
        .map(|(i, (name, parent, rest, length))| CompiledBone {
            name: name.to_string(),
            parent: *parent,
            subtree_end: (i + 1) as u16,
            rest: *rest,
            length: *length,
            inherit_mode: Im::Normal,
        })
        .collect();
    for i in (1..n).rev() {
        let p = cb[i].parent.unwrap() as usize;
        cb[p].subtree_end = cb[p].subtree_end.max(cb[i].subtree_end);
    }
    let mut rig = CompiledRig {
        name: "mini".into(),
        pixels_per_unit: 1.0,
        bones: cb,
        slots: vec![],
        attachments: vec![],
        draw_order: vec![],
        constraints: vec![],
        bone_lookup: BTreeMap::new(),
        slot_lookup: BTreeMap::new(),
        events: vec![],
        masks: vec![],
        skins: vec![],
        default_skin: "default".into(),
        ids: None,
    };
    rig.rebuild_lookups();
    rig
}
