//! Stroke sessions: copy-on-write edits over a [`RasterImage`] that finish into one
//! `Command::SetTiles`.
//!
//! The session never mutates the base image. Tiles are copied into the session the first time a
//! tool touches them (and the original is remembered), so a stroke costs memory in proportion to
//! the tiles it changed. [`StrokeSession::finish`] drops tiles that ended up unchanged and
//! encodes fully transparent tiles as `None` (tile removal), so blank tiles cost nothing.
//! Applying the command to the `Document` (whose image is still the base) gives the usual
//! inverse for undo.

use std::collections::BTreeMap;

use glam::IVec2;
use petunia_core::doc::{Command, RasterImage, TILE_SIZE, TileCoord, TileData};
use petunia_core::id::ImageId;

use crate::color::Rgba;
use crate::selection::{PixelRect, Selection};

const TS: i32 = TILE_SIZE as i32;

/// Tile coordinate and in-tile byte offset of a cel pixel.
fn locate(x: i32, y: i32) -> (TileCoord, usize) {
    let c = TileCoord {
        x: x.div_euclid(TS),
        y: y.div_euclid(TS),
    };
    let lx = x.rem_euclid(TS) as usize;
    let ly = y.rem_euclid(TS) as usize;
    (c, (ly * TILE_SIZE as usize + lx) * 4)
}

/// Read one pixel of an image (transparent where there is no tile or the tile is malformed).
pub fn pixel_at(img: &RasterImage, x: i32, y: i32) -> Rgba {
    let (c, off) = locate(x, y);
    match img.tiles.get(&c) {
        Some(t) if t.is_valid() => [t.0[off], t.0[off + 1], t.0[off + 2], t.0[off + 3]],
        _ => [0; 4],
    }
}

/// Straight-alpha "over" in sRGB space: `src` (colour with its own alpha scaled by
/// `src_alpha_scale`, in `[0, 1]`) composited onto `dst`.
pub fn over(dst: Rgba, src: Rgba, src_alpha_scale: f32) -> Rgba {
    let sa = (src[3] as f32 / 255.0) * src_alpha_scale.clamp(0.0, 1.0);
    if sa <= 0.0 {
        return dst;
    }
    if dst[3] == 0 || sa >= 1.0 {
        return [src[0], src[1], src[2], (sa * 255.0).round() as u8];
    }
    let da = dst[3] as f32 / 255.0;
    let oa = sa + da * (1.0 - sa);
    let mut out = [0u8; 4];
    for i in 0..3 {
        let c = (src[i] as f32 * sa + dst[i] as f32 * da * (1.0 - sa)) / oa;
        out[i] = c.round().clamp(0.0, 255.0) as u8;
    }
    out[3] = (oa * 255.0).round() as u8;
    out
}

fn is_blank(t: &TileData) -> bool {
    t.0.chunks_exact(4).all(|p| p[3] == 0)
}

#[derive(Clone, Debug)]
struct Touched {
    before: Option<TileData>,
    after: TileData,
}

/// Records the tiles one stroke (or one tool operation) changes.
#[derive(Clone, Debug)]
pub struct StrokeSession {
    image: ImageId,
    touched: BTreeMap<TileCoord, Touched>,
}

impl StrokeSession {
    pub fn new(image: ImageId) -> Self {
        Self {
            image,
            touched: BTreeMap::new(),
        }
    }

    pub fn image(&self) -> ImageId {
        self.image
    }

    /// A drawing surface over `base`. Create a fresh one per input event; the session keeps the
    /// edits.
    pub fn canvas<'a>(&'a mut self, base: &'a RasterImage) -> Canvas<'a> {
        Canvas {
            base,
            session: self,
            mask: None,
        }
    }

    /// Coordinates of tiles touched so far (what a GPU preview must re-upload).
    pub fn dirty_tiles(&self) -> impl Iterator<Item = TileCoord> + '_ {
        self.touched.keys().copied()
    }

    /// The tile as it looks now: the session's copy if touched, else the base tile.
    pub fn tile<'a>(&'a self, base: &'a RasterImage, c: TileCoord) -> Option<&'a TileData> {
        match self.touched.get(&c) {
            Some(t) => Some(&t.after),
            None => base.tiles.get(&c),
        }
    }

    /// Original contents of every touched tile (`None` = the tile did not exist).
    pub fn before_tiles(&self) -> Vec<(TileCoord, Option<TileData>)> {
        self.touched
            .iter()
            .map(|(c, t)| (*c, t.before.clone()))
            .collect()
    }

    /// Tiles whose content actually changed, with their new contents (`None` = removed because
    /// fully transparent).
    pub fn after_tiles(&self) -> Vec<(TileCoord, Option<TileData>)> {
        self.touched
            .iter()
            .filter_map(|(c, t)| {
                let after = (!is_blank(&t.after)).then(|| {
                    // Transparent pixels are stored as all zero.
                    let mut a = t.after.clone();
                    for px in a.0.chunks_exact_mut(4) {
                        if px[3] == 0 {
                            px.fill(0);
                        }
                    }
                    a
                });
                (after != t.before).then_some((*c, after))
            })
            .collect()
    }

    /// The single `SetTiles` command for everything the session changed, or `None` if the net
    /// result is no change.
    pub fn finish(self) -> Option<Command> {
        let tiles = self.after_tiles();
        (!tiles.is_empty()).then_some(Command::SetTiles {
            image: self.image,
            tiles,
        })
    }

    fn tile_mut(&mut self, base: &RasterImage, c: TileCoord) -> &mut TileData {
        &mut self
            .touched
            .entry(c)
            .or_insert_with(|| {
                let before = base.tiles.get(&c).filter(|t| t.is_valid()).cloned();
                Touched {
                    after: before.clone().unwrap_or_else(TileData::transparent),
                    before,
                }
            })
            .after
    }
}

