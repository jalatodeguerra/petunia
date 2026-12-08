//! Weight painting: a [`BrushTarget`] that stamps per-vertex bone weights.

use std::collections::{BTreeMap, BTreeSet};

use glam::Vec2;
use petunia_core::doc::{Command, Document};
use petunia_core::id::BoneId;
use petunia_core::skeleton::VertexWeights;
use petunia_paint::{BrushTarget, Dab};

use crate::mesh::{MeshData, MeshRef, PlanError};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WeightPaintMode {
    /// Raise the active bone's weight by `value * coverage`.
    Add,
    /// Lower the active bone's weight by `value * coverage`.
    Subtract,
    /// Blend the active bone's weight toward `value` by `coverage`.
    Replace,
    /// Blend every vertex under the brush toward the average of itself and its neighbours.
    Smooth,
}

/// Weights below this are dropped while painting.
const PRUNE: f32 = 1e-5;

/// Paints vertex weights of one mesh. Positions are in whatever space the brush points use
/// (bind-pose world space from [`from_document`](Self::from_document), or screen space via
/// [`with_positions`](Self::with_positions)). Locked bones never change; other bones renormalize
/// into the remaining mass. [`finish`](Self::finish) yields one `SetWeights` with only the
/// vertices that changed.
#[derive(Clone, Debug)]
pub struct WeightBrushTarget {
    mesh: Option<MeshData>,
    positions: Vec<Vec2>,
    neighbors: Vec<Vec<u32>>,
    original: Vec<VertexWeights>,
    weights: Vec<VertexWeights>,
    pub bone: BoneId,
    pub mode: WeightPaintMode,
    /// Target weight for add / subtract / replace, `0..=1` (default 1).
    pub value: f32,
    pub locked: BTreeSet<BoneId>,
}

