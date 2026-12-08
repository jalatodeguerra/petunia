//! Runtime format v2 with FABRIK / transform constraints, bone masks and keyed mix channels:
//! round trips, conformance of the loaded rig, corrupt-input rejection.
#![cfg(all(feature = "authoring", feature = "runtime-json"))]

use glam::Vec2;
use petunia_core::clip::*;
use petunia_core::eval::*;
use petunia_core::id::*;
use petunia_core::math::Transform2D;
use petunia_core::runtime::*;
use petunia_core::runtime_format::{self, v1, v2};
use petunia_core::skeleton::*;
use petunia_core::time::{TICKS_PER_SECOND, Ticks};

mod common;
use common::*;

const FIXTURE: &str = "tests/fixtures/rig_v2_cons_snapshot.json";
const SEC: i64 = TICKS_PER_SECOND;

fn sample() -> (CompiledRig, Vec<CompiledClip>, v1::Atlas) {
    let mut b = Builder::new();
    let up = b.bone("up", b.root, t(0.0, 0.0), 10.0);
    let lo = b.bone("lo", up, t(10.0, 0.0), 10.0);
    let ik_target = b.bone("ik_target", b.root, t(12.0, 8.0), 1.0);
    let t1 = b.bone("t1", b.root, t(0.0, -5.0), 8.0);
    let t2 = b.bone("t2", t1, t(8.0, 0.0), 8.0);
    let t3 = b.bone("t3", t2, t(8.0, 0.0), 8.0);
    let tail_target = b.bone("tail_target", b.root, t(10.0, -12.0), 1.0);
    let copier = b.bone("copier", b.root, t(0.0, 20.0), 4.0);
    let copy_src = b.bone("copy_src", b.root, t(3.0, 3.0), 4.0);
    b.sprite_slot("slot_up", up);
    b.sprite_slot("slot_t3", t3);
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
            stretch: true,
        },
    );
    b.sk.constraint_order.push(fab);
    let tr: ConstraintId = b.ids.mint();
    b.sk.constraints.insert(
        tr,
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
                shear_y: 1.0,
            },
            offset: TransformChannels {
                rotation: 0.1,
                x: 1.0,
                y: -1.0,
                scale_x: 0.5,
                scale_y: 0.0,
                shear_y: 0.05,
            },
            local: false,
        },
    );
    b.sk.constraint_order.push(tr);
    let m1: BoneMaskId = b.ids.mint();
    let m2: BoneMaskId = b.ids.mint();
    b.sk.masks
        .insert(m1, BoneMask::new("tail", [t1]).with_descendants());
    b.sk.masks.insert(m2, BoneMask::new("arm", [up, lo]));
    let rig = compile_rig(&b.sk).unwrap();

    let skel: SkeletonId = b.ids.mint();
    let mut clip = AnimationClip::new("wave", skel, Ticks(SEC), 60.0);
    let ramp = |a: f32, z: f32| {
        Track::Scalar(vec![
            Keyframe::linear(Ticks(0), a),
            Keyframe::linear(Ticks(SEC), z),
        ])
    };
    clip.tracks
        .insert(TrackTarget::BoneRotation(up), ramp(0.0, 0.6));
    clip.tracks
        .insert(TrackTarget::BoneY(ik_target), ramp(0.0, 4.0));
    clip.tracks.insert(TrackTarget::IkMix(ik), ramp(1.0, 0.5));
    clip.tracks.insert(
        TrackTarget::ConstraintMix(fab, ConstraintChannel::Mix),
        ramp(0.25, 1.0),
    );
    clip.tracks.insert(
        TrackTarget::ConstraintMix(tr, ConstraintChannel::Rotate),
        ramp(1.0, 0.0),
    );
    clip.tracks.insert(
        TrackTarget::ConstraintMix(tr, ConstraintChannel::X),
        ramp(0.0, 1.0),
    );
    clip.tracks
        .insert(TrackTarget::BoneRotation(copy_src), ramp(0.0, 1.0));
    let c = compile_clip(&rig, &clip).unwrap();
    let atlas = v1::Atlas {
        pages: vec![v1::AtlasPage {
            image_path: "atlas0.png".into(),
        }],
        regions: (0..2)
            .map(|i| v1::AtlasRegion {
                page: 0,
                rect: [i * 8, 0, 8, 8],
                rotated: false,
                trim_offset: [0, 0],
                original_size: [8, 8],
            })
            .collect(),
    };
    (rig, vec![c], atlas)
}

