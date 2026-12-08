//! Reading a mesh attachment out of a [`Document`] in bind-pose space, and building the bind pose
//! a weight command needs.

use std::collections::BTreeSet;

use glam::{Affine2, Vec2};
use petunia_core::doc::{Command, Document};
use petunia_core::id::{AttachmentId, BoneId, SkeletonId, SkinId, SlotId};
use petunia_core::math::affine2_of;
use petunia_core::skeleton::{Attachment, MeshBind, Skeleton, VertexWeights};

use crate::heat::{BoneSegment, WeightError};

/// Which mesh attachment a command targets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MeshRef {
    pub skeleton: SkeletonId,
    pub skin: SkinId,
    pub slot: SlotId,
    pub attachment: AttachmentId,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlanError {
    NotFound(String),
    NotAMesh,
    /// The operation needs a mesh attachment, but the target was built from raw data.
    NoMesh,
    Weights(WeightError),
}

impl core::fmt::Display for PlanError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            PlanError::NotFound(s) => write!(f, "not found: {s}"),
            PlanError::NotAMesh => write!(f, "attachment is not a mesh"),
            PlanError::NoMesh => write!(f, "target has no mesh attachment"),
            PlanError::Weights(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for PlanError {}

impl From<WeightError> for PlanError {
    fn from(e: WeightError) -> Self {
        PlanError::Weights(e)
    }
}

/// A mesh read from the document, with its vertices in bind-pose world space.
#[derive(Clone, Debug)]
pub struct MeshData {
    pub mesh: MeshRef,
    pub slot_bone: BoneId,
    /// Vertices in bind-pose world space.
    pub positions: Vec<Vec2>,
    pub indices: Vec<u32>,
    /// Empty (unweighted) or one entry per vertex.
    pub weights: Vec<VertexWeights>,
    pub bind: Option<MeshBind>,
}

fn rest_world(sk: &Skeleton, b: BoneId) -> Option<Affine2> {
    sk.rest_world_poses().get(&b).map(|w| affine2_of(&w.affine))
}

impl MeshData {
    pub fn read(doc: &Document, mesh: MeshRef) -> Result<Self, PlanError> {
        let sk = doc
            .skeletons
            .get(&mesh.skeleton)
            .ok_or_else(|| PlanError::NotFound(format!("skeleton {}", mesh.skeleton)))?;
        let skin = sk
            .skins
            .get(&mesh.skin)
            .ok_or_else(|| PlanError::NotFound(format!("skin {}", mesh.skin)))?;
        let att = skin
            .attachments
            .get(&(mesh.slot, mesh.attachment))
            .ok_or_else(|| PlanError::NotFound(format!("attachment {}", mesh.attachment)))?;
        let Attachment::Mesh {
            vertices,
            indices,
            weights,
            bind,
            local_transform,
            ..
        } = att
        else {
            return Err(PlanError::NotAMesh);
        };
        let slot = sk
            .slots
            .get(&mesh.slot)
            .ok_or_else(|| PlanError::NotFound(format!("slot {}", mesh.slot)))?;
        let slot_world = match bind {
            Some(b) => b.slot_bone_world,
            None => rest_world(sk, slot.bone)
                .ok_or_else(|| PlanError::NotFound(format!("pose of bone {}", slot.bone)))?,
        };
        let to_world = slot_world * affine2_of(&local_transform.to_affine());
        Ok(MeshData {
            mesh,
            slot_bone: slot.bone,
            positions: vertices
                .iter()
                .map(|v| to_world.transform_point2(*v))
                .collect(),
            indices: indices.clone(),
            weights: weights.clone(),
            bind: bind.clone(),
        })
    }

    /// Bone segments in bind-pose space: the bind pose where the mesh has one for the bone,
    /// the rest pose otherwise. Bones with a broken parent chain are left out.
    pub fn bone_segments(
        &self,
        doc: &Document,
        bones: impl IntoIterator<Item = BoneId>,
    ) -> Vec<BoneSegment> {
        let Some(sk) = doc.skeletons.get(&self.mesh.skeleton) else {
            return Vec::new();
        };
        let rest = sk.rest_world_poses();
        bones
            .into_iter()
            .filter_map(|id| {
                let bone = sk.bones.get(&id)?;
                let world = match self.bind.as_ref().and_then(|b| b.inverse_binds.get(&id)) {
                    Some(inv) => inv.inverse(),
                    None => affine2_of(&rest.get(&id)?.affine),
                };
                Some(BoneSegment {
                    id,
                    head: world.translation,
                    tail: world.transform_point2(Vec2::new(bone.length.max(0.0), 0.0)),
                })
            })
            .collect()
    }

    /// The `SetMeshBind` command needed before weights can reference `bones`: a fresh rest-pose
    /// bind if the mesh has none, or the existing one extended with the missing bones. `None` if
    /// the bind pose already covers everything.
    pub fn bind_command(&self, doc: &Document, bones: &BTreeSet<BoneId>) -> Option<Command> {
        let sk = doc.skeletons.get(&self.mesh.skeleton)?;
        let bind = match &self.bind {
            None => sk.bind_at_rest(self.slot_bone, bones.iter().copied()),
            Some(b) => {
                let missing: Vec<BoneId> = bones
                    .iter()
                    .copied()
                    .filter(|x| !b.inverse_binds.contains_key(x))
                    .collect();
                if missing.is_empty() {
                    return None;
                }
                let mut nb = b.clone();
                nb.inverse_binds
                    .extend(sk.bind_at_rest(self.slot_bone, missing).inverse_binds);
                nb
            }
        };
        Some(Command::SetMeshBind {
            skeleton: self.mesh.skeleton,
            skin: self.mesh.skin,
            slot: self.mesh.slot,
            attachment: self.mesh.attachment,
            bind: Some(bind),
        })
    }

    pub fn set_weights(&self, changes: Vec<(u32, VertexWeights)>) -> Command {
        Command::SetWeights {
            skeleton: self.mesh.skeleton,
            skin: self.mesh.skin,
            slot: self.mesh.slot,
            attachment: self.mesh.attachment,
            changes,
        }
    }

    /// `SetWeights` for `changes`, preceded by a `SetMeshBind` in a `Transaction` when the bind
    /// pose has to be created or extended.
    pub fn weights_command(
        &self,
        doc: &Document,
        label: &str,
        changes: Vec<(u32, VertexWeights)>,
    ) -> Command {
        let bones: BTreeSet<BoneId> = changes.iter().flat_map(|(_, w)| w.bones()).collect();
        let set = self.set_weights(changes);
        match self.bind_command(doc, &bones) {
            Some(bind) => Command::Transaction {
                label: label.into(),
                ops: vec![bind, set],
            },
            None => set,
        }
    }
}
