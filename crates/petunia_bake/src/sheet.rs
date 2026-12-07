//! Sprite sheets: grid or packed layout, trimming, duplicate-frame dedupe, PNG + JSON atlas.
//!
//! The JSON follows the Aseprite / TexturePacker shapes. `frames` is either a hash keyed by
//! frame name (`"hero_walk 0"`) in sheet order, or an array of objects with `filename`. Each frame
//! has `frame` (rect in the sheet), `rotated` (always false), `trimmed`, `spriteSourceSize`
//! (where the trimmed rect sits in the untrimmed frame), `sourceSize`, `duration` in
//! milliseconds and a normalised `pivot` (the world origin inside the source frame, so a game
//! can place the sprite on its entity's origin). `meta.frameTags` has one tag per clip with
//! global `from`/`to` frame indices.

use std::collections::BTreeMap;

use serde::Serialize;
use serde::ser::{Serialize as SerTrait, SerializeMap, Serializer};

use crate::error::BakeError;
use crate::image::{Image, Rect};
use crate::packer::{Placement, pack_single_page};
use crate::render::{RenderedClip, cumulative_durations};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Layout {
    /// Equal cells. `columns` wins over `rows`; with neither the grid is near square.
    /// Frames are never trimmed in a grid.
    Grid {
        columns: Option<u32>,
        rows: Option<u32>,
    },
    /// Shelf packing of (optionally trimmed) frames, trying several sheet widths.
    Packed,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SheetOptions {
    pub layout: Layout,
    /// Transparent gap between frames.
    pub padding: u32,
    /// Transparent border around the whole sheet.
    pub border: u32,
    /// Replicate each frame's edge pixels this many pixels outwards (stops texture bleeding).
    pub extrude: u32,
    /// Cut transparent borders off frames (`Packed` only).
    pub trim: bool,
    /// Let identical frames share one rectangle in the sheet.
    pub dedupe: bool,
    pub power_of_two: bool,
    /// Largest allowed sheet side; `None` for no limit.
    pub max_size: Option<u32>,
    /// File name written into `meta.image`.
    pub image_name: String,
}

impl Default for SheetOptions {
    fn default() -> Self {
        Self {
            layout: Layout::Packed,
            padding: 1,
            border: 0,
            extrude: 0,
            trim: true,
            dedupe: true,
            power_of_two: false,
            max_size: None,
            image_name: "sheet.png".into(),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct AtlasFrame {
    /// `"<clip> <index>"`.
    pub name: String,
    pub clip: String,
    pub index_in_clip: u32,
    /// Rectangle in the sheet (shared between deduplicated frames).
    pub rect: Rect,
    pub trimmed: bool,
    /// Where `rect` sits inside the untrimmed frame.
    pub sprite_source: Rect,
    pub source_size: (u32, u32),
    pub duration_ms: u32,
    /// World origin inside the source frame, as a fraction of its size.
    pub pivot: (f64, f64),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FrameTag {
    pub name: String,
    pub from: u32,
    pub to: u32,
    pub looping: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Atlas {
    pub image_name: String,
    pub size: (u32, u32),
    pub frames: Vec<AtlasFrame>,
    pub tags: Vec<FrameTag>,
}

pub struct SpriteSheet {
    pub image: Image,
    pub atlas: Atlas,
}

// ------------------------------------------------------------------ JSON

#[derive(Serialize)]
struct JRect {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}
#[derive(Serialize)]
struct JSize {
    w: u32,
    h: u32,
}
#[derive(Serialize)]
struct JPivot {
    x: f64,
    y: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JFrame<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    filename: Option<&'a str>,
    frame: JRect,
    rotated: bool,
    trimmed: bool,
    sprite_source_size: JRect,
    source_size: JSize,
    duration: u32,
    pivot: JPivot,
}

#[derive(Serialize)]
struct JTag<'a> {
    name: &'a str,
    from: u32,
    to: u32,
    direction: &'static str,
    #[serde(rename = "loop")]
    looping: bool,
}

#[derive(Serialize)]
struct JMeta<'a> {
    app: &'static str,
    version: &'static str,
    image: &'a str,
    format: &'static str,
    size: JSize,
    scale: &'static str,
    #[serde(rename = "frameTags")]
    frame_tags: Vec<JTag<'a>>,
}

/// A JSON object whose keys keep their order.
struct OrderedMap<'a>(Vec<(&'a str, JFrame<'a>)>);
impl SerTrait for OrderedMap<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in &self.0 {
            m.serialize_entry(k, v)?;
        }
        m.end()
    }
}

#[derive(Serialize)]
struct JHash<'a> {
    frames: OrderedMap<'a>,
    meta: JMeta<'a>,
}
#[derive(Serialize)]
struct JArray<'a> {
    frames: Vec<JFrame<'a>>,
    meta: JMeta<'a>,
}

