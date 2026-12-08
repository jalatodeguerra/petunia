//! A rig built in code to show clipping and blend modes: a circle base with a striped layer
//! clipped to it (the stripes show only inside the circle, and the clip also works while the
//! group wobbles), and three blobs over a gradient with additive, multiply and screen blending.
//!
//! ```text
//! cargo run -p petunia_bevy --example clip_blend --features windowed
//! ```
//!
//! `PETUNIA_SCREENSHOT=out.png` saves the window after a second and exits.

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use glam::Vec2 as GVec2;
use petunia_bevy::pixel::{CanvasMaterial, PixelPerfect, spawn_pixel_perfect};
use petunia_bevy::{PetuniaPlugin, PetuniaRenderPlugin, PetuniaRig, PetuniaSkeleton};
use petunia_core::clip::*;
use petunia_core::id::*;
use petunia_core::math::Transform2D;
use petunia_core::runtime::*;
use petunia_core::runtime_format::v2;
use petunia_core::skeleton::*;
use petunia_core::time::{TICKS_PER_SECOND, Ticks};

const VIEW: UVec2 = UVec2::new(96, 54);
const SCALE: u32 = 10;

/// Page layout: (x, y, w, h) per region, in attachment order.
const REGIONS: [[u32; 4]; 5] = [
    [0, 0, 24, 24],   // circle (transparent corners)
    [24, 0, 32, 32],  // stripes
    [56, 0, 48, 24],  // backdrop gradient
    [0, 32, 16, 16],  // orange blob
    [16, 32, 16, 16], // grey blob
];

