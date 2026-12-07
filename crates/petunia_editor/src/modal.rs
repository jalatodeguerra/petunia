//! Blender-style modal transform operators (G / R / S) on the selected bones.
//!
//! This module is pure math plus a small state machine. It never touches the
//! `Document`: [`ModalSession::results`] returns the absolute new rest
//! transforms for the current cursor, and the editor pushes them into an open
//! `CommandHistory` transaction (one `SetBoneRest` per target, coalesced).
//!
//! Behaviour (documented keymap):
//! * Targets are the selected bones that have no selected ancestor; their
//!   descendants simply follow (this is also what Blender does).
//! * Pivot is the median of the targets' world origins.
//! * Grab: world-space cursor delta. Rotate: angle swept around the pivot.
//!   Scale: distance ratio to the pivot, applied to the bones' local scale.
//! * Axis keys (Grab and Scale only) cycle: first press locks the global axis, second press locks the
//!   bone's local axis, third press clears the lock. Pressing the other axis
//!   key switches to it (global). Rotate ignores axes (2D). A global scale
//!   lock stretches along the world axis; a local one along the bone's axis.
//! * Typed numbers replace the mouse value on the active axis (X when no lock,
//!   for Grab). Rotate takes degrees, Scale a factor. `-` toggles the sign,
//!   Backspace deletes.

use std::collections::BTreeSet;

use glam::{Affine3A, Mat2, Vec2};
use petunia_core::id::BoneId;
use petunia_core::math::{
    InheritMode, Transform2D, WorldBonePose, world_to_local, world_to_local_root, wrap_angle,
};
use petunia_core::skeleton::Skeleton;

use crate::pose::{SKELETON_SCALE, rest_2d, world_pose_scaled};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Grab,
    Rotate,
    Scale,
}

