//! The `PetuniaSkeleton` component: mix tracks, playback, events, skins and hitbox queries.

use bevy::math::{Mat4, Vec2 as BVec2};
use bevy::prelude::*;
use petunia_core::eval::{ClipSample, InstanceState, PoseBuffer, evaluate, hitbox_world, reset};
use petunia_core::runtime::{CompiledAttachmentKind, CompiledRig};
use petunia_core::runtime_format::v2::IdTable;
use petunia_core::time::TICKS_PER_SECOND;

use crate::asset::PetuniaRig;

/// How a track combines with the tracks below it: blend towards the clip by `weight`
/// (`Override`), or add offsets and multiply scale, scaled by `weight` (`Additive`).
pub use petunia_core::eval::SampleMode as MixMode;

/// An animation event fired by a clip (`PetuniaAnimationEvent` is the Bevy message).
#[derive(Clone, PartialEq, Debug)]
pub struct AnimEvent {
    pub track: usize,
    /// Name of the clip that fired it.
    pub clip: String,
    pub name: String,
    pub int: i32,
    pub float: f32,
    pub string: String,
}

/// A non-looping track that reached its end.
#[derive(Clone, PartialEq, Debug)]
pub struct TrackFinished {
    pub track: usize,
    pub clip: String,
}

/// Everything one [`PetuniaSkeleton::advance`] produced.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct StepOutput {
    pub events: Vec<AnimEvent>,
    pub finished: Vec<TrackFinished>,
}

/// One playing clip on a mix track.
#[derive(Clone, Debug)]
pub struct Track {
    clip: String,
    clip_index: Option<usize>,
    looping: bool,
    /// `0..=1`.
    pub weight: f32,
    pub mode: MixMode,
    /// Playback speed multiplier of this track (negative plays backwards).
    pub speed: f32,
    mask: Option<String>,
    /// Playhead in seconds, unwrapped for looping clips.
    time: f64,
    /// Previous playhead in ticks (`NaN` = just started).
    prev_ticks: f64,
    finished: bool,
    /// A pending [`PetuniaSkeleton::seek`], applied at the next step.
    seek_to: Option<f64>,
}

impl Track {
    /// Drop what depends on the rig's contents (clip index, event tracking), keeping a pending seek.
    fn reset_rig_state(&mut self) {
        self.clip_index = None;
        if self.seek_to.is_none() {
            self.prev_ticks = f64::NAN;
            self.finished = false;
        }
    }

    pub fn clip(&self) -> &str {
        &self.clip
    }
    pub fn looping(&self) -> bool {
        self.looping
    }
    pub fn time(&self) -> f64 {
        self.time
    }
    pub fn finished(&self) -> bool {
        self.finished
    }
    pub fn mask_name(&self) -> Option<&str> {
        self.mask.as_deref()
    }
    pub fn weight(&mut self, weight: f32) -> &mut Self {
        self.weight = weight;
        self
    }
    pub fn additive(&mut self) -> &mut Self {
        self.mode = MixMode::Additive;
        self
    }
    pub fn override_mode(&mut self) -> &mut Self {
        self.mode = MixMode::Override;
        self
    }
    pub fn speed(&mut self, speed: f32) -> &mut Self {
        self.speed = speed;
        self
    }
    /// Restrict the track to the bones of the named bone mask.
    pub fn mask(&mut self, mask: impl Into<String>) -> &mut Self {
        self.mask = Some(mask.into());
        self
    }
    pub fn clear_mask(&mut self) -> &mut Self {
        self.mask = None;
        self
    }
}

struct Runtime {
    rig: AssetId<PetuniaRig>,
    /// [`PetuniaRig::generation`] the pose was sized for.
    generation: u64,
    pose: PoseBuffer,
    state: InstanceState,
    state_cap: usize,
    /// Pose is the setup pose (no track has been evaluated since the last reset).
    at_rest: bool,
}

