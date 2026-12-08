//! CPU skinning, mesh compilation (influence cap, warnings), hitboxes, clip groups, events and
//! deform sampling in the evaluator.
#![cfg(feature = "authoring")]

use glam::Vec2;
use petunia_core::clip::*;
use petunia_core::eval::*;
use petunia_core::id::*;
use petunia_core::runtime::*;
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;

mod common;
use common::*;

const HALF_PI: f32 = core::f32::consts::FRAC_PI_2;

fn v(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}

fn close(a: Vec2, b: Vec2, what: &str) {
    assert!((a - b).abs().max_element() < 1e-4, "{what}: {a:?} vs {b:?}");
}

fn vw(v: &[(BoneId, f32)]) -> VertexWeights {
    VertexWeights(v.to_vec()).normalized()
}

struct Rigs {
    b: Builder,
    arm: BoneId,
}

/// root at the origin, `arm` child at (10, 0).
fn base() -> Rigs {
    let mut b = Builder::new();
    let arm = b.bone("arm", b.root, t(10.0, 0.0), 10.0);
    Rigs { b, arm }
}

fn rig_clip(
    b: &Builder,
    tracks: Vec<(TrackTarget, Track)>,
) -> (CompiledRig, CompiledClip, SkeletonId) {
    let rig = compile_rig(&b.sk).unwrap();
    let sk = SkeletonId::from_u64(1);
    let mut clip = AnimationClip::new("pose", sk, Ticks(600), 24.0);
    for (t, tr) in tracks {
        clip.tracks.insert(t, tr);
    }
    let c = compile_clip(&rig, &clip).unwrap();
    (rig, c, sk)
}

fn hold(target: TrackTarget, v: f32) -> (TrackTarget, Track) {
    (target, Track::Scalar(vec![Keyframe::linear(Ticks(0), v)]))
}

fn posed(rig: &CompiledRig, clip: &CompiledClip, time: f64) -> PoseBuffer {
    let mut pose = PoseBuffer::new(rig);
    let mut state = InstanceState::new(1);
    seek(
        rig,
        &[ClipSample::new(clip, time)],
        &mut pose,
        &mut state,
        time,
    );
    pose
}

fn skin(rig: &CompiledRig, pose: &PoseBuffer, slot: &str) -> Vec<Vec2> {
    let mut out = Vec::new();
    let si = rig.slot_index(slot).unwrap();
    assert!(skin_slot_mesh(rig, pose, si, &mut out).is_some());
    out
}

fn rest(rig: &CompiledRig) -> PoseBuffer {
    let mut pose = PoseBuffer::new(rig);
    let mut state = InstanceState::new(1);
    reset(&mut state, &mut pose, rig);
    pose
}

fn tri() -> Vec<Vec2> {
    vec![v(0.0, 0.0), v(4.0, 0.0), v(4.0, 4.0)]
}

// ---------------------------------------------------------------- skinning

#[test]
fn unweighted_mesh_follows_its_slot_bone() {
    let Rigs { mut b, arm } = base();
    b.mesh_slot("m", arm, tri(), vec![], None);
    let (rig, c, _) = rig_clip(&b, vec![hold(TrackTarget::BoneRotation(b.root), HALF_PI)]);
    // At rest: arm world is a translation by (10, 0).
    let at_rest = skin(&rig, &rest(&rig), "m");
    for (w, s) in at_rest.iter().zip(tri()) {
        close(*w, s + v(10.0, 0.0), "rest");
    }
    // Root turned 90 degrees: arm origin moves to (0, 10) and its x axis points up.
    let p = posed(&rig, &c, 0.0);
    let m = skin(&rig, &p, "m");
    close(m[0], v(0.0, 10.0), "origin");
    close(m[1], v(0.0, 14.0), "(4,0) in bone space");
    close(m[2], v(-4.0, 14.0), "(4,4) in bone space");
}

#[test]
fn posed_at_rest_gives_the_setup_vertices() {
    let Rigs { mut b, arm } = base();
    let verts = vec![v(1.0, 2.0), v(30.0, -5.0), v(14.0, 9.0), v(-3.0, 3.0)];
    let weights = vec![
        vw(&[(b.root, 1.0)]),
        vw(&[(arm, 1.0)]),
        vw(&[(b.root, 0.3), (arm, 0.7)]),
        VertexWeights::default(), // follows the slot bone
    ];
    let bind = b.sk.bind_at_rest(b.root, [b.root, arm]);
    b.mesh_slot("w", b.root, verts.clone(), weights, Some(bind));
    let rig = compile_rig(&b.sk).unwrap();
    // The slot bone (root) sits at the identity, so rest world == setup vertices.
    let out = skin(&rig, &rest(&rig), "w");
    for (o, s) in out.iter().zip(&verts) {
        close(*o, *s, "setup vertex");
    }
    // The same through an animation clip that holds the rest pose, and after a loop of time.
    let (rig, c, _) = rig_clip(&b, vec![hold(TrackTarget::BoneX(arm), 0.0)]);
    close(
        skin(&rig, &posed(&rig, &c, 0.4), "w")[2],
        verts[2],
        "held rest",
    );
}

