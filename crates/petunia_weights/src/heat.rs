//! Automatic weights by heat diffusion on a 2D triangle mesh (Blender-style bone heat).
//!
//! For each free bone `i` this solves `(L + H) w_i = H p_i`, where `L` is the cotangent Laplacian
//! (negative weights clamped to zero so it stays a graph Laplacian), `H` is a diagonal heat taken
//! from each vertex's nearest *visible* bone, and `p_i` is 1 where bone `i` is that nearest bone.
//! The per-vertex results are normalized, tiny weights dropped, and the result is canonical
//! [`VertexWeights`]. Everything the solver cannot handle falls back to inverse-distance binding.

use std::collections::{BTreeMap, BTreeSet};

use glam::Vec2;
use petunia_core::id::BoneId;
use petunia_core::skeleton::VertexWeights;

use crate::sparse::{CsrMatrix, conjugate_gradient};

/// A bone as a line segment in the same space as the mesh vertices (bind pose).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct BoneSegment {
    pub id: BoneId,
    pub head: Vec2,
    pub tail: Vec2,
}

impl BoneSegment {
    /// Closest point of the segment to `p`.
    pub fn closest_point(&self, p: Vec2) -> Vec2 {
        let d = self.tail - self.head;
        let l2 = d.length_squared();
        if l2 <= 1e-20 {
            return self.head;
        }
        self.head + d * ((p - self.head).dot(d) / l2).clamp(0.0, 1.0)
    }

    pub fn distance(&self, p: Vec2) -> f32 {
        self.closest_point(p).distance(p)
    }
}

#[derive(Clone, Debug)]
pub struct AutoWeightOptions {
    /// Only these vertices are written (the solve still sees the whole mesh). `None` = all.
    pub selected_vertices: Option<BTreeSet<u32>>,
    /// Only these bones receive weight; other bones keep whatever weight they already have on
    /// the written vertices. `None` = every bone passed in.
    pub selected_bones: Option<BTreeSet<BoneId>>,
    /// Locked bones keep their existing weights; the free bones share the remaining mass.
    pub locked_bones: BTreeSet<BoneId>,
    /// Weights below this (after normalizing) are dropped.
    pub min_weight: f32,
    /// Bones that never receive weight from [`plan_auto_weights`](crate::plan_auto_weights),
    /// even if named in `selected_bones`. (Unlike `locked_bones`, their existing weights are
    /// not treated as fixed mass.)
    pub exclude_bones: BTreeSet<BoneId>,
}

impl Default for AutoWeightOptions {
    fn default() -> Self {
        Self {
            selected_vertices: None,
            selected_bones: None,
            locked_bones: BTreeSet::new(),
            min_weight: 0.01,
            exclude_bones: BTreeSet::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum WeightError {
    /// No bone is free to receive weight.
    NoBones,
    /// The mesh is unusable (no vertices, bad indices, non-finite or all-coincident points).
    BadMesh(String),
}

impl core::fmt::Display for WeightError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            WeightError::NoBones => write!(f, "no free bones to weight"),
            WeightError::BadMesh(s) => write!(f, "bad mesh: {s}"),
        }
    }
}

impl std::error::Error for WeightError {}

#[derive(Clone, Debug, PartialEq)]
pub struct AutoWeightResult {
    /// Final weights of every vertex (untouched vertices keep their existing weights).
    pub weights: Vec<VertexWeights>,
    /// Only the written vertices whose weights differ from the existing ones, ascending.
    pub changed: Vec<(u32, VertexWeights)>,
    /// Written vertices that were bound by the nearest-bone fallback, ascending.
    pub fallback: Vec<u32>,
}

const CHANGE_EPS: f32 = 1e-6;

fn same_weights(a: &VertexWeights, b: &VertexWeights) -> bool {
    a.0.len() == b.0.len()
        && a.0
            .iter()
            .zip(&b.0)
            .all(|(x, y)| x.0 == y.0 && (x.1 - y.1).abs() <= CHANGE_EPS)
}

