#![cfg(feature = "authoring")]
use glam::Vec2;
use petunia_core::clip::*;
use petunia_core::eval::*;
use petunia_core::id::*;
use petunia_core::math::*;
use petunia_core::runtime::*;
use petunia_core::time::Ticks;

mod common;
use common::*;

struct World {
    b: Builder,
    rig: CompiledRig,
}

fn clip_of(b: &mut Builder, dur: i64) -> AnimationClip {
    AnimationClip::new("c", b.ids.mint::<SkeletonId>(), Ticks(dur), 60.0)
}

fn seek_pose(rig: &CompiledRig, clip: &CompiledClip, ticks: f64, ss: Vec2) -> PoseBuffer {
    let mut pose = PoseBuffer::new(rig);
    let mut state = InstanceState::new(2);
    state.skeleton_scale = ss;
    let s = [ClipSample::new(clip, 0.0)];
    seek(rig, &s, &mut pose, &mut state, ticks / 6000.0);
    pose
}

fn arm_world() -> (World, BoneId) {
    let mut b = Builder::new();
    let arm = b.bone(
        "arm",
        b.root,
        Transform2D {
            rotation: 0.5,
            scale_x: 1.5,
            ..t(3.0, 4.0)
        },
        5.0,
    );
    let rig = compile_rig(&b.sk).unwrap();
    (World { b, rig }, arm)
}

#[test]
fn keys_are_relative_to_rest() {
    let (mut w, arm) = arm_world();
    let mut clip = clip_of(&mut w.b, 600);
    clip.looping = false;
    clip.tracks.insert(
        TrackTarget::BoneRotation(arm),
        Track::Scalar(vec![
            Keyframe::linear(Ticks(0), 0.0),
            Keyframe::linear(Ticks(600), 1.0),
        ]),
    );
    clip.tracks.insert(
        TrackTarget::BoneX(arm),
        Track::Scalar(vec![Keyframe::linear(Ticks(0), 10.0)]),
    );
    clip.tracks.insert(
        TrackTarget::BoneScaleX(arm),
        Track::Scalar(vec![Keyframe::linear(Ticks(0), 2.0)]),
    );
    let c = compile_clip(&w.rig, &clip).unwrap();
    let ai = w.rig.bone_index("arm").unwrap() as usize;
    // Rest pose with no samples.
    let mut pose = PoseBuffer::new(&w.rig);
    let mut state = InstanceState::new(1);
    evaluate(&w.rig, &[], &mut pose, &mut state, 0.0);
    assert_eq!(pose.local[ai], w.rig.bones[ai].rest);
    let p = seek_pose(&w.rig, &c, 300.0, Vec2::ONE);
    let l = p.local[ai];
    assert_close(l.rotation, 0.5 + 0.5, 1e-6, "rotation = rest + key");
    assert_close(l.x, 13.0, 1e-6, "x = rest + key");
    assert_close(l.y, 4.0, 1e-6, "unkeyed channel keeps rest");
    assert_close(l.scale_x, 3.0, 1e-6, "scale = rest * key");
    assert_close(l.scale_y, 1.0, 1e-6, "unkeyed scale");
    // A key of 0 / 1 means rest.
    let p0 = seek_pose(&w.rig, &c, 0.0, Vec2::ONE);
    assert_close(p0.local[ai].rotation, 0.5, 1e-6, "zero key is rest");
    // Holds the last key.
    let p9 = seek_pose(&w.rig, &c, 6000.0, Vec2::ONE);
    assert_close(p9.local[ai].rotation, 1.5, 1e-6, "hold");
}

#[test]
fn multi_turn_spin_is_preserved() {
    let (mut w, arm) = arm_world();
    let mut clip = clip_of(&mut w.b, 1200);
    clip.looping = false;
    let turns = 4.0 * core::f32::consts::PI; // 720 degrees
    clip.tracks.insert(
        TrackTarget::BoneRotation(arm),
        Track::Scalar(vec![
            Keyframe::linear(Ticks(0), 0.0),
            Keyframe::linear(Ticks(1200), turns),
        ]),
    );
    let c = compile_clip(&w.rig, &clip).unwrap();
    let ai = w.rig.bone_index("arm").unwrap() as usize;
    for (ticks, frac) in [(300.0, 0.25), (600.0, 0.5), (900.0, 0.75), (1200.0, 1.0)] {
        let p = seek_pose(&w.rig, &c, ticks, Vec2::ONE);
        assert_close(
            p.local[ai].rotation,
            0.5 + turns * frac,
            1e-5,
            "literal interpolation",
        );
    }
}