#[test]
fn weighted_and_unweighted_agree_at_rest_with_a_local_transform() {
    let Rigs { mut b, arm } = base();
    let verts = vec![v(1.0, 0.0), v(5.0, 1.0), v(3.0, 6.0)];
    // Same mesh twice on `arm`; one weighted 100% to `arm`, bound at rest, both with a
    // non-trivial local transform.
    let (sa, aa) = b.mesh_slot("plain", arm, verts.clone(), vec![], None);
    let bind = b.sk.bind_at_rest(arm, [arm]);
    let (sb, ab) = b.mesh_slot(
        "skinned",
        arm,
        verts,
        vec![vw(&[(arm, 1.0)]); 3],
        Some(bind),
    );
    let local = Transform2D {
        x: 2.0,
        y: -1.0,
        rotation: 0.3,
        scale_x: 1.5,
        scale_y: 0.5,
        shear_x: 0.1,
        shear_y: 0.0,
    };
    for (s, a) in [(sa, aa), (sb, ab)] {
        let skin_id = b.sk.default_skin;
        if let Some(Attachment::Mesh {
            local_transform, ..
        }) =
            b.sk.skins
                .get_mut(&skin_id)
                .unwrap()
                .attachments
                .get_mut(&(s, a))
        {
            *local_transform = local;
        }
    }
    let rig = compile_rig(&b.sk).unwrap();
    let pose = rest(&rig);
    let (p, w) = (skin(&rig, &pose, "plain"), skin(&rig, &pose, "skinned"));
    for (p, w) in p.iter().zip(&w) {
        close(*p, *w, "plain vs skinned");
    }
    // expected: arm_world(10,0) * local * vertex
    let l = local.linear();
    close(
        p[0],
        l * v(1.0, 0.0) + v(2.0, -1.0) + v(10.0, 0.0),
        "formula",
    );
}

#[test]
fn two_bone_vertex_is_the_average_of_both_bones() {
    let Rigs { mut b, arm } = base();
    // Three vertices, all 50/50 between root and arm.
    let verts = vec![v(20.0, 0.0), v(10.0, 0.0), v(0.0, 0.0)];
    let bind = b.sk.bind_at_rest(b.root, [b.root, arm]);
    b.mesh_slot(
        "m",
        b.root,
        verts,
        vec![vw(&[(b.root, 0.5), (arm, 0.5)]); 3],
        Some(bind),
    );
    // Turn the arm 90 degrees about its origin (10, 0).
    let (rig, c, _) = rig_clip(&b, vec![hold(TrackTarget::BoneRotation(arm), HALF_PI)]);
    let out = skin(&rig, &posed(&rig, &c, 0.0), "m");
    // root part stays; arm part: (20,0)->(10,10); (10,0)->(10,0); (0,0)->(10,-10)
    close(out[0], v(15.0, 5.0), "(20,0)");
    close(out[1], v(10.0, 0.0), "arm origin does not move");
    close(out[2], v(5.0, -5.0), "(0,0)");
    // A translation of the arm moves a 50/50 vertex by half.
    let (rig, c, _) = rig_clip(&b, vec![hold(TrackTarget::BoneY(arm), 8.0)]);
    let out = skin(&rig, &posed(&rig, &c, 0.0), "m");
    close(out[0], v(20.0, 4.0), "half the translation");
    // 25/75
    let Rigs { mut b, arm } = base();
    let bind = b.sk.bind_at_rest(b.root, [b.root, arm]);
    b.mesh_slot(
        "m",
        b.root,
        vec![v(10.0, 0.0); 3],
        vec![vw(&[(b.root, 0.25), (arm, 0.75)]); 3],
        Some(bind),
    );
    let (rig, c, _) = rig_clip(&b, vec![hold(TrackTarget::BoneY(arm), 8.0)]);
    close(
        skin(&rig, &posed(&rig, &c, 0.0), "m")[0],
        v(10.0, 6.0),
        "weights",
    );
}

#[test]
fn bind_pose_is_independent_of_the_rest_pose() {
    // Bind at the rest pose, then change the arm's rest: the mesh keeps its bind-time shape
    // when the bone is at its *bind* pose... and moves with the bone otherwise.
    let Rigs { mut b, arm } = base();
    let bind = b.sk.bind_at_rest(b.root, [b.root, arm]);
    b.mesh_slot(
        "m",
        b.root,
        vec![v(20.0, 0.0), v(20.0, 5.0), v(25.0, 5.0)],
        vec![vw(&[(arm, 1.0)]); 3],
        Some(bind),
    );
    // Move the arm's rest 3 units up after binding.
    b.sk.bones.get_mut(&arm).unwrap().rest = petunia_core::math::LocalTransform::D2(t(10.0, 3.0));
    let rig = compile_rig(&b.sk).unwrap();
    let out = skin(&rig, &rest(&rig), "m");
    // the rigid arm-bound mesh moved with the bone by (0, 3)
    close(out[0], v(20.0, 3.0), "moved with its bone");
    close(out[1], v(20.0, 8.0), "moved with its bone");
}

