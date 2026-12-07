//! The "New project" starting state: a small 2D skeleton so the shell is
//! usable without assets.

use petunia_core::doc::{Command, Document, ProjectSettings};
use petunia_core::id::{BoneId, IdGen, LayerGroupId, SkeletonId, SkinId, SlotId};
use petunia_core::math::Transform2D;
use petunia_core::skeleton::{Bone, LocalTransform, Skeleton, Slot};

/// A new document containing a root, a few demo bones, one layer group and two layers.
/// Built as the base state (not an undo step), with fresh random IDs.
pub fn demo_document() -> (Document, SkeletonId) {
    demo_document_with(&mut IdGen::from_entropy())
}

/// Same as [`demo_document`] with a caller-provided ID generator (deterministic in tests).
pub fn demo_document_with(ids: &mut IdGen) -> (Document, SkeletonId) {
    let mut doc = Document::new(ProjectSettings {
        name: "Untitled".into(),
        ..ProjectSettings::default()
    });
    let sk_id: SkeletonId = ids.mint();
    let root: BoneId = ids.mint();
    let skin: SkinId = ids.mint();
    let mut sk = Skeleton::new_2d("Demo", root, skin);
    {
        let r = sk.bones.get_mut(&root).expect("root");
        r.rest = LocalTransform::D2(Transform2D {
            y: -60.0,
            rotation: std::f32::consts::FRAC_PI_2,
            ..Transform2D::IDENTITY
        });
        r.length = 60.0;
    }
    doc.apply(Command::AddSkeleton {
        id: sk_id,
        skeleton: sk,
    })
    .expect("add skeleton");

    let mut add = |doc: &mut Document, name: &str, parent: BoneId, t: Transform2D, len: f32| {
        let id: BoneId = ids.mint();
        doc.apply(Command::AddBone {
            skeleton: sk_id,
            id,
            bone: Bone::new_2d(name, Some(parent), t, len),
        })
        .expect("add bone");
        id
    };
    let spine = add(
        &mut doc,
        "spine",
        root,
        Transform2D::from_xy(60.0, 0.0),
        70.0,
    );
    let head = add(
        &mut doc,
        "head",
        spine,
        Transform2D::from_xy(70.0, 0.0),
        40.0,
    );
    let _arm_l = add(
        &mut doc,
        "arm_l",
        spine,
        Transform2D {
            x: 55.0,
            rotation: 1.2,
            ..Transform2D::IDENTITY
        },
        50.0,
    );
    let _arm_r = add(
        &mut doc,
        "arm_r",
        spine,
        Transform2D {
            x: 55.0,
            rotation: -1.2,
            ..Transform2D::IDENTITY
        },
        50.0,
    );

    let group: LayerGroupId = ids.mint();
    doc.apply(Command::AddLayerGroup {
        skeleton: sk_id,
        id: group,
        name: "Character".into(),
        parent: None,
        index: 0,
    })
    .expect("add group");
    for (i, (name, bone)) in [("body", spine), ("head", head)].into_iter().enumerate() {
        let slot: SlotId = ids.mint();
        doc.apply(Command::AddSlot {
            skeleton: sk_id,
            id: slot,
            slot: Slot::new(name, bone),
            parent: Some(group),
            index: i as u32,
        })
        .expect("add slot");
    }
    (doc, sk_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use petunia_core::doc::check_document;

    #[test]
    fn demo_is_valid() {
        let (doc, sk_id) = demo_document();
        assert!(
            check_document(&doc).is_empty(),
            "{:?}",
            check_document(&doc)
        );
        let sk = &doc.skeletons[&sk_id];
        assert_eq!(sk.bones.len(), 5);
        assert_eq!(sk.draw_order().len(), 2);
    }
}
