//! CPU frame renderer: evaluates a clip, snaps and composites every visible attachment.
//!
//! Conventions (see also the design docs, sections 3 and 6):
//! - World space is Y-up art pixels. Images are RGBA8, straight alpha, origin top-left, Y down.
//! - A `Sprite` image pixel `(u, v)` (relative to its region) sits at attachment-local
//!   `(u - pivot.x, pivot.y - v)`. A `Sequence` cel pixel `(u, v)` sits at layer pixel
//!   `cel.offset + (u, v)`, which is attachment-local `(lx, -ly)`. The attachment's
//!   `local_transform` and then the slot bone's world matrix carry that into world space.
//!   Pixel `(u, v)` covers the area `[u, u+1) x [v, v+1)` of its image.
//! - Sampling is nearest-neighbour at output pixel centres.
//! - Pixel snapping (on by default when the project is in pixel mode) rounds the attachment's
//!   world-space origin to a whole pixel once, per attachment, at render time. Bone poses are
//!   never touched.
//! - Colour is composited in straight-alpha sRGB (no linearisation) with the W3C separable
//!   formula: normal, multiply, screen and additive (`min(1, cb + cs)`). Slot colour tints the
//!   RGB (like Godot's `modulate`), and its alpha times the group opacity scales the alpha.

use glam::{DAffine2, DMat2, DVec2, Vec2};
use petunia_core::eval::{ClipSample, InstanceState, PoseBuffer, seek, skin_slot_mesh};
use petunia_core::math::{linear_2d, translation_2d};
use petunia_core::runtime::{CompiledAttachmentKind, CompiledClip};
use petunia_core::skeleton::BlendMode;
use petunia_core::time::{TICKS_PER_SECOND, Ticks};

use crate::error::BakeError;
use crate::image::Image;
use crate::scene::{Scene, SceneClip};

/// How a clip is cut into frames.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Sampling {
    /// The clip's own `fps_hint` (the project default if it has none): `round(duration * fps)`
    /// frames of equal length, each sampled at its start.
    #[default]
    ClipFps,
    /// Like `ClipFps` with an explicit rate.
    Fps(f32),
    /// One frame per run between changes of a discrete track (attachment, cel, draw order).
    /// Keeps frame-by-frame animation, including variable durations, exact.
    DiscreteKeys,
}

/// The output canvas, in world pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Canvas {
    /// The union bounding box of everything drawn in every frame, so frames share one origin.
    #[default]
    Auto,
    /// A fixed size. `origin_x`/`origin_y` is where the world origin lands, in pixels from the
    /// top-left corner (Y down).
    Fixed {
        width: u32,
        height: u32,
        origin_x: i32,
        origin_y: i32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct RenderOptions {
    pub sampling: Sampling,
    pub canvas: Canvas,
    /// Transparent margin added around an `Auto` canvas, in pixels (before `scale`).
    pub margin: u32,
    /// Integer nearest-neighbour upscale of the finished frames (`>= 1`).
    pub scale: u32,
    /// `None` follows the project's `pixel_mode`.
    pub pixel_snap: Option<bool>,
    /// Mirror the whole character (instance-level `skeleton_scale`).
    pub flip_x: bool,
    pub flip_y: bool,
    /// With several clips, use one union canvas for all of them instead of one per clip.
    pub shared_bounds: bool,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            sampling: Sampling::default(),
            canvas: Canvas::Auto,
            margin: 0,
            scale: 1,
            pixel_snap: None,
            flip_x: false,
            flip_y: false,
            shared_bounds: false,
        }
    }
}

/// An integer rectangle in world space (Y up): `top` is the maximum Y.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct WorldRect {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

