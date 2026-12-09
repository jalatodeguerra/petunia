//! The graph editor: curves of the scalar channels of the selected bones (and constraint mix
//! channels) over time, Blender style.
//!
//! All of the logic lives here: the view transform (zoom, pan, frame all), curve sampling
//! (core's `sample_scalar`, so the picture is what plays), hit testing, selection of keys and
//! handles, the move operator (G with X and Y axis lock), interpolation (T) and handle types
//! (V), and the handle constraints (auto, auto clamped, vector and aligned handles are
//! recomputed). The shell forwards pointer, wheel and key events and draws the returned
//! [`GraphView`], which is already in canvas pixels. Every edit is a command and a gesture is
//! one undo step.
//!
//! Values are shown in display units (degrees for rotation and shear); [`CurveInfo::scale`]
//! converts from the stored value.

use std::collections::BTreeSet;

use glam::Vec2;
use petunia_core::clip::{
    ConstraintChannel, Handle, HandleKind, Interp, KeyValue, Keyframe, Track, TrackTarget,
};
use petunia_core::doc::Command;
use petunia_core::eval::sample_scalar;
use petunia_core::id::{ConstraintId, Id, parse_hex_id};
use petunia_core::skeleton::Constraint;
use petunia_core::time::Ticks;
use serde::Serialize;

use crate::anim::Channel;
use crate::editor::Editor;

/// Height of the time ruler at the top of the canvas, in pixels.
pub const RULER_H: f32 = 22.0;
/// Width of the value labels on the left, in pixels.
pub const GUTTER: f32 = 46.0;
/// Pick radius, in pixels.
pub const PICK_RADIUS: f32 = 9.0;
/// Pointer travel before a press becomes a drag, in pixels.
const DRAG_PX: f32 = 4.0;

/// One part of a key: the key itself or one of its two handles.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Part {
    Key,
    In,
    Out,
}

