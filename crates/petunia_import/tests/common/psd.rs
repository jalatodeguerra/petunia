//! Test-only PSD writer, so fixtures are built in code.
#![allow(dead_code)]

use std::io::Write;

use flate2::Compression;
use flate2::write::ZlibEncoder;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Comp {
    Raw,
    Rle,
    Zip,
}

#[derive(Clone)]
pub struct PsdRec {
    pub name: String,
    /// Also write a `luni` block (Pascal name then holds an ASCII fallback).
    pub unicode: bool,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// `w * h * 4` straight RGBA; empty for groups.
    pub rgba: Vec<u8>,
    pub opacity: u8,
    pub blend: [u8; 4],
    pub clip: bool,
    pub visible: bool,
    /// 0 pixel layer, 1 open folder, 3 divider.
    pub section: u32,
    pub comp: Comp,
    /// Write an extra user-mask channel (-2).
    pub mask_channel: bool,
}

pub fn pixel(name: &str, x: i32, y: i32, w: u32, h: u32, color: [u8; 4]) -> PsdRec {
    PsdRec {
        name: name.into(),
        unicode: false,
        x,
        y,
        w,
        h,
        rgba: color
            .iter()
            .copied()
            .cycle()
            .take((w * h * 4) as usize)
            .collect(),
        opacity: 255,
        blend: *b"norm",
        clip: false,
        visible: true,
        section: 0,
        comp: Comp::Rle,
        mask_channel: false,
    }
}

/// Opens a group (the end divider; records are bottom to top).
pub fn group_begin() -> PsdRec {
    PsdRec {
        name: "</Layer group>".into(),
        section: 3,
        w: 0,
        h: 0,
        rgba: vec![],
        blend: *b"norm",
        ..pixel("", 0, 0, 0, 0, [0; 4])
    }
}

/// Closes a group opened by [`group_begin`]; this is the folder record that names it.
pub fn group_end(name: &str) -> PsdRec {
    PsdRec {
        name: name.into(),
        section: 1,
        blend: *b"pass",
        ..group_begin()
    }
}

#[derive(Clone)]
pub struct PsdEnc {
    pub w: u32,
    pub h: u32,
    pub depth: u16,
    pub mode: u16,
    pub recs: Vec<PsdRec>,
    /// 1 = PSD, 2 = PSB.
    pub version: u16,
}

impl PsdEnc {
    pub fn new(w: u32, h: u32) -> Self {
        PsdEnc {
            w,
            h,
            depth: 8,
            mode: 3,
            recs: Vec::new(),
            version: 1,
        }
    }
}

fn u16b(o: &mut Vec<u8>, v: u16) {
    o.extend(v.to_be_bytes());
}
fn u32b(o: &mut Vec<u8>, v: u32) {
    o.extend(v.to_be_bytes());
}

pub fn packbits(row: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < row.len() {
        let mut run = 1;
        while i + run < row.len() && row[i + run] == row[i] && run < 128 {
            run += 1;
        }
        if run >= 3 {
            out.push((1i16 - run as i16) as i8 as u8);
            out.push(row[i]);
            i += run;
        } else {
            let start = i;
            while i < row.len() && i - start < 128 {
                if i + 2 < row.len() && row[i] == row[i + 1] && row[i] == row[i + 2] {
                    break;
                }
                i += 1;
            }
            out.push((i - start - 1) as u8);
            out.extend(&row[start..i]);
        }
    }
    out
}

fn channel(plane: &[u8], w: u32, h: u32, comp: Comp) -> Vec<u8> {
    let mut o = Vec::new();
    match comp {
        Comp::Raw => {
            u16b(&mut o, 0);
            o.extend(plane);
        }
        Comp::Rle => {
            u16b(&mut o, 1);
            let rows: Vec<Vec<u8>> = plane.chunks(w as usize).map(packbits).collect();
            assert_eq!(rows.len(), h as usize);
            for r in &rows {
                u16b(&mut o, r.len() as u16);
            }
            for r in rows {
                o.extend(r);
            }
        }
        Comp::Zip => {
            u16b(&mut o, 2);
            let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
            z.write_all(plane).unwrap();
            o.extend(z.finish().unwrap());
        }
    }
    o
}