fn cross(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

/// Geometry of the usable part of the mesh.
struct MeshInfo {
    /// Non-degenerate triangles.
    tris: Vec<[u32; 3]>,
    /// Edges used by exactly one triangle.
    boundary: Vec<(Vec2, Vec2)>,
    /// Vertex belongs to at least one usable triangle.
    has_tri: Vec<bool>,
    avg_edge: f32,
    diag: f32,
}

fn analyse(positions: &[Vec2], indices: &[u32]) -> Result<MeshInfo, WeightError> {
    if positions.is_empty() {
        return Err(WeightError::BadMesh("no vertices".into()));
    }
    if indices.len() % 3 != 0 {
        return Err(WeightError::BadMesh(
            "index count is not a multiple of 3".into(),
        ));
    }
    if positions.iter().any(|p| !p.is_finite()) {
        return Err(WeightError::BadMesh("non-finite vertex".into()));
    }
    if indices.iter().any(|i| *i as usize >= positions.len()) {
        return Err(WeightError::BadMesh("index out of range".into()));
    }
    let (mut lo, mut hi) = (positions[0], positions[0]);
    for p in positions {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    let diag = (hi - lo).length();
    if diag <= 0.0 {
        return Err(WeightError::BadMesh("all vertices coincide".into()));
    }
    let min_area2 = 1e-9 * diag * diag;
    let mut tris = Vec::new();
    let mut edge_count: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    let mut has_tri = vec![false; positions.len()];
    for t in indices.chunks_exact(3) {
        let (a, b, c) = (t[0], t[1], t[2]);
        if a == b || b == c || a == c {
            continue;
        }
        let (pa, pb, pc) = (
            positions[a as usize],
            positions[b as usize],
            positions[c as usize],
        );
        if cross(pb - pa, pc - pa).abs() <= min_area2 {
            continue;
        }
        tris.push([a, b, c]);
        for v in [a, b, c] {
            has_tri[v as usize] = true;
        }
        for (u, v) in [(a, b), (b, c), (c, a)] {
            *edge_count.entry((u.min(v), u.max(v))).or_insert(0) += 1;
        }
    }
    let mut boundary = Vec::new();
    let mut total = 0.0f32;
    for ((u, v), n) in &edge_count {
        let (pu, pv) = (positions[*u as usize], positions[*v as usize]);
        total += pu.distance(pv);
        if *n == 1 {
            boundary.push((pu, pv));
        }
    }
    let avg_edge = if edge_count.is_empty() {
        diag
    } else {
        total / edge_count.len() as f32
    };
    Ok(MeshInfo {
        tris,
        boundary,
        has_tri,
        avg_edge,
        diag,
    })
}

impl MeshInfo {
    fn point_in_mesh(&self, positions: &[Vec2], p: Vec2) -> bool {
        let tol = 1e-5 * self.diag;
        for t in &self.tris {
            let (a, b, c) = (
                positions[t[0] as usize],
                positions[t[1] as usize],
                positions[t[2] as usize],
            );
            if p.x < a.x.min(b.x).min(c.x) - tol
                || p.x > a.x.max(b.x).max(c.x) + tol
                || p.y < a.y.min(b.y).min(c.y) - tol
                || p.y > a.y.max(b.y).max(c.y) + tol
            {
                continue;
            }
            let area = cross(b - a, c - a);
            let sign = area.signum();
            // Signed distances to the three edges, scaled to length units.
            let edges = [(a, b), (b, c), (c, a)];
            let inside = edges.iter().all(|(u, v)| {
                let len = u.distance(*v).max(1e-12);
                sign * cross(*v - *u, p - *u) / len >= -tol
            });
            if inside {
                return true;
            }
        }
        false
    }

    /// The segment `v -> q` stays inside the mesh: it crosses no boundary edge and its midpoint
    /// is inside a triangle.
    fn visible(&self, positions: &[Vec2], v: Vec2, q: Vec2) -> bool {
        let d = q - v;
        let len = d.length();
        if len <= 1e-6 * self.diag {
            return true;
        }
        const E: f32 = 1e-5;
        for (a, b) in &self.boundary {
            let e = *b - *a;
            let den = cross(d, e);
            if den.abs() <= 1e-9 * len * e.length() {
                continue;
            }
            let t = cross(*a - v, e) / den;
            let s = cross(*a - v, d) / den;
            if t > E && t < 1.0 - E && (-E..=1.0 + E).contains(&s) {
                return false;
            }
        }
        self.point_in_mesh(positions, v + d * 0.5)
    }
}

struct UnionFind(Vec<usize>);

impl UnionFind {
    fn find(&mut self, mut x: usize) -> usize {
        while self.0[x] != x {
            self.0[x] = self.0[self.0[x]];
            x = self.0[x];
        }
        x
    }
    fn union(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            self.0[a.max(b)] = a.min(b);
        }
    }
}

/// Inverse-distance weights over `free` bones for vertex position `p`.
fn fallback_weights(p: Vec2, free: &[BoneSegment], diag: f32) -> Vec<(BoneId, f32)> {
    let eps = 1e-4 * diag;
    free.iter()
        .map(|b| {
            let d = b.distance(p).max(eps);
            (b.id, 1.0 / (d * d))
        })
        .collect()
}

/// Normalize `raw` (non-negative), drop entries below `min_weight`, renormalize to sum 1.
fn trim(raw: &[(BoneId, f32)], min_weight: f32) -> Vec<(BoneId, f32)> {
    let sum: f32 = raw.iter().map(|(_, w)| *w).sum();
    if !(sum.is_finite() && sum > 0.0) {
        return Vec::new();
    }
    let max = raw.iter().map(|(_, w)| *w / sum).fold(0.0f32, f32::max);
    let kept: Vec<(BoneId, f32)> = raw
        .iter()
        .map(|(b, w)| (*b, *w / sum))
        .filter(|(_, w)| *w >= min_weight || *w >= max)
        .collect();
    let ks: f32 = kept.iter().map(|(_, w)| *w).sum();
    kept.into_iter().map(|(b, w)| (b, w / ks)).collect()
}

/// Compute automatic weights. `positions` and `bones` share one space (the bind pose).
/// `existing` is empty (unweighted) or has one entry per vertex.
pub fn solve_auto_weights(
    positions: &[Vec2],
    indices: &[u32],
    bones: &[BoneSegment],
    existing: &[VertexWeights],
    opts: &AutoWeightOptions,
) -> Result<AutoWeightResult, WeightError> {
    let info = analyse(positions, indices)?;
    let n = positions.len();
    if !existing.is_empty() && existing.len() != n {
        return Err(WeightError::BadMesh(
            "weights do not match the vertex count".into(),
        ));
    }
    let free: Vec<BoneSegment> = bones
        .iter()
        .filter(|b| {
            !opts.locked_bones.contains(&b.id)
                && opts
                    .selected_bones
                    .as_ref()
                    .is_none_or(|s| s.contains(&b.id))
                && b.head.is_finite()
                && b.tail.is_finite()
        })
        .copied()
        .collect();
    if free.is_empty() {
        return Err(WeightError::NoBones);
    }
    let free_ids: BTreeSet<BoneId> = free.iter().map(|b| b.id).collect();

    // Nearest visible bone per vertex.
    let mut nearest: Vec<Option<(usize, f32)>> = vec![None; n];
    for v in 0..n {
        if !info.has_tri[v] {
            continue;
        }
        let p = positions[v];
        let mut order: Vec<(f32, usize)> = free
            .iter()
            .enumerate()
            .map(|(i, b)| (b.distance(p), i))
            .collect();
        order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (d, i) in order {
            let q = free[i].closest_point(p);
            if info.visible(positions, p, q) {
                nearest[v] = Some((i, d));
                break;
            }
        }
    }

    // Components of the usable mesh; those without any heat cannot be solved.
    let mut uf = UnionFind((0..n).collect());
    for t in &info.tris {
        uf.union(t[0] as usize, t[1] as usize);
        uf.union(t[1] as usize, t[2] as usize);
    }
    let mut comp_heat: BTreeSet<usize> = BTreeSet::new();
    for v in 0..n {
        if nearest[v].is_some() {
            comp_heat.insert(uf.find(v));
        }
    }
    let mut unsolvable: Vec<bool> = (0..n)
        .map(|v| !info.has_tri[v] || !comp_heat.contains(&uf.find(v)))
        .collect();

    // Cotangent Laplacian with non-negative edge weights.
    let mut edge_w: BTreeMap<(u32, u32), f64> = BTreeMap::new();
    for t in &info.tris {
        for k in 0..3 {
            let (i, j, l) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
            let (pi, pj, pl) = (
                positions[i as usize] as Vec2,
                positions[j as usize],
                positions[l as usize],
            );
            let (u, w) = (pj - pi, pl - pi);
            let cot = (u.dot(w) / cross(u, w).abs().max(1e-30)) as f64;
            *edge_w.entry((j.min(l), j.max(l))).or_insert(0.0) += 0.5 * cot;
        }
    }
    let mut trip: Vec<(u32, u32, f64)> = Vec::new();
    for ((a, b), w) in &edge_w {
        let w = w.max(1e-6);
        trip.push((*a, *a, w));
        trip.push((*b, *b, w));
        trip.push((*a, *b, -w));
        trip.push((*b, *a, -w));
    }
    let scale = info.avg_edge.max(1e-12);
    let mut heat = vec![0.0f64; n];
    for v in 0..n {
        if let Some((_, d)) = nearest[v] {
            let d = d.max(0.05 * scale);
            heat[v] = ((scale / d) as f64).powi(2);
        }
        let diag = if unsolvable[v] { 1.0 } else { heat[v] };
        trip.push((v as u32, v as u32, diag));
    }
    let a = CsrMatrix::from_triplets(n, trip);

    // One solve per bone that is anyone's nearest bone.
    let mut raw: Vec<Vec<f32>> = vec![vec![0.0; free.len()]; n];
    let max_iter = (4 * n).clamp(500, 20_000);
    let (mut failed, mut solved) = (0usize, 0usize);
    for (bi, _) in free.iter().enumerate() {
        let rhs: Vec<f64> = (0..n)
            .map(|v| match nearest[v] {
                Some((i, _)) if i == bi && !unsolvable[v] => heat[v],
                _ => 0.0,
            })
            .collect();
        if rhs.iter().all(|x| *x == 0.0) {
            continue;
        }
        let (x, rep) = conjugate_gradient(&a, &rhs, 1e-9, max_iter);
        if !rep.converged || x.iter().any(|v| !v.is_finite()) {
            // Leave this bone out; the others keep their solutions. Vertices left with no heat
            // fall back individually.
            failed += 1;
            continue;
        }
        solved += 1;
        for v in 0..n {
            raw[v][bi] = x[v].max(0.0) as f32;
        }
    }
    if failed > 0 && solved == 0 {
        // No bone converged: nothing usable, everything falls back.
        unsolvable.iter_mut().for_each(|u| *u = true);
    }

    let targets: Vec<u32> = match &opts.selected_vertices {
        Some(s) => s.iter().copied().filter(|v| (*v as usize) < n).collect(),
        None => (0..n as u32).collect(),
    };
    let mut weights: Vec<VertexWeights> = if existing.is_empty() {
        vec![VertexWeights::default(); n]
    } else {
        existing.to_vec()
    };
    let mut changed = Vec::new();
    let mut fallback = Vec::new();
    for v in targets {
        let vi = v as usize;
        let old = weights[vi].clone();
        // Weight held by bones that are not free stays as it is.
        let fixed: Vec<(BoneId, f32)> = old
            .0
            .iter()
            .filter(|(b, _)| !free_ids.contains(b))
            .copied()
            .collect();
        let rem = 1.0 - fixed.iter().map(|(_, w)| *w).sum::<f32>();
        if rem <= 1e-6 {
            continue;
        }
        let mut free_w: Vec<(BoneId, f32)> = Vec::new();
        if !unsolvable[vi] {
            let cand: Vec<(BoneId, f32)> = free
                .iter()
                .enumerate()
                .map(|(i, b)| (b.id, raw[vi][i]))
                .collect();
            if cand.iter().map(|(_, w)| *w).sum::<f32>() > 1e-6 {
                free_w = trim(&cand, opts.min_weight);
            }
        }
        if free_w.is_empty() {
            fallback.push(v);
            free_w = trim(
                &fallback_weights(positions[vi], &free, info.diag),
                opts.min_weight,
            );
        }
        let mut out = fixed;
        out.extend(free_w.into_iter().map(|(b, w)| (b, w * rem)));
        let new = VertexWeights(out).normalized();
        if !same_weights(&new, &old) {
            changed.push((v, new.clone()));
        }
        weights[vi] = new;
    }
    Ok(AutoWeightResult {
        weights,
        changed,
        fallback,
    })
}