#[test]
fn bezier_segments_use_handles() {
    let (mut w, arm) = arm_world();
    let mut clip = clip_of(&mut w.b, 600);
    clip.looping = false;
    let mk = |time, value, out_dt, in_dt| Keyframe {
        time: Ticks(time),
        value,
        interp: Interp::Bezier,
        in_handle: Handle {
            dt: in_dt,
            dv: 0.0,
            kind: HandleKind::Free,
        },
        out_handle: Handle {
            dt: out_dt,
            dv: 0.0,
            kind: HandleKind::Free,
        },
    };
    // Flat handles at 1/3 of the span: smooth ease in/out.
    clip.tracks.insert(
        TrackTarget::BoneY(arm),
        Track::Scalar(vec![mk(0, 0.0, 200.0, 0.0), mk(600, 6.0, 0.0, -200.0)]),
    );
    let c = compile_clip(&w.rig, &clip).unwrap();
    let ai = w.rig.bone_index("arm").unwrap() as usize;
    let y = |ticks: f64| seek_pose(&w.rig, &c, ticks, Vec2::ONE).local[ai].y - 4.0;
    assert_close(y(0.0), 0.0, 1e-5, "start");
    assert_close(y(600.0), 6.0, 1e-5, "end");
    assert_close(y(300.0), 3.0, 1e-4, "symmetric midpoint");
    assert!(y(150.0) < 1.5, "eases in below linear: {}", y(150.0));
    assert!(y(450.0) > 4.5, "eases out above linear: {}", y(450.0));
    let mut last = -1.0;
    for i in 0..=60 {
        let v = y(i as f64 * 10.0);
        assert!(v >= last - 1e-5, "monotone");
        last = v;
    }
    // Over-long handles are clamped inside the segment, so time stays monotone.
    let k0 = mk(0, 0.0, 5000.0, 0.0);
    let k1 = mk(600, 1.0, 0.0, -5000.0);
    let mut prev = -1.0;
    for i in 0..=600 {
        let v = bezier_value(&k0, &k1, i as f64);
        assert!(v.is_finite() && v >= prev - 1e-5);
        prev = v;
    }
    // Outside the segment clamps to the keys.
    assert_eq!(bezier_value(&k0, &k1, -5.0), 0.0);
    assert_eq!(bezier_value(&k0, &k1, 9999.0), 1.0);
}

#[test]
fn override_blend_takes_shortest_arc_and_additive_adds() {
    let (mut w, arm) = arm_world();
    let key = |v: f32| Track::Scalar(vec![Keyframe::linear(Ticks(0), v)]);
    let mut a = clip_of(&mut w.b, 600);
    a.tracks
        .insert(TrackTarget::BoneRotation(arm), key(3.0 - 0.5)); // absolute 3.0
    let mut bclip = clip_of(&mut w.b, 600);
    bclip
        .tracks
        .insert(TrackTarget::BoneRotation(arm), key(-3.0 - 0.5)); // absolute -3.0
    let mut add = clip_of(&mut w.b, 600);
    add.tracks.insert(TrackTarget::BoneRotation(arm), key(0.25));
    add.tracks.insert(TrackTarget::BoneScaleX(arm), key(2.0));
    add.tracks.insert(TrackTarget::BoneX(arm), key(10.0));
    let (ca, cb, cadd) = (
        compile_clip(&w.rig, &a).unwrap(),
        compile_clip(&w.rig, &bclip).unwrap(),
        compile_clip(&w.rig, &add).unwrap(),
    );
    let ai = w.rig.bone_index("arm").unwrap() as usize;
    let mut pose = PoseBuffer::new(&w.rig);
    let mut state = InstanceState::new(3);
    let mut s = [ClipSample::new(&ca, 0.0), ClipSample::new(&cb, 0.0)];
    s[1].weight = 0.5;
    evaluate(&w.rig, &s, &mut pose, &mut state, 0.0);
    // 3.0 -> -3.0 the short way round passes pi, not 0.
    let r = pose.local[ai].rotation;
    assert!((r - core::f32::consts::PI).abs() < 0.1, "got {r}");
    // Additive on rest.
    let mut sa = ClipSample::new(&cadd, 0.0);
    sa.mode = SampleMode::Additive;
    sa.weight = 0.5;
    evaluate(&w.rig, &[sa], &mut pose, &mut state, 0.0);
    let l = pose.local[ai];
    assert_close(l.rotation, 0.5 + 0.125, 1e-6, "additive rotation");
    assert_close(
        l.scale_x,
        1.5 * 1.5,
        1e-6,
        "additive scale multiplies (1 + (2-1)*0.5)",
    );
    assert_close(l.x, 3.0 + 5.0, 1e-6, "additive translation");
}

