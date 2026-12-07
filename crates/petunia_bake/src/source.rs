//! Where pixels come from. Callers control IO by implementing [`ImageSource`].

use std::collections::BTreeMap;
use std::path::PathBuf;

use petunia_core::doc::{Document, RasterImage, TILE_SIZE};
use petunia_core::id::AssetId;

use crate::image::Image;

/// Supplies the decoded pixels of an asset (RGBA8, straight alpha), or `None` if it is unavailable.
pub trait ImageSource {
    fn load(&self, asset: AssetId) -> Option<Image>;
}

impl<F: Fn(AssetId) -> Option<Image>> ImageSource for F {
    fn load(&self, asset: AssetId) -> Option<Image> {
        self(asset)
    }
}

/// In-memory images, mainly for tests and for editors that already hold decoded assets.
#[derive(Clone, Default, Debug)]
pub struct MemoryImages(pub BTreeMap<AssetId, Image>);

impl MemoryImages {
    pub fn insert(&mut self, asset: AssetId, image: Image) {
        self.0.insert(asset, image);
    }
}

impl ImageSource for MemoryImages {
    fn load(&self, asset: AssetId) -> Option<Image> {
        self.0.get(&asset).cloned()
    }
}

/// Reads PNG assets from a project folder using `Document::assets` paths (relative, `/` separated).
#[derive(Clone, Debug)]
pub struct DirImages {
    root: PathBuf,
    paths: BTreeMap<AssetId, String>,
}

impl DirImages {
    pub fn new(root: impl Into<PathBuf>, doc: &Document) -> Self {
        Self {
            root: root.into(),
            paths: doc
                .assets
                .iter()
                .map(|(id, a)| (*id, a.path.clone()))
                .collect(),
        }
    }
}

impl ImageSource for DirImages {
    fn load(&self, asset: AssetId) -> Option<Image> {
        let rel = self.paths.get(&asset)?;
        // Refuse paths that leave the project folder.
        if rel.split('/').any(|c| c == ".." || c.contains(':')) || rel.starts_with('/') {
            return None;
        }
        let mut path = self.root.clone();
        path.extend(rel.split('/'));
        let bytes = std::fs::read(path).ok()?;
        Image::from_png(&bytes).ok()
    }
}

/// Flatten a raster cel's tiles into one image. Returns the image and the pixel position of its
/// top-left corner relative to the raster's origin (tile `(0, 0)` starts at `(0, 0)`).
/// An image without tiles becomes a 1x1 transparent pixel at the origin.
pub fn raster_to_image(r: &RasterImage) -> (Image, (i32, i32)) {
    let ts = TILE_SIZE as i32;
    let Some((min_x, max_x, min_y, max_y)) =
        r.tiles
            .keys()
            .fold(None, |acc: Option<(i32, i32, i32, i32)>, c| {
                Some(match acc {
                    None => (c.x, c.x, c.y, c.y),
                    Some((a, b, c0, d)) => (a.min(c.x), b.max(c.x), c0.min(c.y), d.max(c.y)),
                })
            })
    else {
        return (Image::new(1, 1), (0, 0));
    };
    let w = ((max_x - min_x + 1) * ts) as u32;
    let h = ((max_y - min_y + 1) * ts) as u32;
    let mut img = Image::new(w, h);
    for (c, tile) in &r.tiles {
        if !tile.is_valid() {
            continue;
        }
        let ox = (c.x - min_x) * ts;
        let oy = (c.y - min_y) * ts;
        for row in 0..TILE_SIZE as usize {
            let src = &tile.0[row * TILE_SIZE as usize * 4..(row + 1) * TILE_SIZE as usize * 4];
            let dst = ((oy as usize + row) * w as usize + ox as usize) * 4;
            img.data[dst..dst + src.len()].copy_from_slice(src);
        }
    }
    (img, (min_x * ts, min_y * ts))
}
