//! Dope sheet editing: key and cel selection, move, duplicate, delete, cel keys, linked
//! cels, frame duration, and adding or removing frames.
//!
//! The dope sheet is a view of the active clip: one row per layer (draw order, top row in
//! front) under nested groups, then bone rows with their channels. A key is addressed by
//! `(row, time in ticks)`; the row expands to the tracks it summarises (a group row covers
//! every layer inside, a bone row every channel). Every edit is a core `Command` run as one
//! history transaction, so a gesture is one undo step.

use std::collections::BTreeSet;

use petunia_core::clip::{AnimationClip, KeyValue, Keyframe, Track, TrackTarget};
use petunia_core::doc::Command;
use petunia_core::id::{
    AttachmentId, BoneId, CelId, ClipId, Id, ImageId, LayerGroupId, SkinId, SlotId, parse_hex_id,
};
use petunia_core::skeleton::{Attachment, Cel, CelSource, Skeleton};
use petunia_core::time::Ticks;

use crate::anim::Channel;
use crate::editor::Editor;
use crate::layers::{group_slots, layer_flags};

/// A selected key: one keyframe of one track.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct KeyRef {
    pub target: TrackTarget,
    pub time: Ticks,
}

/// Onion skin settings (a view setting, not saved in the project).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct OnionSettings {
    pub on: bool,
    pub before: u32,
    pub after: u32,
    pub opacity: f32,
}

impl Default for OnionSettings {
    fn default() -> Self {
        Self {
            on: false,
            before: 2,
            after: 2,
            opacity: 0.35,
        }
    }
}

pub const MAX_ONION_FRAMES: u32 = 8;

#[derive(Clone, Default, Debug)]
pub struct DopeState {
    pub keys: BTreeSet<KeyRef>,
    /// The layer selected in the layers list (target of the properties and new cels).
    pub active_layer: Option<SlotId>,
    pub onion: OnionSettings,
}

/// What a dope sheet row stands for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RowId {
    Summary,
    Group(LayerGroupId),
    Layer(SlotId),
    Bone(BoneId),
    Channel(BoneId, Channel),
    /// The Events track.
    Events,
    /// The DrawOrder track.
    DrawOrder,
}

impl RowId {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "sum" => return Ok(RowId::Summary),
            "ev" => return Ok(RowId::Events),
            "do" => return Ok(RowId::DrawOrder),
            _ => {}
        }
        let id = |t: &str| parse_hex_id(t).map_err(|e| format!("bad row id {s:?}: {e}"));
        let (kind, rest) = s
            .split_once(':')
            .ok_or_else(|| format!("bad row id {s:?}"))?;
        match kind {
            "g" => Ok(RowId::Group(LayerGroupId::from_raw(id(rest)?))),
            "l" => Ok(RowId::Layer(SlotId::from_raw(id(rest)?))),
            "b" => Ok(RowId::Bone(BoneId::from_raw(id(rest)?))),
            "c" => {
                let (b, ch) = rest
                    .split_once(':')
                    .ok_or_else(|| format!("bad row id {s:?}"))?;
                let ch = Channel::ALL
                    .into_iter()
                    .find(|c| c.name() == ch)
                    .ok_or_else(|| format!("bad channel in row id {s:?}"))?;
                Ok(RowId::Channel(BoneId::from_raw(id(b)?), ch))
            }
            _ => Err(format!("bad row id {s:?}")),
        }
    }

    pub fn format(self) -> String {
        match self {
            RowId::Summary => "sum".into(),
            RowId::Group(g) => format!("g:{g}"),
            RowId::Layer(s) => format!("l:{s}"),
            RowId::Bone(b) => format!("b:{b}"),
            RowId::Channel(b, c) => format!("c:{b}:{}", c.name()),
            RowId::Events => "ev".into(),
            RowId::DrawOrder => "do".into(),
        }
    }
}

/// How a new selection combines with the old one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SelectMode {
    Set,
    Add,
    Toggle,
}

impl SelectMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "set" => Some(Self::Set),
            "add" => Some(Self::Add),
            "toggle" => Some(Self::Toggle),
            _ => None,
        }
    }
}

/// What to show on a layer at a frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CelChoice {
    /// An empty cel (the layer shows nothing).
    Empty,
    /// An existing cel; choosing one that another key already shows links the two.
    Cel(CelId),
    /// A new cel that starts as a copy of the one shown at that frame.
    CopyOfHeld,
}

// ----- track helpers -----

pub fn track_times(t: &Track) -> Vec<Ticks> {
    match t {
        Track::Scalar(k) => k.iter().map(|k| k.time).collect(),
        Track::Color(k) => k.iter().map(|k| k.time).collect(),
        Track::Attachment(k) => k.iter().map(|k| k.time).collect(),
        Track::Cel(k) => k.iter().map(|k| k.time).collect(),
        Track::Flags(k) => k.iter().map(|k| k.time).collect(),
        Track::DrawOrder(k) => k.iter().map(|k| k.time).collect(),
        Track::Events(k) => k.iter().map(|k| k.time).collect(),
        Track::Deform(k) => k.iter().map(|k| k.time).collect(),
    }
}

pub fn key_at(t: &Track, time: Ticks) -> Option<KeyValue> {
    macro_rules! find {
        ($k:expr, $v:ident) => {
            $k.iter()
                .find(|k| k.time == time)
                .cloned()
                .map(KeyValue::$v)
        };
    }
    match t {
        Track::Scalar(k) => find!(k, Scalar),
        Track::Color(k) => find!(k, Color),
        Track::Attachment(k) => find!(k, Attachment),
        Track::Cel(k) => find!(k, Cel),
        Track::Flags(k) => find!(k, Flags),
        Track::DrawOrder(k) => find!(k, DrawOrder),
        Track::Events(k) => find!(k, Events),
        Track::Deform(k) => find!(k, Deform),
    }
}

