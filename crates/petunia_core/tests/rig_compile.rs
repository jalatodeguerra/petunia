#![cfg(feature = "authoring")]
use petunia_core::clip::*;
use petunia_core::id::*;
use petunia_core::runtime::*;
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;

mod common;
use common::*;

#[test]
fn preorder_parent_before_child_and_subtree_end() {
    let mut b = Builder::new();
    // root -> (a -> (a1, a2), z -> z1); sibling order is by name.
    let z = b.bone("z", b.root, t(0.0, 0.0), 1.0);
    let a = b.bone("a", b.root, t(0.0, 0.0), 1.0);
    let _z1 = b.bone("z1", z, t(0.0, 0.0), 1.0);
    let a2 = b.bone("a2", a, t(0.0, 0.0), 1.0);
    let _a1 = b.bone("a1", a, t(0.0, 0.0), 1.0);
    let _deep = b.bone("deep", a2, t(0.0, 0.0), 1.0);
    let rig = compile_rig(&b.sk).unwrap();
    let names: Vec<&str> = rig.bones.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["root", "a", "a1", "a2", "deep", "z", "z1"]);
    for (i, bone) in rig.bones.iter().enumerate() {
        if let Some(p) = bone.parent {
            assert!((p as usize) < i);
            assert!(i < rig.bones[p as usize].subtree_end as usize);
            assert!(bone.subtree_end <= rig.bones[p as usize].subtree_end);
        }
        // Everything inside [i, end) descends from i; nothing outside does.
        for j in 0..rig.bones.len() {
            let mut cur = Some(j as u16);
            let mut desc = false;
            while let Some(c) = cur {
                if c as usize == i {
                    desc = true;
                    break;
                }
                cur = rig.bones[c as usize].parent;
            }
            assert_eq!(
                desc,
                (i..bone.subtree_end as usize).contains(&j),
                "bone {i} vs {j}"
            );
        }
    }
    assert_eq!(rig.bones[0].subtree_end, 7);
    assert_eq!(rig.bone_index("deep"), Some(4));
    assert_eq!(rig.bone_index("nope"), None);
}

