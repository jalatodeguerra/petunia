//! Canonical time: `Ticks(i64)` at 6,000 ticks per second.
//!
//! 6,000 evenly divides 12/15/24/25/30/48/50/60/100/120 fps and milliseconds
//! (`1 ms == 6 ticks`), so Aseprite durations and common frame rates are exact.

use serde::{Deserialize, Serialize};

pub const TICKS_PER_SECOND: i64 = 6_000;
pub const TICKS_PER_MS: i64 = 6;

#[derive(
    Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Ticks(pub i64);

impl Ticks {
    pub const ZERO: Ticks = Ticks(0);

    pub const fn from_ms(ms: i64) -> Ticks {
        Ticks(ms * TICKS_PER_MS)
    }

    /// Exact milliseconds, if this tick count is a whole number of ms.
    pub const fn to_ms_exact(self) -> Option<i64> {
        if self.0 % TICKS_PER_MS == 0 {
            Some(self.0 / TICKS_PER_MS)
        } else {
            None
        }
    }

    /// Ticks per frame at `fps`, if `fps` divides 6,000 evenly.
    pub fn per_frame(fps: u32) -> Option<i64> {
        if fps != 0 && TICKS_PER_SECOND % fps as i64 == 0 {
            Some(TICKS_PER_SECOND / fps as i64)
        } else {
            None
        }
    }

    /// Tick of frame `frame` at an exact frame rate.
    pub fn from_frame(frame: i64, fps: u32) -> Option<Ticks> {
        Self::per_frame(fps).map(|t| Ticks(frame * t))
    }

    /// Frame number, if this tick lands exactly on a frame at `fps`.
    pub fn to_frame_exact(self, fps: u32) -> Option<i64> {
        let t = Self::per_frame(fps)?;
        if self.0 % t == 0 {
            Some(self.0 / t)
        } else {
            None
        }
    }

    /// Continuous time in seconds.
    pub fn as_secs_f64(self) -> f64 {
        self.0 as f64 / TICKS_PER_SECOND as f64
    }

    /// Continuous tick position (fractional) for a time in seconds.
    pub fn f64_from_secs(secs: f64) -> f64 {
        secs * TICKS_PER_SECOND as f64
    }
}

impl core::ops::Add for Ticks {
    type Output = Ticks;
    fn add(self, o: Ticks) -> Ticks {
        Ticks(self.0 + o.0)
    }
}
impl core::ops::Sub for Ticks {
    type Output = Ticks;
    fn sub(self, o: Ticks) -> Ticks {
        Ticks(self.0 - o.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_fps_round_trip_exactly() {
        for fps in [12u32, 15, 24, 25, 30, 48, 50, 60, 100, 120] {
            for frame in [-7i64, 0, 1, 23, 1000, 123_456] {
                let t = Ticks::from_frame(frame, fps).unwrap();
                assert_eq!(
                    t.to_frame_exact(fps),
                    Some(frame),
                    "fps {fps} frame {frame}"
                );
            }
        }
        assert_eq!(Ticks::per_frame(90), None);
        assert_eq!(Ticks::per_frame(144), None);
    }

    #[test]
    fn milliseconds_are_exact() {
        assert_eq!(Ticks::from_ms(1), Ticks(6));
        assert_eq!(Ticks::from_ms(100), Ticks(600));
        assert_eq!(Ticks::from_ms(83), Ticks(498));
        for ms in 0..5000 {
            assert_eq!(Ticks::from_ms(ms).to_ms_exact(), Some(ms));
        }
        assert_eq!(Ticks(7).to_ms_exact(), None);
    }
}
