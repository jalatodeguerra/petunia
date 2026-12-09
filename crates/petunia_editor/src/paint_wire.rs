//! Binary payload for dirty tiles: what the paint commands return instead of JSON, so pixels never
//! travel as text. The shell sends it as `tauri::ipc::Response` raw bytes and the frontend
//! (`apps/petunia/src/viewport/paint-wire.ts`) decodes the same layout.
//!
//! ```text
//! offset  size  field
//!      0     4  magic "PTL1"
//!      4     1  flags: bit 0 = the document changed (refresh the view),
//!                      bit 1 = the colours or tool state changed (refresh the view),
//!                      bit 2 = full image (replace the whole texture, not a patch)
//!      5     3  reserved (0)
//!      8     8  image id, u64 (0 = no image)
//!     16     4  tile count N, u32
//!     20     .  N tiles, each:
//!                 i32 tile x, i32 tile y, u8 kind (0 = transparent tile, 1 = pixels), 3 bytes 0,
//!                 then, for kind 1, 64 * 64 * 4 bytes of straight-alpha RGBA8, row-major
//! ```
//! All integers are little-endian.

use petunia_core::doc::{TileCoord, TileData};

pub const MAGIC: [u8; 4] = *b"PTL1";
pub const FLAG_DOC_CHANGED: u8 = 1;
pub const FLAG_STATE_CHANGED: u8 = 2;
pub const FLAG_FULL_IMAGE: u8 = 4;
const HEADER: usize = 20;

/// Decoded form of the payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TilePayload {
    pub flags: u8,
    pub image: u64,
    /// `None` = a transparent tile.
    pub tiles: Vec<(TileCoord, Option<TileData>)>,
}

impl TilePayload {
    pub fn new(flags: u8, image: u64, tiles: Vec<(TileCoord, Option<TileData>)>) -> Self {
        Self {
            flags,
            image,
            tiles,
        }
    }

    /// Only flags, no tiles (nothing to patch).
    pub fn flags_only(flags: u8) -> Self {
        Self::new(flags, 0, Vec::new())
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER + self.tiles.len() * (12 + TileData::BYTES));
        out.extend_from_slice(&MAGIC);
        out.push(self.flags);
        out.extend_from_slice(&[0; 3]);
        out.extend_from_slice(&self.image.to_le_bytes());
        out.extend_from_slice(&(self.tiles.len() as u32).to_le_bytes());
        for (c, t) in &self.tiles {
            out.extend_from_slice(&c.x.to_le_bytes());
            out.extend_from_slice(&c.y.to_le_bytes());
            match t.as_ref().filter(|t| t.is_valid()) {
                Some(t) => {
                    out.extend_from_slice(&[1, 0, 0, 0]);
                    out.extend_from_slice(&t.0);
                }
                None => out.extend_from_slice(&[0, 0, 0, 0]),
            }
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < HEADER || bytes[..4] != MAGIC {
            return Err("not a tile payload".into());
        }
        let flags = bytes[4];
        let image = u64::from_le_bytes(bytes[8..16].try_into().expect("8 bytes"));
        let n = u32::from_le_bytes(bytes[16..20].try_into().expect("4 bytes")) as usize;
        let mut at = HEADER;
        let mut tiles = Vec::new();
        for _ in 0..n {
            if bytes.len() < at + 12 {
                return Err("payload ends inside a tile header".into());
            }
            let x = i32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"));
            let y = i32::from_le_bytes(bytes[at + 4..at + 8].try_into().expect("4 bytes"));
            let kind = bytes[at + 8];
            at += 12;
            let t = match kind {
                0 => None,
                1 => {
                    if bytes.len() < at + TileData::BYTES {
                        return Err("payload ends inside tile pixels".into());
                    }
                    let t = TileData(bytes[at..at + TileData::BYTES].to_vec());
                    at += TileData::BYTES;
                    Some(t)
                }
                k => return Err(format!("unknown tile kind {k}")),
            };
            tiles.push((TileCoord { x, y }, t));
        }
        if at != bytes.len() {
            return Err("trailing bytes after the last tile".into());
        }
        Ok(Self {
            flags,
            image,
            tiles,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(v: u8) -> TileData {
        TileData(
            (0..TileData::BYTES)
                .map(|i| (i as u8).wrapping_add(v))
                .collect(),
        )
    }

    #[test]
    fn round_trip_with_negative_coords_and_transparent_tiles() {
        let p = TilePayload::new(
            FLAG_DOC_CHANGED | FLAG_FULL_IMAGE,
            0xdead_beef_0123_4567,
            vec![
                (TileCoord { x: -3, y: 7 }, Some(tile(1))),
                (TileCoord { x: 0, y: -1 }, None),
                (
                    TileCoord {
                        x: i32::MAX,
                        y: i32::MIN,
                    },
                    Some(tile(9)),
                ),
            ],
        );
        let bytes = p.encode();
        assert_eq!(&bytes[..4], b"PTL1");
        assert_eq!(bytes.len(), 20 + 3 * 12 + 2 * TileData::BYTES);
        assert_eq!(TilePayload::decode(&bytes).unwrap(), p);
    }

    #[test]
    fn empty_payload_and_corruption() {
        let p = TilePayload::flags_only(FLAG_STATE_CHANGED);
        assert_eq!(TilePayload::decode(&p.encode()).unwrap(), p);
        let good = TilePayload::new(0, 1, vec![(TileCoord { x: 0, y: 0 }, Some(tile(0)))]).encode();
        assert!(TilePayload::decode(&good[..good.len() - 1]).is_err());
        assert!(TilePayload::decode(&[good.clone(), vec![0]].concat()).is_err());
        assert!(TilePayload::decode(b"nope").is_err());
        let mut bad = good;
        bad[20 + 8] = 9;
        assert!(TilePayload::decode(&bad).is_err());
    }
}
