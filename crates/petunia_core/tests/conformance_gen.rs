//! Builds the shared conformance rigs, writes/checks `tests/conformance/*` and verifies that the
//! committed goldens still match core's evaluator.
//!
//! `PETUNIA_BLESS=1 cargo test -p petunia_core --all-features --test conformance_gen` rewrites the
//! rig files and goldens. Without it the test only compares (rig files and goldens must be
//! current, goldens within `conformance::TOLERANCE`). See `tests/conformance/README.md`.
#![cfg(all(feature = "authoring", feature = "conformance"))]

use std::path::PathBuf;

use glam::Vec2;
use petunia_core::clip::*;
use petunia_core::conformance::*;
use petunia_core::id::*;
use petunia_core::math::Transform2D;
use petunia_core::runtime::*;
use petunia_core::runtime_format::v2::{self, Atlas, AtlasPage, AtlasRegion};
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;

mod common;
use common::*;

const SEC: i64 = 6_000;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/conformance")
}

struct Fixture {
    name: &'static str,
    rig: CompiledRig,
    clips: Vec<CompiledClip>,
    clip_ids: Vec<u64>,
    scenarios: Vec<Scenario>,
    /// A rig file made elsewhere (the gate demo's export) instead of one built from `rig`.
    json: Option<String>,
}

fn tr(x: f32, y: f32, rot: f32) -> Transform2D {
    Transform2D {
        rotation: rot,
        ..Transform2D::from_xy(x, y)
    }
}

fn ramp(keys: &[(i64, f32)]) -> Track {
    Track::Scalar(
        keys.iter()
            .map(|(t, v)| Keyframe::linear(Ticks(*t * SEC / 1000), *v))
            .collect(),
    )
}

fn sprite(b: &mut Builder, pivot: Vec2) -> Attachment {
    Attachment::Sprite {
        asset: b.ids.mint(),
        region: Some([0, 0, 16, 16]),
        pivot,
        local_transform: Transform2D::IDENTITY,
        import: None,
    }
}

fn mesh(
    b: &mut Builder,
    vertices: Vec<Vec2>,
    indices: Vec<u32>,
    weights: Vec<VertexWeights>,
    bind: Option<MeshBind>,
    local: Transform2D,
) -> Attachment {
    let n = vertices.len();
    let max_x = vertices.iter().map(|v| v.x).fold(f32::MIN, f32::max);
    let min_x = vertices.iter().map(|v| v.x).fold(f32::MAX, f32::min);
    let max_y = vertices.iter().map(|v| v.y).fold(f32::MIN, f32::max);
    let min_y = vertices.iter().map(|v| v.y).fold(f32::MAX, f32::min);
    let uvs = vertices
        .iter()
        .map(|v| {
            Vec2::new(
                (v.x - min_x) / (max_x - min_x).max(1.0),
                1.0 - (v.y - min_y) / (max_y - min_y).max(1.0),
            )
        })
        .collect();
    Attachment::Mesh {
        asset: b.ids.mint(),
        region: None,
        vertices,
        uvs,
        indices,
        hull: n as u32,
        weights,
        bind,
        local_transform: local,
        import: None,
    }
}

fn put(b: &mut Builder, skin: SkinId, slot: SlotId, att: AttachmentId, a: Attachment) {
    b.sk.skins
        .get_mut(&skin)
        .unwrap()
        .attachments
        .insert((slot, att), a);
}

fn new_skin(b: &mut Builder, name: &str) -> SkinId {
    let id: SkinId = b.ids.mint();
    b.sk.skins.insert(
        id,
        Skin {
            name: name.into(),
            attachments: Default::default(),
        },
    );
    id
}

fn slot_only(b: &mut Builder, name: &str, bone: BoneId) -> (SlotId, AttachmentId) {
    let slot: SlotId = b.ids.mint();
    let att: AttachmentId = b.ids.mint();
    let mut s = Slot::new(name, bone);
    s.default_attachment = Some(att);
    b.sk.slots.insert(slot, s);
    b.sk.layers.push(LayerNode::Layer(slot));
    (slot, att)
}

fn scenario(
    name: &str,
    skins: &[&str],
    scale: [f32; 2],
    tracks: &[TrackSpec],
    times: &[f64],
) -> Scenario {
    Scenario {
        name: name.into(),
        skins: skins.iter().map(|s| s.to_string()).collect(),
        scale,
        tracks: tracks.to_vec(),
        times: times.to_vec(),
        frames: Vec::new(),
    }
}

fn track(clip: &str) -> TrackSpec {
    TrackSpec {
        clip: clip.into(),
        mask: None,
        weight: 1.0,
        additive: false,
    }
}

fn masked(clip: &str, mask: &str, weight: f32) -> TrackSpec {
    TrackSpec {
        mask: Some(mask.into()),
        weight,
        ..track(clip)
    }
}

fn finish(
    name: &'static str,
    b: &mut Builder,
    clips: Vec<AnimationClip>,
    scenarios: Vec<Scenario>,
) -> Fixture {
    let rig = compile_rig(&b.sk).unwrap();
    let clip_ids: Vec<u64> = clips
        .iter()
        .map(|_| b.ids.mint::<ClipId>().0.get())
        .collect();
    let clips = clips
        .iter()
        .map(|c| compile_clip(&rig, c).unwrap())
        .collect();
    Fixture {
        name,
        rig,
        clips,
        clip_ids,
        scenarios,
        json: None,
    }
}

