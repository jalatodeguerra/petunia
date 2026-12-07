//! Rest-pose forward kinematics: world poses for every bone of a skeleton.

use std::collections::BTreeMap;

use glam::Vec2;
use petunia_core::id::BoneId;
use petunia_core::math::{Transform2D, WorldBonePose, compose_root, compose_world};
use petunia_core::skeleton::{LocalTransform, Skeleton};

/// World poses keyed by bone.
pub type WorldPoses = BTreeMap<BoneId, WorldBonePose>;

/// The 2D rest transform of a bone, if it is a 2D bone.
pub fn rest_2d(sk: &Skeleton, bone: BoneId) -> Option<Transform2D> {
    match sk.bones.get(&bone)?.rest {
        LocalTransform::D2(t) => Some(t),
        #[allow(unreachable_patterns)]
        _ => None,
    }
}

/// Skeleton flip (instance-level). The editor always shows the unflipped setup pose.
pub const SKELETON_SCALE: Vec2 = Vec2::ONE;

/// World pose of one bone from the rest pose. Cycle-safe (a cycle ends the walk).
pub fn world_pose(sk: &Skeleton, bone: BoneId) -> Option<WorldBonePose> {
    world_pose_scaled(sk, bone, SKELETON_SCALE)
}

/// [`world_pose`] under an instance-level skeleton flip (`skeleton_scale`, each component 1 or -1).
pub fn world_pose_scaled(sk: &Skeleton, bone: BoneId, ss: Vec2) -> Option<WorldBonePose> {
    // Collect the chain bone -> root, then compose root-first.
    let mut chain = Vec::new();
    let mut cur = Some(bone);
    while let Some(b) = cur {
        if chain.len() > sk.bones.len() {
            return None;
        }
        let bd = sk.bones.get(&b)?;
        chain.push((b, bd));
        cur = bd.parent;
    }
    let mut pose: Option<WorldBonePose> = None;
    for (b, bd) in chain.into_iter().rev() {
        let local = rest_2d(sk, b)?;
        pose = Some(match pose {
            None => compose_root(&local, ss),
            Some(p) => compose_world(&p, &local, bd.inherit_mode, ss),
        });
    }
    pose
}

/// World poses of all bones from the rest pose.
pub fn rest_world_poses(sk: &Skeleton) -> WorldPoses {
    rest_world_poses_scaled(sk, SKELETON_SCALE)
}

/// [`rest_world_poses`] under a skeleton flip.
pub fn rest_world_poses_scaled(sk: &Skeleton, ss: Vec2) -> WorldPoses {
    let mut out = WorldPoses::new();
    for &id in sk.bones.keys() {
        if let Some(p) = world_pose_scaled(sk, id, ss) {
            out.insert(id, p);
        }
    }
    out
}

/// World-space head and tail of a bone (the tail lies `length` along local +X).
pub fn bone_segment(sk: &Skeleton, pose: &WorldBonePose, bone: BoneId) -> Option<(Vec2, Vec2)> {
    let b = sk.bones.get(&bone)?;
    let head = pose.affine.transform_point3a(glam::Vec3A::ZERO);
    let tail = pose
        .affine
        .transform_point3a(glam::Vec3A::new(b.length, 0.0, 0.0));
    Some((Vec2::new(head.x, head.y), Vec2::new(tail.x, tail.y)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::demo_document;

    #[test]
    fn child_follows_rotated_parent() {
        let (doc, _) = demo_document();
        let sk = doc.skeletons.values().next().unwrap();
        let poses = rest_world_poses(sk);
        assert_eq!(poses.len(), sk.bones.len());
        // The demo root is rotated 90 degrees, so its child sits straight up.
        let child = *sk
            .children(sk.root_bone)
            .iter()
            .find(|b| sk.bones[*b].name == "spine")
            .unwrap();
        let (head, _) = bone_segment(sk, &poses[&child], child).unwrap();
        let local = rest_2d(sk, child).unwrap();
        assert!(head.x.abs() < 1e-3, "{head:?}");
        assert!((head.y - (-60.0 + local.x)).abs() < 1e-3, "{head:?}");
    }
}
