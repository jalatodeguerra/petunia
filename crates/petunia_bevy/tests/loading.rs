//! Loading runtime files: bytes, the asset loader through an `AssetServer`, and rejections.

mod common;

use std::path::PathBuf;

use bevy::asset::LoadState;
use bevy::prelude::*;
use petunia_bevy::{PetuniaLoadError, PetuniaPlugin, PetuniaRig};

#[test]
fn parses_bytes_and_looks_up_names() {
    let t = common::build();
    let rig = PetuniaRig::from_bytes(t.json.as_bytes()).unwrap();
    // The id table is editor metadata and not part of the file.
    let mut expected = t.rig.clone();
    expected.ids = None;
    assert_eq!(rig.rig, expected);
    assert_eq!(rig.clips, t.clips);
    assert_eq!(rig.clip_names().collect::<Vec<_>>(), ["walk", "wave"]);
    assert_eq!(rig.clip_index("wave"), Some(1));
    assert_eq!(rig.atlas.pages, ["test.atlas.png"]);
    // The looping override keeps the clip's own flag when it already matches.
    assert!(rig.clip(0, true).unwrap().looping);
    assert!(!rig.clip(0, false).unwrap().looping);
    assert!(!rig.clip(1, false).unwrap().looping);
    assert!(rig.clip(1, true).unwrap().looping);
    // Same data otherwise.
    assert_eq!(
        rig.clip(1, true).unwrap().bone_tracks,
        rig.clips[1].bone_tracks
    );
}

#[test]
fn rejects_bad_files() {
    assert!(matches!(
        PetuniaRig::from_bytes(b"not json"),
        Err(PetuniaLoadError::Format(_))
    ));
    assert!(matches!(
        PetuniaRig::from_bytes(&[0xff, 0xfe]),
        Err(PetuniaLoadError::Utf8(_))
    ));
    let t = common::build();
    let bumped = t.json.replacen(
        "\"format_version\": [\n    2,",
        "\"format_version\": [\n    9,",
        1,
    );
    assert_ne!(bumped, t.json);
    assert!(PetuniaRig::from_json(&bumped).is_err());
    let rotated = t
        .json
        .replacen("\"rotated\": false", "\"rotated\": true", 1);
    assert_ne!(rotated, t.json);
    assert!(matches!(
        PetuniaRig::from_json(&rotated),
        Err(PetuniaLoadError::Unsupported(_))
    ));
}

#[test]
fn skins_select_alternative_pages() {
    let t = common::build();
    let mut rig = PetuniaRig::from_json(&t.json).unwrap();
    let base = Handle::<Image>::default();
    let alt: Handle<Image> = Handle::Uuid(uuid::Uuid::from_u128(7), std::marker::PhantomData);
    rig.pages = vec![base.clone()];
    rig.add_skin("red", vec![alt.clone()]);
    assert_eq!(rig.pages_for(None), std::slice::from_ref(&base));
    assert_eq!(rig.pages_for(Some("red")), [alt]);
    assert_eq!(rig.pages_for(Some("unknown")), [base]);
}

#[test]
fn asset_server_loads_the_demo_export() {
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/godot-demo/assets");
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: assets.to_string_lossy().into_owned(),
            ..default()
        },
    ))
    .init_asset::<Image>()
    .add_plugins(PetuniaPlugin);
    // Typed load picks the loader even though `hero.json` is not `*.petunia.json`.
    let handle: Handle<PetuniaRig> = app.world().resource::<AssetServer>().load("hero.json");
    for _ in 0..2000 {
        app.update();
        if matches!(
            app.world().resource::<AssetServer>().load_state(&handle),
            LoadState::Loaded
        ) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let rigs = app.world().resource::<Assets<PetuniaRig>>();
    let rig = rigs.get(&handle).expect("hero.json loaded");
    assert_eq!(rig.rig.name, "hero");
    assert!(
        rig.clip_index("walk").is_some(),
        "clips: {:?}",
        rig.clip_names().collect::<Vec<_>>()
    );
    // One handle per atlas page, resolved next to the JSON file.
    assert_eq!(rig.pages.len(), rig.atlas.pages.len());
    let path = rig.pages[0].path().map(|p| p.to_string());
    assert_eq!(path.as_deref(), Some("hero.atlas.png"));
}