/// A selected key or handle.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct SelKey {
    pub target: TrackTarget,
    pub time: Ticks,
    pub part: Part,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GAxis {
    X,
    Y,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuKind {
    Interp,
    Handle,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Drag {
    Pan {
        last: Vec2,
    },
    Scrub,
    Press {
        start: Vec2,
        hit: Option<(usize, usize, Part)>,
        shift: bool,
    },
    Box {
        start: Vec2,
        cur: Vec2,
        shift: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct MoveModal {
    start: Vec2,
    cursor: Vec2,
    axis: Option<GAxis>,
    by_drag: bool,
}

/// View-level state of the graph editor (never saved).
#[derive(Clone, Debug)]
pub struct GraphState {
    pub open: bool,
    pub only_selected: bool,
    pub size: Vec2,
    /// Ticks at the canvas's left edge.
    pub t0: f64,
    /// Ticks per pixel.
    pub tpp: f64,
    /// Display value at the vertical middle.
    pub vc: f64,
    /// Display value units per pixel.
    pub vpp: f64,
    pub sel: BTreeSet<SelKey>,
    pointer: Option<Vec2>,
    drag: Option<Drag>,
    modal: Option<MoveModal>,
    pub menu: Option<MenuKind>,
    framed: bool,
}

impl Default for GraphState {
    fn default() -> Self {
        Self {
            open: false,
            only_selected: true,
            size: Vec2::new(800.0, 240.0),
            t0: -250.0,
            tpp: 12.0,
            vc: 0.0,
            vpp: 0.1,
            sel: BTreeSet::new(),
            pointer: None,
            drag: None,
            modal: None,
            menu: None,
            framed: false,
        }
    }
}

impl GraphState {
    pub fn modal_active(&self) -> bool {
        self.modal.is_some()
    }
    fn x_of(&self, t: f64) -> f32 {
        ((t - self.t0) / self.tpp) as f32
    }
    fn y_of(&self, v: f64) -> f32 {
        (self.size.y as f64 / 2.0 - (v - self.vc) / self.vpp) as f32
    }
    fn t_at(&self, x: f32) -> f64 {
        self.t0 + x as f64 * self.tpp
    }
    fn v_at(&self, y: f32) -> f64 {
        self.vc - (y as f64 - self.size.y as f64 / 2.0) * self.vpp
    }
}

// ---------------------------------------------------------------------------------------------
// Targets
// ---------------------------------------------------------------------------------------------

fn cchannel_name(c: ConstraintChannel) -> &'static str {
    match c {
        ConstraintChannel::Mix => "mix",
        ConstraintChannel::Rotate => "rotate",
        ConstraintChannel::X => "x",
        ConstraintChannel::Y => "y",
        ConstraintChannel::ScaleX => "scale_x",
        ConstraintChannel::ScaleY => "scale_y",
        ConstraintChannel::ShearY => "shear_y",
    }
}

/// Wire name of a constraint channel (`"mix"`, `"rotate"`, `"scale_x"`, ...).
pub fn constraint_channel_name(c: ConstraintChannel) -> &'static str {
    cchannel_name(c)
}

pub fn parse_constraint_channel(s: &str) -> Option<ConstraintChannel> {
    [
        ConstraintChannel::Mix,
        ConstraintChannel::Rotate,
        ConstraintChannel::X,
        ConstraintChannel::Y,
        ConstraintChannel::ScaleX,
        ConstraintChannel::ScaleY,
        ConstraintChannel::ShearY,
    ]
    .into_iter()
    .find(|c| cchannel_name(*c) == s)
}

/// Stable text id of a graphable track: `x:<bone>`, `rotation:<bone>`, `ikmix:<constraint>`,
/// `cm:<constraint>:<channel>`, ...
pub fn target_id(t: &TrackTarget) -> Option<String> {
    if let Some((b, ch)) = Channel::of_target(t) {
        return Some(format!("{}:{b}", ch.name()));
    }
    Some(match t {
        TrackTarget::IkMix(c) => format!("ikmix:{c}"),
        TrackTarget::IkSoftness(c) => format!("iksoft:{c}"),
        TrackTarget::ConstraintMix(c, ch) => format!("cm:{c}:{}", cchannel_name(*ch)),
        _ => return None,
    })
}

pub fn parse_target_id(s: &str) -> Result<TrackTarget, String> {
    let bad = || format!("bad curve id {s:?}");
    let id = |t: &str| parse_hex_id(t).map_err(|_| bad());
    let (kind, rest) = s.split_once(':').ok_or_else(bad)?;
    match kind {
        "ikmix" => Ok(TrackTarget::IkMix(ConstraintId::from_raw(id(rest)?))),
        "iksoft" => Ok(TrackTarget::IkSoftness(ConstraintId::from_raw(id(rest)?))),
        "cm" => {
            let (c, ch) = rest.split_once(':').ok_or_else(bad)?;
            let ch = parse_constraint_channel(ch).ok_or_else(bad)?;
            Ok(TrackTarget::ConstraintMix(
                ConstraintId::from_raw(id(c)?),
                ch,
            ))
        }
        _ => {
            let ch = Channel::ALL
                .into_iter()
                .find(|c| c.name() == kind)
                .ok_or_else(bad)?;
            Ok(ch.target(petunia_core::id::BoneId::from_raw(id(rest)?)))
        }
    }
}

/// One curve shown in the graph.
#[derive(Clone, Debug, PartialEq)]
pub struct CurveInfo {
    pub target: TrackTarget,
    pub id: String,
    pub label: String,
    pub color: &'static str,
    /// Display value = stored value times `scale` (degrees for angles).
    pub scale: f32,
}

fn channel_color(t: &TrackTarget) -> &'static str {
    match Channel::of_target(t).map(|(_, c)| c) {
        Some(Channel::X) => "#e0566a",
        Some(Channel::Y) => "#7cc559",
        Some(Channel::Rotation) => "#5b8fe8",
        Some(Channel::ScaleX) => "#e8a24a",
        Some(Channel::ScaleY) => "#c97bd8",
        Some(Channel::ShearX) => "#4ec9c0",
        Some(Channel::ShearY) => "#c9c24e",
        None => "#d6d6d6",
    }
}

fn channel_scale(t: &TrackTarget) -> f32 {
    match Channel::of_target(t).map(|(_, c)| c) {
        Some(Channel::Rotation | Channel::ShearX | Channel::ShearY) => 180.0 / std::f32::consts::PI,
        _ => 1.0,
    }
}

// ---------------------------------------------------------------------------------------------
// Handles
// ---------------------------------------------------------------------------------------------

/// Recompute the handles whose type derives from the neighbours (auto, auto clamped and
/// vector), on keys that touch a Bezier segment. Keys whose handles are free or aligned keep
/// them. The handle length is a third of the segment, like Blender.
pub fn auto_handles(keys: &mut [Keyframe<f32>]) {
    for i in 0..keys.len() {
        keys[i] = auto_handle_at(keys, i);
    }
}

/// Key `i` with its derived handles recomputed from its neighbours (unchanged when it touches
/// no Bezier segment). Handles of other kinds are kept; the evaluator clamps them at runtime.
pub(crate) fn auto_handle_at(keys: &[Keyframe<f32>], i: usize) -> Keyframe<f32> {
    let n = keys.len();
    let mut out = keys[i].clone();
    {
        let prev = (i > 0).then(|| (keys[i - 1].time.0 as f64, keys[i - 1].value as f64));
        let next = (i + 1 < n).then(|| (keys[i + 1].time.0 as f64, keys[i + 1].value as f64));
        let prev_bez = i > 0 && keys[i - 1].interp == Interp::Bezier;
        let touches = keys[i].interp == Interp::Bezier || prev_bez;
        if !touches {
            return out;
        }
        let (t, v) = (keys[i].time.0 as f64, keys[i].value as f64);
        let k = &mut out;
        let slope_auto = |clamped: bool| -> f64 {
            match (prev, next) {
                (Some(p), Some(nx)) => {
                    let extremum = (v - p.1) * (v - nx.1) >= 0.0;
                    if clamped && extremum {
                        0.0
                    } else {
                        (nx.1 - p.1) / (nx.0 - p.0).max(1.0)
                    }
                }
                _ => 0.0,
            }
        };
        // Out handle: towards the next key.
        let span_out = next.map_or_else(
            || prev.map_or(0.0, |p| (t - p.0) / 3.0),
            |nx| (nx.0 - t) / 3.0,
        );
        let span_in = prev.map_or_else(
            || next.map_or(0.0, |nx| (nx.0 - t) / 3.0),
            |p| (t - p.0) / 3.0,
        );
        match k.out_handle.kind {
            HandleKind::Auto | HandleKind::AutoClamped => {
                let s = slope_auto(k.out_handle.kind == HandleKind::AutoClamped);
                k.out_handle.dt = span_out as f32;
                k.out_handle.dv = (s * span_out) as f32;
            }
            HandleKind::Vector => {
                k.out_handle.dt = span_out as f32;
                k.out_handle.dv = next.map_or(0.0, |nx| (nx.1 - v) / 3.0) as f32;
            }
            HandleKind::Aligned | HandleKind::Free => {}
        }
        match k.in_handle.kind {
            HandleKind::Auto | HandleKind::AutoClamped => {
                let s = slope_auto(k.in_handle.kind == HandleKind::AutoClamped);
                k.in_handle.dt = (-span_in) as f32;
                k.in_handle.dv = (-s * span_in) as f32;
            }
            HandleKind::Vector => {
                k.in_handle.dt = (-span_in) as f32;
                k.in_handle.dv = prev.map_or(0.0, |p| (p.1 - v) / 3.0) as f32;
            }
            HandleKind::Aligned | HandleKind::Free => {}
        }
    }
    out
}

/// Keep handles inside their segments (the evaluator clamps them the same way), so what is
/// drawn is what plays.
pub(crate) fn clamp_handles(keys: &mut [Keyframe<f32>]) {
    let n = keys.len();
    for i in 0..n {
        let span_out = (i + 1 < n).then(|| (keys[i + 1].time.0 - keys[i].time.0) as f32);
        let span_in = (i > 0).then(|| (keys[i].time.0 - keys[i - 1].time.0) as f32);
        let k = &mut keys[i];
        k.out_handle.dt = k.out_handle.dt.max(0.0);
        if let Some(s) = span_out {
            k.out_handle.dt = k.out_handle.dt.min(s);
        }
        k.in_handle.dt = k.in_handle.dt.min(0.0);
        if let Some(s) = span_in {
            k.in_handle.dt = k.in_handle.dt.max(-s);
        }
    }
}

/// Make `other` collinear with `moved` (pointing the opposite way), keeping the time extent of
/// `other`.
fn align_opposite(moved: Handle, other: &mut Handle, other_is_in: bool) {
    let sign = if other_is_in { -1.0 } else { 1.0 };
    if moved.dt.abs() > 1e-4 {
        // Both handles of an aligned pair share one slope (dv / dt).
        other.dt = sign * other.dt.abs().max(1e-3);
        other.dv = moved.dv / moved.dt * other.dt;
    } else {
        other.dt = 0.0;
        other.dv = -moved.dv.signum() * other.dv.abs();
    }
}

/// Selected parts of one key.
fn parts_of(sel: &BTreeSet<SelKey>, target: &TrackTarget, time: Ticks) -> (bool, bool, bool) {
    let has = |part| {
        sel.contains(&SelKey {
            target: target.clone(),
            time,
            part,
        })
    };
    (has(Part::Key), has(Part::In), has(Part::Out))
}

/// Result of moving a selection within one track.
pub struct Moved {
    pub keys: Vec<Keyframe<f32>>,
    /// Times (new) of the keys that moved as whole keys.
    pub moved_times: Vec<Ticks>,
}

/// Move the selected keys of one track by `dt` ticks (already snapped) and `dv` (stored units),
/// and the selected handles by `dt_raw` and `dv`. Handles of moved keys travel with them.
/// Auto handles are recomputed and the result is sorted; an unselected key at a time a moved
/// key lands on is replaced.
pub fn apply_move(
    keys: &[Keyframe<f32>],
    target: &TrackTarget,
    sel: &BTreeSet<SelKey>,
    dt: i64,
    dt_raw: f32,
    dv: f32,
) -> Moved {
    let mut out: Vec<(Keyframe<f32>, bool)> = Vec::with_capacity(keys.len());
    for k in keys {
        let (key, hin, hout) = parts_of(sel, target, k.time);
        let mut k = k.clone();
        if key {
            k.time = Ticks(k.time.0 + dt);
            k.value += dv;
            out.push((k, true));
            continue;
        }
        if hin {
            let mut h = k.in_handle;
            h.dt = (h.dt + dt_raw).min(0.0);
            h.dv += dv;
            h.kind = match h.kind {
                HandleKind::Auto | HandleKind::AutoClamped => HandleKind::Aligned,
                HandleKind::Vector => HandleKind::Free,
                other => other,
            };
            k.in_handle = h;
            if h.kind == HandleKind::Aligned && !hout {
                let mut o = k.out_handle;
                align_opposite(h, &mut o, false);
                o.kind = HandleKind::Aligned;
                k.out_handle = o;
            }
        }
        if hout {
            let mut h = k.out_handle;
            h.dt = (h.dt + dt_raw).max(0.0);
            h.dv += dv;
            h.kind = match h.kind {
                HandleKind::Auto | HandleKind::AutoClamped => HandleKind::Aligned,
                HandleKind::Vector => HandleKind::Free,
                other => other,
            };
            k.out_handle = h;
            if h.kind == HandleKind::Aligned && !hin {
                let mut o = k.in_handle;
                align_opposite(h, &mut o, true);
                o.kind = HandleKind::Aligned;
                k.in_handle = o;
            }
        }
        out.push((k, false));
    }
    out.sort_by_key(|(k, _)| k.time);
    // A moved key wins over an unselected key at the same time.
    let mut merged: Vec<(Keyframe<f32>, bool)> = Vec::with_capacity(out.len());
    for (k, moved) in out {
        match merged.last_mut() {
            Some(last) if last.0.time == k.time => {
                if moved || !last.1 {
                    *last = (k, moved);
                }
            }
            _ => merged.push((k, moved)),
        }
    }
    let moved_times = merged
        .iter()
        .filter(|(_, m)| *m)
        .map(|(k, _)| k.time)
        .collect();
    let mut keys: Vec<Keyframe<f32>> = merged.into_iter().map(|(k, _)| k).collect();
    auto_handles(&mut keys);
    clamp_handles(&mut keys);
    Moved { keys, moved_times }
}

/// Set the interpolation of the selected keys (any selected part selects the key).
pub fn apply_interp(
    keys: &[Keyframe<f32>],
    target: &TrackTarget,
    sel: &BTreeSet<SelKey>,
    interp: Interp,
) -> Vec<Keyframe<f32>> {
    let mut out = keys.to_vec();
    for k in &mut out {
        let (a, b, c) = parts_of(sel, target, k.time);
        if a || b || c {
            k.interp = interp;
        }
    }
    auto_handles(&mut out);
    clamp_handles(&mut out);
    out
}

/// Set the type of the selected handles; a selected key sets both of its handles.
pub fn apply_handle_kind(
    keys: &[Keyframe<f32>],
    target: &TrackTarget,
    sel: &BTreeSet<SelKey>,
    kind: HandleKind,
) -> Vec<Keyframe<f32>> {
    let mut out = keys.to_vec();
    for k in &mut out {
        let (key, hin, hout) = parts_of(sel, target, k.time);
        if key || hin {
            k.in_handle.kind = kind;
        }
        if key || hout {
            k.out_handle.kind = kind;
        }
        // Aligned: bring the opposite handle in line with the one that stays.
        if kind == HandleKind::Aligned {
            if hin && !hout && !key {
                let h = k.in_handle;
                align_opposite(h, &mut k.out_handle, false);
                k.out_handle.kind = HandleKind::Aligned;
            } else if (hout || key) && !hin {
                let h = k.out_handle;
                align_opposite(h, &mut k.in_handle, true);
                k.in_handle.kind = HandleKind::Aligned;
            }
        }
    }
    auto_handles(&mut out);
    clamp_handles(&mut out);
    out
}

pub fn kind_name(k: HandleKind) -> &'static str {
    match k {
        HandleKind::Auto => "auto",
        HandleKind::AutoClamped => "auto_clamped",
        HandleKind::Vector => "vector",
        HandleKind::Aligned => "aligned",
        HandleKind::Free => "free",
    }
}

pub const HANDLE_KINDS: [HandleKind; 5] = [
    HandleKind::Auto,
    HandleKind::AutoClamped,
    HandleKind::Vector,
    HandleKind::Aligned,
    HandleKind::Free,
];
pub const INTERPS: [Interp; 3] = [Interp::Stepped, Interp::Linear, Interp::Bezier];

fn interp_name(i: Interp) -> &'static str {
    match i {
        Interp::Stepped => "constant",
        Interp::Linear => "linear",
        Interp::Bezier => "bezier",
    }
}

