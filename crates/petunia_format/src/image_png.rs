//! Drawn cels on disk: one PNG per raster image under `assets/images/<layer>/<16hex>.png`.
//!
//! Two layouts, both carrying `tEXt` chunks so that loading is lossless:
//!
//! * dense (tiles fill most of their bounding box): the PNG covers the tile-aligned bounding
//!   box (a 1x1 transparent pixel for an image with no tiles). `petunia.image` is
//!   `<16hex id> <tile x0> <tile y0> <tiles wide> <tiles high>` and `petunia.blank` lists the
//!   tiles inside the box that exist but are fully transparent, as `x,y` pairs.
//! * packed (sparse tiles): the occupied tiles are packed row-major into a compact grid.
//!   `petunia.image` still holds the id and the bounding box, `petunia.packed` is
//!   `<columns> <rows>` of the grid and `petunia.tiles` lists the coordinates (`x,y` pairs) of
//!   the packed tiles in grid order (blank tiles included).
//!
//! Pixels are straight-alpha RGBA8; transparent pixels are stored as zero. A PNG without
//! `petunia.image` is somebody else's file and is never read or touched as an image.

use std::collections::BTreeSet;
use std::io::Cursor;

use petunia_core::doc::{RasterImage, TILE_SIZE, TileCoord, TileData};
use petunia_core::id::{Id, ImageId, parse_hex_id};

pub const KEY_IMAGE: &str = "petunia.image";
pub const KEY_BLANK: &str = "petunia.blank";
pub const KEY_PACKED: &str = "petunia.packed";
pub const KEY_TILES: &str = "petunia.tiles";

const TS: usize = TILE_SIZE as usize;
/// Most tiles one image PNG may hold (a corrupt header must not allocate GBs).
pub const MAX_TILES: i64 = 16384;
/// Most decoded pixel bytes one image PNG may hold.
pub const MAX_BYTES: i64 = 256 * 1024 * 1024;

fn is_zero(t: &TileData) -> bool {
    t.0.iter().all(|&b| b == 0)
}

fn check_grid(cols: i64, rows: i64) -> Result<(usize, usize), String> {
    if cols < 0 || rows < 0 || cols > MAX_TILES || rows > MAX_TILES {
        return Err("tile grid out of range".into());
    }
    if cols * rows > MAX_TILES {
        return Err(format!(
            "image has {cols}x{rows} tiles, more than the {MAX_TILES} allowed"
        ));
    }
    let (w, h) = (cols * TS as i64, rows * TS as i64);
    if w * h * 4 > MAX_BYTES {
        return Err("image is too large to decode".into());
    }
    Ok((w as usize, h as usize))
}

