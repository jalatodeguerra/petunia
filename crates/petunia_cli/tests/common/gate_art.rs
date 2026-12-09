#![allow(dead_code)]
//! The gate character's pixel art, drawn with a few shape helpers. Original art, fully
//! deterministic: every image is a pure function of nothing.
//!
//! All sprites are upright images registered by a pivot (the image pixel that sits on the bone).
//! Heads, faces and head gear share one registration so they line up.

use petunia_bake::Image;

pub type Rgba = [u8; 4];

pub const CLEAR: Rgba = [0, 0, 0, 0];
pub const OUT: Rgba = [31, 24, 40, 255];
pub const SKIN: Rgba = [244, 200, 160, 255];
pub const SKIN_SH: Rgba = [214, 156, 122, 255];
pub const BLUSH: Rgba = [232, 132, 122, 255];
pub const EYE: Rgba = OUT;
pub const WHITE: Rgba = [255, 255, 255, 255];
pub const HAIR: Rgba = [128, 58, 48, 255];
pub const HAIR_HI: Rgba = [176, 92, 62, 255];
pub const MUSTARD: Rgba = [236, 176, 62, 255];
pub const MUSTARD_HI: Rgba = [250, 214, 110, 255];
pub const MUSTARD_SH: Rgba = [182, 118, 48, 255];
pub const TEAL: Rgba = [58, 118, 132, 255];
pub const TEAL_SH: Rgba = [38, 82, 104, 255];
pub const LEATHER: Rgba = [124, 74, 54, 255];
pub const LEATHER_SH: Rgba = [84, 50, 44, 255];
pub const CORAL: Rgba = [222, 84, 90, 255];
pub const CORAL_SH: Rgba = [170, 54, 74, 255];
pub const STEEL: Rgba = [156, 176, 196, 255];
pub const STEEL_HI: Rgba = [214, 228, 240, 255];
pub const STEEL_SH: Rgba = [96, 114, 144, 255];
pub const STEEL_DK: Rgba = [62, 74, 104, 255];
pub const GOLD: Rgba = [240, 200, 84, 255];
pub const GOLD_SH: Rgba = [196, 142, 56, 255];
pub const CAPE: Rgba = [62, 78, 168, 255];
pub const CAPE_SH: Rgba = [42, 52, 120, 255];
pub const CAPE_HI: Rgba = [96, 116, 204, 255];
pub const PLUME: Rgba = [222, 84, 90, 255];
pub const PLUME_SH: Rgba = [170, 54, 74, 255];
/// Translucent shade colour of the clipped shading layer.
pub const SHADE: Rgba = [26, 20, 70, 255];

/// Head registration: the head image is 11x11 and the pivot sits under its bottom fill row.
pub const HEAD_SIZE: u32 = 11;
pub const HEAD_PIVOT: (f32, f32) = (5.0, 10.0);
/// Head gear canvas: the head's pixel `(x, y)` is at `(x + 1, y + 4)`.
pub const GEAR_SIZE: (u32, u32) = (13, 15);
pub const GEAR_PIVOT: (f32, f32) = (6.0, 14.0);

fn px(img: &mut Image, x: i32, y: i32, c: Rgba) {
    if x >= 0 && y >= 0 && (x as u32) < img.width && (y as u32) < img.height {
        img.set_pixel(x as u32, y as u32, c);
    }
}

/// Fill the inclusive rectangle.
fn rect(img: &mut Image, x0: i32, y0: i32, x1: i32, y1: i32, c: Rgba) {
    for y in y0..=y1 {
        for x in x0..=x1 {
            px(img, x, y, c);
        }
    }
}

fn opaque(img: &Image, x: i32, y: i32) -> bool {
    x >= 0
        && y >= 0
        && (x as u32) < img.width
        && (y as u32) < img.height
        && img.pixel(x as u32, y as u32)[3] > 0
}

/// One pixel of outline around everything opaque (4-neighbourhood).
fn outline(img: &mut Image, c: Rgba) {
    let snapshot = img.clone();
    for y in 0..img.height as i32 {
        for x in 0..img.width as i32 {
            if !opaque(&snapshot, x, y)
                && [(1, 0), (-1, 0), (0, 1), (0, -1)]
                    .iter()
                    .any(|(dx, dy)| opaque(&snapshot, x + dx, y + dy))
            {
                px(img, x, y, c);
            }
        }
    }
}