pub fn with_time(k: KeyValue, time: Ticks) -> KeyValue {
    match k {
        KeyValue::Scalar(mut k) => {
            k.time = time;
            KeyValue::Scalar(k)
        }
        KeyValue::Color(mut k) => {
            k.time = time;
            KeyValue::Color(k)
        }
        KeyValue::Attachment(mut k) => {
            k.time = time;
            KeyValue::Attachment(k)
        }
        KeyValue::Cel(mut k) => {
            k.time = time;
            KeyValue::Cel(k)
        }
        KeyValue::Flags(mut k) => {
            k.time = time;
            KeyValue::Flags(k)
        }
        KeyValue::DrawOrder(mut k) => {
            k.time = time;
            KeyValue::DrawOrder(k)
        }
        KeyValue::Events(mut k) => {
            k.time = time;
            KeyValue::Events(k)
        }
        KeyValue::Deform(mut k) => {
            k.time = time;
            KeyValue::Deform(k)
        }
    }
}

/// Rebuild a track with its keys re-timed by `f` (which must keep them sorted and unique),
/// dropping keys where `f` returns `None`. `None` when no key is left.
pub fn retime_track(t: &Track, f: impl Fn(Ticks) -> Option<Ticks>) -> Option<Track> {
    macro_rules! re {
        ($k:expr, $v:ident) => {{
            let out: Vec<_> = $k
                .iter()
                .filter_map(|k| {
                    let mut k = k.clone();
                    k.time = f(k.time)?;
                    Some(k)
                })
                .collect();
            (!out.is_empty()).then_some(Track::$v(out))
        }};
    }
    match t {
        Track::Scalar(k) => re!(k, Scalar),
        Track::Color(k) => re!(k, Color),
        Track::Attachment(k) => re!(k, Attachment),
        Track::Cel(k) => re!(k, Cel),
        Track::Flags(k) => re!(k, Flags),
        Track::DrawOrder(k) => re!(k, DrawOrder),
        Track::Events(k) => re!(k, Events),
        Track::Deform(k) => re!(k, Deform),
    }
}

/// The cel a `Cel` track shows at `time` (the last key at or before it): `None` for no key yet,
/// `Some(None)` for an empty cel.
pub fn held_cel(keys: &[Keyframe<Option<CelId>>], time: Ticks) -> Option<Option<CelId>> {
    keys.iter().rev().find(|k| k.time <= time).map(|k| k.value)
}

/// The Sequence attachment a layer's cels live in (the slot's default attachment).
pub fn sequence_attachment(sk: &Skeleton, slot: SlotId) -> Option<AttachmentId> {
    let att = sk.slots.get(&slot)?.default_attachment?;
    matches!(
        sk.attachment(sk.default_skin, slot, att)?,
        Attachment::Sequence { .. }
    )
    .then_some(att)
}

/// Cels of a layer, ordered by first use in `keys`, then the rest by id.
pub fn ordered_cels(
    sk: &Skeleton,
    slot: SlotId,
    att: AttachmentId,
    keys: Option<&Vec<Keyframe<Option<CelId>>>>,
) -> Vec<CelId> {
    let mut out: Vec<CelId> = Vec::new();
    if let Some(keys) = keys {
        for k in keys {
            if let Some(c) = k.value
                && !out.contains(&c)
            {
                out.push(c);
            }
        }
    }
    if let Some(Attachment::Sequence { cels, .. }) = sk.attachment(sk.default_skin, slot, att) {
        for c in cels.keys() {
            if !out.contains(c) {
                out.push(*c);
            }
        }
    }
    out
}

impl Editor {
    /// The tracks a row stands for in the active clip.
    pub fn row_targets(&self, row: RowId) -> Vec<TrackTarget> {
        let Some((_, clip)) = self.active_clip() else {
            return Vec::new();
        };
        let Some(sk) = self.skeleton() else {
            return Vec::new();
        };
        let slots: Option<BTreeSet<SlotId>> = match row {
            RowId::Summary => None,
            RowId::Layer(s) => Some(BTreeSet::from([s])),
            RowId::Group(g) => Some(group_slots(sk, g).into_iter().collect()),
            RowId::Bone(_) | RowId::Channel(..) | RowId::Events | RowId::DrawOrder => {
                Some(BTreeSet::new())
            }
        };
        clip.tracks
            .keys()
            .filter(|t| match row {
                RowId::Summary => true,
                RowId::Layer(_) | RowId::Group(_) => t
                    .slot()
                    .is_some_and(|s| slots.as_ref().is_some_and(|x| x.contains(&s))),
                RowId::Bone(b) => t.bone() == Some(b),
                RowId::Channel(b, ch) => Channel::of_target(t) == Some((b, ch)),
                RowId::Events => **t == TrackTarget::Events,
                RowId::DrawOrder => **t == TrackTarget::DrawOrder,
            })
            .cloned()
            .collect()
    }

    /// Keys of the given rows at the given times that exist in the active clip.
    fn keys_of(&self, picks: &[(RowId, Ticks)]) -> BTreeSet<KeyRef> {
        let Some((_, clip)) = self.active_clip() else {
            return BTreeSet::new();
        };
        let mut out = BTreeSet::new();
        for (row, time) in picks {
            for target in self.row_targets(*row) {
                if clip
                    .tracks
                    .get(&target)
                    .is_some_and(|t| key_at(t, *time).is_some())
                {
                    out.insert(KeyRef {
                        target,
                        time: *time,
                    });
                }
            }
        }
        out
    }

