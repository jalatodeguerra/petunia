//! Zero-allocation pose evaluation: reset, sample & blend, FK + constraints,
//! (P3 physics hook), output. See design doc section 6.
//!
//! All buffers live in [`PoseBuffer`] / [`InstanceState`] and are sized at
//! construction, so [`evaluate`] never touches the heap.

use glam::{Mat2, Vec2};

use crate::clip::{IkFlags, Interp, Keyframe, bezier_value, blend_factor};
use crate::math::{
    EPS, Transform2D, WorldBonePose, atan2, compose_root, compose_world, inherited_linear,
    linear_2d, sin_cos, translation_2d, wrap_angle,
};
use crate::runtime::{
    BoneChannel, CompiledAttachmentKind, CompiledBoneMask, CompiledClip, CompiledConstraint,
    CompiledMesh, CompiledRig, MAX_FABRIK_ITERATIONS,
};
use crate::time::TICKS_PER_SECOND;

/// Discrete channels (attachment, cel, draw order, IK flags) switch when a
/// sample's weight reaches this value.
pub const DISCRETE_THRESHOLD: f32 = 0.5;

/// Default number of event slots reserved in a [`PoseBuffer`].
pub const DEFAULT_EVENT_CAPACITY: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SampleMode {
    /// Blend towards the clip's values by `weight`.
    #[default]
    Override,
    /// Add offsets (translation, rotation, shear) and multiply scale, scaled by `weight`.
    Additive,
}

/// One active clip, as the caller wants it sampled this frame.
#[derive(Clone, Copy, Debug)]
pub struct ClipSample<'a> {
    pub clip: &'a CompiledClip,
    /// Playhead in seconds. Unwrapped: for a looping clip it keeps growing and
    /// the evaluator wraps it, which is how loop wraps are detected for events.
    pub time: f64,
    /// `0..=1`.
    pub weight: f32,
    pub mode: SampleMode,
    /// Playback direction hint, used only for the first `evaluate` after construction,
    /// `reset` or `clear_prev` (afterwards the direction is the sign of the playhead
    /// delta). Forward start behaves as `prev = -1 tick`; reverse start (`true`) mirrors
    /// it as `prev = duration + 1 tick`, so an event at `duration` fires once at the
    /// start of reverse play. Set it with [`ClipSample::reversed`].
    pub reverse: bool,
    /// Index into `CompiledRig::masks` (see `CompiledRig::mask_index`): a mix track that only
    /// affects the masked bones. `None` = the whole rig.
    ///
    /// A masked sample drives only the bone tracks of covered bones, the attachment, cel, color
    /// and deform tracks of slots whose bone is covered, and the constraint tracks of
    /// constraints whose driven bones are all covered. It never changes the draw order (a
    /// global channel). Events still fire. An index with no mask covers nothing.
    pub mask: Option<u16>,
}

impl<'a> ClipSample<'a> {
    pub fn new(clip: &'a CompiledClip, time: f64) -> Self {
        Self {
            clip,
            time,
            weight: 1.0,
            mode: SampleMode::Override,
            reverse: false,
            mask: None,
        }
    }

    /// Restrict this sample to the bone mask `mask` (an index into `CompiledRig::masks`).
    pub fn with_mask(mut self, mask: u16) -> Self {
        self.mask = Some(mask);
        self
    }

    /// Mark this sample as playing in reverse (see [`ClipSample::reverse`]).
    pub fn reversed(mut self) -> Self {
        self.reverse = true;
        self
    }
}

/// A fired event: `samples[sample].clip.events[event]`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FiredEvent {
    pub sample: u16,
    pub event: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct IkState {
    pub mix: f32,
    pub softness: f32,
    pub flags: IkFlags,
}

/// Caller-owned output of evaluation.
#[derive(Clone, Debug)]
pub struct PoseBuffer {
    pub local: Vec<Transform2D>,
    pub world: Vec<WorldBonePose>,
    /// Active attachment per slot (index into `CompiledRig::attachments`).
    pub attachments: Vec<Option<u16>>,
    /// Current cel index per slot (`-1` = empty); meaningful for `Sequence` attachments.
    pub cels: Vec<i32>,
    pub colors: Vec<[f32; 4]>,
    /// Slot indices back to front.
    pub draw_order: Vec<u16>,
    pub ik: Vec<IkState>,
    /// Per-channel mixes of `Transform` constraints (rotation, x, y, scale x, scale y,
    /// shear y); defaults for the other kinds.
    pub channel_mix: Vec<[f32; 6]>,
    /// Deform offsets per slot (attachment-local art pixels), meaningful when
    /// `deform_attachment[slot]` equals the slot's active attachment: then it holds one offset
    /// per vertex of that mesh. Empty otherwise. Capacity is reserved up front (the largest mesh
    /// on the slot), so evaluation does not allocate.
    pub deform: Vec<Vec<Vec2>>,
    /// Attachment the `deform` offsets of each slot belong to.
    pub deform_attachment: Vec<Option<u16>>,
    /// Events fired by the last evaluation. Capacity is reserved up front.
    pub events: Vec<FiredEvent>,
    /// Events that did not fit in `events` during the last evaluation.
    pub dropped_events: u32,
    event_cap: usize,
    setup_pos: Vec<u16>,
    scratch_order: Vec<i32>,
    scratch_moved: Vec<bool>,
    // FABRIK scratch, sized for the longest chain of the rig.
    fab_pos: Vec<Vec2>,
    fab_len: Vec<f32>,
    fab_pre: Vec<(f32, f32)>,
    fab_step: Vec<(f32, f32)>,
}

impl PoseBuffer {
    pub fn new(rig: &CompiledRig) -> Self {
        Self::with_event_capacity(rig, DEFAULT_EVENT_CAPACITY)
    }

