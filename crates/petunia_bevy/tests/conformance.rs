//! Conformance: golden poses compared on Bevy adapter output.
//!
//! Local case: the test rig, goldens generated from core's `seek`/`evaluate` directly.
//!
//! Shared fixtures (`crates/petunia_core/tests/conformance`, see its README): every rig is
//! loaded through the asset type, played by the plugin's systems in a real `App` (skins, scale,
//! mix tracks and the per-update time step from each scenario), and a core-space `Frame` is
//! built from what the Bevy side exposes (pose through the identity adapter, the draw list's
//! quads and mesh vertices, hitbox polygons, animation events), then compared with
//! `compare_scenario`. Each rig runs from its JSON and from its binary encoding.

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use petunia_bevy::conformance::{
    GoldenCase, check_conformance, check_conformance_files, compare_snapshots, parse_golden,
    snapshot_at,
};
use petunia_bevy::draw::build_draw_list;
use petunia_bevy::{PetuniaAnimationEvent, PetuniaPlugin, PetuniaRig, PetuniaSkeleton};
use petunia_core::adapter::{Target, conjugate_pose};
use petunia_core::conformance::{
    EventOut, Frame, HitboxOut, MeshOut, Scenario, SpriteOut, clip_groups, compare_scenario, mat6,
    parse_golden as parse_conformance_golden,
};
use petunia_core::eval::{ClipSample, InstanceState, PoseBuffer, evaluate, reset, seek};
use petunia_core::runtime::CompiledAttachmentKind;
use petunia_core::runtime::PoseSnapshot;
use petunia_core::runtime_format::{bin, v2};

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

const FIXTURE_TOLERANCE_NOTE: &str = "golden.tolerance";

fn shared_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../petunia_core/tests/conformance")
}

/// Every `<rig>` that has a `<rig>.golden.json` in the shared folder, sorted.
fn shared_rigs() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(shared_dir())
        .unwrap_or_else(|e| panic!("{}: {e}", shared_dir().display()))
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_str()?.to_string();
            n.strip_suffix(".golden.json").map(str::to_string)
        })
        .collect();
    names.sort();
    names
}

fn read_shared(name: &str) -> String {
    let p = shared_dir().join(name);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn set_step(app: &mut App, dt: f64) {
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        dt.max(0.0),
    )));
}

/// Play one scenario in an `App` with `PetuniaPlugin` and build core-space frames.
fn run_in_ecs(rig: &PetuniaRig, sc: &Scenario) -> Vec<Frame> {
    assert_eq!(
        sc.times.first(),
        Some(&0.0),
        "{}: scenarios start at 0",
        sc.name
    );
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), PetuniaPlugin));
    app.world_mut()
        .resource_mut::<Time<Virtual>>()
        .set_max_delta(Duration::from_secs(3600));
    let handle = app
        .world_mut()
        .resource_mut::<Assets<PetuniaRig>>()
        .add(rig.clone());
    let mut sk = PetuniaSkeleton::new(handle.clone());
    let skins: Vec<&str> = sc.skins.iter().map(String::as_str).collect();
    sk.set_skins(&skins);
    assert!(sc.scale[0].abs() == 1.0 && sc.scale[1].abs() == 1.0);
    sk.flip_x = sc.scale[0] < 0.0;
    sk.flip_y = sc.scale[1] < 0.0;
    for (i, t) in sc.tracks.iter().enumerate() {
        // Core wraps time by the clip's own flag; the golden does too.
        let looping = rig.clips[rig.clip_index(&t.clip).expect("clip exists")].looping;
        let track = sk.play(&t.clip, i, looping);
        track.weight(t.weight);
        if t.additive {
            track.additive();
        }
        if let Some(m) = &t.mask {
            track.mask(m.clone());
        }
    }
    let e = app.world_mut().spawn(sk).id();

    let mut frames = Vec::new();
    let mut prev = 0.0;
    for &t in &sc.times {
        set_step(&mut app, t - prev);
        prev = t;
        app.update();
        let events: Vec<EventOut> = app
            .world_mut()
            .resource_mut::<Messages<PetuniaAnimationEvent>>()
            .drain()
            .map(|m| {
                assert_eq!(m.entity, e);
                EventOut {
                    name: m.event.name,
                    int: m.event.int,
                    float: m.event.float,
                    string: m.event.string,
                }
            })
            .collect();
        let sk = app.world().get::<PetuniaSkeleton>(e).unwrap();
        for i in 0..sc.tracks.len() {
            let tr = sk
                .track(i)
                .unwrap_or_else(|| panic!("{}: track {i} dropped", sc.name));
            if !tr.finished() {
                assert!(
                    (tr.time() - t).abs() < 1e-6,
                    "{}: playhead {} at sample time {t}",
                    sc.name,
                    tr.time()
                );
            }
        }
        frames.push(frame_from_bevy(rig, sk, t, events));
    }
    frames
}

