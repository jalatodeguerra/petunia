//! Runtime format v2: pinned JSON snapshot, round trips, v1 compatibility, corrupt-file rejection.
#![cfg(all(feature = "authoring", feature = "runtime-json"))]

use glam::Vec2;
use petunia_core::clip::*;
use petunia_core::eval::*;
use petunia_core::id::*;
use petunia_core::runtime::*;
use petunia_core::runtime_format::{self, v1, v2};
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;

mod common;
use common::*;

const FIXTURE: &str = "tests/fixtures/rig_v2_snapshot.json";
const V1_FIXTURE: &str = "tests/fixtures/rig_v1_snapshot.json";

fn sample() -> (CompiledRig, Vec<CompiledClip>, v1::Atlas) {
    let mut b = Builder::new();
    let arm = b.bone("arm", b.root, t(4.0, 2.0), 6.0);
    let verts = vec![
        Vec2::new(0.0, 0.0),
        Vec2::new(8.0, 0.0),
        Vec2::new(8.0, 8.0),
        Vec2::new(0.0, 8.0),
    ];
    let weights = vec![
        VertexWeights(vec![(b.root, 1.0)]),
        VertexWeights(vec![(arm, 1.0)]),
        VertexWeights(vec![(b.root, 0.25), (arm, 0.75)].into_iter().collect()).normalized(),
        VertexWeights::default(),
    ];
    let bind = b.sk.bind_at_rest(b.root, [b.root, arm]);
    let (ms, ma) = b.mesh_slot("m", b.root, verts, weights, Some(bind));
    let (cs, _) = b.sprite_slot("clipper", arm);
    b.sk.slots.get_mut(&cs).unwrap().clip_to_below = true;
    // A hitbox in the default skin.
    let hb: AttachmentId = b.ids.mint();
    let skin = b.sk.default_skin;
    b.sk.skins.get_mut(&skin).unwrap().attachments.insert(
        (ms, hb),
        Attachment::Hitbox {
            name: "body".into(),
            points: vec![
                Vec2::new(0.0, 0.0),
                Vec2::new(4.0, 0.0),
                Vec2::new(2.0, 3.0),
            ],
            import: None,
        },
    );
    let ev: EventId = b.ids.mint();
    b.sk.events.insert(
        ev,
        EventDef {
            name: "step".into(),
            int: 2,
            float: 0.5,
            string: "s".into(),
        },
    );
    let rig = compile_rig(&b.sk).unwrap();
    let mut clip = AnimationClip::new("wave", b.ids.mint::<SkeletonId>(), Ticks(600), 60.0);
    clip.tracks.insert(
        TrackTarget::BoneRotation(arm),
        Track::Scalar(vec![
            Keyframe::linear(Ticks(0), 0.0),
            Keyframe::linear(Ticks(600), 1.0),
        ]),
    );
    let off = |x: f32| vec![Vec2::new(x, 0.0); 4];
    clip.tracks.insert(
        TrackTarget::Deform(ms, ma),
        Track::Deform(vec![
            Keyframe::linear(Ticks(0), off(0.0)),
            Keyframe::linear(Ticks(300), off(2.0)),
        ]),
    );
    let c = compile_clip(&rig, &clip).unwrap();
    let region = |x| v1::AtlasRegion {
        page: 0,
        rect: [x, 0, 8, 8],
        rotated: false,
        trim_offset: [0, 0],
        original_size: [8, 8],
    };
    let atlas = v1::Atlas {
        pages: vec![v1::AtlasPage {
            image_path: "atlas0.png".into(),
        }],
        regions: vec![region(0), region(8), region(16)],
    };
    (rig, vec![c], atlas)
}

fn file_json() -> String {
    let (rig, clips, atlas) = sample();
    v2::to_json(&v2::to_runtime_file(&rig, &clips, atlas, false))
}

fn snapshot(rig: &CompiledRig, clips: &[CompiledClip], t: f64) -> PoseSnapshot {
    let mut pose = PoseBuffer::new(rig);
    let mut state = InstanceState::new(1);
    evaluate(
        rig,
        &[ClipSample::new(&clips[0], t)],
        &mut pose,
        &mut state,
        0.0,
    );
    PoseSnapshot::from_pose_skinned(rig, &pose)
}

#[test]
fn json_schema_is_pinned() {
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
}

#[test]
fn round_trip_is_exact_and_stable() {
    let (rig, clips, atlas) = sample();
    let file = v2::to_runtime_file(&rig, &clips, atlas, true);
    let text = v2::to_json(&file);
    let (rig2, clips2) = v2::load_json(&text).unwrap();
    let mut want = rig.clone();
    want.ids = None;
    assert!(rig2 == want, "rig differs after round trip");
    assert!(clips2 == clips, "clips differ after round trip");
    // Re-serializing the loaded data gives the same text (bone ids aside).
    let again = v2::to_json(&v2::to_runtime_file(
        &rig2,
        &clips2,
        file.atlas.clone(),
        false,
    ));
    let first = v2::to_json(&v2::to_runtime_file(
        &rig,
        &clips,
        file.atlas.clone(),
        false,
    ));
    assert_eq!(again, first);
    // The dispatching loader reads it too.
    let loaded = runtime_format::load_file_json(&text).unwrap();
    assert_eq!(loaded.major, 2);
    assert!(loaded.rig == want);
}