#[test]
fn rejects_cycles_and_dangling_ids() {
    // Cycle among non-root bones.
    let mut b = Builder::new();
    let x = b.bone("x", b.root, t(0.0, 0.0), 1.0);
    let y = b.bone("y", x, t(0.0, 0.0), 1.0);
    b.sk.bones.get_mut(&x).unwrap().parent = Some(y);
    assert!(matches!(compile_rig(&b.sk), Err(CompileError::Cycle(_))));

    // Self-parent.
    let mut b = Builder::new();
    let x = b.bone("x", b.root, t(0.0, 0.0), 1.0);
    b.sk.bones.get_mut(&x).unwrap().parent = Some(x);
    assert!(matches!(compile_rig(&b.sk), Err(CompileError::Cycle(_))));

    // Dangling parent.
    let mut b = Builder::new();
    let ghost: BoneId = b.ids.mint();
    let x = b.bone("x", b.root, t(0.0, 0.0), 1.0);
    b.sk.bones.get_mut(&x).unwrap().parent = Some(ghost);
    assert!(matches!(
        compile_rig(&b.sk),
        Err(CompileError::DanglingParent { .. })
    ));

    // Missing root, root with parent, second root.
    let mut b = Builder::new();
    b.sk.root_bone = b.ids.mint();
    assert!(matches!(
        compile_rig(&b.sk),
        Err(CompileError::MissingRoot(_))
    ));
    let mut b = Builder::new();
    let x = b.bone("x", b.root, t(0.0, 0.0), 1.0);
    b.sk.bones.get_mut(&b.root).unwrap().parent = Some(x);
    assert!(matches!(
        compile_rig(&b.sk),
        Err(CompileError::RootHasParent(_))
    ));
    let mut b = Builder::new();
    let x = b.bone("x", b.root, t(0.0, 0.0), 1.0);
    b.sk.bones.get_mut(&x).unwrap().parent = None;
    assert!(matches!(
        compile_rig(&b.sk),
        Err(CompileError::MultipleRoots(_))
    ));

    // Dangling slot bone.
    let mut b = Builder::new();
    let (slot, _) = b.sprite_slot("s", b.root);
    let ghost: BoneId = b.ids.mint();
    b.sk.slots.get_mut(&slot).unwrap().bone = ghost;
    assert!(matches!(
        compile_rig(&b.sk),
        Err(CompileError::DanglingSlotBone { .. })
    ));

    // Dangling constraint bone / bad order / chain shape.
    let mut b = Builder::new();
    let up = b.bone("up", b.root, t(0.0, 0.0), 10.0);
    let lo = b.bone("lo", up, t(10.0, 0.0), 10.0);
    let tg = b.bone("tg", b.root, t(5.0, 5.0), 1.0);
    let c = b.two_bone_ik(up, lo, tg, true);
    assert!(compile_rig(&b.sk).is_ok());
    let ghost: BoneId = b.ids.mint();
    let mut bad = b.sk.clone();
    if let Some(Constraint::TwoBoneIk { target_bone, .. }) = bad.constraints.get_mut(&c) {
        *target_bone = ghost;
    }
    assert!(matches!(
        compile_rig(&bad),
        Err(CompileError::ConstraintDanglingBone { .. })
    ));
    let mut bad = b.sk.clone();
    bad.constraint_order.clear();
    assert!(matches!(
        compile_rig(&bad),
        Err(CompileError::ConstraintOrder)
    ));
    let mut bad = b.sk.clone();
    if let Some(Constraint::TwoBoneIk { child_bone, .. }) = bad.constraints.get_mut(&c) {
        *child_bone = tg;
    }
    assert!(matches!(
        compile_rig(&bad),
        Err(CompileError::IkChildNotChildOfParent(_))
    ));
    let mut bad = b.sk.clone();
    if let Some(Constraint::TwoBoneIk { target_bone, .. }) = bad.constraints.get_mut(&c) {
        *target_bone = lo;
    }
    assert!(matches!(
        compile_rig(&bad),
        Err(CompileError::IkTargetInsideChain(_))
    ));
}

#[test]
fn layer_tree_must_hold_every_slot_and_group_exactly_once() {
    let mut b = Builder::new();
    let (s1, _) = b.sprite_slot("s1", b.root);
    let (s2, _) = b.sprite_slot("s2", b.root);
    let (s3, _) = b.sprite_slot("s3", b.root);
    // Move s2 and s3 into nested groups.
    let (g_outer, g_inner): (LayerGroupId, LayerGroupId) = (b.ids.mint(), b.ids.mint());
    b.sk.layers = vec![LayerNode::Layer(s1), LayerNode::Group(g_outer)];
    b.sk.layer_groups.insert(
        g_outer,
        LayerGroup {
            name: "outer".into(),
            opacity: 0.5,
            children: vec![LayerNode::Layer(s2), LayerNode::Group(g_inner)],
        },
    );
    b.sk.layer_groups.insert(
        g_inner,
        LayerGroup {
            name: "inner".into(),
            opacity: 0.5,
            children: vec![LayerNode::Layer(s3)],
        },
    );
    let rig = compile_rig(&b.sk).unwrap();
    let names: Vec<&str> = rig.slots.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["s1", "s2", "s3"]);
    let alphas: Vec<f32> = rig.slots.iter().map(|s| s.group_alpha).collect();
    assert_eq!(alphas, [1.0, 0.5, 0.25]);
    assert_eq!(rig.draw_order, [0, 1, 2]);
    assert_eq!(b.sk.flatten_layers().len(), 3);

    let mut bad = b.sk.clone();
    bad.layers.push(LayerNode::Layer(s1));
    assert!(matches!(
        compile_rig(&bad),
        Err(CompileError::LayerSlotDuplicate(_))
    ));
    let mut bad = b.sk.clone();
    bad.layers.remove(0);
    assert!(matches!(
        compile_rig(&bad),
        Err(CompileError::LayerSlotMissing(_))
    ));
    let mut bad = b.sk.clone();
    bad.layers.push(LayerNode::Group(g_outer));
    assert!(matches!(
        compile_rig(&bad),
        Err(CompileError::LayerGroupDuplicate(_))
    ));
    let mut bad = b.sk.clone();
    bad.layer_groups
        .get_mut(&g_inner)
        .unwrap()
        .children
        .push(LayerNode::Group(g_outer));
    assert!(matches!(
        compile_rig(&bad),
        Err(CompileError::LayerGroupDuplicate(_))
    ));
    let mut bad = b.sk.clone();
    bad.layer_groups.get_mut(&g_outer).unwrap().children.pop();
    assert!(compile_rig(&bad).is_err());
    let mut bad = b.sk.clone();
    bad.layers.push(LayerNode::Group(b.ids.mint()));
    assert!(matches!(
        compile_rig(&bad),
        Err(CompileError::LayerUnknownGroup(_))
    ));
    let mut bad = b.sk.clone();
    bad.layers.push(LayerNode::Layer(b.ids.mint()));
    assert!(matches!(
        compile_rig(&bad),
        Err(CompileError::LayerUnknownSlot(_))
    ));
    let mut bad = b.sk.clone();
    let orphan: LayerGroupId = b.ids.mint();
    bad.layer_groups.insert(
        orphan,
        LayerGroup {
            name: "orphan".into(),
            opacity: 1.0,
            children: vec![],
        },
    );
    assert!(matches!(
        compile_rig(&bad),
        Err(CompileError::LayerGroupMissing(_))
    ));
}

