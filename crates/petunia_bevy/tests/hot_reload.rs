//! Hot reload: replacing a rig's contents under the same handle (`AssetEvent::Modified`, same
//! asset id) must not panic and must rebuild the runtime and the slot visuals.
#![cfg(feature = "render")]

mod common;

use std::time::Duration;

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use petunia_bevy::{PetuniaPlugin, PetuniaRenderPlugin, PetuniaRig, PetuniaSkeleton};

fn app() -> (App, Entity, Handle<PetuniaRig>, Handle<Image>) {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), TransformPlugin))
        .init_asset::<Image>()
        .init_asset::<Mesh>()
        .init_asset::<bevy::shader::Shader>()
        .add_plugins((PetuniaPlugin, PetuniaRenderPlugin))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            40,
        )));
    let page = app
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(common::page_image());
    let mut rig = PetuniaRig::from_json(&common::build().json).unwrap();
    rig.pages.push(page.clone());
    let handle = app
        .world_mut()
        .resource_mut::<Assets<PetuniaRig>>()
        .add(rig);
    let mut sk = PetuniaSkeleton::new(handle.clone()).with_animation("walk", true);
    // A second track on the clip the small rig will not have, at an index it cannot hold.
    sk.play("wave", 1, true).weight(0.5);
    let e = app.world_mut().spawn(sk).id();
    (app, e, handle, page)
}

fn slot_children(app: &App, e: Entity) -> Vec<Entity> {
    app.world()
        .get::<Children>(e)
        .map(|c| c.iter().collect())
        .unwrap_or_default()
}

#[test]
fn modified_rig_with_fewer_bones_slots_and_clips_does_not_panic_and_rebuilds() {
    let (mut app, e, handle, page) = app();
    for _ in 0..6 {
        app.update();
    }
    let before = slot_children(&app, e);
    assert_eq!(before.len(), common::build().rig.slots.len());
    assert!(
        app.world()
            .get::<PetuniaSkeleton>(e)
            .unwrap()
            .pose()
            .is_some()
    );

    // Replace the contents under the same handle (what the asset server does on a file change).
    let small = common::build_small();
    let mut rig = PetuniaRig::from_json(&small.json).unwrap();
    rig.pages.push(page);
    {
        let mut rigs = app.world_mut().resource_mut::<Assets<PetuniaRig>>();
        *rigs.get_mut(&handle).unwrap() = rig;
    }
    for _ in 0..4 {
        app.update();
    }

    let after = slot_children(&app, e);
    assert_eq!(after.len(), small.rig.slots.len());
    assert!(after.iter().all(|c| !before.contains(c)), "slots respawned");
    for old in &before {
        assert!(app.world().get_entity(*old).is_err(), "old slot despawned");
    }
    let sk = app.world().get::<PetuniaSkeleton>(e).unwrap();
    let pose = sk.pose().unwrap();
    assert_eq!(pose.local.len(), small.rig.bones.len());
    assert_eq!(pose.attachments.len(), small.rig.slots.len());
    // "wave" no longer exists: that track was dropped, "walk" keeps playing.
    assert!(sk.track(1).is_none());
    assert_eq!(sk.track(0).unwrap().clip(), "walk");
    // The new slot is drawn.
    let vis = app.world().get::<Visibility>(after[0]).unwrap();
    assert_eq!(*vis, Visibility::Inherited);
}

#[test]
fn modified_rig_with_the_same_sizes_rebuilds_visuals_and_keeps_playheads() {
    let (mut app, e, handle, page) = app();
    for _ in 0..6 {
        app.update();
    }
    let before = slot_children(&app, e);
    let t = app
        .world()
        .get::<PetuniaSkeleton>(e)
        .unwrap()
        .track(0)
        .unwrap()
        .time();
    assert!(t > 0.0);
    // Same rig again: only the event says it changed.
    let mut rig = PetuniaRig::from_json(&common::build().json).unwrap();
    rig.pages.push(page);
    {
        let mut rigs = app.world_mut().resource_mut::<Assets<PetuniaRig>>();
        *rigs.get_mut(&handle).unwrap() = rig;
    }
    for _ in 0..3 {
        app.update();
    }
    let after = slot_children(&app, e);
    assert_eq!(after.len(), before.len());
    assert!(after.iter().all(|c| !before.contains(c)), "slots respawned");
    let sk = app.world().get::<PetuniaSkeleton>(e).unwrap();
    // The playhead carried over (by id) and kept advancing: 3 more steps of 40 ms.
    assert!(sk.track(0).unwrap().time() >= t + 0.1, "{t}");
}

#[test]
fn removing_the_skeleton_component_despawns_the_slot_entities() {
    let (mut app, e, _, _) = app();
    for _ in 0..4 {
        app.update();
    }
    let slots = slot_children(&app, e);
    assert!(!slots.is_empty());
    app.world_mut().entity_mut(e).remove::<PetuniaSkeleton>();
    for _ in 0..2 {
        app.update();
    }
    for s in slots {
        assert!(app.world().get_entity(s).is_err());
    }
}

#[test]
fn render_layers_changes_reach_the_slot_entities() {
    use bevy::camera::visibility::RenderLayers;
    let (mut app, e, _, _) = app();
    for _ in 0..4 {
        app.update();
    }
    app.world_mut().entity_mut(e).insert(RenderLayers::layer(3));
    for _ in 0..2 {
        app.update();
    }
    for s in slot_children(&app, e) {
        assert_eq!(
            app.world().get::<RenderLayers>(s),
            Some(&RenderLayers::layer(3))
        );
    }
    app.world_mut().entity_mut(e).remove::<RenderLayers>();
    for _ in 0..2 {
        app.update();
    }
    for s in slot_children(&app, e) {
        assert!(app.world().get::<RenderLayers>(s).is_none());
    }
}
