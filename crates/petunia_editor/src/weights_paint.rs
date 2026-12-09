//! Binding, automatic weights and weight painting on the target mesh. Every user action is one
//! undo step: bind is one `SetMeshBind`, an automatic-weights run one `SetWeights` (inside a
//! transaction with the bind when the mesh had none), and a brush stroke one transaction that
//! pushes only the vertices each dab changed.

use std::collections::BTreeSet;

use glam::Vec2;
use petunia_core::doc::Command;
use petunia_core::id::BoneId;
use petunia_core::skeleton::VertexWeights;
use petunia_paint::{BrushEngine, BrushParams, Falloff, StrokePoint};
use petunia_weights::{
    AutoWeightOptions, MeshData, MeshRef, WeightBrushTarget, WeightPaintMode, plan_auto_weights,
};

use crate::anim::EditorMode;
use crate::editor::Editor;
use crate::mesh_edit::{BrushMode, FalloffKind, MeshTarget};

/// A weight stroke in progress.
pub struct Stroke {
    target: WeightBrushTarget,
    engine: BrushEngine,
    mesh: MeshRef,
    /// What the open transaction has already applied, per vertex. Each dab pushes only the
    /// vertices that differ from this, so the journal grows with the stroke, not with its square.
    sent: std::collections::BTreeMap<u32, VertexWeights>,
    /// The first command (which may also capture the bind pose) has been pushed.
    started: bool,
}

impl std::fmt::Debug for Stroke {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Stroke")
    }
}

impl Editor {
    pub(crate) fn mesh_ref(&self, t: MeshTarget) -> Option<MeshRef> {
        let sk = self.skeleton()?;
        Some(MeshRef {
            skeleton: self.skeleton,
            skin: self.edit_skin_of(sk),
            slot: t.slot,
            attachment: t.att,
        })
    }

    /// The target mesh, when weights can be edited (a mesh, in Setup mode).
    fn weight_target(&mut self) -> Option<(MeshTarget, MeshRef)> {
        if self.modal.is_some()
            || self.mesh.modal.is_some()
            || self.mesh.stroke.is_some()
            || self.history.in_transaction()
        {
            return None;
        }
        if self.mode == EditorMode::Animate {
            self.message = "Switch to Setup mode to bind and weight a mesh".into();
            return None;
        }
        let Some((t, _)) = self.target_mesh() else {
            self.message = "Select a layer with a mesh first (Convert to mesh)".into();
            return None;
        };
        Some((t, self.mesh_ref(t)?))
    }

    /// Capture the bind pose of the selected bones (one undo step).
    pub fn bind_to_selected_bones(&mut self) {
        let Some((_, mesh)) = self.weight_target() else {
            return;
        };
        let bones: BTreeSet<BoneId> = self.selection.bones.clone();
        if bones.is_empty() {
            self.message = "Select the bones to bind to first".into();
            return;
        }
        let data = match MeshData::read(&self.doc, mesh) {
            Ok(d) => d,
            Err(e) => {
                self.message = format!("Bind failed: {e}");
                return;
            }
        };
        match data.bind_command(&self.doc, &bones) {
            None => self.message = "The mesh is already bound to these bones".into(),
            Some(cmd) => match self.history.execute(&mut self.doc, cmd) {
                Ok(_) => self.message = format!("Bound the mesh to {} bones", bones.len()),
                Err(e) => self.message = format!("Bind failed: {e}"),
            },
        }
    }

    /// Automatic weights from the bone layout (one undo step). Options come from the mesh state:
    /// selected vertices only, selected bones only, locked bones kept.
    pub fn auto_weights(&mut self) {
        let Some((_, mesh)) = self.weight_target() else {
            return;
        };
        let mut opts = AutoWeightOptions {
            locked_bones: self.mesh.locked.clone(),
            ..AutoWeightOptions::default()
        };
        if self.mesh.auto_selected_vertices {
            if self.mesh.selected.is_empty() {
                self.message =
                    "Auto weights: select vertices first (or turn off Selected vertices only)"
                        .into();
                return;
            }
            opts.selected_vertices = Some(self.mesh.selected.clone());
        }
        if self.mesh.auto_selected_bones {
            if self.selection.bones.is_empty() {
                self.message =
                    "Auto weights: select bones first (or turn off Selected bones only)".into();
                return;
            }
            opts.selected_bones = Some(self.selection.bones.clone());
        }
        match plan_auto_weights(&self.doc, mesh, &opts) {
            Err(e) => self.message = format!("Auto weights failed: {e}"),
            Ok(plan) => {
                let Some(cmd) = plan.command else {
                    self.message = "Auto weights: nothing changed".into();
                    return;
                };
                match self.history.execute(&mut self.doc, cmd) {
                    Ok(_) => {
                        self.message = if plan.fallback.is_empty() {
                            format!("Auto weights: {} vertices weighted", plan.changed)
                        } else {
                            format!(
                                "Auto weights: {} vertices weighted, {} used the nearest-bone fallback ({})",
                                plan.changed,
                                plan.fallback.len(),
                                preview(&plan.fallback)
                            )
                        };
                    }
                    Err(e) => self.message = format!("Auto weights failed: {e}"),
                }
            }
        }
    }