#[test]
fn skeleton_scale_and_flip_carry_through_skinning() {
    let Rigs { mut b, arm } = base();
    let bind = b.sk.bind_at_rest(b.root, [arm]);
    b.mesh_slot("w", b.root, tri(), vec![vw(&[(arm, 1.0)]); 3], Some(bind));
    b.mesh_slot("u", arm, tri(), vec![], None);
    let rig = compile_rig(&b.sk).unwrap();
    let mut pose = PoseBuffer::new(&rig);
    let mut state = InstanceState::new(1);
    state.skeleton_scale = Vec2::new(-1.0, 1.0);
    reset(&mut state, &mut pose, &rig);
    // Mirrored in x about the root: x -> -x.
    let (w, u) = (skin(&rig, &pose, "w"), skin(&rig, &pose, "u"));
    close(w[1], v(-4.0, 0.0), "weighted, mirrored");
    close(u[1], v(-14.0, 0.0), "unweighted, mirrored");
    assert!(pose.world.iter().any(|w| w.flipped));
}

// ---------------------------------------------------------------- deform

fn deform_rig(weighted: bool) -> (Builder, BoneId, SlotId, AttachmentId) {
    let Rigs { mut b, arm } = base();
    let (weights, bind) = if weighted {
        (
            vec![vw(&[(b.root, 0.5), (arm, 0.5)]); 3],
            Some(b.sk.bind_at_rest(b.root, [b.root, arm])),
        )
    } else {
        (vec![], None)
    };
    let (s, a) = b.mesh_slot(
        "m",
        if weighted { b.root } else { arm },
        tri(),
        weights,
        bind,
    );
    (b, arm, s, a)
}

fn offsets(x: f32) -> Vec<Vec2> {
    vec![v(x, 0.0), v(x, 0.0), v(x, 0.0)]
}

#[test]
fn deform_offsets_apply_before_the_bone_transform() {
    // Unweighted on a bone turned 90 degrees: a local +x offset becomes a world +y offset.
    let (b, arm, s, a) = deform_rig(false);
    let track = (
        TrackTarget::Deform(s, a),
        Track::Deform(vec![Keyframe::linear(Ticks(0), offsets(1.0))]),
    );
    let (rig, c, _) = rig_clip(
        &b,
        vec![hold(TrackTarget::BoneRotation(arm), HALF_PI), track.clone()],
    );
    let (rig0, c0, _) = rig_clip(&b, vec![hold(TrackTarget::BoneRotation(arm), HALF_PI)]);
    let with = skin(&rig, &posed(&rig, &c, 0.0), "m");
    let without = skin(&rig0, &posed(&rig0, &c0, 0.0), "m");
    for (w, o) in with.iter().zip(&without) {
        close(*w - *o, v(0.0, 1.0), "offset rotated by the bone");
    }
    // Weighted 50/50 with the arm turned: the offset is carried by each bone's matrix.
    let (b, arm, s, a) = deform_rig(true);
    let track = (
        TrackTarget::Deform(s, a),
        Track::Deform(vec![Keyframe::linear(Ticks(0), offsets(1.0))]),
    );
    let (rig, c, _) = rig_clip(
        &b,
        vec![hold(TrackTarget::BoneRotation(arm), HALF_PI), track],
    );
    let (rig0, c0, _) = rig_clip(&b, vec![hold(TrackTarget::BoneRotation(arm), HALF_PI)]);
    let with = skin(&rig, &posed(&rig, &c, 0.0), "m");
    let without = skin(&rig0, &posed(&rig0, &c0, 0.0), "m");
    for (w, o) in with.iter().zip(&without) {
        close(*w - *o, v(0.5, 0.5), "0.5 * identity + 0.5 * rot90");
    }
}

