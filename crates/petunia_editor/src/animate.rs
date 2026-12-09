//! Animate mode: the evaluated pose, playback, clips, keyframing and IK.
//!
//! These are `impl Editor` operations split out of `editor.rs`. Every document
//! change is a [`Command`]; gestures are one undo step (a history transaction).
//! With auto-key off, pose edits stay in [`AnimState::temp`] (not in the
//! document) until "Insert keyframe", and are dropped when the playhead moves.

use std::collections::{BTreeMap, BTreeSet};

use glam::Vec2;
use petunia_core::clip::{AnimationClip, KeyValue, Keyframe, Track, TrackTarget};
use petunia_core::doc::Command;
use petunia_core::eval::{ClipSample, InstanceState, PoseBuffer, SampleMode, seek};
use petunia_core::id::{AttachmentId, BoneId, CelId, ClipId, ConstraintId, SlotId};
use petunia_core::math::{Transform2D, WorldBonePose, wrap_angle};
use petunia_core::runtime::{CompiledClip, CompiledRig, compile_clip, compile_rig};
use petunia_core::skeleton::{Constraint, Skeleton};
use petunia_core::time::{TICKS_PER_SECOND, Ticks};

use crate::anim::{
    Channel, EditorMode, changed_channels, clip_frames, flip_scale, frame_ticks, relative_of,
    scalar_key_at, upsert_scalar_key,
};
use crate::editor::Editor;
use crate::pose::{WorldPoses, rest_2d, rest_world_poses_scaled};

/// Everything the viewport needs about one pose: bone transforms and the per-slot state.
#[derive(Clone, Debug, Default)]
pub struct PoseFrame {
    pub world: WorldPoses,
    /// Local transforms (rest in Setup mode, evaluated in Animate mode).
    pub local: BTreeMap<BoneId, Transform2D>,
    pub attachment: BTreeMap<SlotId, Option<AttachmentId>>,
    pub cel: BTreeMap<SlotId, Option<CelId>>,
    pub color: BTreeMap<SlotId, [f32; 4]>,
    /// Evaluated deform offsets of the slots whose mesh has a deform track (Animate mode).
    pub deform: BTreeMap<SlotId, Vec<Vec2>>,
    /// Slots back to front: the setup order with the draw order keys of the clip applied.
    pub draw_order: Vec<SlotId>,
}

/// A compiled rig and clip that can be sampled at many times (playback, baking).
pub struct Evaluator {
    rig: CompiledRig,
    clip: Option<CompiledClip>,
    scale: Vec2,
    /// Preview mix tracks sampled after the active clip (see `crate::rigging`).
    mix: Vec<(CompiledClip, f32, SampleMode, Option<u16>)>,
}

impl Evaluator {
    pub fn new(sk: &Skeleton, clip: Option<&AnimationClip>, scale: Vec2) -> Option<Self> {
        let rig = compile_rig(sk).ok()?;
        let clip = match clip {
            Some(c) => {
                let mut cc = compile_clip(&rig, c).ok()?;
                // The editor owns playhead wrapping, and a stopped playhead may rest on the
                // last frame, which a looping clip would wrap to frame 0.
                cc.looping = false;
                Some(cc)
            }
            None => None,
        };
        Some(Self {
            rig,
            clip,
            scale,
            mix: Vec::new(),
        })
    }

    /// Add a preview mix track: another clip played at the same time with a weight, a blend
    /// mode and an optional bone mask (by name). Clips that do not compile are skipped.
    pub fn with_mix(
        mut self,
        clip: &AnimationClip,
        weight: f32,
        mode: SampleMode,
        mask: Option<&str>,
    ) -> Self {
        if let Ok(cc) = compile_clip(&self.rig, clip) {
            let mask = mask.and_then(|m| self.rig.mask_index(m));
            self.mix.push((cc, weight.clamp(0.0, 1.0), mode, mask));
        }
        self
    }

    /// Evaluate at `ticks` (core eval: tracks, then IK).
    pub fn eval(&self, sk: &Skeleton, ticks: f64) -> PoseFrame {
        let mut pose = PoseBuffer::new(&self.rig);
        let mut state = InstanceState::new(1 + self.mix.len());
        state.skeleton_scale = self.scale;
        let secs = ticks / TICKS_PER_SECOND as f64;
        let mut samples: Vec<ClipSample> = Vec::new();
        if let Some(c) = &self.clip {
            samples.push(ClipSample::new(c, secs));
            for (cc, weight, mode, mask) in &self.mix {
                let mut s = ClipSample::new(cc, secs);
                s.weight = *weight;
                s.mode = *mode;
                s.mask = *mask;
                samples.push(s);
            }
        }
        seek(&self.rig, &samples, &mut pose, &mut state, secs);
        let mut f = PoseFrame::default();
        let Some(ids) = &self.rig.ids else { return f };
        for (i, id) in ids.bones.iter().enumerate() {
            f.world.insert(*id, pose.world[i]);
            f.local.insert(*id, pose.local[i]);
        }
        for (i, slot) in ids.slots.iter().enumerate() {
            let att = pose.attachments[i].and_then(|a| ids.attachments.get(a as usize));
            f.attachment.insert(*slot, att.map(|(_, a)| *a));
            let cel = match (pose.attachments[i], pose.cels[i]) {
                (Some(a), c) if c >= 0 => ids
                    .cels
                    .get(a as usize)
                    .and_then(|v| v.get(c as usize))
                    .copied(),
                _ => None,
            };
            f.cel.insert(*slot, cel);
            f.color.insert(*slot, pose.colors[i]);
            if pose.deform_attachment[i].is_some()
                && pose.deform_attachment[i] == pose.attachments[i]
                && !pose.deform[i].is_empty()
            {
                f.deform.insert(*slot, pose.deform[i].clone());
            }
        }
        f.draw_order = pose
            .draw_order
            .iter()
            .filter_map(|i| ids.slots.get(*i as usize).copied())
            .collect();
        let _ = sk;
        f
    }
}

impl Editor {
    pub fn flip_scale(&self) -> Vec2 {
        flip_scale(self.flip[0], self.flip[1])
    }

    // ----- clips -----

    /// Clips of the edited skeleton, by name.
    pub fn clip_list(&self) -> Vec<(ClipId, &AnimationClip)> {
        let mut v: Vec<_> = self
            .doc
            .clips
            .iter()
            .filter(|(_, c)| c.skeleton == self.skeleton)
            .map(|(id, c)| (*id, c))
            .collect();
        v.sort_by(|a, b| a.1.name.cmp(&b.1.name).then(a.0.cmp(&b.0)));
        v
    }

    pub fn active_clip_id(&self) -> Option<ClipId> {
        let list = self.clip_list();
        self.anim
            .clip
            .filter(|c| list.iter().any(|(id, _)| id == c))
            .or_else(|| list.first().map(|(id, _)| *id))
    }

    pub fn active_clip(&self) -> Option<(ClipId, &AnimationClip)> {
        let id = self.active_clip_id()?;
        Some((id, self.doc.clips.get(&id)?))
    }

    /// Frame rate of the active clip (the project default without a clip).
    pub fn anim_fps(&self) -> f32 {
        self.active_clip()
            .map(|(_, c)| c.fps_hint)
            .unwrap_or(self.doc.settings.default_fps)
    }

    pub fn anim_frame_ticks(&self) -> i64 {
        frame_ticks(self.anim_fps())
    }

    /// Duration of the active clip in ticks.
    pub fn clip_duration(&self) -> i64 {
        self.active_clip().map_or(0, |(_, c)| c.duration.0)
    }

    /// Last frame of the active clip.
    pub fn end_frame(&self) -> i64 {
        clip_frames(Ticks(self.clip_duration()), self.anim_fps())
    }

    /// The playhead in ticks, within the clip.
    pub fn playhead(&self) -> f64 {
        self.anim.time.clamp(0.0, self.clip_duration() as f64)
    }

    /// Playhead snapped to a whole tick (where keys are written).
    pub fn playhead_ticks(&self) -> Ticks {
        Ticks(self.playhead().round() as i64)
    }

    /// Current frame (floor of the fractional playhead).
    pub fn frame(&self) -> i64 {
        (self.playhead() / self.anim_frame_ticks() as f64).floor() as i64
    }

    pub fn new_clip(&mut self) -> Option<ClipId> {
        let existing: Vec<String> = self
            .clip_list()
            .iter()
            .map(|(_, c)| c.name.clone())
            .collect();
        let mut n = existing.len() + 1;
        let name = loop {
            let cand = format!("Clip {n}");
            if !existing.contains(&cand) {
                break cand;
            }
            n += 1;
        };
        let fps = self.doc.settings.default_fps;
        let duration = Ticks((fps.round().max(1.0) as i64) * frame_ticks(fps));
        let id: ClipId = self.ids.mint();
        let clip = AnimationClip::new(name, self.skeleton, duration, fps);
        match self
            .history
            .execute(&mut self.doc, Command::AddClip { id, clip })
        {
            Ok(_) => {
                self.anim.clip = Some(id);
                self.anim.time = 0.0;
                self.anim.temp.clear();
                self.anim.playing = false;
                Some(id)
            }
            Err(e) => {
                self.message = format!("New clip failed: {e}");
                None
            }
        }
    }

