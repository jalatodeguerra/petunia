//! Zero-allocation evaluation (design test 17). This binary holds one test so
//! nothing else allocates concurrently; allocations are counted per thread.
#![cfg(feature = "authoring")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use glam::Vec2;
use petunia_core::clip::*;
use petunia_core::eval::*;
use petunia_core::id::*;
use petunia_core::runtime::*;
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
fn evaluate_performs_no_heap_allocation() {
    let mut b = Builder::new();
    let up = b.bone("up", b.root, t(0.0, 0.0), 10.0);
    let lo = b.bone("lo", up, t(10.0, 0.0), 10.0);
    let tg = b.bone("tg", b.root, t(12.0, 8.0), 1.0);
    let (s1, a1) = b.sprite_slot("s1", lo);
    let (s2, _) = b.sprite_slot("s2", up);
    let ik = b.two_bone_ik(up, lo, tg, true);
    let rig = compile_rig(&b.sk).unwrap();

    let mut clip = AnimationClip::new("all", b.ids.mint::<SkeletonId>(), Ticks(600), 60.0);
    let bez = |time, value| Keyframe {
        time: Ticks(time),
        value,
        interp: Interp::Bezier,
        in_handle: Handle {
            dt: -100.0,
            dv: 0.5,
            kind: HandleKind::Free,
        },
        out_handle: Handle {
            dt: 100.0,
            dv: -0.5,
            kind: HandleKind::Free,
        },
    };
    clip.tracks.insert(
        TrackTarget::BoneRotation(up),
        Track::Scalar(vec![bez(0, 0.0), bez(300, 1.0), bez(600, 0.0)]),
    );
    clip.tracks.insert(
        TrackTarget::BoneY(tg),
        Track::Scalar(vec![
            Keyframe::linear(Ticks(0), 0.0),
            Keyframe::linear(Ticks(600), 5.0),
        ]),
    );
    clip.tracks.insert(
        TrackTarget::SlotAttachment(s1),
        Track::Attachment(vec![
            Keyframe::stepped(Ticks(0), Some(a1)),
            Keyframe::stepped(Ticks(200), None),
        ]),
    );
    clip.tracks.insert(
        TrackTarget::SlotColor(s2),
        Track::Color(vec![
            Keyframe::linear(Ticks(0), [1.0; 4]),
            Keyframe::linear(Ticks(600), [0.0; 4]),
        ]),
    );
    clip.tracks.insert(
        TrackTarget::DrawOrder,
        Track::DrawOrder(vec![Keyframe::stepped(Ticks(100), vec![(s1, 1)])]),
    );
    clip.tracks.insert(
        TrackTarget::IkMix(ik),
        Track::Scalar(vec![
            Keyframe::linear(Ticks(0), 1.0),
            Keyframe::linear(Ticks(600), 0.5),
        ]),
    );
    clip.tracks.insert(
        TrackTarget::Events,
        Track::Events(vec![
            Keyframe::stepped(
                Ticks(0),
                EventKey {
                    name: "a".into(),
                    int: 0,
                    float_bits: 0,
                    string: String::new(),
                },
            ),
            Keyframe::stepped(
                Ticks(300),
                EventKey {
                    name: "b".into(),
                    int: 0,
                    float_bits: 0,
                    string: String::new(),
                },
            ),
        ]),
    );
    let c = compile_clip(&rig, &clip).unwrap();
    let c2 = c.clone();

    let mut pose = PoseBuffer::with_event_capacity(&rig, 256);
    let mut state = InstanceState::new(2);
    state.skeleton_scale = Vec2::new(-1.0, 1.0);
    let mut fired = 0usize;

    // Sanity: the counter sees allocations.
    ON.with(|o| o.set(true));
    COUNT.with(|n| n.set(0));
    let probe = vec![1u8; 64];
    assert!(COUNT.with(|n| n.get()) > 0, "counting allocator is live");
    drop(probe);
    COUNT.with(|n| n.set(0));
    for frame in 0..2000 {
        let time = frame as f64 * (1.0 / 60.0);
        let mut s = [ClipSample::new(&c, time), ClipSample::new(&c2, time * 0.5)];
        s[1].weight = 0.4;
        s[1].mode = if frame % 2 == 0 {
            SampleMode::Additive
        } else {
            SampleMode::Override
        };
        evaluate(&rig, &s, &mut pose, &mut state, 1.0 / 60.0);
        fired += pose.events.len();
    }
    seek(
        &rig,
        &[ClipSample::new(&c, 0.0)],
        &mut pose,
        &mut state,
        0.3,
    );
    reset(&mut state, &mut pose, &rig);
    let n = COUNT.with(|n| n.get());
    ON.with(|o| o.set(false));

    assert!(fired > 100, "events were exercised ({fired})");
    assert_eq!(n, 0, "evaluate allocated {n} times");
}
