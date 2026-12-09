//! Render systems without a GPU: the per-slot entities, meshes, materials and clip masks that
//! `PetuniaRenderPlugin` builds from the pose.
#![cfg(feature = "render")]

mod common;

use std::time::Duration;

use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use petunia_bevy::{
    PetuniaMaterial, PetuniaPlugin, PetuniaRenderPlugin, PetuniaRig, PetuniaSkeleton,
};
use petunia_core::eval::{ClipSample, InstanceState, PoseBuffer, seek, skin_slot_mesh};

fn app(snap: bool) -> (App, Entity, common::TestRig) {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), TransformPlugin))
        .init_asset::<Image>()
        .init_asset::<Mesh>()
        .init_asset::<bevy::shader::Shader>()
        .add_plugins((PetuniaPlugin, PetuniaRenderPlugin))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            40,
        )));
    let t = common::build();
    let page = app
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(common::page_image());
    let mut rig = PetuniaRig::from_json(&t.json).unwrap();
    rig.pages.push(page);
    let handle = app
        .world_mut()
        .resource_mut::<Assets<PetuniaRig>>()
        .add(rig);
    let e = app
        .world_mut()
        .spawn((
            PetuniaSkeleton::new(handle)
                .with_animation("walk", true)
                .with_pixel_snap(snap),
            Transform::from_xyz(10.0, 20.0, 5.0),
        ))
        .id();
    (app, e, t)
}

fn slot_entity(app: &App, parent: Entity, index: usize) -> Entity {
    let children = app.world().get::<Children>(parent).unwrap();
    // Slot entities are spawned in rig slot order.
    children[index]
}

fn positions(app: &App, e: Entity) -> Vec<[f32; 3]> {
    let h = &app.world().get::<Mesh2d>(e).unwrap().0;
    let mesh = app.world().resource::<Assets<Mesh>>().get(h).unwrap();
    match mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap() {
        VertexAttributeValues::Float32x3(v) => v.clone(),
        _ => panic!("positions"),
    }
}

fn material(app: &App, e: Entity) -> &PetuniaMaterial {
    let h = &app
        .world()
        .get::<MeshMaterial2d<PetuniaMaterial>>(e)
        .unwrap()
        .0;
    app.world()
        .resource::<Assets<PetuniaMaterial>>()
        .get(h)
        .unwrap()
}

#[test]
fn slots_get_meshes_materials_and_draw_order() {
    let (mut app, e, t) = app(false);
    for _ in 0..8 {
        app.update();
    }
    let n = t.rig.slots.len();
    assert_eq!(app.world().get::<Children>(e).unwrap().len(), n);

    let sk = app.world().get::<PetuniaSkeleton>(e).unwrap();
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

    // Skinned mesh vertices in the Mesh2d are core's skin_slot_mesh output (identity axes).
    let si = t.rig.slot_index("skinned").unwrap();
    let ent = slot_entity(&app, e, si as usize);
    let mut want = Vec::new();
    skin_slot_mesh(&t.rig, &pose, si, &mut want).unwrap();
    let got = positions(&app, ent);
    assert_eq!(got.len(), 4);
    for (g, w) in got.iter().zip(&want) {
        assert_eq!([g[0], g[1]], [w.x, w.y]);
    }

    // Draw order is z: ascending along the pose's draw order, among visible slots.
    let mut last = f32::MIN;
    for &s in &pose.draw_order {
        let ent = slot_entity(&app, e, s as usize);
        if *app.world().get::<Visibility>(ent).unwrap() == Visibility::Hidden {
            continue;
        }
        let z = app.world().get::<Transform>(ent).unwrap().translation.z;
        assert!(z > last, "slot {s} z {z} after {last}");
        assert!(z < 1.0);
        last = z;
    }
    // The hitbox slot is never drawn.
    let hit = slot_entity(&app, e, t.rig.slot_index("hurt").unwrap() as usize);
    assert_eq!(
        *app.world().get::<Visibility>(hit).unwrap(),
        Visibility::Hidden
    );

    // Blend mode and colour: additive glow at alpha 0.5.
    let glow = slot_entity(&app, e, t.rig.slot_index("glow").unwrap() as usize);
    assert_eq!(material(&app, glow).params.blend, 1);
    assert_eq!(material(&app, glow).params.clip, 0);
    let h = &app.world().get::<Mesh2d>(glow).unwrap().0;
    let mesh = app.world().resource::<Assets<Mesh>>().get(h).unwrap();
    match mesh.attribute(Mesh::ATTRIBUTE_COLOR).unwrap() {
        VertexAttributeValues::Float32x4(c) => assert_eq!(c[0], [1.0, 1.0, 1.0, 0.5]),
        _ => panic!("colors"),
    }
}

#[test]
fn clipping_layers_get_the_base_coverage_mask() {
    let (mut app, e, t) = app(false);
    for _ in 0..4 {
        app.update();
    }
    for name in ["paint1", "paint2"] {
        let ent = slot_entity(&app, e, t.rig.slot_index(name).unwrap() as usize);
        let m = material(&app, ent);
        assert_eq!(m.params.clip, 1, "{name} is clipped");
        let mask = m.mask.as_ref().expect("mask image");
        let img = app.world().resource::<Assets<Image>>().get(mask).unwrap();
        assert!(img.width() >= 8 && img.height() >= 8);
        // Both clipping layers share their base's single mask.
        let other = slot_entity(&app, e, t.rig.slot_index("paint1").unwrap() as usize);
        assert_eq!(m.mask, material(&app, other).mask);
    }
    // The base itself and unrelated slots are not masked.
    let base = slot_entity(&app, e, t.rig.slot_index("base").unwrap() as usize);
    assert_eq!(material(&app, base).params.clip, 0);
    assert!(material(&app, base).mask.is_none());
}

#[test]
fn pixel_snap_rounds_attachment_origins_half_up() {
    let (mut snapped, e1, t) = app(true);
    let (mut free, e2, _) = app(false);
    for _ in 0..8 {
        snapped.update();
        free.update();
    }
    let si = t.rig.slot_index("body").unwrap() as usize;
    let a = positions(&snapped, slot_entity(&snapped, e1, si));
    let b = positions(&free, slot_entity(&free, e2, si));
    // The body quad is axis-aligned (no rotation on its bone chain at x), so the snapped corner
    // is the free corner shifted by the same offset: all four moved identically, and the origin
    // (pivot) now sits on a whole pixel.
    let d0 = [a[0][0] - b[0][0], a[0][1] - b[0][1]];
    for k in 1..4 {
        let d = [a[k][0] - b[k][0], a[k][1] - b[k][1]];
        assert!((d[0] - d0[0]).abs() < 1e-4 && (d[1] - d0[1]).abs() < 1e-4);
    }
    assert!(d0[0].abs() <= 0.5 + 1e-4 && d0[1].abs() <= 0.5 + 1e-4);
}

#[test]
fn a_clipping_layer_separated_from_its_base_is_not_drawn() {
    let (mut app, e, t) = app(false);
    // Past 0.5 s the walk clip moves "body" from the bottom to index 2, between the base's
    // first and second clipping layer.
    for _ in 0..16 {
        app.update();
    }
    let paint1 = slot_entity(&app, e, t.rig.slot_index("paint1").unwrap() as usize);
    let paint2 = slot_entity(&app, e, t.rig.slot_index("paint2").unwrap() as usize);
    assert_eq!(
        *app.world().get::<Visibility>(paint1).unwrap(),
        Visibility::Inherited
    );
    assert_eq!(
        *app.world().get::<Visibility>(paint2).unwrap(),
        Visibility::Hidden
    );
}