#[test]
fn skinning_is_identical_after_load() {
    let (rig, clips, _) = sample();
    let (rig2, clips2) = v2::load_json(&file_json()).unwrap();
    for t in [0.0, 0.02, 0.05, 0.1] {
        assert_eq!(
            snapshot(&rig, &clips, t),
            snapshot(&rig2, &clips2, t),
            "t={t}"
        );
    }
    // Skinned vertices actually moved with the deform at t=0.05 (the snapshot has mesh data).
    let si = rig2.slot_index("m").unwrap();
    let mut pose = PoseBuffer::new(&rig2);
    let mut st = InstanceState::new(1);
    evaluate(
        &rig2,
        &[ClipSample::new(&clips2[0], 0.05)],
        &mut pose,
        &mut st,
        0.0,
    );
    let mut out = vec![];
    assert!(skin_slot_mesh(&rig2, &pose, si, &mut out).is_some());
    assert_eq!(out.len(), 4);
}

#[test]
fn mesh_hitbox_events_clip_survive() {
    let (rig2, clips2) = v2::load_json(&file_json()).unwrap();
    assert_eq!(rig2.events.len(), 1);
    assert_eq!(rig2.events[0].name, "step");
    assert!(rig2.slots.iter().any(|s| s.clip_to_below));
    assert!(
        rig2.attachments
            .iter()
            .any(|a| matches!(a.kind, CompiledAttachmentKind::Hitbox { .. }))
    );
    assert_eq!(clips2[0].deform_tracks.len(), 1);
}

#[test]
fn v1_files_still_load() {
    let text = std::fs::read_to_string(V1_FIXTURE).unwrap();
    let (rig, clips) = runtime_format::load_json(&text).unwrap();
    assert!(!rig.bones.is_empty());
    assert_eq!(clips.len(), 1);
    assert!(rig.events.is_empty());
    assert!(clips[0].deform_tracks.is_empty());
    let loaded = runtime_format::load_file_json(&text).unwrap();
    assert_eq!(loaded.major, 1);
    // The v1 loader itself still works directly.
    v1::load_json(&text).unwrap();
}

#[test]
fn v1_writer_drops_meshes_to_empty_sequences() {
    let (rig, clips, atlas) = sample();
    let file = v1::to_runtime_file(&rig, &clips, atlas, false);
    let text = v1::to_json(&file);
    let (rig1, clips1) = v1::load_json(&text).unwrap();
    assert_eq!(rig1.attachments.len(), rig.attachments.len());
    for (a, b) in rig.attachments.iter().zip(&rig1.attachments) {
        if matches!(
            a.kind,
            CompiledAttachmentKind::Mesh(_) | CompiledAttachmentKind::Hitbox { .. }
        ) {
            assert!(
                matches!(&b.kind, CompiledAttachmentKind::Sequence { cels } if cels.is_empty()),
                "{:?}",
                b.kind
            );
        }
    }
    assert!(clips1[0].deform_tracks.is_empty());
}

#[test]
fn unknown_major_is_rejected() {
    let text = file_json().replacen(
        "\"format_version\": [\n    2,",
        "\"format_version\": [\n    9,",
        1,
    );
    assert!(text.contains("9,"));
    assert!(matches!(
        runtime_format::load_json(&text),
        Err(v1::FormatError::UnsupportedMajor { found: 9, .. })
    ));
    assert!(matches!(
        v2::load_json(&text),
        Err(v1::FormatError::UnsupportedMajor { found: 9, .. })
    ));
}

fn corrupt(f: impl FnOnce(&mut serde_json::Value)) -> Result<(), v1::FormatError> {
    let mut val: serde_json::Value = serde_json::from_str(&file_json()).unwrap();
    f(&mut val);
    v2::load_json(&serde_json::to_string(&val).unwrap()).map(|_| ())
}

fn mesh_of(val: &mut serde_json::Value) -> &mut serde_json::Value {
    val["rig"]["attachments"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|a| a["kind"]["type"] == "mesh")
        .map(|a| &mut a["kind"])
        .unwrap()
}

#[test]
fn good_file_passes_the_corruption_harness() {
    corrupt(|_| {}).unwrap();
}

#[test]
fn rejects_out_of_range_indices() {
    assert!(corrupt(|v| mesh_of(v)["indices"][0] = 99.into()).is_err());
    assert!(corrupt(|v| mesh_of(v)["region"] = 99.into()).is_err());
    assert!(corrupt(|v| mesh_of(v)["weights"][0][0][0] = 99.into()).is_err());
}

