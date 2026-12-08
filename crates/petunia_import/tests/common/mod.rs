//! Test-only Aseprite encoder, so fixtures are built in code.
#![allow(dead_code)]

use std::io::Write;

use flate2::Compression;
use flate2::write::ZlibEncoder;

#[derive(Clone)]
pub struct EncLayer {
    pub name: String,
    /// 0 image, 1 group, 2 tilemap
    pub kind: u16,
    pub level: u16,
    pub flags: u16,
    pub opacity: u8,
    pub blend: u16,
}

pub fn layer(name: &str, level: u16) -> EncLayer {
    EncLayer {
        name: name.into(),
        kind: 0,
        level,
        flags: 3,
        opacity: 255,
        blend: 0,
    }
}

pub fn group(name: &str, level: u16) -> EncLayer {
    EncLayer {
        kind: 1,
        ..layer(name, level)
    }
}

#[derive(Clone)]
pub enum CelKind {
    Raw,
    Compressed,
    /// Link to the same layer's cel in this frame.
    Linked(u16),
}

#[derive(Clone)]
pub struct EncCel {
    pub layer: u16,
    pub x: i16,
    pub y: i16,
    pub opacity: u8,
    pub kind: CelKind,
    pub w: u16,
    pub h: u16,
    /// Native pixel bytes (RGBA, grayscale+alpha or indices).
    pub data: Vec<u8>,
}

pub fn cel(layer: u16, kind: CelKind, w: u16, h: u16, data: Vec<u8>) -> EncCel {
    EncCel {
        layer,
        x: 0,
        y: 0,
        opacity: 255,
        kind,
        w,
        h,
        data,
    }
}

pub fn linked(layer: u16, frame: u16) -> EncCel {
    cel(layer, CelKind::Linked(frame), 0, 0, vec![])
}

/// `w*h` pixels of one RGBA colour.
pub fn solid(w: u16, h: u16, rgba: [u8; 4]) -> Vec<u8> {
    (0..w as usize * h as usize).flat_map(|_| rgba).collect()
}

#[derive(Clone, Default)]
pub struct EncFrame {
    pub duration: u16,
    pub cels: Vec<EncCel>,
}

#[derive(Clone)]
pub struct Enc {
    pub depth: u16,
    pub width: u16,
    pub height: u16,
    pub transparent_index: u8,
    /// New palette chunk (0x2019) when set.
    pub palette: Option<Vec<[u8; 4]>>,
    /// Old palette chunk (0x0004) when set.
    pub old_palette: Option<Vec<[u8; 3]>>,
    pub layer_opacity_flag: bool,
    pub layers: Vec<EncLayer>,
    pub frames: Vec<EncFrame>,
    /// name, from, to, direction, repeat
    pub tags: Vec<(String, u16, u16, u8, u16)>,
}

impl Enc {
    pub fn new(width: u16, height: u16) -> Self {
        Enc {
            depth: 32,
            width,
            height,
            transparent_index: 0,
            palette: None,
            old_palette: None,
            layer_opacity_flag: true,
            layers: Vec::new(),
            frames: Vec::new(),
            tags: Vec::new(),
        }
    }
}

fn w16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}
fn w32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}
fn wstr(v: &mut Vec<u8>, s: &str) {
    w16(v, s.len() as u16);
    v.extend_from_slice(s.as_bytes());
}
fn chunk(ty: u16, data: Vec<u8>) -> Vec<u8> {
    let mut c = Vec::new();
    w32(&mut c, data.len() as u32 + 6);
    w16(&mut c, ty);
    c.extend(data);
    c
}

