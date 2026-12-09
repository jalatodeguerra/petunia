//! Animation state and pure helpers: editor mode, channel math for relative
//! keys, clip time arithmetic and temporary (un-keyed) pose edits.
//!
//! Keys are relative to the rest pose (design doc section 4): translation,
//! rotation and shear add to the rest value, scale multiplies it, and
//! rotation is a scalar angle so multi-turn spins survive. Everything here
//! is free of `Document` access so it can be unit-tested directly; the
//! editor operations that use it live in [`crate::animate`].

use std::collections::BTreeMap;

use glam::Vec2;
use petunia_core::clip::{AnimationClip, Keyframe, Track, TrackTarget};
use petunia_core::id::{BoneId, ClipId};
use petunia_core::math::Transform2D;
use petunia_core::time::{TICKS_PER_SECOND, Ticks};
use serde::{Deserialize, Serialize};

/// Which pose the viewport shows and edits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditorMode {
    /// Edits the rest pose (and hierarchy, constraints).
    #[default]
    Setup,
    /// Edits the pose at the playhead of the active clip.
    Animate,
    /// Draws on the selected layer's cel at the playhead (see `paint_mode`).
    Paint,
}

impl EditorMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "setup" => Some(Self::Setup),
            "animate" => Some(Self::Animate),
            "paint" => Some(Self::Paint),
            _ => None,
        }
    }

    /// Modes with a timeline: the playhead moves and the evaluated clip is shown.
    pub fn has_playhead(self) -> bool {
        matches!(self, Self::Animate | Self::Paint)
    }
}

/// One keyable bone transform channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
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

impl Channel {
    pub const ALL: [Channel; 7] = [
        Channel::X,
        Channel::Y,
        Channel::Rotation,
        Channel::ScaleX,
        Channel::ScaleY,
        Channel::ShearX,
        Channel::ShearY,
    ];
    /// What "Insert keyframe" keys for a bone with no pending edits (Blender's Location, Rotation, Scale).
    pub const DEFAULT_KEYED: [Channel; 5] = [
        Channel::X,
        Channel::Y,
        Channel::Rotation,
        Channel::ScaleX,
        Channel::ScaleY,
    ];

    pub fn target(self, bone: BoneId) -> TrackTarget {
        match self {
            Channel::X => TrackTarget::BoneX(bone),
            Channel::Y => TrackTarget::BoneY(bone),
            Channel::Rotation => TrackTarget::BoneRotation(bone),
            Channel::ScaleX => TrackTarget::BoneScaleX(bone),
            Channel::ScaleY => TrackTarget::BoneScaleY(bone),
            Channel::ShearX => TrackTarget::BoneShearX(bone),
            Channel::ShearY => TrackTarget::BoneShearY(bone),
        }
    }

    /// The channel a bone track belongs to.
    pub fn of_target(t: &TrackTarget) -> Option<(BoneId, Channel)> {
        Some(match t {
            TrackTarget::BoneX(b) => (*b, Channel::X),
            TrackTarget::BoneY(b) => (*b, Channel::Y),
            TrackTarget::BoneRotation(b) => (*b, Channel::Rotation),
            TrackTarget::BoneScaleX(b) => (*b, Channel::ScaleX),
            TrackTarget::BoneScaleY(b) => (*b, Channel::ScaleY),
            TrackTarget::BoneShearX(b) => (*b, Channel::ShearX),
            TrackTarget::BoneShearY(b) => (*b, Channel::ShearY),
            _ => return None,
        })
    }

    /// Wire name (`"x"`, `"scale_x"`, ...), the same as the Properties field names.
    pub fn name(self) -> &'static str {
        match self {
            Channel::X => "x",
            Channel::Y => "y",
            Channel::Rotation => "rotation",
            Channel::ScaleX => "scale_x",
            Channel::ScaleY => "scale_y",
            Channel::ShearX => "shear_x",
            Channel::ShearY => "shear_y",
        }
    }

    /// Value of this channel in a *relative* transform (see [`relative_of`]).
    pub fn get(self, t: &Transform2D) -> f32 {
        match self {
            Channel::X => t.x,
            Channel::Y => t.y,
            Channel::Rotation => t.rotation,
            Channel::ScaleX => t.scale_x,
            Channel::ScaleY => t.scale_y,
            Channel::ShearX => t.shear_x,
            Channel::ShearY => t.shear_y,
        }
    }

    pub fn set(self, t: &mut Transform2D, v: f32) {
        match self {
            Channel::X => t.x = v,
            Channel::Y => t.y = v,
            Channel::Rotation => t.rotation = v,
            Channel::ScaleX => t.scale_x = v,
            Channel::ScaleY => t.scale_y = v,
            Channel::ShearX => t.shear_x = v,
            Channel::ShearY => t.shear_y = v,
        }
    }
}

