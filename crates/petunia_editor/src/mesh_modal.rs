//! G / R / S on selected mesh vertices (or hitbox points), with the same keymap as the bone
//! operators: axis lock keys, typed numbers, Enter / left click confirms, Esc / right click
//! cancels.
//!
//! Setup mode writes the vertices (one `SetAttachment` in an open transaction, so the gesture is
//! one undo step). Animate mode writes deform offsets instead: a key at the playhead with
//! auto-key on, a pending edit (shown until the playhead moves, keyed with `I`) with it off.
//! The world-space motion is mapped back to attachment-local space through each vertex's
//! skinning Jacobian, so it is exact for weighted meshes too.

use glam::{Mat2, Vec2};
use petunia_core::clip::{KeyValue, Keyframe, Track, TrackTarget};
use petunia_core::doc::Command;
use petunia_core::skeleton::Attachment;

use crate::anim::EditorMode;
use crate::editor::Editor;
use crate::mesh_edit::{MeshParts, MeshTarget, PendingDeform};
use crate::modal::{Axis, ModalEvent, Numeric, Op};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum To {
    /// Setup mode: the mesh vertices.
    Rest,
    /// Setup mode: the active hitbox's points.
    Hitbox,
    /// Animate mode with auto-key: a deform key at the playhead.
    Keys,
    /// Animate mode without auto-key: a pending deform edit.
    Pending,
}

#[derive(Clone, Copy, Debug)]
struct Item {
    idx: usize,
    /// World position when the operator started.
    p0: Vec2,
    /// Maps a world delta to a local delta.
    jinv: Mat2,
}

#[derive(Clone, Debug)]
pub struct VertexModal {
    pub op: Op,
    pub pivot: Vec2,
    pub start: Vec2,
    pub cursor: Vec2,
    pub lock: Option<Axis>,
    pub numeric: Numeric,
    /// Started by dragging a vertex with the mouse (a left click release confirms).
    pub drag: bool,
    items: Vec<Item>,
    to: To,
    target: MeshTarget,
    /// Mesh at the start (Rest), or `None`.
    parts: Option<MeshParts>,
    /// Hitbox points at the start (Hitbox).
    points: Vec<Vec2>,
    /// Deform offsets at the start (Keys, Pending).
    base: Vec<Vec2>,
    backup: Option<PendingDeform>,
    clip: Option<petunia_core::id::ClipId>,
}

impl VertexModal {
    pub fn op(&self) -> Op {
        self.op
    }

    fn delta(&self) -> Vec2 {
        let raw = self.cursor - self.start;
        let typed = self.numeric.value();
        match self.lock {
            None => typed.map_or(raw, |v| Vec2::new(v, 0.0)),
            Some(Axis::X) => Vec2::new(typed.unwrap_or(raw.x), 0.0),
            Some(Axis::Y) => Vec2::new(0.0, typed.unwrap_or(raw.y)),
        }
    }

    /// Rotation in radians, counter-clockwise.
    pub fn angle(&self) -> f32 {
        if let Some(deg) = self.numeric.value() {
            return deg.to_radians();
        }
        let (a, b) = (self.start - self.pivot, self.cursor - self.pivot);
        if a.length_squared() < 1e-8 || b.length_squared() < 1e-8 {
            return 0.0;
        }
        petunia_core::math::wrap_angle(b.y.atan2(b.x) - a.y.atan2(a.x))
    }

    fn factors(&self) -> Vec2 {
        let f = self.numeric.value().unwrap_or_else(|| {
            let (a, b) = (self.start - self.pivot, self.cursor - self.pivot);
            if a.length() < 1e-6 {
                1.0
            } else {
                b.length() / a.length()
            }
        });
        match self.lock {
            None => Vec2::splat(f),
            Some(Axis::X) => Vec2::new(f, 1.0),
            Some(Axis::Y) => Vec2::new(1.0, f),
        }
    }

