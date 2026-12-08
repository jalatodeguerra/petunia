//! Engine-independent playback: loading (JSON v1/v2 or binary), skins, mix tracks with bone
//! masks, time stepping, events, hitboxes and hot reload. Everything here is tested without a
//! Godot binary; `node.rs` only forwards to it.

use glam::Vec2;
use petunia_core::eval::{
    ClipSample, InstanceState, PoseBuffer, SampleMode, evaluate, hitbox_world, reset, seek,
};
use petunia_core::runtime::{CompiledAttachmentKind, CompiledClip, CompiledRig};
use petunia_core::runtime_format::v2::IdTable;
use petunia_core::runtime_format::{Loaded, bin, load_file_json};
use petunia_core::time::TICKS_PER_SECOND;

use crate::atlas::Atlas;
use crate::convert::to_godot_2d_point;

/// Mix tracks a player supports. Track 0 is the one `play` uses.
pub const MAX_TRACKS: usize = 8;

/// An animation event fired while stepping.
#[derive(Clone, PartialEq, Debug)]
pub struct AnimEvent {
    pub name: String,
    pub int: i32,
    pub float: f32,
    pub string: String,
}

/// What one [`Player::advance`] call produced.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct StepOutcome {
    pub events: Vec<AnimEvent>,
    /// Name of the clip on track 0 if it is non-looping and reached its end during this step.
    pub finished: Option<String>,
    /// `(track, clip name)` of every non-looping track that reached its end during this step.
    pub track_finished: Vec<(usize, String)>,
}

/// One animation layer: a clip sampled at its own playhead with a weight and an optional mask.
#[derive(Clone, PartialEq, Debug)]
struct Track {
    clip: usize,
    /// Unwrapped playhead in seconds.
    time: f64,
    weight: f32,
    mask: Option<u16>,
    additive: bool,
    /// Next evaluate is the first after this track started: tells event tracking the direction.
    fresh: bool,
    /// A non-looping track that reached its end: keeps its last pose, no longer advances.
    done: bool,
}

/// One `ClipSample` per active track, in track order, with the playhead `time` picks.
fn build_samples<'a>(
    clips: &'a [CompiledClip],
    tracks: &[Option<Track>],
    time: impl Fn(&Track) -> f64,
) -> Vec<ClipSample<'a>> {
    tracks
        .iter()
        .flatten()
        .map(|t| {
            let mut s = ClipSample::new(&clips[t.clip], time(t));
            s.weight = t.weight;
            s.mask = t.mask;
            if t.additive {
                s.mode = SampleMode::Additive;
            }
            s
        })
        .collect()
}

/// What a reload kept and dropped (see [`Player::reload`]).
#[derive(Clone, PartialEq, Debug, Default)]
pub struct ReloadReport {
    /// Old bone index to new bone index (`None` = the bone is gone). Empty if either file has no
    /// bone ids and the names did not help either.
    pub bones: Vec<Option<u16>>,
    /// Tracks that were dropped because their clip no longer exists.
    pub dropped_tracks: Vec<usize>,
    /// Skin layers that were dropped because the skin no longer exists.
    pub dropped_skins: Vec<String>,
    /// Masks that no longer exist: their tracks now run unmasked.
    pub dropped_masks: Vec<String>,
    /// True if the stable IDs (not names) were used for matching.
    pub by_id: bool,
}

pub struct Player {
    /// The rig as shown: the file's rig with the selected skins applied.
    pub rig: CompiledRig,
    pub clips: Vec<CompiledClip>,
    pub atlas: Atlas,
    pub pose: PoseBuffer,
    /// Hot-reload IDs of the loaded file, if it had them.
    pub ids: Option<IdTable>,
    base_rig: CompiledRig,
    skin_layers: Vec<u16>,
    state: InstanceState,
    tracks: Vec<Option<Track>>,
    /// Scale applied to the playback speed; negative plays backwards.
    pub speed: f64,
    /// `Some` overrides every clip's own looping flag (the node's single switch).
    looping_override: Option<bool>,
    own_looping: Vec<bool>,
    flip: (bool, bool),
    playing: bool,
}

