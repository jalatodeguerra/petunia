//! Hot reload keeps tracks, playheads and skins by stable ID (renames still map), falling back
//! to names when a file has no ID table.

use std::path::PathBuf;
use std::time::Duration;

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use petunia_bevy::{PetuniaPlugin, PetuniaRig, PetuniaSkeleton};
use petunia_core::runtime_format::v2;

fn fixture(name: &str) -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../petunia_core/tests/conformance")
        .join(name);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn app_with(
    json: &str,
    sk: impl FnOnce(Handle<PetuniaRig>) -> PetuniaSkeleton,
) -> (App, Entity, Handle<PetuniaRig>) {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), PetuniaPlugin))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            50,
        )));
    let handle = app
        .world_mut()
        .resource_mut::<Assets<PetuniaRig>>()
        .add(PetuniaRig::from_json(json).unwrap());
    let e = app.world_mut().spawn(sk(handle.clone())).id();
    (app, e, handle)
}

fn replace_rig(app: &mut App, handle: &Handle<PetuniaRig>, json: &str) {
    let mut rigs = app.world_mut().resource_mut::<Assets<PetuniaRig>>();
    *rigs.get_mut(handle).unwrap() = PetuniaRig::from_json(json).unwrap();
}

/// The asset event is written after the change and read by the next frame's systems.
fn settle(app: &mut App) {
    app.update();
    app.update();
}

fn sk(app: &App, e: Entity) -> &PetuniaSkeleton {
    app.world().get::<PetuniaSkeleton>(e).unwrap()
}

/// First `"name": "<old>"` entry of the clips / skins / masks lists renamed, ids untouched.
fn rename_all(json: &str, old: &str, new: &str) -> String {
    let out = json.replace(&format!("\"{old}\""), &format!("\"{new}\""));
    assert_ne!(out, json, "{old} not found");
    out
}

#[test]
fn renamed_clip_skin_and_mask_follow_their_ids_and_playheads_continue() {
    let json = fixture("constraints_masks.json");
    let file = v2::parse_json(&json).unwrap();
    let ids = file.ids.as_ref().expect("fixtures carry an id table");
    assert!(!ids.clips.is_empty() && !ids.masks.is_empty());
    let (mut app, e, handle) = app_with(&json, |h| {
        let mut s = PetuniaSkeleton::new(h);
        s.play("wave", 0, true);
        s.play("idle", 1, true).weight(0.5).mask("arm");
        s
    });
    for _ in 0..6 {
        app.update();
    }
    let t0 = sk(&app, e).track(0).unwrap().time();
    let t1 = sk(&app, e).track(1).unwrap().time();
    assert!(t0 > 0.2);

    let renamed = rename_all(&rename_all(&json, "wave", "wave_v2"), "arm", "arm_v2");
    replace_rig(&mut app, &handle, &renamed);
    settle(&mut app);
    let s = sk(&app, e);
    assert_eq!(s.track(0).unwrap().clip(), "wave_v2");
    assert_eq!(s.track(1).unwrap().clip(), "idle");
    assert_eq!(s.track(1).unwrap().mask_name(), Some("arm_v2"));
    assert_eq!(s.track(1).unwrap().weight, 0.5);
    // Two more steps of 50 ms (the event is seen one frame after the change), no restart.
    assert!((s.track(0).unwrap().time() - (t0 + 0.1)).abs() < 1e-6);
    assert!((s.track(1).unwrap().time() - (t1 + 0.1)).abs() < 1e-6);
    assert!(s.pose().is_some());
}

#[test]
fn no_events_replay_after_a_reload() {
    let json = fixture("clip_groups_events.json");
    let events_after = |reload: bool| {
        let (mut app, _e, handle) = app_with(&json, |h| {
            let mut s = PetuniaSkeleton::new(h);
            s.play("main", 0, true);
            s
        });
        for _ in 0..30 {
            app.update();
        }
        app.world_mut()
            .resource_mut::<Messages<petunia_bevy::PetuniaAnimationEvent>>()
            .clear();
        if reload {
            replace_rig(&mut app, &handle, &json);
        }
        let mut n = 0;
        for _ in 0..2 {
            app.update();
            n += app
                .world_mut()
                .resource_mut::<Messages<petunia_bevy::PetuniaAnimationEvent>>()
                .drain()
                .count();
        }
        n
    };
    // A reload fires exactly what playback without a reload fires: a reset would replay the
    // events at the start of the clip.
    assert_eq!(events_after(true), events_after(false));
}

#[test]
fn a_skin_selection_survives_a_reload_and_a_rename_by_id() {
    let json = fixture("mesh_skins.json");
    let (mut app, e, handle) = app_with(&json, |h| {
        let mut s = PetuniaSkeleton::new(h);
        s.set_skins(&["red", "tall"]);
        s
    });
    app.update();
    let rigs = app.world().resource::<Assets<PetuniaRig>>();
    let rig = rigs.get(&handle).unwrap();
    let before = sk(&app, e).effective_rig(rig).attachments.clone();
    assert_ne!(
        before, rig.rig.attachments,
        "skins change attachment payloads"
    );

    let renamed = rename_all(&json, "red", "crimson");
    replace_rig(&mut app, &handle, &renamed);
    settle(&mut app);
    assert_eq!(sk(&app, e).skins(), ["crimson", "tall"]);
    let rigs = app.world().resource::<Assets<PetuniaRig>>();
    let rig = rigs.get(&handle).unwrap();
    assert_eq!(sk(&app, e).effective_rig(rig).attachments, before);
}

#[test]
fn without_an_id_table_names_are_used_and_gone_things_are_dropped() {
    let json = fixture("mesh_skins.json");
    let mut file = v2::parse_json(&json).unwrap();
    file.ids = None;
    file.bone_ids = None;
    let no_ids = v2::to_json(&file);
    let (mut app, e, handle) = app_with(&no_ids, |h| {
        let mut s = PetuniaSkeleton::new(h);
        s.set_skins(&["red"]);
        s
    });
    let clip = {
        let rigs = app.world().resource::<Assets<PetuniaRig>>();
        rigs.get(&handle).unwrap().clips[0].name.clone()
    };
    app.world_mut()
        .get_mut::<PetuniaSkeleton>(e)
        .unwrap()
        .play(&clip, 0, true);
    for _ in 0..4 {
        app.update();
    }
    let t = sk(&app, e).track(0).unwrap().time();
    // Same names: everything carries over.
    replace_rig(&mut app, &handle, &no_ids);
    settle(&mut app);
    assert_eq!(sk(&app, e).skins(), ["red"]);
    assert!((sk(&app, e).track(0).unwrap().time() - (t + 0.1)).abs() < 1e-6);
    // The "red" skin is renamed and has no id to follow: the layer is dropped, the track stays.
    replace_rig(&mut app, &handle, &rename_all(&no_ids, "red", "crimson"));
    settle(&mut app);
    assert!(sk(&app, e).skins().is_empty());
    assert_eq!(sk(&app, e).track(0).unwrap().clip(), clip);
}
