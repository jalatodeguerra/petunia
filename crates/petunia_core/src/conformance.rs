//! Cross-runtime conformance: golden pose outputs of the shared fixture rigs (feature
//! `conformance`).
//!
//! The fixture files live in `crates/petunia_core/tests/conformance/` (see its `README.md`):
//! per rig a runtime file `<name>.json` and `<name>.golden.json`, a serialized [`GoldenSet`].
//! A runtime loads the rig, replays every [`Scenario`] through *its own* pipeline (including its
//! axis conversion and skin/mix handling), converts the result back to core space (Y up) as a
//! [`Frame`] and calls [`compare_frames`] with the set's tolerance. Core produces the goldens
//! with [`run_scenario`] (plain `evaluate`), and the same function is the reference for
//! runtimes that only want to check their conversion code.

use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::eval::{
    ClipSample, InstanceState, PoseBuffer, SampleMode, evaluate, hitbox_world, skin_slot_mesh,
};
use crate::runtime::{CompiledAttachmentKind, CompiledCel, CompiledClip, CompiledRig};

pub const SCHEMA: u32 = 1;
/// Absolute-or-relative tolerance every runtime is held to: `|a - b| <= tol * max(1, |a|)`.
pub const TOLERANCE: f32 = 1e-4;

/// One golden file.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct GoldenSet {
    pub schema: u32,
    /// Runtime file the scenarios run on (JSON v2, next to the golden file).
    pub rig_file: String,
    pub tolerance: f32,
    pub scenarios: Vec<Scenario>,
}

/// Inputs (`skins`, `scale`, `tracks`, `times`) and the expected `frames`.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Scenario {
    pub name: String,
    /// Skin layers by name, later ones winning; empty = the default skin.
    #[serde(default)]
    pub skins: Vec<String>,
    /// Instance `skeleton_scale` (each component +1 or -1).
    pub scale: [f32; 2],
    /// Clips sampled together, in order (one `ClipSample` each).
    pub tracks: Vec<TrackSpec>,
    /// Playhead in seconds, unwrapped, ascending. Every time is one `evaluate` call on the same
    /// instance, so events fire for the interval since the previous time.
    pub times: Vec<f64>,
    /// Filled by the generator; one per entry of `times`.
    #[serde(default)]
    pub frames: Vec<Frame>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct TrackSpec {
    pub clip: String,
    /// Bone mask name (`CompiledRig::mask_index`).
    #[serde(default)]
    pub mask: Option<String>,
    pub weight: f32,
    #[serde(default)]
    pub additive: bool,
}

/// What a runtime has to reproduce for one sample time. Everything is in core space (Y up,
/// art pixels); a runtime with another axis convention converts back before comparing.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Frame {
    pub time: f64,
    /// Per bone, the 2D world matrix `[a, b, c, d, tx, ty]` (x axis, y axis, translation).
    pub bone_world: Vec<[f32; 6]>,
    pub bone_flipped: Vec<bool>,
    /// Active attachment index per slot.
    pub slot_attachment: Vec<Option<u16>>,
    /// Slot color (straight alpha) before group alpha.
    pub slot_color: Vec<[f32; 4]>,
    /// Slot indices, back to front.
    pub draw_order: Vec<u16>,
    /// World-space skinned vertices of every slot whose active attachment is a mesh.
    pub mesh_vertices: Vec<MeshOut>,
    /// World-space polygon of every hitbox attachment of the rig.
    pub hitboxes: Vec<HitboxOut>,
    /// Clip groups in this frame's draw order: a base slot and the clipping slots drawn on it.
    pub clip_groups: Vec<ClipGroup>,
    pub events: Vec<EventOut>,
    /// Every slot showing a sprite or a non-empty cel: the cel index, the atlas region and the
    /// image quad in world space, so skin swaps and cel tracks are compared by what they show.
    #[serde(default)]
    pub sprites: Vec<SpriteOut>,
}