impl WeightBrushTarget {
    /// A target over raw data. `existing` is empty (unweighted) or one entry per vertex.
    pub fn new(
        positions: Vec<Vec2>,
        indices: &[u32],
        existing: &[VertexWeights],
        bone: BoneId,
        mode: WeightPaintMode,
    ) -> Self {
        let n = positions.len();
        let mut nb: Vec<BTreeSet<u32>> = vec![BTreeSet::new(); n];
        for t in indices.chunks_exact(3) {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                if a != b && (a as usize) < n && (b as usize) < n {
                    nb[a as usize].insert(b);
                    nb[b as usize].insert(a);
                }
            }
        }
        let original = if existing.len() == n {
            existing.to_vec()
        } else {
            vec![VertexWeights::default(); n]
        };
        Self {
            mesh: None,
            positions,
            neighbors: nb.into_iter().map(|s| s.into_iter().collect()).collect(),
            weights: original.clone(),
            original,
            bone,
            mode,
            value: 1.0,
            locked: BTreeSet::new(),
        }
    }

    /// A target over a mesh attachment, with vertices in bind-pose world space.
    pub fn from_document(
        doc: &Document,
        mesh: MeshRef,
        bone: BoneId,
        mode: WeightPaintMode,
    ) -> Result<Self, PlanError> {
        let data = MeshData::read(doc, mesh)?;
        if !doc.skeletons[&mesh.skeleton].bones.contains_key(&bone) {
            return Err(PlanError::NotFound(format!("bone {bone}")));
        }
        let mut t = Self::new(
            data.positions.clone(),
            &data.indices,
            &data.weights,
            bone,
            mode,
        );
        t.mesh = Some(data);
        Ok(t)
    }

    /// Replace the vertex positions the brush hits (for example screen-space positions).
    pub fn with_positions(mut self, positions: Vec<Vec2>) -> Self {
        assert_eq!(positions.len(), self.positions.len(), "vertex count");
        self.positions = positions;
        self
    }

    pub fn with_locked(mut self, locked: BTreeSet<BoneId>) -> Self {
        self.locked = locked;
        self
    }

    pub fn with_value(mut self, value: f32) -> Self {
        self.value = value.clamp(0.0, 1.0);
        self
    }

    /// Current (working) weights of every vertex.
    pub fn weights(&self) -> &[VertexWeights] {
        &self.weights
    }

    /// Vertices that differ from the weights the stroke started with, ascending.
    pub fn changed(&self) -> Vec<(u32, VertexWeights)> {
        self.weights
            .iter()
            .zip(&self.original)
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .map(|(i, (a, _))| (i as u32, a.clone()))
            .collect()
    }

    /// End the stroke: one `SetWeights` with only the changed vertices, or `None` if nothing
    /// changed. When built from a document and the mesh's bind pose lacks the painted bone, the
    /// `SetWeights` follows a `SetMeshBind` in a `Transaction`.
    pub fn finish(&self, doc: &Document) -> Option<Command> {
        let changes = self.changed();
        if changes.is_empty() {
            return None;
        }
        self.mesh
            .as_ref()
            .map(|m| m.weights_command(doc, "Paint weights", changes))
    }

    /// Like [`finish`](Self::finish) but without a document: always a bare `SetWeights` for
    /// `mesh`. The mesh's bind pose must already cover every bone used.
    pub fn finish_for(&self, mesh: MeshRef) -> Option<Command> {
        let changes = self.changed();
        if changes.is_empty() {
            return None;
        }
        Some(Command::SetWeights {
            skeleton: mesh.skeleton,
            skin: mesh.skin,
            slot: mesh.slot,
            attachment: mesh.attachment,
            changes,
        })
    }

    fn locked_sum(&self, w: &VertexWeights) -> f32 {
        w.0.iter()
            .filter(|(b, _)| self.locked.contains(b))
            .map(|(_, x)| *x)
            .sum()
    }

    fn stamp_vertex(&self, v: usize, cov: f32) -> Option<VertexWeights> {
        if self.locked.contains(&self.bone) {
            return None;
        }
        let cur = &self.weights[v];
        let free_mass = 1.0 - self.locked_sum(cur);
        if free_mass <= 1e-6 {
            return None;
        }
        let w_b = cur
            .0
            .iter()
            .find(|(b, _)| *b == self.bone)
            .map_or(0.0, |(_, x)| *x);
        let target = match self.mode {
            WeightPaintMode::Add => w_b + self.value * cov,
            WeightPaintMode::Subtract => w_b - self.value * cov,
            WeightPaintMode::Replace => w_b + (self.value - w_b) * cov,
            WeightPaintMode::Smooth => return None,
        }
        .clamp(0.0, free_mass);
        let others: f32 = cur
            .0
            .iter()
            .filter(|(b, _)| *b != self.bone && !self.locked.contains(b))
            .map(|(_, x)| *x)
            .sum();
        let (new_b, scale) = if others <= 1e-9 {
            if self.mode == WeightPaintMode::Subtract {
                return None;
            }
            (free_mass, 0.0)
        } else {
            (target, (free_mass - target) / others)
        };
        let mut out: Vec<(BoneId, f32)> = Vec::with_capacity(cur.0.len() + 1);
        for (b, x) in &cur.0 {
            if *b == self.bone {
                continue;
            }
            let nx = if self.locked.contains(b) {
                *x
            } else {
                x * scale
            };
            if nx > PRUNE {
                out.push((*b, nx));
            }
        }
        if new_b > PRUNE {
            out.push((self.bone, new_b));
        }
        out.sort_by_key(|(b, _)| *b);
        Some(VertexWeights(out).normalized())
    }

    fn smooth_vertex(&self, v: usize, cov: f32) -> Option<VertexWeights> {
        let cur = &self.weights[v];
        let free_mass = 1.0 - self.locked_sum(cur);
        if free_mass <= 1e-6 {
            return None;
        }
        let mut sum: BTreeMap<BoneId, f32> = BTreeMap::new();
        let mut count = 0.0f32;
        for u in std::iter::once(v as u32).chain(self.neighbors[v].iter().copied()) {
            let w = &self.weights[u as usize];
            if w.0.is_empty() {
                continue;
            }
            count += 1.0;
            for (b, x) in &w.0 {
                *sum.entry(*b).or_insert(0.0) += x;
            }
        }
        if count == 0.0 {
            return None;
        }
        let mut free: BTreeMap<BoneId, f32> = BTreeMap::new();
        for (b, s) in &sum {
            if self.locked.contains(b) {
                continue;
            }
            let c = cur.0.iter().find(|(x, _)| x == b).map_or(0.0, |(_, x)| *x);
            free.insert(*b, c + (s / count - c) * cov);
        }
        let total: f32 = free.values().sum();
        if total <= 1e-9 {
            return None;
        }
        let k = free_mass / total;
        let mut out: Vec<(BoneId, f32)> = cur
            .0
            .iter()
            .filter(|(b, _)| self.locked.contains(b))
            .copied()
            .collect();
        out.extend(
            free.into_iter()
                .map(|(b, x)| (b, x * k))
                .filter(|(_, x)| *x > PRUNE),
        );
        out.sort_by_key(|(b, _)| *b);
        Some(VertexWeights(out).normalized())
    }
}

impl BrushTarget for WeightBrushTarget {
    fn stamp(&mut self, dab: &Dab) {
        if dab.radius <= 0.0 {
            return;
        }
        let mut updates: Vec<(usize, VertexWeights)> = Vec::new();
        for v in 0..self.positions.len() {
            let cov = dab.coverage_at(self.positions[v]);
            if cov <= 0.0 {
                continue;
            }
            let new = match self.mode {
                WeightPaintMode::Smooth => self.smooth_vertex(v, cov),
                _ => self.stamp_vertex(v, cov),
            };
            if let Some(n) = new {
                updates.push((v, n));
            }
        }
        // Applied after the scan so a smooth dab reads a consistent snapshot.
        for (v, n) in updates {
            self.weights[v] = n;
        }
    }
}