/// A Petunia rig instance. Spawn it with a `Handle<PetuniaRig>`; [`PetuniaPlugin`](crate::PetuniaPlugin)
/// plays its tracks every frame and (with the `render` feature) draws it.
#[derive(Component)]
#[require(Transform, Visibility)]
pub struct PetuniaSkeleton {
    pub rig: Handle<PetuniaRig>,
    /// Global playback speed, multiplied into every track's own speed.
    pub speed: f32,
    pub paused: bool,
    /// Mirror the whole skeleton (applied at the root, carried down by inheritance).
    pub flip_x: bool,
    pub flip_y: bool,
    /// Round each attachment's world origin to a whole pixel when drawing (see the crate docs).
    pub pixel_snap: bool,
    /// Requested skin layers by name, later ones winning (see [`PetuniaSkeleton::set_skins`]).
    skins: Vec<String>,
    /// `skins` resolved against the loaded rig (indices into `CompiledRig::skins`).
    skin_layers: Vec<u16>,
    /// The rig with `skin_layers` applied (`None` = the default skin).
    skinned: Option<CompiledRig>,
    skins_dirty: bool,
    /// Names and IDs of the rig this skeleton was last stepped against: what a hot reload
    /// remaps from (the asset itself already holds the new contents when the event arrives).
    seen: Option<Seen>,
    /// Set by a hot reload: the tracks were already remapped, do not reset them on the rebuild.
    keep_tracks: bool,
    tracks: Vec<Option<Track>>,
    runtime: Option<Runtime>,
    /// Reused per step (no allocation after the first frames).
    active: Vec<usize>,
    samples: Vec<ClipSample<'static>>,
}

impl PetuniaSkeleton {
    pub fn new(rig: Handle<PetuniaRig>) -> Self {
        Self {
            rig,
            speed: 1.0,
            paused: false,
            flip_x: false,
            flip_y: false,
            pixel_snap: false,
            skins: Vec::new(),
            skin_layers: Vec::new(),
            skinned: None,
            skins_dirty: false,
            seen: None,
            keep_tracks: false,
            tracks: Vec::new(),
            runtime: None,
            active: Vec::new(),
            samples: Vec::new(),
        }
    }

    /// Forget everything derived from the rig asset: the pose buffer, resolved clip indices and
    /// event tracking. Called on hot reload (the asset id stays the same while its contents
    /// change); the next step rebuilds from the current asset.
    pub fn invalidate_rig(&mut self) {
        self.runtime = None;
        for t in self.tracks.iter_mut().flatten() {
            t.reset_rig_state();
        }
    }

    /// Whether the contents of asset `id` were replaced since this skeleton last stepped against
    /// it (a new generation under the same id). A different id is not a reload: the next step
    /// rebuilds with fresh tracks.
    fn rig_changed(&self, id: AssetId<PetuniaRig>, new: &PetuniaRig) -> bool {
        self.seen
            .as_ref()
            .is_some_and(|s| s.id == id && s.generation != new.generation())
    }

    /// A hot reload of the rig asset: carry the tracks (clip, playhead, weight, mask, mode), the
    /// selected skins and the settings over to the new contents. Clips, masks and skins are
    /// matched by their stable IDs when both files have an ID table (a renamed clip still maps),
    /// by name otherwise (and when an ID is gone but the name still exists). Tracks whose clip is gone are dropped, a gone mask runs unmasked and a
    /// gone skin layer is dropped; the report says what was lost. Events do not replay: each
    /// track continues from its playhead.
    pub fn reload(&mut self, new: &PetuniaRig) -> ReloadReport {
        let mut report = ReloadReport::default();
        let id = self.rig.id();
        let new_info = RigInfo::of(new);

        // Only the same asset can be remapped; another handle's file starts fresh.
        let old = match self.seen.take() {
            Some(s) if s.id == id => Some(s.info),
            Some(_) => {
                self.invalidate_rig();
                None
            }
            None => None,
        };
        if let Some(old) = old {
            let by_id = |o: Option<&Vec<String>>, n: Option<&Vec<String>>| matches!((o, n), (Some(a), Some(b)) if !a.is_empty() && !b.is_empty());
            let (oi, ni) = (old.ids.as_ref(), new_info.ids.as_ref());
            report.by_id = by_id(oi.map(|i| &i.clips), ni.map(|i| &i.clips));
            for (ti, slot) in self.tracks.iter_mut().enumerate() {
                let Some(t) = slot else { continue };
                let Some(clip) = carry(
                    oi.map(|i| &i.clips),
                    ni.map(|i| &i.clips),
                    &old.clips,
                    &new_info.clips,
                    &t.clip,
                ) else {
                    report.dropped_tracks.push(ti);
                    *slot = None;
                    continue;
                };
                t.clip = clip;
                if let Some(m) = t.mask.take() {
                    t.mask = carry(
                        oi.map(|i| &i.masks),
                        ni.map(|i| &i.masks),
                        &old.masks,
                        &new_info.masks,
                        &m,
                    );
                    if t.mask.is_none() {
                        if old.masks.contains(&m) {
                            report.dropped_masks.push(m);
                        } else {
                            // Never existed: keep the name (it keeps covering nothing).
                            t.mask = Some(m);
                        }
                    }
                }
            }
            let skins = std::mem::take(&mut self.skins);
            for name in skins {
                match carry(
                    oi.map(|i| &i.skins),
                    ni.map(|i| &i.skins),
                    &old.skins,
                    &new_info.skins,
                    &name,
                ) {
                    Some(n) => self.skins.push(n),
                    // The default skin is not in the list; it is always present.
                    None if name == old.default_skin => self.skins.push(name),
                    None => report.dropped_skins.push(name),
                }
            }
        }
        for t in self.tracks.iter_mut().flatten() {
            t.clip_index = None;
            if let Some(i) = new.clip_index(&t.clip) {
                let d = new.clips[i].duration.0 as f64 / TICKS_PER_SECOND as f64;
                if !t.looping {
                    t.time = t.time.clamp(0.0, d);
                }
            }
            // Continue from the playhead: no event replay for what already played.
            if t.seek_to.is_none() && !t.prev_ticks.is_nan() {
                t.prev_ticks = t.time * TICKS_PER_SECOND as f64;
            }
        }
        self.runtime = None;
        self.skinned = None;
        self.skin_layers.clear();
        self.skins_dirty = true;
        self.keep_tracks = true;
        self.seen = Some(Seen {
            id,
            generation: new.generation(),
            info: new_info,
        });
        report
    }

