//! Headless: the plugin's systems in an `App` (no window, no GPU) against core's `evaluate`.

mod common;

use std::time::Duration;

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use petunia_bevy::{
    PetuniaAnimationEvent, PetuniaAnimationFinished, PetuniaPlugin, PetuniaRig, PetuniaSkeleton,
    PetuniaSystems,
};
use petunia_core::adapter::{Target, conjugate};
use petunia_core::eval::{
    ClipSample, InstanceState, PoseBuffer, SampleMode, evaluate, seek, skin_slot_mesh,
};

const DT: Duration = Duration::from_millis(40);

fn app() -> (App, Handle<PetuniaRig>) {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Image>()
        .add_plugins(PetuniaPlugin)
        .insert_resource(TimeUpdateStrategy::ManualDuration(DT));
    let t = common::build();
    let rig = PetuniaRig::from_json(&t.json).unwrap();
    let handle = app
        .world_mut()
        .resource_mut::<Assets<PetuniaRig>>()
        .add(rig);
    (app, handle)
}

fn skeleton(app: &App, e: Entity) -> &PetuniaSkeleton {
    app.world().get::<PetuniaSkeleton>(e).unwrap()
}

fn messages<M: Message + Clone>(app: &mut App) -> Vec<M> {
    let msgs = app.world().resource::<Messages<M>>();
    msgs.iter_current_update_messages().cloned().collect()
}

fn assert_world_eq(a: &PoseBuffer, b: &PoseBuffer) {
    assert_eq!(a.world.len(), b.world.len());
    for (i, (x, y)) in a.world.iter().zip(&b.world).enumerate() {
        assert_eq!(x.flipped, y.flipped, "bone {i} flip");
        let (xa, ya) = (x.affine.to_cols_array(), y.affine.to_cols_array());
        for (k, (p, q)) in xa.iter().zip(&ya).enumerate() {
            assert!(
                (p - q).abs() <= 1e-5 * p.abs().max(1.0),
                "bone {i}[{k}]: {p} vs {q}"
            );
        }
    }
}

#[test]
fn bone_worlds_follow_core_evaluate_over_time() {
    let (mut app, handle) = app();
    let e = app
        .world_mut()
        .spawn(PetuniaSkeleton::new(handle.clone()).with_animation("walk", true))
        .id();
    let t = common::build();
    for step in 0..40 {
        app.update();
        let sk = skeleton(&app, e);
        let tr = sk.track(0).unwrap();
        // First update evaluates at the start without advancing; each later one adds DT.
        // (The very first Time delta is zero with a manual strategy.)
        let time = tr.time();
        assert!(time >= 0.0);
        let mut pose = PoseBuffer::new(&t.rig);
        let mut state = InstanceState::new(1);
        seek(
            &t.rig,
            &[ClipSample::new(&t.clips[0], time)],
            &mut pose,
            &mut state,
            time,
        );
        assert_world_eq(sk.pose().unwrap(), &pose);
        // Identity axes: converting for Bevy changes nothing.
        let f = Target::Bevy.axis_matrix();
        for (w, _) in sk.pose().unwrap().world.iter().zip(0..) {
            assert_eq!(conjugate(&w.affine, f), w.affine);
        }
        assert!(step < 3 || time > 0.0);
    }
    // 40 updates of 40 ms, the first with a zero delta and one more as the "fresh" evaluate.
    let time = skeleton(&app, e).track(0).unwrap().time();
    assert!(time > 1.0, "looping clip kept growing, got {time}");
}

#[test]
fn skinned_vertices_match_core() {
    let (mut app, handle) = app();
    let e = app
        .world_mut()
        .spawn(PetuniaSkeleton::new(handle).with_animation("walk", true))
        .id();
    for _ in 0..7 {
        app.update();
    }
    let t = common::build();
    let sk = skeleton(&app, e);
    let time = sk.track(0).unwrap().time();
    let mut pose = PoseBuffer::new(&t.rig);
    let mut state = InstanceState::new(1);
    seek(
        &t.rig,
        &[ClipSample::new(&t.clips[0], time)],
        &mut pose,
        &mut state,
        time,
    );
    let slot = t.rig.slot_index("skinned").unwrap();
    let (mut want, mut got) = (Vec::new(), Vec::new());
    assert!(skin_slot_mesh(&t.rig, &pose, slot, &mut want).is_some());
    assert!(skin_slot_mesh(&t.rig, sk.pose().unwrap(), slot, &mut got).is_some());
    assert_eq!(want.len(), 4);
    assert_eq!(want, got);
}

