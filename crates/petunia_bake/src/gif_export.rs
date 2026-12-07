//! Animated GIF export.
//!
//! One global palette for the whole clip. When the frames use at most 256 colours (255 plus one
//! transparent index if any pixel is transparent) the palette is exact, sorted by colour. Otherwise a
//! deterministic median-cut quantiser picks it and pixels map to the nearest entry (no dithering).
//! Transparency is 1 bit: pixels with alpha below `alpha_threshold` are transparent, all
//! others opaque. Frame delays use GIF's 10 ms unit; boundaries are rounded cumulatively so the
//! total duration never drifts. Every frame is a full canvas that is cleared before the next.

use std::borrow::Cow;
use std::collections::BTreeMap;

use gif::{DisposalMethod, Encoder, Frame, Repeat};

use crate::error::BakeError;
use crate::render::RenderedClip;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct GifOptions {
    /// Loop forever (the default) or play once.
    pub loop_forever: bool,
    /// Pixels with alpha below this are transparent.
    pub alpha_threshold: u8,
}

impl Default for GifOptions {
    fn default() -> Self {
        Self {
            loop_forever: true,
            alpha_threshold: 128,
        }
    }
}

type Rgb = [u8; 3];

fn median_cut(colors: &[(Rgb, u64)], n: usize) -> Vec<Rgb> {
    let mut boxes: Vec<Vec<(Rgb, u64)>> = vec![colors.to_vec()];
    let range = |b: &[(Rgb, u64)], ch: usize| {
        let lo = b.iter().map(|c| c.0[ch]).min().unwrap_or(0);
        let hi = b.iter().map(|c| c.0[ch]).max().unwrap_or(0);
        hi - lo
    };
    while boxes.len() < n {
        // Split the box with the widest colour range (ties: the earliest box).
        let mut pick: Option<(usize, u8, usize)> = None;
        for (i, b) in boxes.iter().enumerate() {
            if b.len() < 2 {
                continue;
            }
            let (ch, r) = (0..3)
                .map(|c| (c, range(b, c)))
                .fold((0, 0), |a, c| if c.1 > a.1 { c } else { a });
            if pick.is_none_or(|p| r > p.1) {
                pick = Some((i, r, ch));
            }
        }
        let Some((bi, _, ch)) = pick else { break };
        let mut b = std::mem::take(&mut boxes[bi]);
        b.sort_by_key(|(c, _)| (c[ch], c[(ch + 1) % 3], c[(ch + 2) % 3]));
        let total: u64 = b.iter().map(|c| c.1).sum();
        let (mut acc, mut cut) = (0u64, 1usize);
        for (i, c) in b.iter().enumerate() {
            acc += c.1;
            if acc * 2 >= total {
                cut = (i + 1).clamp(1, b.len() - 1);
                break;
            }
        }
        let hi = b.split_off(cut);
        boxes[bi] = b;
        boxes.push(hi);
    }
    boxes
        .iter()
        .filter(|b| !b.is_empty())
        .map(|b| {
            let total: u64 = b.iter().map(|c| c.1).sum::<u64>().max(1);
            let avg = |ch: usize| {
                let s: u64 = b.iter().map(|c| c.0[ch] as u64 * c.1).sum();
                ((s + total / 2) / total) as u8
            };
            [avg(0), avg(1), avg(2)]
        })
        .collect()
}

fn nearest(palette: &[Rgb], c: Rgb) -> u8 {
    let mut best = (u32::MAX, 0usize);
    for (i, p) in palette.iter().enumerate() {
        let d: u32 = (0..3)
            .map(|k| {
                let d = p[k] as i32 - c[k] as i32;
                (d * d) as u32
            })
            .sum();
        if d < best.0 {
            best = (d, i);
        }
    }
    best.1 as u8
}

/// Encode one clip as an animated GIF.
pub fn encode_gif(clip: &RenderedClip, opts: &GifOptions) -> Result<Vec<u8>, BakeError> {
    if clip.frames.is_empty() {
        return Err(BakeError::Invalid("clip has no frames".into()));
    }
    let (w, h) = clip.frame_size();
    if w == 0 || h == 0 || w > u16::MAX as u32 || h > u16::MAX as u32 {
        return Err(BakeError::TooLarge(format!(
            "gif frames of {w}x{h} are outside 1..=65535"
        )));
    }
    let thr = opts.alpha_threshold;
    let mut counts: BTreeMap<Rgb, u64> = BTreeMap::new();
    let mut any_transparent = false;
    for f in &clip.frames {
        for px in f.image.data.chunks_exact(4) {
            if px[3] < thr {
                any_transparent = true;
            } else {
                *counts.entry([px[0], px[1], px[2]]).or_default() += 1;
            }
        }
    }
    let max_colors = if any_transparent { 255 } else { 256 };
    let mut palette: Vec<Rgb> = if counts.len() <= max_colors {
        counts.keys().copied().collect()
    } else {
        let list: Vec<(Rgb, u64)> = counts.iter().map(|(c, n)| (*c, *n)).collect();
        median_cut(&list, max_colors)
    };
    if palette.is_empty() {
        palette.push([0, 0, 0]);
    }
    let transparent_index = any_transparent.then_some(palette.len() as u8);
    let mut table: Vec<Rgb> = palette.clone();
    if any_transparent {
        table.push([0, 0, 0]);
    }
    let size = table.len().next_power_of_two().max(2);
    table.resize(size, [0, 0, 0]);
    let flat: Vec<u8> = table.iter().flatten().copied().collect();

    let exact = counts.len() <= max_colors;
    let mut cache: BTreeMap<Rgb, u8> = BTreeMap::new();
    if exact {
        for (i, c) in palette.iter().enumerate() {
            cache.insert(*c, i as u8);
        }
    }

    let mut out = Vec::new();
    {
        let mut enc = Encoder::new(&mut out, w as u16, h as u16, &flat)
            .map_err(|e| BakeError::Gif(e.to_string()))?;
        enc.set_repeat(if opts.loop_forever {
            Repeat::Infinite
        } else {
            Repeat::Finite(0)
        })
        .map_err(|e| BakeError::Gif(e.to_string()))?;
        let mut emitted_cs: i64 = 0;
        for f in &clip.frames {
            let mut idx = Vec::with_capacity(w as usize * h as usize);
            for px in f.image.data.chunks_exact(4) {
                if px[3] < thr {
                    idx.push(transparent_index.unwrap_or(0));
                } else {
                    let c = [px[0], px[1], px[2]];
                    let i = *cache.entry(c).or_insert_with(|| nearest(&palette, c));
                    idx.push(i);
                }
            }
            let target = (f.end.0 + 30).div_euclid(60);
            let delay = (target - emitted_cs).clamp(1, u16::MAX as i64);
            emitted_cs += delay;
            let frame = Frame {
                width: w as u16,
                height: h as u16,
                buffer: Cow::Owned(idx),
                transparent: transparent_index,
                delay: delay as u16,
                dispose: DisposalMethod::Background,
                ..Frame::default()
            };
            enc.write_frame(&frame)
                .map_err(|e| BakeError::Gif(e.to_string()))?;
        }
    }
    Ok(out)
}