// ------------------------------------------------------------------ rig 1

/// Weighted meshes, deform, hitbox and skins that swap and add attachments.
fn mesh_skins() -> Fixture {
    let mut b = Builder::new();
    let spine = b.bone("spine", b.root, tr(0.0, 10.0, 0.0), 12.0);
    let arm = b.bone("arm", spine, tr(6.0, 10.0, 0.2), 10.0);
    let hand = b.bone("hand", arm, tr(10.0, 0.0, 0.0), 6.0);
    let default = b.sk.default_skin;

    // Body: a 3x2 grid skinned to root and spine, with a deform track.
    let (body, body_att) = {
        let root = b.root;
        slot_only(&mut b, "body", root)
    };
    let grid: Vec<Vec2> = [0.0, 12.0]
        .iter()
        .flat_map(|y| [-8.0, 0.0, 8.0].map(|x| Vec2::new(x, *y)))
        .collect();
    let tris = vec![0, 1, 4, 0, 4, 3, 1, 2, 5, 1, 5, 4];
    let w = |r: f32| VertexWeights(vec![(b.root, r), (spine, 1.0 - r)]).normalized();
    let weights = vec![w(1.0), w(1.0), w(1.0), w(0.5), w(0.25), w(0.0)];
    let bind = b.sk.bind_at_rest(b.root, [b.root, spine]);
    let a = mesh(
        &mut b,
        grid.clone(),
        tris.clone(),
        weights,
        Some(bind),
        tr(0.0, 0.0, 0.0),
    );
    put(&mut b, default, body, body_att, a);
    // A hitbox on the same slot.
    let hit_att: AttachmentId = b.ids.mint();
    put(
        &mut b,
        default,
        body,
        hit_att,
        Attachment::Hitbox {
            name: "torso".into(),
            points: vec![
                Vec2::new(-6.0, 0.0),
                Vec2::new(6.0, 0.0),
                Vec2::new(5.0, 14.0),
                Vec2::new(-5.0, 14.0),
            ],
            import: None,
        },
    );

    // Arm: 4-vertex strip skinned to arm and hand, slot bone is `arm`.
    let (arm_slot, arm_att) = slot_only(&mut b, "arm", arm);
    let strip = vec![
        Vec2::new(0.0, -2.0),
        Vec2::new(12.0, -2.0),
        Vec2::new(12.0, 2.0),
        Vec2::new(0.0, 2.0),
    ];
    let aw = |r: f32| VertexWeights(vec![(arm, r), (hand, 1.0 - r)]).normalized();
    let weights = vec![aw(1.0), aw(0.3), aw(0.3), aw(1.0)];
    let bind = b.sk.bind_at_rest(arm, [arm, hand]);
    let a = mesh(
        &mut b,
        strip.clone(),
        vec![0, 1, 2, 0, 2, 3],
        weights,
        Some(bind),
        tr(1.0, 0.5, 0.1),
    );
    put(&mut b, default, arm_slot, arm_att, a);

    // Head: a plain sprite on the spine; the "hat" slot has nothing in the default skin.
    let (head, head_att) = slot_only(&mut b, "head", spine);
    let a = sprite(&mut b, Vec2::new(8.0, 16.0));
    put(&mut b, default, head, head_att, a);
    let (hat, hat_att) = slot_only(&mut b, "hat", spine);

    // Skin "red": a different body mesh (5 vertices, so the body deform no longer applies).
    let red = new_skin(&mut b, "red");
    let pent = vec![
        Vec2::new(-8.0, 0.0),
        Vec2::new(8.0, 0.0),
        Vec2::new(10.0, 10.0),
        Vec2::new(0.0, 16.0),
        Vec2::new(-10.0, 10.0),
    ];
    let pw = |r: f32| VertexWeights(vec![(b.root, r), (spine, 1.0 - r)]).normalized();
    let weights = vec![pw(1.0), pw(1.0), pw(0.4), pw(0.0), pw(0.4)];
    let bind = b.sk.bind_at_rest(b.root, [b.root, spine]);
    let a = mesh(
        &mut b,
        pent,
        vec![0, 1, 2, 0, 2, 4, 2, 3, 4],
        weights,
        Some(bind),
        Transform2D::IDENTITY,
    );
    put(&mut b, red, body, body_att, a);
    let a = sprite(&mut b, Vec2::new(8.0, 16.0));
    put(&mut b, red, head, head_att, a);
    // Skin "tall": a different arm mesh and a hat; "red" + "tall" combine.
    let tall = new_skin(&mut b, "tall");
    let long = vec![
        Vec2::new(0.0, -3.0),
        Vec2::new(18.0, -3.0),
        Vec2::new(18.0, 3.0),
        Vec2::new(0.0, 3.0),
    ];
    let weights = vec![aw(1.0), aw(0.0), aw(0.0), aw(1.0)];
    let bind = b.sk.bind_at_rest(arm, [arm, hand]);
    let a = mesh(
        &mut b,
        long,
        vec![0, 1, 2, 0, 2, 3],
        weights,
        Some(bind),
        Transform2D::IDENTITY,
    );
    put(&mut b, tall, arm_slot, arm_att, a);
    let a = sprite(&mut b, Vec2::new(8.0, 0.0));
    put(&mut b, tall, hat, hat_att, a);

    // Eye: a cel sequence driven by a cel track. The default skin has cels {cb, cc}; "red"
    // swaps in {ca, cb} (cb with another image, ca only it has, cc missing so it falls back to
    // the default's), which sort differently, so a cel key must follow the cel ID, not a position.
    let (eye, eye_att) = slot_only(&mut b, "eye", spine);
    let mut cel_ids: [CelId; 3] = [b.ids.mint(), b.ids.mint(), b.ids.mint()];
    cel_ids.sort();
    let [ca, cb, cc] = cel_ids;
    let cel = |b: &mut Builder, x: f32| Cel {
        source: CelSource::Asset {
            asset: b.ids.mint(),
            region: Some([0, 0, 16, 16]),
            frame: None,
        },
        offset: Vec2::new(x, x * 0.5),
    };
    let seq = |cels| Attachment::Sequence {
        cels,
        local_transform: Transform2D::IDENTITY,
        import: None,
    };
    let cels = [(cb, cel(&mut b, 1.0)), (cc, cel(&mut b, 2.0))].into();
    put(&mut b, default, eye, eye_att, seq(cels));
    let cels = [(ca, cel(&mut b, 3.0)), (cb, cel(&mut b, 4.0))].into();
    put(&mut b, red, eye, eye_att, seq(cels));

    let skel: SkeletonId = b.ids.mint();
    let mut blink = AnimationClip::new("blink", skel, Ticks(SEC), 60.0);
    blink.looping = true;
    blink.tracks.insert(
        TrackTarget::Cel(eye, eye_att),
        Track::Cel(vec![
            Keyframe::stepped(Ticks(0), Some(cb)),
            Keyframe::stepped(Ticks(SEC / 4), Some(cc)),
            Keyframe::stepped(Ticks(SEC / 2), Some(ca)),
            Keyframe::stepped(Ticks(SEC * 3 / 4), None),
        ]),
    );
    let mut sway = AnimationClip::new("sway", skel, Ticks(SEC), 60.0);
    sway.looping = true;
    sway.tracks.insert(
        TrackTarget::BoneRotation(spine),
        ramp(&[(0, 0.0), (500, 0.35), (1000, 0.0)]),
    );
    sway.tracks.insert(
        TrackTarget::BoneRotation(arm),
        ramp(&[(0, -0.2), (500, 0.5), (1000, -0.2)]),
    );
    sway.tracks.insert(
        TrackTarget::BoneRotation(hand),
        ramp(&[(0, 0.0), (1000, 0.8)]),
    );
    sway.tracks
        .insert(TrackTarget::BoneX(b.root), ramp(&[(0, 0.0), (1000, 4.0)]));
    let off = |s: f32| -> Vec<Vec2> {
        (0..6)
            .map(|i| Vec2::new(s * (i as f32 - 2.5), s * 0.5))
            .collect()
    };
    sway.tracks.insert(
        TrackTarget::Deform(body, body_att),
        Track::Deform(vec![
            Keyframe::linear(Ticks(0), off(0.0)),
            Keyframe::linear(Ticks(SEC / 2), off(1.5)),
            Keyframe::linear(Ticks(SEC), off(0.0)),
        ]),
    );
    sway.tracks.insert(
        TrackTarget::SlotColor(head),
        Track::Color(vec![
            Keyframe::linear(Ticks(0), [1.0, 1.0, 1.0, 1.0]),
            Keyframe::linear(Ticks(SEC), [1.0, 0.5, 0.25, 0.5]),
        ]),
    );
    let mut pose = AnimationClip::new("pose", skel, Ticks(SEC / 2), 60.0);
    pose.tracks.insert(
        TrackTarget::BoneRotation(spine),
        ramp(&[(0, -0.3), (500, 0.3)]),
    );
    pose.tracks.insert(
        TrackTarget::SlotAttachment(hat),
        Track::Attachment(vec![
            Keyframe::stepped(Ticks(0), Some(hat_att)),
            Keyframe::stepped(Ticks(SEC / 4), None),
        ]),
    );
    let times = [0.0, 0.25, 0.5, 0.75, 1.0, 1.3];
    let scenarios = vec![
        scenario("default_sway", &[], [1.0, 1.0], &[track("sway")], &times),
        scenario("red_skin", &["red"], [1.0, 1.0], &[track("sway")], &times),
        scenario(
            "red_and_tall",
            &["red", "tall"],
            [1.0, 1.0],
            &[track("sway")],
            &times,
        ),
        scenario(
            "tall_flipped",
            &["tall"],
            [-1.0, 1.0],
            &[track("sway")],
            &times,
        ),
        scenario(
            "pose_hat",
            &["tall"],
            [1.0, -1.0],
            &[track("pose")],
            &[0.0, 0.2, 0.3, 0.5],
        ),
        scenario(
            "cels_default",
            &[],
            [1.0, 1.0],
            &[track("blink")],
            &[0.0, 0.3, 0.6, 0.8],
        ),
        scenario(
            "cels_red_skin",
            &["red"],
            [1.0, 1.0],
            &[track("blink")],
            &[0.0, 0.3, 0.6, 0.8],
        ),
        scenario(
            "cels_red_and_tall",
            &["red", "tall"],
            [-1.0, 1.0],
            &[track("blink")],
            &[0.0, 0.3, 0.6, 0.8],
        ),
    ];
    finish("mesh_skins", &mut b, vec![sway, pose, blink], scenarios)
}

