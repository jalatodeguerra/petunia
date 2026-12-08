//! Conversions between tiled [`RasterImage`]s and tight RGBA buffers.

use glam::IVec2;
use petunia_core::doc::{RasterImage, TILE_SIZE, TileCoord, TileData};

use crate::session::pixel_at;

/// A tight RGBA8 straight-alpha buffer. `offset` is the cel pixel of its top-left corner.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FlatImage {
    pub width: u32,
    pub height: u32,
    pub offset: IVec2,
    pub rgba: Vec<u8>,
}

/// Smallest rectangle `(min, max)` (inclusive) holding every pixel with alpha > 0.
pub fn content_bounds(img: &RasterImage) -> Option<(IVec2, IVec2)> {
    let ts = TILE_SIZE as i32;
    let mut min = IVec2::MAX;
    let mut max = IVec2::MIN;
    for (c, t) in &img.tiles {
        if !t.is_valid() {
            continue;
        }
        for (i, px) in t.0.chunks_exact(4).enumerate() {
            if px[3] != 0 {
                let p = IVec2::new(
                    c.x * ts + (i % TILE_SIZE as usize) as i32,
                    c.y * ts + (i / TILE_SIZE as usize) as i32,
                );
                min = min.min(p);
                max = max.max(p);
            }
        }
    }
    (min.x <= max.x).then_some((min, max))
}

/// Longest side of the box [`flatten`] will allocate.
pub const MAX_FLATTEN_SIDE: i64 = 16384;

/// Flatten to the bounding box of the non-transparent pixels. `None` if the image is empty or
/// the box is longer than [`MAX_FLATTEN_SIDE`] on a side.
pub fn flatten(img: &RasterImage) -> Option<FlatImage> {
    let (min, max) = content_bounds(img)?;
    let w = max.x as i64 - min.x as i64 + 1;
    let h = max.y as i64 - min.y as i64 + 1;
    if w > MAX_FLATTEN_SIDE || h > MAX_FLATTEN_SIDE {
        return None;
    }
    let (width, height) = (w as u32, h as u32);
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for y in min.y..=max.y {
        for x in min.x..=max.x {
            rgba.extend_from_slice(&pixel_at(img, x, y));
        }
    }
    Some(FlatImage {
        width,
        height,
        offset: min,
        rgba,
    })
}

/// Build a tiled image from an RGBA buffer placed at `offset`. Fully transparent tiles are
/// omitted. Returns `None` if the buffer length does not match `width * height * 4`.
pub fn from_rgba(width: u32, height: u32, rgba: &[u8], offset: IVec2) -> Option<RasterImage> {
    if rgba.len() != width as usize * height as usize * 4 {
        return None;
    }
    let ts = TILE_SIZE as i32;
    let mut img = RasterImage::default();
    for y in 0..height as i32 {
        for x in 0..width as i32 {
            let s = (y as usize * width as usize + x as usize) * 4;
            let px = &rgba[s..s + 4];
            if px[3] == 0 {
                continue;
            }
            let (cx, cy) = (offset.x + x, offset.y + y);
            let coord = TileCoord {
                x: cx.div_euclid(ts),
                y: cy.div_euclid(ts),
            };
            let tile = img.tiles.entry(coord).or_insert_with(TileData::transparent);
            let o =
                (cy.rem_euclid(ts) as usize * TILE_SIZE as usize + cx.rem_euclid(ts) as usize) * 4;
            tile.0[o..o + 4].copy_from_slice(px);
        }
    }
    Some(img)
}

impl FlatImage {
    pub fn to_raster(&self) -> RasterImage {
        from_rgba(self.width, self.height, &self.rgba, self.offset).unwrap_or_default()
    }
}
