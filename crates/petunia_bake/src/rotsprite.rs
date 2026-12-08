//! Rotsprite: clean pixel-art rotation without blur or new colours.
//!
//! The classic algorithm: enlarge the sprite 8x with Scale2x applied three times (which smooths
//! diagonal edges without inventing colours), rotate with nearest sampling, then shrink back 8x.
//! Rotations by exact multiples of 90 degrees are lossless pixel moves, so they skip the
//! enlargement and are exact.
//!
//! Angles are in degrees, positive clockwise on screen (Y down). The sprite rotates about the
//! centre of its image; the output is the bounding box of the rotated image, in whole pixels.

use crate::image::Image;

type Px = [u8; 4];

fn px_at(src: &[u8], w: usize, x: usize, y: usize) -> Px {
    let i = (y * w + x) * 4;
    [src[i], src[i + 1], src[i + 2], src[i + 3]]
}

/// One Scale2x (EPX) step: doubles the size. Pixels outside the image count as the edge pixel.
/// Returns `(width, height, pixels)`.
pub fn scale2x_rgba(width: u32, height: u32, rgba: &[u8]) -> (u32, u32, Vec<u8>) {
    let (w, h) = (width as usize, height as usize);
    assert_eq!(rgba.len(), w * h * 4, "buffer does not match its size");
    let ow = w * 2;
    let mut out = vec![0u8; ow * h * 2 * 4];
    for y in 0..h {
        for x in 0..w {
            let p = px_at(rgba, w, x, y);
            let up = px_at(rgba, w, x, y.saturating_sub(1));
            let down = px_at(rgba, w, x, (y + 1).min(h - 1));
            let left = px_at(rgba, w, x.saturating_sub(1), y);
            let right = px_at(rgba, w, (x + 1).min(w - 1), y);
            let (mut e0, mut e1, mut e2, mut e3) = (p, p, p, p);
            if left == up && left != down && up != right {
                e0 = up;
            }
            if up == right && up != left && right != down {
                e1 = right;
            }
            if down == left && down != right && left != up {
                e2 = left;
            }
            if right == down && right != up && down != left {
                e3 = down;
            }
            for (i, v) in [e0, e1, e2, e3].into_iter().enumerate() {
                let (ox, oy) = (x * 2 + i % 2, y * 2 + i / 2);
                let o = (oy * ow + ox) * 4;
                out[o..o + 4].copy_from_slice(&v);
            }
        }
    }
    (width * 2, height * 2, out)
}

/// Exact quarter-turn clockwise, `turns` times.
fn rotate_quarters(w: u32, h: u32, rgba: &[u8], turns: u32) -> (u32, u32, Vec<u8>) {
    let (w, h) = (w as usize, h as usize);
    match turns % 4 {
        0 => (w as u32, h as u32, rgba.to_vec()),
        1 => {
            // dst(x', y') = src(y', h - 1 - x'), dst is h wide and w tall.
            let mut out = vec![0u8; rgba.len()];
            for y in 0..w {
                for x in 0..h {
                    let s = px_at(rgba, w, y, h - 1 - x);
                    out[(y * h + x) * 4..][..4].copy_from_slice(&s);
                }
            }
            (h as u32, w as u32, out)
        }
        2 => {
            let mut out = vec![0u8; rgba.len()];
            for y in 0..h {
                for x in 0..w {
                    let s = px_at(rgba, w, w - 1 - x, h - 1 - y);
                    out[(y * w + x) * 4..][..4].copy_from_slice(&s);
                }
            }
            (w as u32, h as u32, out)
        }
        _ => {
            let (a, b, v) = rotate_quarters(w as u32, h as u32, rgba, 1);
            rotate_quarters(a, b, &v, 2)
        }
    }
}

/// Largest side (in pixels) of an input that is rotated by a non-right angle. The algorithm
/// enlarges the image 8x per side (64x the memory), so bigger inputs are refused.
pub const MAX_ROTSPRITE_SIDE: u32 = 1024;