fn page() -> Image {
    let (w, h) = (112usize, 64usize);
    let mut px = vec![0u8; w * h * 4];
    let mut set = |x: usize, y: usize, c: [u8; 4]| {
        px[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&c)
    };
    for y in 0..24 {
        for x in 0..24 {
            let (dx, dy) = (x as f32 - 11.5, y as f32 - 11.5);
            if dx * dx + dy * dy <= 11.5 * 11.5 {
                set(x, y, [200, 60, 60, 255]);
            }
        }
    }
    for y in 0..32 {
        for x in 0..32 {
            let c = if (x / 4 + y / 4) % 2 == 0 {
                [60, 200, 90, 255]
            } else {
                [240, 230, 80, 255]
            };
            set(24 + x, y, c);
        }
    }
    for y in 0..24 {
        for x in 0..48 {
            set(
                56 + x,
                y,
                [40 + (x * 4) as u8, 70 + (y * 5) as u8, 150, 255],
            );
        }
    }
    for y in 0..16 {
        for x in 0..16 {
            set(x, 32 + y, [255, 140, 40, 255]);
            set(16 + x, 32 + y, [150, 150, 150, 255]);
        }
    }
    let mut image = Image::new(
        Extent3d {
            width: w as u32,
            height: h as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        px,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    image.sampler = bevy::image::ImageSampler::nearest();
    image
}

fn rig_json() -> String {
    let mut ids = IdGen::seeded(5);
    let root: BoneId = ids.mint();
    let skin: SkinId = ids.mint();
    let mut sk = Skeleton::new_2d("clip_blend", root, skin);
    let wob: BoneId = ids.mint();
    sk.bones.insert(
        wob,
        Bone::new_2d("wobble", Some(root), Transform2D::from_xy(14.0, 0.0), 8.0),
    );
    let mut add =
        |sk: &mut Skeleton, name: &str, bone: BoneId, x: f32, y: f32, edit: &dyn Fn(&mut Slot)| {
            let (slot, att): (SlotId, AttachmentId) = (ids.mint(), ids.mint());
            let asset: petunia_core::id::AssetId = ids.mint();
            let mut s = Slot::new(name, bone);
            s.default_attachment = Some(att);
            edit(&mut s);
            sk.slots.insert(slot, s);
            sk.layers.push(LayerNode::Layer(slot));
            let skin = sk.default_skin;
            sk.skins.get_mut(&skin).unwrap().attachments.insert(
                (slot, att),
                Attachment::Sprite {
                    asset,
                    region: Some([0, 0, 1, 1]),
                    pivot: GVec2::new(0.0, 0.0),
                    local_transform: Transform2D::from_xy(x, y),
                    import: None,
                },
            );
        };
    // Pivot (0, 0) is the image's top-left: attachment x/y place the top-left corner.
    add(&mut sk, "circle", wob, 0.0, 0.0, &|_| {});
    add(&mut sk, "stripes", wob, 6.0, -6.0, &|s| {
        s.clip_to_below = true
    });
    add(&mut sk, "backdrop", root, -44.0, 0.0, &|_| {});
    add(&mut sk, "add", root, -42.0, -2.0, &|s| {
        s.blend_mode = BlendMode::Additive
    });
    add(&mut sk, "mul", root, -25.0, -2.0, &|s| {
        s.blend_mode = BlendMode::Multiply
    });
    add(&mut sk, "screen", root, -8.0, -2.0, &|s| {
        s.blend_mode = BlendMode::Screen
    });
    // The blobs sit over the backdrop (multiply uses the grey one).
    let rig = compile_rig(&sk).unwrap();
    let skid = SkeletonId::from_u64(1);
    let mut wobble = AnimationClip::new("wobble", skid, Ticks(TICKS_PER_SECOND * 2), 60.0);
    wobble.tracks.insert(
        TrackTarget::BoneRotation(wob),
        Track::Scalar(vec![
            Keyframe::linear(Ticks(0), 0.0),
            Keyframe::linear(Ticks(TICKS_PER_SECOND), 0.5),
            Keyframe::linear(Ticks(TICKS_PER_SECOND * 2), 0.0),
        ]),
    );
    let clips = vec![compile_clip(&rig, &wobble).unwrap()];
    let regions = [
        REGIONS[0], REGIONS[1], REGIONS[2], REGIONS[3], REGIONS[4], REGIONS[3],
    ];
    let atlas = v2::Atlas {
        pages: vec![v2::AtlasPage {
            image_path: "memory".into(),
        }],
        regions: regions
            .iter()
            .map(|r| v2::AtlasRegion {
                page: 0,
                rect: *r,
                rotated: false,
                trim_offset: [0, 0],
                original_size: [r[2], r[3]],
            })
            .collect(),
    };
    v2::to_json(&v2::to_runtime_file(&rig, &clips, atlas, false))
}

fn main() {
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Petunia clip and blend".into(),
                resolution: (VIEW * SCALE).into(),
                ..default()
            }),
            ..default()
        }))
        .add_plugins((PetuniaPlugin, PetuniaRenderPlugin))
        .insert_resource(ClearColor(Color::srgb(0.08, 0.08, 0.1)))
        .add_systems(Startup, setup)
        .add_systems(Update, screenshot)
        .run();
}

fn setup(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut canvases: ResMut<Assets<CanvasMaterial>>,
    mut rigs: ResMut<Assets<PetuniaRig>>,
) {
    let view = PixelPerfect::new(VIEW, SCALE);
    spawn_pixel_perfect(
        &mut commands,
        &mut images,
        &mut meshes,
        &mut canvases,
        &view,
    );
    let mut rig = PetuniaRig::from_json(&rig_json()).expect("rig");
    rig.pages.push(images.add(page()));
    commands.spawn((
        PetuniaSkeleton::new(rigs.add(rig))
            .with_animation("wobble", true)
            .with_pixel_snap(true),
        Transform::from_xyz(0.0, 8.0, 0.0),
        view.layers(),
    ));
}

fn screenshot(
    mut commands: Commands,
    time: Res<Time>,
    mut taken: Local<Option<f32>>,
    mut exit: MessageWriter<AppExit>,
) {
    let Ok(path) = std::env::var("PETUNIA_SCREENSHOT") else {
        return;
    };
    match *taken {
        None if time.elapsed_secs() > 1.0 => {
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(path));
            *taken = Some(time.elapsed_secs());
        }
        Some(at) if time.elapsed_secs() > at + 1.0 => {
            exit.write(AppExit::Success);
        }
        _ => {}
    }
}