fn jrect(r: Rect) -> JRect {
    JRect {
        x: r.x.max(0) as u32,
        y: r.y.max(0) as u32,
        w: r.w,
        h: r.h,
    }
}

impl Atlas {
    fn jframe<'a>(&'a self, f: &'a AtlasFrame, with_name: bool) -> JFrame<'a> {
        JFrame {
            filename: with_name.then_some(f.name.as_str()),
            frame: jrect(f.rect),
            rotated: false,
            trimmed: f.trimmed,
            sprite_source_size: jrect(f.sprite_source),
            source_size: JSize {
                w: f.source_size.0,
                h: f.source_size.1,
            },
            duration: f.duration_ms,
            pivot: JPivot {
                x: f.pivot.0,
                y: f.pivot.1,
            },
        }
    }

    fn jmeta(&self) -> JMeta<'_> {
        JMeta {
            app: "petunia_bake",
            version: env!("CARGO_PKG_VERSION"),
            image: &self.image_name,
            format: "RGBA8888",
            size: JSize {
                w: self.size.0,
                h: self.size.1,
            },
            scale: "1",
            frame_tags: self
                .tags
                .iter()
                .map(|t| JTag {
                    name: &t.name,
                    from: t.from,
                    to: t.to,
                    direction: "forward",
                    looping: t.looping,
                })
                .collect(),
        }
    }

    /// Aseprite "hash" shape: `frames` is an object keyed by frame name, in sheet order.
    pub fn to_json_hash(&self) -> String {
        let j = JHash {
            frames: OrderedMap(
                self.frames
                    .iter()
                    .map(|f| (f.name.as_str(), self.jframe(f, false)))
                    .collect(),
            ),
            meta: self.jmeta(),
        };
        serde_json::to_string_pretty(&j).expect("atlas serializes")
    }

    /// Aseprite / TexturePacker "array" shape: `frames` is an array with `filename`.
    pub fn to_json_array(&self) -> String {
        let j = JArray {
            frames: self.frames.iter().map(|f| self.jframe(f, true)).collect(),
            meta: self.jmeta(),
        };
        serde_json::to_string_pretty(&j).expect("atlas serializes")
    }
}

// ------------------------------------------------------------------ packing

/// Copy `src` into `dst` at `(x, y)` and replicate its edge pixels `extrude` pixels outwards.
pub(crate) fn blit_extruded(dst: &mut Image, src: &Image, x: u32, y: u32, extrude: u32) {
    let e = extrude as i32;
    for dy in -e..src.height as i32 + e {
        for dx in -e..src.width as i32 + e {
            let sx = dx.clamp(0, src.width as i32 - 1) as u32;
            let sy = dy.clamp(0, src.height as i32 - 1) as u32;
            let (ox, oy) = (x as i32 + dx, y as i32 + dy);
            if ox >= 0 && oy >= 0 && (ox as u32) < dst.width && (oy as u32) < dst.height {
                dst.set_pixel(ox as u32, oy as u32, src.pixel(sx, sy));
            }
        }
    }
}