    pub fn with_event_capacity(rig: &CompiledRig, events: usize) -> Self {
        let nb = rig.bones.len();
        let ns = rig.slots.len();
        let mut setup_pos = vec![0u16; ns];
        for (i, s) in rig.draw_order.iter().enumerate() {
            if let Some(p) = setup_pos.get_mut(*s as usize) {
                *p = i as u16;
            }
        }
        let mut deform_cap = vec![0usize; ns];
        for a in &rig.attachments {
            if let CompiledAttachmentKind::Mesh(m) = &a.kind {
                if let Some(c) = deform_cap.get_mut(a.slot as usize) {
                    *c = (*c).max(m.vertices.len());
                }
            }
        }
        let max_chain = rig
            .constraints
            .iter()
            .map(|c| match c {
                CompiledConstraint::Fabrik { chain, .. } => chain.len(),
                _ => 0,
            })
            .max()
            .unwrap_or(0);
        let mut p = Self {
            local: vec![Transform2D::IDENTITY; nb],
            world: vec![WorldBonePose::IDENTITY; nb],
            attachments: vec![None; ns],
            cels: vec![0; ns],
            colors: vec![[1.0; 4]; ns],
            draw_order: vec![0; ns],
            ik: vec![
                IkState {
                    mix: 1.0,
                    softness: 0.0,
                    flags: IkFlags::default()
                };
                rig.constraints.len()
            ],
            channel_mix: vec![[1.0; 6]; rig.constraints.len()],
            deform: deform_cap.iter().map(|c| Vec::with_capacity(*c)).collect(),
            deform_attachment: vec![None; ns],
            events: Vec::with_capacity(events),
            dropped_events: 0,
            event_cap: events,
            setup_pos,
            scratch_order: vec![-1; ns],
            scratch_moved: vec![false; ns],
            fab_pos: vec![Vec2::ZERO; max_chain + 1],
            fab_len: vec![0.0; max_chain + 1],
            fab_pre: vec![(0.0, 1.0); max_chain],
            fab_step: vec![(0.0, 1.0); max_chain],
        };
        p.reset_to_rest(rig);
        p
    }

    /// Stage 1: copy rest transforms, default attachments, draw order and constraint defaults.
    pub fn reset_to_rest(&mut self, rig: &CompiledRig) {
        for (l, b) in self.local.iter_mut().zip(&rig.bones) {
            *l = b.rest;
        }
        for (i, s) in rig.slots.iter().enumerate() {
            self.attachments[i] = s.default_attachment;
            self.cels[i] = 0;
            self.colors[i] = s.color;
        }
        self.draw_order.copy_from_slice(&rig.draw_order);
        for d in &mut self.deform {
            d.clear();
        }
        self.deform_attachment.iter_mut().for_each(|a| *a = None);
        for ((st, ch), c) in self
            .ik
            .iter_mut()
            .zip(self.channel_mix.iter_mut())
            .zip(&rig.constraints)
        {
            *st = match c {
                CompiledConstraint::TwoBoneIk {
                    mix,
                    softness,
                    flags,
                    ..
                } => IkState {
                    mix: *mix,
                    softness: *softness,
                    flags: *flags,
                },
                CompiledConstraint::Fabrik { mix, stretch, .. } => IkState {
                    mix: *mix,
                    softness: 0.0,
                    flags: IkFlags {
                        stretch: *stretch,
                        ..IkFlags::default()
                    },
                },
                CompiledConstraint::Transform { .. } => IkState {
                    mix: 1.0,
                    softness: 0.0,
                    flags: IkFlags::default(),
                },
            };
            *ch = match c {
                CompiledConstraint::Transform { mix, .. } => *mix,
                _ => [1.0; 6],
            };
        }
        self.events.clear();
        self.dropped_events = 0;
    }

    fn push_event(&mut self, e: FiredEvent) {
        if self.events.len() < self.event_cap {
            self.events.push(e);
        } else {
            self.dropped_events += 1;
        }
    }
}

/// Per-instance playback state.
#[derive(Clone, Debug)]
pub struct InstanceState {
    /// Each component `+1` or `-1`. Applied at the root, carried down by inheritance.
    pub skeleton_scale: Vec2,
    /// Previous playhead (ticks, unwrapped) per sample slot; NaN = not started.
    prev_ticks: Vec<f64>,
}

impl InstanceState {
    /// `max_samples` is how many simultaneous samples event tracking supports.
    pub fn new(max_samples: usize) -> Self {
        Self {
            skeleton_scale: Vec2::ONE,
            prev_ticks: vec![f64::NAN; max_samples],
        }
    }

    /// Override where sample `i` is considered to have been, e.g. to start
    /// reverse play at the end of a clip (`duration + 1 tick`).
    pub fn set_prev_ticks(&mut self, i: usize, ticks: f64) {
        if let Some(p) = self.prev_ticks.get_mut(i) {
            *p = ticks;
        }
    }

    pub fn clear_prev(&mut self) {
        self.prev_ticks.iter_mut().for_each(|p| *p = f64::NAN);
    }
}

// ------------------------------------------------------------ sampling

fn local_ticks(clip: &CompiledClip, t: f64) -> f64 {
    let d = clip.duration.0 as f64;
    if d <= 0.0 {
        0.0
    } else if clip.looping {
        t.rem_euclid(d)
    } else {
        t.clamp(0.0, d)
    }
}

fn seg_index<T>(keys: &[Keyframe<T>], t: f64) -> usize {
    keys.partition_point(|k| k.time.0 as f64 <= t)
}

pub fn sample_scalar(keys: &[Keyframe<f32>], t: f64) -> Option<f32> {
    let i = seg_index(keys, t);
    if keys.is_empty() {
        return None;
    }
    if i == 0 {
        return Some(keys[0].value);
    }
    if i == keys.len() {
        return Some(keys[i - 1].value);
    }
    let (k0, k1) = (&keys[i - 1], &keys[i]);
    Some(match k0.interp {
        Interp::Stepped => k0.value,
        Interp::Linear => {
            let f = ((t - k0.time.0 as f64) / (k1.time.0 - k0.time.0) as f64) as f32;
            k0.value + (k1.value - k0.value) * f
        }
        Interp::Bezier => bezier_value(k0, k1, t),
    })
}

/// Sampled deform: the base key and, when blending, the next key with its factor.
type DeformSpan<'a> = (&'a [Vec2], Option<(&'a [Vec2], f32)>);

/// The two keys around `t` and the blend factor between them (`b` is `None` outside the keys or
/// on a stepped segment, where `a` alone applies).
fn sample_deform(keys: &[Keyframe<Vec<Vec2>>], t: f64) -> Option<DeformSpan<'_>> {
    let i = seg_index(keys, t);
    if keys.is_empty() {
        return None;
    }
    if i == 0 {
        return Some((&keys[0].value, None));
    }
    if i == keys.len() {
        return Some((&keys[i - 1].value, None));
    }
    let (k0, k1) = (&keys[i - 1], &keys[i]);
    if k0.interp == Interp::Stepped {
        return Some((&k0.value, None));
    }
    let f = blend_factor(k0, k1, t);
    Some((&k0.value, Some((&k1.value, f))))
}

fn sample_color(keys: &[Keyframe<[f32; 4]>], t: f64) -> Option<[f32; 4]> {
    let i = seg_index(keys, t);
    if keys.is_empty() {
        return None;
    }
    if i == 0 {
        return Some(keys[0].value);
    }
    if i == keys.len() {
        return Some(keys[i - 1].value);
    }
    let (k0, k1) = (&keys[i - 1], &keys[i]);
    if k0.interp == Interp::Stepped {
        return Some(k0.value);
    }
    let f = ((t - k0.time.0 as f64) / (k1.time.0 - k0.time.0) as f64) as f32;
    let mut out = [0.0; 4];
    for ((o, a), b) in out.iter_mut().zip(k0.value).zip(k1.value) {
        *o = a + (b - a) * f;
    }
    Some(out)
}

