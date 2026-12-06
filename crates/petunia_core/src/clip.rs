//! Animation clips, typed per-channel tracks, keyframes and handles.
//! See design doc section 6.

use std::collections::BTreeMap;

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
    pub fn new(name: impl Into<String>, skeleton: SkeletonId, duration: Ticks, fps_hint: f32) -> Self {
        Self { name: name.into(), skeleton, duration, fps_hint, looping: true, tracks: BTreeMap::new() }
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
}

impl TrackTarget {
    pub fn value_kind(&self) -> ValueKind {
        use TrackTarget::*;
        match self {
            BoneX(_) | BoneY(_) | BoneRotation(_) | BoneScaleX(_) | BoneScaleY(_) | BoneShearX(_)
            | BoneShearY(_) | IkMix(_) | IkSoftness(_) => ValueKind::Scalar,
            SlotColor(_) => ValueKind::Color,
            SlotAttachment(_) => ValueKind::Attachment,
            Cel(..) => ValueKind::Cel,
            IkFlags(_) => ValueKind::Flags,
            DrawOrder => ValueKind::DrawOrder,
            Events => ValueKind::Events,
        }
    }

    pub fn bone(&self) -> Option<BoneId> {
        use TrackTarget::*;
        match self {
            BoneX(b) | BoneY(b) | BoneRotation(b) | BoneScaleX(b) | BoneScaleY(b) | BoneShearX(b) | BoneShearY(b) => {
                Some(*b)
            }
            _ => None,
        }
    }

    pub fn slot(&self) -> Option<SlotId> {
        match self {
            TrackTarget::SlotAttachment(s) | TrackTarget::SlotColor(s) | TrackTarget::Cel(s, _) => Some(*s),
            _ => None,
        }
    }

    pub fn constraint(&self) -> Option<ConstraintId> {
        match self {
            TrackTarget::IkMix(c) | TrackTarget::IkSoftness(c) | TrackTarget::IkFlags(c) => Some(*c),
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
        Self { time, value, interp: Interp::Linear, in_handle: Handle::default(), out_handle: Handle::default() }
    }
    pub fn stepped(time: Ticks, value: T) -> Self {
        Self { time, value, interp: Interp::Stepped, in_handle: Handle::default(), out_handle: Handle::default() }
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
        }
    }
}

/// Solve a cubic Bezier segment between two scalar keys at continuous tick `t`.
/// Handles are relative to their key; `dt` is clamped inside the segment.
/// The single solver every runtime uses.
pub fn bezier_value(k0: &Keyframe<f32>, k1: &Keyframe<f32>, t: f64) -> f32 {
    todo!("eval agent: bezier_value {k0:?} {k1:?} {t}")
}
