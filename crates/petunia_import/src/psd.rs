//! Self-contained Photoshop (`.psd`) reader.
//!
//! Spec: <https://www.adobe.com/devnet-apps/photoshop/fileformatashtml/>.
//!
//! Supported: version 1 files, 8 bits per channel, RGB and grayscale, layer records with
//! name (Pascal name, overridden by the `luni` Unicode name), bounds, opacity, visibility,
//! blend mode, clipping flag and the section divider markers (`lsct`/`lsdk`) that give the
//! group tree; channel data stored raw, RLE (PackBits) or ZIP (with and without
//! prediction). Every layer is converted to straight-alpha RGBA8 at parse time.
//!
//! Not supported, and reported: 16/32-bit depth, CMYK, Lab, indexed, bitmap, duotone and
//! multichannel (error); PSB (error). Layer masks (user and vector), fill opacity, layer
//! effects, adjustment and text layers' live content are ignored: a mask channel is skipped
//! and the layer's pixels are imported as stored (mask not applied), with a warning.
//! A file without layers falls back to its merged image as one layer.

use std::io::Read;
use std::sync::Arc;

use flate2::read::ZlibDecoder;

/// Largest layer or canvas edge accepted, to bound memory on corrupt files.
const MAX_DIM: u32 = 30_000;
/// Largest pixel count of one layer.
const MAX_PIXELS: u64 = 64 * 1024 * 1024;
/// Largest total of decoded layer pixels (RGBA bytes) in one file.
const MAX_TOTAL_BYTES: u64 = 1 << 30;
/// Decoded layer pixels may also not exceed this many canvas areas (plus the slack), so a
/// small canvas cannot carry a huge layer stack.
const CANVAS_MULTIPLE: u64 = 16;
const BUDGET_SLACK: u64 = 16 << 20;
/// Deepest group nesting accepted.
const MAX_GROUP_DEPTH: usize = 256;

fn layer_size(rec: &Record) -> (u64, u64) {
    (
        (rec.right as i64 - rec.left as i64).max(0) as u64,
        (rec.bottom as i64 - rec.top as i64).max(0) as u64,
    )
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PsdColorMode {
    Grayscale,
    Rgb,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PsdLayerKind {
    Pixel,
    Group,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PsdLayer {
    pub name: String,
    pub kind: PsdLayerKind,
    /// Nesting depth; 0 = top level. A layer is a child of the nearest preceding group
    /// with a smaller depth.
    pub depth: u16,
    pub visible: bool,
    pub opacity: u8,
    /// PSD blend mode key, such as `norm`, `mul `, `scrn`, `lddg`. Groups that pass through
    /// report `pass`.
    pub blend_key: String,
    /// The layer is clipped to the layer below it (a "clipping mask").
    pub clipping: bool,
    /// Top-left in canvas pixels (may be negative).
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes, straight alpha; `None` for groups and empty layers.
    pub rgba: Option<Arc<Vec<u8>>>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PsdFile {
    pub width: u32,
    pub height: u32,
    pub color_mode: PsdColorMode,
    /// Back to front among siblings; a group comes before its children
    /// (the same order as `AsepriteFile::layers`).
    pub layers: Vec<PsdLayer>,
    /// Things that were skipped or approximated while reading.
    pub warnings: Vec<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PsdError {
    /// Not a PSD file or truncated.
    Malformed(String),
    Unsupported(String),
}

impl core::fmt::Display for PsdError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            PsdError::Malformed(s) => write!(f, "malformed psd file: {s}"),
            PsdError::Unsupported(s) => write!(f, "unsupported psd file: {s}"),
        }
    }
}

impl std::error::Error for PsdError {}

fn bad<T>(s: impl Into<String>) -> Result<T, PsdError> {
    Err(PsdError::Malformed(s.into()))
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
    fn take(&mut self, n: usize) -> Result<&'a [u8], PsdError> {
        if self.left() < n {
            return bad("unexpected end of data");
        }
        let s = &self.d[self.p..self.p + n];
        self.p += n;
        Ok(s)
    }
    fn skip(&mut self, n: usize) -> Result<(), PsdError> {
        self.take(n).map(|_| ())
    }
    fn u8(&mut self) -> Result<u8, PsdError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, PsdError> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    fn i16(&mut self) -> Result<i16, PsdError> {
        Ok(self.u16()? as i16)
    }
    fn u32(&mut self) -> Result<u32, PsdError> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn i32(&mut self) -> Result<i32, PsdError> {
        Ok(self.u32()? as i32)
    }
    fn four(&mut self) -> Result<[u8; 4], PsdError> {
        let b = self.take(4)?;
        Ok([b[0], b[1], b[2], b[3]])
    }
    /// A length-prefixed (u32) sub-slice.
    fn block(&mut self) -> Result<&'a [u8], PsdError> {
        let n = self.u32()? as usize;
        self.take(n)
    }
}

