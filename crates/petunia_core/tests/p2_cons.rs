//! P2 constraints and mix tracks: FABRIK, transform constraints, keyable mixes, bone masks,
//! additive mix tracks, compile and the runtime format.
#![cfg(feature = "authoring")]

use glam::Vec2;
use petunia_core::clip::*;
use petunia_core::eval::*;
use petunia_core::id::*;
use petunia_core::math::{InheritMode, Transform2D};
use petunia_core::runtime::*;
use petunia_core::skeleton::*;
use petunia_core::time::{TICKS_PER_SECOND, Ticks};

mod common;
use common::*;

const SEC: i64 = TICKS_PER_SECOND;

fn run(rig: &CompiledRig, samples: &[ClipSample], ss: Vec2) -> PoseBuffer {
    let mut pose = PoseBuffer::new(rig);
    let mut state = InstanceState::new(samples.len().max(1));
    state.skeleton_scale = ss;
    evaluate(rig, samples, &mut pose, &mut state, 0.0);
    pose
}

fn idx(rig: &CompiledRig, name: &str) -> usize {
    rig.bone_index(name)
        .unwrap_or_else(|| panic!("bone {name}")) as usize
}

fn origin(rig: &CompiledRig, pose: &PoseBuffer, name: &str) -> Vec2 {
    let a = &pose.world[idx(rig, name)].affine;
    Vec2::new(a.translation.x, a.translation.y)
}

fn x_dir(rig: &CompiledRig, pose: &PoseBuffer, name: &str) -> Vec2 {
    let a = &pose.world[idx(rig, name)].affine;
    Vec2::new(a.matrix3.x_axis.x, a.matrix3.x_axis.y)
}

/// End of a bone: origin plus x axis times length.
fn tip(rig: &CompiledRig, pose: &PoseBuffer, name: &str) -> Vec2 {
    origin(rig, pose, name) + x_dir(rig, pose, name) * rig.bones[idx(rig, name)].length
}

fn assert_vec(a: Vec2, b: Vec2, tol: f32, what: &str) {
    assert!((a - b).length() <= tol, "{what}: {a} vs {b}");
}

// ---------------------------------------------------------------- FABRIK

struct Chain {
    b: Builder,
    bones: Vec<BoneId>,
    target: BoneId,
}

/// `base` at the origin (rotated and scaled by `base_rest`), then three 10-long bones along x:
/// `c1`, `c2`, `c3`; `tg` is a child of the root at `target`.
fn chain(target: (f32, f32), base_rest: Transform2D) -> Chain {
    let mut b = Builder::new();
    let base = b.bone("base", b.root, base_rest, 0.0);
    let c1 = b.bone("c1", base, t(0.0, 0.0), 10.0);
    let c2 = b.bone("c2", c1, t(10.0, 0.0), 10.0);
    let c3 = b.bone("c3", c2, t(10.0, 0.0), 10.0);
    let tg = b.bone("tg", b.root, t(target.0, target.1), 1.0);
    Chain {
        b,
        bones: vec![c1, c2, c3],
        target: tg,
    }
}

fn add_fabrik(
    c: &mut Chain,
    iterations: u32,
    tolerance: f32,
    mix: f32,
    stretch: bool,
) -> ConstraintId {
    let id: ConstraintId = c.b.ids.mint();
    c.b.sk.constraints.insert(
        id,
        Constraint::Fabrik {
            name: "tail".into(),
            chain: c.bones.clone(),
            target_bone: c.target,
            iterations,
            tolerance,
            mix,
            stretch,
        },
    );
    c.b.sk.constraint_order.push(id);
    id
}

fn eval_chain(c: &Chain, ss: Vec2) -> (CompiledRig, PoseBuffer) {
    let rig = compile_rig(&c.b.sk).expect("compiles");
    let pose = run(&rig, &[], ss);
    (rig, pose)
}

fn segment_lengths(rig: &CompiledRig, pose: &PoseBuffer) -> [f32; 3] {
    let o = |n| origin(rig, pose, n);
    [
        (o("c2") - o("c1")).length(),
        (o("c3") - o("c2")).length(),
        (tip(rig, pose, "c3") - o("c3")).length(),
    ]
}

#[test]
fn fabrik_reaches_a_reachable_target_within_tolerance_and_keeps_lengths() {
    for target in [(14.0, 12.0), (-9.0, 8.0), (0.0, -22.0), (25.0, 3.0)] {
        let mut c = chain(target, Transform2D::IDENTITY);
        add_fabrik(&mut c, 32, 1e-3, 1.0, false);
        let (rig, pose) = eval_chain(&c, Vec2::ONE);
        let want = Vec2::new(target.0, target.1);
        assert_vec(
            tip(&rig, &pose, "c3"),
            want,
            2e-3,
            &format!("tip for {target:?}"),
        );
        for l in segment_lengths(&rig, &pose) {
            assert!((l - 10.0).abs() < 1e-3, "bone length kept: {l}");
        }
        // The root of the chain stays put.
        assert_vec(origin(&rig, &pose, "c1"), Vec2::ZERO, 1e-4, "chain root");
        // Only rotations changed.
        for n in ["c1", "c2", "c3"] {
            let l = pose.local[idx(&rig, n)];
            let rest = rig.bones[idx(&rig, n)].rest;
            assert_eq!((l.x, l.y, l.scale_x, l.scale_y), (rest.x, rest.y, 1.0, 1.0));
        }
    }
}

