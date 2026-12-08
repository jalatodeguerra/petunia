//! `petunia_bevy`: Bevy 0.20 runtime for Petunia exports (runtime JSON v1 and v2, and the binary format).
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
//! # Colour and blending
//!
//! `petunia_bake` composites in straight-alpha sRGB space (the W3C compositing formulas with
//! backdrop alpha). Fixed-function GPU blending works on premultiplied colour, so:
//!
//! - In the **pixel-perfect path** ([`pixel`]) the low-res target is a plain `Rgba8Unorm`
//!   texture and the slot shader writes sRGB-encoded colour (`SRGB_OUTPUT`, also set by Bevy for
//!   cameras with `CompositingSpace::Srgb`), so every blend composites in sRGB space like the
//!   baker. The canvas decodes it to linear light for the sRGB screen
//!   ([`pixel::CanvasMaterial`]). Normal, additive and screen match the baker's formulas exactly
//!   (including over a transparent or translucent backdrop) up to 8-bit rounding and, for
//!   additive, the baker's per-channel clamp before compositing versus the target's clamp after.
//! - **Multiply over a transparent or translucent backdrop** differs: the baker's result there
//!   is `a * src` over the uncovered part (`1 - backdrop alpha`), which needs the source colour
//!   twice (as `a * src` and as `1 - a + a * src`) and so cannot be expressed with one
//!   fixed-function blend state without dual-source blending. The runtime multiplies only the
//!   backdrop that exists (it leaves transparent pixels untouched); over an opaque backdrop it
//!   is exact.
//! - On the **main screen** (a linear camera on an sRGB surface, the default) blending happens
//!   in linear light, which is physically right but differs from the baker's sRGB-space result on
//!   semi-transparent pixels. Use the pixel-perfect path, or give the camera
//!   `CompositingSpace::Srgb`, for baker parity.
//!
//! [`shading`] mirrors the shader math on the CPU for tests.
//!
//! # Skins
//!
//! The export carries every skin (compiled, with the atlas regions of the skin images).
//! [`PetuniaSkeleton::set_skin`] / [`PetuniaSkeleton::set_skins`] layer them over the default
//! skin per instance (`CompiledRig::with_skins`); [`PetuniaSkeleton::effective_rig`] is the rig
//! as that instance shows it.
//!
//! # Hot reload
//!
//! When the asset is modified, each skeleton keeps its tracks, playheads, weights, masks and
//! skins: clips, masks and skins are matched by the stable IDs of the file's `ids` table when
//! both versions have one (a renamed clip still maps), by name otherwise
//! ([`PetuniaSkeleton::reload`]). Tracks whose clip is gone are dropped.

pub mod asset;
pub mod clip;
pub mod conformance;
pub mod draw;
#[cfg(feature = "render")]
pub mod pixel;
#[cfg(feature = "render")]
pub mod render;
#[cfg(feature = "render")]
pub mod shading;
pub mod skeleton;

use bevy::prelude::*;

pub use asset::{Atlas, PetuniaLoadError, PetuniaRig, PetuniaRigLoader, Region};
#[cfg(feature = "render")]
pub use render::{ClipMaskScale, PetuniaMaterial, PetuniaRenderPlugin};
pub use skeleton::{
    AnimEvent, MixMode, PetuniaAnimationEvent, PetuniaAnimationFinished, PetuniaSkeleton,
    ReloadReport, StepOutput, Track, TrackFinished,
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
