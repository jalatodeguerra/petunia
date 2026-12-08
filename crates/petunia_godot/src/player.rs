//! Engine-independent playback: loading, time stepping, events.

use glam::Vec2;
use petunia_core::eval::{ClipSample, InstanceState, PoseBuffer, evaluate, reset, seek};
use petunia_core::runtime::{CompiledClip, CompiledRig};
use petunia_core::time::TICKS_PER_SECOND;

use crate::atlas::Atlas;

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
    /// Name of a non-looping clip that reached its end during this step.
    pub finished: Option<String>,
}

pub struct Player {
    pub rig: CompiledRig,
    pub clips: Vec<CompiledClip>,
    pub atlas: Atlas,
    pub pose: PoseBuffer,
    state: InstanceState,
    current: Option<usize>,
    /// Unwrapped playhead in seconds.
    time: f64,
    playing: bool,
    /// Next evaluate is the first after a play/stop: tells event tracking the direction.
    fresh: bool,
    pub speed: f64,
    looping: bool,
}

impl Player {
    pub fn from_json(text: &str) -> Result<Player, String> {
        // v1 and v2 files both load. Meshes, hitboxes and clipping are read but not drawn yet.
        let petunia_core::runtime_format::Loaded {
            rig, clips, atlas, ..
        } = petunia_core::runtime_format::load_file_json(text).map_err(|e| e.to_string())?;
        let atlas = Atlas::from_v1(&atlas)?;
        let pose = PoseBuffer::new(&rig);
        let mut p = Player {
            rig,
            clips,
            atlas,
            pose,
            state: InstanceState::new(1),
            current: None,
            time: 0.0,
            playing: false,
            fresh: true,
            speed: 1.0,
            looping: true,
        };
        p.stop();
        Ok(p)
    }

    pub fn animation_names(&self) -> Vec<String> {
        self.clips.iter().map(|c| c.name.clone()).collect()
    }

    pub fn clip_index(&self, name: &str) -> Option<usize> {
        self.clips.iter().position(|c| c.name == name)
    }

    pub fn current_animation(&self) -> Option<&str> {
        self.current.map(|i| self.clips[i].name.as_str())
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn time(&self) -> f64 {
        self.time
    }

    /// Duration of the current clip in seconds.
    pub fn duration(&self) -> f64 {
        self.current.map_or(0.0, |i| {
            self.clips[i].duration.0 as f64 / TICKS_PER_SECOND as f64
        })
    }

    /// Looping overrides every clip's own flag, so the node property is the single switch.
    pub fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
        for c in &mut self.clips {
            c.looping = looping;
        }
    }

    pub fn set_flip(&mut self, h: bool, v: bool) {
        self.state.skeleton_scale =
            Vec2::new(if h { -1.0 } else { 1.0 }, if v { -1.0 } else { 1.0 });
        self.refresh();
    }

    /// Start `name` from the beginning. Negative `speed` plays backwards from the end.
    pub fn play(&mut self, name: &str) -> bool {
        let Some(i) = self.clip_index(name) else {
            return false;
        };
        self.current = Some(i);
        self.playing = true;
        self.fresh = true;
        self.time = if self.speed < 0.0 {
            self.duration()
        } else {
            0.0
        };
        self.state.clear_prev();
        self.refresh();
        true
    }

    /// Stop advancing but keep the current pose.
    pub fn pause(&mut self) {
        self.playing = false;
    }

    /// Stop and return to the setup pose.
    pub fn stop(&mut self) {
        self.current = None;
        self.playing = false;
        self.fresh = true;
        self.time = 0.0;
        reset(&mut self.state, &mut self.pose, &self.rig);
    }

    /// Jump to `seconds` in the current clip (wrapped if looping, clamped otherwise). Fires no events.
    pub fn seek(&mut self, seconds: f64) {
        let Some(i) = self.current else { return };
        let d = self.duration();
        self.time = if self.looping && d > 0.0 {
            seconds.rem_euclid(d)
        } else {
            seconds.clamp(0.0, d)
        };
        let clip = &self.clips[i];
        seek(
            &self.rig,
            &[ClipSample::new(clip, self.time)],
            &mut self.pose,
            &mut self.state,
            self.time,
        );
        self.fresh = false;
    }

    /// Re-pose at the current time without firing events (after a flip change, say).
    fn refresh(&mut self) {
        match self.current {
            Some(_) => {
                let t = if self.looping || self.time <= self.duration() {
                    self.time
                } else {
                    self.duration()
                };
                let i = self.current.unwrap();
                seek(
                    &self.rig,
                    &[ClipSample::new(&self.clips[i], t)],
                    &mut self.pose,
                    &mut self.state,
                    t,
                );
                // `seek` marked the playhead as seen; a fresh play must still fire tick-0 events.
                if self.fresh {
                    self.state.clear_prev();
                }
            }
            None => reset(&mut self.state, &mut self.pose, &self.rig),
        }
    }

    /// Advance `dt` real seconds (scaled by `speed`) and re-evaluate.
    pub fn advance(&mut self, dt: f64) -> StepOutcome {
        let mut out = StepOutcome::default();
        let (Some(i), true) = (self.current, self.playing) else {
            return out;
        };
        let d = self.duration();
        let mut t = if self.fresh {
            self.time
        } else {
            self.time + dt * self.speed
        };
        let mut finished = false;
        if !self.looping {
            if t >= d && self.speed >= 0.0 {
                t = d;
                finished = true;
            } else if t <= 0.0 && self.speed < 0.0 {
                t = 0.0;
                finished = true;
            }
        }
        let mut sample = ClipSample::new(&self.clips[i], t);
        if self.fresh && self.speed < 0.0 {
            sample = sample.reversed();
        }
        evaluate(&self.rig, &[sample], &mut self.pose, &mut self.state, dt);
        self.fresh = false;
        self.time = t;
        let clip = &self.clips[i];
        for ev in &self.pose.events {
            if let Some(e) = clip.events.get(ev.event as usize) {
                out.events.push(AnimEvent {
                    name: e.name.clone(),
                    int: e.int,
                    float: f32::from_bits(e.float_bits),
                    string: e.string.clone(),
                });
            }
        }
        if finished {
            self.playing = false;
            out.finished = Some(clip.name.clone());
        }
        out
    }
}
