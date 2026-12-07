//! RGBA8 straight-alpha images (origin top-left, Y down) and PNG encode/decode.

use crate::error::BakeError;

/// Integer rectangle in image space (origin top-left, Y down).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }
}

/// RGBA8, straight (non-premultiplied) alpha, row-major, origin top-left.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Image {
    /// A fully transparent image.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            data: vec![0; width as usize * height as usize * 4],
        }
    }

    pub fn from_rgba(width: u32, height: u32, data: Vec<u8>) -> Result<Self, BakeError> {
        if data.len() != width as usize * height as usize * 4 {
            return Err(BakeError::Invalid(format!(
                "pixel buffer has {} bytes, expected {} for {width}x{height}",
                data.len(),
                width as usize * height as usize * 4
            )));
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    /// A solid-colour image (handy for fixtures).
    pub fn solid(width: u32, height: u32, rgba: [u8; 4]) -> Self {
        let mut img = Self::new(width, height);
        for px in img.data.chunks_exact_mut(4) {
            px.copy_from_slice(&rgba);
        }
        img
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    #[inline]
    fn idx(&self, x: u32, y: u32) -> usize {
        (y as usize * self.width as usize + x as usize) * 4
    }

    #[inline]
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = self.idx(x, y);
        [
            self.data[i],
            self.data[i + 1],
            self.data[i + 2],
            self.data[i + 3],
        ]
    }

    #[inline]
    pub fn set_pixel(&mut self, x: u32, y: u32, rgba: [u8; 4]) {
        let i = self.idx(x, y);
        self.data[i..i + 4].copy_from_slice(&rgba);
    }

    /// Copy of the sub-rectangle `r`; pixels outside the image are transparent.
    pub fn crop(&self, r: Rect) -> Image {
        let mut out = Image::new(r.w, r.h);
        for y in 0..r.h {
            let sy = r.y + y as i32;
            if sy < 0 || sy >= self.height as i32 {
                continue;
            }
            for x in 0..r.w {
                let sx = r.x + x as i32;
                if sx < 0 || sx >= self.width as i32 {
                    continue;
                }
                out.set_pixel(x, y, self.pixel(sx as u32, sy as u32));
            }
        }
        out
    }

    /// Copy `src` into `self` with its top-left at `(x, y)`; clipped, no blending.
    pub fn blit(&mut self, src: &Image, x: i32, y: i32) {
        for sy in 0..src.height {
            let dy = y + sy as i32;
            if dy < 0 || dy >= self.height as i32 {
                continue;
            }
            for sx in 0..src.width {
                let dx = x + sx as i32;
                if dx < 0 || dx >= self.width as i32 {
                    continue;
                }
                self.set_pixel(dx as u32, dy as u32, src.pixel(sx, sy));
            }
        }
    }

    /// Bounding box of pixels with non-zero alpha, or `None` when fully transparent.
    pub fn content_bounds(&self) -> Option<Rect> {
        let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
        let mut any = false;
        for y in 0..self.height {
            for x in 0..self.width {
                if self.data[self.idx(x, y) + 3] != 0 {
                    any = true;
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                }
            }
        }
        any.then(|| Rect::new(x0 as i32, y0 as i32, x1 - x0 + 1, y1 - y0 + 1))
    }

    /// Integer nearest-neighbour upscale.
    pub fn scaled(&self, factor: u32) -> Image {
        if factor <= 1 {
            return self.clone();
        }
        let mut out = Image::new(self.width * factor, self.height * factor);
        for y in 0..out.height {
            for x in 0..out.width {
                out.set_pixel(x, y, self.pixel(x / factor, y / factor));
            }
        }
        out
    }

    /// Encode as an 8-bit RGBA PNG. Output is deterministic for a given `png` version.
    pub fn to_png(&self) -> Result<Vec<u8>, BakeError> {
        if self.is_empty() {
            return Err(BakeError::Png("cannot encode an empty image".into()));
        }
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, self.width, self.height);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc
                .write_header()
                .map_err(|e| BakeError::Png(e.to_string()))?;
            w.write_image_data(&self.data)
                .map_err(|e| BakeError::Png(e.to_string()))?;
            w.finish().map_err(|e| BakeError::Png(e.to_string()))?;
        }
        Ok(out)
    }

    /// Decode any PNG (grey, palette, RGB, 16 bit, with or without alpha) to RGBA8.
    pub fn from_png(bytes: &[u8]) -> Result<Image, BakeError> {
        let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
        dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = dec.read_info().map_err(|e| BakeError::Png(e.to_string()))?;
        let mut buf = vec![
            0;
            reader.output_buffer_size().ok_or_else(|| {
                BakeError::Png("image dimensions overflow the address space".into())
            })?
        ];
        let info = reader
            .next_frame(&mut buf)
            .map_err(|e| BakeError::Png(e.to_string()))?;
        let px = &buf[..info.buffer_size()];
        let n = info.width as usize * info.height as usize;
        let data = match info.color_type {
            png::ColorType::Rgba => px.to_vec(),
            png::ColorType::Rgb => px
                .chunks_exact(3)
                .flat_map(|c| [c[0], c[1], c[2], 255])
                .collect(),
            png::ColorType::Grayscale => px.iter().flat_map(|&g| [g, g, g, 255]).collect(),
            png::ColorType::GrayscaleAlpha => px
                .chunks_exact(2)
                .flat_map(|c| [c[0], c[0], c[0], c[1]])
                .collect(),
            png::ColorType::Indexed => {
                return Err(BakeError::Png("palette was not expanded".into()));
            }
        };
        debug_assert_eq!(data.len(), n * 4);
        Image::from_rgba(info.width, info.height, data)
    }
}