#[test]
fn rejects_non_finite_and_bad_shear_and_missing_skin() {
    let mut b = Builder::new();
    let x = b.bone("x", b.root, t(0.0, 0.0), 1.0);
    let mut bad = b.sk.clone();
    let LocalTransform::D2(t) = &mut bad.bones.get_mut(&x).unwrap().rest;
    {
        t.x = f32::NAN;
    }
    assert!(matches!(compile_rig(&bad), Err(CompileError::NonFinite(_))));
    let mut bad = b.sk.clone();
    let LocalTransform::D2(t) = &mut bad.bones.get_mut(&x).unwrap().rest;
    {
        t.shear_y = 2.0;
    }
    assert!(matches!(
        compile_rig(&bad),
        Err(CompileError::ShearOutOfRange(_))
    ));
    let mut bad = b.sk.clone();
    bad.default_skin = b.ids.mint();
    assert!(matches!(
        compile_rig(&bad),
        Err(CompileError::MissingDefaultSkin(_))
    ));
    let mut bad = b.sk.clone();
    bad.kind = SkeletonKind::D3;
    assert!(matches!(
        compile_rig(&bad),
        Err(CompileError::KindMismatch(_))
    ));
}

#[test]
fn clip_compile_keeps_keys_relative_and_maps_ids() {
    let mut b = Builder::new();
    let arm = b.bone(
        "arm",
        b.root,
        Transform2D {
            rotation: 0.5,
            ..t(3.0, 4.0)
        },
        5.0,
    );
    let (slot, att) = b.sprite_slot("hand", arm);
    let rig = compile_rig(&b.sk).unwrap();
    let skel_id: SkeletonId = b.ids.mint();
    let mut clip = AnimationClip::new("wave", skel_id, Ticks(600), 60.0);
    clip.tracks.insert(
        TrackTarget::BoneRotation(arm),
        Track::Scalar(vec![
            Keyframe::linear(Ticks(0), 0.0),
            Keyframe::linear(Ticks(600), 1.0),
        ]),
    );
    clip.tracks.insert(
        TrackTarget::SlotAttachment(slot),
        Track::Attachment(vec![
            Keyframe::stepped(Ticks(0), Some(att)),
            Keyframe::stepped(Ticks(10), None),
        ]),
    );
    let c = compile_clip(&rig, &clip).unwrap();
    assert_eq!(c.bone_tracks.len(), 1);
    assert_eq!(c.bone_tracks[0].bone, rig.bone_index("arm").unwrap());
    assert_eq!(
        c.bone_tracks[0].keys[0].value, 0.0,
        "keys are not rebased onto rest"
    );
    assert_eq!(c.attachment_tracks[0].keys[0].value, Some(0));
    assert_eq!(c.attachment_tracks[0].keys[1].value, None);
    // Unknown bone is an error; wrong track kind is an error.
    let mut bad = clip.clone();
    bad.tracks
        .insert(TrackTarget::BoneX(b.ids.mint()), Track::Scalar(vec![]));
    assert!(matches!(
        compile_clip(&rig, &bad),
        Err(CompileError::UnknownTarget(_))
    ));
    let mut bad = clip.clone();
    bad.tracks
        .insert(TrackTarget::BoneY(arm), Track::Color(vec![]));
    assert!(matches!(
        compile_clip(&rig, &bad),
        Err(CompileError::TrackKindMismatch(_))
    ));
}