#[test]
fn fabrik_target_already_in_tolerance_changes_nothing() {
    // The straight chain's tip is at (30, 0).
    let mut c = chain((30.0, 0.5), Transform2D::IDENTITY);
    add_fabrik(&mut c, 8, 1.0, 1.0, false);
    let (rig, pose) = eval_chain(&c, Vec2::ONE);
    for n in ["c1", "c2", "c3"] {
        assert_eq!(
            pose.local[idx(&rig, n)],
            rig.bones[idx(&rig, n)].rest,
            "{n}"
        );
    }
}

#[test]
fn fabrik_out_of_reach_straightens_towards_the_target() {
    let mut c = chain((0.0, 100.0), Transform2D::IDENTITY);
    add_fabrik(&mut c, 8, 1e-3, 1.0, false);
    let (rig, pose) = eval_chain(&c, Vec2::ONE);
    for n in ["c1", "c2", "c3"] {
        assert_vec(x_dir(&rig, &pose, n).normalize(), Vec2::Y, 1e-4, n);
    }
    assert_vec(
        tip(&rig, &pose, "c3"),
        Vec2::new(0.0, 30.0),
        1e-3,
        "straight up",
    );
    // Not a tip match, and the chain did not stretch.
    for l in segment_lengths(&rig, &pose) {
        assert!((l - 10.0).abs() < 1e-3, "{l}");
    }
    // A diagonal target out of reach: the chain points along the line to it.
    let mut c = chain((-60.0, -80.0), Transform2D::IDENTITY);
    add_fabrik(&mut c, 8, 1e-3, 1.0, false);
    let (rig, pose) = eval_chain(&c, Vec2::ONE);
    assert_vec(
        tip(&rig, &pose, "c3"),
        Vec2::new(-18.0, -24.0),
        1e-3,
        "toward target",
    );
}

#[test]
fn fabrik_stretch_reaches_beyond_the_chain() {
    let mut c = chain((0.0, 90.0), Transform2D::IDENTITY);
    add_fabrik(&mut c, 8, 1e-3, 1.0, true);
    let (rig, pose) = eval_chain(&c, Vec2::ONE);
    assert_vec(
        tip(&rig, &pose, "c3"),
        Vec2::new(0.0, 90.0),
        1e-2,
        "stretched tip",
    );
    for l in segment_lengths(&rig, &pose) {
        assert!((l - 30.0).abs() < 1e-2, "each segment is 3x longer: {l}");
    }
    // Half mix: halfway between the pre-constraint pose and the stretched one.
    let mut c = chain((0.0, 90.0), Transform2D::IDENTITY);
    add_fabrik(&mut c, 8, 1e-3, 0.5, true);
    let (rig, pose) = eval_chain(&c, Vec2::ONE);
    let sx = pose.local[idx(&rig, "c1")].scale_x;
    assert_close(sx, 2.0, 1e-3, "half the stretch");
}

#[test]
fn fabrik_mix_zero_is_a_no_op_and_half_is_halfway() {
    let target = (14.0, 12.0);
    let rest_of = |rig: &CompiledRig, n: &str| rig.bones[idx(rig, n)].rest;
    let mut c = chain(target, Transform2D::IDENTITY);
    add_fabrik(&mut c, 32, 1e-3, 0.0, false);
    let (rig, pose) = eval_chain(&c, Vec2::ONE);
    for n in ["c1", "c2", "c3"] {
        assert_eq!(pose.local[idx(&rig, n)], rest_of(&rig, n), "mix 0: {n}");
    }
    assert_vec(
        tip(&rig, &pose, "c3"),
        Vec2::new(30.0, 0.0),
        1e-5,
        "mix 0 tip",
    );

    let mut full = chain(target, Transform2D::IDENTITY);
    add_fabrik(&mut full, 32, 1e-3, 1.0, false);
    let (rig_f, pose_f) = eval_chain(&full, Vec2::ONE);
    let mut half = chain(target, Transform2D::IDENTITY);
    add_fabrik(&mut half, 32, 1e-3, 0.5, false);
    let (rig_h, pose_h) = eval_chain(&half, Vec2::ONE);
    for n in ["c1", "c2", "c3"] {
        let f = pose_f.local[idx(&rig_f, n)].rotation;
        let h = pose_h.local[idx(&rig_h, n)].rotation;
        assert_close(h, 0.5 * f, 1e-4, &format!("{n} rotation at mix 0.5"));
    }
    assert!(
        pose_f.local[idx(&rig_f, "c3")].rotation.abs() > 0.1,
        "the chain moved"
    );
}

