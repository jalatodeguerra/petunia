//! Adapter-output goldens (design test 18): axis conversion, draw order, colour.
#![cfg(feature = "authoring")]

use glam::Vec2;
use petunia_core::adapter::*;
use petunia_core::clip::*;
use petunia_core::eval::*;
use petunia_core::id::*;
use petunia_core::runtime::*;
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;

mod common;
use common::*;

fn rig_and_clip() -> (CompiledRig, CompiledClip) {
    let mut b = Builder::new();
    // arm: rotated 90 degrees, scale (2, 1), at (10, 20).
    let arm = b.bone(
        "arm",
        b.root,
        Transform2D {
            x: 10.0,
            y: 20.0,
            rotation: core::f32::consts::FRAC_PI_2,
            scale_x: 2.0,
            ..Transform2D::IDENTITY
        },
        5.0,
    );
    let (back, _) = b.sprite_slot("back", b.root);
    let (mid, _) = b.sprite_slot("mid", arm);
    let (front, _) = b.sprite_slot("front", arm);
    // Put `mid` and `front` into a half-opaque group.
    let g: LayerGroupId = b.ids.mint();
    b.sk.layers = vec![LayerNode::Layer(back), LayerNode::Group(g)];
    b.sk.layer_groups.insert(
        g,
        LayerGroup {
            name: "g".into(),
            opacity: 0.5,
            children: vec![LayerNode::Layer(mid), LayerNode::Layer(front)],
        },
    );
    b.sk.slots.get_mut(&mid).unwrap().color = [1.0, 0.5, 0.25, 0.8];
    let rig = compile_rig(&b.sk).unwrap();
    let mut clip = AnimationClip::new("c", b.ids.mint::<SkeletonId>(), Ticks(60), 60.0);
    // Bring `front` behind `mid`.
    clip.tracks.insert(
        TrackTarget::DrawOrder,
        Track::DrawOrder(vec![Keyframe::stepped(Ticks(0), vec![(front, -1)])]),
    );
    let c = compile_clip(&rig, &clip).unwrap();
    (rig, c)
}

fn flat(d: &[SlotDraw]) -> Vec<f32> {
    let mut v = Vec::new();
    for s in d {
        v.push(s.slot as f32);
        v.extend_from_slice(&s.world.to_cols_array());
        v.extend_from_slice(&s.color);
        v.push(if s.flip_winding { 1.0 } else { 0.0 });
    }
    v
}

fn draws(target: Target, ss: Vec2) -> Vec<SlotDraw> {
    let (rig, clip) = rig_and_clip();
    let mut pose = PoseBuffer::new(&rig);
    let mut state = InstanceState::new(1);
    state.skeleton_scale = ss;
    evaluate(
        &rig,
        &[ClipSample::new(&clip, 0.0)],
        &mut pose,
        &mut state,
        0.0,
    );
    let mut out = Vec::new();
    collect_draws(&rig, &pose, target, &mut out);
    out
}

fn check(got: &[f32], want: &[f32], what: &str) {
    assert_eq!(got.len(), want.len(), "{what}");
    for (i, (a, b)) in got.iter().zip(want).enumerate() {
        assert!(approx_eq(*a, *b), "{what}[{i}]: {a} vs {b}");
    }
}

// Slot order in the rig is the setup draw order: back=0, mid=1, front=2. The clip moves front to index 1.
// Columns of the 3x4 affine: x axis, y axis, z axis, translation.
#[test]
fn golden_bevy_godot2d_unity3d() {
    // arm world: x axis (0, 2), y axis (-1, 0), t (10, 20). `back` sits on the root (identity).
    #[rustfmt::skip]
    let bevy = [
        0.0,  1.0,0.0,0.0, 0.0,1.0,0.0, 0.0,0.0,1.0, 0.0,0.0,0.0,  1.0,1.0,1.0,1.0, 0.0,
        2.0,  0.0,2.0,0.0, -1.0,0.0,0.0, 0.0,0.0,1.0, 10.0,20.0,0.0,  1.0,1.0,1.0,0.5, 0.0,
        1.0,  0.0,2.0,0.0, -1.0,0.0,0.0, 0.0,0.0,1.0, 10.0,20.0,0.0,  1.0,0.5,0.25,0.4, 0.0,
    ];
    let got = draws(Target::Bevy, Vec2::ONE);
    // front (slot 2) draws before mid (slot 1).
    assert_eq!(got.iter().map(|d| d.slot).collect::<Vec<_>>(), [0, 2, 1]);
    check(&flat(&got), &bevy, "bevy");

    // Godot 2D: Y negated. x axis -> (0,-2), y axis -> (1, 0), t -> (10, -20).
    #[rustfmt::skip]
    let godot = [
        0.0,  1.0,0.0,0.0, 0.0,1.0,0.0, 0.0,0.0,1.0, 0.0,0.0,0.0,  1.0,1.0,1.0,1.0, 0.0,
        2.0,  0.0,-2.0,0.0, 1.0,0.0,0.0, 0.0,0.0,1.0, 10.0,-20.0,0.0,  1.0,1.0,1.0,0.5, 0.0,
        1.0,  0.0,-2.0,0.0, 1.0,0.0,0.0, 0.0,0.0,1.0, 10.0,-20.0,0.0,  1.0,0.5,0.25,0.4, 0.0,
    ];
    check(&flat(&draws(Target::Godot2D, Vec2::ONE)), &godot, "godot2d");

    // Unity 3D, F = diag(-1,1,1): x' = F(M(F e_x)) = F(0,-2) = (0,-2); y' = F(M e_y) = F(-1,0) = (1,0);
    // t' = (-10, 20); winding flips.
    #[rustfmt::skip]
    let unity = [
        0.0,  1.0,0.0,0.0, 0.0,1.0,0.0, 0.0,0.0,1.0, 0.0,0.0,0.0,  1.0,1.0,1.0,1.0, 1.0,
        2.0,  0.0,-2.0,0.0, 1.0,0.0,0.0, 0.0,0.0,1.0, -10.0,20.0,0.0,  1.0,1.0,1.0,0.5, 1.0,
        1.0,  0.0,-2.0,0.0, 1.0,0.0,0.0, 0.0,0.0,1.0, -10.0,20.0,0.0,  1.0,0.5,0.25,0.4, 1.0,
    ];
    check(&flat(&draws(Target::Unity3D, Vec2::ONE)), &unity, "unity3d");
}

#[test]
fn golden_instance_flip_flips_winding_and_mirrors() {
    let d = draws(Target::Bevy, Vec2::new(-1.0, 1.0));
    assert!(d.iter().all(|s| s.flip_winding));
    // arm translation mirrored in x.
    assert!(approx_eq(d[1].world.translation.x, -10.0));
    // Unity 3D flips the axis and the instance flip: winding back to normal.
    let d = draws(Target::Unity3D, Vec2::new(-1.0, 1.0));
    assert!(d.iter().all(|s| !s.flip_winding));
}

#[test]
fn golden_tolerance_rule() {
    assert!(approx_eq(1000.0, 1000.0 + 0.0099));
    assert!(!approx_eq(1000.0, 1000.02));
    assert!(approx_eq(0.0, 9e-6));
    assert!(!approx_eq(0.0, 2e-5));
}