    /// Select keys; `Set` replaces, `Add` adds, `Toggle` flips them as a group (all selected -> deselect).
    pub fn dope_select(&mut self, picks: &[(RowId, Ticks)], mode: SelectMode) {
        let new = self.keys_of(picks);
        match mode {
            SelectMode::Set => self.dope.keys = new,
            SelectMode::Add => self.dope.keys.extend(new),
            SelectMode::Toggle => {
                if !new.is_empty() && new.iter().all(|k| self.dope.keys.contains(k)) {
                    for k in &new {
                        self.dope.keys.remove(k);
                    }
                } else {
                    self.dope.keys.extend(new);
                }
            }
        }
    }

    pub fn dope_select_all(&mut self) {
        let Some((_, clip)) = self.active_clip() else {
            return;
        };
        let keys: BTreeSet<KeyRef> = clip
            .tracks
            .iter()
            .flat_map(|(target, t)| {
                track_times(t).into_iter().map(|time| KeyRef {
                    target: target.clone(),
                    time,
                })
            })
            .collect();
        self.dope.keys = keys;
    }

    pub fn dope_clear_selection(&mut self) {
        self.dope.keys.clear();
    }

    /// Selected keys that still exist, minus those on locked layers (reported in the status line).
    fn editable_selection(&mut self) -> Vec<KeyRef> {
        let Some((_, clip)) = self.active_clip() else {
            return Vec::new();
        };
        let locked = self
            .skeleton()
            .map(|sk| layer_flags(sk, &self.view_state).locked)
            .unwrap_or_default();
        let mut skipped = false;
        let out: Vec<KeyRef> = self
            .dope
            .keys
            .iter()
            .filter(|k| {
                clip.tracks
                    .get(&k.target)
                    .is_some_and(|t| key_at(t, k.time).is_some())
            })
            .filter(|k| {
                let l = k.target.slot().is_some_and(|s| locked.contains(&s));
                skipped |= l;
                !l
            })
            .cloned()
            .collect();
        if skipped {
            self.message = "Keys on locked layers were left alone".into();
        }
        out
    }

    fn key_values(&self, clip: ClipId, refs: &[KeyRef]) -> Vec<(KeyRef, KeyValue)> {
        let Some(c) = self.doc.clips.get(&clip) else {
            return Vec::new();
        };
        refs.iter()
            .filter_map(|r| {
                let v = key_at(c.tracks.get(&r.target)?, r.time)?;
                Some((r.clone(), v))
            })
            .collect()
    }

    /// Move the selected keys by whole frames, clamped to the clip. One undo step. A key landing
    /// on an unselected key of the same track replaces it.
    pub fn dope_move_keys(&mut self, delta_frames: i64) {
        self.shift_keys(delta_frames, true);
    }

    /// Copy the selected keys `delta_frames` away; the copies become the selection (Shift+D).
    pub fn dope_duplicate_keys(&mut self, delta_frames: i64) {
        self.shift_keys(delta_frames, false);
    }

    fn shift_keys(&mut self, delta_frames: i64, remove_old: bool) {
        let Some(clip_id) = self.active_clip_id() else {
            return;
        };
        let refs = self.editable_selection();
        if refs.is_empty() || delta_frames == 0 {
            return;
        }
        let duration = self.clip_duration();
        let (lo, hi) = refs.iter().fold((i64::MAX, i64::MIN), |(lo, hi), r| {
            (lo.min(r.time.0), hi.max(r.time.0))
        });
        let delta = (delta_frames * self.anim_frame_ticks()).clamp(-lo, (duration - hi).max(0));
        if delta == 0 {
            return;
        }
        let values = self.key_values(clip_id, &refs);
        let mut ops = Vec::new();
        if remove_old {
            for (r, _) in &values {
                ops.push(Command::RemoveKeyframe {
                    clip: clip_id,
                    target: r.target.clone(),
                    time: r.time,
                });
            }
        }
        let mut new_sel = BTreeSet::new();
        for (r, v) in values {
            let time = Ticks(r.time.0 + delta);
            ops.push(Command::SetKeyframe {
                clip: clip_id,
                target: r.target.clone(),
                key: with_time(v, time),
            });
            new_sel.insert(KeyRef {
                target: r.target,
                time,
            });
        }
        let label = if remove_old {
            "Move keys"
        } else {
            "Duplicate keys"
        };
        if self.run_transaction_ok(label, ops) {
            self.dope.keys = new_sel;
        }
    }

    /// Delete the selected keys. One undo step.
    pub fn dope_delete_keys(&mut self) {
        let Some(clip_id) = self.active_clip_id() else {
            return;
        };
        let refs = self.editable_selection();
        let ops: Vec<Command> = refs
            .iter()
            .map(|r| Command::RemoveKeyframe {
                clip: clip_id,
                target: r.target.clone(),
                time: r.time,
            })
            .collect();
        if self.run_transaction_ok("Delete keys", ops) {
            self.dope.keys.clear();
        }
    }

    /// Run commands as one undo step; `true` when they all applied.
    pub(crate) fn run_transaction_ok(&mut self, label: &str, cmds: Vec<Command>) -> bool {
        if cmds.is_empty() {
            return false;
        }
        self.message.clear();
        self.run_transaction(label, cmds)
    }

    fn tick_of_frame(&self, frame: i64) -> Ticks {
        Ticks(frame * self.anim_frame_ticks())
    }

    /// The key time a click on column `frame` addresses on a track: an existing key inside the
    /// column (frames with inexact imported timing), else the column's start.
    fn column_time(&self, clip: &AnimationClip, target: &TrackTarget, frame: i64) -> Ticks {
        let ft = self.anim_frame_ticks();
        let start = frame * ft;
        clip.tracks
            .get(target)
            .map(track_times)
            .and_then(|ts| ts.into_iter().find(|t| t.0 >= start && t.0 < start + ft))
            .unwrap_or(Ticks(start))
    }