/// Encode one image. Deterministic for equal input.
pub fn encode_image_png(id: ImageId, img: &RasterImage) -> Result<Vec<u8>, String> {
    let valid: Vec<(&TileCoord, &TileData)> =
        img.tiles.iter().filter(|(_, t)| t.is_valid()).collect();
    let (x0, y0, tw, th) = if valid.is_empty() {
        (0i32, 0i32, 0i64, 0i64)
    } else {
        let x0 = valid.iter().map(|(c, _)| c.x).min().unwrap_or(0);
        let y0 = valid.iter().map(|(c, _)| c.y).min().unwrap_or(0);
        let x1 = valid.iter().map(|(c, _)| c.x).max().unwrap_or(0);
        let y1 = valid.iter().map(|(c, _)| c.y).max().unwrap_or(0);
        (x0, y0, x1 as i64 - x0 as i64 + 1, y1 as i64 - y0 as i64 + 1)
    };
    if valid.len() as i64 > MAX_TILES {
        return Err(format!(
            "image {id} has {} tiles, too many to save",
            valid.len()
        ));
    }
    let n = valid.len();
    let dense = tw * th <= MAX_TILES && tw * th <= 2 * n as i64 + 4;
    let mut texts: Vec<(&str, String)> = vec![(
        KEY_IMAGE,
        format!("{:016x} {x0} {y0} {tw} {th}", id.raw().get()),
    )];
    let (w, h, px) = if n == 0 {
        (1usize, 1usize, vec![0u8; 4])
    } else if dense {
        let (w, h) = (tw as usize * TS, th as usize * TS);
        let mut px = vec![0u8; w * h * 4];
        let mut blanks: Vec<String> = Vec::new();
        for (c, t) in &valid {
            if is_zero(t) {
                blanks.push(format!("{},{}", c.x, c.y));
                continue;
            }
            let ox = (c.x - x0) as usize * TS;
            let oy = (c.y - y0) as usize * TS;
            for row in 0..TS {
                let dst = ((oy + row) * w + ox) * 4;
                px[dst..dst + TS * 4].copy_from_slice(&t.0[row * TS * 4..(row + 1) * TS * 4]);
            }
        }
        if !blanks.is_empty() {
            texts.push((KEY_BLANK, blanks.join(" ")));
        }
        (w, h, px)
    } else {
        let cols = (n as f64).sqrt().ceil() as usize;
        let rows = n.div_ceil(cols);
        let (w, h) = (cols * TS, rows * TS);
        let mut px = vec![0u8; w * h * 4];
        let mut coords: Vec<String> = Vec::with_capacity(n);
        for (i, (c, t)) in valid.iter().enumerate() {
            coords.push(format!("{},{}", c.x, c.y));
            let (ox, oy) = ((i % cols) * TS, (i / cols) * TS);
            for row in 0..TS {
                let dst = ((oy + row) * w + ox) * 4;
                px[dst..dst + TS * 4].copy_from_slice(&t.0[row * TS * 4..(row + 1) * TS * 4]);
            }
        }
        texts.push((KEY_PACKED, format!("{cols} {rows}")));
        texts.push((KEY_TILES, coords.join(" ")));
        (w, h, px)
    };
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w as u32, h as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        for (k, v) in texts {
            enc.add_text_chunk(k.into(), v).map_err(|e| e.to_string())?;
        }
        let mut wr = enc.write_header().map_err(|e| e.to_string())?;
        wr.write_image_data(&px).map_err(|e| e.to_string())?;
        wr.finish().map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// What [`decode_image_png`] found.
#[derive(Debug)]
pub enum Decoded {
    /// A Petunia image PNG.
    Image(ImageId, RasterImage),
    /// A valid PNG that is not one of ours.
    Foreign,
}

fn parse_head_id(head: &str) -> Result<ImageId, String> {
    head.split_whitespace()
        .next()
        .and_then(|s| parse_hex_id(s).ok())
        .map(ImageId::from_raw)
        .ok_or_else(|| "bad image id in petunia.image".to_string())
}

/// The image id of a PNG written by [`encode_image_png`], reading only the header (no pixel
/// allocation). `Ok(None)` for a PNG that is not ours.
pub fn peek_image_png_id(bytes: &[u8]) -> Result<Option<ImageId>, String> {
    let dec = png::Decoder::new(Cursor::new(bytes));
    let reader = dec.read_info().map_err(|e| e.to_string())?;
    for t in &reader.info().uncompressed_latin1_text {
        if t.keyword == KEY_IMAGE {
            return parse_head_id(&t.text).map(Some);
        }
    }
    Ok(None)
}

/// Decode a PNG written by [`encode_image_png`]. `Err` for a damaged file.
pub fn decode_image_png(bytes: &[u8]) -> Result<Decoded, String> {
    let dec = png::Decoder::new(Cursor::new(bytes));
    let mut reader = dec.read_info().map_err(|e| e.to_string())?;
    let (mut head, mut blank, mut packed, mut tiles) = (None, None, None, None);
    for t in &reader.info().uncompressed_latin1_text {
        match t.keyword.as_str() {
            KEY_IMAGE => head = Some(t.text.clone()),
            KEY_BLANK => blank = Some(t.text.clone()),
            KEY_PACKED => packed = Some(t.text.clone()),
            KEY_TILES => tiles = Some(t.text.clone()),
            _ => {}
        }
    }
    let Some(head) = head else {
        return Ok(Decoded::Foreign);
    };
    let id = parse_head_id(&head)?;
    let mut it = head.split_whitespace().skip(1);
    let mut num = |what: &str| -> Result<i64, String> {
        it.next()
            .and_then(|s| s.parse::<i64>().ok())
            .ok_or_else(|| format!("bad {what} in petunia.image"))
    };
    let (x0, y0, tw, th) = (num("x0")?, num("y0")?, num("width")?, num("height")?);
    let mut img = RasterImage::default();
    if tw == 0 || th == 0 {
        return Ok(Decoded::Image(id, img));
    }
    // Where each tile of the PNG goes: (column, row) in the PNG -> tile coordinate.
    let packed_mode = packed.is_some();
    let (cols, rows, coords): (usize, usize, Vec<TileCoord>) = if let Some(p) = packed {
        let mut it = p.split_whitespace().map(|s| s.parse::<i64>().ok());
        let (Some(Some(c)), Some(Some(r))) = (it.next(), it.next()) else {
            return Err("bad petunia.packed".into());
        };
        check_grid(c, r)?;
        let mut coords = Vec::new();
        for pair in tiles.as_deref().unwrap_or("").split_whitespace() {
            let parsed = pair
                .split_once(',')
                .and_then(|(a, b)| Some((a.parse::<i32>().ok()?, b.parse::<i32>().ok()?)));
            let Some((x, y)) = parsed else {
                return Err("bad petunia.tiles".into());
            };
            coords.push(TileCoord { x, y });
        }
        if coords.len() as i64 > c * r {
            return Err("petunia.tiles lists more tiles than the grid holds".into());
        }
        (c as usize, r as usize, coords)
    } else {
        if !(0..=MAX_TILES).contains(&tw)
            || !(0..=MAX_TILES).contains(&th)
            || x0.abs() > i32::MAX as i64 / 2
            || y0.abs() > i32::MAX as i64 / 2
        {
            return Err("tile box out of range".into());
        }
        check_grid(tw, th)?;
        let mut coords = Vec::with_capacity((tw * th) as usize);
        for ty in 0..th {
            for tx in 0..tw {
                coords.push(TileCoord {
                    x: (x0 + tx) as i32,
                    y: (y0 + ty) as i32,
                });
            }
        }
        (tw as usize, th as usize, coords)
    };
    let (w, h) = (cols * TS, rows * TS);
    let info = reader.info();
    if info.width as usize != w || info.height as usize != h {
        return Err(format!(
            "PNG is {}x{} but the tile layout needs {w}x{h}",
            info.width, info.height
        ));
    }
    if reader.output_color_type() != (png::ColorType::Rgba, png::BitDepth::Eight) {
        return Err("PNG is not RGBA8".into());
    }
    let size = reader.output_buffer_size().ok_or("PNG too large")?;
    if size as i64 > MAX_BYTES {
        return Err("PNG is too large to decode".into());
    }
    let mut buf = vec![0u8; size];
    let frame = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let buf = &buf[..frame.buffer_size()];
    if buf.len() < w * h * 4 {
        return Err("PNG data is short".into());
    }
    let blanks: BTreeSet<(i32, i32)> = blank
        .as_deref()
        .unwrap_or("")
        .split_whitespace()
        .filter_map(|p| {
            let (a, b) = p.split_once(',')?;
            Some((a.parse().ok()?, b.parse().ok()?))
        })
        .collect();
    for (i, c) in coords.iter().enumerate() {
        let (tx, ty) = (i % cols, i / cols);
        let mut data = vec![0u8; TileData::BYTES];
        for row in 0..TS {
            let src = ((ty * TS + row) * w + tx * TS) * 4;
            data[row * TS * 4..(row + 1) * TS * 4].copy_from_slice(&buf[src..src + TS * 4]);
        }
        let t = TileData(data);
        if !is_zero(&t) || blanks.contains(&(c.x, c.y)) || packed_mode {
            img.tiles.insert(*c, t);
        }
    }
    Ok(Decoded::Image(id, img))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(seed: u8) -> TileData {
        let mut d = vec![0u8; TileData::BYTES];
        for (i, b) in d.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(7).wrapping_add(seed) | 1;
        }
        TileData(d)
    }

    #[test]
    fn round_trips_sparse_negative_and_blank_tiles() {
        let id = ImageId::from_raw(std::num::NonZeroU64::new(0xabc).unwrap());
        let mut img = RasterImage::default();
        img.tiles.insert(TileCoord { x: -2, y: 1 }, tile(1));
        img.tiles.insert(TileCoord { x: 1, y: -1 }, tile(2));
        img.tiles
            .insert(TileCoord { x: 0, y: 0 }, TileData::transparent());
        let bytes = encode_image_png(id, &img).unwrap();
        assert_eq!(bytes, encode_image_png(id, &img).unwrap(), "deterministic");
        let Decoded::Image(id2, back) = decode_image_png(&bytes).unwrap() else {
            panic!("not ours")
        };
        assert_eq!((id2, back), (id, img));
    }

    #[test]
    fn empty_image_and_foreign_png() {
        let id = ImageId::from_raw(std::num::NonZeroU64::new(7).unwrap());
        let bytes = encode_image_png(id, &RasterImage::default()).unwrap();
        let Decoded::Image(_, back) = decode_image_png(&bytes).unwrap() else {
            panic!()
        };
        assert!(back.tiles.is_empty());
        let mut plain = Vec::new();
        {
            let mut e = png::Encoder::new(&mut plain, 1, 1);
            e.set_color(png::ColorType::Rgba);
            e.set_depth(png::BitDepth::Eight);
            let mut w = e.write_header().unwrap();
            w.write_image_data(&[1, 2, 3, 4]).unwrap();
        }
        assert!(matches!(decode_image_png(&plain), Ok(Decoded::Foreign)));
        assert!(decode_image_png(b"nope").is_err());
    }

    #[test]
    fn crafted_header_is_refused_before_allocating() {
        // A valid-looking header claiming 4096x4096 tiles (262144 px per side).
        let id = ImageId::from_raw(std::num::NonZeroU64::new(5).unwrap());
        let mut out = Vec::new();
        {
            let mut e = png::Encoder::new(&mut out, TS as u32, TS as u32);
            e.set_color(png::ColorType::Rgba);
            e.set_depth(png::BitDepth::Eight);
            e.add_text_chunk(
                KEY_IMAGE.into(),
                format!("{:016x} 0 0 4096 4096", id.raw().get()),
            )
            .unwrap();
            let mut w = e.write_header().unwrap();
            w.write_image_data(&vec![0u8; TS * TS * 4]).unwrap();
        }
        let err = decode_image_png(&out).unwrap_err();
        assert!(
            err.contains("more than") || err.contains("too large"),
            "{err}"
        );
        // Same for a packed grid.
        let mut out = Vec::new();
        {
            let mut e = png::Encoder::new(&mut out, TS as u32, TS as u32);
            e.set_color(png::ColorType::Rgba);
            e.set_depth(png::BitDepth::Eight);
            e.add_text_chunk(KEY_IMAGE.into(), format!("{:016x} 0 0 1 1", id.raw().get()))
                .unwrap();
            e.add_text_chunk(KEY_PACKED.into(), "4096 4096".into())
                .unwrap();
            let mut w = e.write_header().unwrap();
            w.write_image_data(&vec![0u8; TS * TS * 4]).unwrap();
        }
        assert!(decode_image_png(&out).is_err());
    }

    #[test]
    fn sparse_tiles_are_packed_compactly() {
        let id = ImageId::from_raw(std::num::NonZeroU64::new(9).unwrap());
        let mut img = RasterImage::default();
        img.tiles.insert(TileCoord { x: -1000, y: -1000 }, tile(3));
        img.tiles.insert(TileCoord { x: 1000, y: 1000 }, tile(4));
        img.tiles
            .insert(TileCoord { x: 5, y: -7 }, TileData::transparent());
        let bytes = encode_image_png(id, &img).unwrap();
        assert!(bytes.len() < 200_000, "{} bytes", bytes.len());
        let Decoded::Image(_, back) = decode_image_png(&bytes).unwrap() else {
            panic!()
        };
        assert_eq!(back, img);
        assert_eq!(peek_image_png_id(&bytes).unwrap(), Some(id));
    }
}