// ------------------------------------------------------------------ rig 2

/// Clip groups (several layers on one base, a mesh base, a group inside a half transparent
/// layer group), events, draw-order, attachment swaps and colour tracks.
fn clip_groups_events() -> Fixture {
    let mut b = Builder::new();
    let body = b.bone("body", b.root, tr(0.0, 8.0, 0.0), 16.0);
    let head = b.bone("head", body, tr(0.0, 16.0, 0.0), 12.0);
    let default = b.sk.default_skin;

    let (torso, torso_att) = slot_only(&mut b, "torso", body);
    let a = sprite(&mut b, Vec2::new(8.0, 0.0));
    put(&mut b, default, torso, torso_att, a);
    let clipped = |b: &mut Builder, name: &str, bone: BoneId, pivot: Vec2| {
        let (s, a) = slot_only(b, name, bone);
        b.sk.slots.get_mut(&s).unwrap().clip_to_below = true;
        let att = sprite(b, pivot);
        put(b, default, s, a, att);
        (s, a)
    };
    let (shirt, shirt_att) = clipped(&mut b, "shirt", body, Vec2::new(8.0, 0.0));
    let (stripes, _) = clipped(&mut b, "stripes", body, Vec2::new(8.0, 2.0));
    // A second shirt attachment for the attachment track.
    let shirt_att2: AttachmentId = b.ids.mint();
    let a = sprite(&mut b, Vec2::new(6.0, 0.0));
    put(&mut b, default, shirt, shirt_att2, a);

    // A mesh as a clip base, with one clipping layer.
    let (badge, badge_att) = slot_only(&mut b, "badge", head);
    let diamond = vec![
        Vec2::new(0.0, -6.0),
        Vec2::new(6.0, 0.0),
        Vec2::new(0.0, 6.0),
        Vec2::new(-6.0, 0.0),
    ];
    let a = mesh(
        &mut b,
        diamond,
        vec![0, 1, 2, 0, 2, 3],
        Vec::new(),
        None,
        tr(0.0, 4.0, 0.0),
    );
    put(&mut b, default, badge, badge_att, a);
    let (icon, _) = clipped(&mut b, "badge_icon", head, Vec2::new(8.0, 8.0));

    // A clip group inside a layer group at half opacity.
    let (ghost_base, ghost_base_att) = slot_only(&mut b, "ghost_base", head);
    let a = sprite(&mut b, Vec2::new(8.0, 0.0));
    put(&mut b, default, ghost_base, ghost_base_att, a);
    let (ghost_clip, _) = clipped(&mut b, "ghost_clip", head, Vec2::new(4.0, 0.0));
    let (spark, spark_att) = slot_only(&mut b, "spark", head);
    let a = sprite(&mut b, Vec2::new(8.0, 8.0));
    put(&mut b, default, spark, spark_att, a);
    let g: LayerGroupId = b.ids.mint();
    b.sk.layers
        .retain(|n| !matches!(n, LayerNode::Layer(s) if *s == ghost_base || *s == ghost_clip));
    b.sk.layer_groups.insert(
        g,
        LayerGroup {
            name: "ghost".into(),
            opacity: 0.5,
            children: vec![LayerNode::Layer(ghost_base), LayerNode::Layer(ghost_clip)],
        },
    );
    // Put the group before "spark" (the last layer).
    let at = b.sk.layers.len() - 1;
    b.sk.layers.insert(at, LayerNode::Group(g));

    let steps: Vec<EventId> = (0..2).map(|_| b.ids.mint()).collect();
    for (id, (n, i, f, s)) in steps
        .iter()
        .zip([("footstep", 1, 0.5, "default"), ("blink", 0, 0.0, "")])
    {
        b.sk.events.insert(
            *id,
            EventDef {
                name: n.into(),
                int: i,
                float: f,
                string: s.into(),
            },
        );
    }

    let skel: SkeletonId = b.ids.mint();
    let mut main = AnimationClip::new("main", skel, Ticks(2 * SEC), 60.0);
    main.looping = true;
    main.tracks.insert(
        TrackTarget::BoneRotation(head),
        ramp(&[(0, 0.0), (1000, 0.4), (2000, 0.0)]),
    );
    main.tracks
        .insert(TrackTarget::BoneX(body), ramp(&[(0, -2.0), (2000, 2.0)]));
    main.tracks.insert(
        TrackTarget::SlotAttachment(shirt),
        Track::Attachment(vec![
            Keyframe::stepped(Ticks(0), Some(shirt_att)),
            Keyframe::stepped(Ticks(SEC), Some(shirt_att2)),
        ]),
    );
    main.tracks.insert(
        TrackTarget::SlotColor(stripes),
        Track::Color(vec![
            Keyframe::linear(Ticks(0), [1.0, 1.0, 1.0, 1.0]),
            Keyframe::linear(Ticks(2 * SEC), [0.2, 0.4, 0.8, 0.25]),
        ]),
    );
    main.tracks.insert(
        TrackTarget::SlotColor(icon),
        Track::Color(vec![Keyframe::stepped(Ticks(0), [1.0, 0.5, 0.5, 1.0])]),
    );
    // At 1.0 s the spark layer moves two places back (behind the ghost group).
    main.tracks.insert(
        TrackTarget::DrawOrder,
        Track::DrawOrder(vec![
            Keyframe::stepped(Ticks(0), Vec::new()),
            Keyframe::stepped(Ticks(SEC), vec![(spark, -2)]),
        ]),
    );
    let ev = |ms: i64, name: &str, int: i32, f: f32, s: &str| {
        Keyframe::stepped(
            Ticks(ms * SEC / 1000),
            EventKey {
                name: name.into(),
                int,
                float_bits: f.to_bits(),
                string: s.into(),
            },
        )
    };
    main.tracks.insert(
        TrackTarget::Events,
        Track::Events(vec![
            ev(300, "footstep", 1, 0.5, "left"),
            ev(1300, "footstep", 2, 0.75, "right"),
            ev(1700, "blink", 0, 0.0, ""),
        ]),
    );
    let times = [0.0, 0.2, 0.4, 0.9, 1.1, 1.5, 1.8, 2.2, 2.6];
    let scenarios = vec![
        scenario("main_loop", &[], [1.0, 1.0], &[track("main")], &times),
        scenario(
            "main_mirrored",
            &[],
            [-1.0, 1.0],
            &[track("main")],
            &[0.0, 0.5, 1.5],
        ),
    ];
    finish("clip_groups_events", &mut b, vec![main], scenarios)
}

