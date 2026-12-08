//! Animation clips, typed per-channel tracks, keyframes and handles.
//! See design doc section 6.

use std::collections::BTreeMap;

use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::id::*;
use crate::time::Ticks;

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct AnimationClip {
    pub name: String,
    pub skeleton: SkeletonId,
    pub duration: Ticks,
    pub fps_hint: f32,
    pub looping: bool,
    pub tracks: BTreeMap<TrackTarget, Track>,
}

impl AnimationClip {
    pub fn new(
        name: impl Into<String>,
        skeleton: SkeletonId,
        duration: Ticks,
        fps_hint: f32,
    ) -> Self {
        Self {
            name: name.into(),
            skeleton,
            duration,
            fps_hint,
            looping: true,
            tracks: BTreeMap::new(),
        }
    }
}

/// One animatable channel. Variants are append-only.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
pub enum TrackTarget {
    BoneX(BoneId),
    BoneY(BoneId),
    BoneRotation(BoneId),
    BoneScaleX(BoneId),
    BoneScaleY(BoneId),
    BoneShearX(BoneId),
    BoneShearY(BoneId),
    SlotAttachment(SlotId),
    SlotColor(SlotId),
    Cel(SlotId, AttachmentId),
    IkMix(ConstraintId),
    IkSoftness(ConstraintId),
    IkFlags(ConstraintId),
    DrawOrder,
    Events,
    /// P2: per-vertex offsets of a mesh attachment (attachment-local art pixels).
    Deform(SlotId, AttachmentId),
    /// P2: a keyable mix channel of any constraint kind that has one (`Constraint::has_channel`):
    /// `Mix` for `Fabrik`, the six transform channels for `Transform`. `TwoBoneIk` keeps
    /// `IkMix`/`IkSoftness`/`IkFlags`.
    ConstraintMix(ConstraintId, ConstraintChannel),
}

/// A keyable mix channel of a constraint. Variants are append-only.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
pub enum ConstraintChannel {
    /// The single mix of a `Fabrik` constraint.
    Mix,
    /// The per-channel mixes of a `Transform` constraint.
    Rotate,
    X,
    Y,
    ScaleX,
    ScaleY,
    ShearY,
}

impl ConstraintChannel {
    /// Index into `TransformChannels::to_array`, or `None` for `Mix`.
    pub fn transform_index(self) -> Option<usize> {
        match self {
            ConstraintChannel::Mix => None,
            ConstraintChannel::Rotate => Some(0),
            ConstraintChannel::X => Some(1),
            ConstraintChannel::Y => Some(2),
            ConstraintChannel::ScaleX => Some(3),
            ConstraintChannel::ScaleY => Some(4),
            ConstraintChannel::ShearY => Some(5),
        }
    }