    /// Clear all weights: every vertex follows the slot bone again (one undo step).
    pub fn reset_weights(&mut self) {
        let Some((_, mesh)) = self.weight_target() else {
            return;
        };
        let Ok(data) = MeshData::read(&self.doc, mesh) else {
            return;
        };
        let changes: Vec<_> = data
            .weights
            .iter()
            .enumerate()
            .filter(|(_, w)| !w.0.is_empty())
            .map(|(i, _)| (i as u32, petunia_core::skeleton::VertexWeights::default()))
            .collect();
        if changes.is_empty() {
            self.message = "The mesh has no weights".into();
            return;
        }
        let cmd = data.set_weights(changes);
        match self.history.execute(&mut self.doc, cmd) {
            Ok(_) => self.message = "Reset the weights".into(),
            Err(e) => self.message = format!("Reset failed: {e}"),
        }
    }

    pub fn toggle_bone_lock(&mut self, bone: BoneId) {
        if !self.mesh.locked.remove(&bone) {
            self.mesh.locked.insert(bone);
        }
    }

    // ----- brush -----

    fn brush_params(&self, pen: bool) -> BrushParams {
        let b = &self.mesh.brush;
        BrushParams {
            size: b.size.max(1.0),
            spacing: 0.12,
            hardness: 0.0,
            falloff: match b.falloff {
                FalloffKind::Hard => Falloff::Hard,
                FalloffKind::Linear => Falloff::Linear,
                FalloffKind::Smooth => Falloff::Smooth,
            },
            opacity: b.strength.clamp(0.0, 1.0),
            pressure_size: 0.0,
            // A mouse reports 1, so this only changes a pen stroke.
            pressure_opacity: if pen { 1.0 } else { 0.0 },
            pressure_gamma: 1.0,
        }
    }

    /// Press: start a stroke at `world` (one history transaction).
    pub fn begin_stroke(&mut self, world: Vec2, pressure: f32) {
        let Some((t, mesh)) = self.weight_target() else {
            return;
        };
        let Some(bone) = self
            .selection
            .active
            .filter(|b| self.skeleton().is_some_and(|s| s.bones.contains_key(b)))
        else {
            self.message = "Select the bone to paint first (click it in the Bones list)".into();
            return;
        };
        if self.mesh.locked.contains(&bone) {
            self.message = "This bone is locked: unlock it to paint its weights".into();
            return;
        }
        let Some(skinned) = self.target_skinned() else {
            return;
        };
        let mode = match self.mesh.brush.mode {
            BrushMode::Add => WeightPaintMode::Add,
            BrushMode::Subtract => WeightPaintMode::Subtract,
            BrushMode::Replace => WeightPaintMode::Replace,
            BrushMode::Smooth => WeightPaintMode::Smooth,
        };
        let value = if self.mesh.brush.mode == BrushMode::Replace {
            self.mesh.brush.weight
        } else {
            1.0
        };
        let built = WeightBrushTarget::from_document(&self.doc, mesh, bone, mode)
            .and_then(|t| t.with_positions(skinned.positions))
            .map(|t| t.with_locked(self.mesh.locked.clone()).with_value(value));
        let target = match built {
            Ok(t) => t,
            Err(e) => {
                self.message = format!("Weight paint failed: {e}");
                return;
            }
        };
        let _ = t;
        let engine = BrushEngine::new(self.brush_params(pressure < 0.999));
        self.history.begin_transaction("Paint weights");
        self.mesh.stroke = Some(Stroke {
            target,
            engine,
            mesh,
            sent: Default::default(),
            started: false,
        });
        self.stroke_point(world, pressure);
    }