// ------------------------------------------------------------------ rig 3

/// Two-bone IK, FABRIK, a transform constraint, mix channels and bone-masked mixing.
fn constraints_masks() -> Fixture {
    let mut b = Builder::new();
    let up = b.bone("up", b.root, tr(0.0, 0.0, 0.0), 10.0);
    let lo = b.bone("lo", up, tr(10.0, 0.0, 0.0), 10.0);
    let ik_target = b.bone("ik_target", b.root, tr(12.0, 8.0, 0.0), 1.0);
    let t1 = b.bone("t1", b.root, tr(0.0, -6.0, 0.0), 8.0);
    let t2 = b.bone("t2", t1, tr(8.0, 0.0, 0.0), 8.0);
    let t3 = b.bone("t3", t2, tr(8.0, 0.0, 0.0), 8.0);
    let tail_target = b.bone("tail_target", b.root, tr(12.0, -14.0, 0.0), 1.0);
    let copier = b.bone("copier", b.root, tr(0.0, 20.0, 0.0), 4.0);
    let copy_src = b.bone("copy_src", b.root, tr(3.0, 3.0, 0.0), 4.0);
    let default = b.sk.default_skin;

    // A sleeve mesh skinned to the IK chain, so the constraint result shows in skinned vertices.
    let (sleeve, sleeve_att) = slot_only(&mut b, "sleeve", up);
    let verts = vec![
        Vec2::new(0.0, -2.0),
        Vec2::new(10.0, -2.0),
        Vec2::new(20.0, -2.0),
        Vec2::new(20.0, 2.0),
        Vec2::new(10.0, 2.0),
        Vec2::new(0.0, 2.0),
    ];
    let sw = |a: f32| VertexWeights(vec![(up, a), (lo, 1.0 - a)]).normalized();
    let weights = vec![sw(1.0), sw(0.5), sw(0.0), sw(0.0), sw(0.5), sw(1.0)];
    let bind = b.sk.bind_at_rest(up, [up, lo]);
    let a = mesh(
        &mut b,
        verts,
        vec![0, 1, 4, 0, 4, 5, 1, 2, 3, 1, 3, 4],
        weights,
        Some(bind),
        Transform2D::IDENTITY,
    );
    put(&mut b, default, sleeve, sleeve_att, a);
    for (name, bone) in [("tail_tip", t3), ("copier", copier)] {
        let (s, a) = slot_only(&mut b, name, bone);
        let att = sprite(&mut b, Vec2::new(8.0, 8.0));
        put(&mut b, default, s, a, att);
    }
    let ik = b.two_bone_ik(up, lo, ik_target, true);
    let fab: ConstraintId = b.ids.mint();
    b.sk.constraints.insert(
        fab,
        Constraint::Fabrik {
            name: "tail".into(),
            chain: vec![t1, t2, t3],
            target_bone: tail_target,
            iterations: 12,
            tolerance: 0.01,
            mix: 0.75,
            stretch: false,
        },
    );
    b.sk.constraint_order.push(fab);
    let trc: ConstraintId = b.ids.mint();
    b.sk.constraints.insert(
        trc,
        Constraint::Transform {
            name: "copy".into(),
            bones: vec![copier],
            target_bone: copy_src,
            mix: TransformChannels {
                rotation: 1.0,
                x: 0.5,
                y: 0.5,
                scale_x: 0.25,
                scale_y: 0.0,
                shear_y: 0.0,
            },
            offset: TransformChannels {
                rotation: 0.1,
                x: 1.0,
                y: -1.0,
                scale_x: 0.5,
                scale_y: 0.0,
                shear_y: 0.0,
            },
            local: false,
        },
    );
    b.sk.constraint_order.push(trc);
    let (m_arm, m_tail): (BoneMaskId, BoneMaskId) = (b.ids.mint(), b.ids.mint());
    b.sk.masks
        .insert(m_arm, BoneMask::new("arm", [up]).with_descendants());
    b.sk.masks
        .insert(m_tail, BoneMask::new("tail", [t1]).with_descendants());
    let ev: EventId = b.ids.mint();
    b.sk.events.insert(
        ev,
        EventDef {
            name: "reach".into(),
            int: 3,
            float: 1.5,
            string: "tail".into(),
        },
    );

    let skel: SkeletonId = b.ids.mint();
    let mut wave = AnimationClip::new("wave", skel, Ticks(SEC), 60.0);
    wave.looping = true;
    wave.tracks.insert(
        TrackTarget::BoneRotation(up),
        ramp(&[(0, 0.0), (1000, 0.6)]),
    );
    wave.tracks.insert(
        TrackTarget::BoneY(ik_target),
        ramp(&[(0, 0.0), (500, 6.0), (1000, 0.0)]),
    );
    wave.tracks
        .insert(TrackTarget::IkMix(ik), ramp(&[(0, 1.0), (1000, 0.4)]));
    wave.tracks.insert(
        TrackTarget::ConstraintMix(fab, ConstraintChannel::Mix),
        ramp(&[(0, 0.25), (1000, 1.0)]),
    );
    wave.tracks.insert(
        TrackTarget::ConstraintMix(trc, ConstraintChannel::Rotate),
        ramp(&[(0, 1.0), (1000, 0.0)]),
    );
    wave.tracks.insert(
        TrackTarget::ConstraintMix(trc, ConstraintChannel::X),
        ramp(&[(0, 0.0), (1000, 1.0)]),
    );
    wave.tracks.insert(
        TrackTarget::BoneRotation(copy_src),
        ramp(&[(0, 0.0), (1000, 1.0)]),
    );
    wave.tracks.insert(
        TrackTarget::BoneX(tail_target),
        ramp(&[(0, 0.0), (1000, -6.0)]),
    );
    wave.tracks.insert(
        TrackTarget::Events,
        Track::Events(vec![Keyframe::stepped(
            Ticks(SEC * 6 / 10),
            EventKey {
                name: "reach".into(),
                int: 3,
                float_bits: 1.5f32.to_bits(),
                string: "tail".into(),
            },
        )]),
    );
    let mut idle = AnimationClip::new("idle", skel, Ticks(SEC), 60.0);
    idle.looping = true;
    idle.tracks.insert(
        TrackTarget::BoneRotation(up),
        ramp(&[(0, -0.3), (1000, -0.3)]),
    );
    idle.tracks.insert(
        TrackTarget::BoneRotation(t1),
        ramp(&[(0, 0.0), (250, 0.3), (750, -0.3), (1000, 0.0)]),
    );
    idle.tracks.insert(
        TrackTarget::BoneY(tail_target),
        ramp(&[(0, 0.0), (1000, 5.0)]),
    );
    idle.tracks.insert(
        TrackTarget::BoneRotation(copy_src),
        ramp(&[(0, 0.5), (1000, -0.5)]),
    );
    let times = [0.0, 0.25, 0.5, 0.75, 1.0, 1.25];
    let additive = TrackSpec {
        additive: true,
        weight: 0.5,
        ..track("idle")
    };
    let scenarios = vec![
        scenario("wave", &[], [1.0, 1.0], &[track("wave")], &times),
        scenario("idle", &[], [1.0, 1.0], &[track("idle")], &times),
        scenario(
            "idle_under_masked_wave",
            &[],
            [1.0, 1.0],
            &[track("idle"), masked("wave", "arm", 0.6)],
            &times,
        ),
        scenario(
            "wave_under_masked_idle",
            &[],
            [1.0, 1.0],
            &[track("wave"), masked("idle", "tail", 1.0)],
            &times,
        ),
        scenario(
            "wave_plus_additive_idle",
            &[],
            [1.0, -1.0],
            &[track("wave"), additive],
            &times,
        ),
    ];
    finish("constraints_masks", &mut b, vec![wave, idle], scenarios)
}