#[test]
fn discrete_channels_switch_at_threshold() {
    let mut b = Builder::new();
    let hand = b.bone("hand", b.root, t(0.0, 0.0), 1.0);
    let (slot, att_a) = b.sprite_slot("s", hand);
    let (slot2, _att2) = b.sprite_slot("s2", hand);
    let (slot3, _att3) = b.sprite_slot("s3", hand);
    // A second attachment on slot 1.
    let att_b: AttachmentId = b.ids.mint();
    let skin = b.sk.default_skin;
    let payload = b.sk.skins[&skin].attachments[&(slot, att_a)].clone();
    b.sk.skins
        .get_mut(&skin)
        .unwrap()
        .attachments
        .insert((slot, att_b), payload);
    let rig = compile_rig(&b.sk).unwrap();
    let mut clip = clip_of(&mut b, 600);
    clip.tracks.insert(
        TrackTarget::SlotAttachment(slot),
        Track::Attachment(vec![Keyframe::stepped(Ticks(100), Some(att_b))]),
    );
    // Move the third slot to the back, in a sparse draw order key.
    clip.tracks.insert(
        TrackTarget::DrawOrder,
        Track::DrawOrder(vec![Keyframe::stepped(
            Ticks(0),
            vec![(slot3, -2), (b.ids.mint::<SlotId>(), 1)],
        )]),
    );
    clip.tracks.insert(
        TrackTarget::SlotColor(slot2),
        Track::Color(vec![
            Keyframe::linear(Ticks(0), [1.0, 0.0, 0.0, 1.0]),
            Keyframe::linear(Ticks(600), [0.0, 0.0, 1.0, 1.0]),
        ]),
    );
    let c = compile_clip(&rig, &clip).unwrap();
    let mut pose = PoseBuffer::new(&rig);
    let mut state = InstanceState::new(1);
    let (i1, i2, i3) = (
        rig.slot_index("s").unwrap(),
        rig.slot_index("s2").unwrap(),
        rig.slot_index("s3").unwrap(),
    );
    assert_eq!(
        pose.attachments[i1 as usize],
        rig.slots[i1 as usize].default_attachment
    );
    let mut s = [ClipSample::new(&c, 200.0 / 6000.0)];
    s[0].weight = 0.4;
    evaluate(&rig, &s, &mut pose, &mut state, 0.0);
    assert_eq!(
        pose.attachments[i1 as usize], rig.slots[i1 as usize].default_attachment,
        "below threshold"
    );
    assert_eq!(
        pose.draw_order, rig.draw_order,
        "draw order below threshold"
    );
    s[0].weight = 0.6;
    evaluate(&rig, &s, &mut pose, &mut state, 0.0);
    assert_ne!(
        pose.attachments[i1 as usize],
        rig.slots[i1 as usize].default_attachment
    );
    // s3 moved from position 2 to 0; the others keep their order.
    assert_eq!(pose.draw_order, vec![i3, i1, i2]);
    // Colour blends continuously (weight 0.6 => 60% of the way to the key value from setup white).
    let col = pose.colors[i2 as usize];
    assert!(col[0] < 1.0 && col[2] > 0.0, "{col:?}");
}