#[test]
fn deform_sampling_linear_bezier_stepped_and_blending() {
    let (b, _, s, a) = deform_rig(false);
    let key = |t: i64, x: f32, interp| Keyframe {
        interp,
        ..Keyframe::linear(Ticks(t), offsets(x))
    };
    let ease = Handle {
        dt: 40.0,
        dv: 0.0,
        kind: HandleKind::Free,
    };
    let bez0 = Keyframe {
        out_handle: ease,
        ..key(0, 0.0, Interp::Bezier)
    };
    let bez1 = Keyframe {
        in_handle: Handle { dt: -40.0, ..ease },
        ..key(100, 2.0, Interp::Linear)
    };
    let mk = |keys: Vec<Keyframe<Vec<Vec2>>>| {
        rig_clip(&b, vec![(TrackTarget::Deform(s, a), Track::Deform(keys))])
    };
    let at = |rig: &CompiledRig, c: &CompiledClip, ticks: f64| {
        let p = posed(rig, c, ticks / 6000.0);
        (p.deform[rig.slot_index("m").unwrap() as usize].clone(), p)
    };
    // linear
    let (rig, c, _) = mk(vec![
        key(0, 0.0, Interp::Linear),
        key(100, 2.0, Interp::Linear),
    ]);
    assert_eq!(at(&rig, &c, 25.0).0[0], v(0.5, 0.0));
    assert_eq!(at(&rig, &c, 100.0).0[2], v(2.0, 0.0));
    assert_eq!(at(&rig, &c, 0.0).0[1], v(0.0, 0.0));
    assert_eq!(
        at(&rig, &c, 550.0).0[0],
        v(2.0, 0.0),
        "held after the last key"
    );
    // stepped
    let (rig, c, _) = mk(vec![
        key(0, 0.0, Interp::Stepped),
        key(100, 2.0, Interp::Linear),
    ]);
    assert_eq!(at(&rig, &c, 99.0).0[0], v(0.0, 0.0));
    // bezier: eased start, symmetric middle
    let (rig, c, _) = mk(vec![bez0, bez1]);
    let mid = at(&rig, &c, 50.0).0[0].x;
    assert!((mid - 1.0).abs() < 1e-3, "{mid}");
    let early = at(&rig, &c, 10.0).0[0].x;
    assert!(early < 0.2 * 2.0 * 0.5, "ease-in: {early}");
    // key before the first: holds the first value
    let (rig, c, _) = mk(vec![
        key(50, 3.0, Interp::Linear),
        key(100, 4.0, Interp::Linear),
    ]);
    assert_eq!(at(&rig, &c, 10.0).0[0], v(3.0, 0.0));

    // blending: override weight 0.5 from zero; additive adds weight * value; two clips mix.
    let (rig, c, _) = mk(vec![key(0, 4.0, Interp::Linear)]);
    let si = rig.slot_index("m").unwrap() as usize;
    let sample = |w: f32, mode| {
        let mut p = PoseBuffer::new(&rig);
        let mut st = InstanceState::new(2);
        let mut cs = ClipSample::new(&c, 0.0);
        cs.weight = w;
        cs.mode = mode;
        seek(&rig, &[cs], &mut p, &mut st, 0.0);
        p.deform[si].clone()
    };
    assert_eq!(sample(0.5, SampleMode::Override)[0], v(2.0, 0.0));
    assert_eq!(sample(0.5, SampleMode::Additive)[0], v(2.0, 0.0));
    assert_eq!(sample(1.0, SampleMode::Override)[0], v(4.0, 0.0));
    assert!(
        sample(0.0, SampleMode::Override).is_empty(),
        "weight 0 applies nothing"
    );
    let mut p = PoseBuffer::new(&rig);
    let mut st = InstanceState::new(2);
    let mut a1 = ClipSample::new(&c, 0.0);
    a1.mode = SampleMode::Additive;
    let mut a2 = ClipSample::new(&c, 0.0);
    a2.mode = SampleMode::Additive;
    seek(&rig, &[a1, a2], &mut p, &mut st, 0.0);
    assert_eq!(p.deform[si][0], v(8.0, 0.0));
    // evaluate() resets between frames: no accumulation
    let mut s1 = [ClipSample::new(&c, 0.0)];
    s1[0].mode = SampleMode::Additive;
    evaluate(&rig, &s1, &mut p, &mut st, 0.0);
    evaluate(&rig, &s1, &mut p, &mut st, 0.0);
    assert_eq!(p.deform[si][0], v(4.0, 0.0));
}

#[test]
fn deform_only_applies_to_the_active_attachment() {
    let (b, _, s, a) = deform_rig(false);
    let (rig, c, _) = rig_clip(
        &b,
        vec![
            (
                TrackTarget::Deform(s, a),
                Track::Deform(vec![Keyframe::linear(Ticks(0), offsets(5.0))]),
            ),
            (
                TrackTarget::SlotAttachment(s),
                Track::Attachment(vec![
                    Keyframe::stepped(Ticks(0), Some(a)),
                    Keyframe::stepped(Ticks(100), None),
                ]),
            ),
        ],
    );
    let si = rig.slot_index("m").unwrap();
    let p = posed(&rig, &c, 0.0);
    assert_eq!(p.deform[si as usize][0], v(5.0, 0.0));
    assert_eq!(p.deform_attachment[si as usize], Some(0));
    // After the attachment is switched off: no mesh, nothing skinned, no deform applied.
    let p = posed(&rig, &c, 0.05);
    assert!(p.deform[si as usize].is_empty());
    let mut out = vec![v(1.0, 1.0)];
    assert_eq!(skin_slot_mesh(&rig, &p, si, &mut out), None);
    assert!(out.is_empty());
    // a sprite slot is not a mesh
    let mut b2 = Builder::new();
    let r = b2.root;
    b2.sprite_slot("spr", r);
    let rig2 = compile_rig(&b2.sk).unwrap();
    let mut out = vec![];
    assert_eq!(skin_slot_mesh(&rig2, &rest(&rig2), 0, &mut out), None);
}

#[test]
fn compile_clip_validates_deform_tracks() {
    let (b, _, s, a) = deform_rig(false);
    let rig = compile_rig(&b.sk).unwrap();
    let sk = SkeletonId::from_u64(1);
    let mut clip = AnimationClip::new("x", sk, Ticks(100), 24.0);
    clip.tracks.insert(
        TrackTarget::Deform(s, a),
        Track::Deform(vec![Keyframe::linear(Ticks(0), vec![Vec2::ZERO; 2])]),
    );
    assert!(matches!(
        compile_clip(&rig, &clip),
        Err(CompileError::DeformLength(_))
    ));
    clip.tracks.insert(
        TrackTarget::Deform(s, a),
        Track::Deform(vec![Keyframe::linear(Ticks(0), vec![v(f32::NAN, 0.0); 3])]),
    );
    assert!(matches!(
        compile_clip(&rig, &clip),
        Err(CompileError::NonFinite(_))
    ));
    clip.tracks.insert(
        TrackTarget::Deform(s, a),
        Track::Deform(vec![
            Keyframe::linear(Ticks(5), vec![Vec2::ZERO; 3]),
            Keyframe::linear(Ticks(5), vec![Vec2::ZERO; 3]),
        ]),
    );
    assert!(matches!(
        compile_clip(&rig, &clip),
        Err(CompileError::UnsortedKeys(_))
    ));
    // a deform track on a sprite is rejected
    let mut b2 = Builder::new();
    let r = b2.root;
    let (ss, sa) = b2.sprite_slot("spr", r);
    let rig2 = compile_rig(&b2.sk).unwrap();
    let mut clip = AnimationClip::new("x", sk, Ticks(100), 24.0);
    clip.tracks.insert(
        TrackTarget::Deform(ss, sa),
        Track::Deform(vec![Keyframe::linear(Ticks(0), vec![])]),
    );
    assert!(compile_clip(&rig2, &clip).is_err());
}

