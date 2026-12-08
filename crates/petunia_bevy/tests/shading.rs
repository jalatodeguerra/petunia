//! The colour math of the shaders (CPU mirror in `petunia_bevy::shading`) composites like
//! `petunia_bake` in straight-alpha sRGB space (W3C formulas with backdrop alpha).
#![cfg(feature = "render")]

use bevy::render::render_resource::BlendFactor;
use petunia_bevy::pixel::canvas_blend_state;
use petunia_bevy::shading::*;

/// `petunia_bake::render::composite` (private there): straight-alpha result.
fn bake(dst: [f32; 4], cs: [f32; 3], a_s: f32, mode: u32) -> [f32; 4] {
    let a_b = dst[3];
    let a_r = a_s + a_b * (1.0 - a_s);
    if a_r <= 0.0 {
        return dst;
    }
    let mut out = [0.0, 0.0, 0.0, a_r];
    for c in 0..3 {
        let cb = dst[c];
        let b = match mode {
            0 => cs[c],
            1 => (cb + cs[c]).min(1.0),
            2 => cb * cs[c],
            _ => cb + cs[c] - cb * cs[c],
        };
        out[c] = ((1.0 - a_s) * a_b * cb + a_s * ((1.0 - a_b) * cs[c] + a_b * b)) / a_r;
    }
    out
}

fn premul(c: [f32; 4]) -> [f32; 4] {
    [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]]
}

fn unpremul(c: [f32; 4]) -> [f32; 4] {
    if c[3] <= 0.0 {
        return [0.0; 4];
    }
    [c[0] / c[3], c[1] / c[3], c[2] / c[3], c[3]]
}

fn close(a: [f32; 4], b: [f32; 4], what: &str) {
    for i in 0..4 {
        assert!((a[i] - b[i]).abs() < 1e-5, "{what}: {a:?} vs {b:?}");
    }
}

#[test]
fn blends_match_the_baker_in_srgb_space() {
    let backdrops = [
        [0.2, 0.5, 0.3, 1.0],
        [0.2, 0.5, 0.3, 0.6],
        [0.4, 0.1, 0.2, 0.25],
        [0.0, 0.0, 0.0, 0.0],
    ];
    let sources = [
        ([0.5, 0.3, 0.4], 0.5),
        ([0.3, 0.2, 0.6], 1.0),
        ([0.1, 0.4, 0.2], 0.3),
    ];
    for mode in 0..4u32 {
        for b in backdrops {
            for (cs, a) in sources {
                // Multiply over a translucent backdrop is the documented difference.
                if mode == 2 && b[3] < 1.0 {
                    continue;
                }
                let out = fragment(
                    mode,
                    [cs[0], cs[1], cs[2], 1.0],
                    [1.0, 1.0, 1.0, a],
                    None,
                    true,
                );
                let got = unpremul(composite(mode, out, premul(b)));
                let want = bake(b, cs, a, mode);
                close(
                    got,
                    want,
                    &format!("mode {mode} over {b:?} with {cs:?} @ {a}"),
                );
            }
        }
    }
}

#[test]
fn multiply_over_transparent_backdrop_is_the_documented_difference() {
    // The baker draws the source there (as normal); the fixed-function blend leaves it empty.
    let out = fragment(2, [0.5, 0.3, 0.4, 1.0], [1.0; 4], None, true);
    assert_eq!(composite(2, out, [0.0; 4]), [0.0; 4]);
    assert_eq!(
        bake([0.0; 4], [0.5, 0.3, 0.4], 1.0, 2)[..3],
        [0.5, 0.3, 0.4]
    );
}

#[test]
fn tint_alpha_and_clip_coverage_scale_the_source_alpha() {
    let out = fragment(
        0,
        [0.8, 0.6, 0.4, 0.5],
        [0.5, 1.0, 1.0, 0.5],
        Some(0.5),
        true,
    );
    close(out, [0.4, 0.6, 0.4, 0.125], "tinted");
}

#[test]
fn linear_variant_decodes_and_encoded_variant_does_not() {
    let tex = [0.5, 0.5, 0.5, 1.0];
    let enc = fragment(0, tex, [1.0; 4], None, true);
    let lin = fragment(0, tex, [1.0; 4], None, false);
    assert_eq!(enc[0], 0.5);
    assert!((lin[0] - srgb_to_linear(0.5)).abs() < 1e-6);
    assert!((linear_to_srgb(lin[0]) - 0.5).abs() < 1e-5);
}

#[test]
fn canvas_keeps_semi_transparent_colour() {
    // A 50% white pixel over a dark screen. The target holds premultiplied sRGB (0.5, 0.5, 0.5, 0.5).
    let texel = premul([1.0, 1.0, 1.0, 0.5]);
    let screen_srgb = [0.2, 0.2, 0.2, 1.0];
    let screen_lin = screen_srgb.map(srgb_to_linear);
    let out = canvas_composite(
        canvas_fragment(texel, false),
        [screen_lin[0], screen_lin[1], screen_lin[2], 1.0],
    );
    // Straight white at 50% over the backdrop, in linear light.
    let want = 0.5 * 1.0 + 0.5 * screen_lin[0];
    assert!((out[0] - want).abs() < 1e-5, "{out:?} vs {want}");
    // A straight-alpha blend of the premultiplied texel (the old sprite) was darker.
    let darkened = 0.5 * srgb_to_linear(0.5) + 0.5 * screen_lin[0];
    assert!(out[0] > darkened + 0.05);
    // Opaque pixels decode exactly; transparent ones vanish.
    let opaque = canvas_fragment([0.5, 0.25, 0.75, 1.0], false);
    assert!((opaque[1] - srgb_to_linear(0.25)).abs() < 1e-6);
    assert_eq!(canvas_fragment([0.0; 4], false), [0.0; 4]);
    // A camera compositing in sRGB shows the target as it is.
    assert_eq!(canvas_fragment(texel, true), texel);
}

#[test]
fn canvas_blend_is_premultiplied_over() {
    let s = canvas_blend_state();
    assert_eq!(s.color.src_factor, BlendFactor::One);
    assert_eq!(s.color.dst_factor, BlendFactor::OneMinusSrcAlpha);
    assert_eq!(s.alpha, s.color);
}
