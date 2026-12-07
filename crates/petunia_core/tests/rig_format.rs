//! Runtime format v1: pinned JSON schema snapshot, round trips, version gate.
#![cfg(all(feature = "authoring", feature = "runtime-json"))]

use petunia_core::clip::*;
use petunia_core::eval::PoseBuffer;
use petunia_core::id::*;
use petunia_core::runtime::*;
use petunia_core::runtime_format::v1::{self, *};
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;

mod common;
use common::*;

const FIXTURE: &str = "tests/fixtures/rig_v1_snapshot.json";

fn sample() -> (CompiledRig, Vec<CompiledClip>, Atlas) {
    let mut b = Builder::new();
    let arm = b.bone(
        "arm",
        b.root,
        Transform2D {
            rotation: 0.25,
            ..t(4.0, 2.0)
        },
        6.0,
    );
    let hand = b.bone_mode("hand", arm, t(6.0, 0.0), 2.0, InheritMode::NoScale);
    let tgt = b.bone("target", b.root, t(5.0, 5.0), 1.0);
    let (s_arm, a_arm) = b.sprite_slot("arm", arm);
    let (s_hand, _) = b.sprite_slot("hand", hand);
    let g: LayerGroupId = b.ids.mint();
    b.sk.layers = vec![LayerNode::Layer(s_arm), LayerNode::Group(g)];
    b.sk.layer_groups.insert(
        g,
        LayerGroup {
            name: "g".into(),
            opacity: 0.5,
            children: vec![LayerNode::Layer(s_hand)],
        },
    );
    let ik = b.two_bone_ik(arm, hand, tgt, true);
    let rig = compile_rig(&b.sk).unwrap();
    let mut clip = AnimationClip::new("wave", b.ids.mint::<SkeletonId>(), Ticks(600), 60.0);
    clip.tracks.insert(
        TrackTarget::BoneRotation(arm),
        Track::Scalar(vec![
            Keyframe::linear(Ticks(0), 0.0),
            Keyframe {
                time: Ticks(300),
                value: 1.0,
                interp: Interp::Bezier,
                in_handle: Handle {
                    dt: -50.0,
                    dv: 0.0,
                    kind: HandleKind::Free,
                },
                out_handle: Handle {
                    dt: 50.0,
                    dv: 0.25,
                    kind: HandleKind::Free,
                },
            },
            Keyframe::stepped(Ticks(600), 0.0),
        ]),
    );
    clip.tracks.insert(
        TrackTarget::SlotAttachment(s_arm),
        Track::Attachment(vec![
            Keyframe::stepped(Ticks(0), Some(a_arm)),
            Keyframe::stepped(Ticks(100), None),
        ]),
    );
    clip.tracks.insert(
        TrackTarget::SlotColor(s_hand),
        Track::Color(vec![Keyframe::linear(Ticks(0), [1.0, 1.0, 1.0, 1.0])]),
    );
    clip.tracks.insert(
        TrackTarget::IkMix(ik),
        Track::Scalar(vec![Keyframe::linear(Ticks(0), 0.5)]),
    );
    clip.tracks.insert(
        TrackTarget::IkFlags(ik),
        Track::Flags(vec![Keyframe::stepped(
            Ticks(0),
            IkFlags {
                bend_positive: false,
                compress: true,
                stretch: false,
            },
        )]),
    );
    clip.tracks.insert(
        TrackTarget::DrawOrder,
        Track::DrawOrder(vec![Keyframe::stepped(Ticks(60), vec![(s_hand, -1)])]),
    );
    clip.tracks.insert(
        TrackTarget::Events,
        Track::Events(vec![Keyframe::stepped(
            Ticks(0),
            EventKey {
                name: "step".into(),
                int: 3,
                float_bits: 1.5f32.to_bits(),
                string: "s".into(),
            },
        )]),
    );
    let c = compile_clip(&rig, &clip).unwrap();
    let atlas = Atlas {
        pages: vec![AtlasPage {
            image_path: "atlas0.png".into(),
        }],
        regions: vec![
            AtlasRegion {
                page: 0,
                rect: [0, 0, 8, 8],
                rotated: false,
                trim_offset: [1, 2],
                original_size: [10, 12],
            },
            AtlasRegion {
                page: 0,
                rect: [8, 0, 8, 8],
                rotated: true,
                trim_offset: [0, 0],
                original_size: [8, 8],
            },
        ],
    };
    (rig, vec![c], atlas)
}

#[test]
fn json_schema_is_pinned() {
    let (rig, clips, atlas) = sample();
    let file = to_runtime_file(&rig, &clips, atlas, false);
    let json = v1::to_json(&file);
    if std::env::var("UPDATE_SNAPSHOT").is_ok() {
        std::fs::write(FIXTURE, &json).unwrap();
    }
    let pinned = std::fs::read_to_string(FIXTURE).expect("fixture present");
    assert_eq!(
        json.trim_end(),
        pinned.trim_end(),
        "runtime format v1 changed: bump the version or update the snapshot deliberately"
    );
}

