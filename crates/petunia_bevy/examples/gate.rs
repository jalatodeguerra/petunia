//! The P2 gate demo in Bevy: a mesh-deformed character with two swappable outfits, plays the
//! same `gate.json` export as the Godot scene (`examples/godot-demo/gate.tscn`), pixel-perfect:
//! the skeleton renders to a 160x90 target at 1x and the target is upscaled 8x nearest-neighbour.
//!
//! ```text
//! cargo run -p petunia_bevy --example gate --features windowed
//! ```
//!
//! Keys: `1` / `2` casual / armor outfit, `Space` walk / idle, `F` flip, `H` hitbox outline.
//! `footstep` events are logged.
//!
//! Set `PETUNIA_SCREENSHOT=out.png` to save the window after a second and exit (handy under
//! `xvfb-run` with a software Vulkan driver). `PETUNIA_SKIN=armor`, `PETUNIA_ANIM=idle` and
//! `PETUNIA_HITBOX=1` choose the starting state, `PETUNIA_SHOT_AT=2.5` the capture time.

use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use petunia_bevy::pixel::{CanvasMaterial, PixelPerfect, spawn_pixel_perfect};
use petunia_bevy::{
    PetuniaAnimationEvent, PetuniaPlugin, PetuniaRenderPlugin, PetuniaRig, PetuniaSkeleton,
};

const VIEW: UVec2 = UVec2::new(160, 90);
const SCALE: u32 = 8;
/// Pixels per second that match the walk cycle's stride (7 px of foot travel per 0.4 s), so the
/// planted foot does not slide.
const WALK_SPEED: f32 = 17.5;
const GROUND_Y: f32 = -26.0;

#[derive(Component)]
struct Pip {
    x: f32,
    dir: f32,
    walking: bool,
    show_hitbox: bool,
}

/// One edge of the hitbox outline (4 edges of the `body` box).
#[derive(Component)]
struct HitboxEdge(usize);

fn main() {
    // The export lives next to the Godot demo.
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
                        title: "Petunia gate".into(),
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
        .add_systems(
            Update,
            (walk, controls, hitbox_outline, log_events, screenshot),
        )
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
    // Ground.
    let ground_h = VIEW.y as f32 / 2.0 + GROUND_Y;
    commands.spawn((
        Sprite::from_color(
            Color::srgb(0.25, 0.4, 0.3),
            Vec2::new(VIEW.x as f32, ground_h),
        ),
        Transform::from_xyz(0.0, GROUND_Y - ground_h / 2.0, -10.0),
        view.layers(),
    ));
    let rig: Handle<PetuniaRig> = assets.load("gate.json");
    let anim = std::env::var("PETUNIA_ANIM").unwrap_or_else(|_| "walk".into());
    let skin = std::env::var("PETUNIA_SKIN").unwrap_or_else(|_| "casual".into());
    let mut skeleton = PetuniaSkeleton::new(rig)
        .with_animation(&anim, true)
        .with_pixel_snap(true);
    skeleton.set_skin(&skin);
    let x = -40.0;
    commands.spawn((
        Pip {
            x,
            dir: 1.0,
            walking: anim == "walk",
            show_hitbox: std::env::var("PETUNIA_HITBOX").is_ok_and(|v| v == "1"),
        },
        skeleton,
        Transform::from_xyz(x, GROUND_Y, 0.0),
        view.layers(),
    ));
    for i in 0..4 {
        commands.spawn((
            HitboxEdge(i),
            Sprite::from_color(Color::srgb(1.0, 0.3, 0.3), Vec2::ONE),
            Transform::from_xyz(0.0, 0.0, 50.0),
            Visibility::Hidden,
            view.layers(),
        ));
    }
}

/// Walk back and forth, turning at the edges. The entity sits on whole pixels.
fn walk(time: Res<Time>, mut pips: Query<(&mut Pip, &mut Transform, &mut PetuniaSkeleton)>) {
    for (mut pip, mut tf, mut sk) in &mut pips {
        if pip.walking {
            let half = VIEW.x as f32 / 2.0 - 24.0;
            pip.x += pip.dir * WALK_SPEED * time.delta_secs();
            if pip.x.abs() > half {
                pip.dir = -pip.dir;
                pip.x = pip.x.clamp(-half, half);
            }
        }
        tf.translation.x = pip.x.round();
        sk.flip_x = pip.dir < 0.0;
    }
}

fn controls(keys: Res<ButtonInput<KeyCode>>, mut pips: Query<(&mut Pip, &mut PetuniaSkeleton)>) {
    for (mut pip, mut sk) in &mut pips {
        if keys.just_pressed(KeyCode::Digit1) {
            sk.set_skin("casual");
        }
        if keys.just_pressed(KeyCode::Digit2) {
            sk.set_skin("armor");
        }
        if keys.just_pressed(KeyCode::Space) {
            pip.walking = !pip.walking;
            sk.play(if pip.walking { "walk" } else { "idle" }, 0, true);
        }
        if keys.just_pressed(KeyCode::KeyF) {
            pip.dir = -pip.dir;
        }
        if keys.just_pressed(KeyCode::KeyH) {
            pip.show_hitbox = !pip.show_hitbox;
        }
    }
}

/// Outline the `body` hitbox (carried into world space by the entity) with four 1 px edges.
fn hitbox_outline(
    rigs: Res<Assets<PetuniaRig>>,
    pips: Query<(&Pip, &PetuniaSkeleton, &GlobalTransform)>,
    mut edges: Query<(&HitboxEdge, &mut Transform, &mut Sprite, &mut Visibility)>,
) {
    let Ok((pip, sk, global)) = pips.single() else {
        return;
    };
    let poly = rigs
        .get(&sk.rig)
        .filter(|_| pip.show_hitbox)
        .and_then(|rig| sk.hitbox_polygon_world(rig, "body", global));
    for (edge, mut tf, mut sprite, mut vis) in &mut edges {
        let Some(poly) = poly.as_ref().filter(|p| p.len() > edge.0) else {
            *vis = Visibility::Hidden;
            continue;
        };
        let (a, b) = (poly[edge.0], poly[(edge.0 + 1) % poly.len()]);
        let (a, b) = (Vec2::new(a.x, a.y), Vec2::new(b.x, b.y));
        let d = b - a;
        sprite.custom_size = Some(Vec2::new(d.length().max(1.0), 1.0));
        *tf = Transform::from_translation(((a + b) / 2.0).extend(50.0))
            .with_rotation(Quat::from_rotation_z(d.y.atan2(d.x)));
        *vis = Visibility::Inherited;
    }
}

fn log_events(mut events: MessageReader<PetuniaAnimationEvent>) {
    for e in events.read() {
        info!(
            "event {:?} int={} float={:.2} string={:?} ({})",
            e.event.name, e.event.int, e.event.float, e.event.string, e.event.clip
        );
    }
}

/// `PETUNIA_SCREENSHOT=path`: capture the window after a while, then exit.
fn screenshot(
    mut commands: Commands,
    time: Res<Time>,
    mut taken: Local<Option<f32>>,
    mut exit: MessageWriter<AppExit>,
) {
    let Ok(path) = std::env::var("PETUNIA_SCREENSHOT") else {
        return;
    };
    let at: f32 = std::env::var("PETUNIA_SHOT_AT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1.0);
    match *taken {
        None if time.elapsed_secs() > at => {
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(path));
            *taken = Some(time.elapsed_secs());
        }
        Some(t) if time.elapsed_secs() > t + 1.0 => {
            exit.write(AppExit::Success);
        }
        _ => {}
    }
}
