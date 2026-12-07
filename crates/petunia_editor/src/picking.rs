//! Bone picking: distance from a world point to a bone segment.

use glam::Vec2;
use petunia_core::id::BoneId;
use petunia_core::skeleton::Skeleton;

use crate::pose::{WorldPoses, bone_segment};

/// Distance from `p` to the segment `a`-`b` (a point when `a == b`).
pub fn point_segment_distance(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_squared();
    if len2 < 1e-12 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// Nearest bone to `world_cursor` within `tolerance_world` (a screen tolerance
/// divided by the camera scale). Ties go to the bone whose head is closer, then
/// to the lower ID so the result is deterministic.
pub fn pick_bone(
    sk: &Skeleton,
    poses: &WorldPoses,
    world_cursor: Vec2,
    tolerance_world: f32,
) -> Option<BoneId> {
    let mut best: Option<(f32, f32, BoneId)> = None;
    for (&id, pose) in poses {
        let Some((head, tail)) = bone_segment(sk, pose, id) else {
            continue;
        };
        let d = point_segment_distance(world_cursor, head, tail);
        if d > tolerance_world {
            continue;
        }
        let key = (d, world_cursor.distance(head), id);
        if best.is_none_or(|b| (key.0, key.1, key.2) < (b.0, b.1, b.2)) {
            best = Some(key);
        }
    }
    best.map(|b| b.2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::demo_document;
    use crate::pose::rest_world_poses;

    #[test]
    fn segment_distance() {
        let a = Vec2::new(0.0, 0.0);
        let b = Vec2::new(10.0, 0.0);
        assert_eq!(point_segment_distance(Vec2::new(5.0, 3.0), a, b), 3.0);
        assert_eq!(point_segment_distance(Vec2::new(-3.0, 4.0), a, b), 5.0);
        assert_eq!(point_segment_distance(Vec2::new(13.0, 4.0), a, b), 5.0);
        assert_eq!(point_segment_distance(Vec2::new(3.0, 4.0), a, a), 5.0);
    }

    #[test]
    fn picks_nearest_within_tolerance() {
        let (doc, _) = demo_document();
        let sk = doc.skeletons.values().next().unwrap();
        let poses = rest_world_poses(sk);
        for (&id, pose) in &poses {
            let (h, t) = bone_segment(sk, pose, id).unwrap();
            if h.distance(t) < 1.0 {
                continue;
            }
            // The segment midpoint, nudged slightly sideways, picks this bone
            // unless another bone passes closer.
            let mid = (h + t) * 0.5;
            let got = pick_bone(sk, &poses, mid, 2.0).unwrap();
            let d_got = {
                let (gh, gt) = bone_segment(sk, &poses[&got], got).unwrap();
                point_segment_distance(mid, gh, gt)
            };
            assert!(d_got <= 1e-3, "mid of {id:?} picked {got:?}");
        }
        assert!(pick_bone(sk, &poses, Vec2::new(9999.0, 9999.0), 5.0).is_none());
    }
}