impl Player {
    /// Load a JSON (v1 or v2) runtime file.
    pub fn from_json(text: &str) -> Result<Player, String> {
        Self::from_loaded(load_file_json(text).map_err(|e| e.to_string())?)
    }

    /// Load a runtime file: the binary encoding if it starts with its magic bytes, else JSON.
    pub fn from_bytes(bytes: &[u8]) -> Result<Player, String> {
        if bin::is_binary(bytes) {
            Self::from_loaded(bin::load_bin(bytes).map_err(|e| e.to_string())?)
        } else {
            let text = std::str::from_utf8(bytes).map_err(|_| "not a runtime file".to_string())?;
            Self::from_json(text)
        }
    }

    fn from_loaded(l: Loaded) -> Result<Player, String> {
        let Loaded {
            rig,
            clips,
            atlas,
            ids,
            bone_ids,
            ..
        } = l;
        let atlas = Atlas::from_v1(&atlas)?;
        // Skins are selected by name, so a name must mean one skin.
        let mut seen = std::collections::BTreeSet::from([rig.default_skin.as_str()]);
        if let Some(s) = rig.skins.iter().find(|s| !seen.insert(s.name.as_str())) {
            return Err(format!("duplicate skin name '{}'", s.name));
        }
        let ids = ids.or_else(|| {
            bone_ids.map(|bones| IdTable {
                bones,
                ..IdTable::default()
            })
        });
        let pose = PoseBuffer::new(&rig);
        let own_looping = clips.iter().map(|c| c.looping).collect();
        let mut p = Player {
            base_rig: rig.clone(),
            rig,
            clips,
            atlas,
            pose,
            ids,
            skin_layers: Vec::new(),
            state: InstanceState::new(MAX_TRACKS),
            tracks: vec![None; MAX_TRACKS],
            speed: 1.0,
            looping_override: None,
            own_looping,
            flip: (false, false),
            playing: false,
        };
        p.stop();
        Ok(p)
    }

    // ---------------------------------------------------------------- queries

    pub fn animation_names(&self) -> Vec<String> {
        self.clips.iter().map(|c| c.name.clone()).collect()
    }

    pub fn clip_index(&self, name: &str) -> Option<usize> {
        self.clips.iter().position(|c| c.name == name)
    }

    /// Clip playing on track 0.
    pub fn current_animation(&self) -> Option<&str> {
        self.track_animation(0)
    }

    pub fn track_animation(&self, track: usize) -> Option<&str> {
        self.tracks
            .get(track)
            .and_then(|t| t.as_ref())
            .map(|t| self.clips[t.clip].name.as_str())
    }

    /// True while any track is still advancing.
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// Playhead of track 0 in seconds.
    pub fn time(&self) -> f64 {
        self.track_time(0)
    }

    pub fn track_time(&self, track: usize) -> f64 {
        self.tracks
            .get(track)
            .and_then(|t| t.as_ref())
            .map_or(0.0, |t| t.time)
    }

    /// Duration of the clip on track 0 in seconds.
    pub fn duration(&self) -> f64 {
        self.tracks
            .first()
            .and_then(|t| t.as_ref())
            .map_or(0.0, |t| self.clip_seconds(t.clip))
    }

    fn clip_seconds(&self, clip: usize) -> f64 {
        self.clips[clip].duration.0 as f64 / TICKS_PER_SECOND as f64
    }

    pub fn mask_names(&self) -> Vec<String> {
        self.rig.masks.iter().map(|m| m.name.clone()).collect()
    }

    /// Names of the skins that can be selected, the default skin first.
    pub fn skin_names(&self) -> Vec<String> {
        std::iter::once(self.base_rig.default_skin.clone())
            .chain(self.base_rig.skins.iter().map(|s| s.name.clone()))
            .collect()
    }

    /// The selected skin layers by name (empty = the default skin alone).
    pub fn active_skins(&self) -> Vec<String> {
        self.skin_layers
            .iter()
            .map(|l| self.base_rig.skins[*l as usize].name.clone())
            .collect()
    }

    // ---------------------------------------------------------------- settings

