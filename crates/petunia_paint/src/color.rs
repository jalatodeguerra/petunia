//! Colour helpers for a colour wheel UI. Everything is straight-alpha sRGB, `[r, g, b, a]` bytes.

use serde::{Deserialize, Serialize};

/// Straight-alpha sRGB, 8 bits per channel.
pub type Rgba = [u8; 4];

/// Hue in degrees `[0, 360)`, saturation and value in `[0, 1]`.
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Hsv {
    pub h: f32,
    pub s: f32,
    pub v: f32,
}

/// Hue in degrees `[0, 360)`, saturation and lightness in `[0, 1]`.
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Hsl {
    pub h: f32,
    pub s: f32,
    pub l: f32,
}

fn hue_of(r: f32, g: f32, b: f32, max: f32, delta: f32) -> f32 {
    if delta <= 0.0 {
        return 0.0;
    }
    let h = if max == r {
        ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    (h * 60.0).rem_euclid(360.0)
}

fn unit(c: u8) -> f32 {
    c as f32 / 255.0
}

fn byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

pub fn rgb_to_hsv(rgb: [u8; 3]) -> Hsv {
    let (r, g, b) = (unit(rgb[0]), unit(rgb[1]), unit(rgb[2]));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    Hsv {
        h: hue_of(r, g, b, max, delta),
        s: if max <= 0.0 { 0.0 } else { delta / max },
        v: max,
    }
}

fn from_chroma(h: f32, c: f32, m: f32) -> [u8; 3] {
    let hp = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [byte(r + m), byte(g + m), byte(b + m)]
}

pub fn hsv_to_rgb(c: Hsv) -> [u8; 3] {
    let s = c.s.clamp(0.0, 1.0);
    let v = c.v.clamp(0.0, 1.0);
    let chroma = v * s;
    from_chroma(c.h, chroma, v - chroma)
}

pub fn rgb_to_hsl(rgb: [u8; 3]) -> Hsl {
    let (r, g, b) = (unit(rgb[0]), unit(rgb[1]), unit(rgb[2]));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let l = (max + min) * 0.5;
    let s = if delta <= 0.0 {
        0.0
    } else {
        delta / (1.0 - (2.0 * l - 1.0).abs())
    };
    Hsl {
        h: hue_of(r, g, b, max, delta),
        s,
        l,
    }
}

pub fn hsl_to_rgb(c: Hsl) -> [u8; 3] {
    let s = c.s.clamp(0.0, 1.0);
    let l = c.l.clamp(0.0, 1.0);
    let chroma = (1.0 - (2.0 * l - 1.0).abs()) * s;
    from_chroma(c.h, chroma, l - chroma * 0.5)
}

/// Parse `#RGB`, `#RGBA`, `#RRGGBB` or `#RRGGBBAA` (the `#` is optional, case is ignored).
pub fn parse_hex(s: &str) -> Option<Rgba> {
    let s = s.trim();
    let s = s.strip_prefix('#').unwrap_or(s);
    if !s.is_ascii() {
        return None;
    }
    let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let b = s.as_bytes();
    match b.len() {
        3 | 4 => {
            let mut out = [0, 0, 0, 255];
            for (i, &c) in b.iter().enumerate() {
                let d = digit(c)?;
                out[i] = d * 17;
            }
            Some(out)
        }
        6 | 8 => {
            let mut out = [0, 0, 0, 255];
            for (i, pair) in b.chunks(2).enumerate() {
                out[i] = digit(pair[0])? * 16 + digit(pair[1])?;
            }
            Some(out)
        }
        _ => None,
    }
}

/// `#rrggbb`, or `#rrggbbaa` when the colour is not fully opaque.
pub fn format_hex(c: Rgba) -> String {
    if c[3] == 255 {
        format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
    } else {
        format!("#{:02x}{:02x}{:02x}{:02x}", c[0], c[1], c[2], c[3])
    }
}

/// Per-user colour state: foreground, background and the most recently used colours.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ColorState {
    pub foreground: Rgba,
    pub background: Rgba,
    /// Most recent first, no duplicates.
    pub recent: Vec<Rgba>,
    pub max_recent: usize,
}

impl Default for ColorState {
    fn default() -> Self {
        Self {
            foreground: [0, 0, 0, 255],
            background: [255, 255, 255, 255],
            recent: Vec::new(),
            max_recent: 32,
        }
    }
}

impl ColorState {
    pub fn set_foreground(&mut self, c: Rgba) {
        self.foreground = c;
        self.push_recent(c);
    }

    pub fn set_background(&mut self, c: Rgba) {
        self.background = c;
        self.push_recent(c);
    }

    pub fn swap(&mut self) {
        std::mem::swap(&mut self.foreground, &mut self.background);
    }

    /// Move `c` to the front of the recent list, dropping the oldest entries past `max_recent`.
    pub fn push_recent(&mut self, c: Rgba) {
        self.recent.retain(|r| *r != c);
        self.recent.insert(0, c);
        self.recent.truncate(self.max_recent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_round_trip_all_grays_and_samples() {
        for r in (0..=255u16).step_by(5) {
            for g in (0..=255u16).step_by(5) {
                for b in (0..=255u16).step_by(5) {
                    let rgb = [r as u8, g as u8, b as u8];
                    assert_eq!(hsv_to_rgb(rgb_to_hsv(rgb)), rgb);
                    assert_eq!(hsl_to_rgb(rgb_to_hsl(rgb)), rgb);
                }
            }
        }
    }

    #[test]
    fn known_values() {
        let red = rgb_to_hsv([255, 0, 0]);
        assert_eq!((red.h, red.s, red.v), (0.0, 1.0, 1.0));
        let g = rgb_to_hsv([0, 255, 0]);
        assert_eq!(g.h, 120.0);
        let b = rgb_to_hsl([0, 0, 255]);
        assert_eq!((b.h, b.s, b.l), (240.0, 1.0, 0.5));
        assert_eq!(
            hsv_to_rgb(Hsv {
                h: 360.0,
                s: 1.0,
                v: 1.0
            }),
            [255, 0, 0]
        );
        assert_eq!(rgb_to_hsv([0, 0, 0]).s, 0.0);
    }

    #[test]
    fn hex() {
        assert_eq!(parse_hex("#ff8000"), Some([255, 128, 0, 255]));
        assert_eq!(parse_hex("F80"), Some([255, 136, 0, 255]));
        assert_eq!(parse_hex("#11223344"), Some([0x11, 0x22, 0x33, 0x44]));
        assert_eq!(parse_hex("#f008"), Some([255, 0, 0, 136]));
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("#gg0000"), None);
        assert_eq!(parse_hex("#é1234"), None);
        assert_eq!(format_hex([255, 128, 0, 255]), "#ff8000");
        assert_eq!(format_hex([1, 2, 3, 4]), "#01020304");
        let c = [12, 200, 7, 99];
        assert_eq!(parse_hex(&format_hex(c)), Some(c));
    }

    #[test]
    fn recent_colors() {
        let mut s = ColorState {
            max_recent: 2,
            ..Default::default()
        };
        s.set_foreground([1, 1, 1, 255]);
        s.set_background([2, 2, 2, 255]);
        s.set_foreground([1, 1, 1, 255]);
        assert_eq!(s.recent, vec![[1, 1, 1, 255], [2, 2, 2, 255]]);
        s.push_recent([3, 3, 3, 255]);
        assert_eq!(s.recent, vec![[3, 3, 3, 255], [1, 1, 1, 255]]);
        s.swap();
        assert_eq!(s.foreground, [2, 2, 2, 255]);
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<ColorState>(&json).unwrap(), s);
    }
}