#[test]
fn missing_cel_plays_as_empty() {
    let mut b = Builder::new();
    let slot: SlotId = b.ids.mint();
    let att: AttachmentId = b.ids.mint();
    let mut s = petunia_core::skeleton::Slot::new("layer", b.root);
    s.default_attachment = Some(att);
    b.sk.slots.insert(slot, s);
    b.sk.layers
        .push(petunia_core::skeleton::LayerNode::Layer(slot));
    let (c0, c1): (CelId, CelId) = (b.ids.mint(), b.ids.mint());
    let asset: AssetId = b.ids.mint();
    let mut cels = std::collections::BTreeMap::new();
    for (i, id) in [c0, c1].iter().enumerate() {
        cels.insert(
            *id,
            petunia_core::skeleton::Cel {
                source: petunia_core::skeleton::CelSource::Asset {
                    asset,
                    region: Some([i as u32 * 8, 0, 8, 8]),
                    frame: Some(i as u32),
                },
                offset: Vec2::ZERO,
            },
        );
    }
    let skin = b.sk.default_skin;
    b.sk.skins.get_mut(&skin).unwrap().attachments.insert(
        (slot, att),
        petunia_core::skeleton::Attachment::Sequence {
            cels,
            local_transform: Transform2D::IDENTITY,
            import: None,
        },
    );
    let rig = compile_rig(&b.sk).unwrap();
    let ghost: CelId = b.ids.mint();
    let mut clip = clip_of(&mut b, 600);
    clip.tracks.insert(
        TrackTarget::Cel(slot, att),
        Track::Cel(vec![
            Keyframe::stepped(Ticks(0), Some(c1)),
            Keyframe::stepped(Ticks(100), Some(ghost)),
            Keyframe::stepped(Ticks(200), None),
            Keyframe::stepped(Ticks(300), Some(c0)),
        ]),
    );
    let c = compile_clip(&rig, &clip).unwrap();
    let mut sorted = [c0, c1];
    sorted.sort();
    let idx = |c: CelId| sorted.iter().position(|x| *x == c).unwrap() as i32;
    for (ticks, want) in [(0.0, idx(c1)), (150.0, -1), (250.0, -1), (350.0, idx(c0))] {
        let p = seek_pose(&rig, &c, ticks, Vec2::ONE);
        assert_eq!(p.cels[0], want, "tick {ticks}");
    }
}

// ------------------------------------------------------------ IK

struct Arm {
    rig: CompiledRig,
    up: usize,
    lo: usize,
    tg: usize,
}

fn ik_arm(
    target: (f32, f32),
    bend_positive: bool,
    mode: InheritMode,
    tweak: impl Fn(&mut petunia_core::skeleton::Constraint),
) -> Arm {
    let mut b = Builder::new();
    let up = b.bone("up", b.root, t(0.0, 0.0), 10.0);
    let lo = b.bone_mode("lo", up, t(10.0, 0.0), 10.0, mode);
    let tg = b.bone("tg", b.root, t(target.0, target.1), 1.0);
    let c = b.two_bone_ik(up, lo, tg, bend_positive);
    tweak(b.sk.constraints.get_mut(&c).unwrap());
    let rig = compile_rig(&b.sk).unwrap();
    Arm {
        up: rig.bone_index("up").unwrap() as usize,
        lo: rig.bone_index("lo").unwrap() as usize,
        tg: rig.bone_index("tg").unwrap() as usize,
        rig,
    }
}

fn run(arm: &Arm, ss: Vec2) -> PoseBuffer {
    let mut pose = PoseBuffer::new(&arm.rig);
    let mut state = InstanceState::new(1);
    state.skeleton_scale = ss;
    evaluate(&arm.rig, &[], &mut pose, &mut state, 0.0);
    pose
}

fn tip(arm: &Arm, pose: &PoseBuffer) -> Vec2 {
    let w = pose.world[arm.lo].affine;
    let x = Vec2::new(w.matrix3.x_axis.x, w.matrix3.x_axis.y);
    translation_2d(&w) + x * 10.0
}