/// Only the pixels of `top` that are opaque, pasted on `img` at the offset.
fn stamp(img: &mut Image, top: &Image, ox: i32, oy: i32) {
    for y in 0..top.height {
        for x in 0..top.width {
            let p = top.pixel(x, y);
            if p[3] > 0 {
                px(img, x as i32 + ox, y as i32 + oy, p);
            }
        }
    }
}

// ----------------------------------------------------------------------- body

/// The bare head: a rounded 9x9 block with a back-of-head shade and an ear.
pub fn head() -> Image {
    let mut img = Image::new(HEAD_SIZE, HEAD_SIZE);
    for y in 1..=9 {
        for x in 1..=9 {
            let corner = (x == 1 || x == 9) && (y == 1 || y == 9);
            if !corner {
                px(&mut img, x, y, SKIN);
            }
        }
    }
    for x in 2..=8 {
        px(&mut img, x, 9, SKIN_SH);
    }
    rect(&mut img, 1, 3, 1, 8, SKIN_SH);
    px(&mut img, 2, 5, SKIN_SH);
    px(&mut img, 2, 6, SKIN_SH);
    outline(&mut img, OUT);
    img
}

/// Face cels, same registration as the head: 0 open eyes, 1 half closed, 2 closed.
pub fn face(cel: u32) -> Image {
    let mut img = Image::new(HEAD_SIZE, HEAD_SIZE);
    match cel {
        0 => {
            rect(&mut img, 6, 4, 7, 5, EYE);
            px(&mut img, 7, 4, WHITE);
        }
        1 => {
            rect(&mut img, 6, 5, 7, 5, EYE);
            px(&mut img, 6, 4, EYE);
        }
        _ => rect(&mut img, 6, 5, 7, 5, EYE),
    }
    px(&mut img, 8, 6, BLUSH);
    px(&mut img, 9, 7, EYE);
    px(&mut img, 8, 8, EYE);
    img
}

/// Shading layer clipped to the torso: a darker back, a darker hem. Registered on the spine's
/// second bone, 12x14, pivot `(6, 8)`.
pub fn shade() -> Image {
    let mut img = Image::new(12, 14);
    let a = |v: u8| [SHADE[0], SHADE[1], SHADE[2], v];
    for y in 0..14 {
        for (x, alpha) in [(0, 120), (1, 120), (2, 96), (3, 64), (4, 32)] {
            px(&mut img, x, y, a(alpha));
        }
    }
    for y in 11..14 {
        for x in 5..12 {
            px(&mut img, x, y, a(84));
        }
    }
    // A soft front-side light: one lighter column removed from the shade.
    img
}

// ------------------------------------------------------------------- outfits

/// Which outfit a part belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outfit {
    Casual,
    Armor,
}

/// Torso mesh texture, 10x12 (one texel per world pixel).
pub fn torso(o: Outfit) -> Image {
    let mut img = Image::new(10, 12);
    match o {
        Outfit::Casual => {
            rect(&mut img, 1, 1, 8, 10, MUSTARD);
            rect(&mut img, 7, 1, 8, 10, MUSTARD_SH);
            // Collar and hem.
            rect(&mut img, 1, 1, 8, 1, MUSTARD_HI);
            rect(&mut img, 4, 1, 6, 2, SKIN);
            px(&mut img, 5, 3, SKIN);
            rect(&mut img, 1, 10, 8, 10, MUSTARD_SH);
            // Belt with a buckle.
            rect(&mut img, 1, 7, 8, 8, LEATHER);
            rect(&mut img, 1, 8, 8, 8, LEATHER_SH);
            rect(&mut img, 5, 7, 6, 8, GOLD);
            px(&mut img, 6, 8, GOLD_SH);
            // Pocket stitch.
            rect(&mut img, 2, 4, 3, 4, MUSTARD_SH);
        }
        Outfit::Armor => {
            rect(&mut img, 1, 1, 8, 10, STEEL);
            rect(&mut img, 7, 1, 8, 10, STEEL_SH);
            rect(&mut img, 1, 1, 8, 1, GOLD);
            // Chest highlight and a centre ridge.
            rect(&mut img, 2, 2, 3, 4, STEEL_HI);
            rect(&mut img, 5, 2, 5, 6, STEEL_SH);
            // Belt, buckle and a skirt of plates with a notched hem.
            rect(&mut img, 1, 7, 8, 7, STEEL_DK);
            rect(&mut img, 5, 7, 6, 7, GOLD);
            rect(&mut img, 1, 8, 8, 10, STEEL);
            rect(&mut img, 7, 8, 8, 10, STEEL_SH);
            for x in [3, 6] {
                rect(&mut img, x, 8, x, 10, STEEL_SH);
            }
            for x in [2, 5, 8] {
                px(&mut img, x, 10, CLEAR);
            }
        }
    }
    outline(&mut img, OUT);
    // The mesh edge is the image border: keep the outline ring closed there.
    img
}

