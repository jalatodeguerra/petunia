// Fragment shader of the pixel-perfect canvas: shows the low-res target on screen.
//
// The target holds premultiplied sRGB-encoded colour (see petunia.wesl, `SRGB_OUTPUT`) in a plain
// 8-bit UNORM texture. Unless the screen camera itself composites in sRGB space (`SRGB_OUTPUT`),
// the texel is decoded to linear light (un-premultiply, decode, premultiply) because the screen
// target is an sRGB format that encodes on write. The material blends premultiplied
// (`One, OneMinusSrcAlpha`).

struct FragIn {
    @builtin(position) position: vec4<f32>,
    @location(0) world_position: vec4<f32>,
    @location(2) uv: vec2<f32>,
};

@group(2) @binding(0) var canvas_tex: texture_2d<f32>;
@group(2) @binding(1) var canvas_sampler: sampler;

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

// Premultiplied sRGB -> premultiplied linear.
fn decode(t: vec4<f32>) -> vec4<f32> {
    if (t.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    let straight = clamp(t.rgb / t.a, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(srgb_to_linear(straight) * t.a, t.a);
}

@fragment
fn fragment(in: FragIn) -> @location(0) vec4<f32> {
    var t = textureSampleLevel(canvas_tex, canvas_sampler, in.uv, 0.0);
@if(!SRGB_OUTPUT)
    t = decode(t);
    return t;
}