    pub fn from_transform_index(i: usize) -> Option<Self> {
        Some(match i {
            0 => ConstraintChannel::Rotate,
            1 => ConstraintChannel::X,
            2 => ConstraintChannel::Y,
            3 => ConstraintChannel::ScaleX,
            4 => ConstraintChannel::ScaleY,
            5 => ConstraintChannel::ShearY,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ValueKind {
    Scalar,
    Color,
    Attachment,
    Cel,
    Flags,
    DrawOrder,
    Events,
    Deform,
}

impl TrackTarget {
    pub fn value_kind(&self) -> ValueKind {
        use TrackTarget::*;
        match self {
            BoneX(_) | BoneY(_) | BoneRotation(_) | BoneScaleX(_) | BoneScaleY(_)
            | BoneShearX(_) | BoneShearY(_) | IkMix(_) | IkSoftness(_) | ConstraintMix(..) => {
                ValueKind::Scalar
            }
            SlotColor(_) => ValueKind::Color,
            SlotAttachment(_) => ValueKind::Attachment,
            Cel(..) => ValueKind::Cel,
            IkFlags(_) => ValueKind::Flags,
            DrawOrder => ValueKind::DrawOrder,
            Events => ValueKind::Events,
            Deform(..) => ValueKind::Deform,
        }
    }

    pub fn bone(&self) -> Option<BoneId> {
        use TrackTarget::*;
        match self {
            BoneX(b) | BoneY(b) | BoneRotation(b) | BoneScaleX(b) | BoneScaleY(b)
            | BoneShearX(b) | BoneShearY(b) => Some(*b),
            _ => None,
        }
    }

    pub fn slot(&self) -> Option<SlotId> {
        match self {
            TrackTarget::SlotAttachment(s)
            | TrackTarget::SlotColor(s)
            | TrackTarget::Cel(s, _)
            | TrackTarget::Deform(s, _) => Some(*s),
            _ => None,
        }
    }

    pub fn constraint(&self) -> Option<ConstraintId> {
        match self {
            TrackTarget::IkMix(c)
            | TrackTarget::IkSoftness(c)
            | TrackTarget::IkFlags(c)
            | TrackTarget::ConstraintMix(c, _) => Some(*c),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Interp {
    Stepped,
    #[default]
    Linear,
    Bezier,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum HandleKind {
    #[default]
    Auto,
    AutoClamped,
    Vector,
    Aligned,
    Free,
}

/// Relative to its key: `dt` in ticks, `dv` in value units.
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Handle {
    pub dt: f32,
    pub dv: f32,
    pub kind: HandleKind,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Keyframe<T> {
    pub time: Ticks,
    pub value: T,
    /// Governs the segment AFTER this key.
    pub interp: Interp,
    #[serde(default)]
    pub in_handle: Handle,
    #[serde(default)]
    pub out_handle: Handle,
}

impl<T> Keyframe<T> {
    pub fn linear(time: Ticks, value: T) -> Self {
        Self {
            time,
            value,
            interp: Interp::Linear,
            in_handle: Handle::default(),
            out_handle: Handle::default(),
        }
    }
    pub fn stepped(time: Ticks, value: T) -> Self {
        Self {
            time,
            value,
            interp: Interp::Stepped,
            in_handle: Handle::default(),
            out_handle: Handle::default(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct IkFlags {
    pub bend_positive: bool,
    pub compress: bool,
    pub stretch: bool,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct EventKey {
    pub name: String,
    #[serde(default)]
    pub int: i32,
    #[serde(default)]
    pub float_bits: u32,
    #[serde(default)]
    pub string: String,
}

/// A track's keys, typed by value kind. Keys are sorted by time with unique times.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum Track {
    Scalar(Vec<Keyframe<f32>>),
    Color(Vec<Keyframe<[f32; 4]>>),
    Attachment(Vec<Keyframe<Option<AttachmentId>>>),
    /// Stepped; `None` = empty cel.
    Cel(Vec<Keyframe<Option<CelId>>>),
    /// Stepped.
    Flags(Vec<Keyframe<IkFlags>>),
    /// Sparse offsets: only moved slots are listed.
    DrawOrder(Vec<Keyframe<Vec<(SlotId, i32)>>>),
    Events(Vec<Keyframe<EventKey>>),
    /// Dense per-vertex offsets: every key holds exactly one offset per vertex of the target
    /// mesh. `Linear` blends by the time fraction; `Bezier` blends by the scalar bezier curve
    /// from `0` to `1` shaped by the key handles (`dv` is in blend-factor units); `Stepped` holds.
    Deform(Vec<Keyframe<Vec<Vec2>>>),
}

/// One key of any kind, as carried by `Command::SetKeyframe`.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum KeyValue {
    Scalar(Keyframe<f32>),
    Color(Keyframe<[f32; 4]>),
    Attachment(Keyframe<Option<AttachmentId>>),
    Cel(Keyframe<Option<CelId>>),
    Flags(Keyframe<IkFlags>),
    DrawOrder(Keyframe<Vec<(SlotId, i32)>>),
    Events(Keyframe<EventKey>),
    Deform(Keyframe<Vec<Vec2>>),
}

impl Track {
    pub fn value_kind(&self) -> ValueKind {
        match self {
            Track::Scalar(_) => ValueKind::Scalar,
            Track::Color(_) => ValueKind::Color,
            Track::Attachment(_) => ValueKind::Attachment,
            Track::Cel(_) => ValueKind::Cel,
            Track::Flags(_) => ValueKind::Flags,
            Track::DrawOrder(_) => ValueKind::DrawOrder,
            Track::Events(_) => ValueKind::Events,
            Track::Deform(_) => ValueKind::Deform,
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Track::Scalar(k) => k.len(),
            Track::Color(k) => k.len(),
            Track::Attachment(k) => k.len(),
            Track::Cel(k) => k.len(),
            Track::Flags(k) => k.len(),
            Track::DrawOrder(k) => k.len(),
            Track::Events(k) => k.len(),
            Track::Deform(k) => k.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl KeyValue {
    pub fn value_kind(&self) -> ValueKind {
        match self {
            KeyValue::Scalar(_) => ValueKind::Scalar,
            KeyValue::Color(_) => ValueKind::Color,
            KeyValue::Attachment(_) => ValueKind::Attachment,
            KeyValue::Cel(_) => ValueKind::Cel,
            KeyValue::Flags(_) => ValueKind::Flags,
            KeyValue::DrawOrder(_) => ValueKind::DrawOrder,
            KeyValue::Events(_) => ValueKind::Events,
            KeyValue::Deform(_) => ValueKind::Deform,
        }
    }

    pub fn time(&self) -> Ticks {
        match self {
            KeyValue::Scalar(k) => k.time,
            KeyValue::Color(k) => k.time,
            KeyValue::Attachment(k) => k.time,
            KeyValue::Cel(k) => k.time,
            KeyValue::Flags(k) => k.time,
            KeyValue::DrawOrder(k) => k.time,
            KeyValue::Events(k) => k.time,
            KeyValue::Deform(k) => k.time,
        }
    }
}

/// Blend factor in `[0, 1]`-ish for a segment between two keys of a non-scalar track (deform):
/// `Stepped` holds (`0`), `Linear` is the time fraction, `Bezier` is the scalar curve from `0`
/// to `1` through the keys' handles. Shared by every runtime.
pub fn blend_factor<T>(k0: &Keyframe<T>, k1: &Keyframe<T>, t: f64) -> f32 {
    let t0 = k0.time.0 as f64;
    let span = (k1.time.0 - k0.time.0) as f64;
    match k0.interp {
        Interp::Stepped => 0.0,
        Interp::Linear => {
            if span <= 0.0 {
                0.0
            } else {
                ((t - t0) / span) as f32
            }
        }
        Interp::Bezier => {
            let a = Keyframe {
                time: k0.time,
                value: 0.0f32,
                interp: Interp::Bezier,
                in_handle: k0.in_handle,
                out_handle: k0.out_handle,
            };
            let b = Keyframe {
                time: k1.time,
                value: 1.0f32,
                interp: Interp::Bezier,
                in_handle: k1.in_handle,
                out_handle: k1.out_handle,
            };
            bezier_value(&a, &b, t)
        }
    }
}

/// Solve a cubic Bezier segment between two scalar keys at continuous tick `t`.
/// Handles are relative to their key; `dt` is clamped inside the segment
/// (`k0.out_handle.dt` into `[0, T]`, `k1.in_handle.dt` into `[-T, 0]`, with
/// `T` the segment length), so time stays monotonic and the curve is a function
/// of time. The single solver every runtime uses.
pub fn bezier_value(k0: &Keyframe<f32>, k1: &Keyframe<f32>, t: f64) -> f32 {
    let t0 = k0.time.0 as f64;
    let t1 = k1.time.0 as f64;
    let span = t1 - t0;
    if span <= 0.0 || t <= t0 {
        return k0.value;
    }
    if t >= t1 {
        return k1.value;
    }
    let sane = |v: f32| if v.is_finite() { v as f64 } else { 0.0 };
    let x1 = t0 + sane(k0.out_handle.dt).clamp(0.0, span);
    let x2 = t1 + sane(k1.in_handle.dt).clamp(-span, 0.0);
    let y0 = k0.value as f64;
    let y1 = y0 + sane(k0.out_handle.dv);
    let y3 = k1.value as f64;
    let y2 = y3 + sane(k1.in_handle.dv);
    let cubic = |p0: f64, p1: f64, p2: f64, p3: f64, s: f64| {
        let u = 1.0 - s;
        u * u * u * p0 + 3.0 * u * u * s * p1 + 3.0 * u * s * s * p2 + s * s * s * p3
    };
    let dcubic = |p0: f64, p1: f64, p2: f64, p3: f64, s: f64| {
        let u = 1.0 - s;
        3.0 * u * u * (p1 - p0) + 6.0 * u * s * (p2 - p1) + 3.0 * s * s * (p3 - p2)
    };
    // x(s) is monotonic (control x values are ordered). Newton with a bisection bracket.
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    let mut s = (t - t0) / span;
    for _ in 0..40 {
        let x = cubic(t0, x1, x2, t1, s) - t;
        if x.abs() < 1e-9 {
            break;
        }
        if x > 0.0 {
            hi = s
        } else {
            lo = s
        }
        let dx = dcubic(t0, x1, x2, t1, s);
        let mut next = if dx.abs() > 1e-12 {
            s - x / dx
        } else {
            f64::NAN
        };
        if !(next > lo && next < hi) {
            next = 0.5 * (lo + hi);
        }
        s = next;
    }
    cubic(y0, y1, y2, y3, s) as f32
}