fn key_str(k: [u8; 4]) -> String {
    k.iter().map(|&b| b as char).collect()
}

struct ChannelInfo {
    id: i16,
    len: usize,
}

struct Record {
    top: i32,
    left: i32,
    bottom: i32,
    right: i32,
    channels: Vec<ChannelInfo>,
    blend_key: [u8; 4],
    opacity: u8,
    clipping: bool,
    visible: bool,
    name: String,
    /// `lsct` section type: 0 other, 1 open folder, 2 closed folder, 3 divider.
    section: u32,
    /// Blend mode stored in the `lsct` block (groups).
    section_blend: Option<[u8; 4]>,
    has_mask: bool,
}

/// Parse a whole `.psd` file.
pub fn parse_psd(bytes: &[u8]) -> Result<PsdFile, PsdError> {
    let mut r = Reader::new(bytes);
    if r.take(4)? != b"8BPS" {
        return bad("bad signature");
    }
    match r.u16()? {
        1 => {}
        2 => return Err(PsdError::Unsupported("PSB (large document) files".into())),
        v => return bad(format!("bad version {v}")),
    }
    r.skip(6)?;
    let channels = r.u16()? as usize;
    let height = r.u32()?;
    let width = r.u32()?;
    let depth = r.u16()?;
    let mode = r.u16()?;
    if depth != 8 {
        return Err(PsdError::Unsupported(format!(
            "{depth}-bit color; only 8 bits per channel is supported"
        )));
    }
    let color_mode = match mode {
        1 => PsdColorMode::Grayscale,
        3 => PsdColorMode::Rgb,
        m => {
            let n = match m {
                0 => "bitmap",
                2 => "indexed",
                4 => "CMYK",
                7 => "multichannel",
                8 => "duotone",
                9 => "Lab",
                _ => "unknown",
            };
            return Err(PsdError::Unsupported(format!(
                "{n} color mode ({m}); only RGB and grayscale are supported"
            )));
        }
    };
    if width == 0 || height == 0 || width > MAX_DIM || height > MAX_DIM {
        return bad(format!("bad canvas size {width}x{height}"));
    }
    r.block()?; // color mode data
    r.block()?; // image resources
    let layer_section = r.block()?;
    let mut out = PsdFile {
        width,
        height,
        color_mode,
        layers: Vec::new(),
        warnings: Vec::new(),
    };
    parse_layers(layer_section, &mut out)?;
    if out.layers.is_empty() {
        out.warnings
            .push("the file has no layers; imported its merged image".into());
        let rgba = merged_image(&mut r, width, height, channels, color_mode)?;
        out.layers.push(PsdLayer {
            name: "Background".into(),
            kind: PsdLayerKind::Pixel,
            depth: 0,
            visible: true,
            opacity: 255,
            blend_key: "norm".into(),
            clipping: false,
            x: 0,
            y: 0,
            width,
            height,
            rgba: Some(Arc::new(rgba)),
        });
    }
    Ok(out)
}