impl PsdEnc {
    pub fn encode(&self) -> Vec<u8> {
        let mut o = Vec::new();
        o.extend(b"8BPS");
        u16b(&mut o, self.version);
        o.extend([0u8; 6]);
        u16b(&mut o, 4);
        u32b(&mut o, self.h);
        u32b(&mut o, self.w);
        u16b(&mut o, self.depth);
        u16b(&mut o, self.mode);
        u32b(&mut o, 0); // color mode data
        u32b(&mut o, 0); // image resources

        let mut records = Vec::new();
        let mut data = Vec::new();
        for r in &self.recs {
            let area = (r.w * r.h) as usize;
            let mut chans: Vec<(i16, Vec<u8>)> = Vec::new();
            let planes: Vec<(i16, Vec<u8>)> = if r.section != 0 || area == 0 {
                [-1i16, 0, 1, 2].iter().map(|&i| (i, Vec::new())).collect()
            } else if self.mode == 1 {
                vec![
                    (-1, (0..area).map(|i| r.rgba[i * 4 + 3]).collect()),
                    (0, (0..area).map(|i| r.rgba[i * 4]).collect()),
                ]
            } else {
                let mut v = vec![(-1i16, (0..area).map(|i| r.rgba[i * 4 + 3]).collect())];
                for c in 0..3 {
                    v.push((c as i16, (0..area).map(|i| r.rgba[i * 4 + c]).collect()));
                }
                if r.mask_channel {
                    v.push((-2, vec![0x80; area]));
                }
                v
            };
            for (id, p) in planes {
                let bytes = if p.is_empty() {
                    let mut e = Vec::new();
                    u16b(&mut e, 0);
                    e
                } else {
                    channel(&p, r.w, r.h, r.comp)
                };
                chans.push((id, bytes));
            }
            u32b(&mut records, r.y as u32);
            u32b(&mut records, r.x as u32);
            u32b(&mut records, (r.y + r.h as i32) as u32);
            u32b(&mut records, (r.x + r.w as i32) as u32);
            u16b(&mut records, chans.len() as u16);
            for (id, b) in &chans {
                u16b(&mut records, *id as u16);
                u32b(&mut records, b.len() as u32);
            }
            records.extend(b"8BIM");
            records.extend(r.blend);
            records.push(r.opacity);
            records.push(r.clip as u8);
            records.push(if r.visible { 0 } else { 2 });
            records.push(0);
            let mut extra = Vec::new();
            if r.mask_channel {
                u32b(&mut extra, 20);
                extra.extend([0u8; 20]);
            } else {
                u32b(&mut extra, 0);
            }
            u32b(&mut extra, 0); // blending ranges
            let ascii: Vec<u8> = r
                .name
                .chars()
                .map(|c| if c.is_ascii() { c as u8 } else { b'?' })
                .take(255)
                .collect();
            extra.push(ascii.len() as u8);
            extra.extend(&ascii);
            // Pad (length byte + string) to 4.
            let pad = (4 - (1 + ascii.len()) % 4) % 4;
            extra.extend(vec![0u8; pad]);
            if r.unicode {
                let units: Vec<u16> = r.name.encode_utf16().collect();
                let mut b = Vec::new();
                u32b(&mut b, units.len() as u32);
                for u in &units {
                    u16b(&mut b, *u);
                }
                extra.extend(b"8BIM");
                extra.extend(b"luni");
                u32b(&mut extra, b.len() as u32);
                extra.extend(&b);
                if b.len() % 2 == 1 {
                    extra.push(0);
                }
            }
            if r.section != 0 {
                extra.extend(b"8BIM");
                extra.extend(b"lsct");
                u32b(&mut extra, 4);
                u32b(&mut extra, r.section);
            }
            u32b(&mut records, extra.len() as u32);
            records.extend(extra);
            for (_, b) in chans {
                data.extend(b);
            }
        }
        let mut info = Vec::new();
        u16b(&mut info, self.recs.len() as u16);
        info.extend(records);
        info.extend(data);
        if info.len() % 2 == 1 {
            info.push(0);
        }
        let mut section = Vec::new();
        u32b(&mut section, info.len() as u32);
        section.extend(info);
        u32b(&mut section, 0); // global layer mask info
        u32b(&mut o, section.len() as u32);
        o.extend(section);
        // Merged image: raw, black.
        u16b(&mut o, 0);
        o.extend(vec![0u8; (self.w * self.h * 4) as usize]);
        o
    }

    /// A file with no layer info, only a merged RLE image of one color.
    pub fn encode_flat(&self, rgb: [u8; 3]) -> Vec<u8> {
        let mut o = Vec::new();
        o.extend(b"8BPS");
        u16b(&mut o, 1);
        o.extend([0u8; 6]);
        u16b(&mut o, 3);
        u32b(&mut o, self.h);
        u32b(&mut o, self.w);
        u16b(&mut o, 8);
        u16b(&mut o, 3);
        u32b(&mut o, 0);
        u32b(&mut o, 0);
        u32b(&mut o, 0);
        u16b(&mut o, 1);
        let rows: Vec<Vec<u8>> = (0..3)
            .flat_map(|c| (0..self.h).map(move |_| (c, ())))
            .map(|(c, _)| packbits(&vec![rgb[c]; self.w as usize]))
            .collect();
        for r in &rows {
            u16b(&mut o, r.len() as u16);
        }
        for r in rows {
            o.extend(r);
        }
        o
    }
}