    /// Looping overrides every clip's own flag, so the node property is the single switch.
    pub fn set_looping(&mut self, looping: bool) {
        self.looping_override = Some(looping);
        self.apply_looping();
    }

    /// Go back to each clip's own looping flag (what the file says).
    pub fn use_clip_looping(&mut self) {
        self.looping_override = None;
        self.apply_looping();
    }

    fn apply_looping(&mut self) {
        for (c, own) in self.clips.iter_mut().zip(&self.own_looping) {
            c.looping = self.looping_override.unwrap_or(*own);
        }
    }

    pub fn set_flip(&mut self, h: bool, v: bool) {
        self.flip = (h, v);
        self.state.skeleton_scale =
            Vec2::new(if h { -1.0 } else { 1.0 }, if v { -1.0 } else { 1.0 });
        self.refresh();
    }

    /// Select one skin by name: the default skin's name, or `""`, selects the default.
    pub fn set_skin(&mut self, name: &str) -> bool {
        if name.is_empty() || name == self.base_rig.default_skin {
            return self.set_skins(&[]);
        }
        self.set_skins(&[name])
    }

    /// Layer skins over the default one, later names winning where both replace an attachment.
    /// Returns false (and changes nothing) if a name is unknown.
    pub fn set_skins(&mut self, names: &[&str]) -> bool {
        let mut layers = Vec::with_capacity(names.len());
        for n in names {
            if *n == self.base_rig.default_skin {
                continue;
            }
            match self.base_rig.skin_index(n) {
                Some(i) => layers.push(i),
                None => return false,
            }
        }
        self.apply_skin_layers(layers);
        true
    }

    fn apply_skin_layers(&mut self, layers: Vec<u16>) {
        self.rig = self.base_rig.with_skins(&layers);
        self.skin_layers = layers;
        // Deform buffers are sized for the active meshes.
        self.pose = PoseBuffer::new(&self.rig);
        self.refresh();
    }

    // ---------------------------------------------------------------- playback

    fn clip_loops(&self, clip: usize) -> bool {
        self.clips[clip].looping
    }

    /// Start `name` from the beginning on track 0, replacing it. Negative `speed` plays
    /// backwards from the end.
    pub fn play(&mut self, name: &str) -> bool {
        self.play_track(0, name, None, 1.0, false).is_ok()
    }

    /// Start `name` on a mix track. `mask` names a bone mask (the track then only drives the
    /// bones, slots and constraints it covers), `weight` is `0..=1`, and `additive` adds the
    /// clip's offsets on top of what the tracks below it produce.
    pub fn play_track(
        &mut self,
        track: usize,
        name: &str,
        mask: Option<&str>,
        weight: f32,
        additive: bool,
    ) -> Result<(), String> {
        if track >= MAX_TRACKS {
            return Err(format!("track {track} is out of range (0..{MAX_TRACKS})"));
        }
        let clip = self
            .clip_index(name)
            .ok_or_else(|| format!("no animation named '{name}'"))?;
        let mask = match mask.filter(|m| !m.is_empty()) {
            Some(m) => Some(
                self.rig
                    .mask_index(m)
                    .ok_or_else(|| format!("no bone mask named '{m}'"))?,
            ),
            None => None,
        };
        let time = if self.speed < 0.0 {
            self.clip_seconds(clip)
        } else {
            0.0
        };
        self.tracks[track] = Some(Track {
            clip,
            time,
            weight: weight.clamp(0.0, 1.0),
            mask,
            additive,
            fresh: true,
            done: false,
        });
        self.playing = true;
        self.resync_events();
        self.refresh();
        Ok(())
    }

    /// Remove a mix track (track 0 included).
    pub fn clear_track(&mut self, track: usize) {
        if let Some(t) = self.tracks.get_mut(track) {
            *t = None;
        }
        self.playing = self.tracks.iter().flatten().any(|t| !t.done);
        self.resync_events();
        self.refresh();
    }

    pub fn set_track_weight(&mut self, track: usize, weight: f32) -> bool {
        match self.tracks.get_mut(track).and_then(|t| t.as_mut()) {
            Some(t) => {
                t.weight = weight.clamp(0.0, 1.0);
                self.refresh();
                true
            }
            None => false,
        }
    }