    fn clip_settings_cmd(
        &self,
        f: impl FnOnce(&mut String, &mut Ticks, &mut f32, &mut bool),
    ) -> Option<Command> {
        let (id, c) = self.active_clip()?;
        let (mut name, mut duration, mut fps, mut looping) =
            (c.name.clone(), c.duration, c.fps_hint, c.looping);
        f(&mut name, &mut duration, &mut fps, &mut looping);
        Some(Command::SetClipSettings {
            clip: id,
            name,
            duration,
            fps_hint: fps,
            looping,
        })
    }

    fn run_clip_settings(&mut self, f: impl FnOnce(&mut String, &mut Ticks, &mut f32, &mut bool)) {
        if let Some(cmd) = self.clip_settings_cmd(f) {
            self.run_cmd(cmd);
        }
    }

    pub fn rename_clip(&mut self, name: &str) {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        self.run_clip_settings(|n, _, _, _| *n = name);
    }

    pub fn set_clip_length(&mut self, frames: i64) {
        let ft = self.anim_frame_ticks();
        let frames = frames.clamp(1, 100_000);
        self.run_clip_settings(|_, d, _, _| *d = Ticks(frames * ft));
        self.anim.time = self.playhead();
    }

    pub fn set_clip_looping(&mut self, on: bool) {
        self.run_clip_settings(|_, _, _, l| *l = on);
    }

    pub fn select_clip(&mut self, id: ClipId) {
        if self.clip_list().iter().any(|(c, _)| *c == id) {
            self.anim.clip = Some(id);
            self.anim.time = 0.0;
            self.anim.temp.clear();
            self.anim.playing = false;
        }
    }

    pub fn delete_clip(&mut self) {
        let Some(id) = self.active_clip_id() else {
            return;
        };
        self.run_cmd(Command::RemoveClip { id });
        self.anim.clip = None;
        self.anim.time = 0.0;
        self.anim.temp.clear();
        self.anim.playing = false;
    }

    /// Switch between Setup and Animate. Animate makes sure there is a clip to edit.
    pub fn set_mode(&mut self, mode: EditorMode) {
        if self.modal.is_some() || self.history.in_transaction() || self.mode == mode {
            return;
        }
        self.anim.playing = false;
        self.anim.temp.clear();
        self.mode = mode;
        // Mesh edit and weight paint are Setup/Animate sub-modes; Paint mode owns the viewport.
        if mode == EditorMode::Paint && self.mesh.mode != crate::mesh_edit::MeshMode::Off {
            self.set_mesh_mode(crate::mesh_edit::MeshMode::Off);
        }
        if mode.has_playhead() && self.clip_list().is_empty() {
            self.new_clip();
        }
        if mode.has_playhead() {
            self.anim.clip = self.active_clip_id();
            self.anim.time = self.playhead();
        }
    }

    // ----- time -----

    /// Transport (play, step, jump) works in every mode that has a timeline.
    fn require_timeline(&mut self) -> bool {
        if !self.mode.has_playhead() {
            self.message = "Switch to Animate mode first".into();
            return false;
        }
        true
    }

    fn require_animate(&mut self) -> bool {
        if self.mode != EditorMode::Animate {
            self.message = "Switch to Animate mode first".into();
            return false;
        }
        true
    }

    /// Move the playhead to `frame` (clamped to the clip). Drops un-keyed pose edits.
    pub fn set_frame(&mut self, frame: f64) {
        if !self.mode.has_playhead() || self.modal.is_some() {
            return;
        }
        self.anim.playing = false;
        self.anim.temp.clear();
        let f = frame.round().clamp(0.0, self.end_frame() as f64);
        self.anim.time = f * self.anim_frame_ticks() as f64;
    }

    pub fn step_frames(&mut self, delta: i64) {
        if !self.require_timeline() {
            return;
        }
        let f = self.frame() + delta;
        self.set_frame(f as f64);
    }

    pub fn jump_start(&mut self) {
        if self.require_timeline() {
            self.set_frame(0.0);
        }
    }

    pub fn jump_end(&mut self) {
        if self.require_timeline() {
            self.set_frame(self.end_frame() as f64);
        }
    }