/// Stepped value in effect at `t`, or `None` before the first key.
fn sample_step<T>(keys: &[Keyframe<T>], t: f64) -> Option<&T> {
    let i = seg_index(keys, t);
    if i == 0 {
        None
    } else {
        Some(&keys[i - 1].value)
    }
}

fn blend_add(cur: f32, v: f32, w: f32) -> f32 {
    cur + v * w
}

fn blend_lerp(cur: f32, target: f32, w: f32) -> f32 {
    cur + (target - cur) * w
}

fn apply_bone_channel(
    local: &mut Transform2D,
    rest: &Transform2D,
    ch: BoneChannel,
    v: f32,
    w: f32,
    mode: SampleMode,
) {
    let additive = mode == SampleMode::Additive;
    match ch {
        BoneChannel::X => {
            local.x = if additive {
                blend_add(local.x, v, w)
            } else {
                blend_lerp(local.x, rest.x + v, w)
            }
        }
        BoneChannel::Y => {
            local.y = if additive {
                blend_add(local.y, v, w)
            } else {
                blend_lerp(local.y, rest.y + v, w)
            }
        }
        BoneChannel::ShearX => {
            local.shear_x = if additive {
                blend_add(local.shear_x, v, w)
            } else {
                blend_lerp(local.shear_x, rest.shear_x + v, w)
            }
        }
        BoneChannel::ShearY => {
            local.shear_y = if additive {
                blend_add(local.shear_y, v, w)
            } else {
                blend_lerp(local.shear_y, rest.shear_y + v, w)
            }
        }
        BoneChannel::Rotation => {
            local.rotation = if additive {
                blend_add(local.rotation, v, w)
            } else {
                let target = rest.rotation + v;
                if w >= 1.0 {
                    // A lone full-weight clip stays literal so multi-turn spins survive.
                    target
                } else {
                    local.rotation + wrap_angle(target - local.rotation) * w
                }
            }
        }
        BoneChannel::ScaleX => {
            local.scale_x = if additive {
                local.scale_x * (1.0 + (v - 1.0) * w)
            } else {
                blend_lerp(local.scale_x, rest.scale_x * v, w)
            }
        }
        BoneChannel::ScaleY => {
            local.scale_y = if additive {
                local.scale_y * (1.0 + (v - 1.0) * w)
            } else {
                blend_lerp(local.scale_y, rest.scale_y * v, w)
            }
        }
    }
}

fn apply_draw_order(rig: &CompiledRig, pose: &mut PoseBuffer, offsets: &[(u16, i32)]) {
    let n = pose.draw_order.len();
    if n == 0 {
        return;
    }
    pose.scratch_order.iter_mut().for_each(|v| *v = -1);
    pose.scratch_moved.iter_mut().for_each(|v| *v = false);
    for &(slot, off) in offsets {
        let si = slot as usize;
        if si >= n || pose.scratch_moved[si] {
            continue;
        }
        let pos = (pose.setup_pos[si] as i64 + off as i64).clamp(0, n as i64 - 1) as usize;
        if pose.scratch_order[pos] != -1 {
            continue;
        }
        pose.scratch_order[pos] = slot as i32;
        pose.scratch_moved[si] = true;
    }
    let mut cursor = 0usize;
    for &s in &rig.draw_order {
        if pose.scratch_moved[s as usize] {
            continue;
        }
        while pose.scratch_order[cursor] != -1 {
            cursor += 1;
        }
        pose.scratch_order[cursor] = s as i32;
    }
    for (d, s) in pose.draw_order.iter_mut().zip(&pose.scratch_order) {
        *d = *s as u16;
    }
}

/// What a sample's mask lets through (see [`ClipSample::mask`]).
#[derive(Clone, Copy)]
enum MaskView<'a> {
    All,
    Nothing,
    Only(&'a CompiledBoneMask),
}

impl MaskView<'_> {
    fn bone(&self, i: usize) -> bool {
        match self {
            MaskView::All => true,
            MaskView::Nothing => false,
            MaskView::Only(m) => m.bones.get(i).copied().unwrap_or(false),
        }
    }
    fn slot(&self, i: usize) -> bool {
        match self {
            MaskView::All => true,
            MaskView::Nothing => false,
            MaskView::Only(m) => m.slots.get(i).copied().unwrap_or(false),
        }
    }
    fn constraint(&self, i: usize) -> bool {
        match self {
            MaskView::All => true,
            MaskView::Nothing => false,
            MaskView::Only(m) => m.constraints.get(i).copied().unwrap_or(false),
        }
    }
    fn is_all(&self) -> bool {
        matches!(self, MaskView::All)
    }
}

