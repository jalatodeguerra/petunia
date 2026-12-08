//! `petunia_bake`: pure CPU baking for Petunia (no GPU, no engine), so it runs on headless CI.
//!
//! - [`Scene`] compiles a skeleton and loads its pixels through an [`ImageSource`].
//! - [`render_clips`] evaluates clips and composites frames (pixel snapping, blend modes,
//!   union bounding box, optional fixed canvas and integer scale).
//! - [`pack_sheet`] builds a sprite sheet (grid or packed, trim, dedupe, padding, extrude) with an
//!   Aseprite/TexturePacker-style JSON atlas.
//! - [`encode_gif`] writes an animated GIF.
//! - [`export_runtime`] writes the `runtime_format::v1` JSON and its atlas PNG for the Godot runtime.
//!
//! - [`rotsprite`] rotates pixel art cleanly; with the `paint` feature, sheets can be palette-swapped.
//!
//! Output is deterministic: the same inputs give byte-identical PNG, GIF and JSON.

pub mod error;
pub mod gif_export;
pub mod image;
mod packer;
#[cfg(feature = "paint")]
pub mod palette_swap;
pub mod render;
pub mod rotsprite;
pub mod runtime_export;
pub mod scene;
pub mod sheet;
pub mod source;

pub use error::BakeError;
pub use gif_export::{GifOptions, encode_gif};
pub use image::{Image, Rect};
pub use render::{
    Canvas, RenderOptions, RenderedClip, RenderedFrame, Sampling, WorldRect, frame_boundaries,
    render_clip, render_clips, render_pose_at,
};
pub use rotsprite::{rotsprite, rotsprite_rgba, scale2x_rgba};
pub use runtime_export::{
    ExportFile, RuntimeExport, RuntimeExportOptions, RuntimeFormat, export_runtime,
};
pub use scene::{Region, Scene, SceneClip, region_sources};
pub use sheet::{Atlas, AtlasFrame, FrameTag, Layout, SheetOptions, SpriteSheet, pack_sheet};
pub use source::{DirImages, ImageSource, MemoryImages, raster_to_image};