    /// Start `clip` on track 0 at spawn time.
    pub fn with_animation(mut self, clip: &str, looping: bool) -> Self {
        self.play(clip, 0, looping);
        self
    }

    pub fn with_pixel_snap(mut self, snap: bool) -> Self {
        self.pixel_snap = snap;
        self
    }

    /// Start `clip` (by name) on mix track `track` from the beginning, replacing what was
    /// there. Tracks mix in index order: track 0 first, later tracks on top. The clip name is
    /// resolved once the rig is loaded; an unknown name logs a warning and the track stays empty.
    /// Returns the track so weight, mode, speed and bone mask can be set.
    pub fn play(&mut self, clip: &str, track: usize, looping: bool) -> &mut Track {
        if self.tracks.len() <= track {
            self.tracks.resize_with(track + 1, || None);
        }
        self.tracks[track].insert(Track {
            clip: clip.to_string(),
            clip_index: None,
            looping,
            weight: 1.0,
            mode: MixMode::Override,
            speed: 1.0,
            mask: None,
            time: 0.0,
            prev_ticks: f64::NAN,
            finished: false,
            seek_to: None,
        })
    }

    /// Stop one track. The pose goes back to what the remaining tracks give.
    pub fn stop_track(&mut self, track: usize) {
        if let Some(t) = self.tracks.get_mut(track) {
            *t = None;
        }
    }

    /// Stop every track: the skeleton returns to its setup pose.
    pub fn stop(&mut self) {
        self.tracks.clear();
    }

    pub fn track(&self, track: usize) -> Option<&Track> {
        self.tracks.get(track).and_then(|t| t.as_ref())
    }

    pub fn track_mut(&mut self, track: usize) -> Option<&mut Track> {
        self.tracks.get_mut(track).and_then(|t| t.as_mut())
    }

    pub fn track_count(&self) -> usize {
        self.tracks.len()
    }

    /// Jump a track to `seconds`. Fires no events (event tracking restarts there).
    pub fn seek(&mut self, track: usize, seconds: f64) {
        if let Some(t) = self.track_mut(track) {
            t.time = seconds;
            t.seek_to = Some(seconds);
        }
    }

    /// Show the named skin over the default one (the rig's compiled skins, exported by the
    /// editor). An unknown name logs a warning once the rig is loaded and is ignored.
    pub fn set_skin(&mut self, skin: &str) {
        self.set_skins(&[skin]);
    }

