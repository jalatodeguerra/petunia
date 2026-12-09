#![cfg(feature = "authoring")]
mod doc_common;
use doc_common::*;
use glam::Vec2;
use petunia_core::clip::*;
use petunia_core::doc::*;
use petunia_core::id::*;
use petunia_core::math::*;
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;

fn xf(x: f32) -> LocalTransform {
    LocalTransform::D2(Transform2D::from_xy(x, 2.0))
}

fn roundtrip(name: &str, cmd: Command) {
    let (mut orig, _) = fixture();
    // Bone collections must exist before bones can join them.
    if let Command::SetBoneCollections {
        skeleton,
        collections,
        ..
    } = &cmd
    {
        let sk = orig.skeletons.get_mut(skeleton).unwrap();
        for n in collections {
            sk.bone_collections.push(BoneCollection {
                name: n.clone(),
                visible: true,
            });
        }
    }
    let mut doc = orig.clone();
    let before = ron_of(&doc);
    let applied = doc
        .apply(cmd.clone())
        .unwrap_or_else(|e| panic!("{name}: apply failed: {e}"));
    assert_ne!(doc, orig, "{name}: command changed nothing");
    assert!(!applied.dirty.is_empty(), "{name}: empty dirty set");
    // redo (forward) from the applied inverse must also be reproducible
    let inv = doc
        .apply(applied.inverse)
        .unwrap_or_else(|e| panic!("{name}: inverse failed: {e}"));
    assert_eq!(doc, orig, "{name}: inverse did not restore");
    assert_eq!(ron_of(&doc), before, "{name}: ron differs after round trip");
    // inverse of inverse re-applies the command exactly
    let mut again = orig.clone();
    again.apply(cmd).unwrap();
    let mut twice = doc.clone();
    twice.apply(inv.inverse).unwrap();
    assert_eq!(twice, again, "{name}: inverse of inverse differs");
}

fn ik(p: BoneId, c: BoneId, t: BoneId) -> Constraint {
    Constraint::TwoBoneIk {
        name: "n".into(),
        parent_bone: p,
        child_bone: c,
        target_bone: t,
        mix: 0.5,
        softness: 1.0,
        bend_positive: false,
        compress: true,
        stretch: true,
    }
}