fn apply_clip(rig: &CompiledRig, s: &ClipSample, ticks: f64, pose: &mut PoseBuffer) {
    let clip = s.clip;
    let w = s.weight.clamp(0.0, 1.0);
    if w <= 0.0 {
        return;
    }
    let mask = match s.mask {
        None => MaskView::All,
        Some(i) => match rig.masks.get(i as usize) {
            Some(m) => MaskView::Only(m),
            None => MaskView::Nothing,
        },
    };
    let t = local_ticks(clip, ticks);
    let discrete = w >= DISCRETE_THRESHOLD;
    for tr in &clip.bone_tracks {
        let bi = tr.bone as usize;
        if bi >= pose.local.len() || !mask.bone(bi) {
            continue;
        }
        if let Some(v) = sample_scalar(&tr.keys, t) {
            apply_bone_channel(
                &mut pose.local[bi],
                &rig.bones[bi].rest,
                tr.channel,
                v,
                w,
                s.mode,
            );
        }
    }
    if discrete {
        for tr in clip
            .attachment_tracks
            .iter()
            .filter(|t| mask.slot(t.slot as usize))
        {
            if let (Some(v), Some(slot)) = (
                sample_step(&tr.keys, t),
                pose.attachments.get_mut(tr.slot as usize),
            ) {
                *slot = *v;
            }
        }
        for tr in &clip.cel_tracks {
            let si = tr.slot as usize;
            if si < pose.cels.len() && mask.slot(si) && pose.attachments[si] == Some(tr.attachment)
            {
                if let Some(v) = sample_step(&tr.keys, t) {
                    pose.cels[si] = *v;
                }
            }
        }
        if mask.is_all() {
            if let Some(offsets) = sample_step(&clip.draw_order, t) {
                apply_draw_order(rig, pose, offsets);
            }
        }
        for tr in clip
            .ik_flags_tracks
            .iter()
            .filter(|t| mask.constraint(t.constraint as usize))
        {
            if let (Some(v), Some(st)) = (
                sample_step(&tr.keys, t),
                pose.ik.get_mut(tr.constraint as usize),
            ) {
                st.flags = *v;
            }
        }
    }
    for tr in &clip.deform_tracks {
        let si = tr.slot as usize;
        if si >= pose.deform.len() || !mask.slot(si) || pose.attachments[si] != Some(tr.attachment)
        {
            continue;
        }
        let Some(CompiledAttachmentKind::Mesh(mesh)) =
            rig.attachments.get(tr.attachment as usize).map(|a| &a.kind)
        else {
            continue;
        };
        let n = mesh.vertices.len();
        let Some((a, b)) = sample_deform(&tr.keys, t) else {
            continue;
        };
        if a.len() != n || b.is_some_and(|(b, _)| b.len() != n) {
            continue;
        }
        if pose.deform_attachment[si] != Some(tr.attachment) {
            pose.deform[si].clear();
            pose.deform[si].resize(n, Vec2::ZERO);
            pose.deform_attachment[si] = Some(tr.attachment);
        }
        let additive = s.mode == SampleMode::Additive;
        for (i, cur) in pose.deform[si].iter_mut().enumerate() {
            let v = match b {
                Some((b, f)) => a[i] + (b[i] - a[i]) * f,
                None => a[i],
            };
            *cur = if additive {
                *cur + v * w
            } else {
                *cur + (v - *cur) * w
            };
        }
    }
    for tr in clip
        .color_tracks
        .iter()
        .filter(|t| mask.slot(t.slot as usize))
    {
        if let (Some(v), Some(cur)) = (
            sample_color(&tr.keys, t),
            pose.colors.get_mut(tr.slot as usize),
        ) {
            for (c, v) in cur.iter_mut().zip(v) {
                *c = if s.mode == SampleMode::Additive {
                    *c + v * w
                } else {
                    blend_lerp(*c, v, w)
                };
            }
        }
    }
    for tr in clip
        .ik_mix_tracks
        .iter()
        .filter(|t| mask.constraint(t.constraint as usize))
    {
        if let (Some(v), Some(st)) = (
            sample_scalar(&tr.keys, t),
            pose.ik.get_mut(tr.constraint as usize),
        ) {
            st.mix = if s.mode == SampleMode::Additive {
                st.mix + v * w
            } else {
                blend_lerp(st.mix, v, w)
            };
        }
    }
    for tr in clip
        .ik_softness_tracks
        .iter()
        .filter(|t| mask.constraint(t.constraint as usize))
    {
        if let (Some(v), Some(st)) = (
            sample_scalar(&tr.keys, t),
            pose.ik.get_mut(tr.constraint as usize),
        ) {
            st.softness = if s.mode == SampleMode::Additive {
                st.softness + v * w
            } else {
                blend_lerp(st.softness, v, w)
            };
        }
    }
    for tr in clip
        .constraint_channel_tracks
        .iter()
        .filter(|t| mask.constraint(t.constraint as usize))
    {
        let ci = tr.constraint as usize;
        let Some(v) = sample_scalar(&tr.keys, t) else {
            continue;
        };
        let cur = match tr.channel.transform_index() {
            None => pose.ik.get_mut(ci).map(|st| &mut st.mix),
            Some(k) => pose.channel_mix.get_mut(ci).map(|m| &mut m[k]),
        };
        if let Some(cur) = cur {
            *cur = if s.mode == SampleMode::Additive {
                *cur + v * w
            } else {
                blend_lerp(*cur, v, w)
            };
        }
    }
}

// ------------------------------------------------------------ events

/// Fire events of `clip` between the previous and the current playhead, on the
/// unwrapped tick axis: `(prev, curr]` forward, `[curr, prev)` in reverse.
///
/// `prev == None` means play start (no previous playhead). Forward start behaves as
/// `prev = -1 tick` and only loop 0 counts (so an event at `d` of "loop -1", which sits
/// at tick 0, never fires at start). Reverse start (`reverse_hint`) mirrors it:
/// `prev = d + 1 tick`, only loop 0 counts. Once started, the direction is the sign of
/// `curr - prev`, and negative playhead times use the negative loops.
fn collect_events(
    clip: &CompiledClip,
    sample: usize,
    prev: Option<f64>,
    reverse_hint: bool,
    curr: f64,
    pose: &mut PoseBuffer,
) {
    if clip.events.is_empty() || !curr.is_finite() || prev.is_some_and(|p| !p.is_finite()) {
        return;
    }
    let d = clip.duration.0 as f64;
    let looped = clip.looping && d > 0.0;
    let sample = sample.min(u16::MAX as usize) as u16;
    let start = prev.is_none();
    let (prev, forward) = match prev {
        Some(p) => (p, curr > p),
        None if reverse_hint => (d + 1.0, false),
        None => (-1.0, true),
    };
    if prev == curr || (start && (if forward { curr <= prev } else { curr >= prev })) {
        return;
    }
    let fire = |pose: &mut PoseBuffer, hit: &dyn Fn(f64) -> bool, base: f64| {
        let mut one = |i: usize, t: i64| {
            if hit(base + t as f64) {
                pose.push_event(FiredEvent {
                    sample,
                    event: i as u32,
                });
            }
        };
        if forward {
            for (i, e) in clip.events.iter().enumerate() {
                one(i, e.time.0);
            }
        } else {
            for (i, e) in clip.events.iter().enumerate().rev() {
                one(i, e.time.0);
            }
        }
    };
    if !looped {
        // Beyond the clip end nothing new fires: positions clamp to [-1 tick, d + 1 tick].
        let (p, c) = (prev.clamp(-1.0, d + 1.0), curr.clamp(-1.0, d + 1.0));
        let (p, c) = if forward {
            (p, c.min(d))
        } else {
            (p.min(d + 1.0), c)
        };
        let hit = |x: f64| {
            if forward {
                p < x && x <= c
            } else {
                c <= x && x < p
            }
        };
        fire(pose, &hit, 0.0);
        return;
    }
    // Looping: event `e` of loop `n` sits at `n*d + e`, for e in [0, d].
    let hit = |x: f64| {
        if forward {
            prev < x && x <= curr
        } else {
            curr <= x && x < prev
        }
    };
    let (lo, hi) = if forward { (prev, curr) } else { (curr, prev) };
    let mut n_lo = (lo / d).floor() as i64 - 1;
    let mut n_hi = (hi / d).floor() as i64;
    if start {
        // Only loop 0 exists at play start.
        if forward {
            n_lo = 0;
        } else {
            n_hi = 0;
        }
    }
    // Loops whose events all lie inside the interval: once the buffer is full they
    // are counted as dropped in bulk instead of one by one.
    let (int_a, int_b) = if forward {
        ((lo / d).floor() as i64 + 1, (hi / d).floor() as i64 - 1)
    } else {
        ((lo / d).ceil() as i64, (hi / d).ceil() as i64 - 2)
    };
    let (int_a, int_b) = (int_a.max(n_lo), int_b.min(n_hi));
    let per_loop = clip.events.len() as u64;
    let mut n = if forward { n_lo } else { n_hi };
    while n >= n_lo && n <= n_hi {
        if pose.events.len() >= pose.event_cap && n >= int_a && n <= int_b {
            let (count, next) = if forward {
                ((int_b - n + 1) as u64, int_b + 1)
            } else {
                ((n - int_a + 1) as u64, int_a - 1)
            };
            let add = count.saturating_mul(per_loop).min(u32::MAX as u64) as u32;
            pose.dropped_events = pose.dropped_events.saturating_add(add);
            n = next;
            continue;
        }
        fire(pose, &hit, n as f64 * d);
        n = if forward { n + 1 } else { n - 1 };
    }
}