    /// Stop advancing but keep the current pose.
    pub fn pause(&mut self) {
        self.playing = false;
    }

    /// Continue after [`Player::pause`].
    pub fn resume(&mut self) {
        self.playing = self.tracks.iter().flatten().any(|t| !t.done);
    }

    /// Stop every track and return to the setup pose.
    pub fn stop(&mut self) {
        self.tracks.iter_mut().for_each(|t| *t = None);
        self.playing = false;
        reset(&mut self.state, &mut self.pose, &self.rig);
    }

    /// Event tracking per sample index: restart it where the tracks that keep playing are.
    fn resync_events(&mut self) {
        self.state.clear_prev();
        let times: Vec<(bool, f64)> = self
            .tracks
            .iter()
            .flatten()
            .map(|t| (t.fresh, t.time))
            .collect();
        for (i, (fresh, time)) in times.into_iter().enumerate() {
            if !fresh {
                self.state.set_prev_ticks(i, time * TICKS_PER_SECOND as f64);
            }
        }
    }

    /// Jump every track to `seconds` (wrapped if the clip loops, clamped otherwise). Fires no
    /// events.
    pub fn seek(&mut self, seconds: f64) {
        for i in 0..self.tracks.len() {
            let Some(t) = self.tracks[i].as_ref() else {
                continue;
            };
            let d = self.clip_seconds(t.clip);
            let time = if self.clip_loops(t.clip) && d > 0.0 {
                seconds.rem_euclid(d)
            } else {
                seconds.clamp(0.0, d)
            };
            if let Some(t) = self.tracks[i].as_mut() {
                t.time = time;
                t.fresh = false;
                t.done = false;
            }
        }
        self.resync_events();
        self.pose_at_current_times();
    }

    fn pose_at_current_times(&mut self) {
        let active: Vec<usize> = (0..self.tracks.len())
            .filter(|i| self.tracks[*i].is_some())
            .collect();
        if active.is_empty() {
            reset(&mut self.state, &mut self.pose, &self.rig);
            return;
        }
        let samples = build_samples(&self.clips, &self.tracks, |t| t.time);
        // `seek` poses every sample at one time; the tracks have their own, so evaluate the
        // pose at each one's time with the shared pipeline instead.
        let first = samples[0].time;
        let uniform = samples.iter().all(|s| s.time == first);
        if uniform {
            seek(&self.rig, &samples, &mut self.pose, &mut self.state, first);
        } else {
            // Different playheads: evaluate (no events were pending: prev = time).
            let mut st = self.state.clone();
            for (i, s) in samples.iter().enumerate() {
                st.set_prev_ticks(i, s.time * TICKS_PER_SECOND as f64);
            }
            evaluate(&self.rig, &samples, &mut self.pose, &mut st, 0.0);
            self.pose.events.clear();
        }
    }

    /// Re-pose at the current times without firing events (after a flip or skin change, say).
    fn refresh(&mut self) {
        let any = self.tracks.iter().any(|t| t.is_some());
        if !any {
            reset(&mut self.state, &mut self.pose, &self.rig);
            return;
        }
        // A track that has not started yet poses at its start without consuming its tick-0
        // events: evaluate with a throwaway state.
        let samples = build_samples(&self.clips, &self.tracks, |t| t.time);
        let mut st = self.state.clone();
        st.clear_prev();
        for (i, s) in samples.iter().enumerate() {
            st.set_prev_ticks(i, s.time * TICKS_PER_SECOND as f64);
        }
        evaluate(&self.rig, &samples, &mut self.pose, &mut st, 0.0);
        self.pose.events.clear();
    }