fn file_json() -> String {
    let (rig, clips, atlas) = sample();
    v2::to_json(&v2::to_runtime_file(&rig, &clips, atlas, false))
}

fn poses(rig: &CompiledRig, clips: &[CompiledClip]) -> Vec<Vec<[f32; 12]>> {
    let mut out = Vec::new();
    for mask in [None, Some(0u16), Some(1)] {
        for mode in [SampleMode::Override, SampleMode::Additive] {
            for time in [0.0, 0.3, 0.5, 1.0] {
                let mut s = ClipSample::new(&clips[0], time);
                s.mode = mode;
                s.weight = 0.8;
                s.mask = mask;
                let mut pose = PoseBuffer::new(rig);
                let mut state = InstanceState::new(1);
                evaluate(rig, &[s], &mut pose, &mut state, 0.0);
                out.push(
                    pose.world
                        .iter()
                        .map(|w| w.affine.to_cols_array())
                        .collect(),
                );
            }
        }
    }
    out
}

#[test]
fn json_schema_with_constraints_and_masks_is_pinned() {
    let json = file_json();
    if std::env::var("UPDATE_SNAPSHOT").is_ok() {
        std::fs::write(FIXTURE, &json).unwrap();
    }
    let pinned = std::fs::read_to_string(FIXTURE).expect("fixture present");
    assert_eq!(
        json.trim_end(),
        pinned.trim_end(),
        "runtime format v2 changed: bump the version or update the snapshot deliberately"
    );
    // The pinned file loads and animates like the freshly compiled rig.
    let (rig, clips) = v2::load_json(&pinned).unwrap();
    let (rig0, clips0, _) = sample();
    assert_eq!(poses(&rig, &clips), poses(&rig0, &clips0));
}

#[test]
fn round_trip_is_exact_and_evaluates_identically() {
    let (rig, clips, atlas) = sample();
    let text = v2::to_json(&v2::to_runtime_file(&rig, &clips, atlas.clone(), true));
    let loaded = runtime_format::load_file_json(&text).unwrap();
    assert_eq!(loaded.major, 2);
    let mut want = rig.clone();
    want.ids = None;
    assert_eq!(loaded.rig, want);
    assert_eq!(loaded.clips, clips);
    assert_eq!(poses(&loaded.rig, &loaded.clips), poses(&rig, &clips));
    // Masks keep their names and resolved bones; the loader derived the covered slots.
    assert_eq!(loaded.rig.mask_index("tail"), rig.mask_index("tail"));
    let tail = &loaded.rig.masks[loaded.rig.mask_index("tail").unwrap() as usize];
    assert_eq!(tail.slots, [false, true]);
    // Writing the loaded rig again gives the same bytes.
    let again = v2::to_json(&v2::to_runtime_file(
        &loaded.rig,
        &loaded.clips,
        atlas,
        false,
    ));
    assert_eq!(
        again,
        v2::to_json(&v2::to_runtime_file(&rig, &clips, loaded.atlas, false))
    );
}

#[test]
fn a_rig_without_the_new_features_writes_the_old_shape() {
    let mut b = Builder::new();
    b.bone("a", b.root, Transform2D::IDENTITY, 1.0);
    let rig = compile_rig(&b.sk).unwrap();
    let text = v2::to_json(&v2::to_runtime_file(
        &rig,
        &[],
        v1::Atlas {
            pages: vec![],
            regions: vec![],
        },
        false,
    ));
    assert!(!text.contains("masks") && !text.contains("constraint_channel_tracks"));
    // And a file from before them loads.
    let old = std::fs::read_to_string("tests/fixtures/rig_v2_snapshot.json").unwrap();
    v2::load_json(&old).unwrap();
}

#[test]
fn v1_writer_drops_constraints_it_cannot_express() {
    let (rig, _, _) = sample();
    let f = v1::rig_to_v1(&rig);
    assert_eq!(
        f.constraints.len(),
        1,
        "only the two-bone IK is representable"
    );
}