fn fnv(data: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// For every image, the index (into the returned unique list) of its first identical twin when
/// `dedupe` is set, plus the unique images' indices in input order.
pub(crate) fn dedupe_images(images: &[Image], dedupe: bool) -> (Vec<usize>, Vec<usize>) {
    let mut map: BTreeMap<(u32, u32, u64), Vec<usize>> = BTreeMap::new();
    let mut unique_of = Vec::with_capacity(images.len());
    let mut uniques: Vec<usize> = Vec::new();
    for (i, img) in images.iter().enumerate() {
        let key = (img.width, img.height, fnv(&img.data));
        let found = if dedupe {
            map.get(&key)
                .and_then(|c| c.iter().copied().find(|&k| images[uniques[k]] == *img))
        } else {
            None
        };
        match found {
            Some(k) => unique_of.push(k),
            None => {
                if dedupe {
                    map.entry(key).or_default().push(uniques.len());
                }
                uniques.push(i);
                unique_of.push(uniques.len() - 1);
            }
        }
    }
    (unique_of, uniques)
}

struct Entry {
    index: usize,
    /// Pixels to store (trimmed when asked).
    image: Image,
    sprite_source: Rect,
    trimmed: bool,
}

/// Pack the frames of `clips` into one sheet. Frames keep clip order, then frame order.
pub fn pack_sheet(clips: &[RenderedClip], opts: &SheetOptions) -> Result<SpriteSheet, BakeError> {
    if clips.iter().all(|c| c.frames.is_empty()) {
        return Err(BakeError::Invalid("no frames to pack".into()));
    }
    let grid = matches!(opts.layout, Layout::Grid { .. });
    let mut entries: Vec<Entry> = Vec::new();
    for clip in clips {
        for (i, f) in clip.frames.iter().enumerate() {
            let full = Rect::new(0, 0, f.image.width, f.image.height);
            let (image, rect, trimmed) = if opts.trim && !grid {
                match f.image.content_bounds() {
                    Some(r) => (f.image.crop(r), r, r != full),
                    None => (Image::new(1, 1), Rect::new(0, 0, 1, 1), true),
                }
            } else {
                (f.image.clone(), full, false)
            };
            entries.push(Entry {
                index: i,
                image,
                sprite_source: rect,
                trimmed,
            });
        }
    }
    let images: Vec<Image> = entries.iter().map(|e| e.image.clone()).collect();
    let (unique_of, uniques) = dedupe_images(&images, opts.dedupe);
    let e = opts.extrude;
    let pad = opts.padding;

    // Positions of unique images (top-left of the stored pixels, sheet coordinates).
    let (pos, (sw, sh)): (Vec<(u32, u32)>, (u32, u32)) = match opts.layout {
        Layout::Grid { columns, rows } => {
            let n = uniques.len() as u32;
            let cols = match (columns, rows) {
                (Some(c), _) if c > 0 => c.min(n),
                (None, Some(r)) if r > 0 => n.div_ceil(r),
                _ => ((n as f64).sqrt().ceil() as u32).max(1),
            };
            let nrows = n.div_ceil(cols);
            let cw = uniques.iter().map(|&u| images[u].width).max().unwrap_or(1) + 2 * e;
            let ch = uniques.iter().map(|&u| images[u].height).max().unwrap_or(1) + 2 * e;
            let w = 2 * opts.border + cols * cw + (cols - 1) * pad;
            let h = 2 * opts.border + nrows * ch + (nrows - 1) * pad;
            let round = |v: u32| {
                if opts.power_of_two {
                    v.next_power_of_two()
                } else {
                    v
                }
            };
            let pos = (0..n)
                .map(|i| {
                    (
                        opts.border + (i % cols) * (cw + pad) + e,
                        opts.border + (i / cols) * (ch + pad) + e,
                    )
                })
                .collect();
            (pos, (round(w), round(h)))
        }
        Layout::Packed => {
            let sizes: Vec<(u32, u32)> = uniques
                .iter()
                .map(|&u| {
                    (
                        images[u].width + 2 * e + pad,
                        images[u].height + 2 * e + pad,
                    )
                })
                .collect();
            let (pl, dims) =
                pack_single_page(&sizes, pad, opts.border, opts.power_of_two, opts.max_size)
                    .ok_or_else(|| {
                        BakeError::TooLarge(format!(
                            "frames do not fit a {0}x{0} sheet",
                            opts.max_size.unwrap_or(0)
                        ))
                    })?;
            let pos = pl
                .iter()
                .map(|Placement { x, y, .. }| (opts.border + x + e, opts.border + y + e))
                .collect();
            (pos, dims)
        }
    };
    if let Some(m) = opts.max_size {
        if sw > m || sh > m {
            return Err(BakeError::TooLarge(format!(
                "sheet would be {sw}x{sh}, limit is {m}"
            )));
        }
    }
    let mut sheet = Image::new(sw, sh);
    for (k, &u) in uniques.iter().enumerate() {
        blit_extruded(&mut sheet, &images[u], pos[k].0, pos[k].1, e);
    }

    // Atlas entries.
    let mut frames = Vec::with_capacity(entries.len());
    let mut tags = Vec::new();
    let mut at = 0usize;
    for clip in clips {
        let timing: Vec<_> = clip.frames.iter().map(|f| (f.start, f.end)).collect();
        let durations = cumulative_durations(&timing, 6);
        let (ox, oy) = clip.origin_px();
        let (fw, fh) = clip.frame_size();
        let first = frames.len() as u32;
        for (i, d) in durations.iter().enumerate() {
            let en = &entries[at + i];
            let u = unique_of[at + i];
            let (x, y) = pos[u];
            frames.push(AtlasFrame {
                name: format!("{} {}", clip.name, i),
                clip: clip.name.clone(),
                index_in_clip: en.index as u32,
                rect: Rect::new(x as i32, y as i32, en.image.width, en.image.height),
                trimmed: en.trimmed,
                sprite_source: en.sprite_source,
                source_size: (fw, fh),
                duration_ms: (*d).max(0) as u32,
                pivot: (ox as f64 / fw as f64, oy as f64 / fh as f64),
            });
        }
        at += clip.frames.len();
        if !clip.frames.is_empty() {
            tags.push(FrameTag {
                name: clip.name.clone(),
                from: first,
                to: frames.len() as u32 - 1,
                looping: clip.looping,
            });
        }
    }
    Ok(SpriteSheet {
        image: sheet,
        atlas: Atlas {
            image_name: opts.image_name.clone(),
            size: (sw, sh),
            frames,
            tags,
        },
    })
}
