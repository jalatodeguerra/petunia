//! `runtime_format::v1`: versioned transfer types for exported rigs and clips.
//!
//! These are not a serde dump of the internal compiled structs: they are
//! converted from/to [`CompiledRig`] and [`CompiledClip`], so internals can
//! change without breaking exported files. Loaders reject unknown major
//! versions. Handle kinds are an editor concern and do not appear here.
//!
//! v1 is kept for loading existing files (and for the editor's older exports). It cannot carry
//! P2 data: meshes and hitboxes are written as empty `sequence` attachments (so attachment indices
//! stay valid), clip flags, event definitions and deform tracks are left out. Use
//! [`super::v2`] to write.

use std::collections::BTreeMap;

use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::clip::{Handle, HandleKind, IkFlags, Interp, Keyframe};
use crate::math::{InheritMode, Transform2D};
use crate::runtime as rt;
use crate::runtime::*;
use crate::skeleton::BlendMode;
use crate::time::Ticks;

pub const MAJOR: u16 = 1;
pub const MINOR: u16 = 0;

#[derive(Clone, PartialEq, Debug)]
pub enum FormatError {
    Json(String),
    UnsupportedMajor { found: u16, supported: u16 },
    Invalid(String),
}

impl core::fmt::Display for FormatError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            FormatError::Json(e) => write!(f, "invalid runtime json: {e}"),
            FormatError::UnsupportedMajor { found, supported } => {
                write!(
                    f,
                    "unsupported runtime format major version {found} (supported: {supported})"
                )
            }
            FormatError::Invalid(e) => write!(f, "invalid runtime data: {e}"),
        }
    }
}
impl std::error::Error for FormatError {}