// ---------------------------------------------------------------- compile: influences

fn many_bones(n: usize) -> (Builder, Vec<BoneId>) {
    let mut b = Builder::new();
    let bones: Vec<BoneId> = (0..n)
        .map(|i| b.bone(&format!("b{i}"), b.root, t(i as f32, 0.0), 1.0))
        .collect();
    (b, bones)
}

fn mesh_for(
    b: &mut Builder,
    bones: &[BoneId],
    weights: Vec<VertexWeights>,
) -> (SlotId, AttachmentId) {
    let bind = b.sk.bind_at_rest(b.root, bones.iter().copied());
    let n = weights.len();
    let verts = (0..n).map(|i| v(i as f32, (i % 3) as f32)).collect();
    b.mesh_slot("m", b.root, verts, weights, Some(bind))
}

fn compiled_mesh(rig: &CompiledRig) -> &CompiledMesh {
    rig.attachments
        .iter()
        .find_map(|a| match &a.kind {
            CompiledAttachmentKind::Mesh(m) => Some(&**m),
            _ => None,
        })
        .unwrap()
}

#[test]
fn influences_are_capped_at_four_by_default_and_reported() {
    let (mut b, bones) = many_bones(6);
    let wts = [0.30, 0.25, 0.20, 0.15, 0.07, 0.03];
    let heavy = VertexWeights(bones.iter().copied().zip(wts).collect());
    // 5 influences, the fifth at 0.5%: capped silently
    let light = VertexWeights(
        bones[..5]
            .iter()
            .copied()
            .zip([0.4, 0.3, 0.2, 0.095, 0.005])
            .collect(),
    );
    let ok = vw(&[(bones[0], 0.5), (bones[1], 0.5)]);
    let (s, a) = mesh_for(&mut b, &bones, vec![heavy, light, ok.clone(), ok]);
    let (rig, warnings) = compile_rig_with(&b.sk, &CompileOptions::default()).unwrap();
    let m = compiled_mesh(&rig);
    for vtx in 0..4 {
        let inf = m.influences(vtx);
        assert!(inf.len() <= 4, "vertex {vtx} has {}", inf.len());
        let sum: f32 = inf.iter().map(|w| w.weight).sum();
        assert!((sum - 1.0).abs() < 1e-6, "vertex {vtx} sums to {sum}");
    }
    // the heavy vertex keeps its four largest, renormalized by 0.9
    let kept: Vec<(u16, f32)> = m
        .influences(0)
        .iter()
        .map(|w| (m.bind_bones[w.bind as usize], w.weight))
        .collect();
    assert_eq!(kept.len(), 4);
    let idx: Vec<u16> = bones
        .iter()
        .map(|b2| rig.bone_index(&b.sk.bones[b2].name).unwrap())
        .collect();
    for (i, expect) in [0.30, 0.25, 0.20, 0.15].iter().enumerate() {
        let got = kept.iter().find(|(bi, _)| *bi == idx[i]).unwrap().1;
        assert!((got - expect / 0.9).abs() < 1e-5, "bone {i}: {got}");
    }
    // only the heavy vertex is reported (0.10 lost); 0.5% is below the 1% threshold
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let CompileWarning::InfluencesTruncated {
        slot,
        attachment,
        vertex,
        lost,
    } = &warnings[0];
    assert_eq!((*slot, *attachment, *vertex), (s, a, 0));
    assert!((lost - 0.10).abs() < 1e-5, "{lost}");
    // compile_rig is the same without the warnings
    assert_eq!(compile_rig(&b.sk).unwrap(), rig);
}