/// Core-space frame of what the Bevy side exposes for `sk`.
fn frame_from_bevy(
    rig: &PetuniaRig,
    sk: &PetuniaSkeleton,
    time: f64,
    events: Vec<EventOut>,
) -> Frame {
    let eff = sk.effective_rig(rig);
    let pose = sk.pose().expect("stepped");
    let axes = Target::Bevy.axis_matrix();
    let mut f = Frame {
        time,
        slot_attachment: pose.attachments.clone(),
        slot_color: pose.colors.clone(),
        draw_order: pose.draw_order.clone(),
        clip_groups: clip_groups(eff, &pose.draw_order),
        events,
        ..Frame::default()
    };
    for w in &pose.world {
        // Bevy's adapter is the identity, so this is the exact path other targets take.
        let c = conjugate_pose(w, axes);
        f.bone_world.push(mat6(&c.affine));
        f.bone_flipped.push(c.flipped);
    }

    let mut list = Vec::new();
    build_draw_list(
        eff,
        pose,
        &rig.atlas,
        false,
        &|_| Some([1024, 1024]),
        &mut list,
    );
    for d in &list {
        let slot = d.slot as usize;
        let att = pose.attachments[slot].expect("drawn slots have an attachment");
        let (cel, region) = match &eff.attachments[att as usize].kind {
            CompiledAttachmentKind::Mesh(_) => {
                f.mesh_vertices.push(MeshOut {
                    slot: d.slot,
                    attachment: att,
                    vertices: d.positions.iter().map(|p| [p.x, p.y]).collect(),
                });
                continue;
            }
            CompiledAttachmentKind::Sprite { region, .. } => (-1, *region),
            CompiledAttachmentKind::Sequence { cels } => {
                let c = pose.cels[slot];
                (c, cels[c as usize].region)
            }
            CompiledAttachmentKind::Hitbox { .. } => unreachable!("hitboxes are not drawn"),
        };
        // The draw list quad is the stored (trimmed) rect; the golden quad is the original
        // image: extend it by the trim along the quad's own axes.
        let r = rig.atlas.region(region).expect("drawn region exists");
        let p = &d.positions;
        let u = (p[1] - p[0]) / r.rect[2] as f32;
        let v = (p[3] - p[0]) / r.rect[3] as f32;
        let c0 = p[0] - u * r.trim[0] as f32 - v * r.trim[1] as f32;
        let (du, dv) = (u * r.original[0] as f32, v * r.original[1] as f32);
        f.sprites.push(SpriteOut {
            slot: d.slot,
            attachment: att,
            cel,
            region,
            corners: [c0, c0 + du, c0 + du + dv, c0 + dv].map(|q| [q.x, q.y]),
        });
    }
    f.mesh_vertices.sort_by_key(|m| m.slot);
    f.sprites.sort_by_key(|s| s.slot);

    for (i, a) in eff.attachments.iter().enumerate() {
        if let CompiledAttachmentKind::Hitbox { name, .. } = &a.kind {
            f.hitboxes.push(HitboxOut {
                attachment: i as u16,
                name: name.clone(),
                points: sk
                    .hitbox_polygon(rig, name)
                    .unwrap()
                    .iter()
                    .map(|p| [p.x, p.y])
                    .collect(),
            });
        }
    }
    f
}