impl WorldRect {
    /// Where the world origin lands inside the canvas, in pixels from the top-left (Y down).
    pub fn origin_px(&self) -> (i32, i32) {
        (-self.left, self.top)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RenderedFrame {
    pub image: Image,
    pub start: Ticks,
    pub end: Ticks,
}

impl RenderedFrame {
    pub fn duration(&self) -> Ticks {
        self.end - self.start
    }
}

/// Every frame of one clip, all with the same size and origin.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RenderedClip {
    pub name: String,
    pub looping: bool,
    pub frames: Vec<RenderedFrame>,
    /// World rectangle before `scale`.
    pub bounds: WorldRect,
    pub scale: u32,
}

impl RenderedClip {
    /// World origin position in the (scaled) frame image, pixels from the top-left.
    pub fn origin_px(&self) -> (i32, i32) {
        let (x, y) = self.bounds.origin_px();
        (x * self.scale as i32, y * self.scale as i32)
    }
    pub fn frame_size(&self) -> (u32, u32) {
        (
            self.bounds.width * self.scale,
            self.bounds.height * self.scale,
        )
    }
}

/// Convert a tick count to whole milliseconds (6 ticks per ms), rounding half up.
pub fn ticks_to_ms_rounded(t: Ticks) -> i64 {
    (t.0 + 3).div_euclid(6)
}

/// Durations in a unit derived from cumulative boundaries, so rounding error never accumulates:
/// `unit_ticks` ticks per output unit. Returns one value per frame; the sum matches the total
/// within half a unit.
pub fn cumulative_durations(frames: &[(Ticks, Ticks)], unit_ticks: i64) -> Vec<i64> {
    let to_unit = |t: Ticks| (t.0 + unit_ticks / 2).div_euclid(unit_ticks);
    frames
        .iter()
        .map(|(s, e)| to_unit(*e) - to_unit(*s))
        .collect()
}

// ------------------------------------------------------------------ frame timing

/// Frame boundaries `[b0, b1, ..., bn]` (so `n` frames); frame `i` spans `b[i]..b[i+1]`.
pub fn frame_boundaries(clip: &SceneClip, sampling: Sampling) -> Vec<Ticks> {
    let dur = clip.clip.duration.0;
    if dur <= 0 {
        return vec![Ticks(0), Ticks(100 * 6)];
    }
    let mut b: Vec<i64> = match sampling {
        Sampling::ClipFps | Sampling::Fps(_) => {
            let fps = match sampling {
                Sampling::Fps(f) if f.is_finite() && f > 0.0 => f as f64,
                _ => clip.fps as f64,
            };
            let n = ((dur as f64 / TICKS_PER_SECOND as f64) * fps)
                .round()
                .max(1.0) as i64;
            (0..=n)
                .map(|i| ((i as i128 * dur as i128 * 2 + n as i128) / (2 * n as i128)) as i64)
                .collect()
        }
        Sampling::DiscreteKeys => {
            let c: &CompiledClip = &clip.clip;
            let mut v: Vec<i64> = vec![0, dur];
            let mut add = |t: Ticks| {
                if t.0 > 0 && t.0 < dur {
                    v.push(t.0);
                }
            };
            c.attachment_tracks
                .iter()
                .flat_map(|t| t.keys.iter().map(|k| k.time))
                .for_each(&mut add);
            c.cel_tracks
                .iter()
                .flat_map(|t| t.keys.iter().map(|k| k.time))
                .for_each(&mut add);
            c.draw_order.iter().map(|k| k.time).for_each(&mut add);
            v
        }
    };
    b.sort_unstable();
    b.dedup();
    b.into_iter().map(Ticks).collect()
}

// ------------------------------------------------------------------ draw lists

/// One skinned mesh triangle: world positions (Y up) and the matching region image pixels (Y down).
#[derive(Clone, Copy, Debug)]
struct Tri {
    pos: [DVec2; 3],
    uv: [DVec2; 3],
}

#[derive(Clone, Debug)]
enum Geometry {
    /// Region image pixels (Y down) to world pixels (Y up).
    Quad(DAffine2),
    /// A skinned `Mesh` attachment, drawn as textured triangles (CPU skinning from petunia_core).
    Mesh(Vec<Tri>),
}

#[derive(Clone, Debug)]
struct DrawItem {
    /// Slot index of the item.
    slot: u16,
    /// For a clipping slot, the slot whose coverage masks it.
    clip_base: Option<u16>,
    region: usize,
    geom: Geometry,
    rgb: [f32; 3],
    alpha: f32,
    blend: BlendMode,
}

fn to_d(v: Vec2) -> DVec2 {
    DVec2::new(v.x as f64, v.y as f64)
}

fn bone_affine(pose: &PoseBuffer, bone: usize) -> DAffine2 {
    let a = &pose.world[bone].affine;
    let l = linear_2d(a);
    DAffine2::from_mat2_translation(
        DMat2::from_cols(to_d(l.x_axis), to_d(l.y_axis)),
        to_d(translation_2d(a)),
    )
}

fn round_half_up(v: f64) -> f64 {
    (v + 0.5).floor()
}

fn draw_list(scene: &Scene, pose: &PoseBuffer, snap: bool) -> Vec<DrawItem> {
    let rig = &scene.rig;
    let mut out = Vec::new();
    for &slot in &pose.draw_order {
        let s = slot as usize;
        let Some(att_idx) = pose.attachments.get(s).copied().flatten() else {
            continue;
        };
        let Some(att) = rig.attachments.get(att_idx as usize) else {
            continue;
        };
        let cslot = &rig.slots[s];
        let color = pose.colors.get(s).copied().unwrap_or(cslot.color);
        let alpha = color[3].clamp(0.0, 1.0) * cslot.group_alpha.clamp(0.0, 1.0);
        if alpha <= 0.0 {
            continue;
        }
        let local = att.local_transform.to_affine();
        let l = linear_2d(&local);
        let local_d = DAffine2::from_mat2_translation(
            DMat2::from_cols(to_d(l.x_axis), to_d(l.y_axis)),
            to_d(translation_2d(&local)),
        );
        let unsnapped = bone_affine(pose, cslot.bone as usize) * local_d;
        let mut a = unsnapped;
        if snap {
            a.translation = DVec2::new(
                round_half_up(a.translation.x),
                round_half_up(a.translation.y),
            );
        }
        match &att.kind {
            CompiledAttachmentKind::Mesh(mesh) => {
                let Some(r) = scene.regions.get(mesh.region as usize) else {
                    continue;
                };
                let mut verts: Vec<Vec2> = Vec::new();
                skin_slot_mesh(rig, pose, slot, &mut verts);
                // The snapped attachment origin moves the whole mesh by one offset.
                let delta = a.translation - unsnapped.translation;
                let (w, h) = (r.image.width as f64, r.image.height as f64);
                let tris = mesh
                    .indices
                    .chunks_exact(3)
                    .filter_map(|t| {
                        let p = |i: u32| verts.get(i as usize).map(|v| to_d(*v) + delta);
                        let uv = |i: u32| {
                            mesh.uvs
                                .get(i as usize)
                                .map(|v| DVec2::new(v.x as f64 * w, v.y as f64 * h))
                        };
                        Some(Tri {
                            pos: [p(t[0])?, p(t[1])?, p(t[2])?],
                            uv: [uv(t[0])?, uv(t[1])?, uv(t[2])?],
                        })
                    })
                    .collect();
                out.push(DrawItem {
                    slot,
                    clip_base: cslot.clip_base,
                    region: mesh.region as usize,
                    geom: Geometry::Mesh(tris),
                    rgb: [color[0], color[1], color[2]],
                    alpha,
                    blend: cslot.blend_mode,
                });
                continue;
            }
            // Hitboxes are never drawn.
            CompiledAttachmentKind::Hitbox { .. } => continue,
            _ => {}
        }
        // Image pixels (Y down) to attachment-local (Y up): (u + tx, -(v) + ty).
        let (region, tx, ty) = match &att.kind {
            CompiledAttachmentKind::Sprite { region, pivot } => {
                (*region as usize, -pivot.x as f64, pivot.y as f64)
            }
            CompiledAttachmentKind::Mesh(_) | CompiledAttachmentKind::Hitbox { .. } => continue,
            CompiledAttachmentKind::Sequence { cels } => {
                let c = pose.cels.get(s).copied().unwrap_or(-1);
                if c < 0 {
                    continue;
                }
                let Some(cel) = cels.get(c as usize) else {
                    continue;
                };
                let Some(r) = scene.regions.get(cel.region as usize) else {
                    continue;
                };
                (
                    cel.region as usize,
                    cel.offset.x as f64 + r.origin.0 as f64,
                    -(cel.offset.y as f64 + r.origin.1 as f64),
                )
            }
        };
        if region >= scene.regions.len() {
            continue;
        }
        let t = DAffine2::from_mat2_translation(
            DMat2::from_cols(DVec2::new(1.0, 0.0), DVec2::new(0.0, -1.0)),
            DVec2::new(tx, ty),
        );
        out.push(DrawItem {
            slot,
            clip_base: cslot.clip_base,
            region,
            geom: Geometry::Quad(a * t),
            rgb: [color[0], color[1], color[2]],
            alpha,
            blend: cslot.blend_mode,
        });
    }
    out
}

/// World-space bounds `(min_x, min_y, max_x, max_y)` of an item's non-transparent content.
fn item_bounds(scene: &Scene, it: &DrawItem) -> (f64, f64, f64, f64) {
    let mut b = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    match &it.geom {
        Geometry::Quad(m) => {
            let c = scene.regions[it.region].content;
            let (x0, y0) = (c.x as f64, c.y as f64);
            let (x1, y1) = (x0 + c.w as f64, y0 + c.h as f64);
            for (x, y) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
                let p = m.transform_point2(DVec2::new(x, y));
                b = (b.0.min(p.x), b.1.min(p.y), b.2.max(p.x), b.3.max(p.y));
            }
        }
        Geometry::Mesh(tris) => {
            for p in tris.iter().flat_map(|t| t.pos) {
                b = (b.0.min(p.x), b.1.min(p.y), b.2.max(p.x), b.3.max(p.y));
            }
            if tris.is_empty() {
                b = (0.0, 0.0, 0.0, 0.0);
            }
        }
    }
    b
}