    /// Advance `dt` real seconds (scaled by `speed`) and re-evaluate.
    pub fn advance(&mut self, dt: f64) -> StepOutcome {
        let mut out = StepOutcome::default();
        if !self.playing {
            return out;
        }
        let speed = self.speed;
        let mut finished: Vec<usize> = Vec::new();
        let mut reverse_first: Vec<bool> = Vec::new();
        for i in 0..self.tracks.len() {
            let Some(t) = self.tracks[i].as_ref() else {
                continue;
            };
            reverse_first.push(t.fresh && speed < 0.0);
            if t.done {
                continue;
            }
            let d = self.clip_seconds(t.clip);
            let loops = self.clip_loops(t.clip);
            let mut time = if t.fresh { t.time } else { t.time + dt * speed };
            if !loops {
                if time >= d && speed >= 0.0 {
                    time = d;
                    finished.push(i);
                } else if time <= 0.0 && speed < 0.0 {
                    time = 0.0;
                    finished.push(i);
                }
            }
            if let Some(t) = self.tracks[i].as_mut() {
                t.time = time;
            }
        }
        let active: Vec<usize> = (0..self.tracks.len())
            .filter(|i| self.tracks[*i].is_some())
            .collect();
        let mut samples = build_samples(&self.clips, &self.tracks, |t| t.time);
        for (s, rev) in samples.iter_mut().zip(&reverse_first) {
            s.reverse = *rev;
        }
        evaluate(&self.rig, &samples, &mut self.pose, &mut self.state, dt);
        for ev in &self.pose.events {
            let Some(track) = active
                .get(ev.sample as usize)
                .and_then(|i| self.tracks[*i].as_ref())
            else {
                continue;
            };
            if let Some(e) = self.clips[track.clip].events.get(ev.event as usize) {
                out.events.push(AnimEvent {
                    name: e.name.clone(),
                    int: e.int,
                    float: f32::from_bits(e.float_bits),
                    string: e.string.clone(),
                });
            }
        }
        for t in self.tracks.iter_mut().flatten() {
            t.fresh = false;
        }
        for i in finished {
            if let Some(t) = self.tracks[i].as_mut() {
                t.done = true;
            }
            let name = self.clips[self.tracks[i].as_ref().map_or(0, |t| t.clip)]
                .name
                .clone();
            if i == 0 {
                out.finished = Some(name.clone());
            }
            out.track_finished.push((i, name));
        }
        self.playing = self.tracks.iter().flatten().any(|t| !t.done);
        out
    }

    // ---------------------------------------------------------------- hitboxes