/// Run every scenario of `rig_name` on `rig`; returns the scenario names that ran.
fn check_rig(rig_name: &str, rig: &PetuniaRig, what: &str) -> Vec<String> {
    let golden =
        parse_conformance_golden(&read_shared(&format!("{rig_name}.golden.json"))).unwrap();
    assert_eq!(golden.rig_file, format!("{rig_name}.json"));
    assert!(!golden.scenarios.is_empty(), "{rig_name}: no scenarios");
    let mut ran = Vec::new();
    for sc in &golden.scenarios {
        let frames = run_in_ecs(rig, sc);
        let diffs = compare_scenario(sc, &frames, golden.tolerance);
        assert!(
            diffs.is_empty(),
            "{rig_name}/{} ({what}, {FIXTURE_TOLERANCE_NOTE}={}): {} mismatches, first: {:#?}",
            sc.name,
            golden.tolerance,
            diffs.len(),
            &diffs[..diffs.len().min(8)]
        );
        ran.push(format!(
            "{rig_name}/{} [{what}, {} frames]",
            sc.name,
            frames.len()
        ));
    }
    ran
}

#[test]
fn shared_fixtures() {
    let rigs = shared_rigs();
    assert!(
        !rigs.is_empty(),
        "no <rig>.golden.json in {}: the shared fixtures are missing",
        shared_dir().display()
    );
    let mut ran = Vec::new();
    for name in &rigs {
        let json = read_shared(&format!("{name}.json"));
        let from_json = PetuniaRig::from_bytes(json.as_bytes()).unwrap();
        ran.extend(check_rig(name, &from_json, "json"));

        // The binary encoding of the same file, through the loader's magic detection.
        let file = v2::parse_json(&json).unwrap();
        let bytes = bin::encode_file(&file);
        assert!(bin::is_binary(&bytes));
        let from_bin = PetuniaRig::from_bytes(&bytes).unwrap();
        ran.extend(check_rig(name, &from_bin, "bin"));
    }
    for r in &ran {
        eprintln!("conformance ok: {r}");
    }
    assert!(ran.len() >= rigs.len() * 2);
}

#[test]
fn the_shared_goldens_exercise_sprites_skins_events_and_clip_groups() {
    let (mut sprites, mut cels, mut meshes, mut groups, mut events, mut skinned, mut hitboxes) =
        (0, 0, 0, 0, 0, 0, 0);
    for name in shared_rigs() {
        let g = parse_conformance_golden(&read_shared(&format!("{name}.golden.json"))).unwrap();
        for sc in &g.scenarios {
            skinned += usize::from(!sc.skins.is_empty());
            for f in &sc.frames {
                sprites += f.sprites.iter().filter(|s| s.cel < 0).count();
                cels += f.sprites.iter().filter(|s| s.cel >= 0).count();
                meshes += f.mesh_vertices.len();
                groups += f.clip_groups.len();
                events += f.events.len();
                hitboxes += f.hitboxes.len();
            }
        }
    }
    assert!(
        sprites > 0 && meshes > 0 && groups > 0 && events > 0 && skinned > 0 && hitboxes > 0,
        "{sprites} {cels} {meshes} {groups} {events} {skinned} {hitboxes}"
    );
}

#[test]
fn a_wrong_adapter_is_caught_by_the_shared_comparison() {
    let json = read_shared("mesh_skins.json");
    let rig = PetuniaRig::from_json(&json).unwrap();
    let g = parse_conformance_golden(&read_shared("mesh_skins.golden.json")).unwrap();
    let sc = &g.scenarios[0];
    let good = run_in_ecs(&rig, sc);
    assert!(compare_scenario(sc, &good, g.tolerance).is_empty());
    let mut bad = good.clone();
    bad[1].bone_world[1][5] = -bad[1].bone_world[1][5];
    assert!(!compare_scenario(sc, &bad, g.tolerance).is_empty());
    let mut bad = good.clone();
    if let Some(s) = bad.iter_mut().flat_map(|f| &mut f.sprites).next() {
        s.corners[2][0] += 0.01;
        assert!(!compare_scenario(sc, &bad, g.tolerance).is_empty());
    }
    let mut bad = good;
    bad.pop();
    assert!(!compare_scenario(sc, &bad, g.tolerance).is_empty());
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