type Bounds = Option<(f64, f64, f64, f64)>;

fn union(a: Bounds, b: (f64, f64, f64, f64)) -> Bounds {
    Some(match a {
        None => b,
        Some(a) => (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)),
    })
}

fn world_rect(b: Bounds, margin: u32) -> WorldRect {
    // Absorb float noise so exactly aligned content does not grow a pixel.
    let q = |v: f64| (v * 1000.0).round() / 1000.0;
    let (x0, y0, x1, y1) = match b {
        Some((x0, y0, x1, y1)) => (q(x0).floor(), q(y0).floor(), q(x1).ceil(), q(y1).ceil()),
        None => (0.0, 0.0, 1.0, 1.0),
    };
    let m = margin as i64;
    WorldRect {
        left: x0 as i32 - m as i32,
        top: y1 as i32 + m as i32,
        width: ((x1 - x0) as i64 + 2 * m).max(1) as u32,
        height: ((y1 - y0) as i64 + 2 * m).max(1) as u32,
    }
}

// ------------------------------------------------------------------ compositing

fn blend_channel(mode: BlendMode, cb: f32, cs: f32) -> f32 {
    match mode {
        BlendMode::Normal => cs,
        BlendMode::Additive => (cb + cs).min(1.0),
        BlendMode::Multiply => cb * cs,
        BlendMode::Screen => cb + cs - cb * cs,
    }
}

