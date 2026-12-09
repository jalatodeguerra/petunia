//! Pointer and key handling of the mesh sub-modes. The session offers every input event here
//! before the general router; an event handled here (`true`) does not reach it.
//!
//! Mesh edit: click selects a vertex, drag from empty space box-selects, drag from a vertex
//! moves the selection, G R S X A T keys, Ctrl+click adds a vertex (Ctrl+Shift+click on the
//! outline). Weights: press and drag paints. Hitbox drawing: clicks add points.

use std::collections::BTreeSet;

use glam::Vec2;

use crate::editor::{Editor, PICK_TOLERANCE_PX};
use crate::input::{Button, InputEvent, Key};
use crate::mesh_edit::{Drag, MeshMode};
use crate::modal::{Axis, ModalEvent, Op};

/// Pointer movement (screen pixels) before a press on a vertex becomes a drag.
const DRAG_PX: f32 = 4.0;

#[derive(Clone, Copy, Debug)]
pub struct MeshCtx {
    pub text_focus: bool,
    pub pointer_in_viewport: bool,
}

impl Editor {
    /// Whether a mesh gesture (vertex operator, stroke, drag) is running.
    pub fn mesh_busy(&self) -> bool {
        self.mesh.modal.is_some() || self.mesh.stroke.is_some() || self.mesh.drag.is_some()
    }