    /// Layer several skins over the default skin, later ones winning (`&["red", "tall"]`).
    /// The default skin's own name and unknown names are ignored. Takes effect at the next step.
    pub fn set_skins(&mut self, skins: &[&str]) {
        let skins: Vec<String> = skins.iter().map(|s| s.to_string()).collect();
        if skins != self.skins {
            self.skins = skins;
            self.skins_dirty = true;
        }
    }

    /// Back to the default skin.
    pub fn clear_skins(&mut self) {
        self.set_skins(&[]);
    }

    /// The requested skin layers by name.
    pub fn skins(&self) -> &[String] {
        &self.skins
    }

    /// The rig as this skeleton shows it: `rig.rig` with the selected skins applied. Use it
    /// (not `rig.rig`) for attachment payloads and geometry.
    pub fn effective_rig<'a>(&'a self, rig: &'a PetuniaRig) -> &'a CompiledRig {
        match &self.skinned {
            // Only while it was built from these contents (a swapped-in rig has not been stepped yet).
            Some(s)
                if self
                    .seen
                    .as_ref()
                    .is_some_and(|x| x.generation == rig.generation()) =>
            {
                s
            }
            _ => &rig.rig,
        }
    }

    fn resolve_skins(&mut self, rig: &PetuniaRig) {
        self.skin_layers.clear();
        for name in &self.skins {
            if *name == rig.rig.default_skin {
                continue;
            }
            match rig.rig.skin_index(name) {
                Some(i) => self.skin_layers.push(i),
                None => warn!("petunia: rig {:?} has no skin {:?}", rig.rig.name, name),
            }
        }
        self.skinned =
            (!self.skin_layers.is_empty()).then(|| rig.rig.with_skins(&self.skin_layers));
        self.skins_dirty = false;
    }

    /// The evaluated pose in skeleton space (Y-up art pixels, Bevy's identity axes), once the
    /// rig has loaded and been stepped.
    pub fn pose(&self) -> Option<&PoseBuffer> {
        self.runtime.as_ref().map(|r| &r.pose)
    }

    /// Bone world transform in skeleton space.
    pub fn bone_transform(&self, rig: &PetuniaRig, bone: &str) -> Option<Transform> {
        let i = rig.rig.bone_index(bone)? as usize;
        let w = self.pose()?.world.get(i)?;
        Some(Transform::from_matrix(Mat4::from_cols_array(
            &glam::Mat4::from(w.affine).to_cols_array(),
        )))
    }

    /// Names of every hitbox attachment of the rig as this skeleton shows it (selected skins).
    pub fn hitbox_names<'a>(&'a self, rig: &'a PetuniaRig) -> impl Iterator<Item = &'a str> {
        self.effective_rig(rig)
            .attachments
            .iter()
            .filter_map(|a| match &a.kind {
                CompiledAttachmentKind::Hitbox { name, .. } => Some(name.as_str()),
                _ => None,
            })
    }

    /// Whether the named hitbox is the active attachment of its slot (animations can switch it).
    pub fn hitbox_active(&self, rig: &PetuniaRig, name: &str) -> bool {
        let (Some(pose), Some(i)) = (self.pose(), hitbox_index(self.effective_rig(rig), "", name))
        else {
            return false;
        };
        let slot = self.effective_rig(rig).attachments[i as usize].slot as usize;
        pose.attachments.get(slot).copied().flatten() == Some(i)
    }

    /// World polygon of the named hitbox in skeleton space (its points carried by the slot
    /// bone's world matrix). Independent of whether the hitbox is currently active.
    pub fn hitbox_polygon(&self, rig: &PetuniaRig, name: &str) -> Option<Vec<BVec2>> {
        self.hitbox_polygon_in(rig, "", name)
    }

    /// Like [`PetuniaSkeleton::hitbox_polygon`], but only among the hitboxes of the slot called
    /// `slot` (empty = any slot). Two slots can each have a hitbox with the same name.
    pub fn hitbox_polygon_in(
        &self,
        rig: &PetuniaRig,
        slot: &str,
        name: &str,
    ) -> Option<Vec<BVec2>> {
        let pose = self.pose()?;
        let eff = self.effective_rig(rig);
        let i = hitbox_index(eff, slot, name)?;
        let mut out = Vec::new();
        hitbox_world(eff, pose, i, &mut out)
            .then(|| out.iter().map(|p| BVec2::new(p.x, p.y)).collect())
    }