    /// Frames (rounded) holding a key on any of `bones` in the active clip, ascending.
    pub fn key_frames(&self, bones: impl Fn(BoneId) -> bool) -> Vec<i64> {
        let Some((_, clip)) = self.active_clip() else {
            return Vec::new();
        };
        let ft = self.anim_frame_ticks() as f64;
        let mut out: Vec<i64> = Vec::new();
        for (target, track) in &clip.tracks {
            let Some((b, _)) = Channel::of_target(target) else {
                continue;
            };
            if !bones(b) {
                continue;
            }
            if let Track::Scalar(keys) = track {
                out.extend(keys.iter().map(|k| (k.time.0 as f64 / ft).round() as i64));
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Jump to the previous (`dir < 0`) or next key of the selected bones (all bones when none selected).
    pub fn jump_key(&mut self, dir: i32) {
        if !self.require_timeline() {
            return;
        }
        let sel = self.selection.bones.clone();
        let frames = self.key_frames(|b| sel.is_empty() || sel.contains(&b));
        let cur = self.frame();
        let target = if dir < 0 {
            frames.iter().rev().find(|f| **f < cur)
        } else {
            frames.iter().find(|f| **f > cur)
        };
        match target {
            Some(f) => self.set_frame(*f as f64),
            None => self.message = "No more keys".into(),
        }
    }

    pub fn play(&mut self) {
        if !self.require_timeline() || self.modal.is_some() || self.clip_duration() <= 0 {
            return;
        }
        self.anim.temp.clear();
        // Playing from the last frame of a non-looping clip restarts it.
        if self.anim.time >= self.clip_duration() as f64
            && !self.active_clip().is_some_and(|(_, c)| c.looping)
        {
            self.anim.time = 0.0;
        }
        self.anim.playing = true;
    }

    pub fn pause(&mut self) {
        if self.anim.playing {
            self.anim.playing = false;
            let ft = self.anim_frame_ticks() as f64;
            self.anim.time = (self.playhead() / ft).round() * ft;
        }
    }

    pub fn toggle_play(&mut self) {
        if self.anim.playing {
            self.pause();
        } else {
            self.play();
        }
    }

    /// Advance playback by `dt` seconds of wall-clock time (called once per animation frame).
    pub fn tick(&mut self, dt: f64) {
        if !self.anim.playing || !self.mode.has_playhead() {
            return;
        }
        let looping = self.active_clip().is_some_and(|(_, c)| c.looping);
        let (t, playing) = crate::anim::advance(self.anim.time, dt, self.clip_duration(), looping);
        self.anim.time = t;
        self.anim.playing = playing;
        if !playing {
            let ft = self.anim_frame_ticks() as f64;
            self.anim.time = (t / ft).round() * ft;
        }
    }

    // ----- evaluated pose -----

    /// The pose the viewport shows: rest pose in Setup mode, the evaluated clip in Animate mode.
    pub fn pose_frame(&self) -> PoseFrame {
        if self.mode.has_playhead()
            && let Some(f) = self.eval_current()
        {
            return f;
        }
        self.rest_frame()
    }

    fn rest_frame(&self) -> PoseFrame {
        let mut f = PoseFrame::default();
        let Some(sk) = self.skeleton() else { return f };
        f.world = rest_world_poses_scaled(sk, self.flip_scale());
        f.draw_order = sk.flatten_layers().into_iter().map(|(s, _)| s).collect();
        for &b in sk.bones.keys() {
            if let Some(t) = rest_2d(sk, b) {
                f.local.insert(b, t);
            }
        }
        for (&id, slot) in &sk.slots {
            f.attachment.insert(id, slot.default_attachment);
            f.cel.insert(id, first_cel(sk, id, slot.default_attachment));
            f.color.insert(id, slot.color);
        }
        f
    }

    /// The active clip with the pending (un-keyed) pose edits added as keys at the playhead.
    fn clip_with_temp(&self) -> Option<AnimationClip> {
        let (_, clip) = self.active_clip()?;
        let mut c = clip.clone();
        let time = self.playhead_ticks();
        for ((bone, ch), v) in &self.anim.temp {
            upsert_scalar_key(&mut c, ch.target(*bone), time, *v);
        }
        Some(c)
    }

    fn eval_current(&self) -> Option<PoseFrame> {
        let sk = self.skeleton()?;
        let clip = self.clip_with_temp();
        let mut ev = Evaluator::new(sk, clip.as_ref(), self.flip_scale())?;
        for (c, weight, mode, mask) in self.mix_preview_clips() {
            ev = ev.with_mix(&c, weight, mode, mask.as_deref());
        }
        Some(ev.eval(sk, self.playhead()))
    }

    // ----- pose edits -----

    /// The command that writes `value` (key space) into one channel at the playhead.
    pub(crate) fn key_cmd(&self, clip: ClipId, bone: BoneId, ch: Channel, value: f32) -> Command {
        let target = ch.target(bone);
        let time = self.playhead_ticks();
        let key = self
            .doc
            .clips
            .get(&clip)
            .and_then(|c| scalar_key_at(c, &target, time))
            .map(|k| Keyframe { value, ..k })
            .unwrap_or_else(|| Keyframe::linear(time, value));
        Command::SetKeyframe {
            clip,
            target,
            key: KeyValue::Scalar(key),
        }
    }

    /// Set one channel of a bone's pose at the playhead (value in key space). Keys it with
    /// auto-key on; otherwise it stays a pending edit.
    pub fn set_pose_channel(&mut self, bone: BoneId, ch: Channel, value: f32) {
        if self.mode != EditorMode::Animate || !value.is_finite() {
            return;
        }
        if self.anim.playing {
            self.pause();
        }
        let Some(clip) = self.active_clip_id() else {
            return;
        };
        if self.anim.auto_key {
            let cmd = self.key_cmd(clip, bone, ch, value);
            self.run_cmd(cmd);
        } else {
            self.anim.temp.insert((bone, ch), value);
        }
    }

    /// Key-space changes between the start of a gesture and its results: `(bone, channel, value)`.
    pub(crate) fn pose_changes(
        &self,
        results: &[(BoneId, Transform2D)],
        origs: &BTreeMap<BoneId, Transform2D>,
    ) -> Vec<(BoneId, Channel, f32)> {
        let Some(sk) = self.skeleton() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (bone, new) in results {
            let (Some(rest), Some(orig)) = (rest_2d(sk, *bone), origs.get(bone)) else {
                continue;
            };
            let rel_new = relative_of(&rest, new);
            let rel_old = relative_of(&rest, orig);
            for ch in changed_channels(&rel_old, &rel_new) {
                out.push((*bone, ch, ch.get(&rel_new)));
            }
        }
        out
    }

    /// Insert keys at the playhead for the selected bones: pending edits if any, else the
    /// current Location, Rotation and Scale channels. One undo step.
    pub fn insert_keys(&mut self) {
        if !self.require_animate() || self.modal.is_some() {
            return;
        }
        let Some(clip) = self.active_clip_id() else {
            return;
        };
        let bones: Vec<BoneId> = self.selection.bones.iter().copied().collect();
        if bones.is_empty() {
            self.message = "Select a bone to key".into();
            return;
        }
        let frame = self.pose_frame();
        let Some(sk) = self.skeleton() else { return };
        let mut cmds = Vec::new();
        for &b in &bones {
            let pending: Vec<(Channel, f32)> = self
                .anim
                .temp
                .iter()
                .filter(|((tb, _), _)| *tb == b)
                .map(|((_, ch), v)| (*ch, *v))
                .collect();
            if !pending.is_empty() {
                for (ch, v) in pending {
                    cmds.push(self.key_cmd(clip, b, ch, v));
                }
            } else if let (Some(rest), Some(cur)) = (rest_2d(sk, b), frame.local.get(&b)) {
                let rel = relative_of(&rest, cur);
                for ch in Channel::DEFAULT_KEYED {
                    cmds.push(self.key_cmd(clip, b, ch, ch.get(&rel)));
                }
            }
        }
        self.anim.temp.retain(|(b, _), _| !bones.contains(b));
        self.run_transaction("Insert keyframe", cmds);
    }

    /// Delete the selected bones' keys at the playhead. One undo step.
    pub fn delete_keys(&mut self) {
        if !self.require_animate() || self.modal.is_some() {
            return;
        }
        let Some((clip_id, clip)) = self.active_clip() else {
            return;
        };
        let time = self.playhead_ticks();
        let mut cmds = Vec::new();
        for &b in &self.selection.bones {
            for ch in Channel::ALL {
                let target = ch.target(b);
                if scalar_key_at(clip, &target, time).is_some() {
                    cmds.push(Command::RemoveKeyframe {
                        clip: clip_id,
                        target,
                        time,
                    });
                }
            }
        }
        let sel = self.selection.bones.clone();
        self.anim.temp.retain(|(b, _), _| !sel.contains(b));
        if cmds.is_empty() {
            self.message = "No keys at this frame".into();
            return;
        }
        self.run_transaction("Delete keyframe", cmds);
    }

    /// Run commands as one undo step. `false` (with a message) when one failed (everything is
    /// rolled back); nothing to do counts as success. Auto, auto-clamped and vector handles of
    /// scalar keys next to a changed key are recomputed in the same step.
    ///
    /// Inside an outer transaction (a Properties drag) the commands join it, only their own ops
    /// are rolled back on failure, and the handle refresh waits for the outermost commit
    /// ([`Self::end_edit`]) so a long drag does not pile up refresh ops.
    pub(crate) fn run_transaction(&mut self, label: &str, cmds: Vec<Command>) -> bool {
        if cmds.is_empty() {
            return true;
        }
        let touched = touched_scalar_keys(&cmds);
        let nested = self.history.in_transaction();
        // A single command either applies or changes nothing, so only a batch needs a mark that
        // later ops cannot merge into (which would also keep drags coalescing).
        let mark = if cmds.len() > 1 {
            self.history.transaction_mark()
        } else {
            self.history.transaction_len()
        };
        self.history.begin_transaction(label);
        for c in cmds {
            if let Err(e) = self.history.push_to_transaction(&mut self.doc, c) {
                self.message = format!("{label} failed: {e}");
                self.abort_transaction(nested, mark);
                return false;
            }
        }
        if nested {
            self.anim.pending_refresh.extend(touched);
        } else if let Err(e) = self.refresh_auto_handles(&touched) {
            self.message = format!("{label} failed: {e}");
            self.abort_transaction(nested, mark);
            return false;
        }
        self.history.commit_transaction();
        true
    }

    /// Undo what a failed [`Self::run_transaction`] did: the whole transaction when it opened
    /// it, otherwise only the ops after `mark` (the outer transaction stays open).
    fn abort_transaction(&mut self, nested: bool, mark: usize) {
        if nested {
            let _ = self.history.rollback_transaction_to(&mut self.doc, mark);
            self.history.commit_transaction();
        } else {
            let _ = self.history.cancel_transaction(&mut self.doc);
        }
    }

    /// Recompute the handles of the scalar keys adjacent to edits made while an outer
    /// transaction was open. Called by [`Self::end_edit`] just before the commit.
    pub(crate) fn flush_pending_refresh(&mut self) {
        if self.anim.pending_refresh.is_empty() {
            return;
        }
        let touched: Vec<_> = std::mem::take(&mut self.anim.pending_refresh)
            .into_iter()
            .collect();
        let mark = self.history.transaction_mark();
        if let Err(e) = self.refresh_auto_handles(&touched) {
            self.message = format!("Edit failed: {e}");
            let _ = self.history.rollback_transaction_to(&mut self.doc, mark);
        }
    }

    /// Recompute the derived handles around the given `(clip, track, key time)` edits, as extra
    /// commands of the open transaction. Work is proportional to the number of edits: only the
    /// keys next to an edit are looked at. A key that now sits at an edited time and both its
    /// neighbours are refreshed; after a removal only the two keys that became adjacent are.
    fn refresh_auto_handles(
        &mut self,
        touched: &[(ClipId, TrackTarget, Ticks)],
    ) -> Result<(), petunia_core::doc::CommandError> {
        let mut by_track: BTreeMap<(ClipId, &TrackTarget), BTreeSet<Ticks>> = BTreeMap::new();
        for (clip, target, time) in touched {
            by_track.entry((*clip, target)).or_default().insert(*time);
        }
        for ((clip, target), times) in by_track {
            let Some(Track::Scalar(keys)) =
                self.doc.clips.get(&clip).and_then(|c| c.tracks.get(target))
            else {
                continue;
            };
            let mut idx: BTreeSet<usize> = BTreeSet::new();
            for time in times {
                let at = keys.partition_point(|k| k.time < time);
                let present = keys.get(at).is_some_and(|k| k.time == time);
                let end = if present { at + 1 } else { at };
                for i in at.saturating_sub(1)..=end {
                    if i < keys.len() {
                        idx.insert(i);
                    }
                }
            }
            let cmds: Vec<Command> = idx
                .into_iter()
                .filter_map(|i| {
                    let new = crate::graph::auto_handle_at(keys, i);
                    (new != keys[i]).then(|| Command::SetKeyframe {
                        clip,
                        target: target.clone(),
                        key: KeyValue::Scalar(new),
                    })
                })
                .collect();
            for c in cmds {
                self.history.push_to_transaction(&mut self.doc, c)?;
            }
        }
        Ok(())
    }

    // ----- IK -----

    /// Add a two-bone IK constraint from the selection: two chained bones plus a target bone
    /// (the active bone is preferred as the target when the choice is ambiguous).
    pub fn add_ik_from_selection(&mut self) -> Option<ConstraintId> {
        if self.modal.is_some() {
            return None;
        }
        let sel: Vec<BoneId> = self.selection.bones.iter().copied().collect();
        let sk = self.skeleton()?;
        let mut choice: Option<(BoneId, BoneId, BoneId)> = None;
        if sel.len() == 3 {
            for &t in &sel {
                let rest: Vec<BoneId> = sel.iter().copied().filter(|b| *b != t).collect();
                for (p, c) in [(rest[0], rest[1]), (rest[1], rest[0])] {
                    let chained = sk.bones[&c].parent == Some(p);
                    let valid = chained
                        && !sk.is_descendant_or_self(t, p)
                        && !sk.is_descendant_or_self(t, c);
                    if valid && (choice.is_none() || self.selection.active == Some(t)) {
                        choice = Some((p, c, t));
                    }
                }
            }
        }
        let Some((parent, child, target)) = choice else {
            self.message =
                "IK needs three selected bones: two chained bones and a target bone".into();
            return None;
        };
        let name = {
            let mut n = sk.constraints.len() + 1;
            loop {
                let cand = format!("IK {n}");
                if sk.constraints.values().all(|c| c.name() != cand) {
                    break cand;
                }
                n += 1;
            }
        };
        let id: ConstraintId = self.ids.mint();
        let cmd = Command::AddConstraint {
            skeleton: self.skeleton,
            id,
            constraint: Constraint::TwoBoneIk {
                name,
                parent_bone: parent,
                child_bone: child,
                target_bone: target,
                mix: 1.0,
                softness: 0.0,
                bend_positive: true,
                compress: false,
                stretch: false,
            },
        };
        match self.history.execute(&mut self.doc, cmd) {
            Ok(_) => Some(id),
            Err(e) => {
                self.message = format!("Add IK failed: {e}");
                None
            }
        }
    }

    pub fn remove_ik(&mut self, id: ConstraintId) {
        let skeleton = self.skeleton;
        self.run_cmd(Command::RemoveConstraint {
            skeleton,
            constraint: id,
        });
    }

    /// Edit an IK constraint (undoable; wrap sliders in `begin_edit` / `end_edit`).
    pub fn edit_ik(&mut self, id: ConstraintId, f: impl FnOnce(&mut Constraint)) {
        let Some(mut c) = self
            .skeleton()
            .and_then(|s| s.constraints.get(&id))
            .cloned()
        else {
            return;
        };
        f(&mut c);
        let skeleton = self.skeleton;
        self.run_cmd(Command::SetConstraint {
            skeleton,
            constraint: id,
            value: c,
        });
    }

    fn is_two_bone_ik(&self, id: ConstraintId) -> bool {
        self.skeleton()
            .and_then(|s| s.constraints.get(&id))
            .is_some_and(|c| matches!(c, Constraint::TwoBoneIk { .. }))
    }

    pub fn set_ik_mix(&mut self, id: ConstraintId, mix: f32) {
        if mix.is_finite() && self.is_two_bone_ik(id) {
            self.edit_ik(id, |c| {
                if let Constraint::TwoBoneIk { mix: m, .. } = c {
                    *m = mix.clamp(0.0, 1.0);
                }
            });
        }
    }

    pub fn set_ik_bend(&mut self, id: ConstraintId, positive: bool) {
        if !self.is_two_bone_ik(id) {
            return;
        }
        self.edit_ik(id, |c| {
            if let Constraint::TwoBoneIk { bend_positive, .. } = c {
                *bend_positive = positive;
            }
        });
    }

    /// Key the IK result into the rotation tracks of every IK chain over the whole clip.
    /// An explicit command: IK is never baked implicitly. One undo step. Returns the key count.
    pub fn bake_ik(&mut self) -> usize {
        if !self.require_animate() || self.modal.is_some() {
            return 0;
        }
        let Some((clip_id, clip)) = self.active_clip() else {
            return 0;
        };
        let Some(sk) = self.skeleton() else { return 0 };
        let chains: Vec<BoneId> = sk
            .constraints
            .values()
            .flat_map(|c| match c {
                Constraint::TwoBoneIk {
                    parent_bone,
                    child_bone,
                    ..
                } => vec![*parent_bone, *child_bone],
                Constraint::Fabrik { chain, .. } => chain.clone(),
                Constraint::Transform { .. } => Vec::new(),
            })
            .collect();
        // Chain bones of a FABRIK constraint that can stretch (the flag, or a keyed flag track)
        // also get their x scale baked.
        let stretchy: BTreeSet<BoneId> = sk
            .constraints
            .iter()
            .filter_map(|(id, c)| match c {
                Constraint::Fabrik { chain, stretch, .. }
                    if *stretch || clip.tracks.contains_key(&TrackTarget::IkFlags(*id)) =>
                {
                    Some(chain.iter().copied())
                }
                _ => None,
            })
            .flatten()
            .collect();
        if chains.is_empty() {
            self.message = "No IK constraints to bake".into();
            return 0;
        }
        let Some(ev) = Evaluator::new(sk, Some(clip), self.flip_scale()) else {
            self.message = "Bake IK failed: the rig does not compile".into();
            return 0;
        };
        let ft = self.anim_frame_ticks();
        let end = self.end_frame();
        let mut prev: BTreeMap<BoneId, f32> = BTreeMap::new();
        let mut cmds = Vec::new();
        for f in 0..=end {
            let pose = ev.eval(sk, (f * ft) as f64);
            for &b in &chains {
                let (Some(rest), Some(local)) = (rest_2d(sk, b), pose.local.get(&b)) else {
                    continue;
                };
                let raw = local.rotation - rest.rotation;
                // Keep the angle continuous from key to key (no 360 degree flips in between).
                let v = match prev.get(&b) {
                    Some(p) => p + wrap_angle(raw - p),
                    None => raw,
                };
                prev.insert(b, v);
                let time = Ticks(f * ft);
                let mut values = vec![(TrackTarget::BoneRotation(b), v)];
                if stretchy.contains(&b) && rest.scale_x.abs() > f32::EPSILON {
                    // Scale keys multiply the rest scale.
                    values.push((TrackTarget::BoneScaleX(b), local.scale_x / rest.scale_x));
                }
                for (target, value) in values {
                    let key = scalar_key_at(clip, &target, time)
                        .map(|k| Keyframe { value, ..k })
                        .unwrap_or_else(|| Keyframe::linear(time, value));
                    cmds.push(Command::SetKeyframe {
                        clip: clip_id,
                        target,
                        key: KeyValue::Scalar(key),
                    });
                }
            }
        }
        let n = cmds.len();
        self.run_transaction("Bake IK", cmds);
        self.message = format!("Baked IK: {n} keys");
        n
    }

    pub fn set_flip(&mut self, x: bool, y: bool) {
        if self.modal.is_none() {
            self.flip = [x, y];
        }
    }

    pub(crate) fn run_cmd(&mut self, cmd: Command) {
        if !touched_scalar_keys(std::slice::from_ref(&cmd)).is_empty() {
            self.run_transaction("Edit", vec![cmd]);
            return;
        }
        if let Err(e) = self.history.execute(&mut self.doc, cmd) {
            self.message = format!("Edit failed: {e}");
        }
    }

    /// World pose of a bone in the pose the viewport shows.
    pub fn world_of(&self, b: BoneId) -> Option<WorldBonePose> {
        self.pose_frame().world.get(&b).copied()
    }
}

/// `(clip, track, time)` of every scalar key the commands set or remove.
fn touched_scalar_keys(cmds: &[Command]) -> Vec<(ClipId, TrackTarget, Ticks)> {
    cmds.iter()
        .filter_map(|c| match c {
            Command::SetKeyframe {
                clip,
                target,
                key: KeyValue::Scalar(k),
            } => Some((*clip, target.clone(), k.time)),
            Command::RemoveKeyframe { clip, target, time }
                if target.value_kind() == petunia_core::clip::ValueKind::Scalar =>
            {
                Some((*clip, target.clone(), *time))
            }
            _ => None,
        })
        .collect()
}

/// The first cel of a sequence attachment (the rest state of a layer).
fn first_cel(sk: &Skeleton, slot: SlotId, att: Option<AttachmentId>) -> Option<CelId> {
    use petunia_core::skeleton::Attachment;
    match sk.attachment(sk.default_skin, slot, att?)? {
        Attachment::Sequence { cels, .. } => cels.keys().next().copied(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::Camera2D;
    use crate::editor::ViewRect;
    use crate::modal::{Axis, ModalEvent, Op};
    use crate::pose::bone_segment;
    use petunia_core::clip::Track;

    fn editor() -> Editor {
        let mut e = Editor::new_project();
        e.view = ViewRect::default();
        e.camera = Camera2D {
            center: Vec2::ZERO,
            scale: 1.0,
        };
        e
    }

    #[test]
    fn auto_handles_follow_keys_set_next_to_a_bezier_segment() {
        use petunia_core::clip::{Interp, KeyValue};
        let mut e = animating();
        let b = bone(&e, "head");
        let clip = e.active_clip_id().unwrap();
        let target = TrackTarget::BoneRotation(b);
        for (t, v) in [(0, 0.0), (1000, 1.0), (2000, 0.0)] {
            let mut k = Keyframe::linear(Ticks(t), v);
            k.interp = Interp::Bezier;
            e.run_cmd(Command::SetKeyframe {
                clip,
                target: target.clone(),
                key: KeyValue::Scalar(k),
            });
        }
        let Some(Track::Scalar(ks)) = e.doc.clips[&clip].tracks.get(&target) else {
            panic!("track")
        };
        assert!(ks[0].out_handle.dt > 0.0, "handles were computed: {ks:?}");
        let mut again = ks.clone();
        crate::graph::auto_handles(&mut again);
        crate::graph::clamp_handles(&mut again);
        assert_eq!(&again, ks, "every handle is consistent with its neighbours");
        // Each edit was one undo step.
        let depth = e.history.undo_len();
        e.run_cmd(Command::RemoveKeyframe {
            clip,
            target: target.clone(),
            time: Ticks(1000),
        });
        assert_eq!(e.history.undo_len(), depth + 1);
        let Some(Track::Scalar(ks)) = e.doc.clips[&clip].tracks.get(&target) else {
            panic!("track")
        };
        let mut again = ks.clone();
        crate::graph::auto_handles(&mut again);
        crate::graph::clamp_handles(&mut again);
        assert_eq!(&again, ks);
    }

    /// An Animate-mode editor on a fresh empty clip (24 frames at 24 fps).
    fn animating() -> Editor {
        let mut e = editor();
        e.set_mode(EditorMode::Animate);
        assert!(e.new_clip().is_some());
        e
    }

    fn bone(e: &Editor, name: &str) -> BoneId {
        e.skeleton()
            .unwrap()
            .bones
            .iter()
            .find(|(_, b)| b.name == name)
            .map(|(id, _)| *id)
            .unwrap()
    }

    fn rest(e: &Editor, b: BoneId) -> Transform2D {
        rest_2d(e.skeleton().unwrap(), b).unwrap()
    }

    fn keys(e: &Editor, target: &TrackTarget) -> Vec<(i64, f32)> {
        let (_, clip) = e.active_clip().unwrap();
        match clip.tracks.get(target) {
            Some(Track::Scalar(k)) => k.iter().map(|k| (k.time.0, k.value)).collect(),
            _ => Vec::new(),
        }
    }

    /// Run a whole G / R / S gesture: optional axis lock and typed digits, then confirm.
    fn gesture(e: &mut Editor, op: Op, axis: Option<Axis>, typed: &str) {
        assert!(e.start_modal(op, Vec2::new(400.0, 300.0)));
        if let Some(a) = axis {
            e.modal_event(ModalEvent::Axis(a));
        }
        for c in typed.chars() {
            e.modal_event(ModalEvent::Char(c));
        }
        e.confirm_modal();
    }

    #[test]
    fn mode_switching_edits_different_poses() {
        let mut e = editor();
        let root = e.skeleton().unwrap().root_bone;
        e.selection.set_only(root);
        assert_eq!(e.mode, EditorMode::Setup);
        let x0 = rest(&e, root).x;
        gesture(&mut e, Op::Grab, Some(Axis::X), "5");
        assert_eq!(rest(&e, root).x, x0 + 5.0);

        e.set_mode(EditorMode::Animate);
        assert_eq!(e.mode, EditorMode::Animate);
        let before = e.doc.clone();
        gesture(&mut e, Op::Grab, Some(Axis::X), "7");
        // The rest pose is untouched; the change is a key.
        assert_eq!(rest(&e, root).x, x0 + 5.0);
        assert_ne!(e.doc, before);
        assert_eq!(keys(&e, &TrackTarget::BoneX(root)), vec![(0, 7.0)]);

        // Back in Setup the viewport shows the rest pose again.
        e.set_mode(EditorMode::Setup);
        let w = e.pose_frame().world[&root].affine.translation;
        assert!((w.x - (x0 + 5.0)).abs() < 1e-4);
    }

    #[test]
    fn mode_switch_is_refused_while_a_gesture_runs() {
        let mut e = editor();
        assert!(e.start_modal(Op::Grab, Vec2::new(400.0, 300.0)));
        e.set_mode(EditorMode::Animate);
        assert_eq!(e.mode, EditorMode::Setup);
        e.cancel_modal();
        e.set_mode(EditorMode::Animate);
        assert_eq!(e.mode, EditorMode::Animate);
    }

    #[test]
    fn entering_animate_creates_a_clip_when_none_exists() {
        let mut e = editor();
        let ids: Vec<_> = e.clip_list().iter().map(|(id, _)| *id).collect();
        for _ in ids {
            e.delete_clip();
        }
        assert!(e.clip_list().is_empty());
        e.set_mode(EditorMode::Animate);
        let (_, clip) = e.active_clip().unwrap();
        assert_eq!(clip.name, "Clip 1");
        assert_eq!(clip.fps_hint, e.doc.settings.default_fps);
        assert_eq!(clip.duration, Ticks(6000));
        assert_eq!(e.end_frame(), 24);
    }

    #[test]
    fn autokey_keys_only_changed_channels_relative_to_rest() {
        let mut e = animating();
        let root = e.skeleton().unwrap().root_bone;
        e.selection.set_only(root);
        e.set_frame(6.0);
        gesture(&mut e, Op::Grab, Some(Axis::X), "10");
        // The root has no parent, so a world move is a local move. Y and the rest are untouched.
        assert_eq!(keys(&e, &TrackTarget::BoneX(root)), vec![(1500, 10.0)]);
        assert!(keys(&e, &TrackTarget::BoneY(root)).is_empty());
        assert!(keys(&e, &TrackTarget::BoneRotation(root)).is_empty());
        let (_, clip) = e.active_clip().unwrap();
        assert_eq!(clip.tracks.len(), 1);
        // The evaluated pose has the key; a frame without it (before the key) holds the value.
        let f = e.pose_frame();
        assert!((f.local[&root].x - 10.0).abs() < 1e-4);
    }

    #[test]
    fn autokey_scale_multiplies_the_rest_scale() {
        let mut e = editor();
        let root = e.skeleton().unwrap().root_bone;
        // Rest scale 2 in Setup mode.
        let mut t = rest(&e, root);
        t.scale_x = 2.0;
        t.scale_y = 2.0;
        e.set_rest(root, t);
        e.set_mode(EditorMode::Animate);
        e.new_clip();
        e.selection.set_only(root);
        gesture(&mut e, Op::Scale, None, "1.5");
        // Keys hold the factor, not the absolute scale.
        assert_eq!(keys(&e, &TrackTarget::BoneScaleX(root)), vec![(0, 1.5)]);
        assert_eq!(keys(&e, &TrackTarget::BoneScaleY(root)), vec![(0, 1.5)]);
        let f = e.pose_frame();
        assert!((f.local[&root].scale_x - 3.0).abs() < 1e-4);
        // Properties shows the factor, too.
        let p = crate::view::build_view(&e).properties.unwrap();
        assert!(p.relative);
        assert!((p.scale_x - 1.5).abs() < 1e-4);
    }

    #[test]
    fn autokey_rotation_keeps_multiple_turns() {
        let mut e = animating();
        let root = e.skeleton().unwrap().root_bone;
        e.selection.set_only(root);
        gesture(&mut e, Op::Rotate, None, "720");
        let k = keys(&e, &TrackTarget::BoneRotation(root));
        assert_eq!(k.len(), 1);
        assert!((k[0].1 - 4.0 * std::f32::consts::PI).abs() < 1e-3, "{k:?}");
        // A second gesture adds another half turn on top of the keyed spin, not a wrapped angle.
        gesture(&mut e, Op::Rotate, None, "180");
        let k = keys(&e, &TrackTarget::BoneRotation(root));
        assert!((k[0].1 - 5.0 * std::f32::consts::PI).abs() < 1e-3, "{k:?}");
    }

    #[test]
    fn a_keyed_gesture_is_one_undo_step() {
        let mut e = animating();
        let spine = bone(&e, "spine");
        e.selection.set_only(spine);
        let before = e.doc.clone();
        // A drag: several cursor moves, which key X and Y and rotate.
        assert!(e.start_modal(Op::Grab, Vec2::new(400.0, 300.0)));
        for (x, y) in [(410.0, 300.0), (430.0, 280.0), (470.0, 250.0)] {
            e.modal_cursor(Vec2::new(x, y));
        }
        e.confirm_modal();
        let after = e.doc.clone();
        assert_ne!(before, after);
        assert!(!e.history.in_transaction());
        assert!(e.undo());
        assert_eq!(e.doc, before, "one undo reverts the whole gesture");
        assert!(e.redo());
        assert_eq!(e.doc, after);
    }

    #[test]
    fn cancelling_a_keyed_gesture_leaves_no_keys() {
        let mut e = animating();
        let spine = bone(&e, "spine");
        e.selection.set_only(spine);
        let before = e.doc.clone();
        assert!(e.start_modal(Op::Rotate, Vec2::new(400.0, 300.0)));
        e.modal_event(ModalEvent::Char('9'));
        assert_ne!(e.doc, before);
        e.cancel_modal();
        assert_eq!(e.doc, before);
    }

    #[test]
    fn autokey_off_is_temporary_until_insert() {
        let mut e = animating();
        e.anim.auto_key = false;
        let root = e.skeleton().unwrap().root_bone;
        e.selection.set_only(root);
        let before = e.doc.clone();
        let hist = e.history.can_undo();
        gesture(&mut e, Op::Grab, Some(Axis::X), "4");
        assert_eq!(e.doc, before, "nothing is written to the document");
        assert_eq!(e.history.can_undo(), hist);
        assert!((e.pose_frame().local[&root].x - 4.0).abs() < 1e-4);
        assert!(crate::view::build_view(&e).animation.pending);

        // Changing the frame discards the pending pose.
        e.set_frame(3.0);
        assert!(e.anim.temp.is_empty());
        assert!(e.pose_frame().local[&root].x.abs() < 1e-4);

        // Insert keeps it.
        gesture(&mut e, Op::Grab, Some(Axis::X), "4");
        e.insert_keys();
        assert!(e.anim.temp.is_empty());
        assert_eq!(keys(&e, &TrackTarget::BoneX(root)), vec![(750, 4.0)]);
        // Only the edited channel was keyed (the root has no other pending edits).
        assert!(keys(&e, &TrackTarget::BoneY(root)).is_empty());
        assert!(e.undo());
        assert_eq!(e.doc, before);
    }

    #[test]
    fn cancelling_a_pending_gesture_restores_earlier_pending_edits() {
        let mut e = animating();
        e.anim.auto_key = false;
        let root = e.skeleton().unwrap().root_bone;
        e.selection.set_only(root);
        gesture(&mut e, Op::Grab, Some(Axis::X), "4");
        assert!(e.start_modal(Op::Grab, Vec2::new(400.0, 300.0)));
        e.modal_event(ModalEvent::Axis(Axis::X));
        e.modal_event(ModalEvent::Char('9'));
        assert!((e.pose_frame().local[&root].x - 13.0).abs() < 1e-4);
        e.cancel_modal();
        assert!((e.pose_frame().local[&root].x - 4.0).abs() < 1e-4);
    }

    #[test]
    fn insert_and_delete_keys_at_the_playhead() {
        let mut e = animating();
        let head = bone(&e, "head");
        e.selection.set_only(head);
        e.set_frame(5.0);
        let before = e.doc.clone();
        e.insert_keys();
        for t in [
            TrackTarget::BoneX(head),
            TrackTarget::BoneY(head),
            TrackTarget::BoneRotation(head),
            TrackTarget::BoneScaleX(head),
            TrackTarget::BoneScaleY(head),
        ] {
            assert_eq!(keys(&e, &t).len(), 1, "{t:?}");
            assert_eq!(keys(&e, &t)[0].0, 1250);
        }
        // Rest values key as "no change": zero offsets and unit scales.
        assert_eq!(keys(&e, &TrackTarget::BoneRotation(head))[0].1, 0.0);
        assert_eq!(keys(&e, &TrackTarget::BoneScaleX(head))[0].1, 1.0);
        assert!(keys(&e, &TrackTarget::BoneShearX(head)).is_empty());
        let (_, clip) = e.active_clip().unwrap();
        assert_eq!(
            crate::view::build_view(&e).animation.keys,
            vec![5],
            "{:?}",
            clip.tracks.keys().count()
        );

        e.delete_keys();
        let (_, clip) = e.active_clip().unwrap();
        assert!(
            clip.tracks.is_empty(),
            "removing the last key removes the track"
        );
        // Each was one undo step.
        assert!(e.undo());
        assert_eq!(keys(&e, &TrackTarget::BoneX(head)).len(), 1);
        assert!(e.undo());
        assert_eq!(e.doc, before);
        // No selection: nothing to key.
        e.selection.clear();
        e.insert_keys();
        assert_eq!(e.doc, before);
    }

    #[test]
    fn properties_edit_keys_one_channel_relative_to_rest() {
        let mut e = animating();
        let head = bone(&e, "head");
        e.selection.set_only(head);
        e.set_frame(2.0);
        e.begin_edit("Edit pose");
        for v in [0.1, 0.2, 0.3] {
            e.set_pose_channel(head, Channel::Rotation, v);
        }
        e.end_edit();
        assert_eq!(keys(&e, &TrackTarget::BoneRotation(head)), vec![(500, 0.3)]);
        assert!(e.undo());
        assert!(keys(&e, &TrackTarget::BoneRotation(head)).is_empty());
    }

    #[test]
    fn playback_steps_clamps_and_loops() {
        let mut e = animating();
        assert_eq!(e.frame(), 0);
        e.step_frames(1);
        e.step_frames(1);
        assert_eq!(e.frame(), 2);
        e.step_frames(-5);
        assert_eq!(e.frame(), 0, "clamped at the start");
        e.jump_end();
        assert_eq!(e.frame(), 24);
        e.step_frames(1);
        assert_eq!(e.frame(), 24, "clamped at the end");
        e.jump_start();
        assert_eq!(e.frame(), 0);

        // Loop on (the default): half a second at 24 fps is 12 frames, and it wraps.
        e.play();
        assert!(e.anim.playing);
        e.tick(0.5);
        assert_eq!(e.frame(), 12);
        e.tick(0.75);
        assert!(e.anim.playing);
        assert_eq!(e.frame(), 6, "wrapped past the end");
        e.toggle_play();
        assert!(!e.anim.playing);
        assert_eq!(e.anim.time % 250.0, 0.0, "pausing snaps to a frame");

        // Loop off: playback stops on the last frame.
        e.set_clip_looping(false);
        e.jump_start();
        e.play();
        e.tick(0.9);
        assert!(e.anim.playing);
        e.tick(0.9);
        assert!(!e.anim.playing);
        assert_eq!(e.frame(), 24);
        // Playing again from the end restarts.
        e.play();
        assert!(e.anim.playing);
        assert_eq!(e.frame(), 0);
    }

    #[test]
    fn transport_keys_do_nothing_in_setup_mode() {
        let mut e = editor();
        e.toggle_play();
        e.step_frames(1);
        assert!(!e.anim.playing);
        assert_eq!(e.frame(), 0);
        assert_eq!(e.message, "Switch to Animate mode first");
    }

    #[test]
    fn jump_to_next_and_previous_key() {
        let mut e = animating();
        let head = bone(&e, "head");
        e.selection.set_only(head);
        for f in [4.0, 10.0] {
            e.set_frame(f);
            e.insert_keys();
        }
        e.jump_start();
        e.jump_key(1);
        assert_eq!(e.frame(), 4);
        e.jump_key(1);
        assert_eq!(e.frame(), 10);
        e.jump_key(-1);
        assert_eq!(e.frame(), 4);
    }

    #[test]
    fn clip_length_rename_delete_and_select() {
        let mut e = animating();
        let first = e.active_clip_id().unwrap();
        e.rename_clip("Walk");
        assert_eq!(e.active_clip().unwrap().1.name, "Walk");
        e.set_clip_length(48);
        assert_eq!(e.end_frame(), 48);
        assert!(e.undo());
        assert_eq!(e.end_frame(), 24);
        let second = e.new_clip().unwrap();
        assert_eq!(e.active_clip_id(), Some(second));
        e.select_clip(first);
        assert_eq!(e.active_clip_id(), Some(first));
        e.delete_clip();
        assert_ne!(e.active_clip_id(), Some(first));
        // Undo brings it back.
        assert!(e.undo());
        assert!(e.clip_list().iter().any(|(id, _)| *id == first));
    }

    fn setup_leg_ik(e: &mut Editor) -> (BoneId, BoneId, BoneId, ConstraintId) {
        let (thigh, shin, foot) = (bone(e, "thigh_l"), bone(e, "shin_l"), bone(e, "foot_l"));
        e.selection.clear();
        for b in [thigh, shin, foot] {
            e.selection.toggle(b);
        }
        let id = e.add_ik_from_selection().expect("ik added");
        (thigh, shin, foot, id)
    }

    #[test]
    fn add_ik_needs_two_chained_bones_and_a_target() {
        let mut e = editor();
        let (thigh, shin, foot, id) = setup_leg_ik(&mut e);
        let sk = e.skeleton().unwrap();
        let Constraint::TwoBoneIk {
            parent_bone,
            child_bone,
            target_bone,
            mix,
            ..
        } = &sk.constraints[&id]
        else {
            panic!("expected a two-bone IK");
        };
        assert_eq!(
            (*parent_bone, *child_bone, *target_bone),
            (thigh, shin, foot)
        );
        assert_eq!(*mix, 1.0);
        assert!(e.undo());
        assert!(e.skeleton().unwrap().constraints.is_empty());

        // Two bones only, or three unrelated ones, is refused.
        e.selection.set_only(thigh);
        e.selection.toggle(shin);
        assert!(e.add_ik_from_selection().is_none());
        e.selection.set_only(bone(&e, "head"));
        e.selection.toggle(thigh);
        e.selection.toggle(foot);
        assert!(e.add_ik_from_selection().is_none());
        assert!(e.skeleton().unwrap().constraints.is_empty());
    }

    #[test]
    fn ik_target_drag_solves_live_and_bend_flips_the_knee() {
        let mut e = editor();
        let (_, shin, foot, id) = setup_leg_ik(&mut e);
        let fk_knee = e.pose_frame().world[&shin].affine.translation;
        e.set_mode(EditorMode::Animate);
        e.new_clip();
        let rest_foot = e.pose_frame().world[&shin].affine.translation;
        // Drag the foot target; the shin must follow although it has no keys.
        e.selection.set_only(foot);
        gesture(&mut e, Op::Grab, Some(Axis::X), "-12");
        let moved = e.pose_frame().world[&shin].affine.translation;
        assert!(
            (moved - rest_foot).length() > 1.0,
            "the knee moved: {moved:?} vs {rest_foot:?}"
        );
        assert!(keys(&e, &TrackTarget::BoneRotation(shin)).is_empty());
        // The foot reaches the target (the chain is long enough).
        let sk = e.skeleton().unwrap();
        let f = e.pose_frame();
        let (_, tail) = bone_segment(sk, &f.world[&shin], shin).unwrap();
        let tgt = f.world[&foot].affine.translation;
        assert!(
            (tail - Vec2::new(tgt.x, tgt.y)).length() < 0.5,
            "{tail:?} {tgt:?}"
        );

        let knee_positive = e.pose_frame().world[&shin].affine.translation;
        e.set_ik_bend(id, false);
        let knee_negative = e.pose_frame().world[&shin].affine.translation;
        assert!((knee_positive - knee_negative).length() > 1.0);
        // Mix 0 turns IK off.
        e.set_ik_mix(id, 0.0);
        let off = e.pose_frame().world[&shin].affine.translation;
        assert!((off - fk_knee).length() < 1e-3, "{off:?} {fk_knee:?}");
    }

    #[test]
    fn bake_ik_keys_rotations_that_reproduce_the_ik_pose() {
        let mut e = editor();
        let (thigh, shin, foot, id) = setup_leg_ik(&mut e);
        e.set_mode(EditorMode::Animate);
        e.new_clip();
        // Animate the target with two keys.
        e.set_frame(0.0);
        e.set_pose_channel(foot, Channel::Y, 0.0);
        e.set_frame(24.0);
        e.set_pose_channel(foot, Channel::Y, 14.0);
        e.set_pose_channel(foot, Channel::X, 8.0);
        let ik_pose = |e: &mut Editor, f: f64| {
            e.set_frame(f);
            let sk = e.skeleton().unwrap();
            let fr = e.pose_frame();
            let (_, t) = bone_segment(sk, &fr.world[&shin], shin).unwrap();
            let (_, tt) = bone_segment(sk, &fr.world[&thigh], thigh).unwrap();
            (t, tt)
        };
        let want: Vec<_> = [0.0, 6.0, 12.0, 24.0]
            .iter()
            .map(|f| ik_pose(&mut e, *f))
            .collect();
        // Not baked: no rotation keys on the chain.
        assert!(keys(&e, &TrackTarget::BoneRotation(thigh)).is_empty());

        let before = e.doc.clone();
        let n = e.bake_ik();
        assert_eq!(n, 2 * 25);
        for b in [thigh, shin] {
            let k = keys(&e, &TrackTarget::BoneRotation(b));
            assert_eq!(k.len(), 25);
            assert_eq!(k[0].0, 0);
            assert_eq!(k[24].0, 24 * 250);
        }
        // Baking is one undo step.
        assert!(e.undo());
        assert_eq!(e.doc, before);
        assert!(e.redo());

        // With IK off the baked keys give the same pose.
        e.set_ik_mix(id, 0.0);
        let got: Vec<_> = [0.0, 6.0, 12.0, 24.0]
            .iter()
            .map(|f| ik_pose(&mut e, *f))
            .collect();
        for (w, g) in want.iter().zip(&got) {
            assert!((w.0 - g.0).length() < 1e-2, "{w:?} vs {g:?}");
            assert!((w.1 - g.1).length() < 1e-2, "{w:?} vs {g:?}");
        }
    }

    fn add_stretch_fabrik(e: &mut Editor, stretch: bool) -> (BoneId, BoneId, ConstraintId) {
        let (thigh, shin, head) = (bone(e, "thigh_l"), bone(e, "shin_l"), bone(e, "head"));
        let id = ConstraintId::from_u64(9_000_001);
        let skeleton = e.skeleton;
        e.run_cmd(Command::AddConstraint {
            skeleton,
            id,
            constraint: Constraint::Fabrik {
                name: "f".into(),
                chain: vec![thigh, shin],
                target_bone: head,
                iterations: 16,
                tolerance: 0.01,
                mix: 1.0,
                stretch,
            },
        });
        assert!(e.skeleton().unwrap().constraints.contains_key(&id));
        (thigh, shin, id)
    }

    #[test]
    fn ik_mix_and_bend_ignore_other_constraint_kinds() {
        let mut e = editor();
        let (_, _, id) = add_stretch_fabrik(&mut e, false);
        let before = e.doc.clone();
        let hist = e.history.can_undo();
        e.set_ik_mix(id, 0.5);
        e.set_ik_bend(id, false);
        assert_eq!(e.doc, before);
        assert_eq!(e.history.can_undo(), hist);
        assert!(e.undo(), "the only undo step is the constraint add");
        assert!(e.skeleton().unwrap().constraints.is_empty());
    }

    #[test]
    fn bake_ik_also_bakes_fabrik_stretch_scale() {
        let mut e = editor();
        let (thigh, shin, _) = add_stretch_fabrik(&mut e, true);
        e.set_mode(EditorMode::Animate);
        e.new_clip();
        let n = e.bake_ik();
        let rots = keys(&e, &TrackTarget::BoneRotation(shin)).len();
        assert!(rots > 0);
        assert_eq!(n, 4 * rots, "rotation and scale keys of both chain bones");
        for b in [thigh, shin] {
            assert_eq!(keys(&e, &TrackTarget::BoneScaleX(b)).len(), rots);
        }
    }

    #[test]
    fn bake_ik_without_constraints_does_nothing() {
        let mut e = animating();
        let before = e.doc.clone();
        assert_eq!(e.bake_ik(), 0);
        assert_eq!(e.doc, before);
    }

    #[test]
    fn flip_mirrors_the_whole_skeleton() {
        let mut e = editor();
        let head = bone(&e, "head");
        let x0 = e.pose_frame().world[&head].affine.translation.x;
        let flipped0 = e.pose_frame().world[&head].flipped;
        e.set_flip(true, false);
        let f = e.pose_frame();
        assert!((f.world[&head].affine.translation.x + x0).abs() < 1e-4 || x0.abs() < 1e-4);
        assert_ne!(f.world[&head].flipped, flipped0);
        let v = crate::view::build_view(&e);
        assert_eq!(v.flip, [true, false]);
        // Sprite matrices flip too.
        assert!(
            v.sprites
                .iter()
                .all(|s| s.matrix[0] * s.matrix[3] - s.matrix[1] * s.matrix[2] < 0.0)
        );
        // Editing under flip still moves the bone where the cursor goes.
        e.selection.set_only(bone(&e, "arm_l"));
        let before = e.pose_frame().world[&bone(&e, "arm_l")].affine.translation;
        gesture(&mut e, Op::Grab, Some(Axis::X), "10");
        let after = e.pose_frame().world[&bone(&e, "arm_l")].affine.translation;
        assert!(
            (after.x - before.x - 10.0).abs() < 1e-3,
            "{before:?} {after:?}"
        );
    }

    #[test]
    fn sprites_follow_draw_order_and_the_evaluated_pose() {
        let mut e = editor();
        let sk = e.skeleton().unwrap();
        let order: Vec<String> = sk
            .flatten_layers()
            .iter()
            .map(|(s, _)| sk.slots[s].name.clone())
            .collect();
        let v = crate::view::build_view(&e);
        assert_eq!(v.sprites.len(), 11);
        let slot_names: Vec<String> = v
            .sprites
            .iter()
            .map(|s| {
                let sk = e.skeleton().unwrap();
                sk.slots
                    .iter()
                    .find(|(id, _)| id.to_string() == s.slot)
                    .map(|(_, s)| s.name.clone())
                    .unwrap()
            })
            .collect();
        assert_eq!(slot_names, order, "draw order");
        // Every sprite has real pixels and a sane quad.
        for s in &v.sprites {
            assert!(s.rect[2] > s.rect[0] && s.rect[3] > s.rect[1]);
            assert_eq!(s.uv, [0.0, 0.0, 1.0, 1.0]);
            assert_eq!(s.opacity, 1.0);
        }
        // The head sprite moves with the animated pose.
        let head_slot = e
            .skeleton()
            .unwrap()
            .slots
            .iter()
            .find(|(_, s)| s.name == "head")
            .map(|(id, _)| id.to_string())
            .unwrap();
        let at = |e: &Editor| {
            crate::view::build_view(e)
                .sprites
                .into_iter()
                .find(|s| s.slot == head_slot)
                .unwrap()
                .matrix
        };
        let setup = at(&e);
        e.set_mode(EditorMode::Animate);
        e.set_frame(12.0); // the Idle clip bobs the spine up 2.5 here
        let anim = at(&e);
        assert!(anim != setup);
        // Group and slot alpha multiply into opacity.
        let sk = e.skeleton().unwrap();
        let group = *sk.layer_groups.keys().next().unwrap();
        let name = sk.layer_groups[&group].name.clone();
        let skeleton = e.skeleton;
        e.history
            .execute(
                &mut e.doc,
                Command::SetLayerGroup {
                    skeleton,
                    group,
                    name,
                    opacity: 0.5,
                },
            )
            .unwrap();
        assert!(
            crate::view::build_view(&e)
                .sprites
                .iter()
                .all(|s| s.opacity == 0.5)
        );
    }

    #[test]
    fn saving_writes_the_generated_images_and_reopening_serves_them() {
        let mut e = editor();
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("proj");
        std::fs::create_dir_all(&target).unwrap();
        e.save_to(&target).unwrap();
        let first_asset = *e.doc.assets.keys().next().unwrap();
        let rel = e.doc.assets[&first_asset].path.clone();
        assert!(target.join(&rel).is_file());
        let opened = Editor::open(&target).unwrap();
        assert!(opened.images.is_empty());
        assert!(
            !opened.message.contains("issue"),
            "clean load: {}",
            opened.message
        );
        let v = crate::view::build_view(&opened);
        assert_eq!(v.sprites.len(), 11, "sprites load from the project folder");
        let png = opened
            .images
            .png(&opened.doc, opened.path.as_deref(), first_asset)
            .unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
    }

    fn bez(t: i64, v: f32, kind: petunia_core::clip::HandleKind) -> Keyframe<f32> {
        let mut k = Keyframe::linear(Ticks(t), v);
        k.interp = petunia_core::clip::Interp::Bezier;
        k.in_handle.kind = kind;
        k.out_handle.kind = kind;
        k
    }

    fn scalar_keys(e: &Editor, clip: ClipId, target: &TrackTarget) -> Vec<Keyframe<f32>> {
        let Some(Track::Scalar(ks)) = e.doc.clips[&clip].tracks.get(target) else {
            panic!("track")
        };
        ks.clone()
    }

    #[test]
    fn deleting_half_of_a_long_auto_track_is_fast_and_consistent() {
        use petunia_core::clip::{HandleKind, KeyValue};
        let mut e = animating();
        let b = bone(&e, "head");
        let clip = e.active_clip_id().unwrap();
        let target = TrackTarget::BoneRotation(b);
        let sets: Vec<Command> = (0..2000)
            .map(|i| Command::SetKeyframe {
                clip,
                target: target.clone(),
                key: KeyValue::Scalar(bez(i * 10, ((i * 7) % 13) as f32, HandleKind::Auto)),
            })
            .collect();
        assert!(e.run_transaction("keys", sets));
        let removes: Vec<Command> = (0..1000)
            .map(|i| Command::RemoveKeyframe {
                clip,
                target: target.clone(),
                time: Ticks(i * 20 + 10),
            })
            .collect();
        let start = std::time::Instant::now();
        assert!(e.run_transaction("delete", removes));
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "{:?}",
            start.elapsed()
        );
        let ks = scalar_keys(&e, clip, &target);
        assert_eq!(ks.len(), 1000);
        let mut again = ks.clone();
        crate::graph::auto_handles(&mut again);
        assert_eq!(again, ks, "every auto handle matches its neighbours");
    }

    #[test]
    fn inserting_between_free_handle_keys_leaves_their_handles_alone() {
        use petunia_core::clip::{Handle, HandleKind, KeyValue};
        let mut e = animating();
        let b = bone(&e, "head");
        let clip = e.active_clip_id().unwrap();
        let target = TrackTarget::BoneRotation(b);
        let free = |t: i64, v: f32| {
            let mut k = bez(t, v, HandleKind::Free);
            // Deliberately longer than the segment: the evaluator clamps at runtime.
            k.out_handle = Handle {
                dt: 5000.0,
                dv: 3.0,
                kind: HandleKind::Free,
            };
            k.in_handle = Handle {
                dt: -4000.0,
                dv: -2.0,
                kind: HandleKind::Free,
            };
            k
        };
        for k in [free(0, 0.0), free(1000, 1.0)] {
            e.run_cmd(Command::SetKeyframe {
                clip,
                target: target.clone(),
                key: KeyValue::Scalar(k),
            });
        }
        let before = scalar_keys(&e, clip, &target);
        e.run_cmd(Command::SetKeyframe {
            clip,
            target: target.clone(),
            key: KeyValue::Scalar(bez(500, 5.0, HandleKind::Auto)),
        });
        let after = scalar_keys(&e, clip, &target);
        assert_eq!(after.len(), 3);
        assert_eq!(after[0], before[0]);
        assert_eq!(after[2], before[1]);
        // An Auto key on both sides of the insertion is refreshed.
        let mut e = animating();
        let b = bone(&e, "head");
        let clip = e.active_clip_id().unwrap();
        let target = TrackTarget::BoneRotation(b);
        for (t, v) in [(0, 0.0), (1000, 1.0)] {
            e.run_cmd(Command::SetKeyframe {
                clip,
                target: target.clone(),
                key: KeyValue::Scalar(bez(t, v, HandleKind::Auto)),
            });
        }
        e.run_cmd(Command::SetKeyframe {
            clip,
            target: target.clone(),
            key: KeyValue::Scalar(bez(500, 5.0, HandleKind::Auto)),
        });
        let ks = scalar_keys(&e, clip, &target);
        let mut again = ks.clone();
        crate::graph::auto_handles(&mut again);
        assert_eq!(again, ks);
        assert!((ks[0].out_handle.dt - 500.0 / 3.0).abs() < 1e-3);
        assert!((ks[2].in_handle.dt + 500.0 / 3.0).abs() < 1e-3);
    }

    #[test]
    fn auto_key_slider_drag_is_one_step_with_bounded_transaction() {
        use petunia_core::clip::{HandleKind, KeyValue};
        let mut e = animating();
        let b = bone(&e, "head");
        let clip = e.active_clip_id().unwrap();
        let target = TrackTarget::BoneRotation(b);
        for (t, v) in [(0, 0.0), (1000, 1.0), (2000, 0.0)] {
            e.run_cmd(Command::SetKeyframe {
                clip,
                target: target.clone(),
                key: KeyValue::Scalar(bez(t, v, HandleKind::Auto)),
            });
        }
        let before = e.doc.clone();
        let steps = e.history.undo_len();
        e.begin_edit("Drag");
        let mut max_len = 0;
        for i in 0..50 {
            let ok = e.run_transaction(
                "Edit",
                vec![Command::SetKeyframe {
                    clip,
                    target: target.clone(),
                    key: KeyValue::Scalar(bez(1000, 1.0 + i as f32 * 0.1, HandleKind::Auto)),
                }],
            );
            assert!(ok);
            assert!(e.history.in_transaction(), "outer transaction still open");
            max_len = max_len.max(e.history.transaction_len());
        }
        assert!(max_len <= 2, "{max_len}");
        // A failing command inside the drag rolls back only itself.
        let len = e.history.transaction_len();
        let ok = e.run_transaction(
            "Edit",
            vec![
                Command::SetKeyframe {
                    clip,
                    target: target.clone(),
                    key: KeyValue::Scalar(bez(1500, 9.0, HandleKind::Auto)),
                },
                Command::RemoveKeyframe {
                    clip,
                    target: target.clone(),
                    time: Ticks(777),
                },
            ],
        );
        assert!(!ok);
        assert!(e.history.in_transaction());
        assert_eq!(e.history.transaction_len(), len);
        assert_eq!(scalar_keys(&e, clip, &target).len(), 3);
        e.end_edit();
        assert!(!e.history.in_transaction());
        assert_eq!(e.history.undo_len(), steps + 1);
        let ks = scalar_keys(&e, clip, &target);
        let mut again = ks.clone();
        crate::graph::auto_handles(&mut again);
        assert_eq!(again, ks, "handles refreshed once at the end");
        assert!(e.undo());
        assert_eq!(e.doc, before);
    }
}
