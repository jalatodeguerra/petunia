//! Cross-runtime conformance: evaluate a rig through the Bevy playback path and compare the
//! adapter output with golden pose snapshots (design doc section 8).
//!
//! A golden file is JSON in one of these shapes:
//! - a [`GoldenCase`] object `{ "clip": "walk", "time": 0.25, "snapshot": <PoseSnapshot> }`
//! - an array of such objects
//! - a bare `PoseSnapshot` (the setup pose, no clip)
//!
//! `clip` omitted or `null` means no clip (the setup pose). `looping` defaults to the clip's own
//! flag. Comparison uses the relative tolerance `|a - b| <= 1e-5 * max(1, |a|)`.
//!
//! The snapshot is the adapter output for Bevy: world matrices conjugated by `Target::Bevy`'s axis
//! matrix (identity), so goldens generated from core directly match.

use bevy::asset::AssetId;
use petunia_core::adapter::{Target, approx_eq, conjugate_pose};
use petunia_core::eval::PoseBuffer;
use petunia_core::runtime::PoseSnapshot;
use serde::{Deserialize, Serialize};

use crate::asset::PetuniaRig;
use crate::skeleton::PetuniaSkeleton;

/// One golden pose.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct GoldenCase {
    #[serde(default)]
    pub clip: Option<String>,
    #[serde(default)]
    pub time: f64,
    #[serde(default)]
    pub looping: Option<bool>,
    pub snapshot: PoseSnapshot,
}

/// Parse golden JSON in any of the accepted shapes.
pub fn parse_golden(text: &str) -> Result<Vec<GoldenCase>, String> {
    if let Ok(cases) = serde_json::from_str::<Vec<GoldenCase>>(text) {
        return Ok(cases);
    }
    if let Ok(case) = serde_json::from_str::<GoldenCase>(text) {
        return Ok(vec![case]);
    }
    match serde_json::from_str::<PoseSnapshot>(text) {
        Ok(snapshot) => Ok(vec![GoldenCase {
            clip: None,
            time: 0.0,
            looping: None,
            snapshot,
        }]),
        Err(e) => Err(format!("not a golden file: {e}")),
    }
}

/// The Bevy adapter output of `rig` posed by `clip` at `time` seconds, through the same
/// [`PetuniaSkeleton`] code path the ECS systems run.
pub fn snapshot_at(
    rig: &PetuniaRig,
    clip: Option<&str>,
    time: f64,
    looping: Option<bool>,
) -> Result<PoseSnapshot, String> {
    let mut sk = PetuniaSkeleton::new(Default::default());
    if let Some(name) = clip {
        let idx = rig
            .clip_index(name)
            .ok_or_else(|| format!("no clip named {name:?}"))?;
        let looping = looping.unwrap_or(rig.clips[idx].looping);
        sk.play(name, 0, looping);
        sk.seek(0, time);
    }
    sk.advance(AssetId::default(), rig, 0.0);
    let pose = sk.pose().ok_or("no pose")?;
    Ok(adapter_snapshot(rig, pose))
}

/// `PoseSnapshot::from_pose_skinned` with the Bevy axis conversion applied to the matrices.
pub fn adapter_snapshot(rig: &PetuniaRig, pose: &PoseBuffer) -> PoseSnapshot {
    let f = Target::Bevy.axis_matrix();
    let mut snap = PoseSnapshot::from_pose_skinned(&rig.rig, pose);
    for (w, flipped) in snap.world.iter_mut().zip(&snap.flipped) {
        let p = petunia_core::math::WorldBonePose {
            affine: *w,
            flipped: *flipped,
        };
        *w = conjugate_pose(&p, f).affine;
    }
    // Vertices are 2D points; Bevy's axes are the identity, so they need no conversion.
    snap
}

fn close(a: f32, b: f32) -> bool {
    approx_eq(a, b) || approx_eq(b, a)
}

/// Compare two snapshots; the error names the first mismatch.
pub fn compare_snapshots(expected: &PoseSnapshot, actual: &PoseSnapshot) -> Result<(), String> {
    if expected.world.len() != actual.world.len() {
        return Err(format!(
            "bone count: expected {}, got {}",
            expected.world.len(),
            actual.world.len()
        ));
    }
    for (i, (e, a)) in expected.world.iter().zip(&actual.world).enumerate() {
        let (ec, ac) = (e.to_cols_array(), a.to_cols_array());
        for (k, (x, y)) in ec.iter().zip(&ac).enumerate() {
            if !close(*x, *y) {
                return Err(format!("bone {i} world[{k}]: expected {x}, got {y}"));
            }
        }
    }
    if expected.flipped != actual.flipped {
        return Err("flipped flags differ".into());
    }
    if expected.attachments != actual.attachments {
        return Err(format!(
            "active attachments: expected {:?}, got {:?}",
            expected.attachments, actual.attachments
        ));
    }
    if expected.draw_order != actual.draw_order {
        return Err(format!(
            "draw order: expected {:?}, got {:?}",
            expected.draw_order, actual.draw_order
        ));
    }
    if let Some(ev) = &expected.deformed_vertices {
        let av = actual
            .deformed_vertices
            .as_ref()
            .ok_or("expected deformed vertices, got none")?;
        if ev.len() != av.len() {
            return Err("deformed vertex slot count differs".into());
        }
        for (s, (e, a)) in ev.iter().zip(av).enumerate() {
            if e.len() != a.len() {
                return Err(format!("slot {s}: vertex count {} vs {}", e.len(), a.len()));
            }
            for (v, (p, q)) in e.iter().zip(a).enumerate() {
                if !close(p.x, q.x) || !close(p.y, q.y) {
                    return Err(format!("slot {s} vertex {v}: expected {p:?}, got {q:?}"));
                }
            }
        }
    }
    Ok(())
}

/// Entry point: load `rig_json` (runtime format v1 or v2), pose it as every case in
/// `golden_json` asks, and compare. Returns the number of cases checked.
pub fn check_conformance(rig_json: &str, golden_json: &str) -> Result<usize, String> {
    let rig = PetuniaRig::from_json(rig_json).map_err(|e| e.to_string())?;
    let cases = parse_golden(golden_json)?;
    for (n, case) in cases.iter().enumerate() {
        let actual = snapshot_at(&rig, case.clip.as_deref(), case.time, case.looping)?;
        compare_snapshots(&case.snapshot, &actual).map_err(|e| {
            format!(
                "case {n} (clip {:?}, t={}): {e}",
                case.clip.as_deref().unwrap_or("<setup>"),
                case.time
            )
        })?;
    }
    Ok(cases.len())
}

/// Like [`check_conformance`] for files on disk.
pub fn check_conformance_files(
    rig_path: &std::path::Path,
    golden_path: &std::path::Path,
) -> Result<usize, String> {
    let rig = std::fs::read_to_string(rig_path).map_err(|e| format!("{rig_path:?}: {e}"))?;
    let golden =
        std::fs::read_to_string(golden_path).map_err(|e| format!("{golden_path:?}: {e}"))?;
    check_conformance(&rig, &golden).map_err(|e| format!("{golden_path:?}: {e}"))
}