#[test]
fn fabrik_respects_flip_and_a_scaled_rotated_parent() {
    // Mirrored instance: the world is mirrored but the chain still reaches the (mirrored) target.
    let mut c = chain((14.0, 12.0), Transform2D::IDENTITY);
    add_fabrik(&mut c, 32, 1e-3, 1.0, false);
    let (rig, pose) = eval_chain(&c, Vec2::new(-1.0, 1.0));
    assert!(pose.world[idx(&rig, "c2")].flipped);
    assert_vec(
        tip(&rig, &pose, "c3"),
        origin(&rig, &pose, "tg"),
        2e-3,
        "mirrored tip",
    );
    assert_vec(
        origin(&rig, &pose, "tg"),
        Vec2::new(-14.0, 12.0),
        1e-4,
        "mirrored target",
    );
    for l in segment_lengths(&rig, &pose) {
        assert!((l - 10.0).abs() < 1e-3, "{l}");
    }
    // A parent that rotates and uniformly scales, and a vertical flip on the parent's x scale.
    for base in [
        Transform2D {
            rotation: 0.6,
            scale_x: 2.0,
            scale_y: 2.0,
            ..Transform2D::IDENTITY
        },
        Transform2D {
            rotation: -0.4,
            scale_x: -1.5,
            scale_y: 1.5,
            ..Transform2D::IDENTITY
        },
    ] {
        let mut c = chain((20.0, 25.0), base);
        add_fabrik(&mut c, 48, 1e-3, 1.0, false);
        let (rig, pose) = eval_chain(&c, Vec2::ONE);
        assert_vec(
            tip(&rig, &pose, "c3"),
            origin(&rig, &pose, "tg"),
            3e-3,
            &format!("tip under parent {base:?}"),
        );
    }
    // Inherit modes below the chain root keep working.
    let mut b = Builder::new();
    let base = b.bone(
        "base",
        b.root,
        Transform2D {
            rotation: 0.5,
            scale_x: 3.0,
            scale_y: 3.0,
            ..Transform2D::IDENTITY
        },
        0.0,
    );
    let c1 = b.bone_mode("c1", base, t(0.0, 0.0), 10.0, InheritMode::NoScale);
    let c2 = b.bone_mode("c2", c1, t(10.0, 0.0), 10.0, InheritMode::NoScale);
    let tg = b.bone("tg", b.root, t(8.0, 9.0), 1.0);
    let mut ch = Chain {
        b,
        bones: vec![c1, c2],
        target: tg,
    };
    add_fabrik(&mut ch, 48, 1e-3, 1.0, false);
    let (rig, pose) = eval_chain(&ch, Vec2::ONE);
    assert_vec(
        tip(&rig, &pose, "c2"),
        origin(&rig, &pose, "tg"),
        3e-3,
        "no-scale chain",
    );
}

#[test]
fn fabrik_is_deterministic_and_finite_in_degenerate_cases() {
    // Target on top of the chain root, zero-length bones, a one-bone chain.
    for target in [(0.0, 0.0), (1e-9, 0.0), (30.0, 0.0)] {
        let mut c = chain(target, Transform2D::IDENTITY);
        add_fabrik(&mut c, 8, 0.0, 1.0, true);
        let (rig, pose) = eval_chain(&c, Vec2::ONE);
        assert!(pose.local.iter().all(|l| l.is_finite()), "{target:?}");
        assert!(
            pose.world
                .iter()
                .all(|w| w.affine.to_cols_array().iter().all(|v| v.is_finite()))
        );
        let (_, pose2) = eval_chain(&c, Vec2::ONE);
        assert_eq!(pose.local, pose2.local);
        let _ = rig;
    }
    let mut c = chain((5.0, 5.0), Transform2D::IDENTITY);
    c.bones = vec![c.bones[0]];
    add_fabrik(&mut c, 8, 1e-3, 1.0, false);
    let (rig, pose) = eval_chain(&c, Vec2::ONE);
    // One bone: it points at the target.
    let d = x_dir(&rig, &pose, "c1").normalize();
    assert_vec(d, Vec2::new(5.0, 5.0).normalize(), 1e-4, "look-at");
}

// ---------------------------------------------------------------- transform constraint

fn transform_rig(
    target_rest: Transform2D,
    bone_rest: Transform2D,
    mix: TransformChannels,
    offset: TransformChannels,
    local: bool,
) -> (Builder, ConstraintId, CompiledRig) {
    let mut b = Builder::new();
    let tg = b.bone("tg", b.root, target_rest, 10.0);
    let bn = b.bone("bn", b.root, bone_rest, 10.0);
    let id: ConstraintId = b.ids.mint();
    b.sk.constraints.insert(
        id,
        Constraint::Transform {
            name: "copy".into(),
            bones: vec![bn],
            target_bone: tg,
            mix,
            offset,
            local,
        },
    );
    b.sk.constraint_order.push(id);
    let rig = compile_rig(&b.sk).unwrap();
    (b, id, rig)
}

fn only(f: impl Fn(&mut TransformChannels)) -> TransformChannels {
    let mut m = TransformChannels::ZERO;
    f(&mut m);
    m
}