#[test]
fn v1_writer_remaps_and_drops_constraint_tracks() {
    let mut b = Builder::new();
    let t1 = b.bone("t1", b.root, t(0.0, 0.0), 8.0);
    let t2 = b.bone("t2", t1, t(8.0, 0.0), 8.0);
    let tg = b.bone("tg", b.root, t(5.0, 5.0), 1.0);
    let up = b.bone("up", b.root, t(0.0, 10.0), 10.0);
    let lo = b.bone("lo", up, t(10.0, 0.0), 10.0);
    let ik_t = b.bone("ik_t", b.root, t(12.0, 18.0), 1.0);
    // Fabrik first, so the two-bone IK moves from index 1 to index 0 in v1.
    let fab: ConstraintId = b.ids.mint();
    b.sk.constraints.insert(
        fab,
        Constraint::Fabrik {
            name: "f".into(),
            chain: vec![t1, t2],
            target_bone: tg,
            iterations: 8,
            tolerance: 0.01,
            mix: 1.0,
            stretch: false,
        },
    );
    b.sk.constraint_order.push(fab);
    let ik = b.two_bone_ik(up, lo, ik_t, true);
    let rig = compile_rig(&b.sk).unwrap();
    let skel: SkeletonId = b.ids.mint();
    let mut clip = AnimationClip::new("c", skel, Ticks(SEC), 60.0);
    let ramp = |a: f32, z: f32| {
        Track::Scalar(vec![
            Keyframe::linear(Ticks(0), a),
            Keyframe::linear(Ticks(SEC), z),
        ])
    };
    clip.tracks.insert(
        TrackTarget::ConstraintMix(fab, ConstraintChannel::Mix),
        ramp(1.0, 0.5),
    );
    clip.tracks.insert(TrackTarget::IkMix(ik), ramp(1.0, 0.25));
    let c = compile_clip(&rig, &clip).unwrap();
    let atlas = v1::Atlas {
        pages: vec![],
        regions: vec![],
    };
    let f = v1::to_runtime_file(&rig, &[c], atlas, false);
    assert_eq!(f.rig.constraints.len(), 1);
    assert_eq!(
        f.clips[0].ik_mix_tracks.len(),
        1,
        "fabrik mix track dropped"
    );
    assert_eq!(f.clips[0].ik_mix_tracks[0].constraint, 0, "index remapped");
    // The written file loads.
    v1::from_runtime_file(&f).unwrap();
}

#[test]
fn v2_minor_is_one_and_loads_2_0_files() {
    assert_eq!((v2::MAJOR, v2::MINOR), (2, 1));
    let mut v: serde_json::Value = serde_json::from_str(&file_json()).unwrap();
    assert_eq!(v["format_version"], serde_json::json!([2, 1]));
    v["format_version"] = serde_json::json!([2, 0]);
    v2::load_json(&v.to_string()).unwrap();
}

type Edit = Box<dyn Fn(&mut serde_json::Value)>;

