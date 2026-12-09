//! The fragment shaders parse and validate (naga, the same front end Bevy's wgpu uses) in both
//! output variants, the uniform struct has the layout the Rust side writes, and the pipeline
//! specialisation selects the sRGB-output variant for plain 8-bit UNORM targets.
#![cfg(feature = "render")]

use bevy::render::render_resource::{
    ColorTargetState, ColorWrites, FragmentState, RenderPipelineDescriptor, ShaderType,
    TextureFormat,
};
use petunia_bevy::pixel::CANVAS_SHADER_SOURCE;
use petunia_bevy::render::{PetuniaParams, SHADER_SOURCE, mark_srgb_output};

/// Minimal WESL conditional translation: `@if(NAME)` / `@if(!NAME)` on its own line applies to
/// the next line (all the shaders here use only that form).
fn preprocess(src: &str, defs: &[&str]) -> String {
    let mut out = String::new();
    let mut skip_next = false;
    for line in src.lines() {
        let t = line.trim();
        if let Some(cond) = t.strip_prefix("@if(").and_then(|c| c.strip_suffix(')')) {
            let (neg, name) = cond.strip_prefix('!').map_or((false, cond), |n| (true, n));
            skip_next = defs.contains(&name) == neg;
            continue;
        }
        if std::mem::take(&mut skip_next) {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn validate(src: &str) -> naga::Module {
    let module = naga::front::wgsl::parse_str(src).expect("shader parses");
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .expect("shader validates");
    assert!(
        module
            .entry_points
            .iter()
            .any(|e| e.name == "fragment" && e.stage == naga::ShaderStage::Fragment)
    );
    module
}

#[test]
fn shaders_validate_and_params_layout_matches() {
    for defs in [&[][..], &["SRGB_OUTPUT"][..]] {
        validate(&preprocess(CANVAS_SHADER_SOURCE, defs));
    }
    let linear = preprocess(SHADER_SOURCE, &[]);
    let encoded = preprocess(SHADER_SOURCE, &["SRGB_OUTPUT"]);
    // The linear variant decodes to linear light at the end; the encoded one does not.
    assert!(linear.contains("srgb_to_linear(rgb)"));
    assert!(!encoded.contains("srgb_to_linear(rgb)"));
    let module = validate(&linear);
    validate(&encoded);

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

fn descriptor(format: TextureFormat) -> RenderPipelineDescriptor {
    RenderPipelineDescriptor {
        fragment: Some(FragmentState {
            targets: vec![Some(ColorTargetState {
                format,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn has_def(d: &RenderPipelineDescriptor) -> usize {
    d.fragment
        .as_ref()
        .unwrap()
        .shader_defs
        .iter()
        .filter(|s| format!("{s:?}").contains("SRGB_OUTPUT"))
        .count()
}

#[test]
fn plain_unorm_targets_select_srgb_output() {
    for (format, want) in [
        (TextureFormat::Rgba8Unorm, 1),
        (TextureFormat::Bgra8Unorm, 1),
        (TextureFormat::Rgba8UnormSrgb, 0),
        (TextureFormat::Rgba16Float, 0),
    ] {
        let mut d = descriptor(format);
        mark_srgb_output(&mut d);
        mark_srgb_output(&mut d);
        assert_eq!(has_def(&d), want, "{format:?}");
    }
}