    /// Copy of a cel (every skin that has it) as commands, with the new cel's id.
    fn copy_cel_cmds(
        &mut self,
        slot: SlotId,
        att: AttachmentId,
        cel: CelId,
    ) -> Option<(CelId, Vec<Command>)> {
        let skeleton = self.skeleton;
        let sk = self.skeleton()?;
        let mut copies: Vec<(SkinId, Cel)> = Vec::new();
        for (skin_id, skin) in &sk.skins {
            if let Some(Attachment::Sequence { cels, .. }) = skin.attachments.get(&(slot, att))
                && let Some(c) = cels.get(&cel)
            {
                copies.push((*skin_id, c.clone()));
            }
        }
        if copies.is_empty() {
            return None;
        }
        let new: CelId = self.ids.mint();
        let mut ops = Vec::new();
        for (skin, mut c) in copies {
            // One owner per image: a drawn cel's copy gets its own pixels.
            if let CelSource::Raster(img) = c.source {
                let new_img: ImageId = self.ids.mint();
                let pixels = self.doc.images.get(&img).cloned().unwrap_or_default();
                ops.push(Command::SetImage {
                    image: new_img,
                    payload: Some(pixels),
                });
                c.source = CelSource::Raster(new_img);
            }
            ops.push(Command::SetCel {
                skeleton,
                skin,
                slot,
                attachment: att,
                cel: new,
                payload: Some(c),
            });
        }
        Some((new, ops))
    }

    /// Show `choice` on layer `slot` from column `frame` of the active clip (creating the
    /// cel track on first use). One undo step. Picking a cel another key shows links them.
    pub fn dope_set_cel(&mut self, slot: SlotId, frame: i64, choice: CelChoice) {
        let Some((clip_id, clip)) = self.active_clip() else {
            self.message = "No clip".into();
            return;
        };
        let Some(sk) = self.skeleton() else { return };
        let Some(att) = sequence_attachment(sk, slot) else {
            self.message =
                "This layer has a single image; import it as a layered file to key cels".into();
            return;
        };
        if layer_flags(sk, &self.view_state).locked.contains(&slot) {
            self.message = "The layer is locked".into();
            return;
        }
        if frame < 0 || self.tick_of_frame(frame).0 > clip.duration.0 {
            return;
        }
        let target = TrackTarget::Cel(slot, att);
        let time = self.column_time(clip, &target, frame);
        let keys = match clip.tracks.get(&target) {
            Some(Track::Cel(k)) => k.clone(),
            _ => Vec::new(),
        };
        let mut ops = Vec::new();
        let value = match choice {
            CelChoice::Empty => None,
            CelChoice::Cel(c) => {
                let known = matches!(
                    sk.attachment(sk.default_skin, slot, att),
                    Some(Attachment::Sequence { cels, .. }) if cels.contains_key(&c)
                );
                if !known {
                    self.message = "Unknown cel".into();
                    return;
                }
                Some(c)
            }
            CelChoice::CopyOfHeld => {
                let held = held_cel(&keys, time)
                    .flatten()
                    .or_else(|| ordered_cels(sk, slot, att, None).first().copied());
                let Some(held) = held else {
                    self.message = "There is no cel to copy here".into();
                    return;
                };
                let Some((new, copy_ops)) = self.copy_cel_cmds(slot, att, held) else {
                    return;
                };
                ops.extend(copy_ops);
                Some(new)
            }
        };
        ops.push(Command::SetKeyframe {
            clip: clip_id,
            target: target.clone(),
            key: KeyValue::Cel(Keyframe::stepped(time, value)),
        });
        if self.run_transaction_ok("Set cel", ops) {
            self.dope.keys = BTreeSet::from([KeyRef { target, time }]);
        }
    }

    /// Give every selected linked cel key its own copy of the cel. One undo step.
    pub fn dope_unlink_cels(&mut self) {
        let Some(clip_id) = self.active_clip_id() else {
            return;
        };
        let refs = self.editable_selection();
        let mut ops = Vec::new();
        let mut new_sel: BTreeSet<KeyRef> = self.dope.keys.clone();
        for r in refs {
            let TrackTarget::Cel(slot, att) = r.target else {
                continue;
            };
            let Some(Track::Cel(keys)) = self
                .doc
                .clips
                .get(&clip_id)
                .and_then(|c| c.tracks.get(&r.target))
                .cloned()
            else {
                continue;
            };
            let Some(cel) = keys.iter().find(|k| k.time == r.time).and_then(|k| k.value) else {
                continue;
            };
            if keys.iter().filter(|k| k.value == Some(cel)).count() < 2 {
                continue; // not linked
            }
            let Some((new, copy_ops)) = self.copy_cel_cmds(slot, att, cel) else {
                continue;
            };
            ops.extend(copy_ops);
            ops.push(Command::SetKeyframe {
                clip: clip_id,
                target: r.target.clone(),
                key: KeyValue::Cel(Keyframe::stepped(r.time, Some(new))),
            });
            new_sel.insert(r);
        }
        if ops.is_empty() {
            self.message = "No linked cels selected".into();
            return;
        }
        if self.run_transaction_ok("Unlink cels", ops) {
            self.dope.keys = new_sel;
        }
    }

    /// Start and end of the frame under the playhead. Frames are the spans between cel keys on
    /// any layer; with no cel keys they are the grid columns of the clip's frame rate.
    pub fn frame_span(&self, at: Ticks) -> Option<(Ticks, Ticks)> {
        let (_, clip) = self.active_clip()?;
        let ft = self.anim_frame_ticks();
        let mut bounds: Vec<i64> = clip
            .tracks
            .iter()
            .filter(|(t, _)| matches!(t, TrackTarget::Cel(..)))
            .flat_map(|(_, t)| track_times(t))
            .map(|t| t.0)
            .collect();
        bounds.sort_unstable();
        bounds.dedup();
        let (start, end) = if bounds.is_empty() {
            let s = at.0.div_euclid(ft) * ft;
            (s, s + ft)
        } else {
            let start = bounds
                .iter()
                .rev()
                .find(|b| **b <= at.0)
                .copied()
                .unwrap_or(0);
            let end = bounds
                .iter()
                .find(|b| **b > start)
                .copied()
                .unwrap_or(clip.duration.0);
            (start, if end > start { end } else { start + ft })
        };
        Some((Ticks(start), Ticks(end)))
    }