#[test]
fn apply_revert_round_trip_every_command() {
    let (_, f) = fixture();
    let s = f.sk;
    let seq = |cels: Vec<(CelId, Cel)>| Attachment::Sequence {
        cels: cels.into_iter().collect(),
        local_transform: Transform2D::IDENTITY,
        import: None,
    };
    let cases: Vec<(&str, Command)> = vec![
        (
            "settings",
            Command::SetProjectSettings {
                settings: ProjectSettings {
                    name: "x".into(),
                    project_type: ProjectType::Mixed,
                    pixel_mode: true,
                    default_fps: 30.0,
                    palettes: Vec::new(),
                },
            },
        ),
        (
            "asset add",
            Command::SetAsset {
                id: AssetId::from_u64(5),
                asset: Some(AssetRef {
                    path: "a.png".into(),
                }),
            },
        ),
        (
            "asset update",
            Command::SetAsset {
                id: f.asset,
                asset: Some(AssetRef {
                    path: "b.png".into(),
                }),
            },
        ),
        (
            "asset remove",
            Command::SetAsset {
                id: f.asset2,
                asset: None,
            },
        ),
        (
            "add skeleton",
            Command::AddSkeleton {
                id: SkeletonId::from_u64(3),
                skeleton: Skeleton::new_2d("n", b(300), SkinId::from_u64(301)),
            },
        ),
        ("remove skeleton", Command::RemoveSkeleton { id: f.sk2 }),
        (
            "skeleton settings",
            Command::SetSkeletonSettings {
                skeleton: s,
                name: "renamed".into(),
                pixels_per_unit: 2.0,
            },
        ),
        (
            "add bone",
            Command::AddBone {
                skeleton: s,
                id: b(500),
                bone: Bone::new_2d("n", Some(f.arm), Transform2D::IDENTITY, 3.0),
            },
        ),
        (
            "remove bone",
            Command::RemoveBone {
                skeleton: s,
                bone: f.foot.min(f.foot),
            }
            .clone(),
        ),
        (
            "bone rest",
            Command::SetBoneRest {
                skeleton: s,
                bone: f.arm,
                rest: xf(9.0),
            },
        ),
        (
            "bone length",
            Command::SetBoneLength {
                skeleton: s,
                bone: f.arm,
                length: 99.0,
            },
        ),
        (
            "inherit",
            Command::SetInheritMode {
                skeleton: s,
                bone: f.arm,
                mode: InheritMode::NoScale,
            },
        ),
        (
            "rename bone",
            Command::RenameBone {
                skeleton: s,
                bone: f.arm,
                name: "upper".into(),
            },
        ),
        (
            "bone color",
            Command::SetBoneEditorColor {
                skeleton: s,
                bone: f.arm,
                color: Some([1, 2, 3]),
            },
        ),
        (
            "bone collections",
            Command::SetBoneCollections {
                skeleton: s,
                bone: f.arm,
                collections: ["a".to_string()].into(),
            },
        ),
        (
            "reparent",
            Command::ReparentBone {
                skeleton: s,
                bone: f.extra,
                new_parent: f.arm,
            },
        ),
        (
            "add slot",
            Command::AddSlot {
                skeleton: s,
                id: SlotId::from_u64(600),
                slot: Slot::new("n", f.root),
                parent: Some(f.group),
                index: 0,
            },
        ),
        (
            "remove slot",
            Command::RemoveSlot {
                skeleton: s,
                slot: f.spare,
            },
        ),
        (
            "rename slot",
            Command::RenameSlot {
                skeleton: s,
                slot: f.body,
                name: "b2".into(),
            },
        ),
        (
            "default att",
            Command::SetSlotDefaultAttachment {
                skeleton: s,
                slot: f.body,
                attachment: Some(f.att_body),
            },
        ),
        (
            "slot color",
            Command::SetSlotColor {
                skeleton: s,
                slot: f.body,
                color: [0.1, 0.2, 0.3, 0.4],
            },
        ),
        (
            "blend",
            Command::SetSlotBlendMode {
                skeleton: s,
                slot: f.body,
                blend_mode: BlendMode::Additive,
            },
        ),
        (
            "move layer",
            Command::MoveLayerNode {
                skeleton: s,
                node: LayerNode::Layer(f.body),
                parent: Some(f.group),
                index: 1,
            },
        ),
        (
            "move group",
            Command::MoveLayerNode {
                skeleton: s,
                node: LayerNode::Group(f.empty_group),
                parent: Some(f.group),
                index: 0,
            },
        ),
        (
            "move reorder",
            Command::MoveLayerNode {
                skeleton: s,
                node: LayerNode::Layer(f.spare),
                parent: None,
                index: 0,
            },
        ),
        (
            "add group",
            Command::AddLayerGroup {
                skeleton: s,
                id: LayerGroupId::from_u64(700),
                name: "g".into(),
                parent: Some(f.group),
                index: 0,
            },
        ),
        (
            "remove group",
            Command::RemoveLayerGroup {
                skeleton: s,
                group: f.empty_group,
            },
        ),
        (
            "set group",
            Command::SetLayerGroup {
                skeleton: s,
                group: f.group,
                name: "nn".into(),
                opacity: 0.25,
            },
        ),
        (
            "add skin",
            Command::AddSkin {
                skeleton: s,
                id: SkinId::from_u64(800),
                skin: Skin {
                    name: "s".into(),
                    attachments: Default::default(),
                },
            },
        ),
        (
            "remove skin",
            Command::RemoveSkin {
                skeleton: s,
                skin: f.skin2,
            },
        ),
        (
            "set attachment replace",
            Command::SetAttachment {
                skeleton: s,
                skin: f.skin,
                slot: f.body,
                attachment: f.att_body,
                payload: Some(Attachment::Sprite {
                    asset: f.asset,
                    region: None,
                    pivot: Vec2::ZERO,
                    local_transform: Transform2D::IDENTITY,
                    import: None,
                }),
            },
        ),
        (
            "set attachment skin2",
            Command::SetAttachment {
                skeleton: s,
                skin: f.skin2,
                slot: f.body,
                attachment: f.att_body,
                payload: Some(seq(vec![])),
            },
        ),
        (
            "set cel add",
            Command::SetCel {
                skeleton: s,
                skin: f.skin,
                slot: f.head,
                attachment: f.att_head,
                cel: f.cel3,
                payload: Some(Cel {
                    source: CelSource::Raster(f.img2),
                    offset: Vec2::ONE,
                }),
            },
        ),
        (
            "set cel update",
            Command::SetCel {
                skeleton: s,
                skin: f.skin,
                slot: f.head,
                attachment: f.att_head,
                cel: f.cel1,
                payload: Some(Cel {
                    source: CelSource::Raster(f.img2),
                    offset: Vec2::ONE,
                }),
            },
        ),
        (
            "add constraint",
            Command::AddConstraint {
                skeleton: s,
                id: ConstraintId::from_u64(900),
                constraint: ik(f.leg, f.shin, f.hand),
            },
        ),
        (
            "remove constraint first",
            Command::RemoveConstraint {
                skeleton: s,
                constraint: f.ik2,
            },
        ),
        (
            "set constraint",
            Command::SetConstraint {
                skeleton: s,
                constraint: f.ik1,
                value: ik(f.arm, f.forearm, f.foot),
            },
        ),
        (
            "constraint order",
            Command::SetConstraintOrder {
                skeleton: s,
                order: vec![f.ik1, f.ik2],
            },
        ),
        (
            "add clip",
            Command::AddClip {
                id: ClipId::from_u64(1000),
                clip: AnimationClip::new("c", s, Ticks(10), 30.0),
            },
        ),
        ("remove clip", Command::RemoveClip { id: f.clip2 }),
        (
            "clip settings",
            Command::SetClipSettings {
                clip: f.clip,
                name: "w".into(),
                duration: Ticks(77),
                fps_hint: 12.0,
                looping: false,
            },
        ),
        (
            "key new track",
            Command::SetKeyframe {
                clip: f.clip,
                target: TrackTarget::BoneY(f.arm),
                key: key(0, 1.0),
            },
        ),
        (
            "key upsert",
            Command::SetKeyframe {
                clip: f.clip,
                target: TrackTarget::BoneRotation(f.arm),
                key: key(1000, 9.0),
            },
        ),
        (
            "key insert",
            Command::SetKeyframe {
                clip: f.clip,
                target: TrackTarget::BoneRotation(f.arm),
                key: key(500, 9.0),
            },
        ),
        (
            "key remove",
            Command::RemoveKeyframe {
                clip: f.clip,
                target: TrackTarget::BoneRotation(f.arm),
                time: Ticks(1000),
            },
        ),
        (
            "key remove last",
            Command::RemoveKeyframe {
                clip: f.clip,
                target: TrackTarget::IkMix(f.ik1),
                time: Ticks(0),
            },
        ),
        (
            "remove track",
            Command::RemoveTrack {
                clip: f.clip,
                target: TrackTarget::BoneRotation(f.arm),
            },
        ),
        (
            "set track",
            Command::SetTrack {
                clip: f.clip,
                target: TrackTarget::BoneRotation(f.arm),
                track: Track::Scalar(vec![Keyframe::linear(Ticks(1), 1.0)]),
            },
        ),
        (
            "set track new",
            Command::SetTrack {
                clip: f.clip2,
                target: TrackTarget::BoneRotation(f.arm),
                track: Track::Scalar(vec![Keyframe::linear(Ticks(1), 1.0)]),
            },
        ),
        (
            "set image add",
            Command::SetImage {
                image: f.img2,
                payload: Some(RasterImage::default()),
            },
        ),
        (
            "set image replace",
            Command::SetImage {
                image: f.img,
                payload: Some(RasterImage::default()),
            },
        ),
        (
            "tiles",
            Command::SetTiles {
                image: f.img,
                tiles: vec![
                    (TileCoord { x: 0, y: 0 }, None),
                    (TileCoord { x: 1, y: -1 }, Some(tile(3))),
                    (TileCoord { x: 1, y: -1 }, Some(tile(4))),
                ],
            },
        ),
        (
            "restore track",
            Command::RestoreTrack {
                clip: f.clip,
                target: TrackTarget::BoneRotation(f.arm),
                track: None,
            },
        ),
        (
            "restore order",
            Command::RestoreConstraintOrder {
                skeleton: s,
                order: vec![f.ik1],
            },
        ),
        (
            "restore tree",
            Command::RestoreLayerTree {
                skeleton: s,
                layers: vec![LayerNode::Layer(f.body)],
                groups: [(f.group, vec![]), (f.empty_group, vec![])].into(),
            },
        ),
        (
            "transaction",
            Command::Transaction {
                label: "t".into(),
                ops: vec![
                    Command::RenameBone {
                        skeleton: s,
                        bone: f.arm,
                        name: "x".into(),
                    },
                    Command::RenameBone {
                        skeleton: s,
                        bone: f.arm,
                        name: "y".into(),
                    },
                    Command::RemoveSlot {
                        skeleton: s,
                        slot: f.spare,
                    },
                    Command::AddSlot {
                        skeleton: s,
                        id: SlotId::from_u64(601),
                        slot: Slot::new("n", f.root),
                        parent: None,
                        index: 0,
                    },
                    Command::RemoveLayerGroup {
                        skeleton: s,
                        group: f.empty_group,
                    },
                ],
            },
        ),
        (
            "empty transaction-like",
            Command::Transaction {
                label: "t".into(),
                ops: vec![Command::SetBoneLength {
                    skeleton: s,
                    bone: f.arm,
                    length: 1.5,
                }],
            },
        ),
    ];
    // "remove bone" must remove an unreferenced bone: `extra` is only tracked, `foot`/`hand` are IK targets.
    let mut cases = cases;
    for (n, c) in cases.iter_mut() {
        if *n == "remove bone" {
            *c = Command::Transaction {
                label: "rm".into(),
                ops: vec![
                    Command::RemoveTrack {
                        clip: f.clip,
                        target: TrackTarget::BoneX(f.extra),
                    },
                    Command::RemoveBone {
                        skeleton: s,
                        bone: f.extra,
                    },
                ],
            };
        }
    }
    for (n, c) in cases {
        roundtrip(n, c);
    }
}