#[test]
fn cel_tracks_compile_to_stepped_index_tracks() {
    let mut b = Builder::new();
    let (slot, att) = (b.ids.mint::<SlotId>(), b.ids.mint::<AttachmentId>());
    let mut s = Slot::new("layer", b.root);
    s.default_attachment = Some(att);
    b.sk.slots.insert(slot, s);
    b.sk.layers.push(LayerNode::Layer(slot));
    let (c0, c1, c2): (CelId, CelId, CelId) = (b.ids.mint(), b.ids.mint(), b.ids.mint());
    let asset: AssetId = b.ids.mint();
    let mut cels = std::collections::BTreeMap::new();
    for (id, frame) in [(c0, 0), (c1, 1), (c2, 0)] {
        // c2 is a linked copy of frame 0's pixels.
        cels.insert(
            id,
            Cel {
                source: CelSource::Asset {
                    asset,
                    region: Some([frame * 8, 0, 8, 8]),
                    frame: Some(frame),
                },
                offset: glam::Vec2::ZERO,
            },
        );
    }
    let skin = b.sk.default_skin;
    b.sk.skins.get_mut(&skin).unwrap().attachments.insert(
        (slot, att),
        Attachment::Sequence {
            cels,
            local_transform: Transform2D::IDENTITY,
            import: None,
        },
    );
    let rig = compile_rig(&b.sk).unwrap();
    let CompiledAttachmentKind::Sequence { cels: compiled } = &rig.attachments[0].kind else {
        panic!()
    };
    assert_eq!(compiled.len(), 3);
    let mut sorted = [c0, c1, c2];
    sorted.sort();
    let idx = |c: CelId| sorted.iter().position(|x| *x == c).unwrap() as i32;
    let reg = |c: CelId| compiled[idx(c) as usize].region;
    assert_eq!(reg(c0), reg(c2), "linked cels share a region");
    assert_ne!(reg(c0), reg(c1));

    let missing: CelId = b.ids.mint();
    let mut clip = AnimationClip::new("play", b.ids.mint(), Ticks(100), 60.0);
    clip.tracks.insert(
        TrackTarget::Cel(slot, att),
        Track::Cel(vec![
            Keyframe::stepped(Ticks(0), Some(c1)),
            Keyframe::stepped(Ticks(10), None),
            Keyframe::stepped(Ticks(20), Some(missing)),
            Keyframe::stepped(Ticks(30), Some(c0)),
        ]),
    );
    let cc = compile_clip(&rig, &clip).unwrap();
    let vals: Vec<i32> = cc.cel_tracks[0].keys.iter().map(|k| k.value).collect();
    assert_eq!(vals, [idx(c1), -1, -1, idx(c0)]);
    assert!(
        cc.cel_tracks[0]
            .keys
            .iter()
            .all(|k| k.interp == Interp::Stepped)
    );
}

fn arm_rig() -> (Builder, BoneId, CompiledRig) {
    let mut b = Builder::new();
    let arm = b.bone("arm", b.root, t(3.0, 4.0), 5.0);
    let rig = compile_rig(&b.sk).unwrap();
    (b, arm, rig)
}