    /// Names of the rig's hitbox attachments (for the selected skins).
    pub fn hitbox_names(&self) -> Vec<String> {
        self.rig
            .attachments
            .iter()
            .filter_map(|a| match &a.kind {
                CompiledAttachmentKind::Hitbox { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect()
    }

    /// The polygon of the first hitbox called `name` in the current pose, in this node's local
    /// space with Godot axes (Y down). Not tied to the slot's active attachment: a hitbox is a
    /// gameplay shape that follows its slot's bone whether or not it is the visible attachment.
    pub fn hitbox(&self, name: &str) -> Option<Vec<[f32; 2]>> {
        self.hitbox_in("", name)
    }

    /// Like [`Player::hitbox`], but only among the hitboxes of the slot called `slot` (empty =
    /// any slot). Two slots can each have a hitbox with the same name.
    pub fn hitbox_in(&self, slot: &str, name: &str) -> Option<Vec<[f32; 2]>> {
        let idx = self.rig.attachments.iter().position(|a| {
            matches!(&a.kind, CompiledAttachmentKind::Hitbox { name: n, .. } if n == name)
                && (slot.is_empty()
                    || self
                        .rig
                        .slots
                        .get(a.slot as usize)
                        .is_some_and(|s| s.name == slot))
        })?;
        let mut pts = Vec::new();
        hitbox_world(&self.rig, &self.pose, idx as u16, &mut pts)
            .then(|| pts.into_iter().map(to_godot_2d_point).collect())
    }

    // ---------------------------------------------------------------- hot reload

    /// Replace the rig, clips and atlas with a freshly loaded file and carry the live state over:
    /// playing tracks (clip, playhead, weight, mask, additive flag), the selected skins, the
    /// flip, speed and looping settings. Things are matched by their stable IDs when both
    /// files have an ID table (so a renamed bone or clip still maps), by name otherwise.
    ///
    /// On `Err` nothing changes: a broken export never kills a running scene.
    pub fn reload(&mut self, bytes: &[u8]) -> Result<ReloadReport, String> {
        let mut new = Player::from_bytes(bytes)?;
        let mut report = ReloadReport::default();

        let by_id = |old: Option<&Vec<String>>, newl: Option<&Vec<String>>| -> bool {
            matches!((old, newl), (Some(a), Some(b)) if !a.is_empty() && !b.is_empty())
        };
        let (old_ids, new_ids) = (self.ids.clone(), new.ids.clone());
        let (oi, ni) = (old_ids.as_ref(), new_ids.as_ref());
        report.by_id = by_id(oi.map(|i| &i.bones), ni.map(|i| &i.bones));

        // old index -> new index through ids when both have them, else through names.
        fn map_index(
            old_ids: Option<&Vec<String>>,
            new_ids: Option<&Vec<String>>,
            old_names: &[String],
            new_names: &[String],
            i: usize,
        ) -> Option<u16> {
            if let (Some(a), Some(b)) = (old_ids, new_ids) {
                if !a.is_empty() && !b.is_empty() {
                    return IdTable::remap(a, b).get(i).copied().flatten();
                }
            }
            let name = old_names.get(i)?;
            new_names.iter().position(|n| n == name).map(|p| p as u16)
        }
        let clip_names: Vec<String> = self.clips.iter().map(|c| c.name.clone()).collect();
        let new_clip_names: Vec<String> = new.clips.iter().map(|c| c.name.clone()).collect();
        let mask_names = self.mask_names();
        let new_mask_names = new.mask_names();
        let skin_names: Vec<String> = self.base_rig.skins.iter().map(|s| s.name.clone()).collect();
        let new_skin_names: Vec<String> =
            new.base_rig.skins.iter().map(|s| s.name.clone()).collect();
        let bone_names: Vec<String> = self.rig.bones.iter().map(|b| b.name.clone()).collect();
        let new_bone_names: Vec<String> = new.rig.bones.iter().map(|b| b.name.clone()).collect();

        report.bones = (0..bone_names.len())
            .map(|i| {
                map_index(
                    oi.map(|x| &x.bones),
                    ni.map(|x| &x.bones),
                    &bone_names,
                    &new_bone_names,
                    i,
                )
            })
            .collect();

        new.speed = self.speed;
        new.looping_override = self.looping_override;
        new.apply_looping();
        new.state.skeleton_scale = self.state.skeleton_scale;
        new.flip = self.flip;

        let mut layers = Vec::new();
        for l in &self.skin_layers {
            match map_index(
                oi.map(|x| &x.skins),
                ni.map(|x| &x.skins),
                &skin_names,
                &new_skin_names,
                *l as usize,
            ) {
                Some(n) => layers.push(n),
                None => report.dropped_skins.push(skin_names[*l as usize].clone()),
            }
        }
        new.apply_skin_layers(layers);

        for (i, slot) in self.tracks.iter().enumerate() {
            let Some(t) = slot else { continue };
            let Some(clip) = map_index(
                oi.map(|x| &x.clips),
                ni.map(|x| &x.clips),
                &clip_names,
                &new_clip_names,
                t.clip,
            ) else {
                report.dropped_tracks.push(i);
                continue;
            };
            let mask = match t.mask {
                Some(m) => {
                    let mapped = map_index(
                        oi.map(|x| &x.masks),
                        ni.map(|x| &x.masks),
                        &mask_names,
                        &new_mask_names,
                        m as usize,
                    );
                    if mapped.is_none() {
                        report.dropped_masks.push(mask_names[m as usize].clone());
                    }
                    mapped
                }
                None => None,
            };
            let d = new.clip_seconds(clip as usize);
            let time = if new.clip_loops(clip as usize) && d > 0.0 {
                t.time.rem_euclid(d)
            } else {
                t.time.clamp(0.0, d)
            };
            new.tracks[i] = Some(Track {
                clip: clip as usize,
                time,
                weight: t.weight,
                mask,
                additive: t.additive,
                fresh: t.fresh,
                done: t.done,
            });
        }
        new.playing = self.playing && new.tracks.iter().flatten().any(|t| !t.done);
        new.resync_events();
        new.refresh();
        *self = new;
        Ok(report)
    }
}
