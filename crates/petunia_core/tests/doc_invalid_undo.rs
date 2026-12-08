//! Undo and rollback must work when the document holds invalid data (load never
//! refuses), so every inverse is a raw restore.
#![cfg(feature = "authoring")]
mod doc_common;
use doc_common::*;
use petunia_core::clip::*;
use petunia_core::doc::*;
use petunia_core::id::*;
use petunia_core::math::*;
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;

/// Execute `cmd`, then undo and redo it; the document must match exactly each time.
fn roundtrip(doc: &mut Document, cmd: Command) {
    let before = ron_of(doc);
    let mut h = CommandHistory::new();
    h.execute(doc, cmd).expect("command applies");
    let after = ron_of(doc);
    assert_ne!(before, after, "command changed nothing");
    assert!(h.undo(doc).is_some(), "undo failed");
    assert_eq!(ron_of(doc), before, "undo not exact");
    assert!(h.redo(doc).is_some(), "redo failed");
    assert_eq!(ron_of(doc), after, "redo not exact");
    assert!(h.undo(doc).is_some(), "second undo failed");
    assert_eq!(ron_of(doc), before, "second undo not exact");
}

fn dangling_clip(doc: &mut Document, fx: &Fx) -> ClipId {
    let cid = ClipId::from_u64(999);
    let mut clip = AnimationClip::new("c", fx.sk, Ticks(600), 30.0);
    clip.tracks.insert(
        TrackTarget::BoneX(fx.extra),
        Track::Scalar(vec![Keyframe::linear(Ticks(0), 1.0)]),
    );
    must(doc, Command::AddClip { id: cid, clip });
    // A merge deleted the bone on another branch.
    doc.skeletons
        .get_mut(&fx.sk)
        .unwrap()
        .bones
        .remove(&fx.extra);
    cid
}

fn nan_rest(doc: &mut Document, fx: &Fx, bone: BoneId) {
    let b = doc
        .skeletons
        .get_mut(&fx.sk)
        .unwrap()
        .bones
        .get_mut(&bone)
        .unwrap();
    let LocalTransform::D2(t) = &mut b.rest;
    t.x = f32::NAN;
}

#[test]
fn undo_remove_clip_with_dangling_track() {
    let (mut doc, fx) = fixture();
    let cid = dangling_clip(&mut doc, &fx);
    roundtrip(&mut doc, Command::RemoveClip { id: cid });
}

#[test]
fn transaction_rollback_with_invalid_data_is_exact() {
    let (mut doc, fx) = fixture();
    let cid = dangling_clip(&mut doc, &fx);
    let before = ron_of(&doc);
    let err = doc
        .apply(Command::Transaction {
            label: "x".into(),
            ops: vec![
                Command::RemoveClip { id: cid },
                Command::RemoveClip {
                    id: ClipId::from_u64(12345),
                },
            ],
        })
        .unwrap_err();
    assert!(matches!(err, CommandError::InTransaction { index: 1, .. }));
    assert_eq!(ron_of(&doc), before);
}

#[test]
fn undo_rest_fix_of_nan_bone() {
    let (mut doc, fx) = fixture();
    nan_rest(&mut doc, &fx, fx.extra);
    let before = ron_of(&doc);
    let mut h = CommandHistory::new();
    h.execute(
        &mut doc,
        Command::SetBoneRest {
            skeleton: fx.sk,
            bone: fx.extra,
            rest: LocalTransform::D2(Transform2D::IDENTITY),
        },
    )
    .unwrap();
    assert_ne!(ron_of(&doc), before);
    assert!(h.undo(&mut doc).is_some());
    assert_eq!(ron_of(&doc), before);
}

#[test]
fn bone_inverses_with_invalid_data() {
    let (mut doc, fx) = fixture();
    nan_rest(&mut doc, &fx, fx.extra);
    doc.skeletons
        .get_mut(&fx.sk)
        .unwrap()
        .bones
        .get_mut(&fx.extra)
        .unwrap()
        .length = f32::NAN;
    roundtrip(
        &mut doc,
        Command::SetBoneLength {
            skeleton: fx.sk,
            bone: fx.extra,
            length: 1.0,
        },
    );
    roundtrip(
        &mut doc,
        Command::ReparentBone {
            skeleton: fx.sk,
            bone: fx.extra,
            new_parent: fx.arm,
        },
    );
    let fresh = b(8000);
    must(
        &mut doc,
        Command::AddBone {
            skeleton: fx.sk,
            id: fresh,
            bone: Bone::new_2d("fresh", Some(fx.root), Transform2D::IDENTITY, 1.0),
        },
    );
    nan_rest(&mut doc, &fx, fresh);
    roundtrip(
        &mut doc,
        Command::RemoveBone {
            skeleton: fx.sk,
            bone: fresh,
        },
    );
}