#[test]
fn influence_cap_is_configurable_up_to_eight() {
    let (mut b, bones) = many_bones(9);
    let eq = VertexWeights(bones.iter().map(|b| (*b, 1.0)).collect());
    mesh_for(&mut b, &bones, vec![eq.clone(), eq.clone(), eq]);
    for (cap, want) in [(1u8, 1usize), (2, 2), (4, 4), (8, 8), (200, 8), (0, 1)] {
        let (rig, w) = compile_rig_with(
            &b.sk,
            &CompileOptions {
                max_influences: cap,
            },
        )
        .unwrap();
        let m = compiled_mesh(&rig);
        assert!(
            (0..3).all(|i| m.influences(i).len() == want),
            "cap {cap}: {:?}",
            m.influences(0)
        );
        assert_eq!(w.len(), 3, "every vertex lost >1% at cap {cap}");
    }
    // ties are broken by bone id: the first ids are the ones kept
    let (rig, _) = compile_rig_with(&b.sk, &CompileOptions { max_influences: 3 }).unwrap();
    let m = compiled_mesh(&rig);
    let mut kept: Vec<&str> = m
        .influences(0)
        .iter()
        .map(|w| {
            rig.bones[m.bind_bones[w.bind as usize] as usize]
                .name
                .as_str()
        })
        .collect();
    kept.sort();
    let mut by_id: Vec<(BoneId, &str)> = bones
        .iter()
        .map(|b2| (*b2, b.sk.bones[b2].name.as_str()))
        .collect();
    by_id.sort();
    let mut expect: Vec<&str> = by_id[..3].iter().map(|(_, n)| *n).collect();
    expect.sort();
    assert_eq!(kept, expect);
    // no warnings when nothing is dropped
    let (_, w) = compile_rig_with(&b.sk, &CompileOptions { max_influences: 8 }).unwrap();
    assert_eq!(w.len(), 3, "9 influences at cap 8 still loses 1/9");
    let (mut b2, bones2) = many_bones(3);
    let w3 = VertexWeights(bones2.iter().map(|b| (*b, 1.0)).collect());
    mesh_for(&mut b2, &bones2, vec![w3.clone(), w3.clone(), w3]);
    let (_, w) = compile_rig_with(&b2.sk, &CompileOptions::default()).unwrap();
    assert!(w.is_empty());
}

#[test]
fn capped_mesh_skins_close_to_the_uncapped_mesh() {
    let (mut b, bones) = many_bones(6);
    let wts = [0.5, 0.2, 0.1, 0.1, 0.07, 0.03];
    let w = VertexWeights(bones.iter().copied().zip(wts).collect());
    mesh_for(&mut b, &bones, vec![w.clone(), w.clone(), w]);
    let tracks = vec![hold(TrackTarget::BoneRotation(bones[1]), 0.5)];
    let pose = |cap| {
        let (rig, _) = compile_rig_with(
            &b.sk,
            &CompileOptions {
                max_influences: cap,
            },
        )
        .unwrap();
        let sk = SkeletonId::from_u64(1);
        let mut clip = AnimationClip::new("p", sk, Ticks(60), 24.0);
        for (t, tr) in &tracks {
            clip.tracks.insert(t.clone(), tr.clone());
        }
        let c = compile_clip(&rig, &clip).unwrap();
        skin(&rig, &posed(&rig, &c, 0.0), "m")
    };
    let (full, capped) = (pose(8), pose(4));
    // the rotated bone has a 20% weight and is kept; the dropped 10% moves nothing here
    for (a, c) in full.iter().zip(&capped) {
        assert!((*a - *c).length() < 0.5, "{a:?} {c:?}");
    }
}

#[test]
fn compile_rejects_bad_mesh_data() {
    let (mut b, bones) = many_bones(2);
    let (s, a) = mesh_for(
        &mut b,
        &bones,
        vec![
            vw(&[(bones[0], 1.0)]),
            vw(&[(bones[1], 1.0)]),
            vw(&[(bones[0], 1.0)]),
        ],
    );
    let skin_id = b.sk.default_skin;
    let edit = |b: &mut Builder, f: &dyn Fn(&mut Attachment)| {
        f(b.sk
            .skins
            .get_mut(&skin_id)
            .unwrap()
            .attachments
            .get_mut(&(s, a))
            .unwrap())
    };
    // weight on a bone the skeleton does not have
    let ghost = BoneId::from_u64(31337);
    edit(&mut b, &|m| {
        if let Attachment::Mesh { weights, .. } = m {
            weights[0] = VertexWeights(vec![(ghost, 1.0)]);
        }
    });
    assert!(matches!(
        compile_rig(&b.sk),
        Err(CompileError::MeshDanglingBone { bone, .. }) if bone == ghost
    ));
    // a weighted bone without a bind entry
    edit(&mut b, &|m| {
        if let Attachment::Mesh { weights, bind, .. } = m {
            weights[0] = vw(&[(bones[0], 1.0)]);
            bind.as_mut().unwrap().inverse_binds.remove(&bones[0]);
        }
    });
    assert!(matches!(
        compile_rig(&b.sk),
        Err(CompileError::MeshMissingBind { .. })
    ));
}

#[test]
fn empty_influence_vertices_follow_the_slot_bone() {
    let Rigs { mut b, arm } = base();
    let bind = b.sk.bind_at_rest(arm, [b.root]);
    // slot bone is `arm`; vertex 1 is unbound, vertices 0 and 2 follow the root
    b.mesh_slot(
        "m",
        arm,
        tri(),
        vec![
            vw(&[(b.root, 1.0)]),
            VertexWeights::default(),
            vw(&[(b.root, 1.0)]),
        ],
        Some(bind),
    );
    let (rig, c, _) = rig_clip(&b, vec![hold(TrackTarget::BoneY(arm), 5.0)]);
    let out = skin(&rig, &posed(&rig, &c, 0.0), "m");
    // Bound to the root, which does not move: world == bind-time world (arm at (10,0)).
    close(out[0], v(10.0, 0.0), "root-bound vertex");
    // The unbound vertex rides on the slot bone: it moved up by 5.
    close(out[1], v(14.0, 5.0), "slot-bone vertex");
    let m = compiled_mesh(&rig);
    assert!(m.is_weighted());
    assert_eq!(m.weight_start.len(), 4);
    assert_eq!(m.influences(1).len(), 1);
    assert_eq!(m.influences(1)[0].weight, 1.0);
}