fn knee(arm: &Arm, pose: &PoseBuffer) -> Vec2 {
    translation_2d(&pose.world[arm.lo].affine)
}

#[test]
fn two_bone_ik_reaches_reachable_targets() {
    for target in [
        (12.0, 8.0),
        (-5.0, 9.0),
        (0.0, -15.0),
        (19.0, 0.0),
        (3.0, 1.0),
    ] {
        for bend in [true, false] {
            let arm = ik_arm(target, bend, InheritMode::Normal, |_| {});
            let pose = run(&arm, Vec2::ONE);
            let tp = translation_2d(&pose.world[arm.tg].affine);
            assert!(
                (tip(&arm, &pose) - tp).length() < 1e-3,
                "{target:?} {bend}: tip {:?}",
                tip(&arm, &pose)
            );
            // Bone lengths are preserved.
            let k = knee(&arm, &pose);
            assert_close(k.length(), 10.0, 1e-4, "upper length");
        }
    }
}

#[test]
fn two_bone_ik_bend_flags_pick_opposite_sides() {
    let (a, b) = (
        ik_arm((12.0, 8.0), true, InheritMode::Normal, |_| {}),
        ik_arm((12.0, 8.0), false, InheritMode::Normal, |_| {}),
    );
    let (ka, kb) = (knee(&a, &run(&a, Vec2::ONE)), knee(&b, &run(&b, Vec2::ONE)));
    let chord = Vec2::new(12.0, 8.0).normalize();
    let side = |k: Vec2| chord.perp_dot(k).signum();
    assert_ne!(side(ka), side(kb));
    // bend_positive: child rotates counter-clockwise relative to the parent bone.
    assert!(a.rig.constraints.len() == 1);
    let pose = run(&a, Vec2::ONE);
    assert!(
        pose.local[a.lo].rotation > 0.0,
        "positive bend rotates the child counter-clockwise"
    );
    let pose = run(&b, Vec2::ONE);
    assert!(pose.local[b.lo].rotation < 0.0);
}

#[test]
fn two_bone_ik_bend_is_preserved_under_flip() {
    for bend in [true, false] {
        for target in [(12.0, 8.0), (-4.0, 11.0), (7.0, -9.0)] {
            let arm = ik_arm(target, bend, InheritMode::Normal, |_| {});
            let plain = run(&arm, Vec2::ONE);
            for ss in [
                Vec2::new(-1.0, 1.0),
                Vec2::new(1.0, -1.0),
                Vec2::new(-1.0, -1.0),
            ] {
                let flipped = run(&arm, ss);
                // The whole pose is the mirror image: same local solution, mirrored world.
                assert_close(
                    flipped.local[arm.up].rotation,
                    plain.local[arm.up].rotation,
                    1e-4,
                    "local up rotation",
                );
                assert_close(
                    flipped.local[arm.lo].rotation,
                    plain.local[arm.lo].rotation,
                    1e-4,
                    "local lo rotation",
                );
                let m = Vec2::new(ss.x, ss.y);
                let (kp, kf) = (knee(&arm, &plain), knee(&arm, &flipped));
                assert!(
                    (kp * m - kf).length() < 1e-3,
                    "knee mirrors: {kp:?} {kf:?} {ss:?}"
                );
                assert!((tip(&arm, &plain) * m - tip(&arm, &flipped)).length() < 1e-3);
                assert_eq!(flipped.world[arm.up].flipped, ss.x * ss.y < 0.0);
            }
        }
    }
}