#[test]
fn mix_tracks_mask_weight_and_additive_match_core() {
    let (mut app, handle) = app();
    let mut s = PetuniaSkeleton::new(handle);
    s.play("walk", 0, true);
    s.play("wave", 1, true).mask("arm_only").weight(0.6);
    s.play("wave", 2, true).additive().weight(0.25).speed(2.0);
    let e = app.world_mut().spawn(s).id();
    for _ in 0..12 {
        app.update();
    }
    let t = common::build();
    let sk = skeleton(&app, e);
    let times: Vec<f64> = (0..3).map(|i| sk.track(i).unwrap().time()).collect();
    // `wave` was started looping, so core wraps it: use the looping variant for the reference.
    let mut wave_loop = t.clips[1].clone();
    wave_loop.looping = true;
    let mask = t.rig.mask_index("arm_only").unwrap();
    let mut s1 = ClipSample::new(&wave_loop, times[1]).with_mask(mask);
    s1.weight = 0.6;
    let mut s2 = ClipSample::new(&wave_loop, times[2]);
    s2.weight = 0.25;
    s2.mode = SampleMode::Additive;
    let samples = [ClipSample::new(&t.clips[0], times[0]), s1, s2];
    let mut pose = PoseBuffer::new(&t.rig);
    let mut state = InstanceState::new(3);
    evaluate(&t.rig, &samples, &mut pose, &mut state, 0.0);
    assert_world_eq(sk.pose().unwrap(), &pose);
    // The mask really did something: the arm differs from the unmasked walk alone.
    let walk_only = {
        let mut p = PoseBuffer::new(&t.rig);
        let mut st = InstanceState::new(1);
        evaluate(
            &t.rig,
            &[ClipSample::new(&t.clips[0], times[0])],
            &mut p,
            &mut st,
            0.0,
        );
        p
    };
    let arm = t.rig.bone_index("arm").unwrap() as usize;
    assert_ne!(walk_only.world[arm].affine, pose.world[arm].affine);
}

#[test]
fn events_and_finished_messages() {
    let (mut app, handle) = app();
    let e = app
        .world_mut()
        .spawn({
            let mut s = PetuniaSkeleton::new(handle);
            s.play("walk", 0, true);
            s.play("wave", 1, false);
            s
        })
        .id();
    let mut steps = Vec::new();
    let mut finished = Vec::new();
    for _ in 0..60 {
        app.update();
        steps.extend(messages::<PetuniaAnimationEvent>(&mut app));
        finished.extend(messages::<PetuniaAnimationFinished>(&mut app));
    }
    // 60 updates, the first two give no time: about 2.2 s of a 1 s looping walk => 2 steps.
    assert!(
        steps.len() == 2 || steps.len() == 3,
        "step events: {}",
        steps.len()
    );
    let ev = &steps[0];
    assert_eq!(ev.entity, e);
    assert_eq!(ev.event.name, "step");
    assert_eq!(ev.event.int, 3);
    assert_eq!(ev.event.float, 1.5);
    assert_eq!(ev.event.string, "foot");
    assert_eq!(ev.event.clip, "walk");
    assert_eq!(ev.event.track, 0);
    // The non-looping wave finished exactly once and holds its last pose.
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0].finished.clip, "wave");
    assert!(skeleton(&app, e).track(1).unwrap().finished());
}

#[test]
fn speed_pause_and_stop() {
    let (mut app, handle) = app();
    let mut s = PetuniaSkeleton::new(handle);
    s.speed = 2.0;
    s.play("walk", 0, true);
    let e = app.world_mut().spawn(s).id();
    for _ in 0..4 {
        app.update();
    }
    let t_fast = skeleton(&app, e).track(0).unwrap().time();
    // The first update has no time; later ones add 40 ms * 2.
    assert!(
        (t_fast - 3.0 * 0.04 * 2.0).abs() < 1e-9 || (t_fast - 2.0 * 0.04 * 2.0).abs() < 1e-9,
        "{t_fast}"
    );
    app.world_mut()
        .get_mut::<PetuniaSkeleton>(e)
        .unwrap()
        .paused = true;
    app.update();
    app.update();
    assert_eq!(skeleton(&app, e).track(0).unwrap().time(), t_fast);
    app.world_mut()
        .get_mut::<PetuniaSkeleton>(e)
        .unwrap()
        .stop();
    app.update();
    // Back to the setup pose.
    let t = common::build();
    let mut rest = PoseBuffer::new(&t.rig);
    let mut st = InstanceState::new(1);
    petunia_core::eval::reset(&mut st, &mut rest, &t.rig);
    assert_world_eq(skeleton(&app, e).pose().unwrap(), &rest);
}