/// Back cape (armor) or scarf tail (casual) mesh texture. Both are 18-vertex meshes of the
/// same topology; the sizes differ. Casual: 7x11, armor: 10x15.
pub fn cape(o: Outfit) -> Image {
    match o {
        Outfit::Casual => {
            let mut img = Image::new(7, 11);
            for y in 1..=9 {
                for x in 1..=5 {
                    let notch = y >= 8 && x == 3;
                    if !notch {
                        px(&mut img, x, y, if y % 4 == 0 { CORAL_SH } else { CORAL });
                    }
                }
            }
            rect(&mut img, 5, 1, 5, 9, CORAL_SH);
            outline(&mut img, OUT);
            img
        }
        Outfit::Armor => {
            let mut img = Image::new(10, 15);
            for y in 1..=13 {
                for x in 1..=8 {
                    // A zig-zag hem: every other column is shorter.
                    let short = y == 13 && x % 2 == 0 || y == 12 && x % 4 == 0;
                    if !short {
                        px(&mut img, x, y, CAPE);
                    }
                }
            }
            for x in [3, 6] {
                rect(&mut img, x, 2, x, 12, CAPE_SH);
            }
            rect(&mut img, 1, 1, 8, 1, CAPE_HI);
            rect(&mut img, 8, 2, 8, 12, CAPE_SH);
            outline(&mut img, OUT);
            img
        }
    }
}

/// Arm, 7x11, pivot `(3, 2)` (the shoulder). Hangs down.
pub fn arm(o: Outfit) -> Image {
    let mut img = Image::new(7, 11);
    match o {
        Outfit::Casual => {
            rect(&mut img, 2, 1, 4, 4, MUSTARD);
            rect(&mut img, 4, 1, 4, 4, MUSTARD_SH);
            rect(&mut img, 2, 4, 4, 4, MUSTARD_HI);
            rect(&mut img, 2, 5, 4, 9, SKIN);
            rect(&mut img, 4, 5, 4, 9, SKIN_SH);
            rect(&mut img, 2, 9, 4, 9, SKIN);
            px(&mut img, 4, 9, SKIN_SH);
        }
        Outfit::Armor => {
            // Pauldron, vambrace and a gold-trimmed gauntlet.
            rect(&mut img, 1, 1, 5, 3, STEEL);
            rect(&mut img, 1, 1, 5, 1, STEEL_HI);
            rect(&mut img, 5, 2, 5, 3, STEEL_SH);
            rect(&mut img, 1, 3, 5, 3, GOLD);
            rect(&mut img, 2, 4, 4, 7, STEEL);
            rect(&mut img, 4, 4, 4, 7, STEEL_SH);
            rect(&mut img, 2, 8, 4, 8, GOLD);
            rect(&mut img, 2, 9, 4, 9, STEEL_DK);
        }
    }
    outline(&mut img, OUT);
    img
}

/// Thigh, 6x10, pivot `(3, 2)` (the hip joint). Hangs down.
pub fn thigh(o: Outfit) -> Image {
    let mut img = Image::new(6, 10);
    match o {
        Outfit::Casual => {
            rect(&mut img, 1, 1, 4, 8, TEAL);
            rect(&mut img, 4, 1, 4, 8, TEAL_SH);
            rect(&mut img, 1, 8, 4, 8, TEAL_SH);
        }
        Outfit::Armor => {
            rect(&mut img, 1, 1, 4, 8, STEEL);
            rect(&mut img, 1, 1, 1, 6, STEEL_HI);
            rect(&mut img, 4, 1, 4, 8, STEEL_SH);
            rect(&mut img, 1, 8, 4, 8, GOLD);
        }
    }
    outline(&mut img, OUT);
    img
}