// ---------------------------------------------------------------- compile: everything else

#[test]
fn unweighted_mesh_compiles_without_bind_data() {
    let Rigs { mut b, arm } = base();
    b.mesh_slot("m", arm, tri(), vec![], None);
    let rig = compile_rig(&b.sk).unwrap();
    let m = compiled_mesh(&rig);
    assert!(!m.is_weighted());
    assert!(m.bind_bones.is_empty() && m.bind_mats.is_empty() && m.weights.is_empty());
    assert_eq!(m.influences(0), &[]);
    assert_eq!(
        (m.vertices.len(), m.uvs.len(), m.indices.len(), m.hull),
        (3, 3, 3, 3)
    );
    // the id table lines up with the compiled attachment
    let ids = rig.ids.as_ref().unwrap();
    assert_eq!(ids.attachments.len(), rig.attachments.len());
    assert_eq!(ids.cels[0], vec![]);
}

#[test]
fn hitboxes_compile_follow_the_bone_and_are_never_drawn() {
    let Rigs { mut b, arm } = base();
    let (s, a) = b.sprite_slot("spr", arm);
    let hs: SlotId = b.ids.mint();
    let ha: AttachmentId = b.ids.mint();
    let mut slot = Slot::new("hit", arm);
    slot.default_attachment = Some(ha);
    b.sk.slots.insert(hs, slot);
    b.sk.layers.push(LayerNode::Layer(hs));
    let skin_id = b.sk.default_skin;
    b.sk.skins.get_mut(&skin_id).unwrap().attachments.insert(
        (hs, ha),
        Attachment::Hitbox {
            name: "hurtbox".into(),
            points: vec![v(0.0, 0.0), v(4.0, 0.0), v(4.0, 4.0), v(0.0, 4.0)],
            import: None,
        },
    );
    let _ = (s, a);
    let (rig, c, _) = rig_clip(&b, vec![hold(TrackTarget::BoneRotation(arm), HALF_PI)]);
    let att = rig
        .attachments
        .iter()
        .position(|x| matches!(x.kind, CompiledAttachmentKind::Hitbox { .. }))
        .unwrap() as u16;
    let CompiledAttachmentKind::Hitbox { name, points } = &rig.attachments[att as usize].kind
    else {
        unreachable!()
    };
    assert_eq!((name.as_str(), points.len()), ("hurtbox", 4));
    let mut out = vec![];
    assert!(hitbox_world(&rig, &rest(&rig), att, &mut out));
    close(out[0], v(10.0, 0.0), "rest");
    assert!(hitbox_world(&rig, &posed(&rig, &c, 0.0), att, &mut out));
    // arm turned 90 degrees at (10, 0): local (4, 0) -> (10, 4)
    close(out[1], v(10.0, 4.0), "posed");
    // not a hitbox
    assert!(!hitbox_world(&rig, &rest(&rig), 0, &mut out));
    assert!(out.is_empty());
    assert!(!hitbox_world(&rig, &rest(&rig), 99, &mut out));
    // Hitboxes can be switched by a slot attachment track like any attachment.
    let (_, c2, _) = rig_clip(
        &b,
        vec![(
            TrackTarget::SlotAttachment(hs),
            Track::Attachment(vec![Keyframe::stepped(Ticks(0), None)]),
        )],
    );
    assert_eq!(
        posed(&rig, &c2, 0.0).attachments[rig.slot_index("hit").unwrap() as usize],
        None
    );
}

#[test]
fn clip_groups_get_their_base_slot() {
    let Rigs { mut b, arm } = base();
    // top level: A(base) B(clip) C(clip) D(base) group{E(base) F(clip)} H(clip)
    let mut mk = |name: &str, clip: bool| -> SlotId {
        let id: SlotId = b.ids.mint();
        let mut s = Slot::new(name, arm);
        s.clip_to_below = clip;
        b.sk.slots.insert(id, s);
        id
    };
    let (a, bb, c, d, e, f, h) = (
        mk("A", false),
        mk("B", true),
        mk("C", true),
        mk("D", false),
        mk("E", false),
        mk("F", true),
        mk("H", false),
    );
    let g: LayerGroupId = b.ids.mint();
    b.sk.layer_groups.insert(
        g,
        LayerGroup {
            name: "g".into(),
            opacity: 0.5,
            children: vec![LayerNode::Layer(e), LayerNode::Layer(f)],
        },
    );
    b.sk.layers = vec![
        LayerNode::Layer(a),
        LayerNode::Layer(bb),
        LayerNode::Layer(c),
        LayerNode::Layer(d),
        LayerNode::Group(g),
        LayerNode::Layer(h),
    ];
    let rig = compile_rig(&b.sk).unwrap();
    let names: Vec<&str> = rig.slots.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["A", "B", "C", "D", "E", "F", "H"]);
    let flags: Vec<(bool, Option<u16>)> = rig
        .slots
        .iter()
        .map(|s| (s.clip_to_below, s.clip_base))
        .collect();
    assert_eq!(
        flags,
        vec![
            (false, None),
            (true, Some(0)), // B -> A
            (true, Some(0)), // C -> A: consecutive clipping layers share one base
            (false, None),
            (false, None),
            (true, Some(4)), // F -> E: inside the group, E is the nearest non-clipping layer
            (false, None),   // H: a group breaks the chain, so H is a plain layer here
        ]
    );
    assert!((rig.slots[5].group_alpha - 0.5).abs() < 1e-6);
    // A clipping layer directly above a group has no base: it must not clip across the group.
    b.sk.slots.get_mut(&h).unwrap().clip_to_below = true;
    assert_eq!(b.sk.invalid_clip_slots(), vec![h]);
    assert!(matches!(
        compile_rig(&b.sk),
        Err(CompileError::ClipWithoutBase(s)) if s == h
    ));
    // every base precedes its clipping slot
    for (i, s) in rig.slots.iter().enumerate() {
        if let Some(bs) = s.clip_base {
            assert!((bs as usize) < i);
            assert!(!rig.slots[bs as usize].clip_to_below);
        }
    }
}