fn parse_layers(section: &[u8], out: &mut PsdFile) -> Result<(), PsdError> {
    if section.is_empty() {
        return Ok(());
    }
    let mut r = Reader::new(section);
    let info = r.block()?;
    if info.is_empty() {
        return Ok(());
    }
    let mut r = Reader::new(info);
    let count = r.i16()?;
    let n = count.unsigned_abs() as usize;
    let mut recs = Vec::with_capacity(n);
    for _ in 0..n {
        recs.push(parse_record(&mut r, out.color_mode, &mut out.warnings)?);
    }
    // Budget check before any pixel is decoded: a tiny file can declare many huge layers.
    let mut total: u64 = 0;
    for rec in &recs {
        let (w, h) = layer_size(rec);
        if rec.section != 0 || w == 0 || h == 0 {
            continue;
        }
        if w > MAX_DIM as u64 || h > MAX_DIM as u64 || w * h > MAX_PIXELS {
            return bad(format!("layer {:?} is too large", rec.name));
        }
        total += w * h * 4;
    }
    let canvas = out.width as u64 * out.height as u64 * 4;
    let limit = MAX_TOTAL_BYTES.min(canvas.saturating_mul(CANVAS_MULTIPLE) + BUDGET_SLACK);
    if total > limit {
        return bad(format!(
            "the layers declare {} MiB of pixels, more than the {} MiB allowed",
            total >> 20,
            limit >> 20
        ));
    }
    // Channel image data of every layer, in order. Only the color and alpha channels are
    // decoded, each once; user masks and unknown ids are skipped.
    let mut pixels: Vec<Option<Vec<u8>>> = Vec::with_capacity(n);
    for rec in &recs {
        let (w, h) = layer_size(rec);
        let is_group = rec.section != 0;
        let (w, h) = (w as usize, h as usize);
        let empty = is_group || w == 0 || h == 0;
        let gray = out.color_mode == PsdColorMode::Grayscale;
        let mut rgba = if empty {
            Vec::new()
        } else {
            vec![255u8; w * h * 4]
        };
        let mut seen = [false; 4]; // ids -1, 0, 1, 2
        for ch in &rec.channels {
            let data = r.take(ch.len)?;
            if empty {
                continue;
            }
            let wanted = match ch.id {
                -1 | 0 => true,
                1 | 2 => !gray,
                _ => false,
            };
            if !wanted || std::mem::replace(&mut seen[(ch.id + 1) as usize], true) {
                continue;
            }
            let plane = decode_channel(data, w, h)?;
            // Straight RGBA: R, G, B at 0..3, alpha at 3.
            let at = if ch.id == -1 { 3 } else { ch.id as usize };
            for (i, &v) in plane.iter().enumerate() {
                rgba[i * 4 + at] = v;
                if gray && ch.id == 0 {
                    rgba[i * 4 + 1] = v;
                    rgba[i * 4 + 2] = v;
                }
            }
        }
        if empty {
            pixels.push(None);
            continue;
        }
        if gray && !seen[1] {
            return bad(format!("layer {:?} lacks a gray channel", rec.name));
        }
        if !gray && !(seen[1] && seen[2] && seen[3]) {
            return bad(format!("layer {:?} lacks RGB channels", rec.name));
        }
        pixels.push(Some(rgba));
    }
    if recs.iter().any(|r| r.has_mask) {
        out.warnings
            .push("layer masks are ignored; layers are imported unmasked".into());
    }

    // Records are bottom to top; a divider (type 3) opens a group, a folder record closes it.
    enum Item {
        Layer(usize),
        Group(usize, Vec<Item>),
    }
    let mut stack: Vec<Vec<Item>> = vec![Vec::new()];
    for (i, rec) in recs.iter().enumerate() {
        match rec.section {
            3 => {
                if stack.len() > MAX_GROUP_DEPTH {
                    return bad(format!("groups are nested deeper than {MAX_GROUP_DEPTH}"));
                }
                stack.push(Vec::new());
            }
            1 | 2 => {
                if stack.len() > 1 {
                    let children = stack.pop().unwrap();
                    stack.last_mut().unwrap().push(Item::Group(i, children));
                } else {
                    out.warnings.push(format!(
                        "group {:?} has no matching end marker; imported empty",
                        rec.name
                    ));
                    stack.last_mut().unwrap().push(Item::Group(i, Vec::new()));
                }
            }
            _ => stack.last_mut().unwrap().push(Item::Layer(i)),
        }
    }
    while stack.len() > 1 {
        out.warnings
            .push("a group was never closed; its layers were moved to the parent".into());
        let items = stack.pop().unwrap();
        stack.last_mut().unwrap().extend(items);
    }
    fn flatten(
        items: Vec<Item>,
        depth: u16,
        recs: &[Record],
        pixels: &mut [Option<Vec<u8>>],
        out: &mut Vec<PsdLayer>,
    ) {
        for it in items {
            match it {
                Item::Layer(i) => {
                    let rec = &recs[i];
                    let (w, h) = (
                        (rec.right as i64 - rec.left as i64).max(0) as u32,
                        (rec.bottom as i64 - rec.top as i64).max(0) as u32,
                    );
                    let rgba = pixels[i].take().map(Arc::new);
                    out.push(PsdLayer {
                        name: rec.name.clone(),
                        kind: PsdLayerKind::Pixel,
                        depth,
                        visible: rec.visible,
                        opacity: rec.opacity,
                        blend_key: key_str(rec.blend_key),
                        clipping: rec.clipping,
                        x: rec.left,
                        y: rec.top,
                        width: if rgba.is_some() { w } else { 0 },
                        height: if rgba.is_some() { h } else { 0 },
                        rgba,
                    });
                }
                Item::Group(i, children) => {
                    let rec = &recs[i];
                    out.push(PsdLayer {
                        name: rec.name.clone(),
                        kind: PsdLayerKind::Group,
                        depth,
                        visible: rec.visible,
                        opacity: rec.opacity,
                        blend_key: key_str(rec.section_blend.unwrap_or(rec.blend_key)),
                        clipping: rec.clipping,
                        x: 0,
                        y: 0,
                        width: 0,
                        height: 0,
                        rgba: None,
                    });
                    flatten(children, depth + 1, recs, pixels, out);
                }
            }
        }
    }
    let top = stack.pop().unwrap();
    flatten(top, 0, &recs, &mut pixels, &mut out.layers);
    Ok(())
}