    /// Move: add a point to the running stroke and show the result.
    pub fn stroke_point(&mut self, world: Vec2, pressure: f32) {
        let Some(mut stroke) = self.mesh.stroke.take() else {
            return;
        };
        let Stroke { target, engine, .. } = &mut stroke;
        engine.add_point(
            target,
            StrokePoint::with_pressure(world, pressure.clamp(0.0, 1.0)),
        );
        let delta = stroke_delta(&stroke.target.changed(), &stroke.sent, |v| {
            stroke.target.original(v)
        });
        if !delta.is_empty() {
            let cmd = if stroke.started {
                Ok(Some(Command::SetWeights {
                    skeleton: stroke.mesh.skeleton,
                    skin: stroke.mesh.skin,
                    slot: stroke.mesh.slot,
                    attachment: stroke.mesh.attachment,
                    changes: delta.clone(),
                }))
            } else {
                // The first change may also have to capture the bind pose.
                stroke.target.finish(&self.doc)
            };
            match cmd {
                Ok(Some(cmd)) => {
                    stroke.started = true;
                    self.push_stroke_cmd(cmd);
                    stroke.sent.extend(delta);
                }
                Ok(None) => {}
                Err(e) => self.message = format!("Weight paint failed: {e}"),
            }
        }
        self.mesh.stroke = Some(stroke);
    }

    fn push_stroke_cmd(&mut self, cmd: Command) {
        if let Err(e) = self.history.push_to_transaction(&mut self.doc, cmd) {
            self.message = format!("Weight paint failed: {e}");
        }
    }

    /// Release: commit the stroke as one undo step (nothing when it changed no vertex).
    pub fn end_stroke(&mut self) {
        let Some(stroke) = self.mesh.stroke.take() else {
            return;
        };
        if stroke.target.changed().is_empty() {
            let _ = self.history.cancel_transaction(&mut self.doc);
        } else {
            self.history.commit_transaction();
        }
    }

    /// Esc: throw the stroke away.
    pub fn cancel_stroke(&mut self) {
        if self.mesh.stroke.take().is_some()
            && let Err(e) = self.history.cancel_transaction(&mut self.doc)
        {
            self.message = format!("Cancel failed: {e}");
        }
    }
}

/// What a dab must send: vertices whose weights differ from what was already sent, plus the
/// original weights of vertices sent earlier that have since been painted back to how they
/// started (they no longer appear in `changed`). Ascending by vertex.
fn stroke_delta<'a>(
    changed: &[(u32, VertexWeights)],
    sent: &std::collections::BTreeMap<u32, VertexWeights>,
    original: impl Fn(u32) -> Option<&'a VertexWeights>,
) -> Vec<(u32, VertexWeights)> {
    let mut delta: Vec<(u32, VertexWeights)> = changed
        .iter()
        .filter(|(v, w)| sent.get(v) != Some(w))
        .cloned()
        .collect();
    for (v, was) in sent {
        if changed.binary_search_by_key(v, |(c, _)| *c).is_ok() {
            continue;
        }
        if let Some(orig) = original(*v)
            && orig != was
        {
            delta.push((*v, orig.clone()));
        }
    }
    delta.sort_by_key(|(v, _)| *v);
    delta
}

fn preview(v: &[u32]) -> String {
    let head: Vec<String> = v.iter().take(6).map(|i| i.to_string()).collect();
    if v.len() > 6 {
        format!("vertices {}, ...", head.join(", "))
    } else {
        format!("vertices {}", head.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use petunia_core::id::{BoneId, Id};
    use std::collections::BTreeMap;
    use std::num::NonZeroU64;

    fn w(bone: u64, x: f32) -> VertexWeights {
        VertexWeights(vec![(BoneId::from_raw(NonZeroU64::new(bone).unwrap()), x)])
    }

    #[test]
    fn a_vertex_painted_back_to_its_original_is_reverted_once() {
        let originals = [w(1, 1.0), w(1, 1.0), w(1, 1.0)];
        // Vertex 0 was sent as painted; vertex 1 is still painted; vertex 2 was never touched.
        let sent = BTreeMap::from([(0, w(2, 0.5)), (1, w(2, 0.4))]);
        let changed = vec![(1, w(2, 0.4))];
        let delta = stroke_delta(&changed, &sent, |v| originals.get(v as usize));
        assert_eq!(delta, vec![(0, w(1, 1.0))]);
        // Once the revert is recorded as sent, nothing repeats.
        let mut sent = sent;
        sent.extend(delta);
        assert!(stroke_delta(&changed, &sent, |v| originals.get(v as usize)).is_empty());
        // Painting it again afterwards is sent normally.
        let changed = vec![(0, w(2, 0.3)), (1, w(2, 0.4))];
        let delta = stroke_delta(&changed, &sent, |v| originals.get(v as usize));
        assert_eq!(delta, vec![(0, w(2, 0.3))]);
    }
}