// ------------------------------------------------------------ FK + IK

fn fk_range(rig: &CompiledRig, pose: &mut PoseBuffer, ss: Vec2, start: usize, end: usize) {
    for i in start..end.min(rig.bones.len()) {
        let b = &rig.bones[i];
        let w = match b.parent {
            None => compose_root(&pose.local[i], ss),
            Some(p) => {
                let parent = pose.world[p as usize];
                compose_world(&parent, &pose.local[i], b.inherit_mode, ss)
            }
        };
        pose.world[i] = w;
    }
}

fn sign_of(m: Mat2) -> f32 {
    if m.determinant() < 0.0 { -1.0 } else { 1.0 }
}

/// The local rotation change that turns the world direction `cur` of bone `bi` into `want`.
///
/// A local rotation `d` changes the bone's world linear part by `P R(d) P^-1`, with `P` the
/// matrix inherited from the parent, so the exact `d` is the angle between `P^-1 cur` and
/// `P^-1 want`. This holds for any invertible `P` (non-uniform scale, shear, flips). For a
/// near-singular `P` it falls back to the world angle times the sign of `det P`.
fn local_rotation_delta(
    rig: &CompiledRig,
    pose: &PoseBuffer,
    bi: usize,
    ss: Vec2,
    cur: Vec2,
    want: Vec2,
) -> f32 {
    let p = parent_inherited(rig, pose, bi, ss);
    let det = p.determinant();
    if det.is_finite() && det.abs() >= EPS * EPS {
        let inv = p.inverse();
        let (c, w) = (inv * cur, inv * want);
        if c.length() >= EPS * EPS && w.length() >= EPS * EPS {
            return wrap_angle(atan2(w.y, w.x) - atan2(c.y, c.x));
        }
    }
    wrap_angle(atan2(want.y, want.x) - atan2(cur.y, cur.x)) * sign_of(p)
}

/// Linear part the bone `i` inherits from its parent.
fn parent_inherited(rig: &CompiledRig, pose: &PoseBuffer, i: usize, ss: Vec2) -> Mat2 {
    let b = &rig.bones[i];
    match b.parent {
        None => Mat2::from_diagonal(ss),
        Some(p) => inherited_linear(
            linear_2d(&pose.world[p as usize].affine),
            b.inherit_mode,
            ss,
        ),
    }
}

/// Analytic two-bone IK in world space.
///
/// Lengths: `l1` is the distance from the parent origin to the child origin and
/// `l2` the child's length times its world x-axis scale. With `d` the distance
/// to the target, the law of cosines gives the angle `α` at the parent and the
/// interior angle `γ` at the child; the child bone turns `π - γ` away from the
/// parent bone, to the side given by the bend sign. The bend sign lives in the
/// parent's frame, so it flips when the parent's world matrix is flipped:
/// a mirrored character keeps its knee pointing forward.
fn solve_two_bone(
    rig: &CompiledRig,
    pose: &mut PoseBuffer,
    ss: Vec2,
    parent: usize,
    child: usize,
    target: usize,
    st: IkState,
) {
    let mix = st.mix.clamp(0.0, 1.0);
    if mix <= 0.0 || !mix.is_finite() {
        return;
    }
    let wp = pose.world[parent];
    let wc = pose.world[child];
    let p = translation_2d(&wp.affine);
    let c = translation_2d(&wc.affine);
    let t = translation_2d(&pose.world[target].affine);
    let l1 = (c - p).length();
    let child_x = Vec2::new(wc.affine.matrix3.x_axis.x, wc.affine.matrix3.x_axis.y);
    let l2 = rig.bones[child].length * child_x.length();
    let v = t - p;
    let d = v.length();
    if l1 < EPS || l2 < EPS || d < EPS || !d.is_finite() {
        return;
    }
    let (maxr, minr) = (l1 + l2, (l1 - l2).abs());
    let mut k = 1.0f32;
    if st.flags.stretch && d > maxr {
        k = d / maxr;
    } else if st.flags.compress && d < minr && minr > EPS {
        k = d / minr;
    }
    k = 1.0 + (k - 1.0) * mix;
    let (l1s, l2s) = (l1 * k, l2 * k);
    let (maxs, mins) = (l1s + l2s, (l1s - l2s).abs());
    let mut dd = d;
    if st.softness > EPS && k == 1.0 {
        let x = d - (maxs - st.softness);
        if x > 0.0 {
            dd = (maxs - st.softness) + st.softness * (1.0 - (-x / st.softness).exp());
        }
    }
    dd = dd.clamp(mins, maxs);
    if dd < EPS {
        return;
    }
    let cos_a = ((l1s * l1s + dd * dd - l2s * l2s) / (2.0 * l1s * dd)).clamp(-1.0, 1.0);
    let cos_g = ((l1s * l1s + l2s * l2s - dd * dd) / (2.0 * l1s * l2s)).clamp(-1.0, 1.0);
    let alpha = cos_a.acos();
    let gamma = cos_g.acos();
    let mut bend = if st.flags.bend_positive { 1.0 } else { -1.0 };
    if wp.flipped {
        bend = -bend;
    }
    let chord = atan2(v.y, v.x);
    let a1 = atan2(c.y - p.y, c.x - p.x);
    let phi1 = chord - bend * alpha;
    let delta1 = wrap_angle(phi1 - a1);
    let a2 = atan2(child_x.y, child_x.x);
    let delta2 = wrap_angle(phi1 + bend * (core::f32::consts::PI - gamma) - a2 - delta1);

    let sg_parent = sign_of(parent_inherited(rig, pose, parent, ss));
    let sg_child = sign_of(parent_inherited(rig, pose, child, ss));
    {
        let l = &mut pose.local[parent];
        l.rotation += delta1 * mix * sg_parent;
        l.scale_x *= k;
    }
    pose.local[child].rotation += delta2 * mix * sg_child;
    fk_range(
        rig,
        pose,
        ss,
        parent,
        rig.bones[parent].subtree_end as usize,
    );
}