fn parse_record(
    r: &mut Reader,
    mode: PsdColorMode,
    warnings: &mut Vec<String>,
) -> Result<Record, PsdError> {
    let top = r.i32()?;
    let left = r.i32()?;
    let bottom = r.i32()?;
    let right = r.i32()?;
    let nch = r.u16()? as usize;
    if nch > 56 {
        return bad("too many channels in a layer");
    }
    let mut channels = Vec::with_capacity(nch);
    for _ in 0..nch {
        let id = r.i16()?;
        let len = r.u32()? as usize;
        channels.push(ChannelInfo { id, len });
    }
    if r.take(4)? != b"8BIM" {
        return bad("bad blend mode signature");
    }
    let blend_key = r.four()?;
    let opacity = r.u8()?;
    let clipping = r.u8()? != 0;
    let flags = r.u8()?;
    r.skip(1)?;
    let extra = r.block()?;
    let mut e = Reader::new(extra);
    let mask = e.block()?;
    e.block()?; // blending ranges
    let pascal_len = e.u8()? as usize;
    let pascal = e.take(pascal_len)?;
    // Pascal string including its length byte is padded to a multiple of 4.
    e.skip((4 - (1 + pascal_len) % 4) % 4)?;
    let mut name: String = pascal.iter().map(|&b| b as char).collect();
    let mut section = 0;
    let mut section_blend = None;
    let mut unicode = None;
    while e.left() >= 12 {
        let sig = e.four()?;
        if &sig != b"8BIM" && &sig != b"8B64" {
            break;
        }
        let key = e.four()?;
        let len = e.u32()? as usize;
        let Ok(data) = e.take(len) else { break };
        match &key {
            b"luni" => unicode = parse_luni(data),
            b"lsct" | b"lsdk" if data.len() >= 4 => {
                section = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
                if section > 3 {
                    warnings.push(format!("unknown section type {section}"));
                    section = 0;
                }
                if data.len() >= 12 && &data[4..8] == b"8BIM" {
                    section_blend = Some([data[8], data[9], data[10], data[11]]);
                }
            }
            _ => {}
        }
        // Block lengths are padded; accept even or 4-byte padding.
        for pad in [0usize, len % 2, (4 - len % 4) % 4] {
            if e.left() >= pad + 4 {
                let s = &e.d[e.p + pad..e.p + pad + 4];
                if s == b"8BIM" || s == b"8B64" {
                    e.skip(pad)?;
                    break;
                }
            }
        }
    }
    if let Some(u) = unicode {
        name = u;
    }
    if section == 3 && name.is_empty() {
        name = "</Layer group>".into();
    }
    let _ = mode;
    Ok(Record {
        top,
        left,
        bottom,
        right,
        channels,
        blend_key,
        opacity,
        clipping,
        visible: flags & 2 == 0,
        name,
        section,
        section_blend,
        has_mask: mask.len() >= 18 && section == 0,
    })
}

/// `luni`: u32 length in UTF-16 code units, then big-endian UTF-16.
fn parse_luni(data: &[u8]) -> Option<String> {
    if data.len() < 4 {
        return None;
    }
    let n = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
    let avail = (data.len() - 4) / 2;
    let n = n.min(avail);
    let units: Vec<u16> = (0..n)
        .map(|i| u16::from_be_bytes([data[4 + i * 2], data[5 + i * 2]]))
        .take_while(|&u| u != 0)
        .collect();
    Some(String::from_utf16_lossy(&units))
}

