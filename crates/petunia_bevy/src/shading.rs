//! A CPU mirror of the colour math in `petunia.wesl` / `canvas.wesl` and of the fixed-function
//! blend states, so the compositing can be tested against `petunia_bake` without a GPU.
//!
//! The mirror takes the page texel as straight-alpha sRGB (what the shader reconstructs with
//! `linear_to_srgb` from the sRGB-format page) and works in `f32` like the GPU.

use bevy::render::render_resource::{BlendComponent, BlendFactor, BlendOperation};

use crate::pixel::canvas_blend_state;
use crate::render::blend_state;

pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Output of `petunia.wesl`'s `fragment` for one texel. `tex` is straight-alpha sRGB, `tint` the
/// vertex colour (straight-alpha sRGB, alpha including the slot opacity), `coverage` the clip
/// mask value for a clipping slot. With `srgb_output` the result is sRGB-encoded (the
/// `SRGB_OUTPUT` variant), otherwise linear.
pub fn fragment(
    blend: u32,
    tex: [f32; 4],
    tint: [f32; 4],
    coverage: Option<f32>,
    srgb_output: bool,
) -> [f32; 4] {
    let alpha = tex[3] * tint[3] * coverage.unwrap_or(1.0);
    let mut rgb = [0.0; 3];
    for c in 0..3 {
        let v = (tex[c] * tint[c]).clamp(0.0, 1.0);
        rgb[c] = if srgb_output { v } else { srgb_to_linear(v) };
    }
    match blend {
        // Multiply: blended as src * dst.
        2 => [
            1.0 + (rgb[0] - 1.0) * alpha,
            1.0 + (rgb[1] - 1.0) * alpha,
            1.0 + (rgb[2] - 1.0) * alpha,
            alpha,
        ],
        // Screen: premultiplied source.
        3 => [rgb[0] * alpha, rgb[1] * alpha, rgb[2] * alpha, alpha],
        _ => [rgb[0], rgb[1], rgb[2], alpha],
    }
}

fn factor(f: BlendFactor, src: [f32; 4], dst: [f32; 4], channel: usize) -> f32 {
    match f {
        BlendFactor::Zero => 0.0,
        BlendFactor::One => 1.0,
        BlendFactor::Src => src[channel],
        BlendFactor::OneMinusSrc => 1.0 - src[channel],
        BlendFactor::SrcAlpha => src[3],
        BlendFactor::OneMinusSrcAlpha => 1.0 - src[3],
        BlendFactor::Dst => dst[channel],
        BlendFactor::OneMinusDst => 1.0 - dst[channel],
        BlendFactor::DstAlpha => dst[3],
        BlendFactor::OneMinusDstAlpha => 1.0 - dst[3],
        other => panic!("blend factor {other:?} is not used by Petunia"),
    }
}

fn component(c: BlendComponent, s: f32, d: f32, sf: f32, df: f32) -> f32 {
    assert_eq!(c.operation, BlendOperation::Add);
    s * sf + d * df
}

/// Apply a blend state to a fragment output over `dst` (a unorm target: the result is clamped).
pub fn apply_blend(
    state: bevy::render::render_resource::BlendState,
    src: [f32; 4],
    dst: [f32; 4],
) -> [f32; 4] {
    let mut out = [0.0; 4];
    for (ch, o) in out.iter_mut().enumerate().take(3) {
        let c = state.color;
        *o = component(
            c,
            src[ch],
            dst[ch],
            factor(c.src_factor, src, dst, ch),
            factor(c.dst_factor, src, dst, ch),
        );
    }
    let a = state.alpha;
    out[3] = component(
        a,
        src[3],
        dst[3],
        factor(a.src_factor, src, dst, 3),
        factor(a.dst_factor, src, dst, 3),
    );
    out.map(|v| v.clamp(0.0, 1.0))
}

/// One slot fragment composited onto `dst` (premultiplied) with the blend mode's fixed-function
/// state: the contents of the target after the draw.
pub fn composite(blend: u32, src: [f32; 4], dst: [f32; 4]) -> [f32; 4] {
    apply_blend(blend_state(blend), src, dst)
}

/// Output of `canvas.wesl`'s `fragment` for a target texel (premultiplied, sRGB-encoded).
pub fn canvas_fragment(texel: [f32; 4], srgb_output: bool) -> [f32; 4] {
    if srgb_output {
        return texel;
    }
    let a = texel[3];
    if a <= 0.0 {
        return [0.0; 4];
    }
    let mut out = [0.0, 0.0, 0.0, a];
    for c in 0..3 {
        out[c] = srgb_to_linear((texel[c] / a).clamp(0.0, 1.0)) * a;
    }
    out
}

/// The canvas quad composited onto a screen pixel.
pub fn canvas_composite(src: [f32; 4], dst: [f32; 4]) -> [f32; 4] {
    apply_blend(canvas_blend_state(), src, dst)
}