fn edit(f: impl Fn(&mut serde_json::Value)) -> Result<(), String> {
    let mut v: serde_json::Value = serde_json::from_str(&file_json()).unwrap();
    f(&mut v);
    v2::load_json(&v.to_string())
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn cons_of(v: &mut serde_json::Value, ty: &str) -> serde_json::Value {
    v["rig"]["constraints"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["type"] == ty)
        .unwrap()
        .clone()
}

fn set_cons(v: &mut serde_json::Value, ty: &str, new: serde_json::Value) {
    for c in v["rig"]["constraints"].as_array_mut().unwrap() {
        if c["type"] == ty {
            *c = new.clone();
        }
    }
}

#[test]
fn corrupt_constraints_masks_and_tracks_are_rejected_without_panics() {
    assert!(edit(|_| {}).is_ok());
    use serde_json::json;
    let fab = |k: &'static str, val: serde_json::Value| {
        move |v: &mut serde_json::Value| {
            let mut c = cons_of(v, "fabrik");
            c[k] = val.clone();
            set_cons(v, "fabrik", c);
        }
    };
    let tr = |k: &'static str, val: serde_json::Value| {
        move |v: &mut serde_json::Value| {
            let mut c = cons_of(v, "transform");
            c[k] = val.clone();
            set_cons(v, "transform", c);
        }
    };
    let n_bones = 9;
    // Find the chain once to build breaking edits.
    let chain: Vec<u64> = {
        let mut v: serde_json::Value = serde_json::from_str(&file_json()).unwrap();
        cons_of(&mut v, "fabrik")["chain"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_u64().unwrap())
            .collect()
    };
    assert_eq!(chain.len(), 3);
    let cases: Vec<(&str, Edit)> = vec![
        ("empty chain", Box::new(fab("chain", json!([])))),
        (
            "reversed chain",
            Box::new(fab("chain", json!([chain[2], chain[1], chain[0]]))),
        ),
        (
            "gap in chain",
            Box::new(fab("chain", json!([chain[0], chain[2]]))),
        ),
        (
            "chain index out of range",
            Box::new(fab("chain", json!([chain[0], 4000]))),
        ),
        (
            "target out of range",
            Box::new(fab("target", json!(n_bones + 50))),
        ),
        (
            "target inside chain",
            Box::new(fab("target", json!(chain[1]))),
        ),
        ("zero iterations", Box::new(fab("iterations", json!(0)))),
        (
            "too many iterations",
            Box::new(fab("iterations", json!(100000))),
        ),
        (
            "negative tolerance",
            Box::new(fab("tolerance", json!(-1.0))),
        ),
        ("bad mix type", Box::new(fab("mix", json!("lots")))),
        ("transform: no bones", Box::new(tr("bones", json!([])))),
        (
            "transform: bone twice",
            Box::new(tr("bones", json!([1, 1]))),
        ),
        (
            "transform: bone out of range",
            Box::new(tr("bones", json!([9999]))),
        ),
        (
            "transform: target out of range",
            Box::new(tr("target", json!(9999))),
        ),
        (
            "transform: target is the bone",
            Box::new(|v| {
                let mut c = cons_of(v, "transform");
                c["target"] = c["bones"][0].clone();
                set_cons(v, "transform", c);
            }),
        ),
        (
            "transform: short mix array",
            Box::new(tr("mix", json!([1.0, 1.0]))),
        ),
        (
            "mask: bone out of range",
            Box::new(|v| v["rig"]["masks"][0]["bones"] = json!([5000])),
        ),
        (
            "mask: duplicate bone",
            Box::new(|v| v["rig"]["masks"][0]["bones"] = json!([1, 1])),
        ),
        (
            "channel track: constraint out of range",
            Box::new(|v| v["clips"][0]["constraint_channel_tracks"][0]["constraint"] = json!(99)),
        ),
        (
            "channel track: wrong kind of channel",
            Box::new(|v| v["clips"][0]["constraint_channel_tracks"][0]["channel"] = json!("mix")),
        ),
        (
            "channel track: unknown channel",
            Box::new(|v| v["clips"][0]["constraint_channel_tracks"][0]["channel"] = json!("zoom")),
        ),
        (
            "channel track: unsorted keys",
            Box::new(|v| {
                let keys = v["clips"][0]["constraint_channel_tracks"][0]["keys"]
                    .as_array_mut()
                    .unwrap();
                keys.reverse();
            }),
        ),
        (
            "unknown constraint type",
            Box::new(|v| v["rig"]["constraints"][0]["type"] = json!("spring")),
        ),
    ];
    for (name, f) in &cases {
        let r = edit(f);
        assert!(r.is_err(), "{name} was accepted");
    }
}

#[test]
fn truncated_and_mutated_text_never_panics() {
    let text = file_json();
    for cut in (0..text.len()).step_by(37) {
        if text.is_char_boundary(cut) {
            let _ = v2::load_json(&text[..cut]);
        }
    }
    // Flip single bytes to digits and braces.
    let bytes = text.as_bytes();
    let mut rng = Rng(0x9e3779b97f4a7c15);
    for _ in 0..400 {
        let mut m = bytes.to_vec();
        let at = (rng.next_u64() as usize) % m.len();
        m[at] = b"0123456789-[]{},\"nul "[(rng.next_u64() as usize) % 20];
        if let Ok(s) = String::from_utf8(m) {
            let _ = runtime_format::load_json(&s);
        }
    }
}

#[test]
fn constraint_state_is_carried_by_the_pose_buffer() {
    let (rig, clips, _) = sample();
    let mut pose = PoseBuffer::new(&rig);
    assert_eq!(pose.channel_mix.len(), rig.constraints.len());
    assert_eq!(pose.ik.len(), rig.constraints.len());
    let mut state = InstanceState::new(1);
    evaluate(
        &rig,
        &[ClipSample::new(&clips[0], 0.0)],
        &mut pose,
        &mut state,
        0.0,
    );
    // The keyed FABRIK mix starts at 0.25; the transform channels at (1, 0, ..).
    for (i, c) in rig.constraints.iter().enumerate() {
        match c {
            CompiledConstraint::Fabrik { .. } => assert_close(pose.ik[i].mix, 0.25, 1e-6, "fabrik"),
            CompiledConstraint::Transform { .. } => {
                assert_close(pose.channel_mix[i][0], 1.0, 1e-6, "rotate");
                assert_close(pose.channel_mix[i][1], 0.0, 1e-6, "x");
                assert_close(
                    pose.channel_mix[i][5],
                    1.0,
                    1e-6,
                    "unkeyed shear keeps its default",
                );
            }
            _ => {}
        }
    }
    let _ = Vec2::ZERO;
}