// ---------------------------------------------------------------------------------------------
// View
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HandleView {
    pub x: f32,
    pub y: f32,
    pub sel: bool,
    pub kind: &'static str,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct KeyView {
    /// Key time in ticks.
    pub t: i64,
    pub x: f32,
    pub y: f32,
    pub sel: bool,
    pub interp: &'static str,
    #[serde(rename = "in")]
    pub in_h: Option<HandleView>,
    #[serde(rename = "out")]
    pub out_h: Option<HandleView>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CurveView {
    pub id: String,
    pub label: String,
    pub color: &'static str,
    /// The sampled curve in canvas pixels.
    pub points: Vec<[f32; 2]>,
    pub keys: Vec<KeyView>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GridLine {
    pub px: f32,
    pub label: String,
    pub major: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MenuItem {
    pub label: &'static str,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MenuView {
    pub title: &'static str,
    pub items: Vec<MenuItem>,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphView {
    pub open: bool,
    pub size: [f32; 2],
    pub ruler_h: f32,
    pub gutter: f32,
    pub curves: Vec<CurveView>,
    pub grid_x: Vec<GridLine>,
    pub grid_y: Vec<GridLine>,
    pub playhead_x: f32,
    pub box_select: Option<[f32; 4]>,
    pub menu: Option<MenuView>,
    /// Text for the corner of the canvas while the move operator runs.
    pub modal: Option<String>,
    pub only_selected: bool,
    pub selected: usize,
    pub empty: Option<String>,
}

impl GraphView {
    pub fn closed() -> Self {
        Self {
            open: false,
            size: [0.0, 0.0],
            ruler_h: RULER_H,
            gutter: GUTTER,
            curves: Vec::new(),
            grid_x: Vec::new(),
            grid_y: Vec::new(),
            playhead_x: 0.0,
            box_select: None,
            menu: None,
            modal: None,
            only_selected: true,
            selected: 0,
            empty: None,
        }
    }
}

fn nice_step(min: f64) -> f64 {
    let p = 10f64.powf(min.log10().floor());
    for m in [1.0, 2.0, 5.0, 10.0] {
        if p * m >= min {
            return p * m;
        }
    }
    p * 10.0
}

fn fmt_value(v: f64, step: f64) -> String {
    let decimals = if step >= 1.0 {
        0
    } else {
        (-step.log10().floor()) as usize
    };
    format!("{v:.decimals$}")
}

/// The curves currently shown with their keys (the moved preview while the move operator runs).
struct Shown {
    info: CurveInfo,
    keys: Vec<Keyframe<f32>>,
}

impl Editor {
    /// Which tracks the graph shows: scalar tracks of the selected bones (or of every bone),
    /// and the constraint channels of constraints that involve a selected bone.
    pub fn graph_curves(&self) -> Vec<CurveInfo> {
        let (Some(sk), Some((_, clip))) = (self.skeleton(), self.active_clip()) else {
            return Vec::new();
        };
        let only = self.panels.graph.only_selected;
        let sel = &self.selection;
        let mut out = Vec::new();
        for (t, track) in &clip.tracks {
            if !matches!(track, Track::Scalar(_)) {
                continue;
            }
            let Some(id) = target_id(t) else { continue };
            let bone_name = |b| sk.bones.get(&b).map_or("?".to_string(), |b| b.name.clone());
            let (label, shown) = if let Some((b, ch)) = Channel::of_target(t) {
                (
                    format!("{} \u{b7} {}", bone_name(b), ch.name().replace('_', " ")),
                    !only || sel.contains(b),
                )
            } else if let Some(c) = t.constraint() {
                let Some(con) = sk.constraints.get(&c) else {
                    continue;
                };
                let what = match t {
                    TrackTarget::ConstraintMix(_, ch) => cchannel_name(*ch).replace('_', " "),
                    TrackTarget::IkSoftness(_) => "softness".into(),
                    _ => "mix".into(),
                };
                (
                    format!("{} \u{b7} {what}", con.name()),
                    !only || con.bones().iter().any(|b| sel.contains(*b)),
                )
            } else {
                continue;
            };
            if shown {
                out.push(CurveInfo {
                    target: t.clone(),
                    id,
                    label,
                    color: channel_color(t),
                    scale: channel_scale(t),
                });
            }
        }
        out.sort_by(|a, b| a.label.cmp(&b.label));
        out
    }

    fn scalar_keys(&self, t: &TrackTarget) -> Option<Vec<Keyframe<f32>>> {
        match self.active_clip()?.1.tracks.get(t)? {
            Track::Scalar(k) => Some(k.clone()),
            _ => None,
        }
    }

    fn shown_curves(&self, preview: bool) -> Vec<Shown> {
        let moved = if preview {
            self.graph_preview()
        } else {
            Vec::new()
        };
        self.graph_curves()
            .into_iter()
            .filter_map(|info| {
                let keys = moved
                    .iter()
                    .find(|(t, _)| *t == info.target)
                    .map(|(_, m)| m.keys.clone())
                    .or_else(|| self.scalar_keys(&info.target))?;
                Some(Shown { info, keys })
            })
            .collect()
    }

    /// The tracks the running move operator changes, with their moved keys.
    fn graph_preview(&self) -> Vec<(TrackTarget, Moved)> {
        let g = &self.panels.graph;
        let Some(m) = g.modal else {
            return Vec::new();
        };
        let (dt, dt_raw, dv) = self.graph_delta(&m);
        let targets: BTreeSet<TrackTarget> = g.sel.iter().map(|s| s.target.clone()).collect();
        let mut out = Vec::new();
        for t in targets {
            let Some(keys) = self.scalar_keys(&t) else {
                continue;
            };
            let scale = channel_scale(&t);
            let (dt_k, dv_k) = (
                if m.axis == Some(GAxis::Y) { 0 } else { dt },
                if m.axis == Some(GAxis::X) {
                    0.0
                } else {
                    dv as f32 / scale
                },
            );
            let raw = if m.axis == Some(GAxis::Y) {
                0.0
            } else {
                dt_raw
            };
            // Keep every moved key inside the clip.
            let (lo, hi) = self.graph_key_limits(&t, &keys);
            let dt_k = dt_k.clamp(lo, hi);
            out.push((t.clone(), apply_move(&keys, &t, &g.sel, dt_k, raw, dv_k)));
        }
        out
    }

    /// The allowed range of the time delta so no selected key leaves `[0, duration]`.
    fn graph_key_limits(&self, t: &TrackTarget, keys: &[Keyframe<f32>]) -> (i64, i64) {
        let dur = self.clip_duration();
        let mut lo = i64::MIN;
        let mut hi = i64::MAX;
        for k in keys {
            if self.panels.graph.sel.contains(&SelKey {
                target: t.clone(),
                time: k.time,
                part: Part::Key,
            }) {
                lo = lo.max(-k.time.0);
                hi = hi.min(dur - k.time.0);
            }
        }
        if lo > hi { (0, 0) } else { (lo, hi) }
    }

    /// Time delta (snapped to frames and raw, ticks) and value delta (display units) of the
    /// running move operator.
    fn graph_delta(&self, m: &MoveModal) -> (i64, f32, f64) {
        let g = &self.panels.graph;
        let d = m.cursor - m.start;
        let raw = d.x as f64 * g.tpp;
        let ft = self.anim_frame_ticks().max(1) as f64;
        let snapped = (raw / ft).round() * ft;
        let dv = -(d.y as f64) * g.vpp;
        (snapped as i64, raw as f32, dv)
    }

    /// Build the graph part of the ViewModel. Cheap when the graph is closed.
    pub fn graph_view(&self) -> GraphView {
        let g = &self.panels.graph;
        if !g.open {
            return GraphView::closed();
        }
        let shown = self.shown_curves(true);
        let ft = self.anim_frame_ticks().max(1) as f64;
        let mut view = GraphView {
            open: true,
            size: [g.size.x, g.size.y],
            only_selected: g.only_selected,
            selected: g.sel.len(),
            ..GraphView::closed()
        };
        view.open = true;
        view.playhead_x = g.x_of(self.playhead());
        if self.active_clip().is_none() {
            view.empty = Some("No clip. Switch to Animate mode to create one.".into());
        } else if shown.is_empty() {
            view.empty = Some(if g.only_selected {
                "No animated channels on the selected bones. Key a pose or turn off Only selected."
                    .into()
            } else {
                "No animated channels. Key a pose first.".into()
            });
        }
        // Grid: frames on x, values on y.
        let frame_px = ft / g.tpp;
        let fstep = nice_step((60.0 / frame_px).max(1.0));
        let f0 = (g.t_at(GUTTER) / ft / fstep).floor() * fstep;
        let mut f = f0;
        while g.x_of(f * ft) < g.size.x && f < 1e6 {
            let x = g.x_of(f * ft);
            if x >= GUTTER {
                view.grid_x.push(GridLine {
                    px: x,
                    label: format!("{}", f as i64),
                    major: (f / fstep) as i64 % 5 == 0,
                });
            }
            f += fstep;
        }
        let vstep = nice_step(46.0 * g.vpp);
        let v_top = g.v_at(RULER_H);
        let v_bot = g.v_at(g.size.y);
        let mut v = (v_bot / vstep).floor() * vstep;
        let mut guard = 0;
        while v <= v_top + vstep && guard < 400 {
            let y = g.y_of(v);
            if y >= RULER_H && y <= g.size.y {
                view.grid_y.push(GridLine {
                    px: y,
                    label: fmt_value(v, vstep),
                    major: v.abs() < vstep * 1e-6,
                });
            }
            v += vstep;
            guard += 1;
        }
        // Curves.
        let n_samples = ((g.size.x - GUTTER) / 2.0).ceil().max(2.0) as usize;
        for s in &shown {
            let scale = s.info.scale as f64;
            let proj = |t: f64, v: f64| [g.x_of(t), g.y_of(v * scale).clamp(-1e4, 1e4)];
            let mut points: Vec<[f32; 2]> = Vec::with_capacity(n_samples + s.keys.len() * 2);
            let mut ts: Vec<f64> = (0..=n_samples)
                .map(|i| g.t_at(GUTTER + i as f32 * 2.0))
                .collect();
            for k in &s.keys {
                let t = k.time.0 as f64;
                ts.push(t - 0.001);
                ts.push(t);
            }
            ts.sort_by(f64::total_cmp);
            let (lo, hi) = (g.t_at(GUTTER - 4.0), g.t_at(g.size.x + 4.0));
            for t in ts {
                if t < lo || t > hi {
                    continue;
                }
                if let Some(v) = sample_scalar(&s.keys, t) {
                    points.push(proj(t, v as f64));
                }
            }
            let mut keys = Vec::with_capacity(s.keys.len());
            for (i, k) in s.keys.iter().enumerate() {
                let [x, y] = proj(k.time.0 as f64, k.value as f64);
                let (key, hin, hout) = parts_of(&g.sel, &s.info.target, k.time);
                let prev_bez = i > 0 && s.keys[i - 1].interp == Interp::Bezier;
                let handle = |h: &Handle, part_sel: bool| {
                    let [hx, hy] =
                        proj(k.time.0 as f64 + h.dt as f64, k.value as f64 + h.dv as f64);
                    HandleView {
                        x: hx,
                        y: hy,
                        sel: part_sel,
                        kind: kind_name(h.kind),
                    }
                };
                keys.push(KeyView {
                    t: k.time.0,
                    x,
                    y,
                    sel: key,
                    interp: interp_name(k.interp),
                    in_h: prev_bez.then(|| handle(&k.in_handle, hin)),
                    out_h: (k.interp == Interp::Bezier).then(|| handle(&k.out_handle, hout)),
                });
            }
            view.curves.push(CurveView {
                id: s.info.id.clone(),
                label: s.info.label.clone(),
                color: s.info.color,
                points,
                keys,
            });
        }
        if let Some(Drag::Box { start, cur, .. }) = g.drag {
            view.box_select = Some([
                start.x.min(cur.x),
                start.y.min(cur.y),
                start.x.max(cur.x),
                start.y.max(cur.y),
            ]);
        }
        if let Some(m) = g.modal {
            let (dt, _, dv) = self.graph_delta(&m);
            let frames = dt as f64 / ft;
            view.modal = Some(match m.axis {
                Some(GAxis::X) => format!("Move X: {frames:+.0} frames"),
                Some(GAxis::Y) => format!("Move Y: {dv:+.2}"),
                None => format!("Move: {frames:+.0} frames, {dv:+.2}"),
            });
        }
        if let Some(kind) = g.menu {
            let at = g.pointer.unwrap_or(Vec2::new(60.0, 60.0));
            view.menu = Some(self.graph_menu_view(kind, at));
        }
        view
    }

    fn graph_menu_view(&self, kind: MenuKind, at: Vec2) -> MenuView {
        // Mark the entry shared by every selected key.
        let sel = &self.panels.graph.sel;
        let mut interps: BTreeSet<u8> = BTreeSet::new();
        let mut kinds: BTreeSet<u8> = BTreeSet::new();
        for s in self.shown_curves(false) {
            for k in &s.keys {
                let (a, b, c) = parts_of(sel, &s.info.target, k.time);
                if a || b || c {
                    interps.insert(INTERPS.iter().position(|i| *i == k.interp).unwrap_or(0) as u8);
                    for (part, h) in [(b, k.in_handle), (c, k.out_handle)] {
                        if a || part {
                            kinds.insert(
                                HANDLE_KINDS.iter().position(|x| *x == h.kind).unwrap_or(0) as u8,
                            );
                        }
                    }
                }
            }
        }
        let (title, items): (&'static str, Vec<MenuItem>) = match kind {
            MenuKind::Interp => (
                "Interpolation",
                ["Constant", "Linear", "Bezier"]
                    .iter()
                    .enumerate()
                    .map(|(i, l)| MenuItem {
                        label: l,
                        active: interps.len() == 1 && interps.contains(&(i as u8)),
                    })
                    .collect(),
            ),
            MenuKind::Handle => (
                "Handle type",
                ["Auto", "Auto clamped", "Vector", "Aligned", "Free"]
                    .iter()
                    .enumerate()
                    .map(|(i, l)| MenuItem {
                        label: l,
                        active: kinds.len() == 1 && kinds.contains(&(i as u8)),
                    })
                    .collect(),
            ),
        };
        MenuView {
            title,
            items,
            x: at.x,
            y: at.y,
        }
    }

    // ----- state changes from the shell -----

    pub fn graph_set_open(&mut self, open: bool) {
        self.panels.graph.open = open;
        if !open {
            self.graph_cancel_modal();
            self.panels.graph.menu = None;
        } else if !self.panels.graph.framed {
            self.graph_frame_all();
        }
    }

    pub fn graph_resize(&mut self, w: f32, h: f32) {
        if !(w.is_finite() && h.is_finite()) || w < 40.0 || h < 40.0 {
            return;
        }
        let first = !self.panels.graph.framed;
        self.panels.graph.size = Vec2::new(w, h);
        if first {
            self.graph_frame_all();
        }
    }

    pub fn graph_set_only_selected(&mut self, on: bool) {
        self.panels.graph.only_selected = on;
        self.panels.graph.sel.clear();
        self.graph_frame_all();
    }

    /// Fit the view to the shown curves (or the whole clip when there are none).
    pub fn graph_frame_all(&mut self) {
        let shown = self.shown_curves(false);
        let dur = self.clip_duration().max(1) as f64;
        let (mut t_lo, mut t_hi) = (f64::MAX, f64::MIN);
        let (mut v_lo, mut v_hi) = (f64::MAX, f64::MIN);
        for s in &shown {
            let sc = s.info.scale as f64;
            for k in &s.keys {
                let (t, v) = (k.time.0 as f64, k.value as f64 * sc);
                t_lo = t_lo.min(t);
                t_hi = t_hi.max(t);
                v_lo = v_lo.min(v);
                v_hi = v_hi.max(v);
                for (h, on) in [
                    (k.out_handle, k.interp == Interp::Bezier),
                    (k.in_handle, false),
                ] {
                    if on {
                        v_lo = v_lo.min((k.value + h.dv) as f64 * sc);
                        v_hi = v_hi.max((k.value + h.dv) as f64 * sc);
                    }
                }
            }
        }
        if t_lo > t_hi {
            t_lo = 0.0;
            t_hi = dur;
            v_lo = -1.0;
            v_hi = 1.0;
        }
        if t_hi - t_lo < 1.0 {
            t_lo -= 500.0;
            t_hi += 500.0;
        }
        if v_hi - v_lo < 1e-6 {
            v_lo -= 1.0;
            v_hi += 1.0;
        }
        let g = &mut self.panels.graph;
        let w = (g.size.x - GUTTER - 40.0).max(40.0) as f64;
        let h = (g.size.y - RULER_H - 40.0).max(40.0) as f64;
        g.tpp = ((t_hi - t_lo) / w).max(0.05);
        g.t0 = t_lo - (GUTTER as f64 + 20.0) * g.tpp;
        g.vpp = ((v_hi - v_lo) / h).max(1e-5);
        g.vc = (v_lo + v_hi) / 2.0 + (RULER_H as f64 / 2.0) * g.vpp;
        g.framed = true;
    }

    /// Wheel: zoom both axes about the cursor; Ctrl zooms time only, Shift values only.
    pub fn graph_wheel(&mut self, pos: Vec2, amount: f32, ctrl: bool, shift: bool) {
        if !amount.is_finite() {
            return;
        }
        let g = &mut self.panels.graph;
        let f = 0.88f64.powf(amount as f64);
        let (tc, vc) = (g.t_at(pos.x), g.v_at(pos.y));
        if !shift {
            g.tpp = (g.tpp * f).clamp(0.02, 2000.0);
            g.t0 = tc - pos.x as f64 * g.tpp;
        }
        if !ctrl {
            g.vpp = (g.vpp * f).clamp(1e-5, 1e5);
            g.vc = vc + (pos.y as f64 - g.size.y as f64 / 2.0) * g.vpp;
        }
    }

    pub fn graph_pointer_leave(&mut self) {
        self.panels.graph.pointer = None;
    }

    // ----- selection and hit testing -----

    /// `(curve index, key index, part)` under `pos`, nearest first, the key before its handles.
    fn graph_hit(&self, pos: Vec2) -> Option<(usize, usize, Part)> {
        let g = &self.panels.graph;
        let shown = self.shown_curves(false);
        let mut best: Option<(f32, (usize, usize, Part))> = None;
        for (ci, s) in shown.iter().enumerate() {
            let sc = s.info.scale as f64;
            for (ki, k) in s.keys.iter().enumerate() {
                let at = |t: f64, v: f64| Vec2::new(g.x_of(t), g.y_of(v * sc));
                let kp = at(k.time.0 as f64, k.value as f64);
                let mut consider = |p: Vec2, part: Part, bias: f32| {
                    let d = p.distance(pos) + bias;
                    if d <= PICK_RADIUS && best.is_none_or(|b| d < b.0) {
                        best = Some((d, (ci, ki, part)));
                    }
                };
                consider(kp, Part::Key, 0.0);
                if k.interp == Interp::Bezier {
                    let h = k.out_handle;
                    consider(
                        at(k.time.0 as f64 + h.dt as f64, (k.value + h.dv) as f64),
                        Part::Out,
                        1.0,
                    );
                }
                if ki > 0 && s.keys[ki - 1].interp == Interp::Bezier {
                    let h = k.in_handle;
                    consider(
                        at(k.time.0 as f64 + h.dt as f64, (k.value + h.dv) as f64),
                        Part::In,
                        1.0,
                    );
                }
            }
        }
        best.map(|b| b.1)
    }

    fn sel_of(&self, hit: (usize, usize, Part)) -> Option<SelKey> {
        let shown = self.shown_curves(false);
        let s = shown.get(hit.0)?;
        Some(SelKey {
            target: s.info.target.clone(),
            time: s.keys.get(hit.1)?.time,
            part: hit.2,
        })
    }

    fn graph_select_box(&mut self, a: Vec2, b: Vec2, add: bool) {
        let (lo, hi) = (a.min(b), a.max(b));
        let g = self.panels.graph.clone();
        let mut picked = Vec::new();
        for s in self.shown_curves(false) {
            let sc = s.info.scale as f64;
            for (i, k) in s.keys.iter().enumerate() {
                let p = |t: f64, v: f64| Vec2::new(g.x_of(t), g.y_of(v * sc));
                let inside = |q: Vec2| q.cmpge(lo).all() && q.cmple(hi).all();
                let push = |part, out: &mut Vec<SelKey>| {
                    out.push(SelKey {
                        target: s.info.target.clone(),
                        time: k.time,
                        part,
                    })
                };
                if inside(p(k.time.0 as f64, k.value as f64)) {
                    push(Part::Key, &mut picked);
                }
                if k.interp == Interp::Bezier
                    && inside(p(
                        k.time.0 as f64 + k.out_handle.dt as f64,
                        (k.value + k.out_handle.dv) as f64,
                    ))
                {
                    push(Part::Out, &mut picked);
                }
                if i > 0
                    && s.keys[i - 1].interp == Interp::Bezier
                    && inside(p(
                        k.time.0 as f64 + k.in_handle.dt as f64,
                        (k.value + k.in_handle.dv) as f64,
                    ))
                {
                    push(Part::In, &mut picked);
                }
            }
        }
        let sel = &mut self.panels.graph.sel;
        if !add {
            sel.clear();
        }
        sel.extend(picked);
    }

    pub fn graph_select_all(&mut self, on: bool) {
        let mut all = BTreeSet::new();
        if on {
            for s in self.shown_curves(false) {
                for k in &s.keys {
                    all.insert(SelKey {
                        target: s.info.target.clone(),
                        time: k.time,
                        part: Part::Key,
                    });
                }
            }
        }
        self.panels.graph.sel = all;
    }

    /// Pointer events from the canvas. `phase`: `"down"`, `"move"` or `"up"`.
    pub fn graph_pointer(&mut self, phase: &str, button: &str, pos: Vec2, shift: bool) {
        if !self.panels.graph.open || !(pos.x.is_finite() && pos.y.is_finite()) {
            return;
        }
        self.panels.graph.pointer = Some(pos);
        match phase {
            "down" => self.graph_down(button, pos, shift),
            "move" => self.graph_move(pos),
            "up" => self.graph_up(button, pos),
            _ => {}
        }
    }

    fn graph_down(&mut self, button: &str, pos: Vec2, shift: bool) {
        if self.panels.graph.menu.take().is_some() {
            return;
        }
        if self.panels.graph.modal.is_some() {
            match button {
                "left" => self.graph_confirm_modal(),
                "right" => self.graph_cancel_modal(),
                _ => {}
            }
            return;
        }
        match button {
            "middle" => self.panels.graph.drag = Some(Drag::Pan { last: pos }),
            "left" if pos.y < RULER_H => {
                self.panels.graph.drag = Some(Drag::Scrub);
                self.graph_scrub(pos.x);
            }
            "left" => {
                let hit = self.graph_hit(pos);
                if let Some(h) = hit
                    && let Some(sk) = self.sel_of(h)
                {
                    let sel = &mut self.panels.graph.sel;
                    if shift {
                        if !sel.remove(&sk) {
                            sel.insert(sk);
                        }
                    } else if !sel.contains(&sk) {
                        sel.clear();
                        sel.insert(sk);
                    }
                }
                self.panels.graph.drag = Some(Drag::Press {
                    start: pos,
                    hit,
                    shift,
                });
            }
            _ => {}
        }
    }

    fn graph_scrub(&mut self, x: f32) {
        let ft = self.anim_frame_ticks().max(1) as f64;
        let frame = (self.panels.graph.t_at(x) / ft).round();
        self.set_frame(frame);
    }

    fn graph_move(&mut self, pos: Vec2) {
        if let Some(m) = &mut self.panels.graph.modal {
            m.cursor = pos;
            return;
        }
        match self.panels.graph.drag {
            Some(Drag::Pan { last }) => {
                let g = &mut self.panels.graph;
                g.t0 -= (pos.x - last.x) as f64 * g.tpp;
                g.vc += (pos.y - last.y) as f64 * g.vpp;
                g.drag = Some(Drag::Pan { last: pos });
            }
            Some(Drag::Scrub) => self.graph_scrub(pos.x),
            Some(Drag::Press { start, hit, shift }) => {
                if pos.distance(start) < DRAG_PX {
                    return;
                }
                if hit.is_some() && !shift {
                    self.graph_start_modal(start, true);
                    if let Some(m) = &mut self.panels.graph.modal {
                        m.cursor = pos;
                    }
                    self.panels.graph.drag = None;
                } else {
                    self.panels.graph.drag = Some(Drag::Box {
                        start,
                        cur: pos,
                        shift,
                    });
                }
            }
            Some(Drag::Box { start, shift, .. }) => {
                self.panels.graph.drag = Some(Drag::Box {
                    start,
                    cur: pos,
                    shift,
                });
            }
            None => {}
        }
    }

    fn graph_up(&mut self, button: &str, pos: Vec2) {
        if let Some(m) = self.panels.graph.modal
            && m.by_drag
            && button == "left"
        {
            self.graph_confirm_modal();
            return;
        }
        let drag = self.panels.graph.drag.take();
        match (button, drag) {
            ("middle", _) | (_, Some(Drag::Scrub)) => {}
            ("left", Some(Drag::Press { hit, shift, .. })) => {
                if shift {
                    return;
                }
                match hit.and_then(|h| self.sel_of(h)) {
                    // A click on one of several selected keys selects just that one.
                    Some(sk) => {
                        let sel = &mut self.panels.graph.sel;
                        sel.clear();
                        sel.insert(sk);
                    }
                    None => self.panels.graph.sel.clear(),
                }
            }
            ("left", Some(Drag::Box { start, shift, .. })) => {
                self.graph_select_box(start, pos, shift)
            }
            _ => {}
        }
    }

    // ----- keys -----

    /// Key events from the canvas. `key`: a lower-case letter or `escape`, `enter`, `delete`,
    /// `home`. Returns true when the key was used.
    pub fn graph_key(&mut self, key: &str, ctrl: bool, alt: bool) -> bool {
        let g = &self.panels.graph;
        if !g.open || ctrl {
            return false;
        }
        if g.modal.is_some() {
            match key {
                "escape" => self.graph_cancel_modal(),
                "enter" => self.graph_confirm_modal(),
                "x" | "y" => {
                    let want = if key == "x" { GAxis::X } else { GAxis::Y };
                    if let Some(m) = &mut self.panels.graph.modal {
                        m.axis = if m.axis == Some(want) {
                            None
                        } else {
                            Some(want)
                        };
                    }
                }
                _ => return false,
            }
            return true;
        }
        if g.menu.is_some() {
            if key == "escape" {
                self.panels.graph.menu = None;
                return true;
            }
            return false;
        }
        // Keys belong to the graph only while the pointer is over it (like Blender).
        if g.pointer.is_none() {
            return false;
        }
        match key {
            "home" => self.graph_frame_all(),
            "a" => self.graph_select_all(!alt),
            "g" => {
                let p = self
                    .panels
                    .graph
                    .pointer
                    .unwrap_or(self.panels.graph.size / 2.0);
                self.graph_start_modal(p, false);
            }
            "t" if !self.panels.graph.sel.is_empty() => {
                self.panels.graph.menu = Some(MenuKind::Interp)
            }
            "v" if !self.panels.graph.sel.is_empty() => {
                self.panels.graph.menu = Some(MenuKind::Handle)
            }
            "x" | "delete" => self.graph_delete_selected(),
            "escape" => self.panels.graph.sel.clear(),
            _ => return false,
        }
        true
    }

    fn graph_start_modal(&mut self, at: Vec2, by_drag: bool) {
        if self.modal.is_some()
            || self.panels.graph.sel.is_empty()
            || self.mode != crate::anim::EditorMode::Animate
        {
            return;
        }
        self.panels.graph.modal = Some(MoveModal {
            start: at,
            cursor: at,
            axis: None,
            by_drag,
        });
    }

    pub fn graph_cancel_modal(&mut self) {
        self.panels.graph.modal = None;
        self.panels.graph.drag = None;
    }

    fn graph_confirm_modal(&mut self) {
        let Some(m) = self.panels.graph.modal.take() else {
            return;
        };
        self.panels.graph.drag = None;
        let (dt, _, _) = self.graph_delta(&m);
        let moved = {
            self.panels.graph.modal = Some(m);
            let p = self.graph_preview();
            self.panels.graph.modal = None;
            p
        };
        let Some((clip, _)) = self.active_clip() else {
            return;
        };
        let mut cmds = Vec::new();
        let mut new_sel = BTreeSet::new();
        for (target, mv) in &moved {
            let Some(old) = self.scalar_keys(target) else {
                continue;
            };
            if old == mv.keys {
                new_sel.extend(
                    self.panels
                        .graph
                        .sel
                        .iter()
                        .filter(|s| s.target == *target)
                        .cloned(),
                );
                continue;
            }
            cmds.push(Command::SetTrack {
                clip,
                target: target.clone(),
                track: Track::Scalar(mv.keys.clone()),
            });
        }
        // Selection follows the keys to their new times.
        for s in &self.panels.graph.sel {
            let key_moved = self.panels.graph.sel.contains(&SelKey {
                part: Part::Key,
                ..s.clone()
            });
            let shift = if key_moved && m.axis != Some(GAxis::Y) {
                let keys = self.scalar_keys(&s.target).unwrap_or_default();
                let (a, b) = self.graph_key_limits(&s.target, &keys);
                dt.clamp(a, b)
            } else {
                0
            };
            new_sel.insert(SelKey {
                time: Ticks(s.time.0 + shift),
                ..s.clone()
            });
        }
        self.run_transaction("Move keys", cmds);
        self.panels.graph.sel = new_sel;
    }

    /// Delete the selected keys (one undo step).
    pub fn graph_delete_selected(&mut self) {
        let Some((clip, _)) = self.active_clip() else {
            return;
        };
        let cmds: Vec<Command> = self
            .panels
            .graph
            .sel
            .iter()
            .filter(|s| s.part == Part::Key)
            .map(|s| Command::RemoveKeyframe {
                clip,
                target: s.target.clone(),
                time: s.time,
            })
            .collect();
        self.run_transaction("Delete keys", cmds);
        self.panels.graph.sel.clear();
    }

    /// Choose an entry of the open T or V menu.
    pub fn graph_menu_choose(&mut self, index: usize) {
        let Some(kind) = self.panels.graph.menu.take() else {
            return;
        };
        match kind {
            MenuKind::Interp => {
                if let Some(i) = INTERPS.get(index) {
                    self.graph_set_interp(*i);
                }
            }
            MenuKind::Handle => {
                if let Some(k) = HANDLE_KINDS.get(index) {
                    self.graph_set_handle_kind(*k);
                }
            }
        }
    }

    fn graph_edit_tracks(
        &mut self,
        label: &str,
        f: impl Fn(&[Keyframe<f32>], &TrackTarget, &BTreeSet<SelKey>) -> Vec<Keyframe<f32>>,
    ) {
        let Some((clip, _)) = self.active_clip() else {
            return;
        };
        let sel = self.panels.graph.sel.clone();
        let targets: BTreeSet<TrackTarget> = sel.iter().map(|s| s.target.clone()).collect();
        let mut cmds = Vec::new();
        for t in targets {
            let Some(old) = self.scalar_keys(&t) else {
                continue;
            };
            let new = f(&old, &t, &sel);
            if new != old {
                cmds.push(Command::SetTrack {
                    clip,
                    target: t,
                    track: Track::Scalar(new),
                });
            }
        }
        self.run_transaction(label, cmds);
    }

    /// Set the interpolation of the selected keys: one undo step, with the handles of new
    /// Bezier segments computed.
    pub fn graph_set_interp(&mut self, interp: Interp) {
        self.graph_edit_tracks("Set interpolation", |k, t, s| apply_interp(k, t, s, interp));
    }

    /// Set the handle type of the selected keys or handles: one undo step.
    pub fn graph_set_handle_kind(&mut self, kind: HandleKind) {
        self.graph_edit_tracks("Set handle type", |k, t, s| {
            apply_handle_kind(k, t, s, kind)
        });
    }

    /// Select a key (or just a handle) by curve id and time; used by tests and the shell.
    pub fn graph_select(&mut self, target: &TrackTarget, time: Ticks, part: Part, add: bool) {
        let sel = &mut self.panels.graph.sel;
        if !add {
            sel.clear();
        }
        sel.insert(SelKey {
            target: target.clone(),
            time,
            part,
        });
    }

    /// Set (or move) the value of the scalar key under the playhead through the graph's own
    /// keys; kept for the shell's Insert key button on constraint mixes.
    pub fn graph_insert_scalar_key(&mut self, target: TrackTarget, value: f32) {
        let Some((clip, c)) = self.active_clip() else {
            return;
        };
        let time = self.playhead_ticks();
        let existing = match c.tracks.get(&target) {
            Some(Track::Scalar(k)) => k.iter().find(|k| k.time == time).cloned(),
            _ => None,
        };
        let key = match existing {
            Some(mut k) => {
                k.value = value;
                k
            }
            None => Keyframe::linear(time, value),
        };
        self.run_cmd(Command::SetKeyframe {
            clip,
            target,
            key: KeyValue::Scalar(key),
        });
    }

    /// Constraint of a mix-channel target, for labels.
    pub fn constraint_of(&self, t: &TrackTarget) -> Option<&Constraint> {
        let sk = self.skeleton()?;
        sk.constraints.get(&t.constraint()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use petunia_core::id::BoneId;

    fn k(t: i64, v: f32, interp: Interp) -> Keyframe<f32> {
        Keyframe {
            time: Ticks(t),
            value: v,
            interp,
            in_handle: Handle::default(),
            out_handle: Handle::default(),
        }
    }

    fn target() -> TrackTarget {
        TrackTarget::BoneRotation(BoneId::from_u64(7))
    }

    fn sel(items: &[(i64, Part)]) -> BTreeSet<SelKey> {
        items
            .iter()
            .map(|(t, p)| SelKey {
                target: target(),
                time: Ticks(*t),
                part: *p,
            })
            .collect()
    }

    #[test]
    fn auto_handles_are_a_third_of_the_segment_with_the_neighbour_slope() {
        let mut keys = vec![
            k(0, 0.0, Interp::Bezier),
            k(300, 3.0, Interp::Bezier),
            k(600, 0.0, Interp::Linear),
        ];
        auto_handles(&mut keys);
        // The middle key is a maximum: auto keeps the slope of its neighbours (0 here).
        assert_eq!(keys[1].out_handle.dt, 100.0);
        assert_eq!(keys[1].in_handle.dt, -100.0);
        assert!(keys[1].out_handle.dv.abs() < 1e-5);
        // End keys are flat.
        assert_eq!(keys[0].out_handle.dv, 0.0);
        assert_eq!(keys[0].out_handle.dt, 100.0);
        // A ramp has the ramp's slope.
        let mut ramp = vec![
            k(0, 0.0, Interp::Bezier),
            k(300, 3.0, Interp::Bezier),
            k(600, 6.0, Interp::Bezier),
        ];
        auto_handles(&mut ramp);
        assert!((ramp[1].out_handle.dv - 1.0).abs() < 1e-5, "{:?}", ramp[1]);
        assert!((ramp[1].in_handle.dv + 1.0).abs() < 1e-5);
    }

    #[test]
    fn auto_clamped_flattens_extrema_and_vector_points_at_neighbours() {
        let mut keys = vec![
            k(0, 0.0, Interp::Bezier),
            k(300, 3.0, Interp::Bezier),
            k(600, 1.0, Interp::Bezier),
        ];
        keys[1].in_handle.kind = HandleKind::AutoClamped;
        keys[1].out_handle.kind = HandleKind::AutoClamped;
        auto_handles(&mut keys);
        assert_eq!(keys[1].out_handle.dv, 0.0);
        keys[1].out_handle.kind = HandleKind::Vector;
        keys[1].in_handle.kind = HandleKind::Vector;
        auto_handles(&mut keys);
        assert!((keys[1].out_handle.dv - (-2.0 / 3.0)).abs() < 1e-5);
        assert!((keys[1].in_handle.dv - (-1.0)).abs() < 1e-5);
    }

    #[test]
    fn free_and_aligned_handles_are_left_alone_by_recompute() {
        let mut keys = vec![
            k(0, 0.0, Interp::Bezier),
            k(300, 3.0, Interp::Bezier),
            k(600, 1.0, Interp::Bezier),
        ];
        keys[1].out_handle = Handle {
            dt: 40.0,
            dv: 9.0,
            kind: HandleKind::Free,
        };
        keys[1].in_handle = Handle {
            dt: -50.0,
            dv: -2.0,
            kind: HandleKind::Aligned,
        };
        auto_handles(&mut keys);
        assert_eq!(keys[1].out_handle.dv, 9.0);
        assert_eq!(keys[1].in_handle.dt, -50.0);
    }

    #[test]
    fn moving_a_handle_turns_auto_into_aligned_and_keeps_the_pair_collinear() {
        let mut keys = vec![
            k(0, 0.0, Interp::Bezier),
            k(300, 3.0, Interp::Bezier),
            k(600, 6.0, Interp::Bezier),
        ];
        auto_handles(&mut keys);
        let s = sel(&[(300, Part::Out)]);
        let m = apply_move(&keys, &target(), &s, 0, 0.0, 2.0);
        let mid = &m.keys[1];
        assert_eq!(mid.out_handle.kind, HandleKind::Aligned);
        assert_eq!(mid.in_handle.kind, HandleKind::Aligned);
        // out slope == in slope
        let so = mid.out_handle.dv / mid.out_handle.dt;
        let si = mid.in_handle.dv / mid.in_handle.dt;
        assert!((so - si).abs() < 1e-4, "{so} vs {si}");
        assert!(mid.out_handle.dv > 1.0 + 1.9);
    }

    #[test]
    fn handles_cannot_cross_their_key_or_leave_the_segment() {
        let mut keys = vec![k(0, 0.0, Interp::Bezier), k(300, 3.0, Interp::Bezier)];
        auto_handles(&mut keys);
        let s = sel(&[(0, Part::Out)]);
        let m = apply_move(&keys, &target(), &s, 0, 5000.0, 0.0);
        assert_eq!(m.keys[0].out_handle.dt, 300.0);
        let m = apply_move(&keys, &target(), &s, 0, -5000.0, 0.0);
        assert_eq!(m.keys[0].out_handle.dt, 0.0);
    }

    #[test]
    fn moving_keys_replaces_a_key_it_lands_on_and_keeps_order() {
        let keys = vec![
            k(0, 0.0, Interp::Linear),
            k(250, 1.0, Interp::Linear),
            k(500, 2.0, Interp::Linear),
        ];
        let s = sel(&[(0, Part::Key)]);
        let m = apply_move(&keys, &target(), &s, 250, 250.0, 5.0);
        assert_eq!(
            m.keys
                .iter()
                .map(|k| (k.time.0, k.value))
                .collect::<Vec<_>>(),
            vec![(250, 5.0), (500, 2.0)]
        );
        assert_eq!(m.moved_times, vec![Ticks(250)]);
        // Passing another key reorders.
        let m = apply_move(&keys, &target(), &s, 750, 750.0, 0.0);
        assert_eq!(
            m.keys.iter().map(|k| k.time.0).collect::<Vec<_>>(),
            vec![250, 500, 750]
        );
    }

    #[test]
    fn interpolation_change_computes_handles_and_leaves_unselected_keys() {
        let keys = vec![
            k(0, 0.0, Interp::Linear),
            k(300, 3.0, Interp::Linear),
            k(600, 6.0, Interp::Linear),
        ];
        let out = apply_interp(&keys, &target(), &sel(&[(300, Part::Key)]), Interp::Bezier);
        assert_eq!(out[1].interp, Interp::Bezier);
        assert_eq!(out[0].interp, Interp::Linear);
        assert!(out[1].out_handle.dt > 0.0);
        // The segment before key 1 is linear, so key 1's in handle is not derived.
        assert!((out[1].out_handle.dv - 1.0).abs() < 1e-5);
    }

    #[test]
    fn handle_kind_applies_to_selected_handles_only() {
        let mut keys = vec![
            k(0, 0.0, Interp::Bezier),
            k(300, 3.0, Interp::Bezier),
            k(600, 6.0, Interp::Bezier),
        ];
        auto_handles(&mut keys);
        let out = apply_handle_kind(&keys, &target(), &sel(&[(300, Part::In)]), HandleKind::Free);
        assert_eq!(out[1].in_handle.kind, HandleKind::Free);
        assert_eq!(out[1].out_handle.kind, HandleKind::Auto);
        let out = apply_handle_kind(
            &keys,
            &target(),
            &sel(&[(300, Part::Key)]),
            HandleKind::Vector,
        );
        assert_eq!(out[1].in_handle.kind, HandleKind::Vector);
        assert_eq!(out[1].out_handle.kind, HandleKind::Vector);
        assert!((out[1].out_handle.dv - 1.0).abs() < 1e-5);
    }

    #[test]
    fn curve_ids_round_trip() {
        let b = BoneId::from_u64(0xabc);
        let c = ConstraintId::from_u64(5);
        for t in [
            TrackTarget::BoneRotation(b),
            TrackTarget::BoneScaleY(b),
            TrackTarget::IkMix(c),
            TrackTarget::ConstraintMix(c, ConstraintChannel::ScaleX),
        ] {
            assert_eq!(parse_target_id(&target_id(&t).unwrap()).unwrap(), t);
        }
        assert!(parse_target_id("nope").is_err());
    }

    // ----- editor level -----

    fn rig() -> (Editor, TrackTarget) {
        let mut e = Editor::new_project();
        e.set_mode(crate::anim::EditorMode::Animate);
        let b = *e
            .skeleton()
            .unwrap()
            .bones
            .iter()
            .find(|(_, b)| b.name == "arm_l")
            .unwrap()
            .0;
        e.selection.set_only(b);
        let clip = e.active_clip_id().unwrap();
        let target = TrackTarget::BoneRotation(b);
        let keys = vec![
            k(0, 0.0, Interp::Linear),
            k(1000, 0.5, Interp::Linear),
            k(2000, 0.0, Interp::Linear),
        ];
        e.run_cmd(Command::SetTrack {
            clip,
            target: target.clone(),
            track: Track::Scalar(keys),
        });
        e.graph_set_open(true);
        e.graph_resize(800.0, 300.0);
        (e, target)
    }

    fn keys_of(e: &Editor, t: &TrackTarget) -> Vec<Keyframe<f32>> {
        e.scalar_keys(t).unwrap()
    }

    fn key_px(e: &Editor, time: i64) -> Vec2 {
        let v = e.graph_view();
        let c = &v.curves[0];
        let kv = c.keys.iter().find(|k| k.t == time).unwrap();
        Vec2::new(kv.x, kv.y)
    }

    #[test]
    fn the_graph_shows_the_selected_bones_curves_and_nothing_when_closed() {
        let (mut e, _) = rig();
        let v = e.graph_view();
        assert!(v.open);
        assert_eq!(v.curves.len(), 1, "only arm_l is selected");
        assert!(v.curves[0].label.contains("arm_l"));
        assert!(v.curves[0].points.len() > 100);
        assert!(!v.grid_x.is_empty() && !v.grid_y.is_empty());
        // Every sampled point is the core's sample, projected.
        let g = e.panels.graph.clone();
        for p in &v.curves[0].points {
            let t = g.t_at(p[0]);
            let c = e.scalar_keys(&e.graph_curves()[0].target).unwrap();
            let want = sample_scalar(&c, t).unwrap() as f64 * 180.0 / std::f64::consts::PI;
            assert!((g.y_of(want) - p[1]).abs() < 0.01, "{p:?}");
        }
        // Turning "only selected" off shows every animated bone.
        e.graph_set_only_selected(false);
        assert!(e.graph_view().curves.len() > 1);
        e.graph_set_open(false);
        assert!(!e.graph_view().open);
        assert!(e.graph_view().curves.is_empty());
    }

    #[test]
    fn frame_all_fits_the_keys_inside_the_canvas() {
        let (mut e, _) = rig();
        e.graph_frame_all();
        let v = e.graph_view();
        for kv in &v.curves[0].keys {
            assert!(kv.x > GUTTER && kv.x < 800.0, "{kv:?}");
            assert!(kv.y > RULER_H && kv.y < 300.0, "{kv:?}");
        }
    }

    #[test]
    fn wheel_zooms_about_the_cursor() {
        let (mut e, _) = rig();
        let p = Vec2::new(400.0, 150.0);
        let before = (e.panels.graph.t_at(p.x), e.panels.graph.v_at(p.y));
        e.graph_wheel(p, 3.0, false, false);
        let after = (e.panels.graph.t_at(p.x), e.panels.graph.v_at(p.y));
        assert!((before.0 - after.0).abs() < 1e-6 && (before.1 - after.1).abs() < 1e-6);
        let tpp = e.panels.graph.tpp;
        e.graph_wheel(p, 1.0, true, false);
        assert!(e.panels.graph.tpp < tpp);
        let vpp = e.panels.graph.vpp;
        assert_eq!(e.panels.graph.vpp, vpp, "ctrl zooms time only");
    }

    #[test]
    fn clicking_selects_a_key_and_empty_space_clears() {
        let (mut e, t) = rig();
        let p = key_px(&e, 1000);
        e.graph_pointer("down", "left", p + Vec2::new(2.0, 1.0), false);
        e.graph_pointer("up", "left", p + Vec2::new(2.0, 1.0), false);
        assert!(e.panels.graph.sel.contains(&SelKey {
            target: t.clone(),
            time: Ticks(1000),
            part: Part::Key
        }));
        assert!(
            e.graph_view().curves[0]
                .keys
                .iter()
                .any(|k| k.t == 1000 && k.sel)
        );
        // Shift adds, a plain click elsewhere replaces.
        let q = key_px(&e, 0);
        e.graph_pointer("down", "left", q, true);
        e.graph_pointer("up", "left", q, true);
        assert_eq!(e.panels.graph.sel.len(), 2);
        // Far from any key clears.
        e.graph_pointer("down", "left", Vec2::new(700.0, 40.0), false);
        e.graph_pointer("up", "left", Vec2::new(700.0, 40.0), false);
        assert!(e.panels.graph.sel.is_empty());
    }

    #[test]
    fn graph_keys_need_the_pointer_over_the_graph() {
        let (mut e, t) = rig();
        e.graph_select(&t, Ticks(0), Part::Key, false);
        assert!(!e.graph_key("x", false, false), "no pointer, no keys");
        assert_eq!(keys_of(&e, &t).len(), 3);
        e.graph_pointer("move", "none", Vec2::new(100.0, 100.0), false);
        e.graph_pointer_leave();
        assert!(!e.graph_key("x", false, false), "left the graph");
        e.graph_pointer("move", "none", Vec2::new(100.0, 100.0), false);
        assert!(e.graph_key("x", false, false));
        assert_eq!(keys_of(&e, &t).len(), 2);
    }

    #[test]
    fn box_select_picks_keys_inside_the_rectangle() {
        let (mut e, _) = rig();
        let (a, b) = (key_px(&e, 0), key_px(&e, 1000));
        e.graph_pointer("down", "left", Vec2::new(a.x - 20.0, 30.0), false);
        e.graph_pointer("move", "left", Vec2::new(b.x + 20.0, 290.0), false);
        assert!(e.graph_view().box_select.is_some());
        e.graph_pointer("up", "left", Vec2::new(b.x + 20.0, 290.0), false);
        let times: Vec<i64> = e.panels.graph.sel.iter().map(|s| s.time.0).collect();
        assert_eq!(times, vec![0, 1000]);
    }

    #[test]
    fn g_moves_selected_keys_in_whole_frames_with_axis_lock_and_is_one_undo_step() {
        let (mut e, t) = rig();
        let p = key_px(&e, 1000);
        e.graph_select(&t, Ticks(1000), Part::Key, false);
        e.graph_pointer("move", "none", p, false);
        assert!(e.graph_key("g", false, false));
        assert!(e.panels.graph.modal_active());
        // Move right by about 3 frames and up; lock to X.
        let frame_px = (250.0 / e.panels.graph.tpp) as f32;
        e.graph_pointer("move", "none", p + Vec2::new(3.2 * frame_px, -40.0), false);
        assert!(e.graph_key("x", false, false));
        let preview = e.graph_view();
        assert!(preview.modal.unwrap().starts_with("Move X: +3 frames"));
        // The preview already shows the moved key; the document does not change yet.
        assert!(preview.curves[0].keys.iter().any(|k| k.t == 1750));
        assert_eq!(keys_of(&e, &t)[1].time.0, 1000);
        assert!(e.graph_key("enter", false, false));
        let keys = keys_of(&e, &t);
        assert_eq!(
            keys.iter().map(|k| k.time.0).collect::<Vec<_>>(),
            vec![0, 1750, 2000]
        );
        assert_eq!(keys[1].value, 0.5, "X lock keeps the value");
        // The selection follows the key.
        assert!(e.panels.graph.sel.iter().all(|s| s.time.0 == 1750));
        e.history.undo(&mut e.doc);
        assert_eq!(keys_of(&e, &t)[1].time.0, 1000);
        // Escape cancels without a command.
        e.graph_select(&t, Ticks(1000), Part::Key, false);
        e.graph_key("g", false, false);
        e.graph_pointer("move", "none", p + Vec2::new(100.0, 100.0), false);
        e.graph_key("escape", false, false);
        assert!(!e.panels.graph.modal_active());
        assert_eq!(keys_of(&e, &t)[1].time.0, 1000);
    }

    #[test]
    fn y_lock_moves_values_only_and_dragging_a_key_works_like_g() {
        let (mut e, t) = rig();
        let p = key_px(&e, 1000);
        e.graph_pointer("down", "left", p, false);
        e.graph_pointer("move", "left", p + Vec2::new(30.0, -30.0), false);
        assert!(
            e.panels.graph.modal_active(),
            "dragging a key starts the move"
        );
        e.graph_key("y", false, false);
        e.graph_pointer("up", "left", p + Vec2::new(30.0, -30.0), false);
        let keys = keys_of(&e, &t);
        assert_eq!(keys[1].time.0, 1000);
        assert!(keys[1].value > 0.5, "moved up");
    }

    #[test]
    fn moving_is_clamped_to_the_clip() {
        let (mut e, t) = rig();
        e.graph_select(&t, Ticks(0), Part::Key, false);
        e.graph_key("g", false, false);
        e.panels.graph.pointer = Some(Vec2::new(100.0, 100.0));
        e.graph_pointer("move", "none", Vec2::new(100.0, 100.0), false);
        e.graph_pointer("move", "none", Vec2::new(-5000.0, 100.0), false);
        e.graph_key("enter", false, false);
        assert!(keys_of(&e, &t).iter().all(|k| k.time.0 >= 0));
    }

    #[test]
    fn the_t_menu_sets_interpolation_as_one_undo_step() {
        let (mut e, t) = rig();
        e.graph_pointer("move", "none", Vec2::new(100.0, 100.0), false);
        e.graph_select_all(true);
        assert!(e.graph_key("t", false, false));
        let menu = e.graph_view().menu.unwrap();
        assert_eq!(menu.items.len(), 3);
        e.graph_menu_choose(2);
        let keys = keys_of(&e, &t);
        assert!(keys.iter().all(|k| k.interp == Interp::Bezier));
        // Auto handles were computed: the middle key is a maximum, so its handles are flat.
        assert!(keys[1].out_handle.dt > 0.0);
        assert!(keys[1].out_handle.dv.abs() < 1e-5);
        // Bezier keys show handles; the first key has no in handle.
        let v = e.graph_view();
        assert!(v.curves[0].keys[1].out_h.is_some() && v.curves[0].keys[1].in_h.is_some());
        assert!(v.curves[0].keys[0].in_h.is_none());
        e.history.undo(&mut e.doc);
        assert!(keys_of(&e, &t).iter().all(|k| k.interp == Interp::Linear));
        assert!(e.panels.graph.menu.is_none());
    }

    #[test]
    fn the_v_menu_sets_handle_types_and_dragging_a_handle_makes_it_aligned() {
        let (mut e, t) = rig();
        e.graph_pointer("move", "none", Vec2::new(100.0, 100.0), false);
        e.graph_select_all(true);
        e.graph_set_interp(Interp::Bezier);
        e.graph_select(&t, Ticks(1000), Part::Key, false);
        e.graph_key("v", false, false);
        assert_eq!(e.graph_view().menu.unwrap().items.len(), 5);
        e.graph_menu_choose(4); // free
        let k1 = keys_of(&e, &t)[1].clone();
        assert_eq!(k1.in_handle.kind, HandleKind::Free);
        assert_eq!(k1.out_handle.kind, HandleKind::Free);
        // Back to auto, then drag the out handle up: both become aligned and stay collinear.
        e.graph_select(&t, Ticks(1000), Part::Key, false);
        e.graph_key("v", false, false);
        e.graph_menu_choose(0);
        let v = e.graph_view();
        let h = v.curves[0].keys[1].out_h.as_ref().unwrap();
        let hp = Vec2::new(h.x, h.y);
        e.graph_pointer("down", "left", hp, false);
        assert!(e.panels.graph.sel.iter().any(|s| s.part == Part::Out));
        e.graph_pointer("move", "left", hp + Vec2::new(0.0, -30.0), false);
        e.graph_pointer("up", "left", hp + Vec2::new(0.0, -30.0), false);
        let k1 = keys_of(&e, &t)[1].clone();
        assert_eq!(k1.out_handle.kind, HandleKind::Aligned);
        assert_eq!(k1.in_handle.kind, HandleKind::Aligned);
        assert!(k1.out_handle.dv > 0.0);
        let (so, si) = (
            k1.out_handle.dv / k1.out_handle.dt,
            k1.in_handle.dv / k1.in_handle.dt,
        );
        assert!((so - si).abs() < 1e-3);
        // The key itself did not move.
        assert_eq!(k1.time.0, 1000);
        assert_eq!(k1.value, 0.5);
    }

    #[test]
    fn delete_removes_selected_keys_in_one_step_and_clicking_the_ruler_scrubs() {
        let (mut e, t) = rig();
        e.graph_pointer("move", "none", Vec2::new(100.0, 100.0), false);
        e.graph_select(&t, Ticks(0), Part::Key, false);
        e.graph_select(&t, Ticks(2000), Part::Key, true);
        e.graph_key("x", false, false);
        assert_eq!(keys_of(&e, &t).len(), 1);
        e.history.undo(&mut e.doc);
        assert_eq!(keys_of(&e, &t).len(), 3);
        let x = e.panels.graph.x_of(1000.0);
        e.graph_pointer("down", "left", Vec2::new(x, 5.0), false);
        e.graph_pointer("up", "left", Vec2::new(x, 5.0), false);
        assert_eq!(e.frame(), 4);
    }

    #[test]
    fn constraint_mix_curves_appear_for_selected_constraint_bones() {
        let mut e = Editor::new_project();
        e.set_mode(crate::anim::EditorMode::Animate);
        let sk = e.skeleton().unwrap();
        let find = |n: &str| *sk.bones.iter().find(|(_, b)| b.name == n).unwrap().0;
        let (a, b) = (find("arm_l"), find("arm_r"));
        e.selection.bones = [a, b].into_iter().collect();
        e.selection.active = Some(b);
        let id = e.add_transform_from_selection().unwrap();
        e.toggle_constraint_key(id, "rotate").unwrap();
        e.graph_set_open(true);
        e.graph_resize(800.0, 300.0);
        let v = e.graph_view();
        assert!(
            v.curves.iter().any(|c| c.id.starts_with("cm:")),
            "{:?}",
            v.curves.iter().map(|c| &c.id).collect::<Vec<_>>()
        );
    }
}