#[inline]
fn composite(dst: &mut [f32; 4], cs: [f32; 3], a_s: f32, mode: BlendMode) {
    let a_b = dst[3];
    let a_r = a_s + a_b * (1.0 - a_s);
    if a_r <= 0.0 {
        return;
    }
    for c in 0..3 {
        let cb = dst[c];
        let b = blend_channel(mode, cb, cs[c]);
        dst[c] = ((1.0 - a_s) * a_b * cb + a_s * ((1.0 - a_b) * cs[c] + a_b * b)) / a_r;
    }
    dst[3] = a_r;
}

/// Signed edge function of `p` against the edge `a -> b`.
fn edge(a: DVec2, b: DVec2, p: DVec2) -> f64 {
    (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
}

/// Top-left fill rule for a counter-clockwise triangle in Y-up space: a pixel centre exactly on
/// an edge belongs to the triangle only for edges pointing down, or flat edges pointing right (any consistent
/// choice works; this one makes shared edges draw exactly once).
fn edge_owns(a: DVec2, b: DVec2) -> bool {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    dy < 0.0 || (dy == 0.0 && dx > 0.0)
}

fn draw_mesh(
    scene: &Scene,
    it: &DrawItem,
    tris: &[Tri],
    canvas: &mut [[f32; 4]],
    rect: WorldRect,
    mask: Option<&[f32]>,
) {
    let img = &scene.regions[it.region].image;
    for t in tris {
        let [p0, mut p1, mut p2] = t.pos;
        let [u0, mut u1, mut u2] = t.uv;
        let mut area = edge(p0, p1, p2);
        if !area.is_finite() || area.abs() < 1e-12 {
            continue;
        }
        if area < 0.0 {
            // Make it counter-clockwise.
            std::mem::swap(&mut p1, &mut p2);
            std::mem::swap(&mut u1, &mut u2);
            area = -area;
        }
        let min_x = p0.x.min(p1.x).min(p2.x);
        let max_x = p0.x.max(p1.x).max(p2.x);
        let min_y = p0.y.min(p1.y).min(p2.y);
        let max_y = p0.y.max(p1.y).max(p2.y);
        let px0 = ((min_x - rect.left as f64).floor() as i64 - 1).max(0);
        let px1 = ((max_x - rect.left as f64).ceil() as i64 + 1).min(rect.width as i64);
        let py0 = ((rect.top as f64 - max_y).floor() as i64 - 1).max(0);
        let py1 = ((rect.top as f64 - min_y).ceil() as i64 + 1).min(rect.height as i64);
        let (own01, own12, own20) = (edge_owns(p0, p1), edge_owns(p1, p2), edge_owns(p2, p0));
        for py in py0..py1 {
            for px in px0..px1 {
                let w = DVec2::new(
                    rect.left as f64 + px as f64 + 0.5,
                    rect.top as f64 - py as f64 - 0.5,
                );
                // Barycentric weights: w0 is opposite p0 (edge p1 -> p2), and so on.
                let (e12, e20, e01) = (edge(p1, p2, w), edge(p2, p0, w), edge(p0, p1, w));
                let inside = |e: f64, own: bool| e > 0.0 || (e == 0.0 && own);
                if !(inside(e12, own12) && inside(e20, own20) && inside(e01, own01)) {
                    continue;
                }
                let (b0, b1, b2) = (e12 / area, e20 / area, e01 / area);
                let uv = u0 * b0 + u1 * b1 + u2 * b2;
                let fu = uv.x.floor().clamp(0.0, img.width as f64 - 1.0);
                let fv = uv.y.floor().clamp(0.0, img.height as f64 - 1.0);
                let tex = img.pixel(fu as u32, fv as u32);
                if tex[3] == 0 {
                    continue;
                }
                let cs = [
                    (tex[0] as f32 / 255.0 * it.rgb[0]).clamp(0.0, 1.0),
                    (tex[1] as f32 / 255.0 * it.rgb[1]).clamp(0.0, 1.0),
                    (tex[2] as f32 / 255.0 * it.rgb[2]).clamp(0.0, 1.0),
                ];
                let idx = py as usize * rect.width as usize + px as usize;
                let a_s = tex[3] as f32 / 255.0 * it.alpha * mask.map_or(1.0, |m| m[idx]);
                if a_s <= 0.0 {
                    continue;
                }
                composite(&mut canvas[idx], cs, a_s, it.blend);
            }
        }
    }
}

/// Draw one item. With `mask`, the item's alpha is multiplied by the mask value of each pixel
/// (the coverage of the clip base).
fn draw_item(
    scene: &Scene,
    it: &DrawItem,
    canvas: &mut [[f32; 4]],
    rect: WorldRect,
    mask: Option<&[f32]>,
) {
    let m = match &it.geom {
        Geometry::Quad(m) => m,
        Geometry::Mesh(tris) => return draw_mesh(scene, it, tris, canvas, rect, mask),
    };
    let (x0, y0, x1, y1) = item_bounds(scene, it);
    let det = m.matrix2.determinant();
    if !det.is_finite() || det.abs() < 1e-12 {
        return;
    }
    let inv = m.inverse();
    let region = &scene.regions[it.region];
    let img = &region.image;
    // Canvas pixel range covering the item's world AABB.
    let px0 = ((x0 - rect.left as f64).floor() as i64 - 1).max(0);
    let px1 = ((x1 - rect.left as f64).ceil() as i64 + 1).min(rect.width as i64);
    let py0 = ((rect.top as f64 - y1).floor() as i64 - 1).max(0);
    let py1 = ((rect.top as f64 - y0).ceil() as i64 + 1).min(rect.height as i64);
    for py in py0..py1 {
        for px in px0..px1 {
            let world = DVec2::new(
                rect.left as f64 + px as f64 + 0.5,
                rect.top as f64 - py as f64 - 0.5,
            );
            let uv = inv.transform_point2(world);
            let (fu, fv) = (uv.x.floor(), uv.y.floor());
            if fu < 0.0 || fv < 0.0 || fu >= img.width as f64 || fv >= img.height as f64 {
                continue;
            }
            let t = img.pixel(fu as u32, fv as u32);
            if t[3] == 0 {
                continue;
            }
            let cs = [
                (t[0] as f32 / 255.0 * it.rgb[0]).clamp(0.0, 1.0),
                (t[1] as f32 / 255.0 * it.rgb[1]).clamp(0.0, 1.0),
                (t[2] as f32 / 255.0 * it.rgb[2]).clamp(0.0, 1.0),
            ];
            let idx = py as usize * rect.width as usize + px as usize;
            let a_s = t[3] as f32 / 255.0 * it.alpha * mask.map_or(1.0, |m| m[idx]);
            if a_s <= 0.0 {
                continue;
            }
            composite(&mut canvas[idx], cs, a_s, it.blend);
        }
    }
}

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

fn rasterise(scene: &Scene, items: &[DrawItem], rect: WorldRect, scale: u32) -> Image {
    let mut canvas = vec![[0.0f32; 4]; rect.width as usize * rect.height as usize];
    // Clipping: a clipping item is drawn only where its base drew, with its alpha multiplied by
    // the base's coverage there (as Aseprite and Photoshop do). The coverage of the most recent
    // non-clipping item is kept while clipping items follow it.
    let mut mask: Option<(u16, Vec<f32>)> = None;
    for (i, it) in items.iter().enumerate() {
        match it.clip_base {
            None => {
                draw_item(scene, it, &mut canvas, rect, None);
                mask = None;
                if items
                    .get(i + 1)
                    .is_some_and(|n| n.clip_base == Some(it.slot))
                {
                    let mut scratch = vec![[0.0f32; 4]; canvas.len()];
                    draw_item(scene, it, &mut scratch, rect, None);
                    mask = Some((it.slot, scratch.iter().map(|p| p[3]).collect()));
                }
            }
            Some(base) => {
                if let Some((slot, m)) = &mask {
                    if *slot == base {
                        draw_item(scene, it, &mut canvas, rect, Some(m));
                    }
                }
            }
        }
    }
    let mut img = Image::new(rect.width, rect.height);
    for (px, out) in canvas.iter().zip(img.data.chunks_exact_mut(4)) {
        if px[3] > 0.0 {
            out.copy_from_slice(&[to_u8(px[0]), to_u8(px[1]), to_u8(px[2]), to_u8(px[3])]);
        }
    }
    img.scaled(scale)
}

// ------------------------------------------------------------------ public API

struct Timeline {
    /// `(start, end, draw list)` per frame.
    frames: Vec<(Ticks, Ticks, Vec<DrawItem>)>,
    bounds: Bounds,
}

fn check_opts(opts: &RenderOptions) -> Result<(), BakeError> {
    if opts.scale == 0 {
        return Err(BakeError::Invalid("scale must be at least 1".into()));
    }
    if let Canvas::Fixed { width, height, .. } = opts.canvas {
        if width == 0 || height == 0 {
            return Err(BakeError::Invalid("fixed canvas must not be empty".into()));
        }
    }
    Ok(())
}

fn build_timeline(scene: &Scene, clip: &SceneClip, opts: &RenderOptions) -> Timeline {
    let snap = opts.pixel_snap.unwrap_or(scene.pixel_mode);
    let b = frame_boundaries(clip, opts.sampling);
    let mut pose = PoseBuffer::new(&scene.rig);
    let mut state = InstanceState::new(1);
    state.skeleton_scale = Vec2::new(
        if opts.flip_x { -1.0 } else { 1.0 },
        if opts.flip_y { -1.0 } else { 1.0 },
    );
    let mut frames = Vec::with_capacity(b.len().saturating_sub(1));
    let mut bounds: Bounds = None;
    for w in b.windows(2) {
        let t = w[0].as_secs_f64();
        seek(
            &scene.rig,
            &[ClipSample::new(&clip.clip, t)],
            &mut pose,
            &mut state,
            t,
        );
        let items = draw_list(scene, &pose, snap);
        // Clipped content stays inside its base, so it does not widen the bounds.
        for it in items.iter().filter(|it| it.clip_base.is_none()) {
            bounds = union(bounds, item_bounds(scene, it));
        }
        frames.push((w[0], w[1], items));
    }
    Timeline { frames, bounds }
}

fn rect_for(canvas: Canvas, bounds: Bounds, margin: u32) -> WorldRect {
    match canvas {
        Canvas::Auto => world_rect(bounds, margin),
        Canvas::Fixed {
            width,
            height,
            origin_x,
            origin_y,
        } => WorldRect {
            left: -origin_x,
            top: origin_y,
            width,
            height,
        },
    }
}

/// Render several clips of one scene. Each clip gets its own union canvas unless
/// `opts.shared_bounds` is set (or the canvas is fixed). Deterministic.
pub fn render_clips(
    scene: &Scene,
    clips: &[&SceneClip],
    opts: &RenderOptions,
) -> Result<Vec<RenderedClip>, BakeError> {
    check_opts(opts)?;
    let timelines: Vec<Timeline> = clips
        .iter()
        .map(|c| build_timeline(scene, c, opts))
        .collect();
    let shared = timelines.iter().filter_map(|t| t.bounds).fold(None, union);
    let mut out = Vec::with_capacity(clips.len());
    for (clip, tl) in clips.iter().zip(&timelines) {
        let rect = rect_for(
            opts.canvas,
            if opts.shared_bounds {
                shared
            } else {
                tl.bounds
            },
            opts.margin,
        );
        out.push(RenderedClip {
            name: clip.clip.name.clone(),
            looping: clip.clip.looping,
            frames: tl
                .frames
                .iter()
                .map(|(s, e, items)| RenderedFrame {
                    image: rasterise(scene, items, rect, opts.scale),
                    start: *s,
                    end: *e,
                })
                .collect(),
            bounds: rect,
            scale: opts.scale,
        });
    }
    Ok(out)
}

/// Render one clip.
pub fn render_clip(
    scene: &Scene,
    clip: &SceneClip,
    opts: &RenderOptions,
) -> Result<RenderedClip, BakeError> {
    Ok(render_clips(scene, &[clip], opts)?.remove(0))
}

/// Render the pose at one time (seconds) into an explicit world rectangle; the building block
/// for editor previews and golden tests. `scale` and `flip_*` follow `opts`; `sampling` and
/// `canvas` are ignored.
pub fn render_pose_at(
    scene: &Scene,
    clip: &SceneClip,
    seconds: f64,
    rect: WorldRect,
    opts: &RenderOptions,
) -> Result<Image, BakeError> {
    check_opts(opts)?;
    if rect.width == 0 || rect.height == 0 {
        return Err(BakeError::Invalid("canvas must not be empty".into()));
    }
    let snap = opts.pixel_snap.unwrap_or(scene.pixel_mode);
    let mut pose = PoseBuffer::new(&scene.rig);
    let mut state = InstanceState::new(1);
    state.skeleton_scale = Vec2::new(
        if opts.flip_x { -1.0 } else { 1.0 },
        if opts.flip_y { -1.0 } else { 1.0 },
    );
    seek(
        &scene.rig,
        &[ClipSample::new(&clip.clip, seconds)],
        &mut pose,
        &mut state,
        seconds,
    );
    let items = draw_list(scene, &pose, snap);
    Ok(rasterise(scene, &items, rect, opts.scale))
}
