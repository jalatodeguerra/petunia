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
fn binary_files_are_detected_by_their_magic_and_load_like_json() {
    let t = common::build();
    let file = petunia_core::runtime_format::v2::parse_json(&t.json).unwrap();
    let bytes = petunia_core::runtime_format::bin::encode_file(&file);
    assert!(bytes.starts_with(b"PTNB"));
    let from_bin = PetuniaRig::from_bytes(&bytes).unwrap();
    let from_json = PetuniaRig::from_bytes(t.json.as_bytes()).unwrap();
    assert_eq!(from_bin.rig.bones.len(), from_json.rig.bones.len());
    assert_eq!(from_bin.rig.name, from_json.rig.name);
    assert_eq!(from_bin.atlas, from_json.atlas);
    assert_eq!(
        from_bin.clip_names().collect::<Vec<_>>(),
        from_json.clip_names().collect::<Vec<_>>()
    );
    // A truncated binary file is an error, not a JSON parse attempt.
    assert!(PetuniaRig::from_bytes(&bytes[..bytes.len() / 2]).is_err());
}

#[test]
fn asset_server_loads_binary_exports_by_extension() {
    let t = common::build();
    let file = petunia_core::runtime_format::v2::parse_json(&t.json).unwrap();
    let bytes = petunia_core::runtime_format::bin::encode_file(&file);
    let dir = std::env::temp_dir().join(format!("petunia_bevy_bin_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("rig.petunia.bin"), &bytes).unwrap();
    std::fs::write(dir.join("other.petunia"), &bytes).unwrap();
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: dir.to_string_lossy().into_owned(),
            ..default()
        },
    ))
    .init_asset::<Image>()
    .add_plugins(PetuniaPlugin);
    let a: Handle<PetuniaRig> = app
        .world()
        .resource::<AssetServer>()
        .load("rig.petunia.bin");
    let b: Handle<PetuniaRig> = app.world().resource::<AssetServer>().load("other.petunia");
    for _ in 0..2000 {
        app.update();
        let server = app.world().resource::<AssetServer>();
        if matches!(server.load_state(&a), LoadState::Loaded)
            && matches!(server.load_state(&b), LoadState::Loaded)
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let rigs = app.world().resource::<Assets<PetuniaRig>>();
    for h in [&a, &b] {
        let rig = rigs.get(h).expect("binary rig loaded");
        assert_eq!(rig.rig.name, t.rig.name);
    }
    std::fs::remove_dir_all(&dir).ok();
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
