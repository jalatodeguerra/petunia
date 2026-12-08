//! Palettes, nearest-colour quantization and palette swaps. All functions are pure and work on
//! RGBA8 straight-alpha buffers or on a [`RasterImage`].

use petunia_core::doc::{RasterImage, TileData};
use serde::{Deserialize, Serialize};

use crate::color::Rgba;

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct PaletteEntry {
    pub color: Rgba,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// An ordered list of colours with optional names.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Palette {
    #[serde(default)]
    pub name: String,
    pub entries: Vec<PaletteEntry>,
}

impl Palette {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            entries: Vec::new(),
        }
    }

    pub fn from_colors(name: impl Into<String>, colors: &[Rgba]) -> Self {
        Self {
            name: name.into(),
            entries: colors
                .iter()
                .map(|c| PaletteEntry {
                    color: *c,
                    name: None,
                })
                .collect(),
        }
    }

    pub fn push(&mut self, color: Rgba, name: Option<String>) {
        self.entries.push(PaletteEntry { color, name });
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn color(&self, i: usize) -> Option<Rgba> {
        self.entries.get(i).map(|e| e.color)
    }

    pub fn index_of(&self, color: Rgba) -> Option<usize> {
        self.entries.iter().position(|e| e.color == color)
    }

    /// Index of the entry closest to `color` in RGB (a perceptually weighted distance), ignoring
    /// fully transparent entries. Ties go to the lowest index. `None` if there is no candidate.
    pub fn nearest_index(&self, color: Rgba) -> Option<usize> {
        let mut best: Option<(usize, u32)> = None;
        for (i, e) in self.entries.iter().enumerate() {
            if e.color[3] == 0 {
                continue;
            }
            let d = rgb_distance(e.color, color);
            if best.is_none_or(|(_, bd)| d < bd) {
                best = Some((i, d));
            }
        }
        best.map(|(i, _)| i)
    }

    /// The closest palette colour, with the alpha of `color` kept.
    pub fn nearest(&self, color: Rgba) -> Option<Rgba> {
        let i = self.nearest_index(color)?;
        let p = self.entries[i].color;
        Some([p[0], p[1], p[2], color[3]])
    }
}

/// Squared "redmean" distance, a cheap approximation of perceived colour difference.
fn rgb_distance(a: Rgba, b: Rgba) -> u32 {
    let rmean = (a[0] as i32 + b[0] as i32) / 2;
    let dr = a[0] as i32 - b[0] as i32;
    let dg = a[1] as i32 - b[1] as i32;
    let db = a[2] as i32 - b[2] as i32;
    (((512 + rmean) * dr * dr) >> 8) as u32
        + (4 * dg * dg) as u32
        + (((767 - rmean) * db * db) >> 8) as u32
}

fn map_buffer(rgba: &mut [u8], mut f: impl FnMut(Rgba) -> Rgba) {
    // Cache the last lookup: pixel art has long runs of one colour.
    let mut last: Option<(Rgba, Rgba)> = None;
    for px in rgba.chunks_exact_mut(4) {
        let c = [px[0], px[1], px[2], px[3]];
        let out = match last {
            Some((i, o)) if i == c => o,
            _ => {
                let o = f(c);
                last = Some((c, o));
                o
            }
        };
        px.copy_from_slice(&out);
    }
}

/// Snap every pixel to the nearest palette colour (alpha is kept; fully transparent pixels stay
/// transparent). An empty palette changes nothing.
pub fn quantize_rgba(rgba: &mut [u8], palette: &Palette) {
    map_buffer(rgba, |c| {
        if c[3] == 0 {
            return c;
        }
        palette.nearest(c).unwrap_or(c)
    });
}

/// One `from -> to` colour replacement.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ColorMapping {
    pub from: Rgba,
    pub to: Rgba,
}

/// Replace exact RGBA matches. Mappings apply simultaneously (a swap `A<->B` works); the first
/// matching mapping wins.
pub fn swap_colors_rgba(rgba: &mut [u8], mappings: &[ColorMapping]) {
    map_buffer(rgba, |c| {
        mappings.iter().find(|m| m.from == c).map_or(c, |m| m.to)
    });
}

/// Mappings that send entry `i` of `from` to entry `i` of `to` (up to the shorter palette).
pub fn palette_mappings(from: &Palette, to: &Palette) -> Vec<ColorMapping> {
    from.entries
        .iter()
        .zip(&to.entries)
        .filter(|(a, b)| a.color != b.color)
        .map(|(a, b)| ColorMapping {
            from: a.color,
            to: b.color,
        })
        .collect()
}

/// Palette swap: every pixel equal to entry `i` of `from` becomes entry `i` of `to`.
pub fn swap_palette_rgba(rgba: &mut [u8], from: &Palette, to: &Palette) {
    swap_colors_rgba(rgba, &palette_mappings(from, to));
}

fn map_image(img: &RasterImage, f: impl Fn(&mut [u8])) -> RasterImage {
    let mut out = RasterImage::default();
    for (c, t) in &img.tiles {
        if !t.is_valid() {
            continue;
        }
        let mut d = t.0.clone();
        f(&mut d);
        // Transparent pixels are stored as all zero; tiles with no visible pixel are dropped.
        let mut visible = false;
        for px in d.chunks_exact_mut(4) {
            if px[3] == 0 {
                px.fill(0);
            } else {
                visible = true;
            }
        }
        if visible {
            out.tiles.insert(*c, TileData(d));
        }
    }
    out
}

/// [`quantize_rgba`] over every tile.
pub fn quantize_image(img: &RasterImage, palette: &Palette) -> RasterImage {
    map_image(img, |d| quantize_rgba(d, palette))
}

/// [`swap_colors_rgba`] over every tile.
pub fn swap_colors_image(img: &RasterImage, mappings: &[ColorMapping]) -> RasterImage {
    map_image(img, |d| swap_colors_rgba(d, mappings))
}

/// [`swap_palette_rgba`] over every tile.
pub fn swap_palette_image(img: &RasterImage, from: &Palette, to: &Palette) -> RasterImage {
    let m = palette_mappings(from, to);
    map_image(img, |d| swap_colors_rgba(d, &m))
}