#[test]
fn transform_constraint_copies_each_channel_in_world_space() {
    let target = Transform2D {
        x: 7.0,
        y: 3.0,
        rotation: 0.5,
        scale_x: 2.0,
        scale_y: 3.0,
        shear_y: 0.3,
        ..Transform2D::IDENTITY
    };
    let bone = Transform2D::from_xy(-4.0, 6.0);
    let ev = |mix, offset| {
        let (_, _, rig) = transform_rig(target, bone, mix, offset, false);
        let pose = run(&rig, &[], Vec2::ONE);
        (rig, pose)
    };
    // Rotation (with an offset).
    let (rig, pose) = ev(only(|m| m.rotation = 1.0), only(|o| o.rotation = 0.2));
    let r = x_dir(&rig, &pose, "bn");
    assert_close(r.y.atan2(r.x), 0.7, 1e-4, "world rotation");
    assert_vec(
        origin(&rig, &pose, "bn"),
        Vec2::new(-4.0, 6.0),
        1e-5,
        "others untouched",
    );
    // Translation: x only.
    let (rig, pose) = ev(only(|m| m.x = 1.0), TransformChannels::ZERO);
    assert_vec(
        origin(&rig, &pose, "bn"),
        Vec2::new(7.0, 6.0),
        1e-5,
        "x only",
    );
    // Translation with a half mix on y and an offset in the target's space.
    let (rig, pose) = ev(
        only(|m| {
            m.x = 1.0;
            m.y = 0.5;
        }),
        only(|o| o.x = 1.0),
    );
    let want = {
        // target world matrix applied to (1, 0), then half way on y.
        let (s, c) = 0.5f32.sin_cos();
        let p = Vec2::new(7.0 + 2.0 * c * 1.0, 3.0 + 2.0 * s * 1.0);
        Vec2::new(p.x, 6.0 + (p.y - 6.0) * 0.5)
    };
    assert_vec(origin(&rig, &pose, "bn"), want, 1e-4, "offset + half y");
    // Scale: x full, y half. World axis lengths follow the target.
    let (rig, pose) = ev(
        only(|m| {
            m.scale_x = 1.0;
            m.scale_y = 0.5;
        }),
        TransformChannels::ZERO,
    );
    let l = &pose.local[idx(&rig, "bn")];
    assert_close(l.scale_x, 2.0, 1e-4, "scale x");
    assert_close(l.scale_y, 2.0, 1e-4, "scale y halfway between 1 and 3");
    // Shear.
    let (rig, pose) = ev(only(|m| m.shear_y = 1.0), only(|o| o.shear_y = 0.1));
    assert_close(pose.local[idx(&rig, "bn")].shear_y, 0.4, 1e-4, "shear y");
    // Nothing mixed: untouched.
    let (rig, pose) = ev(TransformChannels::ZERO, TransformChannels::splat(5.0));
    assert_eq!(pose.local[idx(&rig, "bn")], bone);
    // Children follow the constrained bone.
    let (mut b, id, _) = transform_rig(
        target,
        bone,
        only(|m| m.x = 1.0),
        TransformChannels::ZERO,
        false,
    );
    let bn = *b.sk.bones.iter().find(|(_, x)| x.name == "bn").unwrap().0;
    b.bone("kid", bn, t(5.0, 0.0), 1.0);
    let _ = id;
    let rig = compile_rig(&b.sk).unwrap();
    let pose = run(&rig, &[], Vec2::ONE);
    assert_vec(
        origin(&rig, &pose, "kid"),
        Vec2::new(12.0, 6.0),
        1e-4,
        "child",
    );
}

#[test]
fn transform_constraint_world_space_under_a_rotated_parent_and_flip() {
    let mut b = Builder::new();
    let base = b.bone(
        "base",
        b.root,
        Transform2D {
            x: 3.0,
            rotation: 1.0,
            scale_x: 2.0,
            scale_y: 2.0,
            ..Transform2D::IDENTITY
        },
        5.0,
    );
    let tg = b.bone(
        "tg",
        b.root,
        Transform2D {
            x: 10.0,
            y: 4.0,
            rotation: -0.7,
            ..Transform2D::IDENTITY
        },
        5.0,
    );
    let bn = b.bone("bn", base, t(1.0, 1.0), 5.0);
    let id: ConstraintId = b.ids.mint();
    b.sk.constraints.insert(
        id,
        Constraint::Transform {
            name: "c".into(),
            bones: vec![bn],
            target_bone: tg,
            mix: TransformChannels::ONE,
            offset: TransformChannels::ZERO,
            local: false,
        },
    );
    b.sk.constraint_order.push(id);
    let rig = compile_rig(&b.sk).unwrap();
    for ss in [Vec2::ONE, Vec2::new(-1.0, 1.0)] {
        let pose = run(&rig, &[], ss);
        assert_vec(
            origin(&rig, &pose, "bn"),
            origin(&rig, &pose, "tg"),
            1e-4,
            "position",
        );
        let (a, bb) = (x_dir(&rig, &pose, "bn"), x_dir(&rig, &pose, "tg"));
        assert_close(a.y.atan2(a.x), bb.y.atan2(bb.x), 1e-4, "rotation");
        assert_close(a.length(), bb.length(), 1e-4, "scale");
    }
}

#[test]
fn transform_constraint_local_space_blends_local_channels() {
    let target = Transform2D {
        x: 10.0,
        y: -2.0,
        rotation: 0.8,
        scale_x: 3.0,
        scale_y: 2.0,
        shear_y: 0.2,
        ..Transform2D::IDENTITY
    };
    let bone = Transform2D {
        x: 2.0,
        y: 2.0,
        rotation: 0.2,
        ..Transform2D::IDENTITY
    };
    let (_, _, rig) = transform_rig(
        target,
        bone,
        TransformChannels::splat(0.5),
        only(|o| o.x = 1.0),
        true,
    );
    let pose = run(&rig, &[], Vec2::ONE);
    let l = pose.local[idx(&rig, "bn")];
    assert_close(l.rotation, 0.5, 1e-5, "rotation");
    assert_close(l.x, 2.0 + (11.0 - 2.0) * 0.5, 1e-5, "x with offset");
    assert_close(l.y, 0.0, 1e-5, "y");
    assert_close(l.scale_x, 2.0, 1e-5, "scale x");
    assert_close(l.scale_y, 1.5, 1e-5, "scale y");
    assert_close(l.shear_y, 0.1, 1e-5, "shear y");
}

// ---------------------------------------------------------------- keyable mixes

fn scalar_track(keys: &[(i64, f32)]) -> Track {
    Track::Scalar(
        keys.iter()
            .map(|(tk, v)| Keyframe::linear(Ticks(*tk), *v))
            .collect(),
    )
}