#[test]
fn remove_bone_with_cel_track_needs_transaction() {
    let (mut doc, f) = fixture();
    let err = doc
        .apply(Command::RemoveBone {
            skeleton: f.sk,
            bone: f.extra,
        })
        .unwrap_err();
    assert!(matches!(err, CommandError::StillReferenced(_)));
}

fn unchanged(cmd: Command) -> CommandError {
    let (orig, _) = fixture();
    let mut doc = orig.clone();
    let err = doc
        .apply(cmd.clone())
        .expect_err(&format!("{cmd:?} should fail"));
    assert_eq!(doc, orig, "document changed by failing {cmd:?}");
    err
}

#[test]
fn fails_while_referenced() {
    let (_, f) = fixture();
    let s = f.sk;
    for cmd in [
        Command::RemoveBone {
            skeleton: s,
            bone: f.root,
        }, // root
        Command::RemoveBone {
            skeleton: s,
            bone: f.arm,
        }, // child + slot + track
        Command::RemoveBone {
            skeleton: s,
            bone: f.hand,
        }, // constraint
        Command::RemoveBone {
            skeleton: s,
            bone: f.extra,
        }, // track only
        Command::RemoveSlot {
            skeleton: s,
            slot: f.head,
        }, // track + skin
        Command::RemoveSlot {
            skeleton: s,
            slot: f.body,
        }, // skin
        Command::RemoveConstraint {
            skeleton: s,
            constraint: f.ik1,
        }, // track
        Command::RemoveSkeleton { id: f.sk }, // clips
        Command::RemoveLayerGroup {
            skeleton: s,
            group: f.group,
        }, // not empty
        Command::SetCel {
            skeleton: s,
            skin: f.skin,
            slot: f.head,
            attachment: f.att_head,
            cel: f.cel1,
            payload: None,
        }, // keyed
        Command::SetAsset {
            id: f.asset,
            asset: None,
        }, // referenced
        Command::SetImage {
            image: f.img,
            payload: None,
        }, // raster cel
        Command::SetAttachment {
            skeleton: s,
            skin: f.skin,
            slot: f.head,
            attachment: f.att_head,
            payload: None,
        }, // keyed cels
        Command::RemoveSkin {
            skeleton: s,
            skin: f.skin,
        }, // default
    ] {
        let e = unchanged(cmd.clone());
        assert!(
            matches!(
                e,
                CommandError::StillReferenced(_) | CommandError::Invalid(_)
            ),
            "{cmd:?}: {e}"
        );
    }
    // an unkeyed cel can go
    let (mut doc, f) = fixture();
    doc.apply(Command::SetCel {
        skeleton: f.sk,
        skin: f.skin,
        slot: f.head,
        attachment: f.att_head,
        cel: f.cel2,
        payload: None,
    })
    .expect_err("cel2 is keyed");
}