/// A drawing surface: reads see the session's edits, writes go to the session. An optional
/// selection mask clips every write.
pub struct Canvas<'a> {
    base: &'a RasterImage,
    session: &'a mut StrokeSession,
    mask: Option<&'a Selection>,
}

impl<'a> Canvas<'a> {
    /// Clip all masked writes to `mask`.
    pub fn with_mask(mut self, mask: &'a Selection) -> Self {
        self.mask = Some(mask);
        self
    }

    pub fn mask(&self) -> Option<&Selection> {
        self.mask
    }

    /// Extent (tile aligned, `x0, y0, x1, y1` with exclusive max) of every tile that exists in the
    /// base image or the session. `None` if there are none.
    pub fn content_extent(&self) -> Option<PixelRect> {
        let mut it = self
            .base
            .tiles
            .keys()
            .chain(self.session.touched.keys())
            .copied();
        let first = it.next()?;
        let (mut x0, mut y0, mut x1, mut y1) = (first.x, first.y, first.x, first.y);
        for c in it {
            x0 = x0.min(c.x);
            y0 = y0.min(c.y);
            x1 = x1.max(c.x);
            y1 = y1.max(c.y);
        }
        Some(PixelRect::new(
            x0.saturating_mul(TS),
            y0.saturating_mul(TS),
            ((x1 as i64 - x0 as i64 + 1) * TS as i64).min(u32::MAX as i64) as u32,
            ((y1 as i64 - y0 as i64 + 1) * TS as i64).min(u32::MAX as i64) as u32,
        ))
    }

    pub fn allows(&self, x: i32, y: i32) -> bool {
        self.mask.is_none_or(|m| m.contains(x, y))
    }

    /// Pixel as it is now (includes this session's edits).
    pub fn get(&self, x: i32, y: i32) -> Rgba {
        let (c, off) = locate(x, y);
        match self.session.touched.get(&c) {
            Some(t) => {
                let d = &t.after.0;
                [d[off], d[off + 1], d[off + 2], d[off + 3]]
            }
            None => pixel_at(self.base, x, y),
        }
    }

    /// Pixel of the unedited base image.
    pub fn base_pixel(&self, x: i32, y: i32) -> Rgba {
        pixel_at(self.base, x, y)
    }

    /// Replace a pixel, ignoring the mask.
    pub fn put_unmasked(&mut self, x: i32, y: i32, mut c: Rgba) {
        if c[3] == 0 {
            c = [0; 4];
        }
        if self.get(x, y) == c {
            return;
        }
        let (coord, off) = locate(x, y);
        let tile = self.session.tile_mut(self.base, coord);
        tile.0[off..off + 4].copy_from_slice(&c);
    }

    /// Composite over the existing pixel, ignoring the mask.
    pub fn blend_unmasked(&mut self, x: i32, y: i32, src: Rgba, scale: f32) {
        let dst = self.get(x, y);
        let out = over(dst, src, scale);
        self.put_unmasked(x, y, out);
    }

    /// Replace a pixel (clipped by the mask).
    pub fn put(&mut self, x: i32, y: i32, c: Rgba) {
        if self.allows(x, y) {
            self.put_unmasked(x, y, c);
        }
    }

    /// Composite `src` over the pixel (clipped by the mask).
    pub fn blend(&mut self, x: i32, y: i32, src: Rgba) {
        self.blend_scaled(x, y, src, 1.0);
    }

    /// Like [`Self::blend`] with the source alpha scaled by `scale` (a brush coverage).
    pub fn blend_scaled(&mut self, x: i32, y: i32, src: Rgba, scale: f32) {
        if self.allows(x, y) {
            self.blend_unmasked(x, y, src, scale);
        }
    }

    /// Make the pixel fully transparent (clipped by the mask).
    pub fn erase(&mut self, x: i32, y: i32) {
        self.put(x, y, [0; 4]);
    }

    /// Reduce the pixel's alpha by `amount` in `[0, 1]` (clipped by the mask).
    pub fn erase_amount(&mut self, x: i32, y: i32, amount: f32) {
        if !self.allows(x, y) {
            return;
        }
        let mut p = self.get(x, y);
        if p[3] == 0 {
            return;
        }
        let keep = 1.0 - amount.clamp(0.0, 1.0);
        p[3] = (p[3] as f32 * keep).round() as u8;
        self.put_unmasked(x, y, p);
    }

    /// Put the pixel back to its value in the base image (clipped by the mask).
    pub fn restore(&mut self, x: i32, y: i32) {
        let b = self.base_pixel(x, y);
        self.put(x, y, b);
    }

    pub fn get_ivec(&self, p: IVec2) -> Rgba {
        self.get(p.x, p.y)
    }
}