/// The key-space value of `abs` relative to `rest`: translation, rotation and
/// shear subtract, scale divides. Inverse of `Transform2D::apply_relative`.
/// A (near) zero rest scale cannot be divided out, so the key stays at 1.
pub fn relative_of(rest: &Transform2D, abs: &Transform2D) -> Transform2D {
    let ratio = |a: f32, r: f32| if r.abs() < 1e-6 { 1.0 } else { a / r };
    Transform2D {
        x: abs.x - rest.x,
        y: abs.y - rest.y,
        rotation: abs.rotation - rest.rotation,
        scale_x: ratio(abs.scale_x, rest.scale_x),
        scale_y: ratio(abs.scale_y, rest.scale_y),
        shear_x: abs.shear_x - rest.shear_x,
        shear_y: abs.shear_y - rest.shear_y,
    }
}

/// Channels whose value differs between two relative transforms.
pub fn changed_channels(a: &Transform2D, b: &Transform2D) -> Vec<Channel> {
    Channel::ALL
        .into_iter()
        .filter(|c| {
            let (x, y) = (c.get(a), c.get(b));
            (x - y).abs() > 1e-5 * (1.0 + x.abs().max(y.abs()))
        })
        .collect()
}

/// Pending channel values that are not keyed yet (auto-key off). Values are in key space.
pub type TempPose = BTreeMap<(BoneId, Channel), f32>;

/// Playback and editing state of the Animate mode.
#[derive(Clone, Debug)]
pub struct AnimState {
    /// Active clip; `None` or a stale ID falls back to the first clip of the skeleton.
    pub clip: Option<ClipId>,
    /// Playhead in ticks. Whole frames while stopped, fractional while playing.
    pub time: f64,
    pub playing: bool,
    pub auto_key: bool,
    pub temp: TempPose,
    /// `temp` as it was when a modal operator started (restored on cancel).
    pub temp_backup: Option<TempPose>,
    /// Scalar-key edits made inside an open transaction whose derived handles are refreshed when
    /// it commits.
    pub pending_refresh: std::collections::BTreeSet<(ClipId, TrackTarget, Ticks)>,
}

impl Default for AnimState {
    fn default() -> Self {
        Self {
            clip: None,
            time: 0.0,
            playing: false,
            auto_key: true,
            temp: TempPose::new(),
            temp_backup: None,
            pending_refresh: Default::default(),
        }
    }
}

/// Ticks per frame at `fps` (250 at 24 fps). Frame rates that do not divide
/// 6000 evenly are rounded to the nearest tick.
pub fn frame_ticks(fps: f32) -> i64 {
    if !fps.is_finite() || fps <= 0.0 {
        return 250;
    }
    ((TICKS_PER_SECOND as f32 / fps).round() as i64).max(1)
}

/// Whole frames in a clip of `duration` at `fps`.
pub fn clip_frames(duration: Ticks, fps: f32) -> i64 {
    duration.0 / frame_ticks(fps)
}

/// Move a playhead (ticks) by `dt` seconds. Returns the new position and
/// whether playback continues. A looping clip wraps into `[0, duration)`;
/// otherwise the playhead stops on the last frame.
pub fn advance(time: f64, dt: f64, duration: i64, looping: bool) -> (f64, bool) {
    if duration <= 0 {
        return (0.0, false);
    }
    let d = duration as f64;
    let t = time + dt.max(0.0) * TICKS_PER_SECOND as f64;
    if looping {
        (t.rem_euclid(d), true)
    } else if t >= d {
        (d, false)
    } else {
        (t, true)
    }
}

/// Insert or replace a linear scalar key at `time` on `clip`'s track, creating the track.
/// An existing key keeps its interpolation and handles.
pub fn upsert_scalar_key(clip: &mut AnimationClip, target: TrackTarget, time: Ticks, value: f32) {
    let track = clip
        .tracks
        .entry(target)
        .or_insert_with(|| Track::Scalar(Vec::new()));
    let Track::Scalar(keys) = track else { return };
    match keys.binary_search_by_key(&time, |k| k.time) {
        Ok(i) => keys[i].value = value,
        Err(i) => keys.insert(i, Keyframe::linear(time, value)),
    }
}