    /// Retime every track and the clip length: keys at or after `from` move by `delta`, keys in
    /// `[drop_from, drop_to)` are removed first. One undo step.
    fn retime_clip(
        &mut self,
        label: &str,
        drop: Option<(Ticks, Ticks)>,
        from: Ticks,
        delta: i64,
        extra: Vec<Command>,
    ) -> bool {
        let Some((clip_id, clip)) = self.active_clip() else {
            return false;
        };
        let mut ops = Vec::new();
        for (target, track) in &clip.tracks {
            let new = retime_track(track, |t| {
                if let Some((a, b)) = drop
                    && t >= a
                    && t < b
                {
                    return None;
                }
                Some(if t >= from { Ticks(t.0 + delta) } else { t })
            });
            match new {
                Some(n) if &n != track => ops.push(Command::SetTrack {
                    clip: clip_id,
                    target: target.clone(),
                    track: n,
                }),
                None => ops.push(Command::RemoveTrack {
                    clip: clip_id,
                    target: target.clone(),
                }),
                _ => {}
            }
        }
        ops.extend(extra);
        ops.push(Command::SetClipSettings {
            clip: clip_id,
            name: clip.name.clone(),
            duration: Ticks((clip.duration.0 + delta).max(1)),
            fps_hint: clip.fps_hint,
            looping: clip.looping,
        });
        self.run_transaction_ok(label, ops)
    }

    /// Change the duration of the frame under the playhead; every later key of the clip
    /// shifts by the difference, in one undo step.
    pub fn dope_set_frame_duration(&mut self, ticks: i64) {
        let Some((start, end)) = self.frame_span(self.playhead_ticks()) else {
            return;
        };
        if ticks < 1 {
            self.message = "A frame needs a positive duration".into();
            return;
        }
        let delta = ticks - (end.0 - start.0);
        if delta == 0 {
            return;
        }
        let Some((_, clip)) = self.active_clip() else {
            return;
        };
        if delta < 0 {
            // Keys strictly inside the frame must still fit in the shorter one.
            let last_inside = clip
                .tracks
                .values()
                .flat_map(track_times)
                .filter(|t| t.0 > start.0 && t.0 < end.0)
                .map(|t| t.0 - start.0)
                .max();
            if last_inside.is_some_and(|l| l >= ticks) {
                self.message = "Frame duration failed: the frame still holds keys".into();
                return;
            }
        }
        self.retime_clip("Set frame duration", None, end, delta, Vec::new());
    }

    /// Insert a frame after the one under the playhead. Layers that key cels hold their
    /// current cel through it (a linked cel key on the new frame); later keys shift. The
    /// playhead moves onto the new frame.
    pub fn dope_add_frame(&mut self) {
        let Some((start, end)) = self.frame_span(self.playhead_ticks()) else {
            return;
        };
        let Some((clip_id, clip)) = self.active_clip() else {
            return;
        };
        let _ = start;
        let ft = self.anim_frame_ticks();
        let mut extra = Vec::new();
        for (target, track) in &clip.tracks {
            if let (TrackTarget::Cel(..), Track::Cel(keys)) = (target, track) {
                let held = keys
                    .iter()
                    .rev()
                    .find(|k| k.time < end)
                    .map(|k| k.value)
                    .unwrap_or(None);
                extra.push(Command::SetKeyframe {
                    clip: clip_id,
                    target: target.clone(),
                    key: KeyValue::Cel(Keyframe::stepped(end, held)),
                });
            }
        }
        // The cel keys are written after the shift (they sit exactly where the gap opens).
        if self.retime_clip("Add frame", None, end, ft, extra) {
            self.anim.time = end.0 as f64;
        }
    }

    /// Remove the frame under the playhead with its keys; later keys shift back. Refused for
    /// the only frame. One undo step.
    pub fn dope_remove_frame(&mut self) {
        let Some((start, end)) = self.frame_span(self.playhead_ticks()) else {
            return;
        };
        let len = end.0 - start.0;
        if self.clip_duration() - len < 1 || len <= 0 {
            self.message = "Remove frame failed: a clip needs at least one frame".into();
            return;
        }
        if self.retime_clip("Remove frame", Some((start, end)), end, -len, Vec::new()) {
            self.anim.time = self.anim.time.min(self.clip_duration() as f64);
            self.dope.keys.clear();
        }
    }