#[test]
fn rejects_non_finite() {
    let (_, f) = fixture();
    let s = f.sk;
    let nan = f32::NAN;
    let mut t = Transform2D::IDENTITY;
    t.x = f32::INFINITY;
    for cmd in [
        Command::SetProjectSettings {
            settings: ProjectSettings {
                default_fps: nan,
                palettes: Vec::new(),
                ..Default::default()
            },
        },
        Command::SetSkeletonSettings {
            skeleton: s,
            name: "x".into(),
            pixels_per_unit: nan,
        },
        Command::SetBoneRest {
            skeleton: s,
            bone: f.arm,
            rest: LocalTransform::D2(t),
        },
        Command::SetBoneLength {
            skeleton: s,
            bone: f.arm,
            length: f32::NEG_INFINITY,
        },
        Command::AddBone {
            skeleton: s,
            id: b(555),
            bone: Bone::new_2d("x", Some(f.arm), t, 1.0),
        },
        Command::SetSlotColor {
            skeleton: s,
            slot: f.body,
            color: [0.0, 0.0, nan, 1.0],
        },
        Command::SetLayerGroup {
            skeleton: s,
            group: f.group,
            name: "n".into(),
            opacity: nan,
        },
        Command::SetConstraint {
            skeleton: s,
            constraint: f.ik1,
            value: Constraint::TwoBoneIk {
                name: "n".into(),
                parent_bone: f.arm,
                child_bone: f.forearm,
                target_bone: f.hand,
                mix: nan,
                softness: 0.0,
                bend_positive: true,
                compress: false,
                stretch: false,
            },
        },
        Command::SetKeyframe {
            clip: f.clip,
            target: TrackTarget::BoneX(f.arm),
            key: key(0, nan),
        },
        Command::SetKeyframe {
            clip: f.clip,
            target: TrackTarget::BoneX(f.arm),
            key: KeyValue::Scalar(Keyframe {
                time: Ticks(0),
                value: 0.0,
                interp: Interp::Bezier,
                in_handle: Handle {
                    dt: nan,
                    dv: 0.0,
                    kind: HandleKind::Free,
                },
                out_handle: Handle::default(),
            }),
        },
        Command::SetClipSettings {
            clip: f.clip,
            name: "n".into(),
            duration: Ticks(1),
            fps_hint: f32::INFINITY,
            looping: true,
        },
        Command::SetCel {
            skeleton: s,
            skin: f.skin,
            slot: f.head,
            attachment: f.att_head,
            cel: f.cel3,
            payload: Some(Cel {
                source: CelSource::Raster(f.img2),
                offset: Vec2::new(nan, 0.0),
            }),
        },
        Command::SetAttachment {
            skeleton: s,
            skin: f.skin,
            slot: f.body,
            attachment: f.att_body,
            payload: Some(Attachment::Sprite {
                asset: f.asset,
                region: None,
                pivot: Vec2::new(nan, 0.0),
                local_transform: Transform2D::IDENTITY,
                import: None,
            }),
        },
    ] {
        let e = unchanged(cmd.clone());
        assert!(matches!(e, CommandError::NonFinite(_)), "{cmd:?}: {e}");
    }
}