/// Rotate an RGBA8 buffer with Rotsprite. Returns `(width, height, pixels)` of the rotated
/// bounding box. Fully transparent pixels fill the corners.
///
/// Returns `None` if `degrees` is not finite, or if the angle is not a multiple of 90 degrees
/// and the input is wider or taller than [`MAX_ROTSPRITE_SIDE`] (exact quarter turns are plain
/// pixel moves and have no size limit).
pub fn rotsprite_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
    degrees: f32,
) -> Option<(u32, u32, Vec<u8>)> {
    if !degrees.is_finite() {
        return None;
    }
    assert_eq!(
        rgba.len(),
        width as usize * height as usize * 4,
        "buffer does not match its size"
    );
    if width == 0 || height == 0 {
        return Some((width, height, Vec::new()));
    }
    let deg = (degrees as f64).rem_euclid(360.0);
    let quarter = (deg / 90.0).round();
    if (deg - quarter * 90.0).abs() < 1e-4 {
        return Some(rotate_quarters(width, height, rgba, quarter as u32 % 4));
    }
    if width > MAX_ROTSPRITE_SIDE || height > MAX_ROTSPRITE_SIDE {
        return None;
    }

    const K: usize = 8;
    let (w, h) = (width as usize, height as usize);
    let (mut bw, mut bh, mut big) = (width, height, rgba.to_vec());
    for _ in 0..3 {
        (bw, bh, big) = scale2x_rgba(bw, bh, &big);
    }
    let (bw, bh) = (bw as usize, bh as usize);

    let (sin, cos) = deg.to_radians().sin_cos();
    // Bounding box in source pixels; the epsilon keeps float noise from adding a column.
    let ow = ((w as f64 * cos.abs() + h as f64 * sin.abs()) - 1e-6)
        .ceil()
        .max(1.0) as usize;
    let oh = ((w as f64 * sin.abs() + h as f64 * cos.abs()) - 1e-6)
        .ceil()
        .max(1.0) as usize;
    let (src_cx, src_cy) = (bw as f64 / 2.0, bh as f64 / 2.0);
    let (dst_cx, dst_cy) = ((ow * K) as f64 / 2.0, (oh * K) as f64 / 2.0);

    let mut out = vec![0u8; ow * oh * 4];
    for y in 0..oh {
        for x in 0..ow {
            // Nearest-neighbour downscale: take the enlarged-space sample at the middle of the
            // K x K block.
            let dx = (x * K + K / 2) as f64 + 0.5 - dst_cx;
            let dy = (y * K + K / 2) as f64 + 0.5 - dst_cy;
            // Inverse rotation (clockwise on a Y-down screen).
            let sx = (dx * cos + dy * sin + src_cx).floor();
            let sy = (-dx * sin + dy * cos + src_cy).floor();
            if sx < 0.0 || sy < 0.0 || sx >= bw as f64 || sy >= bh as f64 {
                continue;
            }
            let s = px_at(&big, bw, sx as usize, sy as usize);
            out[(y * ow + x) * 4..][..4].copy_from_slice(&s);
        }
    }
    Some((ow as u32, oh as u32, out))
}