fn finish(rig: &CompiledRig, pose: &mut PoseBuffer, ss: Vec2) {
    fk_range(rig, pose, ss, 0, rig.bones.len());
    for (i, c) in rig.constraints.iter().enumerate() {
        match c {
            CompiledConstraint::TwoBoneIk {
                parent,
                child,
                target,
                ..
            } => {
                let st = pose.ik[i];
                solve_two_bone(
                    rig,
                    pose,
                    ss,
                    *parent as usize,
                    *child as usize,
                    *target as usize,
                    st,
                );
            }
            CompiledConstraint::Fabrik {
                chain,
                target,
                iterations,
                tolerance,
                ..
            } => {
                let st = pose.ik[i];
                solve_fabrik(
                    rig,
                    pose,
                    ss,
                    chain,
                    *target as usize,
                    *iterations,
                    *tolerance,
                    st.flags.stretch,
                    st.mix,
                );
            }
            CompiledConstraint::Transform {
                bones,
                target,
                offset,
                local,
                ..
            } => {
                let mix = pose.channel_mix[i];
                solve_transform(rig, pose, ss, bones, *target as usize, mix, offset, *local);
            }
        }
    }
}

fn origin_of(pose: &PoseBuffer, bone: usize) -> Vec2 {
    translation_2d(&pose.world[bone].affine)
}

/// World position of the end of `bone`: its origin plus its world x axis times its length.
fn tip_of(rig: &CompiledRig, pose: &PoseBuffer, bone: usize) -> Vec2 {
    let a = &pose.world[bone].affine;
    translation_2d(a) + Vec2::new(a.matrix3.x_axis.x, a.matrix3.x_axis.y) * rig.bones[bone].length
}

/// The point at distance `len` from `anchor` in the direction of `from`.
fn place(anchor: Vec2, from: Vec2, len: f32) -> Vec2 {
    let v = from - anchor;
    let l = v.length();
    if l < EPS {
        anchor + Vec2::new(len, 0.0)
    } else {
        anchor + v * (len / l)
    }
}

/// FABRIK on a parent chain, in world space, written back as local rotations.
///
/// Joints are the chain bones' world origins plus the tip bone's end. Segment lengths come from
/// the current pose (origin to origin, and tip bone length times its world x axis), so bone
/// lengths are kept. With the root joint pinned, `iterations` backward/forward reaching passes
/// move the tip to the target (stopping once within `tolerance`); a target out of reach
/// straightens the chain towards it instead. With `stretch`, an out-of-reach target also scales
/// the segments by `distance / reach` (applied through each bone's `scale_x`).
///
/// Write-back goes root to tip. For bone `i` the current direction (origin `i` to origin `i+1`,
/// or to the tip end) is turned towards the solved joint `i+1` by adding the angle to the local
/// rotation, measured in the parent-inherited frame (exact for
/// mirrored, non-uniformly scaled and sheared parents), and the subtree is refreshed before the next bone. `mix` blends the whole
/// result with the pre-constraint pose: each bone's rotation (and stretch scale) lands the
/// fraction `mix` of the way from its pre-constraint value to its solved value.
#[allow(clippy::too_many_arguments)]
fn solve_fabrik(
    rig: &CompiledRig,
    pose: &mut PoseBuffer,
    ss: Vec2,
    chain: &[u16],
    target: usize,
    iterations: u32,
    tolerance: f32,
    stretch: bool,
    mix: f32,
) {
    let mix = mix.clamp(0.0, 1.0);
    let n = chain.len();
    if mix <= 0.0 || !mix.is_finite() || n == 0 || n + 1 > pose.fab_pos.len() {
        return;
    }
    let tol = if tolerance.is_finite() {
        tolerance.max(0.0)
    } else {
        0.0
    };
    let first = chain[0] as usize;
    for i in 0..n {
        let bi = chain[i] as usize;
        pose.fab_pre[i] = (pose.local[bi].rotation, pose.local[bi].scale_x);
        pose.fab_step[i] = (0.0, 1.0);
    }
    // Under a non-conformal parent (non-uniform scale or shear) turning a bone changes its world
    // length, so the solved joints are only approximately reached; further passes re-measure
    // the lengths and converge. With a conformal parent the first pass is already exact.
    let passes = if stretch { 1 } else { MAX_FABRIK_PASSES };
    for pass in 0..passes {
        if !fabrik_pass(
            rig,
            pose,
            ss,
            chain,
            target,
            iterations,
            tol,
            stretch,
            pass == 0,
        ) {
            break;
        }
    }
    if mix < 1.0 {
        for i in 0..n {
            let bi = chain[i] as usize;
            let (rot, sx) = pose.fab_pre[i];
            let (dr, f) = pose.fab_step[i];
            pose.local[bi].rotation = rot + dr * mix;
            pose.local[bi].scale_x = sx * (1.0 + (f - 1.0) * mix);
        }
        fk_range(rig, pose, ss, first, rig.bones[first].subtree_end as usize);
    }
}

const MAX_FABRIK_PASSES: u32 = 8;