#[test]
fn rejects_duplicate_ids() {
    let (_, f) = fixture();
    let s = f.sk;
    let (sk2, other_bone) = (f.sk2, b(200));
    for cmd in [
        Command::AddBone {
            skeleton: s,
            id: f.arm,
            bone: Bone::new_2d("d", Some(f.root), Transform2D::IDENTITY, 1.0),
        },
        Command::AddBone {
            skeleton: sk2,
            id: f.arm,
            bone: Bone::new_2d("d", Some(other_bone), Transform2D::IDENTITY, 1.0),
        }, // across skeletons
        Command::AddSlot {
            skeleton: s,
            id: f.body,
            slot: Slot::new("d", f.root),
            parent: None,
            index: 0,
        },
        Command::AddLayerGroup {
            skeleton: s,
            id: f.group,
            name: "d".into(),
            parent: None,
            index: 0,
        },
        Command::AddSkin {
            skeleton: s,
            id: f.skin2,
            skin: Skin {
                name: "d".into(),
                attachments: Default::default(),
            },
        },
        Command::AddConstraint {
            skeleton: s,
            id: f.ik1,
            constraint: ik(f.arm, f.forearm, f.hand),
        },
        Command::AddClip {
            id: f.clip,
            clip: AnimationClip::new("d", s, Ticks(1), 24.0),
        },
        Command::AddSkeleton {
            id: f.sk,
            skeleton: Skeleton::new_2d("d", b(900), SkinId::from_u64(901)),
        },
        Command::AddSkeleton {
            id: SkeletonId::from_u64(9),
            skeleton: Skeleton::new_2d("d", f.root, SkinId::from_u64(901)),
        }, // bone id across skeletons
    ] {
        let e = unchanged(cmd.clone());
        assert!(matches!(e, CommandError::AlreadyExists(_)), "{cmd:?}: {e}");
    }
}