    fn new_world(&self, p0: Vec2) -> Vec2 {
        match self.op {
            Op::Grab => p0 + self.delta(),
            Op::Rotate => {
                let (s, c) = self.angle().sin_cos();
                let d = p0 - self.pivot;
                self.pivot + Vec2::new(c * d.x - s * d.y, s * d.x + c * d.y)
            }
            Op::Scale => self.pivot + (p0 - self.pivot) * self.factors(),
        }
    }

    /// Whether nothing would move.
    fn is_identity(&self) -> bool {
        self.items
            .iter()
            .all(|i| self.new_world(i.p0).distance(i.p0) < 1e-6)
    }

    /// New local position (or offset) of each moved vertex.
    fn results(&self) -> Vec<(usize, Vec2)> {
        self.items
            .iter()
            .map(|i| {
                let base = match self.to {
                    To::Rest => self
                        .parts
                        .as_ref()
                        .map_or(Vec2::ZERO, |p| p.vertices[i.idx]),
                    To::Hitbox => self.points[i.idx],
                    To::Keys | To::Pending => self.base[i.idx],
                };
                (i.idx, base + i.jinv * (self.new_world(i.p0) - i.p0))
            })
            .collect()
    }

    pub fn status(&self) -> String {
        let typed = self.numeric.text();
        match self.op {
            Op::Grab => {
                let d = self.delta();
                format!(
                    "Grab vertices  X: {:.1}  Y: {:.1}{}",
                    d.x,
                    d.y,
                    lock_text(self.lock, typed)
                )
            }
            Op::Rotate => format!(
                "Rotate vertices  {:.1}\u{b0}{}",
                self.angle().to_degrees(),
                if typed.is_empty() {
                    String::new()
                } else {
                    format!("  [{typed}]")
                }
            ),
            Op::Scale => {
                let f = self.factors();
                format!(
                    "Scale vertices  X: {:.3}  Y: {:.3}{}",
                    f.x,
                    f.y,
                    lock_text(self.lock, typed)
                )
            }
        }
    }

    pub fn handle(&mut self, ev: ModalEvent) {
        match ev {
            ModalEvent::Cursor(p) => self.cursor = p,
            ModalEvent::Char(c) => {
                self.numeric.push(c);
            }
            ModalEvent::Backspace => self.numeric.backspace(),
            ModalEvent::Axis(_) if self.op == Op::Rotate => {}
            ModalEvent::Axis(a) => {
                self.lock = if self.lock == Some(a) { None } else { Some(a) };
            }
        }
    }
}

fn lock_text(lock: Option<Axis>, typed: &str) -> String {
    let mut s = String::new();
    match lock {
        Some(Axis::X) => s.push_str("  [X]"),
        Some(Axis::Y) => s.push_str("  [Y]"),
        None => {}
    }
    if !typed.is_empty() {
        s.push_str(&format!("  [{typed}]"));
    }
    s
}