/// A sprite or cel quad of one slot.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct SpriteOut {
    pub slot: u16,
    pub attachment: u16,
    /// The slot's cel index (`PoseBuffer::cels`); `-1` for a sprite.
    pub cel: i32,
    /// Atlas region index shown.
    pub region: u32,
    /// World-space (Y up) corners of the region image, original (untrimmed) size: top-left,
    /// top-right, bottom-right, bottom-left.
    pub corners: [[f32; 2]; 4],
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct MeshOut {
    pub slot: u16,
    pub attachment: u16,
    pub vertices: Vec<[f32; 2]>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct HitboxOut {
    pub attachment: u16,
    pub name: String,
    pub points: Vec<[f32; 2]>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ClipGroup {
    /// The base slot (`CompiledSlot::clip_base`).
    pub base: u16,
    /// Clipping slots of this base, in draw order.
    pub layers: Vec<u16>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct EventOut {
    pub name: String,
    pub int: i32,
    pub float: f32,
    pub string: String,
}

/// Clip groups of a draw order: each base that has at least one clipping slot, in the order the
/// bases are drawn.
pub fn clip_groups(rig: &CompiledRig, draw_order: &[u16]) -> Vec<ClipGroup> {
    let mut out: Vec<ClipGroup> = Vec::new();
    for &s in draw_order {
        let Some(base) = rig.slots.get(s as usize).and_then(|s| s.clip_base) else {
            continue;
        };
        match out.iter_mut().find(|g| g.base == base) {
            Some(g) => g.layers.push(s),
            None => out.push(ClipGroup {
                base,
                layers: vec![s],
            }),
        }
    }
    // Order groups by where their base is drawn.
    let pos = |s: u16| {
        draw_order
            .iter()
            .position(|d| *d == s)
            .unwrap_or(usize::MAX)
    };
    out.sort_by_key(|g| pos(g.base));
    out
}

/// The 2D matrix of a world pose as `[a, b, c, d, tx, ty]`.
pub fn mat6(a: &glam::Affine3A) -> [f32; 6] {
    [
        a.matrix3.x_axis.x,
        a.matrix3.x_axis.y,
        a.matrix3.y_axis.x,
        a.matrix3.y_axis.y,
        a.translation.x,
        a.translation.y,
    ]
}

/// Core's reference [`Frame`] for an evaluated pose.
///
/// `region_sizes` is the original (untrimmed) pixel size per atlas region.
pub fn frame_of(
    rig: &CompiledRig,
    clips: &[&CompiledClip],
    pose: &PoseBuffer,
    time: f64,
    region_sizes: &[[f32; 2]],
) -> Frame {
    let mut f = Frame {
        time,
        bone_world: pose.world.iter().map(|w| mat6(&w.affine)).collect(),
        bone_flipped: pose.world.iter().map(|w| w.flipped).collect(),
        slot_attachment: pose.attachments.clone(),
        slot_color: pose.colors.clone(),
        draw_order: pose.draw_order.clone(),
        clip_groups: clip_groups(rig, &pose.draw_order),
        ..Frame::default()
    };
    let mut verts: Vec<Vec2> = Vec::new();
    for s in 0..rig.slots.len() as u16 {
        if let Some(a) = skin_slot_mesh(rig, pose, s, &mut verts) {
            f.mesh_vertices.push(MeshOut {
                slot: s,
                attachment: a,
                vertices: verts.iter().map(|v| v.to_array()).collect(),
            });
        }
    }
    for s in 0..rig.slots.len() {
        let Some(ai) = pose.attachments.get(s).copied().flatten() else {
            continue;
        };
        let Some(att) = rig.attachments.get(ai as usize) else {
            continue;
        };
        let (cel, region, corner) = match &att.kind {
            CompiledAttachmentKind::Sprite { region, pivot } => (-1, *region, [-pivot.x, -pivot.y]),
            CompiledAttachmentKind::Sequence { cels } => {
                let c = pose.cels.get(s).copied().unwrap_or(-1);
                match usize::try_from(c).ok().and_then(|c| cels.get(c)) {
                    Some(cel) if cel.region != CompiledCel::EMPTY_REGION => {
                        (c, cel.region, [cel.offset.x, cel.offset.y])
                    }
                    _ => continue,
                }
            }
            _ => continue,
        };
        let Some(size) = region_sizes.get(region as usize) else {
            continue;
        };
        let bone = rig.slots[s].bone as usize;
        let a = pose.world[bone].affine * att.local_transform.to_affine();
        // Image pixels are Y down from the corner; attachment space is Y up.
        let pt = |u: f32, v: f32| {
            let p = a.transform_point3(glam::Vec3::new(corner[0] + u, -(corner[1] + v), 0.0));
            [p.x, p.y]
        };
        f.sprites.push(SpriteOut {
            slot: s as u16,
            attachment: ai,
            cel,
            region,
            corners: [
                pt(0.0, 0.0),
                pt(size[0], 0.0),
                pt(size[0], size[1]),
                pt(0.0, size[1]),
            ],
        });
    }
    for (i, att) in rig.attachments.iter().enumerate() {
        if let CompiledAttachmentKind::Hitbox { name, .. } = &att.kind {
            hitbox_world(rig, pose, i as u16, &mut verts);
            f.hitboxes.push(HitboxOut {
                attachment: i as u16,
                name: name.clone(),
                points: verts.iter().map(|v| v.to_array()).collect(),
            });
        }
    }
    for ev in &pose.events {
        if let Some(e) = clips
            .get(ev.sample as usize)
            .and_then(|c| c.events.get(ev.event as usize))
        {
            f.events.push(EventOut {
                name: e.name.clone(),
                int: e.int,
                float: f32::from_bits(e.float_bits),
                string: e.string.clone(),
            });
        }
    }
    f
}

/// The rig a scenario runs on: `skins` layered over the default skin.
pub fn scenario_rig(rig: &CompiledRig, sc: &Scenario) -> Result<CompiledRig, String> {
    let mut layers = Vec::new();
    for name in &sc.skins {
        layers.push(
            rig.skin_index(name)
                .ok_or_else(|| format!("{}: no skin '{name}'", sc.name))?,
        );
    }
    Ok(rig.with_skins(&layers))
}

/// Replay a scenario with core's evaluator: the reference output.
pub fn run_scenario(
    rig: &CompiledRig,
    clips: &[CompiledClip],
    sc: &Scenario,
    region_sizes: &[[f32; 2]],
) -> Result<Vec<Frame>, String> {
    let rig = scenario_rig(rig, sc)?;
    let mut specs: Vec<(&CompiledClip, Option<u16>, &TrackSpec)> = Vec::new();
    for t in &sc.tracks {
        let clip = clips
            .iter()
            .find(|c| c.name == t.clip)
            .ok_or_else(|| format!("{}: no clip '{}'", sc.name, t.clip))?;
        let mask = match &t.mask {
            Some(m) => Some(
                rig.mask_index(m)
                    .ok_or_else(|| format!("{}: no mask '{m}'", sc.name))?,
            ),
            None => None,
        };
        specs.push((clip, mask, t));
    }
    let refs: Vec<&CompiledClip> = specs.iter().map(|s| s.0).collect();
    let mut pose = PoseBuffer::new(&rig);
    let mut state = InstanceState::new(specs.len().max(1));
    state.skeleton_scale = Vec2::from(sc.scale);
    let mut frames = Vec::with_capacity(sc.times.len());
    let mut prev = 0.0;
    for &t in &sc.times {
        let samples: Vec<ClipSample> = specs
            .iter()
            .map(|(clip, mask, spec)| {
                let mut s = ClipSample::new(clip, t);
                s.weight = spec.weight;
                s.mode = if spec.additive {
                    SampleMode::Additive
                } else {
                    SampleMode::Override
                };
                s.mask = *mask;
                s
            })
            .collect();
        evaluate(&rig, &samples, &mut pose, &mut state, t - prev);
        prev = t;
        frames.push(frame_of(&rig, &refs, &pose, t, region_sizes));
    }
    Ok(frames)
}

/// Mismatches between an expected and an actual frame (empty = equal within `tol`).
pub fn compare_frames(expected: &Frame, actual: &Frame, tol: f32) -> Vec<String> {
    let mut out = Vec::new();
    cmp_frames(expected, actual, tol, &mut out);
    out
}

fn near(a: f32, b: f32, tol: f32) -> bool {
    a.is_finite() && b.is_finite() && (a - b).abs() <= tol * a.abs().max(1.0)
}

fn cmp_floats(what: &str, a: &[f32], b: &[f32], tol: f32, out: &mut Vec<String>) {
    if a.len() != b.len() {
        out.push(format!("{what}: {} values vs {}", a.len(), b.len()));
        return;
    }
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        if !near(*x, *y, tol) {
            out.push(format!("{what}[{i}]: expected {x}, got {y}"));
        }
    }
}

fn cmp_eq<T: PartialEq + core::fmt::Debug>(what: &str, a: &T, b: &T, out: &mut Vec<String>) {
    if a != b {
        out.push(format!("{what}: expected {a:?}, got {b:?}"));
    }
}

fn flat2(v: &[[f32; 2]]) -> Vec<f32> {
    v.iter().flatten().copied().collect()
}

fn cmp_frames(e: &Frame, a: &Frame, tol: f32, out: &mut Vec<String>) {
    let t = format!("t={}", e.time);
    cmp_eq(
        &format!("{t} bone count"),
        &e.bone_world.len(),
        &a.bone_world.len(),
        out,
    );
    if e.bone_world.len() == a.bone_world.len() {
        for (i, (x, y)) in e.bone_world.iter().zip(&a.bone_world).enumerate() {
            cmp_floats(&format!("{t} bone {i} world"), x, y, tol, out);
        }
    }
    cmp_eq(
        &format!("{t} bone flipped"),
        &e.bone_flipped,
        &a.bone_flipped,
        out,
    );
    cmp_eq(
        &format!("{t} slot attachments"),
        &e.slot_attachment,
        &a.slot_attachment,
        out,
    );
    if e.slot_color.len() == a.slot_color.len() {
        for (i, (x, y)) in e.slot_color.iter().zip(&a.slot_color).enumerate() {
            cmp_floats(&format!("{t} slot {i} color"), x, y, tol, out);
        }
    } else {
        out.push(format!("{t} slot color count differs"));
    }
    cmp_eq(
        &format!("{t} draw order"),
        &e.draw_order,
        &a.draw_order,
        out,
    );
    cmp_eq(
        &format!("{t} clip groups"),
        &e.clip_groups,
        &a.clip_groups,
        out,
    );
    cmp_eq(
        &format!("{t} events"),
        &e.events
            .iter()
            .map(|x| (&x.name, x.int, x.float.to_bits(), &x.string))
            .collect::<Vec<_>>(),
        &a.events
            .iter()
            .map(|x| (&x.name, x.int, x.float.to_bits(), &x.string))
            .collect::<Vec<_>>(),
        out,
    );
    if e.mesh_vertices.len() != a.mesh_vertices.len() {
        out.push(format!(
            "{t} mesh count: expected {}, got {}",
            e.mesh_vertices.len(),
            a.mesh_vertices.len()
        ));
    } else {
        for (x, y) in e.mesh_vertices.iter().zip(&a.mesh_vertices) {
            if (x.slot, x.attachment) != (y.slot, y.attachment) {
                out.push(format!("{t} mesh slot/attachment differs"));
                continue;
            }
            cmp_floats(
                &format!("{t} mesh slot {} vertices", x.slot),
                &flat2(&x.vertices),
                &flat2(&y.vertices),
                tol,
                out,
            );
        }
    }
    if e.sprites.len() != a.sprites.len() {
        out.push(format!(
            "{t} sprite count: expected {}, got {}",
            e.sprites.len(),
            a.sprites.len()
        ));
    } else {
        for (x, y) in e.sprites.iter().zip(&a.sprites) {
            if (x.slot, x.attachment, x.cel, x.region) != (y.slot, y.attachment, y.cel, y.region) {
                out.push(format!(
                    "{t} slot {} sprite: expected attachment {} cel {} region {}, got attachment {} cel {} region {}",
                    x.slot, x.attachment, x.cel, x.region, y.attachment, y.cel, y.region
                ));
                continue;
            }
            cmp_floats(
                &format!("{t} slot {} sprite corners", x.slot),
                &flat2(&x.corners),
                &flat2(&y.corners),
                tol,
                out,
            );
        }
    }
    if e.hitboxes.len() != a.hitboxes.len() {
        out.push(format!("{t} hitbox count differs"));
    } else {
        for (x, y) in e.hitboxes.iter().zip(&a.hitboxes) {
            if (x.attachment, &x.name) != (y.attachment, &y.name) {
                out.push(format!("{t} hitbox identity differs"));
                continue;
            }
            cmp_floats(
                &format!("{t} hitbox '{}'", x.name),
                &flat2(&x.points),
                &flat2(&y.points),
                tol,
                out,
            );
        }
    }
}

/// Compare whole scenario outputs.
pub fn compare_scenario(expected: &Scenario, actual: &[Frame], tol: f32) -> Vec<String> {
    let mut out = Vec::new();
    if expected.frames.len() != actual.len() {
        out.push(format!(
            "{}: {} frames expected, got {}",
            expected.name,
            expected.frames.len(),
            actual.len()
        ));
        return out;
    }
    for (e, a) in expected.frames.iter().zip(actual) {
        for m in compare_frames(e, a, tol) {
            out.push(format!("{}: {m}", expected.name));
        }
    }
    out
}

pub fn parse_golden(text: &str) -> Result<GoldenSet, String> {
    let g: GoldenSet = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if g.schema != SCHEMA {
        return Err(format!(
            "golden schema {} is not supported ({SCHEMA})",
            g.schema
        ));
    }
    Ok(g)
}

pub fn golden_to_json(g: &GoldenSet) -> String {
    let mut s = serde_json::to_string_pretty(g).expect("golden serializes");
    s.push('\n');
    s
}
