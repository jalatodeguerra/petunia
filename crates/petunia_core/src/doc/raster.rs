//! Raster data model for drawn cels. Brushes live in `petunia_paint` (P2)
//! and only emit `Command::SetTiles`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Tile edge in pixels.
pub const TILE_SIZE: u32 = 64;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
pub struct TileCoord {
    pub x: i32,
    pub y: i32,
}

/// `TILE_SIZE * TILE_SIZE` RGBA8 pixels, straight alpha, row-major.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct TileData(pub Vec<u8>);

impl TileData {
    pub const BYTES: usize = (TILE_SIZE * TILE_SIZE * 4) as usize;

    pub fn transparent() -> Self {
        Self(vec![0; Self::BYTES])
    }
    pub fn is_valid(&self) -> bool {
        self.0.len() == Self::BYTES
    }
}

/// The pixels of one drawn cel.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct RasterImage {
    pub tiles: BTreeMap<TileCoord, TileData>,
}