impl Op {
    pub fn name(self) -> &'static str {
        match self {
            Op::Grab => "Grab",
            Op::Rotate => "Rotate",
            Op::Scale => "Scale",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AxisSpace {
    Global,
    Local,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AxisLock {
    pub axis: Axis,
    pub space: AxisSpace,
}

/// Typed numeric input (`-12.5`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Numeric {
    text: String,
}

impl Numeric {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Accepts digits, one '.', and '-' (toggles the sign). Returns whether the char was used.
    pub fn push(&mut self, c: char) -> bool {
        match c {
            '0'..='9' => {
                self.text.push(c);
                true
            }
            '.' if !self.text.contains('.') => {
                self.text.push('.');
                true
            }
            '-' => {
                if self.text.starts_with('-') {
                    self.text.remove(0);
                } else {
                    self.text.insert(0, '-');
                }
                true
            }
            _ => false,
        }
    }

    pub fn backspace(&mut self) {
        self.text.pop();
    }

    /// Parsed value; `None` when empty or not yet a number (`-`, `.`).
    pub fn value(&self) -> Option<f32> {
        let v: f32 = self.text.parse().ok()?;
        v.is_finite().then_some(v)
    }
}

#[derive(Clone, Debug)]
pub struct Target {
    pub bone: BoneId,
    pub orig: Transform2D,
    pub parent: Option<WorldBonePose>,
    pub mode: InheritMode,
    pub world: Affine3A,
    /// Instance-level flip the poses were computed under.
    pub skeleton_scale: Vec2,
}

impl Target {
    fn origin(&self) -> Vec2 {
        Vec2::new(self.world.translation.x, self.world.translation.y)
    }

    /// Local transform for a desired world affine.
    fn to_local(&self, desired: &Affine3A) -> Option<Transform2D> {
        match &self.parent {
            Some(p) => world_to_local(p, desired, self.mode, self.skeleton_scale),
            None => world_to_local_root(desired, self.skeleton_scale),
        }
    }

    /// Unit world direction of the bone's own X / Y axis.
    fn local_axis(&self, axis: Axis) -> Vec2 {
        let col = match axis {
            Axis::X => self.world.matrix3.x_axis,
            Axis::Y => self.world.matrix3.y_axis,
        };
        Vec2::new(col.x, col.y)
            .try_normalize()
            .unwrap_or(match axis {
                Axis::X => Vec2::X,
                Axis::Y => Vec2::Y,
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ModalEvent {
    /// Axis key pressed (see module docs for the cycle).
    Axis(Axis),
    Char(char),
    Backspace,
    /// New cursor position in world space.
    Cursor(Vec2),
}

#[derive(Clone, Debug)]
pub struct ModalSession {
    pub op: Op,
    pub targets: Vec<Target>,
    pub pivot: Vec2,
    pub start: Vec2,
    pub cursor: Vec2,
    pub lock: Option<AxisLock>,
    pub numeric: Numeric,
}

impl ModalSession {
    /// Start an operator on `selected` bones of `sk`. `None` if nothing can be transformed.
    pub fn begin(sk: &Skeleton, selected: &BTreeSet<BoneId>, op: Op, cursor: Vec2) -> Option<Self> {
        Self::begin_with(
            sk,
            selected,
            op,
            cursor,
            SKELETON_SCALE,
            &|b| rest_2d(sk, b),
            &|b| world_pose_scaled(sk, b, SKELETON_SCALE),
        )
    }

    /// Like [`Self::begin`] with the pose supplied by the caller: `local` is a bone's
    /// current local transform and `world` its current world pose (rest pose in Setup
    /// mode, the evaluated pose in Animate mode), both under `skeleton_scale`.
    pub fn begin_with(
        sk: &Skeleton,
        selected: &BTreeSet<BoneId>,
        op: Op,
        cursor: Vec2,
        skeleton_scale: Vec2,
        local: &dyn Fn(BoneId) -> Option<Transform2D>,
        world: &dyn Fn(BoneId) -> Option<WorldBonePose>,
    ) -> Option<Self> {
        let mut targets = Vec::new();
        for &b in selected {
            let Some(bone) = sk.bones.get(&b) else {
                continue;
            };
            // Skip bones whose ancestor is also selected.
            let mut anc = bone.parent;
            let mut covered = false;
            let mut steps = 0;
            while let Some(a) = anc {
                if selected.contains(&a) {
                    covered = true;
                    break;
                }
                steps += 1;
                if steps > sk.bones.len() {
                    break;
                }
                anc = sk.bones.get(&a).and_then(|p| p.parent);
            }
            if covered {
                continue;
            }
            let (Some(orig), Some(world_b)) = (local(b), world(b)) else {
                continue;
            };
            // A bone whose parent has no world pose (damaged data) is skipped,
            // not allowed to fail the whole selection.
            let parent = match bone.parent {
                Some(p) => match world(p) {
                    Some(w) => Some(w),
                    None => continue,
                },
                None => None,
            };
            targets.push(Target {
                bone: b,
                orig,
                parent,
                mode: bone.inherit_mode,
                world: world_b.affine,
                skeleton_scale,
            });
        }
        if targets.is_empty() {
            return None;
        }
        let pivot = targets.iter().map(Target::origin).sum::<Vec2>() / targets.len() as f32;
        Some(Self {
            op,
            targets,
            pivot,
            start: cursor,
            cursor,
            lock: None,
            numeric: Numeric::default(),
        })
    }

    pub fn handle(&mut self, ev: ModalEvent) {
        match ev {
            ModalEvent::Cursor(p) => self.cursor = p,
            ModalEvent::Char(c) => {
                self.numeric.push(c);
            }
            ModalEvent::Backspace => self.numeric.backspace(),
            // 2D rotation has no axis; ignore the keys (and show no lock).
            ModalEvent::Axis(_) if self.op == Op::Rotate => {}
            ModalEvent::Axis(a) => {
                self.lock = match self.lock {
                    Some(l) if l.axis == a => match l.space {
                        AxisSpace::Global => Some(AxisLock {
                            axis: a,
                            space: AxisSpace::Local,
                        }),
                        AxisSpace::Local => None,
                    },
                    _ => Some(AxisLock {
                        axis: a,
                        space: AxisSpace::Global,
                    }),
                };
            }
        }
    }

    /// Mouse (or typed) world-space translation of the first target.
    fn grab_delta(&self, t: &Target) -> Vec2 {
        let raw = self.cursor - self.start;
        let typed = self.numeric.value();
        match self.lock {
            None => match typed {
                Some(v) => Vec2::new(v, 0.0),
                None => raw,
            },
            Some(AxisLock {
                axis,
                space: AxisSpace::Global,
            }) => {
                let dir = if axis == Axis::X { Vec2::X } else { Vec2::Y };
                dir * typed.unwrap_or(raw.dot(dir))
            }
            Some(AxisLock {
                axis,
                space: AxisSpace::Local,
            }) => {
                let dir = t.local_axis(axis);
                dir * typed.unwrap_or(raw.dot(dir))
            }
        }
    }

    /// Rotation angle in radians (CCW positive).
    pub fn rotate_angle(&self) -> f32 {
        if let Some(deg) = self.numeric.value() {
            return deg.to_radians();
        }
        let a = self.start - self.pivot;
        let b = self.cursor - self.pivot;
        if a.length_squared() < 1e-8 || b.length_squared() < 1e-8 {
            return 0.0;
        }
        wrap_angle(b.y.atan2(b.x) - a.y.atan2(a.x))
    }

    /// Scale factors (x, y) in the bone's local axes.
    pub fn scale_factors(&self) -> Vec2 {
        let f = self.numeric.value().unwrap_or_else(|| {
            let a = (self.start - self.pivot).length();
            let b = (self.cursor - self.pivot).length();
            if a < 1e-4 { 1.0 } else { b / a }
        });
        match self.lock {
            None => Vec2::splat(f),
            Some(l) if l.axis == Axis::X => Vec2::new(f, 1.0),
            Some(_) => Vec2::new(1.0, f),
        }
    }

    /// Absolute new rest transforms for the current cursor / typed value.
    pub fn results(&self) -> Vec<(BoneId, Transform2D)> {
        let mut out = Vec::with_capacity(self.targets.len());
        for t in &self.targets {
            let new = match self.op {
                Op::Grab => self.apply_grab(t),
                Op::Rotate => self.apply_rotate(t),
                Op::Scale => self.apply_scale(t),
            };
            out.push((t.bone, new.unwrap_or(t.orig)));
        }
        out
    }

    fn with_origin(t: &Target, origin: Vec2) -> Affine3A {
        let mut a = t.world;
        a.translation.x = origin.x;
        a.translation.y = origin.y;
        a
    }

    fn apply_grab(&self, t: &Target) -> Option<Transform2D> {
        let d = self.grab_delta(t);
        if d == Vec2::ZERO {
            return Some(t.orig);
        }
        let l = t.to_local(&Self::with_origin(t, t.origin() + d))?;
        Some(Transform2D {
            x: l.x,
            y: l.y,
            ..t.orig
        })
    }

    fn apply_rotate(&self, t: &Target) -> Option<Transform2D> {
        let ang = self.rotate_angle();
        if ang == 0.0 {
            return Some(t.orig);
        }
        let r = Mat2::from_angle(ang);
        let lin = petunia_core::math::linear_2d(&t.world);
        let origin = t.origin();
        let new_origin = self.pivot + r * (origin - self.pivot);
        let desired = petunia_core::math::affine_from_2d(r * lin, new_origin);
        let new_l = t.to_local(&desired)?;
        let old_l = t.to_local(&t.world)?;
        let mut delta = wrap_angle(new_l.rotation - old_l.rotation);
        // Keep multi-turn typed values (720 degrees) when the local sweep matches.
        if wrap_angle(ang - delta).abs() < 1e-3 {
            delta = ang;
        }
        let moved = new_origin != origin;
        Some(Transform2D {
            x: if moved { new_l.x } else { t.orig.x },
            y: if moved { new_l.y } else { t.orig.y },
            rotation: t.orig.rotation + delta,
            ..t.orig
        })
    }

    /// World-space matrix that scales along the locked axis (global axis, or
    /// the bone's own axis for a local lock) and is the identity otherwise.
    fn lock_matrix(&self, t: &Target) -> Mat2 {
        let f = self.scale_factors();
        let (dir, k) = match self.lock {
            None => return Mat2::from_diagonal(f),
            Some(AxisLock {
                axis,
                space: AxisSpace::Global,
            }) => (if axis == Axis::X { Vec2::X } else { Vec2::Y }, f),
            Some(AxisLock {
                axis,
                space: AxisSpace::Local,
            }) => (t.local_axis(axis), f),
        };
        let k = if self.lock.is_some_and(|l| l.axis == Axis::X) {
            k.x
        } else {
            k.y
        };
        Mat2::IDENTITY + Mat2::from_cols(dir * dir.x, dir * dir.y) * (k - 1.0)
    }

    fn apply_scale(&self, t: &Target) -> Option<Transform2D> {
        let f = self.scale_factors();
        let m = self.lock_matrix(t);
        let origin = t.origin();
        let new_origin = self.pivot + m * (origin - self.pivot);
        let global = matches!(
            self.lock,
            Some(AxisLock {
                space: AxisSpace::Global,
                ..
            })
        );
        if global {
            // Stretch the bone's world linear part along the world axis, then
            // decompose back into the local transform.
            let lin = petunia_core::math::linear_2d(&t.world);
            let desired = petunia_core::math::affine_from_2d(m * lin, new_origin);
            let l = t.to_local(&desired)?;
            return Some(Transform2D {
                x: if new_origin != origin { l.x } else { t.orig.x },
                y: if new_origin != origin { l.y } else { t.orig.y },
                rotation: t.orig.rotation + wrap_angle(l.rotation - t.orig.rotation),
                scale_x: l.scale_x,
                scale_y: l.scale_y,
                shear_x: l.shear_x,
                shear_y: l.shear_y,
            });
        }
        let mut out = Transform2D {
            scale_x: t.orig.scale_x * f.x,
            scale_y: t.orig.scale_y * f.y,
            ..t.orig
        };
        if new_origin != origin {
            let l = t.to_local(&Self::with_origin(t, new_origin))?;
            out.x = l.x;
            out.y = l.y;
        }
        Some(out)
    }

    /// Status bar text, e.g. `Grab  X: 12.0  Y: -3.0  [global X]  Input: 12_`.
    pub fn status(&self) -> String {
        let mut s = match self.op {
            Op::Grab => {
                let d = self
                    .targets
                    .first()
                    .map_or(Vec2::ZERO, |t| self.grab_delta(t));
                format!("Grab  X: {:.1}  Y: {:.1}", d.x, d.y)
            }
            Op::Rotate => format!("Rotate  {:.1}\u{b0}", self.rotate_angle().to_degrees()),
            Op::Scale => {
                let f = self.scale_factors();
                format!("Scale  X: {:.3}  Y: {:.3}", f.x, f.y)
            }
        };
        if let Some(l) = self.lock {
            let space = match l.space {
                AxisSpace::Global => "global",
                AxisSpace::Local => "local",
            };
            let axis = if l.axis == Axis::X { "X" } else { "Y" };
            s.push_str(&format!("  [{space} {axis}]"));
        }
        if !self.numeric.is_empty() {
            s.push_str(&format!("  Input: {}_", self.numeric.text()));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_input() {
        let mut n = Numeric::default();
        assert!(n.value().is_none());
        for c in "12.5".chars() {
            assert!(n.push(c));
        }
        assert!(!n.push('.'));
        assert_eq!(n.value(), Some(12.5));
        n.push('-');
        assert_eq!(n.value(), Some(-12.5));
        n.push('-');
        n.backspace();
        n.backspace();
        n.backspace();
        assert_eq!(n.text(), "1");
        n.backspace();
        n.push('-');
        assert!(n.value().is_none());
        assert!(!n.push('x'));
    }

    #[test]
    fn axis_cycle() {
        let (doc, _) = crate::demo::demo_document();
        let sk = doc.skeletons.values().next().unwrap();
        let sel: BTreeSet<_> = [sk.root_bone].into();
        let mut m = ModalSession::begin(sk, &sel, Op::Grab, Vec2::ZERO).unwrap();
        let g = |a| {
            Some(AxisLock {
                axis: a,
                space: AxisSpace::Global,
            })
        };
        m.handle(ModalEvent::Axis(Axis::X));
        assert_eq!(m.lock, g(Axis::X));
        m.handle(ModalEvent::Axis(Axis::X));
        assert_eq!(m.lock.unwrap().space, AxisSpace::Local);
        m.handle(ModalEvent::Axis(Axis::Y));
        assert_eq!(m.lock, g(Axis::Y));
        m.handle(ModalEvent::Axis(Axis::Y));
        m.handle(ModalEvent::Axis(Axis::Y));
        assert_eq!(m.lock, None);
    }

    fn rotated_root_session(op: Op, rot: f32) -> (Skeleton, ModalSession) {
        let (doc, _) = crate::demo::demo_document();
        let mut sk = doc.skeletons.values().next().unwrap().clone();
        let root = sk.root_bone;
        let mut t = rest_2d(&sk, root).unwrap();
        t.rotation = rot;
        sk.bones.get_mut(&root).unwrap().rest = petunia_core::skeleton::LocalTransform::D2(t);
        let sel: BTreeSet<_> = [root].into();
        let m = ModalSession::begin(&sk, &sel, op, Vec2::ZERO).unwrap();
        (sk, m)
    }

    #[test]
    fn global_scale_lock_stretches_along_world_axis() {
        let (sk, mut m) = rotated_root_session(Op::Scale, std::f32::consts::FRAC_PI_2);
        let root = sk.root_bone;
        let t0 = rest_2d(&sk, root).unwrap();
        m.handle(ModalEvent::Axis(Axis::X));
        m.handle(ModalEvent::Char('2'));
        let (_, t) = m.results()[0];
        // The root's local Y axis points along world -X, so world-X stretch is local Y.
        assert!((t.scale_y - 2.0 * t0.scale_y).abs() < 1e-4, "{t:?}");
        assert!((t.scale_x - t0.scale_x).abs() < 1e-4, "{t:?}");
        assert!((t.rotation - t0.rotation).abs() < 1e-4, "{t:?}");
        // Local lock stretches the bone's own X instead.
        m.handle(ModalEvent::Axis(Axis::X));
        let (_, t) = m.results()[0];
        assert!((t.scale_x - 2.0 * t0.scale_x).abs() < 1e-4, "{t:?}");
        assert!((t.scale_y - t0.scale_y).abs() < 1e-4, "{t:?}");
    }

    #[test]
    fn rotate_ignores_axis_keys() {
        let (_, mut m) = rotated_root_session(Op::Rotate, 0.0);
        m.handle(ModalEvent::Axis(Axis::X));
        assert_eq!(m.lock, None);
        assert!(!m.status().contains("global"));
    }

    #[test]
    fn bone_with_unposeable_parent_is_skipped() {
        let (doc, _) = crate::demo::demo_document();
        let mut sk = doc.skeletons.values().next().unwrap().clone();
        let ids: Vec<BoneId> = sk.bones.keys().copied().collect();
        let broken = ids.iter().copied().find(|b| *b != sk.root_bone).unwrap();
        let missing: BoneId = petunia_core::id::IdGen::from_entropy().mint();
        sk.bones.get_mut(&broken).unwrap().parent = Some(missing);
        let sel: BTreeSet<_> = [broken, sk.root_bone].into();
        let m = ModalSession::begin(&sk, &sel, Op::Grab, Vec2::ZERO).unwrap();
        assert_eq!(m.targets.len(), 1);
        assert_eq!(m.targets[0].bone, sk.root_bone);
        let only: BTreeSet<_> = [broken].into();
        assert!(ModalSession::begin(&sk, &only, Op::Grab, Vec2::ZERO).is_none());
    }
}