#[test]
fn slot_and_layer_inverses_with_invalid_data() {
    let (mut doc, fx) = fixture();
    {
        let sk = doc.skeletons.get_mut(&fx.sk).unwrap();
        sk.slots.get_mut(&fx.spare).unwrap().color = [f32::NAN, 0.0, 0.0, 1.0];
        sk.layer_groups.get_mut(&fx.empty_group).unwrap().opacity = f32::NAN;
    }
    roundtrip(
        &mut doc,
        Command::SetSlotColor {
            skeleton: fx.sk,
            slot: fx.spare,
            color: [1.0; 4],
        },
    );
    roundtrip(
        &mut doc,
        Command::RemoveSlot {
            skeleton: fx.sk,
            slot: fx.spare,
        },
    );
    roundtrip(
        &mut doc,
        Command::SetLayerGroup {
            skeleton: fx.sk,
            group: fx.empty_group,
            name: "e".into(),
            opacity: 1.0,
        },
    );
    roundtrip(
        &mut doc,
        Command::RemoveLayerGroup {
            skeleton: fx.sk,
            group: fx.empty_group,
        },
    );
    roundtrip(
        &mut doc,
        Command::MoveLayerNode {
            skeleton: fx.sk,
            node: LayerNode::Layer(fx.body),
            parent: Some(fx.group),
            index: 0,
        },
    );
}

#[test]
fn settings_inverses_with_invalid_data() {
    let (mut doc, fx) = fixture();
    doc.settings.default_fps = f32::NAN;
    roundtrip(
        &mut doc,
        Command::SetProjectSettings {
            settings: ProjectSettings::default(),
        },
    );
    doc.skeletons.get_mut(&fx.sk).unwrap().pixels_per_unit = -1.0;
    roundtrip(
        &mut doc,
        Command::SetSkeletonSettings {
            skeleton: fx.sk,
            name: "n".into(),
            pixels_per_unit: 1.0,
        },
    );
    doc.clips.get_mut(&fx.clip).unwrap().fps_hint = f32::NAN;
    roundtrip(
        &mut doc,
        Command::SetClipSettings {
            clip: fx.clip,
            name: "w".into(),
            duration: Ticks(10),
            fps_hint: 24.0,
            looping: true,
        },
    );
}

#[test]
fn constraint_inverses_with_invalid_data() {
    let (mut doc, fx) = fixture();
    // Constraint order disagreeing with the map (invalid, but loadable).
    doc.skeletons
        .get_mut(&fx.sk)
        .unwrap()
        .constraint_order
        .reverse();
    let old = doc.skeletons[&fx.sk].constraints[&fx.ik1].clone();
    // Break the constraint: dangling bone reference.
    let Constraint::TwoBoneIk { target_bone, .. } = doc
        .skeletons
        .get_mut(&fx.sk)
        .unwrap()
        .constraints
        .get_mut(&fx.ik1)
        .unwrap()
    else {
        unreachable!()
    };
    *target_bone = b(4242);
    roundtrip(
        &mut doc,
        Command::SetConstraint {
            skeleton: fx.sk,
            constraint: fx.ik1,
            value: old,
        },
    );
    roundtrip(
        &mut doc,
        Command::RemoveConstraint {
            skeleton: fx.sk,
            constraint: fx.ik2,
        },
    );
}

#[test]
fn key_inverses_with_invalid_data() {
    let (mut doc, fx) = fixture();
    let t = TrackTarget::BoneRotation(fx.arm);
    // A NaN key in an otherwise sorted track.
    if let Some(Track::Scalar(keys)) = doc.clips.get_mut(&fx.clip).unwrap().tracks.get_mut(&t) {
        keys[1].value = f32::NAN;
    }
    roundtrip(
        &mut doc,
        Command::SetKeyframe {
            clip: fx.clip,
            target: t.clone(),
            key: key(1000, 3.0),
        },
    );
    roundtrip(
        &mut doc,
        Command::RemoveKeyframe {
            clip: fx.clip,
            target: t.clone(),
            time: Ticks(1000),
        },
    );
    // Last key of a track, then a fresh track.
    roundtrip(
        &mut doc,
        Command::RemoveKeyframe {
            clip: fx.clip,
            target: TrackTarget::BoneX(fx.extra),
            time: Ticks(5),
        },
    );
    roundtrip(
        &mut doc,
        Command::SetKeyframe {
            clip: fx.clip,
            target: TrackTarget::BoneY(fx.extra),
            key: key(0, 1.0),
        },
    );
}