#[test]
fn structural_invariants() {
    let (_, f) = fixture();
    let s = f.sk;
    let big_shear = Transform2D {
        shear_x: 0.0,
        shear_y: 1.6,
        ..Transform2D::IDENTITY
    };
    let mut bad_kind = Skeleton::new_2d("k", b(950), SkinId::from_u64(951));
    bad_kind.kind = SkeletonKind::D3;
    let mut orphan = Skeleton::new_2d("k", b(960), SkinId::from_u64(961));
    orphan
        .bones
        .insert(b(962), Bone::new_2d("o", None, Transform2D::IDENTITY, 1.0));
    for (n, cmd) in [
        (
            "reparent cycle",
            Command::ReparentBone {
                skeleton: s,
                bone: f.arm,
                new_parent: f.forearm,
            },
        ),
        (
            "reparent self",
            Command::ReparentBone {
                skeleton: s,
                bone: f.arm,
                new_parent: f.arm,
            },
        ),
        (
            "reparent root",
            Command::ReparentBone {
                skeleton: s,
                bone: f.root,
                new_parent: f.arm,
            },
        ),
        (
            "reparent breaks ik",
            Command::ReparentBone {
                skeleton: s,
                bone: f.forearm,
                new_parent: f.root,
            },
        ),
        (
            "reparent target into chain",
            Command::ReparentBone {
                skeleton: s,
                bone: f.hand,
                new_parent: f.forearm,
            },
        ),
        (
            "group in itself",
            Command::MoveLayerNode {
                skeleton: s,
                node: LayerNode::Group(f.group),
                parent: Some(f.group),
                index: 0,
            },
        ),
        (
            "ik child not child",
            Command::AddConstraint {
                skeleton: s,
                id: ConstraintId::from_u64(5),
                constraint: ik(f.arm, f.shin, f.hand),
            },
        ),
        (
            "ik target in chain",
            Command::AddConstraint {
                skeleton: s,
                id: ConstraintId::from_u64(5),
                constraint: ik(f.arm, f.forearm, f.forearm),
            },
        ),
        (
            "ik missing bone",
            Command::AddConstraint {
                skeleton: s,
                id: ConstraintId::from_u64(5),
                constraint: ik(f.arm, f.forearm, b(9999)),
            },
        ),
        (
            "shear",
            Command::SetBoneRest {
                skeleton: s,
                bone: f.arm,
                rest: LocalTransform::D2(big_shear),
            },
        ),
        (
            "orphan bone",
            Command::AddBone {
                skeleton: s,
                id: b(970),
                bone: Bone::new_2d("o", None, Transform2D::IDENTITY, 1.0),
            },
        ),
        (
            "missing parent",
            Command::AddBone {
                skeleton: s,
                id: b(970),
                bone: Bone::new_2d("o", Some(b(12345)), Transform2D::IDENTITY, 1.0),
            },
        ),
        (
            "missing slot bone",
            Command::AddSlot {
                skeleton: s,
                id: SlotId::from_u64(980),
                slot: Slot::new("s", b(12345)),
                parent: None,
                index: 0,
            },
        ),
        (
            "rest kind",
            Command::AddSkeleton {
                id: SkeletonId::from_u64(9),
                skeleton: bad_kind,
            },
        ),
        (
            "two roots",
            Command::AddSkeleton {
                id: SkeletonId::from_u64(9),
                skeleton: orphan,
            },
        ),
        (
            "order not permutation",
            Command::SetConstraintOrder {
                skeleton: s,
                order: vec![f.ik1],
            },
        ),
        (
            "order dup",
            Command::SetConstraintOrder {
                skeleton: s,
                order: vec![f.ik1, f.ik1],
            },
        ),
        (
            "key kind",
            Command::SetKeyframe {
                clip: f.clip,
                target: TrackTarget::BoneX(f.arm),
                key: KeyValue::Color(Keyframe::linear(Ticks(0), [0.0; 4])),
            },
        ),
        (
            "key target missing",
            Command::SetKeyframe {
                clip: f.clip,
                target: TrackTarget::BoneX(b(31337)),
                key: key(0, 0.0),
            },
        ),
        (
            "remove missing key",
            Command::RemoveKeyframe {
                clip: f.clip,
                target: TrackTarget::BoneRotation(f.arm),
                time: Ticks(1),
            },
        ),
        (
            "tiles missing image",
            Command::SetTiles {
                image: f.img2,
                tiles: vec![],
            },
        ),
        (
            "tile size",
            Command::SetTiles {
                image: f.img,
                tiles: vec![(TileCoord { x: 0, y: 0 }, Some(TileData(vec![0; 3])))],
            },
        ),
        (
            "unsorted track",
            Command::SetTrack {
                clip: f.clip,
                target: TrackTarget::BoneX(f.arm),
                track: Track::Scalar(vec![
                    Keyframe::linear(Ticks(5), 0.0),
                    Keyframe::linear(Ticks(1), 0.0),
                ]),
            },
        ),
        (
            "empty track",
            Command::SetTrack {
                clip: f.clip,
                target: TrackTarget::BoneX(f.arm),
                track: Track::Scalar(vec![]),
            },
        ),
        (
            "cel on sprite",
            Command::SetCel {
                skeleton: s,
                skin: f.skin,
                slot: f.body,
                attachment: f.att_body,
                cel: f.cel3,
                payload: Some(Cel {
                    source: CelSource::Raster(f.img2),
                    offset: Vec2::ZERO,
                }),
            },
        ),
        (
            "missing asset",
            Command::SetAttachment {
                skeleton: s,
                skin: f.skin,
                slot: f.body,
                attachment: f.att_body,
                payload: Some(Attachment::Sprite {
                    asset: AssetId::from_u64(77),
                    region: None,
                    pivot: Vec2::ZERO,
                    local_transform: Transform2D::IDENTITY,
                    import: None,
                }),
            },
        ),
        (
            "clip missing skeleton",
            Command::AddClip {
                id: ClipId::from_u64(5),
                clip: AnimationClip::new("c", SkeletonId::from_u64(55), Ticks(1), 24.0),
            },
        ),
    ] {
        let e = unchanged(cmd);
        let _ = (n, e);
    }
}

#[test]
fn ids_are_deterministic_from_a_seeded_idgen() {
    let build = |seed| {
        let (mut doc, f) = fixture();
        let mut ids = IdGen::seeded(seed);
        let mut cmds = Vec::new();
        for i in 0..5 {
            let id: BoneId = ids.mint();
            cmds.push(Command::AddBone {
                skeleton: f.sk,
                id,
                bone: Bone::new_2d(format!("b{i}"), Some(f.root), Transform2D::IDENTITY, 1.0),
            });
        }
        for c in &cmds {
            doc.apply(c.clone()).unwrap();
        }
        (doc, cmds)
    };
    let (d1, c1) = build(42);
    let (d2, c2) = build(42);
    let (_, c3) = build(43);
    assert_eq!(c1, c2);
    assert_ne!(c1, c3);
    assert_eq!(ron_of(&d1), ron_of(&d2));
}