#[test]
fn round_trip_through_json() {
    let (rig, clips, atlas) = sample();
    let file = to_runtime_file(&rig, &clips, atlas, true);
    assert_eq!(file.bone_ids.as_ref().unwrap().len(), rig.bones.len());
    assert!(
        file.bone_ids
            .as_ref()
            .unwrap()
            .iter()
            .all(|s| s.len() == 16)
    );
    let text = v1::to_json(&file);
    let (rig2, clips2) = v1::load_json(&text).unwrap();
    // IDs are not part of the runtime format.
    assert!(rig2.ids.is_none());
    let mut want = rig.clone();
    want.ids = None;
    assert_eq!(rig2, want);
    assert_eq!(clips2, clips);
    assert_eq!(rig2.bone_index("hand"), Some(2));
    // Evaluating the loaded data gives the same pose.
    use petunia_core::eval::*;
    let (mut p1, mut p2) = (PoseBuffer::new(&rig), PoseBuffer::new(&rig2));
    let (mut s1, mut s2) = (InstanceState::new(1), InstanceState::new(1));
    evaluate(
        &rig,
        &[ClipSample::new(&clips[0], 0.03)],
        &mut p1,
        &mut s1,
        0.0,
    );
    evaluate(
        &rig2,
        &[ClipSample::new(&clips2[0], 0.03)],
        &mut p2,
        &mut s2,
        0.0,
    );
    assert_eq!(PoseSnapshot::from_pose(&p1), PoseSnapshot::from_pose(&p2));
}

#[test]
fn pose_snapshot_serializes() {
    let (rig, clips, _) = sample();
    let mut pose = PoseBuffer::new(&rig);
    let mut state = petunia_core::eval::InstanceState::new(1);
    petunia_core::eval::evaluate(
        &rig,
        &[petunia_core::eval::ClipSample::new(&clips[0], 0.01)],
        &mut pose,
        &mut state,
        0.0,
    );
    let snap = PoseSnapshot::from_pose(&pose);
    let text = serde_json::to_string(&snap).unwrap();
    let back: PoseSnapshot = serde_json::from_str(&text).unwrap();
    assert_eq!(back, snap);
    assert_eq!(snap.world.len(), rig.bones.len());
    assert_eq!(snap.flipped.len(), rig.bones.len());
}

#[test]
fn unknown_major_version_is_rejected() {
    let (rig, clips, atlas) = sample();
    let mut file = to_runtime_file(&rig, &clips, atlas, false);
    assert_eq!(file.format_version, (1, 0));
    for major in [0u16, 2, 99] {
        file.format_version = (major, 0);
        let text = v1::to_json(&file);
        assert!(
            matches!(v1::parse_json(&text), Err(FormatError::UnsupportedMajor { found, .. }) if found == major)
        );
        assert!(matches!(
            v1::from_runtime_file(&file),
            Err(FormatError::UnsupportedMajor { .. })
        ));
    }
    // A future major with an entirely different body still reports the version.
    assert!(matches!(
        v1::parse_json(r#"{"format_version":[2,0],"something":"new"}"#),
        Err(FormatError::UnsupportedMajor {
            found: 2,
            supported: 1
        })
    ));
    // A newer minor is accepted.
    file.format_version = (1, 7);
    assert!(v1::from_runtime_file(&file).is_ok());
}

#[test]
fn structural_garbage_is_rejected_not_trusted() {
    let (rig, clips, atlas) = sample();
    let good = to_runtime_file(&rig, &clips, atlas, false);
    let mutate = |f: &dyn Fn(&mut RuntimeFile)| {
        let mut g = good.clone();
        f(&mut g);
        v1::from_runtime_file(&g)
    };
    assert!(mutate(&|_| {}).is_ok());
    assert!(
        mutate(&|f| f.rig.bones[2].parent = Some(2)).is_err(),
        "parent must precede child"
    );
    assert!(
        mutate(&|f| f.rig.bones[1].parent = None).is_err(),
        "single root"
    );
    assert!(mutate(&|f| f.rig.bones.swap(2, 3)).is_err());
    assert!(mutate(&|f| f.rig.slots[0].bone = 999).is_err());
    assert!(mutate(&|f| f.rig.draw_order = vec![0, 0]).is_err());
    assert!(mutate(&|f| f.rig.slots[0].default_attachment = Some(77)).is_err());
    assert!(mutate(&|f| f.clips[0].bone_tracks[0].bone = 500).is_err());
    assert!(
        mutate(&|f| f.clips[0].bone_tracks[0].keys[1].time = 0).is_err(),
        "keys sorted"
    );
    assert!(
        mutate(&|f| f.atlas.regions.clear()).is_err(),
        "attachments need regions"
    );
    assert!(mutate(&|f| f.rig.bones[0].rest.x = f32::NAN).is_err());
    assert!(mutate(&|f| f.bone_ids = Some(vec!["0000000000000001".into()])).is_err());
}