#[test]
fn rejects_bad_weights() {
    assert!(corrupt(|v| mesh_of(v)["weights"][1][0][1] = 0.5.into()).is_err());
    assert!(corrupt(|v| mesh_of(v)["weights"] = serde_json::json!([[]])).is_err());
    assert!(corrupt(|v| mesh_of(v)["weights"][0][0][1] = (-1.0).into()).is_err());
}

#[test]
fn rejects_bad_bind() {
    assert!(corrupt(|v| mesh_of(v)["bind_bones"][0] = 99.into()).is_err());
    assert!(corrupt(|v| mesh_of(v)["bind_mats"] = serde_json::json!([])).is_err());
}

#[test]
fn rejects_bad_clip_base() {
    // clip set without a base
    assert!(
        corrupt(|v| {
            for s in v["rig"]["slots"].as_array_mut().unwrap() {
                if s["clip"] == true {
                    s["clip_base"] = serde_json::Value::Null;
                }
            }
        })
        .is_err()
    );
    // base set without clip
    assert!(corrupt(|v| v["rig"]["slots"][0]["clip_base"] = 1.into()).is_err());
    // base out of range
    assert!(
        corrupt(|v| {
            for s in v["rig"]["slots"].as_array_mut().unwrap() {
                if s["clip"] == true {
                    s["clip_base"] = 99.into();
                }
            }
        })
        .is_err()
    );
}

#[test]
fn rejects_clip_groups_that_are_not_contiguous() {
    // sample slots: 0 = mesh base, 1 = clipping slot with base 0
    let clip_idx = |v: &serde_json::Value| {
        v["rig"]["slots"]
            .as_array()
            .unwrap()
            .iter()
            .position(|s| s["clip"] == true)
            .unwrap()
    };
    assert_eq!(corrupt(|_| {}), Ok(()));
    // base drawn after the clipping slot
    assert!(
        corrupt(|v| {
            let n = v["rig"]["slots"].as_array().unwrap().len();
            v["rig"]["draw_order"] = (0..n).rev().collect::<Vec<_>>().into();
        })
        .is_err()
    );
    // a non-clipping slot drawn between base and clipping slot
    assert!(
        corrupt(|v| {
            let mut extra = v["rig"]["slots"][0].clone();
            extra["name"] = "extra".into();
            v["rig"]["slots"].as_array_mut().unwrap().push(extra);
            let ci = clip_idx(v);
            let n = v["rig"]["slots"].as_array().unwrap().len();
            assert_eq!(ci, 1);
            let mut order: Vec<usize> = (0..n - 1).collect();
            order.insert(1, n - 1);
            v["rig"]["draw_order"] = order.into();
        })
        .is_err()
    );
    // the base itself clips
    assert!(
        corrupt(|v| {
            let mut extra = v["rig"]["slots"][1].clone();
            extra["name"] = "extra".into();
            extra["clip_base"] = 1.into();
            v["rig"]["slots"].as_array_mut().unwrap().push(extra);
            let n = v["rig"]["slots"].as_array().unwrap().len();
            v["rig"]["draw_order"] = (0..n).collect::<Vec<_>>().into();
        })
        .is_err()
    );
    // a clipping slot between, with the same base, is fine
    corrupt(|v| {
        let mut extra = v["rig"]["slots"][1].clone();
        extra["name"] = "extra".into();
        v["rig"]["slots"].as_array_mut().unwrap().push(extra);
        let n = v["rig"]["slots"].as_array().unwrap().len();
        v["rig"]["draw_order"] = (0..n).collect::<Vec<_>>().into();
    })
    .unwrap();
}

#[test]
fn rejects_non_finite_pivot_and_cel_offset() {
    // JSON cannot carry NaN, but an out-of-range number parses to infinity in f32.
    assert!(
        corrupt(|v| {
            for a in v["rig"]["attachments"].as_array_mut().unwrap() {
                if a["kind"]["type"] == "sprite" {
                    a["kind"]["pivot"] = serde_json::json!([1e60, 0.0]);
                }
            }
        })
        .is_err()
    );
}

#[test]
fn rejects_bad_deform_tracks() {
    // key with the wrong vertex count
    assert!(
        corrupt(|v| {
            v["clips"][0]["deform_tracks"][0]["keys"][0]["value"] = serde_json::json!([[0.0, 0.0]]);
        })
        .is_err()
    );
    // attachment that is not a mesh
    assert!(
        corrupt(|v| {
            let i = v["rig"]["attachments"]
                .as_array()
                .unwrap()
                .iter()
                .position(|a| a["kind"]["type"] != "mesh")
                .unwrap();
            v["clips"][0]["deform_tracks"][0]["attachment"] = i.into();
        })
        .is_err()
    );
    // attachment out of range
    assert!(corrupt(|v| v["clips"][0]["deform_tracks"][0]["attachment"] = 99.into()).is_err());
}
