//! `petunia_bevy`: Bevy 0.20 runtime for Petunia exports (runtime JSON v1 and v2).
//!
//! ```no_run
//! use bevy::prelude::*;
//! use petunia_bevy::*;
//!
//! fn main() {
//!     App::new()
//!         .add_plugins((DefaultPlugins, PetuniaPlugin, PetuniaRenderPlugin))
//!         .add_systems(Startup, |mut commands: Commands, assets: Res<AssetServer>| {
//!             commands.spawn(Camera2d);
//!             commands.spawn(
//!                 PetuniaSkeleton::new(assets.load("hero.json")).with_animation("walk", true),
//!             );
//!         })
//!         .run();
//! }
//! ```
//!
//! # Layers
//!
//! - [`PetuniaPlugin`]: the [`PetuniaRig`] asset and loader, [`PetuniaSkeleton`] playback (mix
//!   tracks, speed, flip), animation messages. No rendering, runs headless.
//! - [`PetuniaRenderPlugin`] (`render` feature, on by default): one dynamic `Mesh2d` per slot
//!   with [`PetuniaMaterial`] (blend modes, tint, clip masks); draw order is the z of the slot
//!   entities.
//! - [`pixel`]: a 1x low-res render target upscaled by an integer factor.
//! - [`conformance`]: golden-pose comparison on adapter output.
//!
//! # Conventions
//!
//! Bevy uses identity axes (`Target::Bevy`): core's Y-up world space is Bevy's 2D world space,
//! one art pixel is one world unit (`pixels_per_unit` is not applied), and a skeleton's poses are
//! in the space of its entity. Core's `glam` (0.34) and Bevy's (0.33) are different crates, so
//! vectors cross the boundary as plain components; the public API on the Bevy side uses Bevy's
//! types.
//!
//! # Pixel snapping
//!
//! With [`PetuniaSkeleton::pixel_snap`], each attachment's skeleton-space world origin is rounded
//! half-up to a whole pixel when its mesh is built (bones are never snapped; a skinned mesh moves
//! as a whole by the same offset). Same rule, same code shape as the other runtimes. Keep the
//! skeleton entity on whole pixels, unscaled, so the snap lines up with the pixel grid.
//!
//! # Clipping
//!
//! A clipping slot (`clip_to_below`) is drawn only where its base slot drew. Each frame the base
//! (sprite, cel or skinned mesh) is rasterised on the CPU into a single-channel coverage mask
//! (one texel per art pixel, pixel centres, half-open texels, times the base's alpha, like
//! `petunia_bake`). The clipping slots sample that mask by skeleton-space position in their
//! fragment shader. This avoids a render target per clip group and works with any base geometry.
//!
//! # Skins
//!
//! The runtime format carries only the default skin. [`PetuniaRig::add_skin`] registers
//! alternative atlas pages with the same layout; [`PetuniaSkeleton::set_skin`] picks one.

pub mod asset;
pub mod clip;
pub mod conformance;
pub mod draw;
#[cfg(feature = "render")]
pub mod pixel;
#[cfg(feature = "render")]
pub mod render;
pub mod skeleton;

use bevy::prelude::*;

pub use asset::{Atlas, PetuniaLoadError, PetuniaRig, PetuniaRigLoader, Region};
#[cfg(feature = "render")]
pub use render::{ClipMaskScale, PetuniaMaterial, PetuniaRenderPlugin};
pub use skeleton::{
    AnimEvent, MixMode, PetuniaAnimationEvent, PetuniaAnimationFinished, PetuniaSkeleton,
    StepOutput, Track, TrackFinished,
};

/// System sets of the plugin, for ordering your own systems.
#[derive(SystemSet, Clone, PartialEq, Eq, Hash, Debug)]
pub enum PetuniaSystems {
    /// Tracks advance and poses evaluate (`Update`).
    Animate,
    /// Meshes, materials and masks are rebuilt from the pose (`PostUpdate`, render feature).
    Render,
}

/// Asset loader, playback and events. Needs `AssetPlugin` and the time plugin; draws nothing
/// (add `PetuniaRenderPlugin` for that), so it runs headless.
pub struct PetuniaPlugin;

impl Plugin for PetuniaPlugin {
    fn build(&self, app: &mut App) {
        app.init_asset::<PetuniaRig>()
            .init_asset_loader::<PetuniaRigLoader>()
            .add_message::<PetuniaAnimationEvent>()
            .add_message::<PetuniaAnimationFinished>()
            .add_systems(
                Update,
                skeleton::animate_skeletons.in_set(PetuniaSystems::Animate),
            );
    }
}