// ------------------------------------------------------------------ rig 4

/// The P2 gate character (`examples/p2-gate`, exported to `examples/godot-demo/assets/gate.json`
/// by `cargo run -p petunia_cli --example gen_gate`): a mesh-deformed character with two
/// outfits, IK legs, a FABRIK cape, clipping, cels, events, a walk and an idle clip. The fixture
/// is the real export, so the same file is what the demos play.
fn gate() -> Fixture {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/godot-demo/assets/gate.json");
    let json = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}; run the gen_gate example", path.display()));
    let (rig, clips) = v2::load_json(&json).unwrap();
    // Event times are 100 ms and 500 ms into the walk: no sample time lands on one.
    let times: Vec<f64> = (0..10).map(|i| i as f64 * 0.11).collect();
    let idle_times: Vec<f64> = (0..8).map(|i| i as f64 * 0.17).collect();
    let walk = [track("walk")];
    let idle = [track("idle")];
    let scenarios = vec![
        scenario("casual_walk", &["casual"], [1.0, 1.0], &walk, &times),
        scenario("armor_walk", &["armor"], [1.0, 1.0], &walk, &times),
        scenario("casual_idle", &["casual"], [1.0, 1.0], &idle, &idle_times),
        scenario("armor_idle", &["armor"], [1.0, 1.0], &idle, &idle_times),
        // Legs walk while the upper body (spine, head, arms, cape) idles at half weight.
        scenario(
            "armor_walk_idle_upper",
            &["armor"],
            [1.0, 1.0],
            &[track("walk"), masked("idle", "upper", 0.5)],
            &times,
        ),
        scenario(
            "casual_idle_legs_walk",
            &["casual"],
            [1.0, 1.0],
            &[track("idle"), masked("walk", "legs", 1.0)],
            &times,
        ),
        scenario("armor_walk_flipped", &["armor"], [-1.0, 1.0], &walk, &times),
    ];
    Fixture {
        name: "gate",
        rig,
        clips,
        clip_ids: Vec::new(),
        scenarios,
        json: Some(json),
    }
}

