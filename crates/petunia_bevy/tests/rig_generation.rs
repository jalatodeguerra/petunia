//! Headless: a rig swapped in under the same handle is detected by its content generation, not
//! by names or sizes; a different handle never remaps across files.

mod common;

use std::time::Duration;

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use petunia_bevy::{PetuniaPlugin, PetuniaRig, PetuniaSkeleton};
use petunia_core::runtime::CompiledConstraint;

const DT: Duration = Duration::from_millis(40);

fn fabrik(chain: Vec<u16>) -> CompiledConstraint {
    CompiledConstraint::Fabrik {
        name: "tail".into(),
        chain,
        target: 0,
        iterations: 4,
        tolerance: 0.01,
        mix: 1.0,
        stretch: false,
    }
}

fn rig_with(constraints: Vec<CompiledConstraint>) -> PetuniaRig {
    let mut rig = PetuniaRig::from_json(&common::build().json).unwrap();
    rig.rig.constraints = constraints;
    rig.touch();
    rig
}

fn app(rig: PetuniaRig) -> (App, Handle<PetuniaRig>, Entity) {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Image>()
        .add_plugins(PetuniaPlugin)
        .insert_resource(TimeUpdateStrategy::ManualDuration(DT));
    let handle = app
        .world_mut()
        .resource_mut::<Assets<PetuniaRig>>()
        .add(rig);
    let e = app
        .world_mut()
        .spawn(PetuniaSkeleton::new(handle.clone()).with_animation("walk", true))
        .id();
    for _ in 0..5 {
        app.update();
    }
    (app, handle, e)
}

fn sk(app: &App, e: Entity) -> &PetuniaSkeleton {
    app.world().get::<PetuniaSkeleton>(e).unwrap()
}

fn swap(app: &mut App, handle: &Handle<PetuniaRig>, rig: PetuniaRig) {
    let mut rigs = app.world_mut().resource_mut::<Assets<PetuniaRig>>();
    *rigs.get_mut(handle).unwrap() = rig;
}

#[test]
fn same_names_and_counts_but_a_longer_fabrik_chain_rebuilds_the_pose() {
    let (mut app, handle, e) = app(rig_with(vec![fabrik(vec![2, 3])]));
    let t = sk(&app, e).track(0).unwrap().time();
    assert!(t > 0.0);
    swap(&mut app, &handle, rig_with(vec![fabrik(vec![1, 2, 3])]));
    app.update();
    assert!(sk(&app, e).track(0).unwrap().time() >= t, "track kept");
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(sk(&app, e).track(0).unwrap().clip(), "walk");
}

#[test]
fn same_names_and_counts_plus_an_extra_constraint_rebuilds_the_pose() {
    let (mut app, handle, e) = app(rig_with(vec![]));
    let t = sk(&app, e).track(0).unwrap().time();
    swap(&mut app, &handle, rig_with(vec![fabrik(vec![1, 2, 3])]));
    app.update();
    let s = sk(&app, e);
    assert_eq!(s.pose().unwrap().ik.len(), 1);
    assert!(s.track(0).unwrap().time() >= t, "track kept");
}

#[test]
fn a_swapped_rig_does_not_leave_a_stale_skinned_rig() {
    let (mut app, handle, e) = app(rig_with(vec![]));
    app.world_mut()
        .get_mut::<PetuniaSkeleton>(e)
        .unwrap()
        .set_skin("nope");
    app.update();
    swap(&mut app, &handle, rig_with(vec![fabrik(vec![1, 2, 3])]));
    app.update();
    let rigs = app.world().resource::<Assets<PetuniaRig>>();
    let rig = rigs.get(&handle).unwrap();
    assert_eq!(
        sk(&app, e).effective_rig(rig).constraints.len(),
        rig.rig.constraints.len()
    );
}

#[test]
fn switching_to_another_handle_starts_fresh_instead_of_remapping() {
    let (mut app, _first, e) = app(rig_with(vec![]));
    assert!(sk(&app, e).track(0).unwrap().time() > 0.1);
    let other = app
        .world_mut()
        .resource_mut::<Assets<PetuniaRig>>()
        .add(PetuniaRig::from_json(&common::build_small().json).unwrap());
    app.world_mut().get_mut::<PetuniaSkeleton>(e).unwrap().rig = other;
    app.update();
    let t = sk(&app, e).track(0).expect("walk exists in both").time();
    assert_eq!(t, 0.0, "fresh track, not a carried playhead");
}

#[test]
fn a_mask_that_never_existed_keeps_its_name_across_a_reload() {
    let (mut app, handle, e) = app(rig_with(vec![]));
    app.world_mut()
        .get_mut::<PetuniaSkeleton>(e)
        .unwrap()
        .track_mut(0)
        .unwrap()
        .mask("ghost");
    app.update();
    swap(&mut app, &handle, rig_with(vec![fabrik(vec![1, 2, 3])]));
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(sk(&app, e).track(0).unwrap().mask_name(), Some("ghost"));
}