pub(crate) fn bad<T>(msg: impl Into<String>) -> Result<T, FormatError> {
    Err(FormatError::Invalid(msg.into()))
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct RuntimeFile {
    /// `(major, minor)`.
    pub format_version: (u16, u16),
    pub rig: Rig,
    pub clips: Vec<Clip>,
    pub atlas: Atlas,
    /// `BoneId` table (16-hex strings) for P2 hot reload; index = bone index.
    #[serde(default)]
    pub bone_ids: Option<Vec<String>>,
}

#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Atlas {
    pub pages: Vec<AtlasPage>,
    pub regions: Vec<AtlasRegion>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct AtlasPage {
    pub image_path: String,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct AtlasRegion {
    pub page: u32,
    pub rect: [u32; 4],
    pub rotated: bool,
    pub trim_offset: [i32; 2],
    pub original_size: [u32; 2],
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Rig {
    pub name: String,
    pub pixels_per_unit: f32,
    pub bones: Vec<Bone>,
    pub slots: Vec<Slot>,
    pub attachments: Vec<Attachment>,
    /// Slot indices, back to front.
    pub draw_order: Vec<u16>,
    pub constraints: Vec<Constraint>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Xform {
    pub x: f32,
    pub y: f32,
    pub rotation: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub shear_x: f32,
    pub shear_y: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Inherit {
    Normal,
    OnlyTranslation,
    NoRotationOrReflection,
    NoScale,
    NoScaleOrReflection,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blend {
    Normal,
    Additive,
    Multiply,
    Screen,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Bone {
    pub name: String,
    pub parent: Option<u16>,
    pub rest: Xform,
    pub length: f32,
    pub inherit: Inherit,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Slot {
    pub name: String,
    pub bone: u16,
    pub default_attachment: Option<u16>,
    pub color: [f32; 4],
    pub blend: Blend,
    pub group_alpha: f32,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Cel {
    /// Atlas region index.
    pub region: u32,
    pub offset: [f32; 2],
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AttachmentKind {
    Sprite { region: u32, pivot: [f32; 2] },
    Sequence { cels: Vec<Cel> },
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Attachment {
    pub slot: u16,
    pub transform: Xform,
    #[serde(flatten)]
    pub kind: AttachmentKind,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Constraint {
    TwoBoneIk {
        name: String,
        parent: u16,
        child: u16,
        target: u16,
        mix: f32,
        softness: f32,
        bend_positive: bool,
        compress: bool,
        stretch: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Curve {
    Stepped,
    Linear,
    Bezier,
}

/// One keyframe. `in_handle`/`out_handle` are `[dt_ticks, dv]` and only present on bezier segments.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Key<T> {
    pub time: i64,
    pub value: T,
    pub curve: Curve,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_handle: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_handle: Option<[f32; 2]>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    X,
    Y,
    Rotation,
    ScaleX,
    ScaleY,
    ShearX,
    ShearY,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct BoneTrack {
    pub bone: u16,
    pub channel: Channel,
    pub keys: Vec<Key<f32>>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct AttachmentTrack {
    pub slot: u16,
    pub keys: Vec<Key<Option<u16>>>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ColorTrack {
    pub slot: u16,
    pub keys: Vec<Key<[f32; 4]>>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct CelTrack {
    pub slot: u16,
    pub attachment: u16,
    /// `-1` = empty cel.
    pub keys: Vec<Key<i32>>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ScalarTrack {
    pub constraint: u16,
    pub keys: Vec<Key<f32>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Flags {
    pub bend_positive: bool,
    pub compress: bool,
    pub stretch: bool,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct FlagsTrack {
    pub constraint: u16,
    pub keys: Vec<Key<Flags>>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Event {
    pub time: i64,
    pub name: String,
    pub int: i32,
    pub float: f32,
    pub string: String,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Clip {
    pub name: String,
    pub duration: i64,
    pub looping: bool,
    pub bone_tracks: Vec<BoneTrack>,
    pub attachment_tracks: Vec<AttachmentTrack>,
    pub color_tracks: Vec<ColorTrack>,
    pub cel_tracks: Vec<CelTrack>,
    pub ik_mix_tracks: Vec<ScalarTrack>,
    pub ik_softness_tracks: Vec<ScalarTrack>,
    pub ik_flags_tracks: Vec<FlagsTrack>,
    /// Sparse `[slot, offset]` lists.
    pub draw_order: Vec<Key<Vec<[i32; 2]>>>,
    pub events: Vec<Event>,
}

// ------------------------------------------------------------ conversions

pub(crate) fn xf_to(t: &Transform2D) -> Xform {
    Xform {
        x: t.x,
        y: t.y,
        rotation: t.rotation,
        scale_x: t.scale_x,
        scale_y: t.scale_y,
        shear_x: t.shear_x,
        shear_y: t.shear_y,
    }
}
pub(crate) fn xf_from(t: &Xform) -> Transform2D {
    Transform2D {
        x: t.x,
        y: t.y,
        rotation: t.rotation,
        scale_x: t.scale_x,
        scale_y: t.scale_y,
        shear_x: t.shear_x,
        shear_y: t.shear_y,
    }
}

pub(crate) fn inherit_to(m: InheritMode) -> Inherit {
    match m {
        InheritMode::Normal => Inherit::Normal,
        InheritMode::OnlyTranslation => Inherit::OnlyTranslation,
        InheritMode::NoRotationOrReflection => Inherit::NoRotationOrReflection,
        InheritMode::NoScale => Inherit::NoScale,
        InheritMode::NoScaleOrReflection => Inherit::NoScaleOrReflection,
    }
}
pub(crate) fn inherit_from(m: Inherit) -> InheritMode {
    match m {
        Inherit::Normal => InheritMode::Normal,
        Inherit::OnlyTranslation => InheritMode::OnlyTranslation,
        Inherit::NoRotationOrReflection => InheritMode::NoRotationOrReflection,
        Inherit::NoScale => InheritMode::NoScale,
        Inherit::NoScaleOrReflection => InheritMode::NoScaleOrReflection,
    }
}
pub(crate) fn blend_to(m: BlendMode) -> Blend {
    match m {
        BlendMode::Normal => Blend::Normal,
        BlendMode::Additive => Blend::Additive,
        BlendMode::Multiply => Blend::Multiply,
        BlendMode::Screen => Blend::Screen,
    }
}
pub(crate) fn blend_from(m: Blend) -> BlendMode {
    match m {
        Blend::Normal => BlendMode::Normal,
        Blend::Additive => BlendMode::Additive,
        Blend::Multiply => BlendMode::Multiply,
        Blend::Screen => BlendMode::Screen,
    }
}

pub(crate) fn key_to<T, U>(k: &Keyframe<T>, f: impl Fn(&T) -> U) -> Key<U> {
    let bez = k.interp == Interp::Bezier;
    Key {
        time: k.time.0,
        value: f(&k.value),
        curve: match k.interp {
            Interp::Stepped => Curve::Stepped,
            Interp::Linear => Curve::Linear,
            Interp::Bezier => Curve::Bezier,
        },
        in_handle: bez.then_some([k.in_handle.dt, k.in_handle.dv]),
        out_handle: bez.then_some([k.out_handle.dt, k.out_handle.dv]),
    }
}
pub(crate) fn key_from<T, U>(k: &Key<T>, f: impl Fn(&T) -> U) -> Keyframe<U> {
    let h = |h: Option<[f32; 2]>| {
        h.map_or(
            Handle {
                dt: 0.0,
                dv: 0.0,
                kind: HandleKind::Free,
            },
            |h| Handle {
                dt: h[0],
                dv: h[1],
                kind: HandleKind::Free,
            },
        )
    };
    Keyframe {
        time: Ticks(k.time),
        value: f(&k.value),
        interp: match k.curve {
            Curve::Stepped => Interp::Stepped,
            Curve::Linear => Interp::Linear,
            Curve::Bezier => Interp::Bezier,
        },
        in_handle: h(k.in_handle),
        out_handle: h(k.out_handle),
    }
}
pub(crate) fn keys_to<T, U>(ks: &[Keyframe<T>], f: impl Fn(&T) -> U + Copy) -> Vec<Key<U>> {
    ks.iter().map(|k| key_to(k, f)).collect()
}
pub(crate) fn keys_from<T, U>(ks: &[Key<T>], f: impl Fn(&T) -> U + Copy) -> Vec<Keyframe<U>> {
    ks.iter().map(|k| key_from(k, f)).collect()
}

pub(crate) fn chan_to(c: BoneChannel) -> Channel {
    match c {
        BoneChannel::X => Channel::X,
        BoneChannel::Y => Channel::Y,
        BoneChannel::Rotation => Channel::Rotation,
        BoneChannel::ScaleX => Channel::ScaleX,
        BoneChannel::ScaleY => Channel::ScaleY,
        BoneChannel::ShearX => Channel::ShearX,
        BoneChannel::ShearY => Channel::ShearY,
    }
}
pub(crate) fn chan_from(c: Channel) -> BoneChannel {
    match c {
        Channel::X => BoneChannel::X,
        Channel::Y => BoneChannel::Y,
        Channel::Rotation => BoneChannel::Rotation,
        Channel::ScaleX => BoneChannel::ScaleX,
        Channel::ScaleY => BoneChannel::ScaleY,
        Channel::ShearX => BoneChannel::ShearX,
        Channel::ShearY => BoneChannel::ShearY,
    }
}

pub fn rig_to_v1(rig: &CompiledRig) -> Rig {
    Rig {
        name: rig.name.clone(),
        pixels_per_unit: rig.pixels_per_unit,
        bones: rig
            .bones
            .iter()
            .map(|b| Bone {
                name: b.name.clone(),
                parent: b.parent,
                rest: xf_to(&b.rest),
                length: b.length,
                inherit: inherit_to(b.inherit_mode),
            })
            .collect(),
        slots: rig
            .slots
            .iter()
            .map(|s| Slot {
                name: s.name.clone(),
                bone: s.bone,
                default_attachment: s.default_attachment,
                color: s.color,
                blend: blend_to(s.blend_mode),
                group_alpha: s.group_alpha,
            })
            .collect(),
        attachments: rig
            .attachments
            .iter()
            .map(|a| Attachment {
                slot: a.slot,
                transform: xf_to(&a.local_transform),
                kind: match &a.kind {
                    CompiledAttachmentKind::Sprite { region, pivot } => AttachmentKind::Sprite {
                        region: *region,
                        pivot: pivot.to_array(),
                    },
                    CompiledAttachmentKind::Sequence { cels } => AttachmentKind::Sequence {
                        cels: cels
                            .iter()
                            .map(|c| Cel {
                                region: c.region,
                                offset: c.offset.to_array(),
                            })
                            .collect(),
                    },
                    // Not representable in v1: an empty sequence draws nothing.
                    CompiledAttachmentKind::Mesh(_) | CompiledAttachmentKind::Hitbox { .. } => {
                        AttachmentKind::Sequence { cels: Vec::new() }
                    }
                },
            })
            .collect(),
        draw_order: rig.draw_order.clone(),
        constraints: rig
            .constraints
            .iter()
            .filter_map(|c| match c {
                // v1 only knows two-bone IK; other constraints are dropped.
                CompiledConstraint::Fabrik { .. } | CompiledConstraint::Transform { .. } => None,
                CompiledConstraint::TwoBoneIk {
                    name,
                    parent,
                    child,
                    target,
                    mix,
                    softness,
                    flags,
                } => Some(Constraint::TwoBoneIk {
                    name: name.clone(),
                    parent: *parent,
                    child: *child,
                    target: *target,
                    mix: *mix,
                    softness: *softness,
                    bend_positive: flags.bend_positive,
                    compress: flags.compress,
                    stretch: flags.stretch,
                }),
            })
            .collect(),
    }
}

/// Convert and validate one v1 constraint against the (already validated) bones.
pub(crate) fn constraint_from_v1(
    c: &Constraint,
    bones: &[CompiledBone],
) -> Result<CompiledConstraint, FormatError> {
    let Constraint::TwoBoneIk {
        name,
        parent,
        child,
        target,
        mix,
        softness,
        bend_positive,
        compress,
        stretch,
    } = c;
    for b in [parent, child, target] {
        if *b as usize >= bones.len() {
            return bad("constraint references a missing bone");
        }
    }
    if bones[*child as usize].parent != Some(*parent) {
        return bad("two-bone IK: child must be a child of parent");
    }
    if !mix.is_finite() || !softness.is_finite() {
        return bad("constraint: non-finite value");
    }
    Ok(CompiledConstraint::TwoBoneIk {
        name: name.clone(),
        parent: *parent,
        child: *child,
        target: *target,
        mix: *mix,
        softness: *softness,
        flags: IkFlags {
            bend_positive: *bend_positive,
            compress: *compress,
            stretch: *stretch,
        },
    })
}

/// Convert and validate. Bone order must be depth-first pre-order with
/// `parent < child`; `subtree_end` is recomputed, never trusted.
pub fn rig_from_v1(r: &Rig) -> Result<CompiledRig, FormatError> {
    let n = r.bones.len();
    if n > u16::MAX as usize
        || r.slots.len() > u16::MAX as usize
        || r.attachments.len() > u16::MAX as usize
    {
        return bad("too many bones, slots or attachments");
    }
    let mut bones: Vec<CompiledBone> = Vec::with_capacity(n);
    for (i, b) in r.bones.iter().enumerate() {
        match b.parent {
            None if i != 0 => return bad(format!("bone {i} has no parent but is not the root")),
            Some(p) if (p as usize) >= i => {
                return bad(format!("bone {i}: parent {p} must precede it"));
            }
            _ => {}
        }
        let rest = xf_from(&b.rest);
        if !rest.is_finite() || !b.length.is_finite() {
            return bad(format!("bone {i}: non-finite value"));
        }
        bones.push(CompiledBone {
            name: b.name.clone(),
            parent: b.parent,
            subtree_end: (i + 1) as u16,
            rest,
            length: b.length,
            inherit_mode: inherit_from(b.inherit),
        });
    }
    // Pre-order check: each bone's parent must lie on the current rightmost path.
    let mut path: Vec<usize> = Vec::new();
    for (i, bone) in bones.iter().enumerate() {
        if let Some(p) = bone.parent {
            while path.last().is_some_and(|top| *top != p as usize) {
                path.pop();
            }
            if path.is_empty() {
                return bad("bones are not in depth-first pre-order");
            }
        }
        path.push(i);
    }
    for i in (1..n).rev() {
        let p = bones[i].parent.expect("checked") as usize;
        bones[p].subtree_end = bones[p].subtree_end.max(bones[i].subtree_end);
    }
    let ns = r.slots.len();
    let na = r.attachments.len();
    let mut slots = Vec::with_capacity(ns);
    for s in &r.slots {
        if s.bone as usize >= n && n > 0 || n == 0 && ns > 0 {
            return bad("slot references a missing bone");
        }
        if s.default_attachment.is_some_and(|a| a as usize >= na) {
            return bad("slot default attachment out of range");
        }
        if !s.color.iter().all(|c| c.is_finite()) || !s.group_alpha.is_finite() {
            return bad("slot: non-finite value");
        }
        slots.push(CompiledSlot {
            name: s.name.clone(),
            bone: s.bone,
            default_attachment: s.default_attachment,
            color: s.color,
            blend_mode: blend_from(s.blend),
            group_alpha: s.group_alpha,
            clip_to_below: false,
            clip_base: None,
        });
    }
    let mut seen = vec![false; ns];
    if r.draw_order.len() != ns {
        return bad("draw_order must list every slot once");
    }
    for &d in &r.draw_order {
        match seen.get_mut(d as usize) {
            Some(s) if !*s => *s = true,
            _ => return bad("draw_order must list every slot once"),
        }
    }
    let mut attachments = Vec::with_capacity(na);
    for a in &r.attachments {
        if a.slot as usize >= ns {
            return bad("attachment references a missing slot");
        }
        attachments.push(CompiledAttachment {
            slot: a.slot,
            local_transform: xf_from(&a.transform),
            kind: match &a.kind {
                AttachmentKind::Sprite { region, pivot } => CompiledAttachmentKind::Sprite {
                    region: *region,
                    pivot: Vec2::from_array(*pivot),
                },
                AttachmentKind::Sequence { cels } => CompiledAttachmentKind::Sequence {
                    cels: cels
                        .iter()
                        .map(|c| CompiledCel {
                            region: c.region,
                            offset: Vec2::from_array(c.offset),
                        })
                        .collect(),
                },
            },
        });
    }
    let constraints = r
        .constraints
        .iter()
        .map(|c| constraint_from_v1(c, &bones))
        .collect::<Result<Vec<_>, _>>()?;
    let mut rig = CompiledRig {
        name: r.name.clone(),
        pixels_per_unit: r.pixels_per_unit,
        bones,
        slots,
        attachments,
        draw_order: r.draw_order.clone(),
        constraints,
        bone_lookup: BTreeMap::new(),
        slot_lookup: BTreeMap::new(),
        events: Vec::new(),
        masks: Vec::new(),
        skins: Vec::new(),
        default_skin: "default".into(),
        ids: None,
    };
    rig.rebuild_lookups();
    Ok(rig)
}

pub fn clip_to_v1(c: &CompiledClip) -> Clip {
    clip_to_v1_mapped(c, Some)
}

/// Like [`clip_to_v1`], remapping constraint indices through `map`; tracks whose constraint maps
/// to `None` are dropped.
fn clip_to_v1_mapped(c: &CompiledClip, map: impl Fn(u16) -> Option<u16>) -> Clip {
    Clip {
        name: c.name.clone(),
        duration: c.duration.0,
        looping: c.looping,
        bone_tracks: c
            .bone_tracks
            .iter()
            .map(|t| BoneTrack {
                bone: t.bone,
                channel: chan_to(t.channel),
                keys: keys_to(&t.keys, |v| *v),
            })
            .collect(),
        attachment_tracks: c
            .attachment_tracks
            .iter()
            .map(|t| AttachmentTrack {
                slot: t.slot,
                keys: keys_to(&t.keys, |v| *v),
            })
            .collect(),
        color_tracks: c
            .color_tracks
            .iter()
            .map(|t| ColorTrack {
                slot: t.slot,
                keys: keys_to(&t.keys, |v| *v),
            })
            .collect(),
        cel_tracks: c
            .cel_tracks
            .iter()
            .map(|t| CelTrack {
                slot: t.slot,
                attachment: t.attachment,
                keys: keys_to(&t.keys, |v| *v),
            })
            .collect(),
        ik_mix_tracks: c
            .ik_mix_tracks
            .iter()
            .filter_map(|t| {
                Some(ScalarTrack {
                    constraint: map(t.constraint)?,
                    keys: keys_to(&t.keys, |v| *v),
                })
            })
            .collect(),
        ik_softness_tracks: c
            .ik_softness_tracks
            .iter()
            .filter_map(|t| {
                Some(ScalarTrack {
                    constraint: map(t.constraint)?,
                    keys: keys_to(&t.keys, |v| *v),
                })
            })
            .collect(),
        ik_flags_tracks: c
            .ik_flags_tracks
            .iter()
            .filter_map(|t| {
                Some(FlagsTrack {
                    constraint: map(t.constraint)?,
                    keys: keys_to(&t.keys, |v| Flags {
                        bend_positive: v.bend_positive,
                        compress: v.compress,
                        stretch: v.stretch,
                    }),
                })
            })
            .collect(),
        draw_order: keys_to(&c.draw_order, |v| {
            v.iter().map(|(s, o)| [*s as i32, *o]).collect()
        }),
        events: c
            .events
            .iter()
            .map(|e| Event {
                time: e.time.0,
                name: e.name.clone(),
                int: e.int,
                float: f32::from_bits(e.float_bits),
                string: e.string.clone(),
            })
            .collect(),
    }
}

pub(crate) fn check_sorted<T>(keys: &[Key<T>], what: &str) -> Result<(), FormatError> {
    if keys.windows(2).any(|w| w[0].time >= w[1].time) {
        return bad(format!(
            "{what}: keys must be sorted by time with unique times"
        ));
    }
    let finite = |h: &Option<[f32; 2]>| h.is_none_or(|h| h[0].is_finite() && h[1].is_finite());
    if keys
        .iter()
        .any(|k| !finite(&k.in_handle) || !finite(&k.out_handle))
    {
        return bad(format!("{what}: non-finite bezier handle"));
    }
    Ok(())
}

/// Convert and validate a clip against its rig's counts.
pub fn clip_from_v1(c: &Clip, rig: &CompiledRig) -> Result<CompiledClip, FormatError> {
    let (nb, ns, na, nc) = (
        rig.bones.len(),
        rig.slots.len(),
        rig.attachments.len(),
        rig.constraints.len(),
    );
    let mut out = CompiledClip {
        name: c.name.clone(),
        duration: Ticks(c.duration),
        looping: c.looping,
        ..Default::default()
    };
    for t in &c.bone_tracks {
        if t.bone as usize >= nb {
            return bad("bone track: bone out of range");
        }
        check_sorted(&t.keys, "bone track")?;
        if t.keys.iter().any(|k| !k.value.is_finite()) {
            return bad("bone track: non-finite value");
        }
        out.bone_tracks.push(rt::BoneTrack {
            bone: t.bone,
            channel: chan_from(t.channel),
            keys: keys_from(&t.keys, |v| *v),
        });
    }
    for t in &c.attachment_tracks {
        if t.slot as usize >= ns
            || t.keys
                .iter()
                .any(|k| k.value.is_some_and(|a| a as usize >= na))
        {
            return bad("attachment track: index out of range");
        }
        check_sorted(&t.keys, "attachment track")?;
        out.attachment_tracks.push(rt::AttachmentTrack {
            slot: t.slot,
            keys: keys_from(&t.keys, |v| *v),
        });
    }
    for t in &c.color_tracks {
        if t.slot as usize >= ns {
            return bad("color track: slot out of range");
        }
        check_sorted(&t.keys, "color track")?;
        if t.keys
            .iter()
            .any(|k| k.value.iter().any(|v| !v.is_finite()))
        {
            return bad("color track: non-finite value");
        }
        out.color_tracks.push(rt::ColorTrack {
            slot: t.slot,
            keys: keys_from(&t.keys, |v| *v),
        });
    }
    for t in &c.cel_tracks {
        if t.slot as usize >= ns || t.attachment as usize >= na {
            return bad("cel track: index out of range");
        }
        check_sorted(&t.keys, "cel track")?;
        out.cel_tracks.push(rt::CelTrack {
            slot: t.slot,
            attachment: t.attachment,
            keys: keys_from(&t.keys, |v| *v),
        });
    }
    for (src, dst) in [
        (&c.ik_mix_tracks, &mut out.ik_mix_tracks),
        (&c.ik_softness_tracks, &mut out.ik_softness_tracks),
    ] {
        for t in src {
            if t.constraint as usize >= nc {
                return bad("constraint track: constraint out of range");
            }
            check_sorted(&t.keys, "constraint track")?;
            if t.keys.iter().any(|k| !k.value.is_finite()) {
                return bad("constraint track: non-finite value");
            }
            dst.push(ConstraintScalarTrack {
                constraint: t.constraint,
                keys: keys_from(&t.keys, |v| *v),
            });
        }
    }
    for t in &c.ik_flags_tracks {
        if t.constraint as usize >= nc {
            return bad("flags track: constraint out of range");
        }
        check_sorted(&t.keys, "flags track")?;
        out.ik_flags_tracks.push(ConstraintFlagsTrack {
            constraint: t.constraint,
            keys: keys_from(&t.keys, |v| IkFlags {
                bend_positive: v.bend_positive,
                compress: v.compress,
                stretch: v.stretch,
            }),
        });
    }
    check_sorted(&c.draw_order, "draw order")?;
    for k in &c.draw_order {
        if k.value.iter().any(|[s, _]| *s < 0 || *s as usize >= ns) {
            return bad("draw order: slot out of range");
        }
    }
    out.draw_order = keys_from(&c.draw_order, |v| {
        v.iter().map(|[s, o]| (*s as u16, *o)).collect()
    });
    if c.events.windows(2).any(|w| w[0].time > w[1].time) {
        return bad("events must be sorted by time");
    }
    if c.events.iter().any(|e| !e.float.is_finite()) {
        return bad("event: non-finite float");
    }
    out.events = c
        .events
        .iter()
        .map(|e| CompiledEvent {
            time: Ticks(e.time),
            name: e.name.clone(),
            int: e.int,
            float_bits: e.float.to_bits(),
            string: e.string.clone(),
        })
        .collect();
    Ok(out)
}

// ------------------------------------------------------------ file level

/// Build a file from a compiled rig and clips. `bone_ids` is filled from the
/// rig's id table when present and `with_bone_ids` is set.
pub fn to_runtime_file(
    rig: &CompiledRig,
    clips: &[CompiledClip],
    atlas: Atlas,
    with_bone_ids: bool,
) -> RuntimeFile {
    // v1 keeps only two-bone IK; renumber the survivors and drop tracks of dropped constraints.
    let mut remap: Vec<Option<u16>> = Vec::with_capacity(rig.constraints.len());
    let mut next = 0u16;
    for c in &rig.constraints {
        if matches!(c, CompiledConstraint::TwoBoneIk { .. }) {
            remap.push(Some(next));
            next += 1;
        } else {
            remap.push(None);
        }
    }
    RuntimeFile {
        format_version: (MAJOR, MINOR),
        rig: rig_to_v1(rig),
        clips: clips
            .iter()
            .map(|c| clip_to_v1_mapped(c, |i| remap.get(i as usize).copied().flatten()))
            .collect(),
        atlas,
        bone_ids: if with_bone_ids {
            rig.ids.as_ref().map(|ids| {
                ids.bones
                    .iter()
                    .map(|b| format!("{:016x}", b.0.get()))
                    .collect()
            })
        } else {
            None
        },
    }
}

/// Validate and convert a whole file. Rejects unknown major versions.
pub fn from_runtime_file(f: &RuntimeFile) -> Result<(CompiledRig, Vec<CompiledClip>), FormatError> {
    if f.format_version.0 != MAJOR {
        return Err(FormatError::UnsupportedMajor {
            found: f.format_version.0,
            supported: MAJOR,
        });
    }
    let rig = rig_from_v1(&f.rig)?;
    let clips = f
        .clips
        .iter()
        .map(|c| clip_from_v1(c, &rig))
        .collect::<Result<Vec<_>, _>>()?;
    for a in rig.attachments.iter() {
        let regions: &mut dyn Iterator<Item = u32> = match &a.kind {
            CompiledAttachmentKind::Sprite { region, .. } => &mut core::iter::once(*region),
            CompiledAttachmentKind::Sequence { cels } => &mut cels.iter().map(|c| c.region),
            CompiledAttachmentKind::Mesh(m) => &mut core::iter::once(m.region),
            CompiledAttachmentKind::Hitbox { .. } => &mut core::iter::empty(),
        };
        for r in regions {
            if r as usize >= f.atlas.regions.len() {
                return bad("attachment references a missing atlas region");
            }
        }
    }
    if f.atlas
        .regions
        .iter()
        .any(|r| r.page as usize >= f.atlas.pages.len())
    {
        return bad("atlas region references a missing page");
    }
    if let Some(ids) = &f.bone_ids {
        if ids.len() != rig.bones.len() {
            return bad("bone_ids length does not match the bone count");
        }
    }
    Ok((rig, clips))
}

#[cfg(feature = "runtime-json")]
/// Parse JSON text. Checks the major version before interpreting the rest, so
/// a future format reports `UnsupportedMajor` rather than a field error.
pub fn parse_json(text: &str) -> Result<RuntimeFile, FormatError> {
    #[derive(Deserialize)]
    struct Probe {
        format_version: (u16, u16),
    }
    let probe: Probe = serde_json::from_str(text).map_err(|e| FormatError::Json(e.to_string()))?;
    if probe.format_version.0 != MAJOR {
        return Err(FormatError::UnsupportedMajor {
            found: probe.format_version.0,
            supported: MAJOR,
        });
    }
    serde_json::from_str(text).map_err(|e| FormatError::Json(e.to_string()))
}

#[cfg(feature = "runtime-json")]
pub fn to_json(f: &RuntimeFile) -> String {
    serde_json::to_string_pretty(f).expect("runtime file serializes")
}

#[cfg(feature = "runtime-json")]
/// Parse and validate in one step.
pub fn load_json(text: &str) -> Result<(CompiledRig, Vec<CompiledClip>), FormatError> {
    from_runtime_file(&parse_json(text)?)
}