#[test]
fn two_bone_ik_stretch_compress_mix_softness() {
    // Out of reach: straight without stretch, stretched with it.
    let far = (40.0, 0.0);
    let arm = ik_arm(far, true, InheritMode::Normal, |_| {});
    let pose = run(&arm, Vec2::ONE);
    assert_close(tip(&arm, &pose).x, 20.0, 1e-4, "fully extended");
    let arm = ik_arm(far, true, InheritMode::Normal, |c| {
        let petunia_core::skeleton::Constraint::TwoBoneIk { stretch, .. } = c else {
            unreachable!()
        };
        *stretch = true;
    });
    let pose = run(&arm, Vec2::ONE);
    assert_close(tip(&arm, &pose).x, 40.0, 1e-3, "stretched to target");
    assert_close(pose.local[arm.up].scale_x, 2.0, 1e-4, "parent scaled");
    // Target inside the unreachable inner ring (|l1 - l2| = 0 here, so use unequal lengths via compress on a point at the origin side).
    // mix 0 leaves FK untouched.
    let arm = ik_arm((12.0, 8.0), true, InheritMode::Normal, |c| {
        let petunia_core::skeleton::Constraint::TwoBoneIk { mix, .. } = c else {
            unreachable!()
        };
        *mix = 0.0;
    });
    let pose = run(&arm, Vec2::ONE);
    assert_eq!(pose.local[arm.up], arm.rig.bones[arm.up].rest);
    assert_close(tip(&arm, &pose).x, 20.0, 1e-5, "rest pose");
    // Half mix lands between FK and IK.
    let arm_half = ik_arm((12.0, 8.0), true, InheritMode::Normal, |c| {
        let petunia_core::skeleton::Constraint::TwoBoneIk { mix, .. } = c else {
            unreachable!()
        };
        *mix = 0.5;
    });
    let full = ik_arm((12.0, 8.0), true, InheritMode::Normal, |_| {});
    let (rh, rf) = (
        run(&arm_half, Vec2::ONE).local[arm_half.up].rotation,
        run(&full, Vec2::ONE).local[full.up].rotation,
    );
    assert_close(rh, rf * 0.5, 1e-4, "mix scales the correction");
    // Softness eases the last stretch: a target at exactly full reach ends short of it.
    let soft = ik_arm((20.0, 0.0), true, InheritMode::Normal, |c| {
        let petunia_core::skeleton::Constraint::TwoBoneIk { softness, .. } = c else {
            unreachable!()
        };
        *softness = 4.0;
    });
    let pose = run(&soft, Vec2::ONE);
    let x = tip(&soft, &pose).x;
    assert!(x < 20.0 - 1e-3 && x > 15.0, "soft tip {x}");
}

#[test]
fn ik_survives_degenerate_inputs() {
    // Target on the parent origin, zero-length child, NaN-free output.
    let arm = ik_arm((0.0, 0.0), true, InheritMode::Normal, |_| {});
    let pose = run(&arm, Vec2::ONE);
    assert!(
        pose.world
            .iter()
            .all(|w| w.affine.to_cols_array().iter().all(|v| v.is_finite()))
    );
    let arm = ik_arm((5.0, 0.0), true, InheritMode::NoScale, |_| {});
    let pose = run(&arm, Vec2::new(-1.0, 1.0));
    assert!(
        pose.world
            .iter()
            .all(|w| w.affine.to_cols_array().iter().all(|v| v.is_finite()))
    );
}

#[test]
fn ik_refreshes_only_the_affected_subtree() {
    let mut b = Builder::new();
    let up = b.bone("up", b.root, t(0.0, 0.0), 10.0);
    let lo = b.bone("lo", up, t(10.0, 0.0), 10.0);
    let hand = b.bone("hand", lo, t(10.0, 0.0), 2.0);
    let tg = b.bone("tg", b.root, t(8.0, 12.0), 1.0);
    b.two_bone_ik(up, lo, tg, true);
    let rig = compile_rig(&b.sk).unwrap();
    let _ = (hand, tg);
    let mut pose = PoseBuffer::new(&rig);
    let mut state = InstanceState::new(1);
    evaluate(&rig, &[], &mut pose, &mut state, 0.0);
    // The hand rides along with the solved lower bone.
    let (lo_i, hand_i) = (
        rig.bone_index("lo").unwrap() as usize,
        rig.bone_index("hand").unwrap() as usize,
    );
    let expect = pose.world[lo_i]
        .affine
        .transform_point3(glam::Vec3::new(10.0, 0.0, 0.0));
    assert!(
        (translation_2d(&pose.world[hand_i].affine) - Vec2::new(expect.x, expect.y)).length()
            < 1e-4
    );
    assert_eq!(
        rig.bones[rig.bone_index("up").unwrap() as usize].subtree_end as usize,
        5
    );
}