/// The scalar key at exactly `time`, if any.
pub fn scalar_key_at(
    clip: &AnimationClip,
    target: &TrackTarget,
    time: Ticks,
) -> Option<Keyframe<f32>> {
    match clip.tracks.get(target)? {
        Track::Scalar(keys) => keys
            .binary_search_by_key(&time, |k| k.time)
            .ok()
            .map(|i| keys[i].clone()),
        _ => None,
    }
}

/// Flip as the `skeleton_scale` the evaluator takes.
pub fn flip_scale(flip_x: bool, flip_y: bool) -> Vec2 {
    Vec2::new(
        if flip_x { -1.0 } else { 1.0 },
        if flip_y { -1.0 } else { 1.0 },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_roundtrips_apply_relative() {
        let rest = Transform2D {
            x: 3.0,
            y: -2.0,
            rotation: 0.5,
            scale_x: 2.0,
            scale_y: 0.5,
            shear_x: 0.1,
            shear_y: -0.1,
        };
        let key = Transform2D {
            x: 1.0,
            y: 4.0,
            rotation: 12.0,
            scale_x: 1.5,
            scale_y: 3.0,
            shear_x: 0.2,
            shear_y: 0.3,
        };
        let abs = rest.apply_relative(&key);
        let back = relative_of(&rest, &abs);
        assert!(changed_channels(&back, &key).is_empty(), "{back:?}");
    }

    #[test]
    fn zero_rest_scale_keys_one() {
        let rest = Transform2D {
            scale_x: 0.0,
            ..Transform2D::IDENTITY
        };
        let abs = Transform2D {
            scale_x: 2.0,
            ..Transform2D::IDENTITY
        };
        assert_eq!(relative_of(&rest, &abs).scale_x, 1.0);
    }

    #[test]
    fn changed_channels_lists_only_differences() {
        let a = Transform2D::IDENTITY;
        let b = Transform2D {
            rotation: 0.3,
            scale_y: 2.0,
            ..a
        };
        assert_eq!(
            changed_channels(&a, &b),
            vec![Channel::Rotation, Channel::ScaleY]
        );
    }

    #[test]
    fn frame_arithmetic() {
        assert_eq!(frame_ticks(24.0), 250);
        assert_eq!(frame_ticks(60.0), 100);
        assert_eq!(frame_ticks(0.0), 250);
        assert_eq!(clip_frames(Ticks(6000), 24.0), 24);
    }

    #[test]
    fn advance_loops_and_stops() {
        // 24 frames at 24 fps = 6000 ticks. Half a second is 3000 ticks.
        let (t, playing) = advance(5000.0, 0.5, 6000, true);
        assert!(playing);
        assert!((t - 2000.0).abs() < 1e-9, "{t}");
        let (t, playing) = advance(5000.0, 0.5, 6000, false);
        assert!(!playing);
        assert_eq!(t, 6000.0);
        let (t, playing) = advance(1000.0, 0.25, 6000, false);
        assert!(playing);
        assert!((t - 2500.0).abs() < 1e-9);
        // An empty clip never plays.
        assert_eq!(advance(0.0, 1.0, 0, true), (0.0, false));
        // Negative delta never rewinds.
        assert_eq!(advance(100.0, -1.0, 6000, true).0, 100.0);
    }

    #[test]
    fn upsert_keeps_order_and_replaces() {
        let mut clip = AnimationClip::new(
            "c",
            petunia_core::id::SkeletonId::from_u64(1),
            Ticks(6000),
            24.0,
        );
        let t = TrackTarget::BoneX(BoneId::from_u64(1));
        upsert_scalar_key(&mut clip, t.clone(), Ticks(500), 2.0);
        upsert_scalar_key(&mut clip, t.clone(), Ticks(250), 1.0);
        upsert_scalar_key(&mut clip, t.clone(), Ticks(500), 3.0);
        let Track::Scalar(k) = &clip.tracks[&t] else {
            panic!()
        };
        assert_eq!(k.iter().map(|k| k.time.0).collect::<Vec<_>>(), [250, 500]);
        assert_eq!(k[1].value, 3.0);
        assert_eq!(scalar_key_at(&clip, &t, Ticks(250)).unwrap().value, 1.0);
        assert!(scalar_key_at(&clip, &t, Ticks(300)).is_none());
    }
}