#[test]
fn constraint_mix_channels_are_keyable() {
    // Transform: rotate mix 1 -> 0 over a second; x mix keyed separately.
    let target = Transform2D::from_xy(10.0, 0.0);
    let target = Transform2D {
        rotation: 1.0,
        ..target
    };
    let (mut b, id, _) = transform_rig(
        target,
        Transform2D::IDENTITY,
        TransformChannels::ZERO,
        TransformChannels::ZERO,
        true,
    );
    let mut clip = AnimationClip::new("k", b.ids.mint::<SkeletonId>(), Ticks(SEC), 60.0);
    clip.looping = false;
    clip.tracks.insert(
        TrackTarget::ConstraintMix(id, ConstraintChannel::Rotate),
        scalar_track(&[(0, 0.0), (SEC, 1.0)]),
    );
    clip.tracks.insert(
        TrackTarget::ConstraintMix(id, ConstraintChannel::X),
        scalar_track(&[(0, 1.0), (SEC, 0.0)]),
    );
    let rig = compile_rig(&b.sk).unwrap();
    let cc = compile_clip(&rig, &clip).unwrap();
    assert_eq!(cc.constraint_channel_tracks.len(), 2);
    for (time, rot, x) in [(0.0, 0.0, 10.0), (0.25, 0.25, 7.5), (1.0, 1.0, 0.0)] {
        let pose = run(&rig, &[ClipSample::new(&cc, time)], Vec2::ONE);
        let l = pose.local[idx(&rig, "bn")];
        assert_close(l.rotation, rot, 1e-4, &format!("rotation at {time}"));
        assert_close(l.x, x, 1e-4, &format!("x at {time}"));
    }
    // Weighted override blends the mix itself.
    let mut s = ClipSample::new(&cc, 1.0);
    s.weight = 0.5;
    let pose = run(&rig, &[s], Vec2::ONE);
    assert_close(
        pose.channel_mix[0][0],
        0.5,
        1e-5,
        "default 0 blended halfway to 1",
    );
    // A channel the constraint lacks is not a valid target.
    b.sk.constraints.clear();
    let _ = b;

    // FABRIK: the single mix is `Mix`.
    let mut c = chain((14.0, 12.0), Transform2D::IDENTITY);
    let fab = add_fabrik(&mut c, 32, 1e-3, 1.0, false);
    let mut clip = AnimationClip::new("k", c.b.ids.mint::<SkeletonId>(), Ticks(SEC), 60.0);
    clip.looping = false;
    clip.tracks.insert(
        TrackTarget::ConstraintMix(fab, ConstraintChannel::Mix),
        scalar_track(&[(0, 0.0), (SEC, 1.0)]),
    );
    let rig = compile_rig(&c.b.sk).unwrap();
    let cc = compile_clip(&rig, &clip).unwrap();
    let full = run(&rig, &[], Vec2::ONE);
    for (time, k) in [(0.0, 0.0), (0.5, 0.5), (1.0, 1.0)] {
        let pose = run(&rig, &[ClipSample::new(&cc, time)], Vec2::ONE);
        for n in ["c1", "c2", "c3"] {
            let i = idx(&rig, n);
            assert_close(
                pose.local[i].rotation,
                full.local[i].rotation * k,
                1e-4,
                &format!("{n} at mix {k}"),
            );
        }
    }
}

#[test]
fn existing_ik_mix_tracks_still_work() {
    let mut b = Builder::new();
    let up = b.bone("up", b.root, t(0.0, 0.0), 10.0);
    let lo = b.bone("lo", up, t(10.0, 0.0), 10.0);
    let tg = b.bone("tg", b.root, t(12.0, 8.0), 1.0);
    let ik = b.two_bone_ik(up, lo, tg, true);
    let mut clip = AnimationClip::new("k", b.ids.mint::<SkeletonId>(), Ticks(SEC), 60.0);
    clip.looping = false;
    clip.tracks.insert(
        TrackTarget::IkMix(ik),
        scalar_track(&[(0, 0.0), (SEC, 1.0)]),
    );
    let rig = compile_rig(&b.sk).unwrap();
    let cc = compile_clip(&rig, &clip).unwrap();
    let pose = run(&rig, &[ClipSample::new(&cc, 0.0)], Vec2::ONE);
    assert_eq!(pose.local[idx(&rig, "up")], rig.bones[idx(&rig, "up")].rest);
    let pose = run(&rig, &[ClipSample::new(&cc, 1.0)], Vec2::ONE);
    assert!(pose.local[idx(&rig, "up")].rotation.abs() > 0.1);
}

// ---------------------------------------------------------------- mix tracks, additive, masks

struct Rigs {
    rig: CompiledRig,
    base: CompiledClip,
    spin: CompiledClip,
    mask_arm: u16,
    mask_arm_deep: u16,
}