// ------------------------------------------------------------------ files

fn atlas_for(rig: &CompiledRig) -> Atlas {
    let mut n = 0usize;
    let mut see = |r: u32| {
        if r != CompiledCel::EMPTY_REGION {
            n = n.max(r as usize + 1)
        }
    };
    for a in rig.attachments.iter().chain(
        rig.skins
            .iter()
            .flat_map(|s| s.attachments.iter().map(|e| &e.payload)),
    ) {
        match &a.kind {
            CompiledAttachmentKind::Sprite { region, .. } => see(*region),
            CompiledAttachmentKind::Mesh(m) => see(m.region),
            CompiledAttachmentKind::Sequence { cels } => cels.iter().for_each(|c| see(c.region)),
            CompiledAttachmentKind::Hitbox { .. } => {}
        }
    }
    // Placeholder page: the fixtures only test poses, no image is shipped.
    Atlas {
        pages: vec![AtlasPage {
            image_path: "conformance.atlas.png".into(),
        }],
        regions: (0..n)
            .map(|i| AtlasRegion {
                page: 0,
                rect: [(i as u32 % 8) * 16, (i as u32 / 8) * 16, 16, 16],
                rotated: false,
                trim_offset: [0, 0],
                original_size: [16, 16],
            })
            .collect(),
    }
}

