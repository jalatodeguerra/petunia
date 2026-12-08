//! `petunia_paint`: brush engine, pixel tools, selections, colour and palette helpers for drawn
//! (tiled raster) cels. No GPU or UI dependencies.
//!
//! - [`StrokeSession`] / [`Canvas`]: copy-on-write edits over a `RasterImage` that finish into one
//!   `Command::SetTiles` (blank tiles are encoded as removals).
//! - [`BrushEngine`] samples strokes (spacing, pressure, falloff) into [`Dab`]s for any
//!   [`BrushTarget`]; [`RasterBrush`] paints pixels, and vertex weights can reuse the engine later.
//! - [`tools`]: pencil (with pixel-perfect mode), line, rectangle, ellipse, eraser, flood fill,
//!   colour picker, selection move/copy. A [`Selection`] on the canvas clips all of them.
//! - [`color`]: HSV/HSL, hex and per-user colour state. [`palette`]: palettes, quantization, swaps.
//! - [`flatten`]: tiles to a tight RGBA buffer and back.

pub mod brush;
pub mod color;
pub mod flatten;
pub mod palette;
pub mod selection;
pub mod session;
pub mod tools;

pub use brush::{BrushEngine, BrushParams, BrushTarget, Dab, Falloff, RasterBrush, StrokePoint};
pub use color::{
    ColorState, Hsl, Hsv, Rgba, format_hex, hsl_to_rgb, hsv_to_rgb, parse_hex, rgb_to_hsl,
    rgb_to_hsv,
};
pub use flatten::{FlatImage, content_bounds, flatten, from_rgba};
pub use palette::{
    ColorMapping, Palette, PaletteEntry, palette_mappings, quantize_image, quantize_rgba,
    swap_colors_image, swap_colors_rgba, swap_palette_image, swap_palette_rgba,
};
pub use selection::{PixelRect, Selection};
pub use session::{Canvas, StrokeSession, over, pixel_at};
pub use tools::{
    Connectivity, FillMode, FillOptions, Ink, PencilStroke, bresenham, draw_pixels, ellipse,
    ellipse_filled, ellipse_outline, flood_fill, line, move_selection, pick_color, pixel_perfect,
    rect_filled, rect_outline, rectangle,
};