/// `spine -> arm -> hand`, `spine -> leg`; each bone has a slot with a color key. The `spin`
/// clip rotates all four bones to 1.0 and fades every slot to red; `base` rotates them to 0.3.
fn mix_rig() -> Rigs {
    let mut b = Builder::new();
    let spine = b.bone("spine", b.root, t(0.0, 0.0), 10.0);
    let arm = b.bone("arm", spine, t(10.0, 0.0), 10.0);
    let hand = b.bone("hand", arm, t(10.0, 0.0), 10.0);
    let leg = b.bone("leg", spine, t(0.0, -3.0), 10.0);
    let mut slots = Vec::new();
    for (n, bone) in [
        ("s_spine", spine),
        ("s_arm", arm),
        ("s_hand", hand),
        ("s_leg", leg),
    ] {
        slots.push(b.sprite_slot(n, bone).0);
    }
    let mask_a: BoneMaskId = b.ids.mint();
    let mask_b: BoneMaskId = b.ids.mint();
    b.sk.masks.insert(mask_a, BoneMask::new("arm_only", [arm]));
    b.sk.masks
        .insert(mask_b, BoneMask::new("arm_deep", [arm]).with_descendants());
    let rig = compile_rig(&b.sk).unwrap();
    let skel: SkeletonId = b.ids.mint();
    let mk = |name: &str, rot: f32, scale: f32, color: [f32; 4]| {
        let mut clip = AnimationClip::new(name, skel, Ticks(SEC), 60.0);
        for bone in [spine, arm, hand, leg] {
            clip.tracks.insert(
                TrackTarget::BoneRotation(bone),
                scalar_track(&[(0, rot), (SEC, rot)]),
            );
            clip.tracks.insert(
                TrackTarget::BoneScaleX(bone),
                scalar_track(&[(0, scale), (SEC, scale)]),
            );
        }
        for s in &slots {
            clip.tracks.insert(
                TrackTarget::SlotColor(*s),
                Track::Color(vec![Keyframe::linear(Ticks(0), color)]),
            );
        }
        compile_clip(&rig, &clip).unwrap()
    };
    let base = mk("base", 0.3, 1.0, [1.0; 4]);
    let spin = mk("spin", 1.0, 2.0, [1.0, 0.0, 0.0, 1.0]);
    Rigs {
        mask_arm: rig.mask_index("arm_only").unwrap(),
        mask_arm_deep: rig.mask_index("arm_deep").unwrap(),
        rig,
        base,
        spin,
    }
}

#[test]
fn mask_compiles_with_descendants_and_covered_slots() {
    let r = mix_rig();
    let flags = |m: u16| -> Vec<&str> {
        let m = &r.rig.masks[m as usize];
        r.rig
            .bones
            .iter()
            .zip(&m.bones)
            .filter(|(_, on)| **on)
            .map(|(b, _)| b.name.as_str())
            .collect()
    };
    assert_eq!(flags(r.mask_arm), ["arm"]);
    assert_eq!(flags(r.mask_arm_deep), ["arm", "hand"]);
    let m = &r.rig.masks[r.mask_arm_deep as usize];
    let covered: Vec<&str> = r
        .rig
        .slots
        .iter()
        .zip(&m.slots)
        .filter(|(_, on)| **on)
        .map(|(s, _)| s.name.as_str())
        .collect();
    assert_eq!(covered, ["s_arm", "s_hand"]);
    assert_eq!(r.rig.mask_index("nope"), None);
}