    /// Like [`PetuniaSkeleton::hitbox_polygon`], carried into Bevy world space by the entity's
    /// `GlobalTransform`.
    pub fn hitbox_polygon_world(
        &self,
        rig: &PetuniaRig,
        name: &str,
        global: &GlobalTransform,
    ) -> Option<Vec<BVec2>> {
        let mut poly = self.hitbox_polygon(rig, name)?;
        for p in &mut poly {
            *p = global.transform_point(p.extend(0.0)).truncate();
        }
        Some(poly)
    }

    /// Advance every track by `dt` real seconds (scaled by the speeds) and re-evaluate the pose.
    /// The first step of a track evaluates at its start without advancing, so tick-0 events fire.
    pub fn advance(
        &mut self,
        rig_id: AssetId<PetuniaRig>,
        rig: &PetuniaRig,
        dt: f64,
    ) -> StepOutput {
        let mut out = StepOutput::default();
        // Rebuild when the asset id changed or its contents were swapped (new generation, even
        // when names and sizes are unchanged).
        let rebuild = self
            .runtime
            .as_ref()
            .is_none_or(|r| r.rig != rig_id || r.generation != rig.generation());
        let skins_changed = std::mem::take(&mut self.skins_dirty);
        if rebuild || skins_changed {
            self.resolve_skins(rig);
        }
        let eff: &CompiledRig = self.skinned.as_ref().unwrap_or(&rig.rig);
        if rebuild {
            self.runtime = Some(Runtime {
                rig: rig_id,
                generation: rig.generation(),
                pose: PoseBuffer::new(eff),
                state: InstanceState::new(self.tracks.len().max(1)),
                state_cap: self.tracks.len().max(1),
                at_rest: false,
            });
            self.seen = Some(Seen {
                id: rig_id,
                generation: rig.generation(),
                info: RigInfo::of(rig),
            });
            // After a hot reload the tracks were remapped already and keep their playheads.
            if !std::mem::take(&mut self.keep_tracks) {
                for t in self.tracks.iter_mut().flatten() {
                    t.reset_rig_state();
                }
            }
        } else if skins_changed {
            // Deform buffers follow the active meshes.
            if let Some(rt) = self.runtime.as_mut() {
                rt.pose = PoseBuffer::new(eff);
            }
        }
        let rt = self.runtime.as_mut().expect("runtime was just built");
        let dt = if self.paused { 0.0 } else { dt };
        let global_speed = self.speed as f64;

        // Resolve names, advance playheads.
        let mut active = std::mem::take(&mut self.active);
        active.clear();
        for (ti, slot) in self.tracks.iter_mut().enumerate() {
            let Some(t) = slot else { continue };
            // A cached index is only trusted while it still names this clip (a reload can
            // reorder or drop clips).
            if t.clip_index
                .is_some_and(|i| rig.clips.get(i).is_none_or(|c| c.name != t.clip))
            {
                t.clip_index = None;
            }
            if t.clip_index.is_none() {
                match rig.clip_index(&t.clip) {
                    Some(i) => t.clip_index = Some(i),
                    None => {
                        warn!("petunia: rig {:?} has no clip {:?}", rig.rig.name, t.clip);
                        *slot = None;
                        continue;
                    }
                }
            }
            let ci = t.clip_index.unwrap();
            let d = rig.clips[ci].duration.0 as f64 / TICKS_PER_SECOND as f64;
            let speed = global_speed * t.speed as f64;
            if let Some(at) = t.seek_to.take() {
                // Jump: no time passes this step and event tracking restarts at `at`.
                t.time = at;
                t.prev_ticks = at * TICKS_PER_SECOND as f64;
                t.finished = false;
            } else if t.prev_ticks.is_nan() {
                // Fresh: evaluate at the start without advancing.
                t.time = if speed < 0.0 { d } else { 0.0 };
            } else if !t.finished {
                t.time += dt * speed;
            }
            if !t.looping && !t.finished {
                if t.time >= d && speed >= 0.0 {
                    t.time = d;
                    t.finished = true;
                    out.finished.push(TrackFinished {
                        track: ti,
                        clip: t.clip.clone(),
                    });
                } else if t.time <= 0.0 && speed < 0.0 {
                    t.time = 0.0;
                    t.finished = true;
                    out.finished.push(TrackFinished {
                        track: ti,
                        clip: t.clip.clone(),
                    });
                }
            }
            active.push(ti);
        }

        if active.len() > rt.state_cap {
            rt.state = InstanceState::new(active.len());
            rt.state_cap = active.len();
        }
        rt.state.skeleton_scale = glam::Vec2::new(
            if self.flip_x { -1.0 } else { 1.0 },
            if self.flip_y { -1.0 } else { 1.0 },
        );

        if active.is_empty() {
            reset(&mut rt.state, &mut rt.pose, eff);
            rt.at_rest = true;
            self.active = active;
            return out;
        }
        rt.at_rest = false;

        let mut samples: Vec<ClipSample<'_>> = recycle(std::mem::take(&mut self.samples));
        for (i, &ti) in active.iter().enumerate() {
            let t = self.tracks[ti].as_ref().unwrap();
            let clip = rig
                .clip(t.clip_index.unwrap(), t.looping)
                .expect("clip index was resolved");
            let mut s = ClipSample::new(clip, t.time);
            s.weight = t.weight.clamp(0.0, 1.0);
            s.mode = t.mode;
            if let Some(name) = &t.mask {
                // An unknown mask covers nothing rather than silently covering everything.
                s.mask = Some(rig.rig.mask_index(name).unwrap_or(u16::MAX));
            }
            if t.prev_ticks.is_nan() && global_speed * (t.speed as f64) < 0.0 {
                s = s.reversed();
            }
            rt.state.set_prev_ticks(i, t.prev_ticks);
            samples.push(s);
        }
        evaluate(eff, &samples, &mut rt.pose, &mut rt.state, dt);
        for (i, &ti) in active.iter().enumerate() {
            if let Some(t) = self.tracks[ti].as_mut() {
                t.prev_ticks = samples[i].time * TICKS_PER_SECOND as f64;
            }
        }
        for ev in &rt.pose.events {
            let Some(&ti) = active.get(ev.sample as usize) else {
                continue;
            };
            let clip = samples[ev.sample as usize].clip;
            if let Some(e) = clip.events.get(ev.event as usize) {
                out.events.push(AnimEvent {
                    track: ti,
                    clip: clip.name.clone(),
                    name: e.name.clone(),
                    int: e.int,
                    float: f32::from_bits(e.float_bits),
                    string: e.string.clone(),
                });
            }
        }
        self.samples = recycle(samples);
        self.active = active;
        out
    }
}