/// Decode one channel of a layer: u16 compression, then the data.
fn decode_channel(data: &[u8], w: usize, h: usize) -> Result<Vec<u8>, PsdError> {
    if data.len() < 2 {
        return bad("channel data too short");
    }
    let comp = u16::from_be_bytes([data[0], data[1]]);
    let body = &data[2..];
    match comp {
        0 => {
            if body.len() < w * h {
                return bad("raw channel data too short");
            }
            Ok(body[..w * h].to_vec())
        }
        1 => {
            let table = h * 2;
            if body.len() < table {
                return bad("RLE row table too short");
            }
            let counts: Vec<usize> = (0..h)
                .map(|i| u16::from_be_bytes([body[i * 2], body[i * 2 + 1]]) as usize)
                .collect();
            unpack_rows(&body[table..], &counts, w)
        }
        2 | 3 => {
            let mut z = Vec::with_capacity((w * h).min(body.len().saturating_mul(1032)));
            ZlibDecoder::new(body)
                .take((w * h) as u64)
                .read_to_end(&mut z)
                .map_err(|e| PsdError::Malformed(format!("zip channel: {e}")))?;
            if z.len() < w * h {
                return bad("zip channel data too short");
            }
            if comp == 3 {
                for row in z.chunks_mut(w) {
                    for x in 1..row.len() {
                        row[x] = row[x].wrapping_add(row[x - 1]);
                    }
                }
            }
            Ok(z)
        }
        c => bad(format!("unknown channel compression {c}")),
    }
}

/// PackBits-decode `counts.len()` rows of `w` bytes each.
fn unpack_rows(mut data: &[u8], counts: &[usize], w: usize) -> Result<Vec<u8>, PsdError> {
    // A PackBits byte expands at most 128 times.
    let mut out = Vec::with_capacity((w * counts.len()).min(data.len().saturating_mul(128)));
    for &c in counts {
        if data.len() < c {
            return bad("RLE data too short");
        }
        let (row, rest) = data.split_at(c);
        data = rest;
        let start = out.len();
        let mut i = 0;
        while i < row.len() && out.len() - start < w {
            let n = row[i] as i8;
            i += 1;
            if n >= 0 {
                let len = n as usize + 1;
                if i + len > row.len() {
                    return bad("RLE literal run overruns row");
                }
                out.extend_from_slice(&row[i..i + len]);
                i += len;
            } else if n != -128 {
                let len = 1 - n as isize;
                let Some(&b) = row.get(i) else {
                    return bad("RLE repeat run overruns row");
                };
                i += 1;
                out.extend(std::iter::repeat_n(b, len as usize));
            }
        }
        if out.len() - start != w {
            return bad("RLE row has the wrong length");
        }
    }
    Ok(out)
}

/// The merged (flattened) image that follows the layer section.
fn merged_image(
    r: &mut Reader,
    w: u32,
    h: u32,
    channels: usize,
    mode: PsdColorMode,
) -> Result<Vec<u8>, PsdError> {
    let (w, h) = (w as usize, h as usize);
    if (w as u64) * (h as u64) > MAX_PIXELS {
        return bad("canvas is too large");
    }
    let need = match mode {
        PsdColorMode::Rgb => 3,
        PsdColorMode::Grayscale => 1,
    };
    if channels < need {
        return bad("too few channels");
    }
    if channels > 56 {
        return bad("too many channels");
    }
    // Decode the color channels and, if present, the first extra channel as alpha.
    let used = channels.min(need + 1);
    let comp = r.u16()?;
    let mut planes: Vec<Vec<u8>> = Vec::with_capacity(used);
    match comp {
        0 => {
            for c in 0..channels {
                let s = r.take(w * h)?;
                if c < used {
                    planes.push(s.to_vec());
                }
            }
        }
        1 => {
            let counts: Vec<usize> = (0..channels * h)
                .map(|_| r.u16().map(|c| c as usize))
                .collect::<Result<_, _>>()?;
            for (c, rows) in counts.chunks(h).enumerate() {
                let total: usize = rows.iter().sum();
                let data = r.take(total)?;
                if c < used {
                    planes.push(unpack_rows(data, rows, w)?);
                }
            }
        }
        c => {
            return Err(PsdError::Unsupported(format!(
                "merged image compression {c}"
            )));
        }
    }
    let mut rgba = vec![255u8; w * h * 4];
    for i in 0..w * h {
        match mode {
            PsdColorMode::Rgb => {
                for c in 0..3 {
                    rgba[i * 4 + c] = planes[c][i];
                }
            }
            PsdColorMode::Grayscale => {
                for c in 0..3 {
                    rgba[i * 4 + c] = planes[0][i];
                }
            }
        }
        if used > need {
            rgba[i * 4 + 3] = planes[need][i];
        }
    }
    Ok(rgba)
}
