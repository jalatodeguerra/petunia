// Fragment shader of PetuniaMaterial: a texture region tinted by the vertex colour, an optional
// clip-group coverage mask, and the blend mode's output form (see `blend_state` in render.rs).
//
// The vertex stage is Bevy's default 2D mesh shader; the varyings below are its locations.
//
// Output space: by default the shader writes linear colour (the render target is an sRGB format
// and encodes on write). With `SRGB_OUTPUT` (set by the material's pipeline specialisation for
// plain 8-bit UNORM targets and for cameras with `CompositingSpace::Srgb`) it writes
// sRGB-encoded colour, so fixed-function blending composites in sRGB space exactly like
// `petunia_bake`. (`@if` is WESL's conditional translation, applied by Bevy's shader loader.)

struct Params {
    // 0 normal, 1 additive, 2 multiply, 3 screen
    blend: u32,
    // 1 when the slot is a clipping layer and the mask applies
    clip: u32,
    // Skeleton-space position of the mask's top-left corner, and 1 / mask size in skeleton units.
    mask_origin: vec2<f32>,
    mask_inv_size: vec2<f32>,
    // Rows of the 2x3 affine mapping world space to skeleton space.
    skel_row0: vec4<f32>,
    skel_row1: vec4<f32>,
};

struct FragIn {
    @builtin(position) position: vec4<f32>,
    @location(0) world_position: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(4) color: vec4<f32>,
};

@group(2) @binding(0) var<uniform> params: Params;
@group(2) @binding(1) var tex: texture_2d<f32>;
@group(2) @binding(2) var tex_sampler: sampler;
@group(2) @binding(3) var mask_tex: texture_2d<f32>;
@group(2) @binding(4) var mask_sampler: sampler;

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let lo = c * 12.92;
    let hi = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(hi, lo, c <= vec3<f32>(0.0031308));
}

@fragment
fn fragment(in: FragIn) -> @location(0) vec4<f32> {
    let t = textureSampleLevel(tex, tex_sampler, in.uv, 0.0);
    // Slot colour tints the sRGB value (like Godot's modulate), then back to linear for output.
    let tinted = linear_to_srgb(t.rgb) * in.color.rgb;
    var alpha = t.a * in.color.a;

    if (params.clip != 0u) {
        let w = in.world_position;
        let sx = params.skel_row0.x * w.x + params.skel_row0.y * w.y + params.skel_row0.z;
        let sy = params.skel_row1.x * w.x + params.skel_row1.y * w.y + params.skel_row1.z;
        let muv = vec2<f32>(
            (sx - params.mask_origin.x) * params.mask_inv_size.x,
            (params.mask_origin.y - sy) * params.mask_inv_size.y,
        );
        let inside = muv.x >= 0.0 && muv.y >= 0.0 && muv.x < 1.0 && muv.y < 1.0;
        let cov = textureSampleLevel(mask_tex, mask_sampler, muv, 0.0).r;
        alpha = alpha * select(0.0, cov, inside);
    }

    var rgb = clamp(tinted, vec3<f32>(0.0), vec3<f32>(1.0));
@if(!SRGB_OUTPUT)
    rgb = srgb_to_linear(rgb);
    switch params.blend {
        // Multiply: result = dst * (1 - a + a * src), blended as src * dst.
        case 2u: {
            return vec4<f32>(mix(vec3<f32>(1.0), rgb, alpha), alpha);
        }
        // Screen: result = src * a + dst * (1 - src * a).
        case 3u: {
            return vec4<f32>(rgb * alpha, alpha);
        }
        default: {
            return vec4<f32>(rgb, alpha);
        }
    }
}
