//! Conformance entry point: rig JSON + golden JSON, compared on Bevy adapter output.
//!
//! Local case: the test rig, goldens generated from core's `seek`/`evaluate` directly. Shared
//! fixtures (written by the other runtimes' work, expected under
//! `crates/petunia_core/tests/conformance/`) are picked up from there or from the directory in
//! `PETUNIA_CONFORMANCE_DIR`, as `<name>.golden.json` next to `<name>.json`, `<name>.rig.json` or
//! `<name>.petunia.json`.

mod common;

use std::path::{Path, PathBuf};

use petunia_bevy::PetuniaRig;
use petunia_bevy::conformance::{
    GoldenCase, check_conformance, check_conformance_files, compare_snapshots, parse_golden,
    snapshot_at,
};
use petunia_core::eval::{ClipSample, InstanceState, PoseBuffer, evaluate, reset, seek};
use petunia_core::runtime::PoseSnapshot;

fn core_snapshot(t: &common::TestRig, clip: Option<usize>, time: f64) -> PoseSnapshot {
    let mut pose = PoseBuffer::new(&t.rig);
    let mut st = InstanceState::new(1);
    match clip {
        Some(c) => seek(
            &t.rig,
            &[ClipSample::new(&t.clips[c], time)],
            &mut pose,
            &mut st,
            time,
        ),
        None => reset(&mut st, &mut pose, &t.rig),
    }
    PoseSnapshot::from_pose_skinned(&t.rig, &pose)
}

fn local_goldens(t: &common::TestRig) -> String {
    let cases = vec![
        GoldenCase {
            clip: None,
            time: 0.0,
            looping: None,
            snapshot: core_snapshot(t, None, 0.0),
        },
        GoldenCase {
            clip: Some("walk".into()),
            time: 0.0,
            looping: None,
            snapshot: core_snapshot(t, Some(0), 0.0),
        },
        GoldenCase {
            clip: Some("walk".into()),
            time: 0.37,
            looping: None,
            snapshot: core_snapshot(t, Some(0), 0.37),
        },
        // Draw order flips at 0.5 s in this clip.
        GoldenCase {
            clip: Some("walk".into()),
            time: 0.75,
            looping: None,
            snapshot: core_snapshot(t, Some(0), 0.75),
        },
        GoldenCase {
            clip: Some("wave".into()),
            time: 0.25,
            looping: None,
            snapshot: core_snapshot(t, Some(1), 0.25),
        },
    ];
    serde_json::to_string_pretty(&cases).unwrap()
}

#[test]
fn local_rig_matches_core_goldens() {
    let t = common::build();
    let goldens = local_goldens(&t);
    assert_eq!(check_conformance(&t.json, &goldens).unwrap(), 5);
    // The pose at 0.75 s really has a different draw order than the setup pose (the golden is
    // not trivially the same everywhere).
    let a = core_snapshot(&t, None, 0.0);
    let b = core_snapshot(&t, Some(0), 0.75);
    assert_ne!(a.draw_order, b.draw_order);
    assert_ne!(a.world, b.world);
}

#[test]
fn a_wrong_golden_is_reported() {
    let t = common::build();
    let mut cases: Vec<GoldenCase> = parse_golden(&local_goldens(&t)).unwrap();
    cases[2].snapshot.world[2].translation.x += 0.01;
    let err = check_conformance(&t.json, &serde_json::to_string(&cases).unwrap()).unwrap_err();
    assert!(err.contains("case 2") && err.contains("bone 2"), "{err}");
    // Single object and bare snapshot shapes parse too.
    let one = serde_json::to_string(&cases[0]).unwrap();
    assert_eq!(parse_golden(&one).unwrap().len(), 1);
    let bare = serde_json::to_string(&cases[0].snapshot).unwrap();
    assert_eq!(parse_golden(&bare).unwrap()[0].clip, None);
    assert!(parse_golden("{}").is_err());
}

#[test]
fn bevy_path_equals_continuous_playback() {
    // Posing by `seek` (what goldens use) equals stepping there frame by frame.
    let t = common::build();
    let rig = PetuniaRig::from_json(&t.json).unwrap();
    let want = snapshot_at(&rig, Some("walk"), 0.4, None).unwrap();
    let mut pose = PoseBuffer::new(&t.rig);
    let mut st = InstanceState::new(1);
    let mut time = 0.0;
    for _ in 0..10 {
        evaluate(
            &t.rig,
            &[ClipSample::new(&t.clips[0], time)],
            &mut pose,
            &mut st,
            0.04,
        );
        time += 0.04;
    }
    evaluate(
        &t.rig,
        &[ClipSample::new(&t.clips[0], 0.4)],
        &mut pose,
        &mut st,
        0.0,
    );
    let got = PoseSnapshot::from_pose_skinned(&t.rig, &pose);
    compare_snapshots(&got, &want).unwrap();
}

fn fixture_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(d) = std::env::var("PETUNIA_CONFORMANCE_DIR") {
        dirs.push(PathBuf::from(d));
    }
    dirs.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../petunia_core/tests/conformance"));
    dirs
}

/// Runs every `<name>.golden.json` found in the shared fixture directory (a no-op until the
/// fixtures exist).
#[test]
fn shared_fixtures() {
    let mut checked = 0;
    for dir in fixture_dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut goldens: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(".golden.json"))
            })
            .collect();
        goldens.sort();
        for golden in goldens {
            let stem = golden
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .trim_end_matches(".golden.json")
                .to_string();
            let rig = ["json", "rig.json", "petunia.json"]
                .iter()
                .map(|ext| dir.join(format!("{stem}.{ext}")))
                .find(|p| p.exists());
            let Some(rig) = rig else {
                panic!("no rig file for golden {golden:?}");
            };
            let n = check_conformance_files(&rig, &golden).unwrap_or_else(|e| panic!("{e}"));
            eprintln!("conformance: {stem}: {n} cases ok");
            checked += 1;
        }
    }
    eprintln!("conformance: {checked} shared fixture(s) checked");
}

#[test]
fn golden_files_on_disk() {
    let t = common::build();
    let dir = std::env::temp_dir().join(format!("petunia_bevy_conf_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (rig, golden) = (dir.join("local.json"), dir.join("local.golden.json"));
    std::fs::write(&rig, &t.json).unwrap();
    std::fs::write(&golden, local_goldens(&t)).unwrap();
    assert_eq!(check_conformance_files(&rig, &golden).unwrap(), 5);
    std::fs::remove_dir_all(&dir).ok();
}