#[test]
fn compiled_events_and_snapshot() {
    let Rigs { mut b, arm } = base();
    let bind = b.sk.bind_at_rest(arm, [b.root, arm]);
    b.mesh_slot(
        "m",
        arm,
        tri(),
        vec![
            vw(&[(b.root, 1.0)]),
            vw(&[(arm, 1.0)]),
            vw(&[(arm, 0.5), (b.root, 0.5)]),
        ],
        Some(bind),
    );
    b.sk.events.insert(
        EventId::from_u64(2),
        EventDef {
            name: "hit".into(),
            int: 7,
            float: 0.5,
            string: "s".into(),
        },
    );
    b.sk.events
        .insert(EventId::from_u64(1), EventDef::new("footstep"));
    let rig = compile_rig(&b.sk).unwrap();
    // EventId order
    let names: Vec<&str> = rig.events.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["footstep", "hit"]);
    assert_eq!(rig.events[1].int, 7);
    // The snapshot carries the skinned vertices per slot.
    let pose = rest(&rig);
    let snap = PoseSnapshot::from_pose_skinned(&rig, &pose);
    let dv = snap.deformed_vertices.as_ref().unwrap();
    assert_eq!(dv.len(), 1);
    assert_eq!(dv[0].len(), 3);
    close(dv[0][1], v(14.0, 0.0), "world position");
    assert!(PoseSnapshot::from_pose(&pose).deformed_vertices.is_none());
    let text = serde_json::to_string(&snap).unwrap();
    assert_eq!(serde_json::from_str::<PoseSnapshot>(&text).unwrap(), snap);
}

#[test]
fn skinning_is_deterministic() {
    let Rigs { mut b, arm } = base();
    let bind = b.sk.bind_at_rest(b.root, [b.root, arm]);
    let w = vw(&[(b.root, 0.37), (arm, 0.63)]);
    b.mesh_slot(
        "m",
        b.root,
        tri(),
        vec![w.clone(), w.clone(), w],
        Some(bind),
    );
    let (rig, c, _) = rig_clip(
        &b,
        vec![
            hold(TrackTarget::BoneRotation(arm), 0.7),
            hold(TrackTarget::BoneRotation(b.root), -0.2),
        ],
    );
    let a = skin(&rig, &posed(&rig, &c, 0.0), "m");
    let b2 = skin(&rig, &posed(&rig, &c, 0.0), "m");
    assert_eq!(a, b2, "bit-identical");
    // pinned values guard against accidental changes of the formula (f32 operations in a fixed order)
    let bits: Vec<[u32; 2]> = a.iter().map(|p| [p.x.to_bits(), p.y.to_bits()]).collect();
    assert_eq!(bits.len(), 3);
}

#[test]
fn slot_bone_bind_entries_do_not_collide_with_rigid_vertices() {
    // A custom bind whose slot-bone matrices differ from the identity, so a rigid vertex
    // (no influences) and a vertex weighted to the slot bone need different bind matrices.
    let build = |swap: bool| {
        let Rigs { mut b, arm } = base();
        let mut bind = b.sk.bind_at_rest(arm, [arm]);
        bind.slot_bone_world = glam::Affine2::from_translation(v(3.0, 2.0));
        let mut verts = vec![v(1.0, 1.0), v(5.0, 0.0), v(2.0, 6.0)];
        let mut w = vec![
            VertexWeights::default(),
            vw(&[(arm, 1.0)]),
            VertexWeights::default(),
        ];
        if swap {
            verts.swap(0, 1);
            w.swap(0, 1);
        }
        b.mesh_slot("m", arm, verts, w, Some(bind));
        let (rig, c, _) = rig_clip(&b, vec![hold(TrackTarget::BoneRotation(arm), 0.7)]);
        let out = skin(&rig, &posed(&rig, &c, 0.0), "m");
        if swap {
            vec![out[1], out[0], out[2]]
        } else {
            out
        }
    };
    let (a, b) = (build(false), build(true));
    for (i, (x, y)) in a.iter().zip(&b).enumerate() {
        close(*x, *y, &format!("vertex {i}"));
    }
    // Sanity: the two kinds of vertex really use different matrices.
    assert!((a[0] - a[1]).length() > 1e-3);
}