fn region_sizes(atlas: &Atlas) -> Vec<[f32; 2]> {
    atlas
        .regions
        .iter()
        .map(|r| [r.original_size[0] as f32, r.original_size[1] as f32])
        .collect()
}

fn rig_json(f: &Fixture) -> String {
    if let Some(json) = &f.json {
        return json.clone();
    }
    let file =
        v2::to_runtime_file_with_clip_ids(&f.rig, &f.clips, &f.clip_ids, atlas_for(&f.rig), true);
    let mut s = v2::to_json(&file);
    s.push('\n');
    s
}

/// Numbers within `1e-6`, everything else equal.
fn json_close(a: &serde_json::Value, b: &serde_json::Value, path: &str) -> Result<(), String> {
    use serde_json::Value::*;
    match (a, b) {
        (Number(x), Number(y)) => match (x.as_f64(), y.as_f64()) {
            (Some(x), Some(y)) if (x - y).abs() <= 1e-6 * x.abs().max(1.0) => Ok(()),
            _ => Err(format!("{path}: {x} vs {y}")),
        },
        (Array(x), Array(y)) if x.len() == y.len() => x
            .iter()
            .zip(y)
            .enumerate()
            .try_for_each(|(i, (x, y))| json_close(x, y, &format!("{path}[{i}]"))),
        (Object(x), Object(y)) if x.len() == y.len() => x.iter().try_for_each(|(k, x)| {
            y.get(k)
                .ok_or_else(|| format!("{path}.{k} missing"))
                .and_then(|y| json_close(x, y, &format!("{path}.{k}")))
        }),
        (x, y) if x == y => Ok(()),
        _ => Err(format!("{path}: {a} vs {b}")),
    }
}

fn generate(f: &Fixture) -> GoldenSet {
    let mut scenarios = f.scenarios.clone();
    // The goldens come from the file's rig (what runtimes will load), not the in-memory one.
    let loaded = v2::load_json(&rig_json(f)).unwrap();
    let sizes = region_sizes(&v2::parse_json(&rig_json(f)).unwrap().atlas);
    for sc in &mut scenarios {
        sc.frames = run_scenario(&loaded.0, &loaded.1, sc, &sizes).unwrap();
    }
    GoldenSet {
        schema: SCHEMA,
        rig_file: format!("{}.json", f.name),
        tolerance: TOLERANCE,
        scenarios,
    }
}

fn fixtures() -> Vec<Fixture> {
    vec![
        mesh_skins(),
        clip_groups_events(),
        constraints_masks(),
        gate(),
    ]
}