impl Editor {
    /// Start G / R / S on the selected vertices. `cursor` is the pointer in world space.
    pub fn start_vertex_modal(&mut self, op: Op, cursor: Vec2, drag: bool) -> bool {
        if self.modal.is_some() || self.mesh.modal.is_some() || self.history.in_transaction() {
            return false;
        }
        if self.mesh.selected.is_empty() {
            self.message = "Select vertices first".into();
            return false;
        }
        let Some(t) = self.mesh_target() else {
            self.message = "Select a layer with a mesh first".into();
            return false;
        };
        let Some(sk) = self.skin_of_target() else {
            return false;
        };
        let hitbox = self.mesh.hitbox.is_some();
        let animate = self.mode == EditorMode::Animate;
        if hitbox && animate {
            self.message = "Switch to Setup mode to edit hitbox points".into();
            return false;
        }
        let to = if hitbox {
            To::Hitbox
        } else if !animate {
            To::Rest
        } else if self.active_clip_id().is_none() {
            self.message = "Create a clip first".into();
            return false;
        } else if self.anim.auto_key {
            To::Keys
        } else {
            To::Pending
        };
        if animate && self.anim.playing {
            self.pause();
        }
        let items: Vec<Item> = self
            .mesh
            .selected
            .iter()
            .filter_map(|&i| {
                let idx = i as usize;
                let j = *sk.jac.get(idx)?;
                (j.determinant().abs() > 1e-9).then(|| Item {
                    idx,
                    p0: sk.positions[idx],
                    jinv: j.inverse(),
                })
            })
            .collect();
        if items.is_empty() {
            self.message = "Select vertices first".into();
            return false;
        }
        let pivot = items.iter().map(|i| i.p0).sum::<Vec2>() / items.len() as f32;
        let mut m = VertexModal {
            op,
            pivot,
            start: cursor,
            cursor,
            lock: None,
            numeric: Numeric::default(),
            drag,
            items,
            to,
            target: t,
            parts: None,
            points: Vec::new(),
            base: Vec::new(),
            backup: self.mesh.pending.clone(),
            clip: self.active_clip_id(),
        };
        match to {
            To::Rest => m.parts = self.target_mesh().map(|(_, p)| p),
            To::Hitbox => {
                let slot = t.slot;
                let id = self.mesh.hitbox.expect("hitbox");
                let sk = self.skeleton().expect("skeleton");
                if let Some(Attachment::Hitbox { points, .. }) =
                    sk.attachment(self.edit_skin_of(sk), slot, id)
                {
                    m.points = points.clone();
                }
            }
            To::Keys | To::Pending => {
                let frame = self.pose_frame();
                let n = self.target_mesh().map_or(0, |(_, p)| p.vertices.len());
                let mut base = self.display_deform(&frame, t.slot, t.att);
                base.resize(n, Vec2::ZERO);
                m.base = base;
            }
        }
        if matches!(to, To::Rest | To::Hitbox | To::Keys) {
            self.history
                .begin_transaction(format!("{} vertices", op.name()));
        }
        self.mesh.modal = Some(m);
        true
    }

    fn skin_of_target(&self) -> Option<crate::mesh_view::Skinned> {
        let s = self.target_skinned();
        if s.is_none() {
            // Hitboxes and meshes both need a skinned target.
        }
        s
    }

    pub fn vertex_modal_event(&mut self, ev: ModalEvent) {
        let Some(m) = self.mesh.modal.as_mut() else {
            return;
        };
        m.handle(ev);
        self.apply_vertex_modal();
    }

    pub fn vertex_modal_cursor(&mut self, world: Vec2) {
        self.vertex_modal_event(ModalEvent::Cursor(world));
    }

    fn apply_vertex_modal(&mut self) {
        let Some(m) = self.mesh.modal.clone() else {
            return;
        };
        let res = m.results();
        match m.to {
            To::Pending => {
                let mut offs = m.base.clone();
                for (i, v) in res {
                    offs[i] = v;
                }
                if let Some(clip) = m.clip {
                    self.mesh.pending = Some(PendingDeform {
                        clip,
                        time: self.playhead_ticks(),
                        slot: m.target.slot,
                        att: m.target.att,
                        offsets: offs,
                    });
                }
            }
            To::Rest | To::Hitbox | To::Keys => {
                if let Err(e) = self.history.cancel_transaction(&mut self.doc) {
                    self.message = format!("Move failed: {e}");
                    return;
                }
                self.history
                    .begin_transaction(format!("{} vertices", m.op.name()));
                let cmd = match m.to {
                    To::Rest => m.parts.clone().map(|mut p| {
                        for (i, v) in res {
                            p.vertices[i] = v;
                        }
                        self.set_attachment_cmd(m.target, p.into_attachment())
                    }),
                    To::Hitbox => {
                        let mut pts = m.points.clone();
                        for (i, v) in res {
                            pts[i] = v;
                        }
                        self.hitbox_cmd(pts)
                    }
                    _ => {
                        let mut offs = m.base.clone();
                        for (i, v) in res {
                            offs[i] = v;
                        }
                        self.deform_key_cmd(m.target, offs)
                    }
                };
                if let Some(cmd) = cmd
                    && let Err(e) = self.history.push_to_transaction(&mut self.doc, cmd)
                {
                    self.message = format!("Move failed: {e}");
                }
            }
        }
    }

