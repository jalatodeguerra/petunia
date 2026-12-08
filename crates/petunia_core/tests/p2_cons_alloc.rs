//! Zero-allocation evaluation with FABRIK, transform constraints, keyed mix channels and masked
//! additive/override mix tracks. One test per binary, allocations counted per thread.
#![cfg(feature = "authoring")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use glam::Vec2;
use petunia_core::clip::*;
use petunia_core::eval::*;
use petunia_core::id::*;
use petunia_core::runtime::*;
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;

mod common;
use common::*;

struct Counting;

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static COUNT: Cell<usize> = const { Cell::new(0) };
}

fn bump() {
    let _ = ON.try_with(|on| {
        if on.get() {
            let _ = COUNT.try_with(|c| c.set(c.get() + 1));
        }
    });
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        bump();
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        bump();
        unsafe { System.realloc(p, l, n) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        bump();
        unsafe { System.alloc_zeroed(l) }
    }
}

#[global_allocator]
static A: Counting = Counting;

#[test]
fn evaluate_with_fabrik_transform_and_masks_performs_no_heap_allocation() {
    let mut b = Builder::new();
    let up = b.bone("up", b.root, t(0.0, 0.0), 10.0);
    let lo = b.bone("lo", up, t(10.0, 0.0), 10.0);
    let tg = b.bone("tg", b.root, t(12.0, 8.0), 1.0);
    let mut chain = Vec::new();
    let mut parent = b.root;
    for i in 0..6 {
        parent = b.bone(
            &format!("tail{i}"),
            parent,
            t(if i == 0 { 0.0 } else { 6.0 }, -10.0),
            6.0,
        );
        chain.push(parent);
    }
    let tail_target = b.bone("tail_target", b.root, t(20.0, -30.0), 1.0);
    let copier = b.bone("copier", b.root, t(0.0, 20.0), 4.0);
    let copy_src = b.bone("copy_src", b.root, t(3.0, 3.0), 4.0);
    let (s1, _) = b.sprite_slot("s1", up);
    b.sprite_slot("s2", chain[5]);
    let ik = b.two_bone_ik(up, lo, tg, true);
    let fab: ConstraintId = b.ids.mint();
    b.sk.constraints.insert(
        fab,
        Constraint::Fabrik {
            name: "tail".into(),
            chain: chain.clone(),
            target_bone: tail_target,
            iterations: 16,
            tolerance: 0.001,
            mix: 0.8,
            stretch: true,
        },
    );
    b.sk.constraint_order.push(fab);
    let mut cons = Vec::new();
    for local in [false, true] {
        let tr: ConstraintId = b.ids.mint();
        b.sk.constraints.insert(
            tr,
            Constraint::Transform {
                name: "copy".into(),
                bones: vec![copier],
                target_bone: copy_src,
                mix: TransformChannels::splat(0.7),
                offset: TransformChannels::splat(0.1),
                local,
            },
        );
        b.sk.constraint_order.push(tr);
        cons.push(tr);
    }
    let m1: BoneMaskId = b.ids.mint();
    let m2: BoneMaskId = b.ids.mint();
    b.sk.masks
        .insert(m1, BoneMask::new("tail", [chain[0]]).with_descendants());
    b.sk.masks.insert(m2, BoneMask::new("arm", [up, lo]));
    let rig = compile_rig(&b.sk).unwrap();

    let mut clip = AnimationClip::new("all", b.ids.mint::<SkeletonId>(), Ticks(600), 60.0);
    let ramp = |a: f32, z: f32| {
        Track::Scalar(vec![
            Keyframe::linear(Ticks(0), a),
            Keyframe::linear(Ticks(600), z),
        ])
    };
    clip.tracks
        .insert(TrackTarget::BoneRotation(up), ramp(0.0, 1.0));
    clip.tracks
        .insert(TrackTarget::BoneRotation(chain[2]), ramp(0.0, -1.0));
    clip.tracks
        .insert(TrackTarget::BoneX(tail_target), ramp(0.0, -40.0));
    clip.tracks
        .insert(TrackTarget::BoneRotation(copy_src), ramp(0.0, 2.0));
    clip.tracks.insert(TrackTarget::IkMix(ik), ramp(1.0, 0.2));
    clip.tracks.insert(
        TrackTarget::ConstraintMix(fab, ConstraintChannel::Mix),
        ramp(1.0, 0.0),
    );
    for (i, ch) in [
        ConstraintChannel::Rotate,
        ConstraintChannel::X,
        ConstraintChannel::ScaleX,
        ConstraintChannel::ShearY,
    ]
    .into_iter()
    .enumerate()
    {
        for tr in &cons {
            clip.tracks.insert(
                TrackTarget::ConstraintMix(*tr, ch),
                ramp(i as f32 * 0.2, 1.0),
            );
        }
    }
    clip.tracks.insert(
        TrackTarget::SlotColor(s1),
        Track::Color(vec![
            Keyframe::linear(Ticks(0), [1.0; 4]),
            Keyframe::linear(Ticks(600), [0.0; 4]),
        ]),
    );
    let c = compile_clip(&rig, &clip).unwrap();
    let c2 = c.clone();
    let (tail_mask, arm_mask) = (
        rig.mask_index("tail").unwrap(),
        rig.mask_index("arm").unwrap(),
    );

    let mut pose = PoseBuffer::new(&rig);
    let mut state = InstanceState::new(2);
    state.skeleton_scale = Vec2::new(-1.0, 1.0);
    let mut finite = 0usize;

    ON.with(|o| o.set(true));
    COUNT.with(|n| n.set(0));
    let probe = vec![1u8; 64];
    assert!(COUNT.with(|n| n.get()) > 0, "counting allocator is live");
    drop(probe);
    COUNT.with(|n| n.set(0));
    for frame in 0..2000 {
        let time = frame as f64 * (1.0 / 60.0);
        let mut s = [ClipSample::new(&c, time), ClipSample::new(&c2, time * 0.5)];
        s[1].weight = 0.6;
        s[1].mode = if frame % 2 == 0 {
            SampleMode::Additive
        } else {
            SampleMode::Override
        };
        s[1].mask = match frame % 3 {
            0 => Some(tail_mask),
            1 => Some(arm_mask),
            _ => None,
        };
        evaluate(&rig, &s, &mut pose, &mut state, 1.0 / 60.0);
        finite += pose
            .world
            .iter()
            .all(|w| w.affine.to_cols_array().iter().all(|v| v.is_finite()))
            as usize;
    }
    seek(
        &rig,
        &[ClipSample::new(&c, 0.0).with_mask(tail_mask)],
        &mut pose,
        &mut state,
        0.3,
    );
    reset(&mut state, &mut pose, &rig);
    let n = COUNT.with(|n| n.get());
    ON.with(|o| o.set(false));

    assert_eq!(finite, 2000, "every frame produced finite poses");
    assert_eq!(n, 0, "evaluate allocated {n} times");
}
