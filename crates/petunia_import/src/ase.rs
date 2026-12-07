//! Self-contained Aseprite (`.aseprite` / `.ase`) reader.
//!
//! Spec: <https://github.com/aseprite/aseprite/blob/main/docs/ase-file-specs.md>.
//! Every cel is converted to straight-alpha RGBA8 at parse time (cel opacity is baked
//! into the alpha channel). Linked cels are resolved to the cel they link to.

use std::collections::BTreeMap;
use std::io::Read;
use std::sync::Arc;

use flate2::read::ZlibDecoder;

/// Largest cel edge accepted, to bound memory on corrupt files.
const MAX_DIM: u32 = 16_384;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ColorMode {
    Rgba,
    Grayscale,
    Indexed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LayerKind {
    Image,
    Group,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AseLayer {
    pub name: String,
    pub kind: LayerKind,
    /// Nesting depth; a layer is a child of the nearest preceding layer with a smaller level.
    pub child_level: u16,
    pub visible: bool,
    /// 0..=255. 255 when the file does not store layer opacity.
    pub opacity: u8,
    /// Raw Aseprite blend mode number (0 = normal).
    pub blend_mode: u16,
    pub is_background: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AseCel {
    /// Top-left in canvas pixels.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes, straight alpha, row-major. Shared by linked cels.
    pub rgba: Arc<Vec<u8>>,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct AseFrame {
    pub duration_ms: u16,
    /// Cel of each layer index (into [`AsepriteFile::layers`]); absent = empty cel.
    pub cels: BTreeMap<usize, AseCel>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TagDirection {
    Forward,
    Reverse,
    PingPong,
    PingPongReverse,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AseTag {
    pub name: String,
    pub from: u16,
    pub to: u16,
    pub direction: TagDirection,
    /// 0 = loop forever.
    pub repeat: u16,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AsepriteFile {
    pub width: u32,
    pub height: u32,
    pub color_mode: ColorMode,
    pub frames: Vec<AseFrame>,
    /// File order: bottom to top, groups before their children.
    pub layers: Vec<AseLayer>,
    pub tags: Vec<AseTag>,
    /// Things that were skipped or approximated while reading.
    pub warnings: Vec<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum AseError {
    /// Not an Aseprite file or truncated.
    Malformed(String),
    Unsupported(String),
}

impl core::fmt::Display for AseError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            AseError::Malformed(s) => write!(f, "malformed aseprite file: {s}"),
            AseError::Unsupported(s) => write!(f, "unsupported aseprite file: {s}"),
        }
    }
}

impl std::error::Error for AseError {}

fn bad<T>(s: impl Into<String>) -> Result<T, AseError> {
    Err(AseError::Malformed(s.into()))
}

struct Reader<'a> {
    d: &'a [u8],
    p: usize,
}

impl<'a> Reader<'a> {
    fn new(d: &'a [u8]) -> Self {
        Self { d, p: 0 }
    }
    fn left(&self) -> usize {
        self.d.len() - self.p
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], AseError> {
        if self.left() < n {
            return bad("unexpected end of data");
        }
        let s = &self.d[self.p..self.p + n];
        self.p += n;
        Ok(s)
    }
    fn skip(&mut self, n: usize) -> Result<(), AseError> {
        self.take(n).map(|_| ())
    }
    fn u8(&mut self) -> Result<u8, AseError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, AseError> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    fn i16(&mut self) -> Result<i16, AseError> {
        Ok(self.u16()? as i16)
    }
    fn u32(&mut self) -> Result<u32, AseError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn string(&mut self) -> Result<String, AseError> {
        let n = self.u16()? as usize;
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
}

struct Ctx {
    mode: ColorMode,
    transparent_index: u8,
    palette: Vec<[u8; 4]>,
    layer_opacity_valid: bool,
}

/// Parse a whole `.aseprite` file.
pub fn parse_aseprite(bytes: &[u8]) -> Result<AsepriteFile, AseError> {
    let mut r = Reader::new(bytes);
    let _file_size = r.u32()?;
    if r.u16()? != 0xA5E0 {
        return bad("bad magic number");
    }
    let n_frames = r.u16()? as usize;
    let width = r.u16()? as u32;
    let height = r.u16()? as u32;
    let depth = r.u16()?;
    let flags = r.u32()?;
    let _speed = r.u16()?;
    r.skip(8)?;
    let transparent_index = r.u8()?;
    r.skip(3)?;
    let n_colors = r.u16()?;
    r.skip(2 + 2 + 2 + 2 + 2 + 84)?;
    let mode = match depth {
        32 => ColorMode::Rgba,
        16 => ColorMode::Grayscale,
        8 => ColorMode::Indexed,
        d => return Err(AseError::Unsupported(format!("color depth {d}"))),
    };
    let mut ctx = Ctx {
        mode,
        transparent_index,
        palette: Vec::new(),
        layer_opacity_valid: flags & 1 != 0,
    };
    if mode == ColorMode::Indexed {
        ctx.palette = vec![[0, 0, 0, 255]; (n_colors as usize).clamp(1, 256)];
    }
    let mut out = AsepriteFile {
        width,
        height,
        color_mode: mode,
        frames: Vec::with_capacity(n_frames.min(4096)),
        layers: Vec::new(),
        tags: Vec::new(),
        warnings: Vec::new(),
    };
    // Layer index of each tilemap layer, skipped entirely.
    let mut skipped_layers: Vec<bool> = Vec::new();
    // Last good (non-link) cel of each layer, by frame.
    for fi in 0..n_frames {
        let start = r.p;
        let frame_bytes = r.u32()? as usize;
        if r.u16()? != 0xF1FA {
            return bad(format!("frame {fi}: bad magic number"));
        }
        let old_chunks = r.u16()? as u32;
        let duration = r.u16()?;
        r.skip(2)?;
        let new_chunks = r.u32()?;
        let n_chunks = if new_chunks == 0 {
            old_chunks
        } else {
            new_chunks
        };
        let end = start
            .checked_add(frame_bytes)
            .filter(|e| *e <= bytes.len() && *e >= r.p)
            .ok_or_else(|| AseError::Malformed(format!("frame {fi}: bad size")))?;
        let mut frame = AseFrame {
            duration_ms: duration,
            cels: BTreeMap::new(),
        };
        for _ in 0..n_chunks {
            let cstart = r.p;
            let csize = r.u32()? as usize;
            let ctype = r.u16()?;
            if csize < 6 || cstart + csize > end {
                return bad(format!("frame {fi}: bad chunk size"));
            }
            let mut cr = Reader::new(&bytes[r.p..cstart + csize]);
            r.p = cstart + csize;
            match ctype {
                0x2004 => {
                    let (layer, is_tilemap) = read_layer(&mut cr, &ctx)?;
                    if is_tilemap {
                        out.warnings.push(format!(
                            "tilemap layer {:?} skipped (not supported yet)",
                            layer.name
                        ));
                    }
                    skipped_layers.push(is_tilemap);
                    out.layers.push(layer);
                }
                0x2005 => read_cel(&mut cr, &ctx, &mut out, &mut frame, &skipped_layers, fi)?,
                0x2018 => read_tags(&mut cr, &mut out)?,
                0x2019 => read_palette(&mut cr, &mut ctx)?,
                0x0004 => read_old_palette(&mut cr, &mut ctx, false)?,
                0x0011 => read_old_palette(&mut cr, &mut ctx, true)?,
                _ => {} // color profile, user data, slices, tilesets, ... skipped
            }
        }
        r.p = end;
        out.frames.push(frame);
        // Linked cels were resolved against `out.frames` inside `read_cel`.
    }
    // Drop tilemap layers' bookkeeping: they carry no cels. Keep them out of the list.
    if skipped_layers.iter().any(|s| *s) {
        let mut remap: Vec<Option<usize>> = Vec::new();
        let mut kept = Vec::new();
        for (i, l) in out.layers.drain(..).enumerate() {
            if skipped_layers[i] {
                remap.push(None);
            } else {
                remap.push(Some(kept.len()));
                kept.push(l);
            }
        }
        out.layers = kept;
        for f in &mut out.frames {
            f.cels = std::mem::take(&mut f.cels)
                .into_iter()
                .filter_map(|(i, c)| remap.get(i).copied().flatten().map(|n| (n, c)))
                .collect();
        }
    }
    Ok(out)
}

fn read_layer(r: &mut Reader, ctx: &Ctx) -> Result<(AseLayer, bool), AseError> {
    let flags = r.u16()?;
    let ty = r.u16()?;
    let child_level = r.u16()?;
    r.skip(4)?;
    let blend_mode = r.u16()?;
    let opacity = r.u8()?;
    r.skip(3)?;
    let name = r.string()?;
    let kind = match ty {
        0 | 2 => LayerKind::Image,
        1 => LayerKind::Group,
        t => return Err(AseError::Unsupported(format!("layer type {t}"))),
    };
    Ok((
        AseLayer {
            name,
            kind,
            child_level,
            visible: flags & 1 != 0,
            opacity: if ctx.layer_opacity_valid {
                opacity
            } else {
                255
            },
            blend_mode,
            is_background: flags & 8 != 0,
        },
        ty == 2,
    ))
}

fn read_cel(
    r: &mut Reader,
    ctx: &Ctx,
    file: &mut AsepriteFile,
    frame: &mut AseFrame,
    skipped: &[bool],
    fi: usize,
) -> Result<(), AseError> {
    let layer = r.u16()? as usize;
    let x = r.i16()? as i32;
    let y = r.i16()? as i32;
    let opacity = r.u8()?;
    let ty = r.u16()?;
    let _z = r.i16()?;
    r.skip(5)?;
    if layer >= file.layers.len() {
        return bad(format!("cel refers to missing layer {layer}"));
    }
    if skipped.get(layer).copied().unwrap_or(false) {
        return Ok(());
    }
    let layer_bg = file.layers[layer].is_background;
    let cel = match ty {
        0 | 2 => {
            let w = r.u16()? as u32;
            let h = r.u16()? as u32;
            if w > MAX_DIM || h > MAX_DIM {
                return bad("cel too large");
            }
            let bpp = match ctx.mode {
                ColorMode::Rgba => 4,
                ColorMode::Grayscale => 2,
                ColorMode::Indexed => 1,
            };
            let want = (w as usize) * (h as usize) * bpp;
            let raw: Vec<u8> = if ty == 0 {
                r.take(want)?.to_vec()
            } else {
                let rest = r.take(r.left())?;
                let mut buf = Vec::with_capacity(want);
                ZlibDecoder::new(rest)
                    .take(want as u64 + 1)
                    .read_to_end(&mut buf)
                    .map_err(|e| AseError::Malformed(format!("cel zlib stream: {e}")))?;
                if buf.len() != want {
                    return bad("cel pixel data has the wrong size");
                }
                buf
            };
            let mut rgba = to_rgba(ctx, &raw, layer_bg);
            if opacity != 255 {
                for px in rgba.chunks_exact_mut(4) {
                    px[3] = ((px[3] as u32 * opacity as u32 + 127) / 255) as u8;
                }
            }
            AseCel {
                x,
                y,
                width: w,
                height: h,
                rgba: Arc::new(rgba),
            }
        }
        1 => {
            let src = r.u16()? as usize;
            let linked = if src < fi {
                file.frames[src].cels.get(&layer)
            } else {
                None
            };
            match linked {
                Some(c) => c.clone(),
                None => {
                    file.warnings.push(format!(
                        "frame {fi}: linked cel of layer {layer} points at a missing cel; treated as empty"
                    ));
                    return Ok(());
                }
            }
        }
        3 => return Ok(()), // tilemap cel
        t => return Err(AseError::Unsupported(format!("cel type {t}"))),
    };
    if cel.width == 0 || cel.height == 0 {
        return Ok(());
    }
    frame.cels.insert(layer, cel);
    Ok(())
}

fn to_rgba(ctx: &Ctx, raw: &[u8], background: bool) -> Vec<u8> {
    match ctx.mode {
        ColorMode::Rgba => raw.to_vec(),
        ColorMode::Grayscale => raw
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        ColorMode::Indexed => raw
            .iter()
            .flat_map(|&i| {
                if i == ctx.transparent_index && !background {
                    [0, 0, 0, 0]
                } else {
                    ctx.palette.get(i as usize).copied().unwrap_or([0, 0, 0, 0])
                }
            })
            .collect(),
    }
}

fn read_tags(r: &mut Reader, file: &mut AsepriteFile) -> Result<(), AseError> {
    let n = r.u16()?;
    r.skip(8)?;
    for _ in 0..n {
        let from = r.u16()?;
        let to = r.u16()?;
        let dir = r.u8()?;
        let repeat = r.u16()?;
        r.skip(6 + 3 + 1)?;
        let name = r.string()?;
        let direction = match dir {
            0 => TagDirection::Forward,
            1 => TagDirection::Reverse,
            2 => TagDirection::PingPong,
            3 => TagDirection::PingPongReverse,
            d => {
                file.warnings.push(format!(
                    "tag {name:?}: unknown direction {d}, played forward"
                ));
                TagDirection::Forward
            }
        };
        file.tags.push(AseTag {
            name,
            from,
            to,
            direction,
            repeat,
        });
    }
    Ok(())
}

fn read_palette(r: &mut Reader, ctx: &mut Ctx) -> Result<(), AseError> {
    let size = r.u32()? as usize;
    let first = r.u32()? as usize;
    let last = r.u32()? as usize;
    r.skip(8)?;
    if size > 65_536 || last >= size.max(1) || first > last {
        return bad("bad palette range");
    }
    if ctx.palette.len() < size {
        ctx.palette.resize(size, [0, 0, 0, 255]);
    }
    for entry in &mut ctx.palette[first..=last] {
        let flags = r.u16()?;
        let c = r.take(4)?;
        *entry = [c[0], c[1], c[2], c[3]];
        if flags & 1 != 0 {
            r.string()?;
        }
    }
    Ok(())
}

fn read_old_palette(r: &mut Reader, ctx: &mut Ctx, six_bit: bool) -> Result<(), AseError> {
    let packets = r.u16()?;
    let mut idx = 0usize;
    for _ in 0..packets {
        idx += r.u8()? as usize;
        let n = match r.u8()? {
            0 => 256,
            n => n as usize,
        };
        for _ in 0..n {
            let c = r.take(3)?;
            let f = |v: u8| if six_bit { (v << 2) | (v >> 4) } else { v };
            if idx < 256 {
                if ctx.palette.len() <= idx {
                    ctx.palette.resize(idx + 1, [0, 0, 0, 255]);
                }
                ctx.palette[idx] = [f(c[0]), f(c[1]), f(c[2]), 255];
            }
            idx += 1;
        }
    }
    Ok(())
}