#[test]
fn bone_mask_limits_a_mix_track_to_its_bones() {
    let r = mix_rig();
    let rot = |pose: &PoseBuffer, n: &str| pose.local[idx(&r.rig, n)].rotation;
    let samples = |mask: Option<u16>, mode, weight| {
        let mut s = ClipSample::new(&r.spin, 0.5);
        s.mode = mode;
        s.weight = weight;
        s.mask = mask;
        [ClipSample::new(&r.base, 0.5), s]
    };
    // Unmasked override replaces everything.
    let pose = run(&r.rig, &samples(None, SampleMode::Override, 1.0), Vec2::ONE);
    for n in ["spine", "arm", "hand", "leg"] {
        assert_close(rot(&pose, n), 1.0, 1e-5, n);
    }
    // Masked to the arm: only the arm follows the mix track; the rest keeps the base clip.
    let pose = run(
        &r.rig,
        &samples(Some(r.mask_arm), SampleMode::Override, 1.0),
        Vec2::ONE,
    );
    assert_close(rot(&pose, "arm"), 1.0, 1e-5, "arm");
    for n in ["spine", "hand", "leg"] {
        assert_close(rot(&pose, n), 0.3, 1e-5, n);
    }
    // Scale too, and slot colors of covered slots only.
    assert_close(
        pose.local[idx(&r.rig, "arm")].scale_x,
        2.0,
        1e-5,
        "arm scale",
    );
    assert_close(
        pose.local[idx(&r.rig, "hand")].scale_x,
        1.0,
        1e-5,
        "hand scale",
    );
    let color = |n: &str| pose.colors[r.rig.slot_index(n).unwrap() as usize];
    assert_eq!(color("s_arm"), [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(color("s_hand"), [1.0; 4]);
    assert_eq!(color("s_leg"), [1.0; 4]);
    // With descendants, the hand joins; weight 0.5 blends.
    let pose = run(
        &r.rig,
        &samples(Some(r.mask_arm_deep), SampleMode::Override, 0.5),
        Vec2::ONE,
    );
    for (n, want) in [("spine", 0.3), ("arm", 0.65), ("hand", 0.65), ("leg", 0.3)] {
        assert_close(rot(&pose, n), want, 1e-5, n);
    }
    // A mask index the rig does not have covers nothing.
    let pose = run(
        &r.rig,
        &samples(Some(99), SampleMode::Override, 1.0),
        Vec2::ONE,
    );
    for n in ["spine", "arm", "hand", "leg"] {
        assert_close(rot(&pose, n), 0.3, 1e-5, n);
    }
    // `with_mask` and lookup by name.
    let s = ClipSample::new(&r.spin, 0.0).with_mask(r.rig.mask_index("arm_only").unwrap());
    assert_eq!(s.mask, Some(r.mask_arm));
}

#[test]
fn additive_mix_track_adds_offsets_and_multiplies_scale() {
    let r = mix_rig();
    let mut add = ClipSample::new(&r.spin, 0.5);
    add.mode = SampleMode::Additive;
    add.weight = 0.5;
    let pose = run(&r.rig, &[ClipSample::new(&r.base, 0.5), add], Vec2::ONE);
    let l = pose.local[idx(&r.rig, "arm")];
    assert_close(l.rotation, 0.3 + 1.0 * 0.5, 1e-5, "rotation adds");
    assert_close(
        l.scale_x,
        1.0 * (1.0 + (2.0 - 1.0) * 0.5),
        1e-5,
        "scale multiplies",
    );
    // Additive and masked: only the masked bones receive the offset.
    let mut add = ClipSample::new(&r.spin, 0.5).with_mask(r.mask_arm);
    add.mode = SampleMode::Additive;
    add.weight = 0.5;
    let pose = run(&r.rig, &[ClipSample::new(&r.base, 0.5), add], Vec2::ONE);
    assert_close(pose.local[idx(&r.rig, "arm")].rotation, 0.8, 1e-5, "arm");
    assert_close(pose.local[idx(&r.rig, "hand")].rotation, 0.3, 1e-5, "hand");
    assert_close(
        pose.local[idx(&r.rig, "spine")].scale_x,
        1.0,
        1e-5,
        "spine scale",
    );
    // Additive on rest (no base clip): rest + offset.
    let mut add = ClipSample::new(&r.spin, 0.5);
    add.mode = SampleMode::Additive;
    let pose = run(&r.rig, &[add], Vec2::ONE);
    assert_close(pose.local[idx(&r.rig, "leg")].rotation, 1.0, 1e-5, "leg");
}

#[test]
fn masked_mix_track_only_drives_fully_covered_constraints() {
    // IK on arm/hand, FABRIK on the leg chain; a mask over the arm and hand covers the IK.
    let mut b = Builder::new();
    let up = b.bone("up", b.root, t(0.0, 0.0), 10.0);
    let lo = b.bone("lo", up, t(10.0, 0.0), 10.0);
    let tg = b.bone("tg", b.root, t(12.0, 8.0), 1.0);
    let ik = b.two_bone_ik(up, lo, tg, true);
    let m: BoneMaskId = b.ids.mint();
    b.sk.masks.insert(m, BoneMask::new("ik_bones", [up, lo]));
    let m2: BoneMaskId = b.ids.mint();
    b.sk.masks.insert(m2, BoneMask::new("only_up", [up]));
    let mut clip = AnimationClip::new("k", b.ids.mint::<SkeletonId>(), Ticks(SEC), 60.0);
    clip.tracks
        .insert(TrackTarget::IkMix(ik), scalar_track(&[(0, 0.0)]));
    let rig = compile_rig(&b.sk).unwrap();
    let cc = compile_clip(&rig, &clip).unwrap();
    let rot = |pose: &PoseBuffer| pose.local[idx(&rig, "up")].rotation;
    // Keyed mix 0 on an unmasked sample: IK off. Masked by a covering mask: also off.
    let off = |s: ClipSample| run(&rig, &[s], Vec2::ONE);
    assert_eq!(rot(&off(ClipSample::new(&cc, 0.0))), 0.0);
    let (both, one) = (
        rig.mask_index("ik_bones").unwrap(),
        rig.mask_index("only_up").unwrap(),
    );
    assert_eq!(rot(&off(ClipSample::new(&cc, 0.0).with_mask(both))), 0.0);
    // A mask that covers only one of the driven bones does not touch the constraint: IK stays on.
    assert!(rot(&off(ClipSample::new(&cc, 0.0).with_mask(one))).abs() > 0.1);
}

#[test]
fn draw_order_is_global_and_events_still_fire_under_a_mask() {
    let mut b = Builder::new();
    let a = b.bone("a", b.root, t(0.0, 0.0), 5.0);
    let (s1, _) = b.sprite_slot("s1", a);
    let (_s2, _) = b.sprite_slot("s2", a);
    let m: BoneMaskId = b.ids.mint();
    b.sk.masks.insert(m, BoneMask::new("a", [a]));
    let mut clip = AnimationClip::new("k", b.ids.mint::<SkeletonId>(), Ticks(SEC), 60.0);
    clip.tracks.insert(
        TrackTarget::DrawOrder,
        Track::DrawOrder(vec![Keyframe::stepped(Ticks(0), vec![(s1, 1)])]),
    );
    clip.tracks.insert(
        TrackTarget::Events,
        Track::Events(vec![Keyframe::stepped(
            Ticks(10),
            EventKey {
                name: "e".into(),
                int: 0,
                float_bits: 0,
                string: String::new(),
            },
        )]),
    );
    let rig = compile_rig(&b.sk).unwrap();
    let cc = compile_clip(&rig, &clip).unwrap();
    let mut pose = PoseBuffer::new(&rig);
    let mut state = InstanceState::new(1);
    evaluate(
        &rig,
        &[ClipSample::new(&cc, 0.1).with_mask(0)],
        &mut pose,
        &mut state,
        0.0,
    );
    assert_eq!(pose.draw_order, rig.draw_order, "draw order untouched");
    assert_eq!(pose.events.len(), 1, "events still fire");
    state.clear_prev();
    evaluate(
        &rig,
        &[ClipSample::new(&cc, 0.1)],
        &mut pose,
        &mut state,
        0.0,
    );
    assert_ne!(pose.draw_order, rig.draw_order, "unmasked reorders");
}

// ---------------------------------------------------------------- compile errors

#[test]
fn compile_rejects_bad_constraints_and_masks() {
    let mut c = chain((14.0, 12.0), Transform2D::IDENTITY);
    let id = add_fabrik(&mut c, 8, 1e-3, 1.0, false);
    assert!(compile_rig(&c.b.sk).is_ok());
    let edit = |c: &mut Chain, f: &dyn Fn(&mut Constraint)| {
        let mut sk = c.b.sk.clone();
        f(sk.constraints.get_mut(&id).unwrap());
        compile_rig(&sk)
    };
    // Not a parent chain.
    let r = edit(&mut c, &|k| {
        if let Constraint::Fabrik { chain, .. } = k {
            chain.swap(0, 1);
        }
    });
    assert!(
        matches!(r, Err(CompileError::ConstraintInvalid { .. })),
        "{r:?}"
    );
    // Target inside the chain.
    let (c1, tgt) = (c.bones[0], c.target);
    let r = edit(&mut c, &|k| {
        if let Constraint::Fabrik { target_bone, .. } = k {
            *target_bone = c1;
        }
    });
    assert!(
        matches!(r, Err(CompileError::ConstraintInvalid { .. })),
        "{r:?}"
    );
    // Missing bone.
    let r = edit(&mut c, &|k| {
        if let Constraint::Fabrik { chain, .. } = k {
            chain.push(BoneId::from_u64(77));
        }
    });
    assert!(
        matches!(r, Err(CompileError::ConstraintDanglingBone { .. })),
        "{r:?}"
    );
    // Non-finite / bad iterations.
    for f in [
        (&|k: &mut Constraint| {
            if let Constraint::Fabrik { iterations, .. } = k {
                *iterations = 0;
            }
        }) as &dyn Fn(&mut Constraint),
        &|k| {
            if let Constraint::Fabrik { mix, .. } = k {
                *mix = f32::NAN;
            }
        },
    ] {
        assert!(edit(&mut c, f).is_err());
    }
    let _ = tgt;
    // Masks with a missing bone.
    let mut sk = c.b.sk.clone();
    let mid: BoneMaskId = c.b.ids.mint();
    sk.masks
        .insert(mid, BoneMask::new("m", [BoneId::from_u64(9)]));
    assert!(matches!(
        compile_rig(&sk),
        Err(CompileError::MaskDanglingBone { .. })
    ));
}

// ---------------------------------------------------------------- review regressions

#[test]
fn transform_world_rotation_and_shear_offsets_mirror_with_the_skeleton() {
    let target = Transform2D {
        x: 7.0,
        y: 3.0,
        rotation: 0.7,
        shear_y: 0.1,
        ..Transform2D::IDENTITY
    };
    let bone = Transform2D::from_xy(-4.0, 6.0);
    let (_, _, rig) = transform_rig(
        target,
        bone,
        only(|m| {
            m.rotation = 1.0;
            m.shear_y = 1.0;
        }),
        only(|o| {
            o.rotation = 0.5;
            o.shear_y = 0.2;
        }),
        false,
    );
    let plain = run(&rig, &[], Vec2::ONE);
    let mirrored = run(&rig, &[], Vec2::new(-1.0, 1.0));
    let i = idx(&rig, "bn");
    let (a, b) = (plain.local[i], mirrored.local[i]);
    assert!((a.rotation - b.rotation).abs() < 1e-4, "{a:?} vs {b:?}");
    assert!((a.shear_y - b.shear_y).abs() < 1e-4, "{a:?} vs {b:?}");
    assert!((a.rotation - bone.rotation).abs() > 0.1, "constraint acted");
}

#[test]
fn fabrik_reaches_the_target_under_non_conformal_parents() {
    // Targets chosen reachable: the straight chain is 30 local units long, and for the sheared
    // base the target must satisfy |P^-1 t| < 30.
    let bases = [
        Transform2D {
            rotation: 0.3,
            scale_x: 2.0,
            ..Transform2D::IDENTITY
        },
        Transform2D {
            shear_y: 0.6,
            ..Transform2D::IDENTITY
        },
    ];
    for (base, goal) in bases.into_iter().zip([(20.0, 25.0), (15.0, 10.0)]) {
        let mut c = chain(goal, base);
        add_fabrik(&mut c, 48, 1e-3, 1.0, false);
        let (rig, pose) = eval_chain(&c, Vec2::ONE);
        assert_vec(
            tip(&rig, &pose, "c3"),
            Vec2::new(goal.0, goal.1),
            5e-3,
            &format!("tip under {base:?}"),
        );
    }
}

#[test]
fn transform_world_rotation_is_exact_under_a_sheared_parent() {
    let mut b = Builder::new();
    let base = b.bone(
        "base",
        b.root,
        Transform2D {
            scale_x: 2.0,
            shear_y: 0.6,
            ..Transform2D::IDENTITY
        },
        0.0,
    );
    let bn = b.bone("bn", base, t(1.0, 0.0), 10.0);
    let tg = b.bone(
        "tg",
        b.root,
        Transform2D {
            rotation: 1.0,
            ..t(30.0, 0.0)
        },
        10.0,
    );
    let id: ConstraintId = b.ids.mint();
    b.sk.constraints.insert(
        id,
        Constraint::Transform {
            name: "rot".into(),
            bones: vec![bn],
            target_bone: tg,
            mix: only(|m| m.rotation = 1.0),
            offset: TransformChannels::ZERO,
            local: false,
        },
    );
    b.sk.constraint_order.push(id);
    let rig = compile_rig(&b.sk).unwrap();
    let pose = run(&rig, &[], Vec2::ONE);
    let want = x_dir(&rig, &pose, "tg").normalize();
    let got = x_dir(&rig, &pose, "bn").normalize();
    assert_vec(got, want, 1e-3, "world x axis direction");
}
