//! Plays the demo hero's walk, pixel-perfect: the skeleton renders to a 160x90 target at 1x and
//! the target is upscaled 6x nearest-neighbour.
//!
//! ```text
//! cargo run -p petunia_bevy --example hero --features windowed
//! ```
//!
//! Space toggles walk and idle, F toggles pixel snapping; `footstep` events are logged.
//!
//! Set `PETUNIA_SCREENSHOT=out.png` to save the window after a second and exit (handy under
//! `xvfb-run` with a software Vulkan driver).

use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use petunia_bevy::pixel::{CanvasMaterial, PixelPerfect, spawn_pixel_perfect};
use petunia_bevy::{
    PetuniaAnimationEvent, PetuniaPlugin, PetuniaRenderPlugin, PetuniaRig, PetuniaSkeleton,
};

const VIEW: UVec2 = UVec2::new(160, 90);
const SCALE: u32 = 6;

#[derive(Component)]
struct Hero {
    dir: f32,
    walking: bool,
}

fn main() {
    // The demo export lives next to the Godot demo.
    let assets = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/godot-demo/assets"
    );
    App::new()
        .add_plugins(
            DefaultPlugins
                .set(AssetPlugin {
                    file_path: assets.into(),
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "Petunia hero".into(),
                        resolution: (VIEW * SCALE).into(),
                        ..default()
                    }),
                    ..default()
                })
                .set(ImagePlugin::default_nearest()),
        )
        .add_plugins((PetuniaPlugin, PetuniaRenderPlugin))
        .insert_resource(ClearColor(Color::srgb(0.12, 0.13, 0.18)))
        .add_systems(Startup, setup)
        .add_systems(Update, (walk, controls, log_events, screenshot))
        .run();
}

fn setup(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut canvases: ResMut<Assets<CanvasMaterial>>,
    assets: Res<AssetServer>,
) {
    let view = PixelPerfect::new(VIEW, SCALE);
    spawn_pixel_perfect(
        &mut commands,
        &mut images,
        &mut meshes,
        &mut canvases,
        &view,
    );
    let rig: Handle<PetuniaRig> = assets.load("hero.json");
    commands.spawn((
        Hero {
            dir: 1.0,
            walking: true,
        },
        PetuniaSkeleton::new(rig)
            .with_animation("walk", true)
            .with_pixel_snap(true),
        Transform::from_xyz(0.0, -20.0, 0.0),
        view.layers(),
    ));
}

/// Walk back and forth, turning at the edges. Positions stay on whole pixels.
fn walk(time: Res<Time>, mut heroes: Query<(&mut Hero, &mut Transform, &mut PetuniaSkeleton)>) {
    for (mut hero, mut tf, mut sk) in &mut heroes {
        if !hero.walking {
            continue;
        }
        let half = VIEW.x as f32 / 2.0 - 12.0;
        let x = tf.translation.x + hero.dir * 24.0 * time.delta_secs();
        if x.abs() > half {
            hero.dir = -hero.dir;
        }
        // Keep the entity itself on a whole pixel so the per-attachment snap lines up.
        tf.translation.x = x.clamp(-half, half).round();
        sk.flip_x = hero.dir < 0.0;
    }
}

fn controls(keys: Res<ButtonInput<KeyCode>>, mut heroes: Query<(&mut Hero, &mut PetuniaSkeleton)>) {
    for (mut hero, mut sk) in &mut heroes {
        if keys.just_pressed(KeyCode::Space) {
            hero.walking = !hero.walking;
            sk.play(if hero.walking { "walk" } else { "idle" }, 0, true);
        }
        if keys.just_pressed(KeyCode::KeyF) {
            sk.pixel_snap = !sk.pixel_snap;
            info!("pixel snap: {}", sk.pixel_snap);
        }
    }
}

fn log_events(mut events: MessageReader<PetuniaAnimationEvent>) {
    for e in events.read() {
        info!(
            "event {:?} from {:?} ({})",
            e.event.name, e.entity, e.event.clip
        );
    }
}

/// `PETUNIA_SCREENSHOT=path`: capture the window after a second of animation, then exit.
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