#[test]
fn conformance_goldens_are_current() {
    let bless = std::env::var("PETUNIA_BLESS").is_ok_and(|v| !v.is_empty() && v != "0");
    for f in fixtures() {
        let json = rig_json(&f);
        let golden = generate(&f);
        let rig_path = dir().join(format!("{}.json", f.name));
        let golden_path = dir().join(format!("{}.golden.json", f.name));
        if bless {
            std::fs::write(&rig_path, &json).unwrap();
            std::fs::write(&golden_path, golden_to_json(&golden)).unwrap();
            continue;
        }
        let committed = std::fs::read_to_string(&rig_path)
            .unwrap_or_else(|e| panic!("{}: {e}; run with PETUNIA_BLESS=1", rig_path.display()));
        let (a, b): (serde_json::Value, serde_json::Value) = (
            serde_json::from_str(&committed).unwrap(),
            serde_json::from_str(&json).unwrap(),
        );
        json_close(&a, &b, "").unwrap_or_else(|e| {
            panic!(
                "{} is stale ({e}); run with PETUNIA_BLESS=1",
                rig_path.display()
            )
        });
        let text = std::fs::read_to_string(&golden_path)
            .unwrap_or_else(|e| panic!("{}: {e}; run with PETUNIA_BLESS=1", golden_path.display()));
        let committed = parse_golden(&text).unwrap();
        assert_eq!(committed.rig_file, golden.rig_file);
        assert_eq!(committed.scenarios.len(), golden.scenarios.len());
        // Core's evaluator still produces the committed frames.
        let (rig, clips) = v2::load_json(&committed_rig(&f)).unwrap();
        let sizes = region_sizes(&v2::parse_json(&committed_rig(&f)).unwrap().atlas);
        for sc in &committed.scenarios {
            let frames = run_scenario(&rig, &clips, sc, &sizes).unwrap();
            let diffs = compare_scenario(sc, &frames, committed.tolerance);
            assert!(
                diffs.is_empty(),
                "{}: golden is stale: {:#?}",
                f.name,
                &diffs[..diffs.len().min(10)]
            );
        }
    }
}

fn committed_rig(f: &Fixture) -> String {
    std::fs::read_to_string(dir().join(format!("{}.json", f.name))).unwrap()
}

#[test]
fn fixtures_exercise_the_advertised_features() {
    let all = fixtures();
    let rig = |n: &str| &all.iter().find(|f| f.name == n).unwrap().rig;
    let ms = rig("mesh_skins");
    assert!(
        ms.attachments
            .iter()
            .any(|a| matches!(&a.kind, CompiledAttachmentKind::Mesh(m) if m.is_weighted()))
    );
    assert!(
        ms.attachments
            .iter()
            .any(|a| matches!(a.kind, CompiledAttachmentKind::Hitbox { .. }))
    );
    assert!(ms.skins.len() == 2 && ms.skins.iter().all(|s| !s.attachments.is_empty()));
    assert!(all[0].clips.iter().any(|c| !c.deform_tracks.is_empty()));
    let ce = rig("clip_groups_events");
    assert!(ce.slots.iter().filter(|s| s.clip_to_below).count() >= 4);
    assert!(ce.slots.iter().any(|s| s.group_alpha < 1.0));
    assert!(!ce.events.is_empty());
    let cm = rig("constraints_masks");
    assert_eq!(cm.constraints.len(), 3);
    assert_eq!(cm.masks.len(), 2);
    let gate = rig("gate");
    assert_eq!(gate.skins.len(), 2);
    assert_eq!(gate.masks.len(), 2);
    assert_eq!(gate.constraints.len(), 3);
    assert!(
        gate.skins
            .iter()
            .flat_map(|s| s.attachments.iter().map(|e| &e.payload))
            .filter(|a| matches!(&a.kind, CompiledAttachmentKind::Mesh(m) if m.is_weighted()))
            .count()
            >= 4
    );
    assert!(gate.slots.iter().any(|s| s.clip_to_below));
    assert!(all[3].clips.iter().any(|c| !c.deform_tracks.is_empty()));
    let gate_events: usize = generate(&all[3])
        .scenarios
        .iter()
        .flat_map(|s| &s.frames)
        .map(|f| f.events.len())
        .sum();
    assert!(gate_events >= 3, "gate events fired: {gate_events}");
    // Every scenario has events or poses to compare, and the ones with events do fire them.
    let fired: usize = generate(&all[1])
        .scenarios
        .iter()
        .flat_map(|s| &s.frames)
        .map(|f| f.events.len())
        .sum();
    assert!(fired >= 3, "events fired: {fired}");
}

#[test]
fn skin_sequences_use_the_canonical_cel_order() {
    let f = mesh_skins();
    let rig = &f.rig;
    let eye = rig.slot_index("eye").unwrap();
    let ai = rig.slots[eye as usize].default_attachment.unwrap() as usize;
    // Default cels first, then the cel only "red" has.
    assert_eq!(rig.ids.as_ref().unwrap().cels[ai].len(), 3);
    let CompiledAttachmentKind::Sequence { cels: def } = &rig.attachments[ai].kind else {
        panic!()
    };
    let red = rig.with_skins(&[rig.skin_index("red").unwrap()]);
    let CompiledAttachmentKind::Sequence { cels: red } = &red.attachments[ai].kind else {
        panic!()
    };
    assert_eq!(red.len(), 3);
    // cb: red's own image; cc: missing in red, the default's; ca: red only.
    assert_ne!(red[0].region, def[0].region);
    assert_eq!(red[1], def[1]);
    assert_ne!(red[2].region, CompiledCel::EMPTY_REGION);
}