/// What a hot reload kept and dropped (see [`PetuniaSkeleton::reload`]).
#[derive(Clone, PartialEq, Debug, Default)]
pub struct ReloadReport {
    /// Tracks dropped because their clip no longer exists.
    pub dropped_tracks: Vec<usize>,
    /// Skin layers dropped because the skin no longer exists.
    pub dropped_skins: Vec<String>,
    /// Masks that no longer exist: their tracks now run unmasked.
    pub dropped_masks: Vec<String>,
    /// True if stable IDs (not names) were used to match.
    pub by_id: bool,
}

/// Names (and IDs) of what live state refers to by name, kept to remap on a hot reload.
#[derive(Clone, Debug)]
struct Seen {
    id: AssetId<PetuniaRig>,
    generation: u64,
    info: RigInfo,
}

#[derive(Clone, Debug)]
struct RigInfo {
    ids: Option<IdTable>,
    clips: Vec<String>,
    masks: Vec<String>,
    /// Skins other than the default.
    skins: Vec<String>,
    default_skin: String,
}

impl RigInfo {
    fn of(rig: &PetuniaRig) -> Self {
        RigInfo {
            ids: rig.ids.clone(),
            clips: rig.clips.iter().map(|c| c.name.clone()).collect(),
            masks: rig.rig.masks.iter().map(|m| m.name.clone()).collect(),
            skins: rig.rig.skins.iter().map(|s| s.name.clone()).collect(),
            default_skin: rig.rig.default_skin.clone(),
        }
    }
}

/// The new name of `name`: through the IDs when both lists have them (so a rename still maps),
/// else (or when the ID is gone) the same name if the new list has it. `None` = gone.
fn carry(
    old_ids: Option<&Vec<String>>,
    new_ids: Option<&Vec<String>>,
    old_names: &[String],
    new_names: &[String],
    name: &str,
) -> Option<String> {
    if let (Some(a), Some(b)) = (old_ids, new_ids)
        && !a.is_empty()
        && !b.is_empty()
        && a.len() == old_names.len()
        && let Some(i) = old_names.iter().position(|n| n == name)
        && let Some(to) = IdTable::remap(a, b).get(i).copied().flatten()
        && let Some(n) = new_names.get(to as usize)
    {
        return Some(n.clone());
    }
    new_names.iter().find(|n| *n == name).cloned()
}