/// [`rotsprite_rgba`] on an [`Image`]; `None` under the same conditions.
pub fn rotsprite(img: &Image, degrees: f32) -> Option<Image> {
    let (width, height, data) = rotsprite_rgba(img.width, img.height, &img.data, degrees)?;
    Some(Image {
        width,
        height,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn sample() -> Image {
        // 5x3 with distinct colours so any misplacement shows.
        let mut img = Image::new(5, 3);
        for y in 0..3u32 {
            for x in 0..5u32 {
                img.set_pixel(
                    x,
                    y,
                    [(x * 40 + 10) as u8, (y * 80 + 10) as u8, (x * y) as u8, 255],
                );
            }
        }
        img.set_pixel(2, 1, [0, 0, 0, 0]);
        img
    }

    /// Reference: clockwise quarter turn, written independently of the implementation.
    fn rot90_cw(img: &Image) -> Image {
        let mut out = Image::new(img.height, img.width);
        for y in 0..img.height {
            for x in 0..img.width {
                out.set_pixel(img.height - 1 - y, x, img.pixel(x, y));
            }
        }
        out
    }

    #[test]
    fn right_angles_are_exact_rotations() {
        let img = sample();
        let r90 = rot90_cw(&img);
        assert_eq!(rotsprite(&img, 90.0).unwrap(), r90);
        assert_eq!(rotsprite(&img, 180.0).unwrap(), rot90_cw(&r90));
        assert_eq!(rotsprite(&img, 270.0).unwrap(), rot90_cw(&rot90_cw(&r90)));
        assert_eq!(
            rotsprite(&img, -90.0).unwrap(),
            rotsprite(&img, 270.0).unwrap()
        );
        assert_eq!(rotsprite(&img, 360.0).unwrap(), img);
        assert_eq!(rotsprite(&img, 0.0).unwrap(), img);
        assert_eq!(rotsprite(&img, 450.0).unwrap(), r90);
        // Four quarter turns come back.
        let mut t = img.clone();
        for _ in 0..4 {
            t = rotsprite(&t, 90.0).unwrap();
        }
        assert_eq!(t, img);
    }

    #[test]
    fn scale2x_known_pattern() {
        // A diagonal: Scale2x rounds the corner pixels.
        let (w, h) = (3, 3);
        let b = [0, 0, 0, 255];
        let wh = [255, 255, 255, 255];
        let pix = [wh, wh, b, wh, b, b, b, b, b];
        let data: Vec<u8> = pix.iter().flatten().copied().collect();
        let (ow, oh, out) = scale2x_rgba(w, h, &data);
        assert_eq!((ow, oh), (6, 6));
        // Centre pixel (1,1) is black with white up/left and black down/right: its top-left
        // quadrant takes the white neighbour (left == up, left != down, up != right).
        assert_eq!(px_at(&out, 6, 2, 2), wh);
        assert_eq!(px_at(&out, 6, 3, 3), b);
        // Flat areas stay flat.
        assert_eq!(px_at(&out, 6, 0, 0), wh);
        assert_eq!(px_at(&out, 6, 5, 5), b);
    }

    #[test]
    fn arbitrary_angles_keep_palette_and_grow_bounds() {
        let img = sample();
        let colors: BTreeSet<[u8; 4]> = (0..img.height)
            .flat_map(|y| (0..img.width).map(move |x| (x, y)))
            .map(|(x, y)| img.pixel(x, y))
            .collect();
        for deg in [15.0, 30.0, 45.0, 77.0, 133.0, -20.0, 200.0] {
            let r = rotsprite(&img, deg).unwrap();
            assert!(r.width >= 3 && r.height >= 3);
            for p in r.data.chunks_exact(4) {
                let c = [p[0], p[1], p[2], p[3]];
                assert!(
                    colors.contains(&c) || c == [0; 4],
                    "{deg}: new colour {c:?}"
                );
            }
            assert!(r.data.chunks_exact(4).any(|p| p[3] == 255), "{deg}");
        }
        // 45 degrees of a 4x4 square: bounding box 6 wide (4 * sqrt 2 = 5.66).
        let sq = Image::solid(4, 4, [9, 9, 9, 255]);
        let r = rotsprite(&sq, 45.0).unwrap();
        assert_eq!((r.width, r.height), (6, 6));
        assert_eq!(r.pixel(3, 3), [9, 9, 9, 255]);
        assert_eq!(r.pixel(0, 0), [0, 0, 0, 0]);
        // Symmetric input stays symmetric under 45 degrees.
        for y in 0..r.height {
            for x in 0..r.width {
                assert_eq!(
                    r.pixel(x, y)[3] == 0,
                    r.pixel(r.width - 1 - x, r.height - 1 - y)[3] == 0
                );
            }
        }
    }

    #[test]
    fn empty_and_single_pixel() {
        assert_eq!(rotsprite(&Image::new(0, 0), 33.0).unwrap().data.len(), 0);
        let one = Image::solid(1, 1, [1, 2, 3, 255]);
        let r = rotsprite(&one, 90.0).unwrap();
        assert_eq!(r, one);
        // Nothing to sample at the block centres is fine; it must just not panic.
        let r = rotsprite(&one, 30.0).unwrap();
        assert_eq!(r.data.len(), (r.width * r.height * 4) as usize);
    }

    #[test]
    fn oversized_or_non_finite_input_is_refused() {
        let big = Image::new(MAX_ROTSPRITE_SIDE + 1, 1);
        assert!(rotsprite(&big, 30.0).is_none());
        // Exact quarter turns need no enlargement and stay available.
        assert!(rotsprite(&big, 90.0).is_some());
        let ok = Image::new(MAX_ROTSPRITE_SIDE, 1);
        assert!(rotsprite(&ok, 30.0).is_some());
        assert!(rotsprite(&Image::new(2, 2), f32::NAN).is_none());
    }
}