#[test]
fn compile_clip_rejects_unsorted_duplicate_and_non_finite_keys() {
    let (mut b, arm, _) = arm_rig();
    let (slot, att) = b.sprite_slot("hand", arm);
    let rig = compile_rig(&b.sk).unwrap();
    let sk: SkeletonId = b.ids.mint();
    let clip_with = |target: TrackTarget, track: Track| {
        let mut c = AnimationClip::new("c", sk, Ticks(600), 60.0);
        c.tracks.insert(target, track);
        c
    };
    let k = |t: i64| Keyframe::linear(Ticks(t), 1.0f32);
    let unsorted = [
        clip_with(TrackTarget::BoneX(arm), Track::Scalar(vec![k(10), k(0)])),
        clip_with(TrackTarget::BoneX(arm), Track::Scalar(vec![k(10), k(10)])),
        clip_with(
            TrackTarget::SlotColor(slot),
            Track::Color(vec![
                Keyframe::linear(Ticks(5), [1.0; 4]),
                Keyframe::linear(Ticks(5), [1.0; 4]),
            ]),
        ),
        clip_with(
            TrackTarget::SlotAttachment(slot),
            Track::Attachment(vec![
                Keyframe::stepped(Ticks(9), Some(att)),
                Keyframe::stepped(Ticks(3), None),
            ]),
        ),
        clip_with(
            TrackTarget::DrawOrder,
            Track::DrawOrder(vec![
                Keyframe::stepped(Ticks(1), vec![]),
                Keyframe::stepped(Ticks(1), vec![]),
            ]),
        ),
    ];
    for c in &unsorted {
        assert!(
            matches!(compile_clip(&rig, c), Err(CompileError::UnsortedKeys(_))),
            "{c:?}"
        );
    }
    let nan = [
        clip_with(
            TrackTarget::BoneX(arm),
            Track::Scalar(vec![Keyframe::linear(Ticks(0), f32::NAN)]),
        ),
        clip_with(
            TrackTarget::SlotColor(slot),
            Track::Color(vec![Keyframe::linear(Ticks(0), [f32::INFINITY; 4])]),
        ),
    ];
    for c in &nan {
        assert!(
            matches!(compile_clip(&rig, c), Err(CompileError::NonFinite(_))),
            "{c:?}"
        );
    }
}

#[test]
fn cel_track_of_non_default_skin_attachment_is_skipped() {
    let (mut b, arm, _) = arm_rig();
    let (slot, _att) = b.sprite_slot("hand", arm);
    let other_att: AttachmentId = b.ids.mint();
    let rig = compile_rig(&b.sk).unwrap();
    let mut clip = AnimationClip::new("c", b.ids.mint(), Ticks(100), 60.0);
    clip.tracks.insert(
        TrackTarget::Cel(slot, other_att),
        Track::Cel(vec![Keyframe::stepped(Ticks(0), None)]),
    );
    clip.tracks.insert(
        TrackTarget::BoneX(arm),
        Track::Scalar(vec![Keyframe::linear(Ticks(0), 1.0)]),
    );
    let c = compile_clip(&rig, &clip).unwrap();
    assert!(c.cel_tracks.is_empty());
    assert_eq!(c.bone_tracks.len(), 1);
}

#[cfg(feature = "runtime-json")]
#[test]
fn compiled_clips_always_load_back() {
    use petunia_core::runtime_format::v1::{clip_from_v1, clip_to_v1};
    let (mut b, arm, _) = arm_rig();
    let (slot, _) = b.sprite_slot("hand", arm);
    let rig = compile_rig(&b.sk).unwrap();
    let mut clip = AnimationClip::new("c", b.ids.mint(), Ticks(100), 60.0);
    clip.tracks.insert(
        TrackTarget::BoneX(arm),
        Track::Scalar(vec![
            Keyframe::linear(Ticks(0), 1.0),
            Keyframe::linear(Ticks(5), 2.0),
        ]),
    );
    clip.tracks.insert(
        TrackTarget::SlotColor(slot),
        Track::Color(vec![Keyframe::linear(Ticks(0), [0.5; 4])]),
    );
    let c = compile_clip(&rig, &clip).unwrap();
    assert_eq!(clip_from_v1(&clip_to_v1(&c), &rig).unwrap(), c);
}