    /// The vertex under `world` (within the pick tolerance), among the target's skinned vertices.
    pub fn pick_vertex(&self, world: Vec2) -> Option<u32> {
        let s = self.target_skinned()?;
        let tol = PICK_TOLERANCE_PX / self.camera.scale;
        s.positions
            .iter()
            .enumerate()
            .map(|(i, p)| (p.distance(world), i))
            .filter(|(d, _)| *d <= tol)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, i)| i as u32)
    }

    fn near_hull_edge(&self, world: Vec2) -> bool {
        let (Some((_, parts)), Some(s)) = (self.target_mesh(), self.target_skinned()) else {
            return false;
        };
        let h = parts.hull as usize;
        if h < 3 || self.mesh.hitbox.is_some() {
            return false;
        }
        let tol = PICK_TOLERANCE_PX * 1.5 / self.camera.scale;
        (0..h).any(|i| {
            crate::picking::point_segment_distance(world, s.positions[i], s.positions[(i + 1) % h])
                <= tol
        })
    }

    fn select_in_box(&mut self, a: Vec2, b: Vec2, extend: bool) {
        let (lo, hi) = (a.min(b), a.max(b));
        let Some(s) = self.target_skinned() else {
            return;
        };
        let hit: BTreeSet<u32> = s
            .positions
            .iter()
            .enumerate()
            .filter(|(_, p)| p.cmpge(lo).all() && p.cmple(hi).all())
            .map(|(i, _)| i as u32)
            .collect();
        if extend {
            self.mesh.selected.extend(hit);
        } else {
            self.mesh.selected = hit;
        }
    }

    /// Offer an input event to the mesh sub-mode. Returns whether it was handled.
    pub fn mesh_input(&mut self, ev: &InputEvent, ctx: MeshCtx) -> bool {
        self.mesh.pointer_in_viewport = ctx.pointer_in_viewport;
        let active = self.mesh.mode != MeshMode::Off;
        if !active && self.mesh.modal.is_none() {
            return false;
        }
        if self.modal.is_some() {
            return false;
        }
        match *ev {
            InputEvent::PointerMoved(p) => {
                let world = self.cursor_world(p);
                self.mesh.cursor = Some(world);
                if self.mesh.modal.is_some() {
                    self.vertex_modal_cursor(world);
                    return true;
                }
                if self.mesh.stroke.is_some() {
                    let pr = self.mesh.pressure;
                    self.stroke_point(world, pr);
                    return true;
                }
                match self.mesh.drag {
                    Some(Drag::Box { start, extend, .. }) => {
                        self.mesh.drag = Some(Drag::Box {
                            start,
                            cur: world,
                            extend,
                        });
                        true
                    }
                    Some(Drag::Tweak { start_screen, .. }) => {
                        if p.distance(start_screen) > DRAG_PX {
                            let start_world = self.cursor_world(start_screen);
                            self.mesh.drag = None;
                            if self.start_vertex_modal(Op::Grab, start_world, true) {
                                self.vertex_modal_cursor(world);
                            }
                        }
                        true
                    }
                    None => false,
                }
            }
            InputEvent::Button {
                button: Button::Left,
                pressed: true,
                pos,
                mods,
            } => {
                if !ctx.pointer_in_viewport || ctx.text_focus {
                    return false;
                }
                let world = self.cursor_world(pos);
                if self.mesh.modal.is_some() {
                    self.confirm_vertex_modal();
                    return true;
                }
                match self.mesh.mode {
                    MeshMode::Weights => {
                        let pr = self.mesh.pressure;
                        self.begin_stroke(world, pr);
                        true
                    }
                    MeshMode::Edit => {
                        if self.mesh.hitbox_draw.is_some() {
                            let tol = PICK_TOLERANCE_PX / self.camera.scale;
                            self.add_hitbox_draw_point(world, tol);
                            return true;
                        }
                        if mods.ctrl {
                            let on_hull = mods.shift || self.near_hull_edge(world);
                            self.add_vertex_at(world, on_hull);
                            return true;
                        }
                        match self.pick_vertex(world) {
                            Some(i) => {
                                let was = self.mesh.selected.contains(&i);
                                if mods.shift {
                                    if !self.mesh.selected.remove(&i) {
                                        self.mesh.selected.insert(i);
                                    }
                                } else if !was {
                                    self.mesh.selected = BTreeSet::from([i]);
                                }
                                self.mesh.drag = Some(Drag::Tweak {
                                    start_screen: pos,
                                    vertex: i,
                                    shift: mods.shift,
                                });
                            }
                            None => {
                                self.mesh.drag = Some(Drag::Box {
                                    start: world,
                                    cur: world,
                                    extend: mods.shift,
                                });
                            }
                        }
                        true
                    }
                    MeshMode::Off => false,
                }
            }
            InputEvent::Button {
                button: Button::Left,
                pressed: false,
                ..
            } => {
                if self.mesh.modal.as_ref().is_some_and(|m| m.drag) {
                    self.confirm_vertex_modal();
                    return true;
                }
                if self.mesh.stroke.is_some() {
                    self.end_stroke();
                    return true;
                }
                match self.mesh.drag.take() {
                    Some(Drag::Box { start, cur, extend }) => {
                        let tiny = start.distance(cur) * self.camera.scale < DRAG_PX;
                        if tiny {
                            if !extend {
                                self.mesh.selected.clear();
                            }
                        } else {
                            self.select_in_box(start, cur, extend);
                        }
                        true
                    }
                    Some(Drag::Tweak { vertex, shift, .. }) => {
                        // A click without a move on a selected vertex selects just that one.
                        if !shift {
                            self.mesh.selected = BTreeSet::from([vertex]);
                        }
                        true
                    }
                    None => false,
                }
            }
            InputEvent::Button {
                button: Button::Right,
                pressed: true,
                ..
            } => {
                if self.mesh.modal.is_some() {
                    self.cancel_vertex_modal();
                    true
                } else if self.mesh.stroke.is_some() {
                    self.cancel_stroke();
                    true
                } else if let Some((_, pts)) = self.mesh.hitbox_draw.as_mut() {
                    pts.pop();
                    true
                } else {
                    false
                }
            }
            InputEvent::Text(c) => {
                if self.mesh.modal.is_some() && !ctx.text_focus {
                    if matches!(c, '0'..='9' | '.' | '-') {
                        self.vertex_modal_event(ModalEvent::Char(c));
                    }
                    return true;
                }
                false
            }
            InputEvent::Key { key, mods } => {
                if ctx.text_focus {
                    return false;
                }
                if self.mesh.modal.is_some() {
                    match key {
                        Key::Escape => self.cancel_vertex_modal(),
                        Key::Enter => self.confirm_vertex_modal(),
                        Key::Backspace => self.vertex_modal_event(ModalEvent::Backspace),
                        Key::Char('x') if !mods.ctrl && !mods.alt => {
                            self.vertex_modal_event(ModalEvent::Axis(Axis::X));
                        }
                        Key::Char('y') if !mods.ctrl && !mods.alt => {
                            self.vertex_modal_event(ModalEvent::Axis(Axis::Y));
                        }
                        _ => {}
                    }
                    return true;
                }
                if self.mesh.stroke.is_some() {
                    if key == Key::Escape {
                        self.cancel_stroke();
                    }
                    return true;
                }
                if self.mesh.drag.is_some() {
                    if key == Key::Escape {
                        self.mesh.drag = None;
                    }
                    return true;
                }
                if self.mesh.hitbox_draw.is_some() {
                    match key {
                        Key::Enter => self.finish_hitbox_draw(),
                        Key::Escape => self.cancel_hitbox_draw(),
                        _ => return false,
                    }
                    return true;
                }
                if mods.ctrl || self.mesh.mode != MeshMode::Edit || !ctx.pointer_in_viewport {
                    return false;
                }
                let cursor = self
                    .mesh
                    .cursor
                    .unwrap_or_else(|| self.cursor_world(self.view.center));
                match key {
                    Key::Char('g') if !mods.alt => {
                        self.start_vertex_modal(Op::Grab, cursor, false);
                    }
                    Key::Char('r') if !mods.alt => {
                        self.start_vertex_modal(Op::Rotate, cursor, false);
                    }
                    Key::Char('s') if !mods.alt => {
                        self.start_vertex_modal(Op::Scale, cursor, false);
                    }
                    Key::Char('x') | Key::Delete => self.delete_selected_vertices(),
                    Key::Char('a') if mods.alt => self.select_no_vertices(),
                    Key::Char('a') => self.select_all_vertices(),
                    Key::Char('t') => self.retriangulate_mesh(),
                    Key::Char('i') if self.mode == crate::anim::EditorMode::Animate => {
                        if mods.alt {
                            self.delete_deform_key();
                        } else {
                            self.insert_deform_key();
                        }
                    }
                    Key::Escape => self.mesh.selected.clear(),
                    _ => return false,
                }
                true
            }
            _ => false,
        }
    }
}