    /// Onion skin settings; counts are clamped to [`MAX_ONION_FRAMES`].
    pub fn set_onion(&mut self, on: bool, before: u32, after: u32, opacity: f32) {
        self.dope.onion = OnionSettings {
            on,
            before: before.min(MAX_ONION_FRAMES),
            after: after.min(MAX_ONION_FRAMES),
            opacity: if opacity.is_finite() {
                opacity.clamp(0.05, 1.0)
            } else {
                OnionSettings::default().opacity
            },
        };
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::anim::EditorMode;
    use crate::camera::Camera2D;
    use crate::editor::ViewRect;
    use crate::layers::LayerRef;

    /// The cel demo in Animate mode: the "eyes" layer has cels A, B, C keyed at 0, 3 and 6
    /// (frames of 250 ticks at 24 fps) in "Idle".
    pub fn cel_editor() -> (Editor, SlotId, [CelId; 3]) {
        let mut e = Editor::new_project();
        e.view = ViewRect::default();
        e.camera = Camera2D::default();
        e.set_mode(EditorMode::Animate);
        let slot = e
            .skeleton()
            .unwrap()
            .slots
            .iter()
            .find(|(_, s)| s.name == "eyes")
            .map(|(id, _)| *id)
            .expect("the demo has an eyes layer");
        let att = sequence_attachment(e.skeleton().unwrap(), slot).unwrap();
        let (_, clip) = e.active_clip().unwrap();
        let Some(Track::Cel(keys)) = clip.tracks.get(&TrackTarget::Cel(slot, att)) else {
            panic!("no cel track")
        };
        let c: Vec<CelId> = keys.iter().filter_map(|k| k.value).collect();
        (e, slot, [c[0], c[1], c[2]])
    }

    /// The cel editor without the mouth layer, so frame boundaries come from the eyes alone.
    fn eyes_only() -> (Editor, SlotId, [CelId; 3]) {
        let (mut e, slot, cels) = cel_editor();
        let clip = e.active_clip_id().unwrap();
        let sk = e.skeleton().unwrap();
        let mouth = *sk.slots.iter().find(|(_, s)| s.name == "mouth").unwrap().0;
        let att = sequence_attachment(sk, mouth).unwrap();
        e.doc
            .apply(Command::RemoveTrack {
                clip,
                target: TrackTarget::Cel(mouth, att),
            })
            .unwrap();
        (e, slot, cels)
    }

    fn cel_keys(e: &Editor, slot: SlotId) -> Vec<(i64, Option<CelId>)> {
        let att = sequence_attachment(e.skeleton().unwrap(), slot).unwrap();
        match e
            .active_clip()
            .unwrap()
            .1
            .tracks
            .get(&TrackTarget::Cel(slot, att))
        {
            Some(Track::Cel(k)) => k.iter().map(|k| (k.time.0, k.value)).collect(),
            _ => Vec::new(),
        }
    }

    fn pick(e: &mut Editor, slot: SlotId, times: &[i64]) {
        let picks: Vec<_> = times
            .iter()
            .map(|t| (RowId::Layer(slot), Ticks(*t)))
            .collect();
        e.dope_select(&picks, SelectMode::Set);
    }

    #[test]
    fn row_ids_roundtrip() {
        let (e, slot, _) = cel_editor();
        let bone = e.skeleton().unwrap().root_bone;
        for r in [
            RowId::Summary,
            RowId::Layer(slot),
            RowId::Bone(bone),
            RowId::Channel(bone, Channel::ScaleX),
        ] {
            assert_eq!(RowId::parse(&r.format()), Ok(r));
        }
        assert!(RowId::parse("zz").is_err());
        assert!(RowId::parse("l:123").is_err());
    }

    #[test]
    fn select_modes_and_row_expansion() {
        let (mut e, slot, _) = cel_editor();
        pick(&mut e, slot, &[0, 750]);
        assert_eq!(e.dope.keys.len(), 2);
        e.dope_select(&[(RowId::Layer(slot), Ticks(1500))], SelectMode::Add);
        assert_eq!(e.dope.keys.len(), 3);
        e.dope_select(&[(RowId::Layer(slot), Ticks(1500))], SelectMode::Toggle);
        assert_eq!(e.dope.keys.len(), 2);
        // A time without a key selects nothing.
        e.dope_select(&[(RowId::Layer(slot), Ticks(1))], SelectMode::Set);
        assert!(e.dope.keys.is_empty());
        // The summary row covers every track with a key at that time (frame 0: bones + cel).
        e.dope_select(&[(RowId::Summary, Ticks(0))], SelectMode::Set);
        assert!(e.dope.keys.len() > 3);
        e.dope_select_all();
        let all = e.dope.keys.len();
        assert!(all > e.dope.keys.iter().filter(|k| k.time.0 == 0).count());
        e.dope_clear_selection();
        assert!(e.dope.keys.is_empty());
    }

    #[test]
    fn move_keys_is_one_undo_step_and_clamps() {
        let (mut e, slot, [a, b, c]) = cel_editor();
        pick(&mut e, slot, &[750, 1500]);
        e.dope_move_keys(1);
        assert_eq!(
            cel_keys(&e, slot),
            vec![(0, Some(a)), (1000, Some(b)), (1750, Some(c))]
        );
        assert!(
            e.dope
                .keys
                .iter()
                .all(|k| k.time.0 == 1000 || k.time.0 == 1750)
        );
        assert!(e.undo(), "one undo step");
        assert_eq!(
            cel_keys(&e, slot),
            vec![(0, Some(a)), (750, Some(b)), (1500, Some(c))]
        );
    }

    #[test]
    fn moving_past_the_ends_clamps_to_the_clip() {
        let (mut e, slot, [a, b, c]) = cel_editor();
        let dur = e.clip_duration();
        pick(&mut e, slot, &[0, 750, 1500]);
        e.dope_move_keys(-5);
        assert_eq!(
            cel_keys(&e, slot),
            vec![(0, Some(a)), (750, Some(b)), (1500, Some(c))],
            "already at the start: nothing moves"
        );
        e.dope_move_keys(1000);
        let keys = cel_keys(&e, slot);
        assert_eq!(keys.last().unwrap().0, dur, "clamped to the clip end");
        assert_eq!(keys[0].0, dur - 1500);
    }

    #[test]
    fn moving_onto_an_unselected_key_replaces_it_and_undo_restores_it() {
        let (mut e, slot, [a, b, _c]) = cel_editor();
        let before = cel_keys(&e, slot);
        pick(&mut e, slot, &[0]);
        e.dope_move_keys(3);
        let keys = cel_keys(&e, slot);
        assert_eq!(keys[0], (750, Some(a)), "frame 3 now shows cel A");
        assert!(!keys.contains(&(750, Some(b))));
        assert_eq!(keys.len(), before.len() - 1);
        assert!(e.undo());
        assert_eq!(cel_keys(&e, slot), before);
    }

    #[test]
    fn duplicate_copies_and_selects_the_copies() {
        let (mut e, slot, [a, ..]) = cel_editor();
        let n = cel_keys(&e, slot).len();
        pick(&mut e, slot, &[0]);
        e.dope_duplicate_keys(1);
        let keys = cel_keys(&e, slot);
        assert_eq!(keys.len(), n + 1);
        assert!(keys.contains(&(0, Some(a))) && keys.contains(&(250, Some(a))));
        assert!(e.dope.keys.iter().all(|k| k.time.0 == 250));
        assert!(e.undo());
        assert_eq!(cel_keys(&e, slot).len(), n);
        // Zero offset duplicates nothing.
        pick(&mut e, slot, &[0]);
        e.dope_duplicate_keys(0);
        assert_eq!(cel_keys(&e, slot).len(), n);
    }

    #[test]
    fn delete_removes_selected_keys_in_one_step() {
        let (mut e, slot, [a, _b, c]) = cel_editor();
        pick(&mut e, slot, &[750]);
        e.dope_select(&[(RowId::Summary, Ticks(0))], SelectMode::Add);
        let total = e.dope.keys.len();
        assert!(total > 1);
        e.dope_delete_keys();
        assert!(e.dope.keys.is_empty());
        assert_eq!(cel_keys(&e, slot), vec![(1500, Some(c))]);
        assert!(e.undo());
        assert_eq!(cel_keys(&e, slot).len(), 3);
        assert_eq!(cel_keys(&e, slot)[0], (0, Some(a)));
    }

    #[test]
    fn locked_layers_refuse_key_edits() {
        let (mut e, slot, _) = cel_editor();
        let before = cel_keys(&e, slot);
        pick(&mut e, slot, &[0, 750]);
        e.toggle_layer_locked(LayerRef::Layer(slot));
        e.dope_move_keys(1);
        e.dope_delete_keys();
        assert_eq!(cel_keys(&e, slot), before);
        e.dope_set_cel(slot, 1, CelChoice::Empty);
        assert_eq!(cel_keys(&e, slot), before);
        assert!(e.message.contains("locked"));
    }

    #[test]
    fn set_cel_links_to_an_existing_cel_or_makes_it_empty() {
        let (mut e, slot, [a, b, c]) = cel_editor();
        e.dope_set_cel(slot, 5, CelChoice::Cel(a));
        assert_eq!(
            cel_keys(&e, slot),
            vec![
                (0, Some(a)),
                (750, Some(b)),
                (1250, Some(a)),
                (1500, Some(c))
            ],
            "a key at frame 5 shows A again (linked to the first)"
        );
        e.dope_set_cel(slot, 2, CelChoice::Empty);
        assert!(cel_keys(&e, slot).contains(&(500, None)));
        // Setting on an existing key's frame replaces that key.
        e.dope_set_cel(slot, 3, CelChoice::Cel(c));
        assert!(cel_keys(&e, slot).contains(&(750, Some(c))));
        assert_eq!(cel_keys(&e, slot).iter().filter(|k| k.0 == 750).count(), 1);
        assert!(e.undo());
        assert!(cel_keys(&e, slot).contains(&(750, Some(b))));
        e.dope_set_cel(
            slot,
            1,
            CelChoice::Cel(CelId::from_raw(std::num::NonZeroU64::new(7).unwrap())),
        );
        assert!(e.message.contains("Unknown cel"));
    }

    #[test]
    fn unlink_copies_the_cel_for_that_frame() {
        let (mut e, slot, [a, ..]) = cel_editor();
        e.dope_set_cel(slot, 5, CelChoice::Cel(a)); // link frame 5 to cel A
        let att = sequence_attachment(e.skeleton().unwrap(), slot).unwrap();
        let cels_before =
            match e
                .skeleton()
                .unwrap()
                .attachment(e.skeleton().unwrap().default_skin, slot, att)
            {
                Some(Attachment::Sequence { cels, .. }) => cels.len(),
                _ => panic!(),
            };
        pick(&mut e, slot, &[1250]);
        e.dope_unlink_cels();
        let keys = cel_keys(&e, slot);
        let new = keys.iter().find(|k| k.0 == 1250).unwrap().1.unwrap();
        assert_ne!(new, a, "the frame got its own cel");
        assert_eq!(keys.iter().find(|k| k.0 == 0).unwrap().1, Some(a));
        let sk = e.skeleton().unwrap();
        let Some(Attachment::Sequence { cels, .. }) = sk.attachment(sk.default_skin, slot, att)
        else {
            panic!()
        };
        assert_eq!(cels.len(), cels_before + 1);
        assert_eq!(cels[&new], cels[&a], "a copy of the same pixels");
        // One undo step takes the copy and the key away.
        assert!(e.undo());
        let sk = e.skeleton().unwrap();
        let Some(Attachment::Sequence { cels, .. }) = sk.attachment(sk.default_skin, slot, att)
        else {
            panic!()
        };
        assert_eq!(cels.len(), cels_before);
        assert_eq!(
            cel_keys(&e, slot).iter().find(|k| k.0 == 1250).unwrap().1,
            Some(a)
        );
        // An unlinked cel has nothing to unlink.
        pick(&mut e, slot, &[750]);
        let can_undo = e.history.can_undo();
        e.dope_unlink_cels();
        assert!(e.message.contains("No linked"));
        assert_eq!(e.history.can_undo(), can_undo);
    }

    #[test]
    fn copy_of_held_makes_a_new_cel_key() {
        let (mut e, slot, [_, b, _]) = cel_editor();
        e.dope_set_cel(slot, 4, CelChoice::CopyOfHeld);
        let keys = cel_keys(&e, slot);
        let new = keys.iter().find(|k| k.0 == 1000).unwrap().1.unwrap();
        assert_ne!(new, b);
        assert!(e.undo());
        assert!(!cel_keys(&e, slot).iter().any(|k| k.0 == 1000));
    }

    #[test]
    fn frame_spans_follow_cel_keys() {
        let (mut e, ..) = eyes_only();
        e.set_frame(4.0);
        assert_eq!(
            e.frame_span(e.playhead_ticks()),
            Some((Ticks(750), Ticks(1500)))
        );
        e.set_frame(0.0);
        assert_eq!(
            e.frame_span(e.playhead_ticks()),
            Some((Ticks(0), Ticks(750)))
        );
        e.set_frame(20.0);
        assert_eq!(
            e.frame_span(e.playhead_ticks()),
            Some((Ticks(1500), Ticks(6000)))
        );
    }

    #[test]
    fn frame_duration_shifts_later_keys_in_one_undo_step() {
        let (mut e, slot, [a, b, c]) = eyes_only();
        let dur = e.clip_duration();
        let all_before: Vec<(TrackTarget, Vec<Ticks>)> = e
            .active_clip()
            .unwrap()
            .1
            .tracks
            .iter()
            .map(|(t, tr)| (t.clone(), track_times(tr)))
            .collect();
        e.set_frame(0.0);
        // Frame A is 750 ticks long; make it 1000 (+250).
        e.dope_set_frame_duration(1000);
        assert_eq!(
            cel_keys(&e, slot),
            vec![(0, Some(a)), (1000, Some(b)), (1750, Some(c))]
        );
        assert_eq!(e.clip_duration(), dur + 250);
        // Bone keys later than the frame shifted too; the key at 0 stayed.
        for (t, times) in &e.active_clip().unwrap().1.tracks {
            if t.bone().is_some() {
                let times = track_times(times);
                assert_eq!(times[0].0, 0);
                assert!(times.iter().skip(1).all(|t| t.0 >= 3000), "{times:?}");
            }
        }
        assert!(e.undo(), "one undo step");
        assert_eq!(e.clip_duration(), dur);
        let after: Vec<(TrackTarget, Vec<Ticks>)> = e
            .active_clip()
            .unwrap()
            .1
            .tracks
            .iter()
            .map(|(t, tr)| (t.clone(), track_times(tr)))
            .collect();
        assert_eq!(after, all_before);
        // Shorter, but not past the keys inside it.
        e.dope_set_frame_duration(500);
        assert_eq!(cel_keys(&e, slot)[1].0, 500);
        assert_eq!(e.clip_duration(), dur - 250);
        e.dope_set_frame_duration(0);
        assert!(e.message.contains("positive"));
    }

    #[test]
    fn frame_duration_refuses_to_squeeze_out_inner_keys() {
        let (mut e, slot, _) = eyes_only();
        // A bone key inside frame A at 400; the frame cannot shrink below it.
        let bone = e.skeleton().unwrap().root_bone;
        e.run_cmd(Command::SetKeyframe {
            clip: e.active_clip_id().unwrap(),
            target: TrackTarget::BoneX(bone),
            key: KeyValue::Scalar(Keyframe::linear(Ticks(400), 1.0)),
        });
        e.set_frame(0.0);
        let before = cel_keys(&e, slot);
        e.dope_set_frame_duration(300);
        assert!(e.message.contains("holds keys"), "{}", e.message);
        assert_eq!(cel_keys(&e, slot), before);
    }

    #[test]
    fn add_frame_inserts_a_held_cel_and_shifts_later_keys() {
        let (mut e, slot, [a, b, c]) = eyes_only();
        let dur = e.clip_duration();
        e.set_frame(4.0); // inside cel B's frame [750, 1500)
        e.dope_add_frame();
        assert_eq!(
            cel_keys(&e, slot),
            vec![
                (0, Some(a)),
                (750, Some(b)),
                (1500, Some(b)),
                (1750, Some(c))
            ],
            "the new frame holds B (linked) and C moved one frame"
        );
        assert_eq!(e.clip_duration(), dur + 250);
        assert_eq!(
            e.playhead_ticks(),
            Ticks(1500),
            "the playhead is on the new frame"
        );
        assert!(e.undo());
        assert_eq!(e.clip_duration(), dur);
        assert_eq!(cel_keys(&e, slot).len(), 3);
    }

    #[test]
    fn remove_frame_drops_its_keys_and_closes_the_gap() {
        let (mut e, slot, [a, _b, c]) = eyes_only();
        let dur = e.clip_duration();
        e.set_frame(4.0);
        e.dope_remove_frame();
        assert_eq!(cel_keys(&e, slot), vec![(0, Some(a)), (750, Some(c))]);
        assert_eq!(e.clip_duration(), dur - 750);
        assert!(e.undo());
        assert_eq!(cel_keys(&e, slot).len(), 3);
        assert_eq!(e.clip_duration(), dur);
    }

    #[test]
    fn the_only_frame_cannot_be_removed() {
        let mut e = Editor::new_project();
        e.set_mode(EditorMode::Animate);
        e.set_clip_length(1);
        let ft = e.anim_frame_ticks();
        // A one-frame clip is still one frame plus its end tick; shrink it to a single frame.
        e.run_cmd(Command::SetClipSettings {
            clip: e.active_clip_id().unwrap(),
            name: "x".into(),
            duration: Ticks(ft),
            fps_hint: e.anim_fps(),
            looping: true,
        });
        e.set_frame(0.0);
        e.dope_remove_frame();
        assert!(e.message.contains("at least one frame"), "{}", e.message);
    }

    #[test]
    fn onion_settings_are_clamped() {
        let mut e = Editor::new_project();
        e.set_onion(true, 99, 1, f32::NAN);
        assert!(e.dope.onion.on);
        assert_eq!(e.dope.onion.before, MAX_ONION_FRAMES);
        assert_eq!(e.dope.onion.after, 1);
        assert_eq!(e.dope.onion.opacity, OnionSettings::default().opacity);
        e.set_onion(false, 2, 2, 5.0);
        assert_eq!(e.dope.onion.opacity, 1.0);
        assert!(!e.is_dirty());
    }
}