/// Shin, 6x10, pivot `(3, 2)` (the knee). Hangs down.
pub fn shin(o: Outfit) -> Image {
    let mut img = Image::new(6, 10);
    match o {
        Outfit::Casual => {
            rect(&mut img, 1, 1, 4, 5, TEAL);
            rect(&mut img, 4, 1, 4, 5, TEAL_SH);
            // Boot shaft.
            rect(&mut img, 1, 6, 4, 8, LEATHER);
            rect(&mut img, 4, 6, 4, 8, LEATHER_SH);
            rect(&mut img, 1, 6, 4, 6, MUSTARD_SH);
        }
        Outfit::Armor => {
            rect(&mut img, 1, 1, 4, 6, STEEL);
            rect(&mut img, 1, 1, 1, 6, STEEL_HI);
            rect(&mut img, 4, 1, 4, 6, STEEL_SH);
            rect(&mut img, 1, 7, 4, 8, STEEL_DK);
            rect(&mut img, 1, 7, 4, 7, GOLD);
        }
    }
    outline(&mut img, OUT);
    img
}

/// Foot, 9x6, pivot `(3, 3)` (the ankle), pointing right.
pub fn foot(o: Outfit) -> Image {
    let mut img = Image::new(9, 6);
    let (top, sole, body) = match o {
        Outfit::Casual => (LEATHER, LEATHER_SH, LEATHER),
        Outfit::Armor => (STEEL_SH, STEEL_DK, STEEL),
    };
    rect(&mut img, 1, 1, 4, 2, top);
    rect(&mut img, 1, 3, 7, 4, body);
    rect(&mut img, 1, 4, 7, 4, sole);
    if o == Outfit::Armor {
        rect(&mut img, 6, 3, 7, 3, GOLD);
    } else {
        px(&mut img, 7, 3, MUSTARD_SH);
    }
    outline(&mut img, OUT);
    img
}

/// Head gear on the shared head registration (`GEAR_SIZE`, `GEAR_PIVOT`).
pub fn head_gear(o: Outfit) -> Image {
    let (w, h) = GEAR_SIZE;
    let mut img = Image::new(w, h);
    // Head coordinates to canvas.
    let (ox, oy) = (1, 4);
    let p = |img: &mut Image, x: i32, y: i32, c: Rgba| px(img, x + ox, y + oy, c);
    match o {
        Outfit::Casual => {
            // Hair: a cap over the top, the back of the head and a short fringe, plus a tuft.
            for y in 1..=2 {
                for x in 1..=9 {
                    if !((x == 1 || x == 9) && y == 1) {
                        p(&mut img, x, y, HAIR);
                    }
                }
            }
            for y in 3..=7 {
                for x in 1..=3 {
                    p(&mut img, x, y, HAIR);
                }
            }
            for x in 4..=8 {
                p(&mut img, x, 0, HAIR);
            }
            for (x, y) in [(4, -1), (5, -1), (6, -1), (5, -2)] {
                p(&mut img, x, y, HAIR);
            }
            for x in [3, 5, 7] {
                p(&mut img, x, 1, HAIR_HI);
            }
            p(&mut img, 4, 3, HAIR);
        }
        Outfit::Armor => {
            // Helmet: dome, back guard, a nose guard, and a plume.
            for y in -1..=3 {
                for x in 0..=10 {
                    let corner = (x == 0 || x == 10) && y == -1;
                    if !corner {
                        p(&mut img, x, y, STEEL);
                    }
                }
            }
            for y in 4..=8 {
                for x in 0..=3 {
                    p(&mut img, x, y, STEEL);
                }
            }
            for y in -1..=8 {
                p(&mut img, 3, y, STEEL_SH);
            }
            for x in 1..=9 {
                p(&mut img, x, 3, STEEL_DK);
            }
            for x in 2..=9 {
                p(&mut img, x, -1, STEEL_HI);
            }
            for y in 4..=6 {
                p(&mut img, 10, y, STEEL);
            }
            p(&mut img, 10, 3, GOLD);
            for x in 1..=2 {
                for y in 5..=8 {
                    p(&mut img, x, y, STEEL_SH);
                }
            }
            // Plume sweeping back.
            for (x, y) in [
                (5, -2),
                (4, -3),
                (3, -3),
                (2, -3),
                (1, -2),
                (6, -2),
                (5, -3),
            ] {
                p(&mut img, x, y, PLUME);
            }
            for (x, y) in [(1, -2), (2, -3), (3, -2), (4, -2)] {
                p(&mut img, x, y, PLUME_SH);
            }
            p(&mut img, 5, -2, PLUME);
        }
    }
    outline(&mut img, OUT);
    img
}