#[test]
fn flip_x_mirrors_the_root() {
    let (mut app, handle) = app();
    let mut s = PetuniaSkeleton::new(handle);
    s.flip_x = true;
    let e = app.world_mut().spawn(s).id();
    app.update();
    let t = common::build();
    let mut pose = PoseBuffer::new(&t.rig);
    let mut st = InstanceState::new(1);
    st.skeleton_scale = glam::Vec2::new(-1.0, 1.0);
    petunia_core::eval::reset(&mut st, &mut pose, &t.rig);
    assert_world_eq(skeleton(&app, e).pose().unwrap(), &pose);
    assert!(skeleton(&app, e).pose().unwrap().world[0].flipped);
}

#[test]
fn hitbox_queries() {
    let (mut app, handle) = app();
    let rig_handle = handle.clone();
    let e = app
        .world_mut()
        .spawn((
            PetuniaSkeleton::new(handle).with_animation("walk", true),
            Transform::from_xyz(100.0, 50.0, 0.0),
        ))
        .id();
    for _ in 0..5 {
        app.update();
    }
    let rigs = app.world().resource::<Assets<PetuniaRig>>();
    let rig = rigs.get(&rig_handle).unwrap();
    let sk = skeleton(&app, e);
    assert_eq!(
        PetuniaSkeleton::hitbox_names(rig).collect::<Vec<_>>(),
        ["hurtbox"]
    );
    assert!(sk.hitbox_active(rig, "hurtbox"));
    let poly = sk.hitbox_polygon(rig, "hurtbox").unwrap();
    assert_eq!(poly.len(), 4);
    // Against core directly.
    let t = common::build();
    let time = sk.track(0).unwrap().time();
    let mut pose = PoseBuffer::new(&t.rig);
    let mut st = InstanceState::new(1);
    seek(
        &t.rig,
        &[ClipSample::new(&t.clips[0], time)],
        &mut pose,
        &mut st,
        time,
    );
    let att = t
        .rig
        .attachments
        .iter()
        .position(|a| {
            matches!(
                a.kind,
                petunia_core::runtime::CompiledAttachmentKind::Hitbox { .. }
            )
        })
        .unwrap() as u16;
    let mut want = Vec::new();
    assert!(petunia_core::eval::hitbox_world(
        &t.rig, &pose, att, &mut want
    ));
    for (p, w) in poly.iter().zip(&want) {
        assert_eq!((p.x, p.y), (w.x, w.y));
    }
    // World space adds the entity transform.
    let world = sk
        .hitbox_polygon_world(
            rig,
            "hurtbox",
            &GlobalTransform::from(Transform::from_xyz(100.0, 50.0, 0.0)),
        )
        .unwrap();
    assert!((world[0].x - (poly[0].x + 100.0)).abs() < 1e-4);
    assert!((world[0].y - (poly[0].y + 50.0)).abs() < 1e-4);
    assert!(sk.hitbox_polygon(rig, "nope").is_none());
    let _ = PetuniaSystems::Animate;
}

#[test]
fn unknown_clip_is_dropped_not_fatal() {
    let (mut app, handle) = app();
    let e = app
        .world_mut()
        .spawn(PetuniaSkeleton::new(handle).with_animation("missing", true))
        .id();
    app.update();
    app.update();
    assert!(skeleton(&app, e).track(0).is_none());
    assert!(skeleton(&app, e).pose().is_some());
}

#[test]
fn headless_hot_reload_keeps_tracks_by_name_when_ids_do_not_match_and_survives_stale_indices() {
    let (mut app, handle) = app();
    // "wave" (clip index 1, not looping) plays to its end.
    let e = app
        .world_mut()
        .spawn(PetuniaSkeleton::new(handle.clone()).with_animation("wave", false))
        .id();
    for _ in 0..20 {
        app.update();
    }
    assert!(skeleton(&app, e).track(0).unwrap().finished());
    // Swap in a rig that has "wave" at index 0 only and fewer bones: no panic. The rig's
    // ids do not match the old file's, so "wave" is carried over by name.
    let small = common::build_small();
    let mut json: serde_json::Value = serde_json::from_str(&small.json).unwrap();
    json["clips"][0]["name"] = "wave".into();
    let rig = PetuniaRig::from_json(&json.to_string()).unwrap();
    {
        let mut rigs = app.world_mut().resource_mut::<Assets<PetuniaRig>>();
        *rigs.get_mut(&handle).unwrap() = rig;
    }
    for _ in 0..3 {
        app.update();
    }
    let sk = skeleton(&app, e);
    assert_eq!(sk.pose().unwrap().local.len(), small.rig.bones.len());
    let t = sk.track(0).unwrap();
    assert_eq!(t.clip(), "wave");
}