/// One measure, solve and write-back round of FABRIK. Returns false when there is nothing (more)
/// to do. Accumulates the applied rotation and stretch into `fab_step`.
#[allow(clippy::too_many_arguments)]
fn fabrik_pass(
    rig: &CompiledRig,
    pose: &mut PoseBuffer,
    ss: Vec2,
    chain: &[u16],
    target: usize,
    iterations: u32,
    tol: f32,
    stretch: bool,
    first_pass: bool,
) -> bool {
    let n = chain.len();
    for i in 0..n {
        pose.fab_pos[i] = origin_of(pose, chain[i] as usize);
    }
    pose.fab_pos[n] = tip_of(rig, pose, chain[n - 1] as usize);
    let mut reach = 0.0f32;
    for i in 0..n {
        let l = (pose.fab_pos[i + 1] - pose.fab_pos[i]).length();
        pose.fab_len[i] = l;
        reach += l;
    }
    let t = origin_of(pose, target);
    let root = pose.fab_pos[0];
    let dist = (t - root).length();
    if reach < EPS || !dist.is_finite() || !reach.is_finite() {
        return false;
    }
    // Close enough already: leave the pose alone.
    if (pose.fab_pos[n] - t).length() <= tol {
        return false;
    }
    let mut k = 1.0f32;
    if stretch && dist > reach {
        k = dist / reach;
        for l in &mut pose.fab_len[..n] {
            *l *= k;
        }
        reach *= k;
    }
    if dist >= reach {
        let dir = if dist < EPS {
            Vec2::X
        } else {
            (t - root) / dist
        };
        for i in 0..n {
            pose.fab_pos[i + 1] = pose.fab_pos[i] + dir * pose.fab_len[i];
        }
    } else {
        for _ in 0..iterations.min(MAX_FABRIK_ITERATIONS) {
            if (pose.fab_pos[n] - t).length() <= tol {
                break;
            }
            pose.fab_pos[n] = t;
            for i in (0..n).rev() {
                pose.fab_pos[i] = place(pose.fab_pos[i + 1], pose.fab_pos[i], pose.fab_len[i]);
            }
            pose.fab_pos[0] = root;
            for i in 0..n {
                pose.fab_pos[i + 1] = place(pose.fab_pos[i], pose.fab_pos[i + 1], pose.fab_len[i]);
            }
        }
    }
    // Write back, root to tip.
    for i in 0..n {
        let bi = chain[i] as usize;
        let seg_end = |pose: &PoseBuffer| {
            if i + 1 < n {
                origin_of(pose, chain[i + 1] as usize)
            } else {
                tip_of(rig, pose, bi)
            }
        };
        let o = origin_of(pose, bi);
        let cur = seg_end(pose) - o;
        let want = pose.fab_pos[i + 1] - o;
        if cur.length() >= EPS && want.length() >= EPS {
            let delta = local_rotation_delta(rig, pose, bi, ss, cur, want);
            pose.local[bi].rotation += delta;
            pose.fab_step[i].0 += delta;
        }
        let end = rig.bones[bi].subtree_end as usize;
        fk_range(rig, pose, ss, bi, end);
        if k != 1.0 && first_pass {
            let len_now = (seg_end(pose) - o).length();
            if len_now >= EPS {
                let f = pose.fab_len[i] / len_now;
                pose.local[bi].scale_x *= f;
                pose.fab_step[i].1 *= f;
                fk_range(rig, pose, ss, bi, end);
            }
        }
    }
    true
}

/// World shear of a matrix: the angle between its axes minus a right angle, positive when the y
/// axis leans away from the x axis (the mirrored case measures from the other side).
fn world_shear(m: Mat2) -> f32 {
    let quarter = core::f32::consts::FRAC_PI_2;
    let sgn = if m.determinant() < 0.0 { -1.0 } else { 1.0 };
    wrap_angle(atan2(m.y_axis.y, m.y_axis.x) - atan2(m.x_axis.y, m.x_axis.x) - sgn * quarter)
}

/// Transform constraint: each bone moves towards the target's channels, in order, refreshing its
/// subtree after each. See `Constraint::Transform` for the channel definitions.
#[allow(clippy::too_many_arguments)]
fn solve_transform(
    rig: &CompiledRig,
    pose: &mut PoseBuffer,
    ss: Vec2,
    bones: &[u16],
    target: usize,
    mix: [f32; 6],
    offset: &[f32; 6],
    local: bool,
) {
    let mut m = [0.0f32; 6];
    for (m, v) in m.iter_mut().zip(mix) {
        *m = if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        };
    }
    if m.iter().all(|v| *v <= 0.0) {
        return;
    }
    let [mr, mx, my, msx, msy, msh] = m;
    let [or, ox, oy, osx, osy, osh] = *offset;
    for &b in bones {
        let bi = b as usize;
        if local {
            let tl = pose.local[target];
            let l = &mut pose.local[bi];
            l.rotation += wrap_angle(tl.rotation + or - l.rotation) * mr;
            l.x += (tl.x + ox - l.x) * mx;
            l.y += (tl.y + oy - l.y) * my;
            l.scale_x += (tl.scale_x + osx - l.scale_x) * msx;
            l.scale_y += (tl.scale_y + osy - l.scale_y) * msy;
            l.shear_y += (tl.shear_y + osh - l.shear_y) * msh;
        } else {
            let wt = pose.world[target].affine;
            let wb = pose.world[bi].affine;
            let (lt, lb) = (linear_2d(&wt), linear_2d(&wb));
            let sg = sign_of(parent_inherited(rig, pose, bi, ss));
            let ts = sign_of(lt);
            // Everything is measured before anything is written.
            let rot =
                (mr > 0.0 && lt.x_axis.length() >= EPS && lb.x_axis.length() >= EPS).then(|| {
                    let t_rot = atan2(lt.x_axis.y, lt.x_axis.x) + or * ts;
                    let (sr, cr) = sin_cos(t_rot);
                    let want = Vec2::new(cr, sr);
                    local_rotation_delta(rig, pose, bi, ss, lb.x_axis, want) * mr
                });
            let pos = (mx > 0.0 || my > 0.0).then(|| {
                let want = wt.transform_point3a(glam::Vec3A::new(ox, oy, 0.0));
                let cur = translation_2d(&wb);
                Vec2::new(cur.x + (want.x - cur.x) * mx, cur.y + (want.y - cur.y) * my)
            });
            let ratio = |cur: f32, want: f32, mix: f32| -> Option<f32> {
                (mix > 0.0 && cur >= EPS).then(|| ((cur + (want - cur) * mix).max(0.0)) / cur)
            };
            let rsx = ratio(lb.x_axis.length(), lt.x_axis.length() + osx, msx);
            let rsy = ratio(lb.y_axis.length(), lt.y_axis.length() + osy, msy);
            let shear = (msh > 0.0
                && lt.determinant().abs() >= EPS * EPS
                && lb.determinant().abs() >= EPS * EPS)
                .then(|| wrap_angle(world_shear(lt) + osh * ts - world_shear(lb)) * msh * sg);
            if let Some(p) = pos {
                if let Some(lp) = world_point_to_local(pose, rig, bi, ss, p) {
                    pose.local[bi].x = lp.x;
                    pose.local[bi].y = lp.y;
                }
            }
            let l = &mut pose.local[bi];
            l.rotation += rot.unwrap_or(0.0);
            l.scale_x *= rsx.unwrap_or(1.0);
            l.scale_y *= rsy.unwrap_or(1.0);
            l.shear_y += shear.unwrap_or(0.0);
        }
        fk_range(rig, pose, ss, bi, rig.bones[bi].subtree_end as usize);
    }
}

/// The local translation that puts bone `bi` at world point `p` (inverse of `compose_world`'s
/// translation). `None` when the parent matrix is singular.
fn world_point_to_local(
    pose: &PoseBuffer,
    rig: &CompiledRig,
    bi: usize,
    ss: Vec2,
    p: Vec2,
) -> Option<Vec2> {
    let (lin, origin) = match rig.bones[bi].parent {
        None => (Mat2::from_diagonal(ss), Vec2::ZERO),
        Some(pi) => {
            let a = &pose.world[pi as usize].affine;
            (linear_2d(a), translation_2d(a))
        }
    };
    let det = lin.determinant();
    if !det.is_finite() || det.abs() < EPS {
        return None;
    }
    Some(lin.inverse() * (p - origin))
}