/// Empty `v` and reuse its allocation under another lifetime (the in-place `collect` of an
/// identical element type does not allocate).
fn recycle<'a, 'b>(mut v: Vec<ClipSample<'a>>) -> Vec<ClipSample<'b>> {
    v.clear();
    v.into_iter().map(|_| unreachable!()).collect()
}

fn hitbox_index(rig: &CompiledRig, slot: &str, name: &str) -> Option<u16> {
    rig.attachments
        .iter()
        .position(|a| {
            matches!(&a.kind, CompiledAttachmentKind::Hitbox { name: n, .. } if n == name)
                && (slot.is_empty()
                    || rig
                        .slots
                        .get(a.slot as usize)
                        .is_some_and(|s| s.name == slot))
        })
        .map(|i| i as u16)
}

/// Fired by clips; see [`AnimEvent`].
#[derive(Message, Clone, PartialEq, Debug)]
pub struct PetuniaAnimationEvent {
    pub entity: Entity,
    pub event: AnimEvent,
}

/// A non-looping track reached its end.
#[derive(Message, Clone, PartialEq, Debug)]
pub struct PetuniaAnimationFinished {
    pub entity: Entity,
    pub finished: TrackFinished,
}

fn log_report(rig: &str, r: &ReloadReport) {
    for t in &r.dropped_tracks {
        warn!("petunia: reload of {rig:?} dropped track {t}: its clip is gone");
    }
    for m in &r.dropped_masks {
        warn!("petunia: reload of {rig:?}: bone mask {m:?} is gone, its track runs unmasked");
    }
    for k in &r.dropped_skins {
        warn!("petunia: reload of {rig:?} dropped skin {k:?}: it is gone");
    }
    if *r != ReloadReport::default() && r.by_id {
        debug!("petunia: reloaded {rig:?}: {r:?}");
    }
}

/// Plays every skeleton's tracks. Runs in [`PetuniaSystems::Animate`](crate::PetuniaSystems).
pub fn animate_skeletons(
    time: Res<Time>,
    rigs: Res<Assets<PetuniaRig>>,
    mut skeletons: Query<(Entity, &mut PetuniaSkeleton)>,
    mut events: MessageWriter<PetuniaAnimationEvent>,
    mut finished: MessageWriter<PetuniaAnimationFinished>,
    mut asset_events: MessageReader<AssetEvent<PetuniaRig>>,
    mut reloaded: Local<Vec<AssetId<PetuniaRig>>>,
) {
    // A hot reload keeps the asset id, so the id alone cannot say the rig changed.
    reloaded.clear();
    for e in asset_events.read() {
        if let AssetEvent::Modified { id } = e {
            reloaded.push(*id);
        }
    }
    if !reloaded.is_empty() {
        for (_, mut sk) in &mut skeletons {
            if reloaded.contains(&sk.rig.id()) {
                match rigs.get(&sk.rig) {
                    Some(new) => {
                        let r = sk.reload(new);
                        log_report(&new.rig.name, &r);
                    }
                    None => sk.invalidate_rig(),
                }
            }
        }
    }
    // The new contents are visible to this frame's step, but the `Modified` event only arrives
    // with the next frame. Remap right away when the contents were swapped, so the step does not
    // see tracks that name clips of the old file or a pose sized for it.
    for (_, mut sk) in &mut skeletons {
        if let Some(new) = rigs.get(&sk.rig)
            && sk.rig_changed(sk.rig.id(), new)
        {
            let r = sk.reload(new);
            log_report(&new.rig.name, &r);
        }
    }
    let dt = time.delta_secs_f64();
    for (entity, mut sk) in &mut skeletons {
        let Some(rig) = rigs.get(&sk.rig) else {
            continue;
        };
        let id = sk.rig.id();
        let out = sk.advance(id, rig, dt);
        for event in out.events {
            events.write(PetuniaAnimationEvent { entity, event });
        }
        for f in out.finished {
            finished.write(PetuniaAnimationFinished {
                entity,
                finished: f,
            });
        }
    }
}