    /// The command that writes a full deform vector as a key at the playhead, keeping the
    /// interpolation of an existing key there.
    pub(crate) fn deform_key_cmd(&self, t: MeshTarget, offsets: Vec<Vec2>) -> Option<Command> {
        let clip_id = self.active_clip_id()?;
        let time = self.playhead_ticks();
        let target = TrackTarget::Deform(t.slot, t.att);
        let existing = self
            .doc
            .clips
            .get(&clip_id)
            .and_then(|c| c.tracks.get(&target))
            .and_then(|tr| match tr {
                Track::Deform(keys) => keys.iter().find(|k| k.time == time).cloned(),
                _ => None,
            });
        let key = match existing {
            Some(k) => Keyframe {
                value: offsets,
                ..k
            },
            None => Keyframe::linear(time, offsets),
        };
        Some(Command::SetKeyframe {
            clip: clip_id,
            target,
            key: KeyValue::Deform(key),
        })
    }

    pub fn confirm_vertex_modal(&mut self) {
        let Some(m) = self.mesh.modal.take() else {
            return;
        };
        match m.to {
            To::Pending => {}
            _ => {
                if m.is_identity() {
                    let _ = self.history.cancel_transaction(&mut self.doc);
                } else {
                    self.history.commit_transaction();
                }
            }
        }
    }

    pub fn cancel_vertex_modal(&mut self) {
        let Some(m) = self.mesh.modal.take() else {
            return;
        };
        match m.to {
            To::Pending => self.mesh.pending = m.backup,
            _ => {
                if let Err(e) = self.history.cancel_transaction(&mut self.doc) {
                    self.message = format!("Cancel failed: {e}");
                }
            }
        }
    }

    /// `I` in Animate mode on a mesh: key the deform at the playhead, from the pending edit if
    /// there is one, else from what is shown. Returns whether a key was written.
    pub fn insert_deform_key(&mut self) -> bool {
        if self.mode != EditorMode::Animate || self.mesh.modal.is_some() {
            return false;
        }
        let Some(t) = self.mesh_target() else {
            return false;
        };
        if self.active_clip_id().is_none() {
            self.message = "Create a clip first".into();
            return false;
        }
        let n = self.target_mesh().map_or(0, |(_, p)| p.vertices.len());
        let frame = self.pose_frame();
        let mut offsets = self.display_deform(&frame, t.slot, t.att);
        offsets.resize(n, Vec2::ZERO);
        self.mesh.pending = None;
        if let Some(cmd) = self.deform_key_cmd(t, offsets) {
            self.run_transaction("Key deform", vec![cmd]);
        }
        true
    }

    /// Alt+I / "Delete key" for the target mesh's deform track at the playhead.
    pub fn delete_deform_key(&mut self) -> bool {
        let Some(t) = self.mesh_target() else {
            return false;
        };
        let (Some(clip), time) = (self.active_clip_id(), self.playhead_ticks()) else {
            return false;
        };
        let target = TrackTarget::Deform(t.slot, t.att);
        let has = self
            .doc
            .clips
            .get(&clip)
            .and_then(|c| c.tracks.get(&target))
            .is_some_and(|tr| matches!(tr, Track::Deform(k) if k.iter().any(|k| k.time == time)));
        if !has {
            return false;
        }
        self.run_transaction(
            "Delete deform key",
            vec![Command::RemoveKeyframe { clip, target, time }],
        );
        true
    }
}
