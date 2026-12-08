//! The `PetuniaSkeleton` component: mix tracks, playback, events, skins and hitbox queries.

use bevy::math::{Mat4, Vec2 as BVec2};
use bevy::prelude::*;
use petunia_core::eval::{ClipSample, InstanceState, PoseBuffer, evaluate, hitbox_world, reset};
use petunia_core::runtime::CompiledAttachmentKind;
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
    skin: Option<String>,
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
            skin: None,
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

    /// Select a skin by name (`None` = the default). Skins are registered on the rig with
    /// [`PetuniaRig::add_skin`]; an unknown name draws the default pages.
    pub fn set_skin(&mut self, skin: Option<impl Into<String>>) {
        self.skin = skin.map(Into::into);
    }

    pub fn skin(&self) -> Option<&str> {
        self.skin.as_deref()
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

    /// Names of every hitbox attachment of the rig.
    pub fn hitbox_names(rig: &PetuniaRig) -> impl Iterator<Item = &str> {
        rig.rig.attachments.iter().filter_map(|a| match &a.kind {
            CompiledAttachmentKind::Hitbox { name, .. } => Some(name.as_str()),
            _ => None,
        })
    }

    /// Whether the named hitbox is the active attachment of its slot (animations can switch it).
    pub fn hitbox_active(&self, rig: &PetuniaRig, name: &str) -> bool {
        let (Some(pose), Some(i)) = (self.pose(), hitbox_index(rig, name)) else {
            return false;
        };
        let slot = rig.rig.attachments[i as usize].slot as usize;
        pose.attachments.get(slot).copied().flatten() == Some(i)
    }

    /// World polygon of the named hitbox in skeleton space (its points carried by the slot
    /// bone's world matrix). Independent of whether the hitbox is currently active.
    pub fn hitbox_polygon(&self, rig: &PetuniaRig, name: &str) -> Option<Vec<BVec2>> {
        let pose = self.pose()?;
        let i = hitbox_index(rig, name)?;
        let mut out = Vec::new();
        hitbox_world(&rig.rig, pose, i, &mut out)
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
        // Rebuild when the asset id changed, or (backstop for a hot reload whose event has not
        // been seen yet) when the pose no longer matches the rig's sizes.
        let rebuild = self.runtime.as_ref().is_none_or(|r| {
            r.rig != rig_id
                || r.pose.local.len() != rig.rig.bones.len()
                || r.pose.attachments.len() != rig.rig.slots.len()
        });
        if rebuild {
            self.runtime = Some(Runtime {
                rig: rig_id,
                pose: PoseBuffer::new(&rig.rig),
                state: InstanceState::new(self.tracks.len().max(1)),
                state_cap: self.tracks.len().max(1),
                at_rest: false,
            });
            for t in self.tracks.iter_mut().flatten() {
                t.reset_rig_state();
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
            reset(&mut rt.state, &mut rt.pose, &rig.rig);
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
        evaluate(&rig.rig, &samples, &mut rt.pose, &mut rt.state, dt);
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

/// Empty `v` and reuse its allocation under another lifetime (the in-place `collect` of an
/// identical element type does not allocate).
fn recycle<'a, 'b>(mut v: Vec<ClipSample<'a>>) -> Vec<ClipSample<'b>> {
    v.clear();
    v.into_iter().map(|_| unreachable!()).collect()
}

fn hitbox_index(rig: &PetuniaRig, name: &str) -> Option<u16> {
    rig.rig
        .attachments
        .iter()
        .position(
            |a| matches!(&a.kind, CompiledAttachmentKind::Hitbox { name: n, .. } if n == name),
        )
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
                sk.invalidate_rig();
            }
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