impl Enc {
    pub fn encode(&self) -> Vec<u8> {
        let mut body = Vec::new();
        for (fi, f) in self.frames.iter().enumerate() {
            let mut chunks: Vec<Vec<u8>> = Vec::new();
            if fi == 0 {
                if let Some(p) = &self.palette {
                    let mut d = Vec::new();
                    w32(&mut d, p.len() as u32);
                    w32(&mut d, 0);
                    w32(&mut d, p.len() as u32 - 1);
                    d.extend([0; 8]);
                    for c in p {
                        w16(&mut d, 0);
                        d.extend(c);
                    }
                    chunks.push(chunk(0x2019, d));
                }
                if let Some(p) = &self.old_palette {
                    let mut d = Vec::new();
                    w16(&mut d, 1);
                    d.push(0);
                    d.push(p.len() as u8);
                    for c in p {
                        d.extend(c);
                    }
                    chunks.push(chunk(0x0004, d));
                }
                for l in &self.layers {
                    let mut d = Vec::new();
                    w16(&mut d, l.flags);
                    w16(&mut d, l.kind);
                    w16(&mut d, l.level);
                    w16(&mut d, 0);
                    w16(&mut d, 0);
                    w16(&mut d, l.blend);
                    d.push(l.opacity);
                    d.extend([0; 3]);
                    wstr(&mut d, &l.name);
                    if l.kind == 2 {
                        w32(&mut d, 0);
                    }
                    chunks.push(chunk(0x2004, d));
                }
                if !self.tags.is_empty() {
                    let mut d = Vec::new();
                    w16(&mut d, self.tags.len() as u16);
                    d.extend([0; 8]);
                    for (name, from, to, dir, repeat) in &self.tags {
                        w16(&mut d, *from);
                        w16(&mut d, *to);
                        d.push(*dir);
                        w16(&mut d, *repeat);
                        d.extend([0; 6]);
                        d.extend([0; 3]);
                        d.push(0);
                        wstr(&mut d, name);
                    }
                    chunks.push(chunk(0x2018, d));
                }
            }
            for c in &f.cels {
                let mut d = Vec::new();
                w16(&mut d, c.layer);
                w16(&mut d, c.x as u16);
                w16(&mut d, c.y as u16);
                d.push(c.opacity);
                let ty = match c.kind {
                    CelKind::Raw => 0,
                    CelKind::Linked(_) => 1,
                    CelKind::Compressed => 2,
                };
                w16(&mut d, ty);
                w16(&mut d, 0);
                d.extend([0; 5]);
                match &c.kind {
                    CelKind::Raw => {
                        w16(&mut d, c.w);
                        w16(&mut d, c.h);
                        d.extend(&c.data);
                    }
                    CelKind::Linked(fr) => w16(&mut d, *fr),
                    CelKind::Compressed => {
                        w16(&mut d, c.w);
                        w16(&mut d, c.h);
                        let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
                        z.write_all(&c.data).unwrap();
                        d.extend(z.finish().unwrap());
                    }
                }
                chunks.push(chunk(0x2005, d));
            }
            let mut fr = Vec::new();
            let size: usize = 16 + chunks.iter().map(|c| c.len()).sum::<usize>();
            w32(&mut fr, size as u32);
            w16(&mut fr, 0xF1FA);
            w16(&mut fr, chunks.len() as u16);
            w16(&mut fr, f.duration);
            fr.extend([0; 2]);
            w32(&mut fr, chunks.len() as u32);
            for c in chunks {
                fr.extend(c);
            }
            body.extend(fr);
        }
        let mut out = Vec::new();
        w32(&mut out, 128 + body.len() as u32);
        w16(&mut out, 0xA5E0);
        w16(&mut out, self.frames.len() as u16);
        w16(&mut out, self.width);
        w16(&mut out, self.height);
        w16(&mut out, self.depth);
        w32(&mut out, if self.layer_opacity_flag { 1 } else { 0 });
        w16(&mut out, 100);
        out.extend([0; 8]);
        out.push(self.transparent_index);
        out.extend([0; 3]);
        w16(&mut out, 256);
        out.push(1);
        out.push(1);
        out.extend([0; 8]);
        out.extend([0; 84]);
        assert_eq!(out.len(), 128);
        out.extend(body);
        out
    }
}

pub mod psd;
