//! The fragment shader parses and validates (naga, the same front end Bevy's wgpu uses), and the
//! uniform struct has the layout the Rust side writes.
#![cfg(feature = "render")]

use bevy::render::render_resource::ShaderType;
use petunia_bevy::render::{PetuniaParams, SHADER_SOURCE};

#[test]
fn shader_validates_and_params_layout_matches() {
    let module = naga::front::wgsl::parse_str(SHADER_SOURCE).expect("petunia.wgsl parses");
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .expect("petunia.wgsl validates");
    assert!(
        module
            .entry_points
            .iter()
            .any(|e| e.name == "fragment" && e.stage == naga::ShaderStage::Fragment)
    );
    // `Params` size must equal the encase size of PetuniaParams.
    let (_, params) = module
        .types
        .iter()
        .find(|(_, t)| t.name.as_deref() == Some("Params"))
        .expect("Params struct");
    let naga::TypeInner::Struct { members, span } = &params.inner else {
        panic!("Params is a struct");
    };
    assert_eq!(members.len(), 6);
    assert_eq!(*span as u64, PetuniaParams::min_size().get());
    // Offsets of the fields as written: blend 0, clip 4, mask_origin 8, mask_inv_size 16,
    // skel_row0 32, skel_row1 48.
    let offsets: Vec<u32> = members.iter().map(|m| m.offset).collect();
    assert_eq!(offsets, [0, 4, 8, 16, 32, 48]);
}