// ------------------------------------------------------------ skinning

#[inline]
fn bone_world_point(w: &crate::math::WorldBonePose, p: Vec2) -> Vec2 {
    let a = &w.affine;
    Vec2::new(
        a.matrix3.x_axis.x * p.x + a.matrix3.y_axis.x * p.y + a.translation.x,
        a.matrix3.x_axis.y * p.x + a.matrix3.y_axis.y * p.y + a.translation.y,
    )
}

/// Skin one mesh into world space. Writes one position per vertex into `out` (cleared first;
/// reserve `vertices.len()` beforehand to avoid allocating).
///
/// For vertex `v` with deform offset `d` (zero when `deform` is empty or mismatched), let
/// `p = local_transform * (v + d)`. An unweighted mesh (and an empty-influence vertex) is
/// `World_slotbone * p`. A weighted vertex is
/// `sum_i w_i * World_i * InvBind_i * SlotBoneWorld_bind * p`, with `InvBind_i * SlotBoneWorld_bind`
/// stored per bind entry in [`CompiledMesh::bind_mats`]. Deform offsets are therefore applied first,
/// in attachment-local space. The weights sum to 1, so a mesh posed exactly as bound reproduces its
/// setup vertices (through `local_transform` and the bind-time slot bone). The loop order and
/// operations are fixed so every runtime gets bit-identical results.
pub fn skin_mesh(
    mesh: &CompiledMesh,
    local_transform: &Transform2D,
    slot_bone: usize,
    deform: &[Vec2],
    world: &[crate::math::WorldBonePose],
    out: &mut Vec<Vec2>,
) {
    out.clear();
    let n = mesh.vertices.len();
    out.reserve(n);
    let deform = if deform.len() == n { deform } else { &[] };
    let lin = local_transform.linear();
    let t = Vec2::new(local_transform.x, local_transform.y);
    let local = |i: usize| -> Vec2 {
        let v = match deform.get(i) {
            Some(d) => mesh.vertices[i] + *d,
            None => mesh.vertices[i],
        };
        lin * v + t
    };
    if !mesh.is_weighted() {
        let Some(w) = world.get(slot_bone) else {
            out.extend((0..n).map(local));
            return;
        };
        out.extend((0..n).map(|i| bone_world_point(w, local(i))));
        return;
    }
    for i in 0..n {
        let p = local(i);
        let mut acc = Vec2::ZERO;
        for inf in mesh.influences(i) {
            let b = inf.bind as usize;
            let (Some(bone), Some(m)) = (mesh.bind_bones.get(b), mesh.bind_mats.get(b)) else {
                continue;
            };
            let Some(w) = world.get(*bone as usize) else {
                continue;
            };
            acc += bone_world_point(w, m.transform_point2(p)) * inf.weight;
        }
        out.push(acc);
    }
}

/// World-space vertices of the mesh active on `slot`, from the evaluated `pose` (deform offsets
/// included). Returns the attachment index, or `None` (and clears `out`) when the slot has no
/// active mesh. See [`skin_mesh`].
pub fn skin_slot_mesh(
    rig: &CompiledRig,
    pose: &PoseBuffer,
    slot: u16,
    out: &mut Vec<Vec2>,
) -> Option<u16> {
    let si = slot as usize;
    let att = pose.attachments.get(si).copied().flatten();
    let found = att.and_then(|a| match rig.attachments.get(a as usize) {
        Some(ca) => match &ca.kind {
            CompiledAttachmentKind::Mesh(m) => Some((a, ca, m)),
            _ => None,
        },
        None => None,
    });
    let Some((a, ca, mesh)) = found else {
        out.clear();
        return None;
    };
    let deform: &[Vec2] = if pose.deform_attachment.get(si).copied().flatten() == Some(a) {
        &pose.deform[si]
    } else {
        &[]
    };
    skin_mesh(
        mesh,
        &ca.local_transform,
        rig.slots[si].bone as usize,
        deform,
        &pose.world,
        out,
    );
    Some(a)
}

/// World-space points of the hitbox attachment `attachment` for the current pose: its polygon
/// carried by the slot bone's world matrix. Returns `false` (and clears `out`) if it is not a hitbox.
pub fn hitbox_world(
    rig: &CompiledRig,
    pose: &PoseBuffer,
    attachment: u16,
    out: &mut Vec<Vec2>,
) -> bool {
    out.clear();
    let Some(ca) = rig.attachments.get(attachment as usize) else {
        return false;
    };
    let CompiledAttachmentKind::Hitbox { points, .. } = &ca.kind else {
        return false;
    };
    let bone = rig.slots[ca.slot as usize].bone as usize;
    out.extend(
        points
            .iter()
            .map(|p| bone_world_point(&pose.world[bone], *p)),
    );
    true
}

// ------------------------------------------------------------ API

/// Evaluate the pipeline for this frame. `samples[i].time` is the playhead;
/// `dt` is the frame delta, reserved for the P3 physics pass and otherwise
/// unused. Events in `(prev, curr]` are appended to `pose.events`. Performs no
/// heap allocation.
pub fn evaluate(
    rig: &CompiledRig,
    samples: &[ClipSample],
    pose: &mut PoseBuffer,
    state: &mut InstanceState,
    dt: f64,
) {
    let _ = dt;
    pose.reset_to_rest(rig);
    for (i, s) in samples.iter().enumerate() {
        let curr = s.time * TICKS_PER_SECOND as f64;
        apply_clip(rig, s, curr, pose);
        if let Some(slot) = state.prev_ticks.get_mut(i) {
            let prev = (!slot.is_nan()).then_some(*slot);
            *slot = curr;
            if s.weight > 0.0 {
                collect_events(s.clip, i, prev, s.reverse, curr, pose);
            }
        }
    }
    finish(rig, pose, state.skeleton_scale);
}

/// Pose every sample at `time` seconds (overriding `ClipSample::time`) and
/// restart event tracking there. Fires no events.
pub fn seek(
    rig: &CompiledRig,
    samples: &[ClipSample],
    pose: &mut PoseBuffer,
    state: &mut InstanceState,
    time: f64,
) {
    pose.reset_to_rest(rig);
    let ticks = time * TICKS_PER_SECOND as f64;
    for (i, s) in samples.iter().enumerate() {
        apply_clip(rig, s, ticks, pose);
        state.set_prev_ticks(i, ticks);
    }
    finish(rig, pose, state.skeleton_scale);
}

/// Back to the rest pose; event tracking restarts (tick-0 events fire again).
pub fn reset(state: &mut InstanceState, pose: &mut PoseBuffer, rig: &CompiledRig) {
    state.clear_prev();
    pose.reset_to_rest(rig);
    finish(rig, pose, state.skeleton_scale);
}