#[test]
fn skin_attachment_and_cel_inverses_with_invalid_data() {
    let (mut doc, fx) = fixture();
    // Asset removed behind our back: attachments dangle.
    doc.assets.remove(&fx.asset);
    roundtrip(
        &mut doc,
        Command::SetAttachment {
            skeleton: fx.sk,
            skin: fx.skin,
            slot: fx.body,
            attachment: fx.att_body,
            payload: None,
        },
    );
    roundtrip(
        &mut doc,
        Command::SetCel {
            skeleton: fx.sk,
            skin: fx.skin,
            slot: fx.head,
            attachment: fx.att_head,
            cel: fx.cel3,
            payload: Some(Cel {
                source: CelSource::Raster(fx.img),
                offset: glam::Vec2::ZERO,
            }),
        },
    );
    // Skin with an invalid attachment payload.
    let mut skin = Skin {
        name: "bad".into(),
        attachments: Default::default(),
    };
    skin.attachments.insert(
        (fx.body, fx.att_head),
        Attachment::Sprite {
            asset: fx.asset,
            region: None,
            pivot: glam::Vec2::new(f32::NAN, 0.0),
            local_transform: Transform2D::IDENTITY,
            import: None,
        },
    );
    doc.skeletons
        .get_mut(&fx.sk)
        .unwrap()
        .skins
        .insert(SkinId::from_u64(77), skin);
    roundtrip(
        &mut doc,
        Command::RemoveSkin {
            skeleton: fx.sk,
            skin: SkinId::from_u64(77),
        },
    );
}

#[test]
fn skeleton_and_asset_and_image_inverses_with_invalid_data() {
    let (mut doc, fx) = fixture();
    // Corrupt tile size and a dangling reference to a skeleton that does not exist yet.
    doc.images
        .get_mut(&fx.img)
        .unwrap()
        .tiles
        .insert(TileCoord { x: 5, y: 5 }, TileData(vec![1, 2, 3]));
    roundtrip(
        &mut doc,
        Command::SetTiles {
            image: fx.img,
            tiles: vec![(TileCoord { x: 5, y: 5 }, Some(tile(1)))],
        },
    );
    roundtrip(
        &mut doc,
        Command::SetAsset {
            id: fx.asset2,
            asset: None,
        },
    );
    roundtrip(&mut doc, Command::RemoveSkeleton { id: fx.sk2 });
    // A clip dangling on a not-yet-existing skeleton: adding then undoing the add works.
    let ghost = SkeletonId::from_u64(555);
    doc.clips.insert(
        ClipId::from_u64(556),
        AnimationClip::new("ghost", ghost, Ticks(10), 24.0),
    );
    roundtrip(
        &mut doc,
        Command::AddSkeleton {
            id: ghost,
            skeleton: Skeleton::new_2d("g", b(900), SkinId::from_u64(901)),
        },
    );
}

#[test]
fn remove_skin_fails_when_it_holds_the_only_copy_of_a_keyed_cel() {
    let (mut doc, fx) = fixture();
    let sk = &doc.skeletons[&fx.sk];
    let seq = sk.skins[&fx.skin].attachments[&(fx.head, fx.att_head)].clone();
    must(
        &mut doc,
        Command::SetAttachment {
            skeleton: fx.sk,
            skin: fx.skin2,
            slot: fx.head,
            attachment: fx.att_head,
            payload: Some(seq),
        },
    );
    // A second copy exists, so dropping the default skin's copy is allowed.
    must(
        &mut doc,
        Command::SetAttachment {
            skeleton: fx.sk,
            skin: fx.skin,
            slot: fx.head,
            attachment: fx.att_head,
            payload: None,
        },
    );
    let before = ron_of(&doc);
    let err = doc
        .apply(Command::RemoveSkin {
            skeleton: fx.sk,
            skin: fx.skin2,
        })
        .unwrap_err();
    assert!(matches!(err, CommandError::StillReferenced(_)), "{err:?}");
    assert_eq!(ron_of(&doc), before);
}

#[test]
fn cancel_transaction_emits_undo_only_after_success() {
    let (mut doc, fx) = fixture();
    let mut h = CommandHistory::new();
    h.begin_transaction("drag");
    h.push_to_transaction(
        &mut doc,
        Command::RenameBone {
            skeleton: fx.sk,
            bone: fx.arm,
            name: "q".into(),
        },
    )
    .unwrap();
    h.take_journal_events();
    // Make the revert impossible: the skeleton vanishes under the open transaction.
    doc.skeletons.remove(&fx.sk);
    let err = h.cancel_transaction(&mut doc).unwrap_err();
    assert!(matches!(err, CommandError::RollbackFailed(_)), "{err:?}");
    assert!(h.take_journal_events().is_empty());
}
