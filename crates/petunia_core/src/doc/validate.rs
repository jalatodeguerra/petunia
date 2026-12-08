//! Structural invariants and load-time validation with repairs.
//! Shared by `Document::apply`, `compile_rig`, the loader and `petunia check`.
//!
//! `check_skeleton` checks the 9 invariants of design doc section 5.
//! `check_document` adds cross-file checks (clips, cels, images, assets).
//! Problems that have a one-click repair carry it as a [`Command`]. Repairs
//! that need a fresh ID (shared raster image) are only filled in when an
//! [`IdGen`] is supplied: see [`check_document_with_ids`], [`repairs`] and
//! [`repair_all`].

use std::collections::{BTreeMap, BTreeSet};

use super::{Command, Document};
use crate::clip::{AnimationClip, Keyframe, Track, TrackTarget};
use crate::id::*;
use crate::skeleton::{
    Attachment, BoneCollection, Cel, CelSource, Constraint, LayerNode, LocalTransform,
    MAX_FABRIK_ITERATIONS, MeshBind, Skeleton, Skin, VertexWeights,
};
use crate::time::Ticks;
use glam::Vec2;

/// Severity of a validation problem.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Severity {
    Warning,
    Error,
}

/// One validation problem, with an optional repair.
#[derive(Clone, PartialEq, Debug)]
pub struct Problem {
    pub severity: Severity,
    pub message: String,
    /// Command (usually a Transaction) that fixes it, if a one-click repair exists.
    pub repair: Option<super::Command>,
}

impl Problem {
    fn err(message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            message: message.into(),
            repair: None,
        }
    }
    fn warn(message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            message: message.into(),
            repair: None,
        }
    }
    fn with(mut self, repair: Option<Command>) -> Self {
        self.repair = repair;
        self
    }
}

/// `|shear_y - shear_x|` must stay strictly below this (90 degrees).
pub const SHEAR_LIMIT: f32 = core::f32::consts::FRAC_PI_2;

// ---------------------------------------------------------------------------
// Reusable predicates (also used by `Document::apply`)
// ---------------------------------------------------------------------------

pub(crate) fn transform_problem(t: &crate::math::Transform2D) -> Option<String> {
    if !t.is_finite() {
        Some("non-finite transform".into())
    } else if (t.shear_y - t.shear_x).abs() >= SHEAR_LIMIT {
        Some("|shear_y - shear_x| must be below 90 degrees".into())
    } else {
        None
    }
}

pub(crate) fn local_problem(l: &LocalTransform, kind: crate::math::SkeletonKind) -> Option<String> {
    if l.kind() != kind {
        return Some("rest transform kind does not match the skeleton kind".into());
    }
    match l {
        LocalTransform::D2(t) => transform_problem(t),
    }
}

fn cel_problem(c: &Cel) -> Option<String> {
    if !c.offset.is_finite() {
        return Some("non-finite cel offset".into());
    }
    None
}

pub(crate) fn attachment_problem(a: &Attachment) -> Option<String> {
    match a {
        Attachment::Sprite {
            pivot,
            local_transform,
            ..
        } => {
            if !pivot.is_finite() {
                return Some("non-finite pivot".into());
            }
            transform_problem(local_transform)
        }
        Attachment::Sequence {
            cels,
            local_transform,
            ..
        } => cels
            .values()
            .find_map(cel_problem)
            .or_else(|| transform_problem(local_transform)),
        Attachment::Mesh {
            vertices,
            uvs,
            indices,
            hull,
            weights,
            bind,
            local_transform,
            ..
        } => {
            if vertices.iter().chain(uvs).any(|v| !v.is_finite()) {
                return Some("non-finite mesh vertex or uv".into());
            }
            if uvs.len() != vertices.len() {
                return Some(format!(
                    "mesh has {} uvs for {} vertices",
                    uvs.len(),
                    vertices.len()
                ));
            }
            if indices.len() % 3 != 0 {
                return Some("mesh index count is not a multiple of 3".into());
            }
            if indices.iter().any(|i| *i as usize >= vertices.len()) {
                return Some("mesh index out of range".into());
            }
            if *hull as usize > vertices.len() || (*hull != 0 && *hull < 3) {
                return Some("mesh hull length is out of range".into());
            }
            if !weights.is_empty() && weights.len() != vertices.len() {
                return Some(format!(
                    "mesh has {} weight entries for {} vertices",
                    weights.len(),
                    vertices.len()
                ));
            }
            if weights
                .iter()
                .any(|w| w.0.iter().any(|(_, x)| !x.is_finite() || *x < 0.0))
            {
                return Some("mesh weight is negative or non-finite".into());
            }
            if let Some(b) = bind {
                if !bind_finite(b) {
                    return Some("non-finite mesh bind pose".into());
                }
            }
            transform_problem(local_transform)
        }
        Attachment::Hitbox { points, .. } => {
            if points.iter().any(|p| !p.is_finite()) {
                Some("non-finite hitbox point".into())
            } else {
                None
            }
        }
    }
}

pub(crate) fn bind_finite(b: &MeshBind) -> bool {
    b.slot_bone_world
        .to_cols_array()
        .iter()
        .all(|v| v.is_finite())
        && b.inverse_binds
            .values()
            .all(|m| m.to_cols_array().iter().all(|v| v.is_finite()))
}

/// Vertex counts of every mesh stored under `(slot, att)` in any skin.
pub(crate) fn mesh_vertex_counts(
    sk: &Skeleton,
    slot: SlotId,
    att: AttachmentId,
) -> BTreeSet<usize> {
    sk.skins
        .values()
        .filter_map(|s| match s.attachments.get(&(slot, att)) {
            Some(Attachment::Mesh { vertices, .. }) => Some(vertices.len()),
            _ => None,
        })
        .collect()
}

/// Why `keys` (deform keys of `(slot, att)`) do not fit the meshes stored there, if they do not.
pub(crate) fn deform_fit_problem(
    sk: &Skeleton,
    slot: SlotId,
    att: AttachmentId,
    key_lens: impl Iterator<Item = usize>,
) -> Option<String> {
    let counts = mesh_vertex_counts(sk, slot, att);
    if counts.is_empty() {
        return Some(format!(
            "deform track targets attachment {att} of slot {slot}, which is not a mesh"
        ));
    }
    for len in key_lens {
        if counts.iter().any(|c| *c != len) {
            return Some(format!(
                "deform key has {len} offsets but the mesh has {} vertices",
                counts
                    .iter()
                    .map(|c| c.to_string())
                    .collect::<Vec<_>>()
                    .join("/")
            ));
        }
    }
    None
}

/// Result of checking one mesh against its skeleton: what is wrong and the fixed payload.
pub(crate) struct MeshFix {
    pub fixed: Attachment,
    /// `(is_error, message)`.
    pub issues: Vec<(bool, String)>,
}

/// Bone-dependent mesh checks (weights vs bones and bind pose). `None` if the payload is not a
/// mesh, has a shape problem (see [`attachment_problem`]) or is already fine.
///
/// The fix drops weights of missing bones and renormalizes, renormalizes weights that do not sum
/// to 1, drops bind entries of missing bones and captures a bind pose from the rest pose for
/// weighted bones that have none.
pub(crate) fn fix_mesh(sk: &Skeleton, slot: SlotId, a: &Attachment) -> Option<MeshFix> {
    let Attachment::Mesh { weights, bind, .. } = a else {
        return None;
    };
    if attachment_problem(a).is_some() {
        return None;
    }
    let slot_bone = sk.slots.get(&slot)?.bone;
    let mut issues = Vec::new();
    let mut missing = 0usize;
    let mut noncanon = 0usize;
    let mut new_weights: Vec<VertexWeights> = Vec::with_capacity(weights.len());
    for w in weights {
        let kept = VertexWeights(
            w.0.iter()
                .copied()
                .filter(|(b, _)| sk.bones.contains_key(b))
                .collect(),
        );
        if kept.0.len() != w.0.len() {
            missing += 1;
        }
        let norm = kept.normalized();
        if !w.is_canonical() && kept.0.len() == w.0.len() {
            noncanon += 1;
        }
        new_weights.push(norm);
    }
    if missing > 0 {
        issues.push((
            true,
            format!("{missing} vertices are weighted to missing bones"),
        ));
    }
    if noncanon > 0 {
        issues.push((
            false,
            format!("{noncanon} vertices have weights that are not normalized"),
        ));
    }
    let mut new_bind = bind.clone();
    if let Some(b) = &mut new_bind {
        let before = b.inverse_binds.len();
        b.inverse_binds
            .retain(|bone, _| sk.bones.contains_key(bone));
        if b.inverse_binds.len() != before {
            issues.push((false, "bind pose lists missing bones".into()));
        }
    }
    let used: BTreeSet<BoneId> = new_weights.iter().flat_map(|w| w.bones()).collect();
    let lacking: Vec<BoneId> = used
        .iter()
        .copied()
        .filter(|b| {
            !new_bind
                .as_ref()
                .is_some_and(|nb| nb.inverse_binds.contains_key(b))
        })
        .collect();
    if !lacking.is_empty() {
        issues.push((
            true,
            format!("{} weighted bones have no bind pose", lacking.len()),
        ));
        let captured = sk.bind_at_rest(slot_bone, lacking);
        match &mut new_bind {
            Some(nb) => nb.inverse_binds.extend(captured.inverse_binds),
            None => new_bind = Some(captured),
        }
    }
    if issues.is_empty() {
        return None;
    }
    let mut fixed = a.clone();
    if let Attachment::Mesh { weights, bind, .. } = &mut fixed {
        *weights = new_weights;
        *bind = new_bind;
    }
    Some(MeshFix { fixed, issues })
}

/// Every asset an attachment refers to.
pub(crate) fn attachment_assets(a: &Attachment) -> Vec<AssetId> {
    let mut out = Vec::new();
    match a {
        Attachment::Sprite { asset, import, .. } => {
            out.push(*asset);
            out.extend(import.as_ref().map(|i| i.file));
        }
        Attachment::Sequence { cels, import, .. } => {
            for c in cels.values() {
                if let CelSource::Asset { asset, .. } = &c.source {
                    out.push(*asset);
                }
            }
            out.extend(import.as_ref().map(|i| i.file));
        }
        Attachment::Mesh { asset, import, .. } => {
            out.push(*asset);
            out.extend(import.as_ref().map(|i| i.file));
        }
        Attachment::Hitbox { import, .. } => {
            out.extend(import.as_ref().map(|i| i.file));
        }
    }
    out
}

/// Constraint-level invariants (6 and 7) plus finiteness, against `sk`.
///
/// `Fabrik`: a non-empty chain of existing bones where each bone is the parent of the next, a
/// pass count in `1..=MAX_FABRIK_ITERATIONS`, a finite non-negative tolerance, and a target that
/// is not the chain root or below it. `Transform`: a non-empty list of distinct bones, none of
/// which is the target or an ancestor of it.
pub(crate) fn constraint_problem(sk: &Skeleton, c: &Constraint) -> Option<String> {
    let finite = match c {
        Constraint::TwoBoneIk { mix, softness, .. } => mix.is_finite() && softness.is_finite(),
        Constraint::Fabrik { mix, tolerance, .. } => mix.is_finite() && tolerance.is_finite(),
        Constraint::Transform { mix, offset, .. } => mix
            .to_array()
            .iter()
            .chain(offset.to_array().iter())
            .all(|v| v.is_finite()),
    };
    if !finite {
        return Some("non-finite constraint value".into());
    }
    for b in c.bones() {
        if !sk.bones.contains_key(&b) {
            return Some(format!("references missing bone {b}"));
        }
    }
    match c {
        Constraint::TwoBoneIk {
            parent_bone,
            child_bone,
            target_bone,
            ..
        } => {
            if sk.bones[child_bone].parent != Some(*parent_bone) {
                return Some("IK child bone must be a direct child of the IK parent bone".into());
            }
            if sk.is_descendant_or_self(*target_bone, *parent_bone)
                || sk.is_descendant_or_self(*target_bone, *child_bone)
            {
                return Some(
                    "IK target bone must not be the IK chain or a descendant of it".into(),
                );
            }
            None
        }
        Constraint::Fabrik {
            chain,
            target_bone,
            iterations,
            tolerance,
            ..
        } => {
            if chain.is_empty() {
                return Some("FABRIK chain is empty".into());
            }
            if *iterations == 0 || *iterations > MAX_FABRIK_ITERATIONS {
                return Some(format!(
                    "FABRIK iterations must be between 1 and {MAX_FABRIK_ITERATIONS}"
                ));
            }
            if *tolerance < 0.0 {
                return Some("FABRIK tolerance must not be negative".into());
            }
            if chain
                .windows(2)
                .any(|w| sk.bones[&w[1]].parent != Some(w[0]))
            {
                return Some(
                    "FABRIK chain must be a parent chain (each bone the parent of the next)".into(),
                );
            }
            if sk.is_descendant_or_self(*target_bone, chain[0]) {
                return Some(
                    "FABRIK target bone must not be the chain or a descendant of it".into(),
                );
            }
            None
        }
        Constraint::Transform {
            bones, target_bone, ..
        } => {
            if bones.is_empty() {
                return Some("transform constraint has no bones".into());
            }
            let distinct: BTreeSet<&BoneId> = bones.iter().collect();
            if distinct.len() != bones.len() {
                return Some("transform constraint lists a bone twice".into());
            }
            if bones
                .iter()
                .any(|b| sk.is_descendant_or_self(*target_bone, *b))
            {
                return Some(
                    "transform target bone must not be a constrained bone or a descendant of one"
                        .into(),
                );
            }
            None
        }
    }
}

/// A repaired copy of a constraint that fails [`constraint_problem`] because of missing bones
/// or a broken chain, if one exists that passes: a `Fabrik` chain is cut at its first missing
/// bone or break, a `Transform` drops missing and repeated bones.
pub(crate) fn fix_constraint(sk: &Skeleton, c: &Constraint) -> Option<Constraint> {
    let mut fixed = c.clone();
    match &mut fixed {
        Constraint::TwoBoneIk { .. } => return None,
        Constraint::Fabrik { chain, .. } => {
            let mut keep = 0usize;
            for (i, b) in chain.iter().enumerate() {
                let ok = sk.bones.contains_key(b)
                    && (i == 0 || sk.bones[b].parent == Some(chain[i - 1]));
                if !ok {
                    break;
                }
                keep = i + 1;
            }
            chain.truncate(keep);
        }
        Constraint::Transform { bones, .. } => {
            let mut seen = BTreeSet::new();
            bones.retain(|b| sk.bones.contains_key(b) && seen.insert(*b));
        }
    }
    (fixed != *c && constraint_problem(sk, &fixed).is_none()).then_some(fixed)
}

/// `constraint_order` after a stable topological sort by bone dependencies: a constraint comes
/// after every constraint that drives a bone it reads (an ancestor or self of its target or of
/// its own bones). `None` when the order already is one; `Some((order, false))` is a repair,
/// `Some((_, true))` means the dependencies are cyclic and no order exists.
pub(crate) fn dependency_order(sk: &Skeleton) -> Option<(Vec<ConstraintId>, bool)> {
    let order: Vec<ConstraintId> =
        fix_constraint_order(sk).unwrap_or_else(|| sk.constraint_order.clone());
    // The bones whose pose a constraint reads: its target and the target's ancestors, and the
    // ancestors of the bones it drives (other than bones it drives itself).
    let reads = |c: &Constraint| -> BTreeSet<BoneId> {
        let driven: BTreeSet<BoneId> = c.driven_bones().into_iter().collect();
        let mut out = BTreeSet::new();
        let mut climb = |start: BoneId, skip: &BTreeSet<BoneId>, include_start: bool| {
            let mut cur = if include_start {
                Some(start)
            } else {
                sk.bones.get(&start).and_then(|b| b.parent)
            };
            let mut steps = 0usize;
            while let Some(x) = cur {
                if steps > sk.bones.len() {
                    break;
                }
                steps += 1;
                if !skip.contains(&x) {
                    out.insert(x);
                }
                cur = sk.bones.get(&x).and_then(|b| b.parent);
            }
        };
        climb(c.target_bone(), &BTreeSet::new(), true);
        for b in &driven {
            climb(*b, &driven, false);
        }
        out
    };
    let info: Vec<(ConstraintId, BTreeSet<BoneId>, BTreeSet<BoneId>)> = order
        .iter()
        .filter_map(|id| {
            sk.constraints
                .get(id)
                .map(|c| (*id, reads(c), c.driven_bones().into_iter().collect()))
        })
        .collect();
    let depends =
        |a: usize, b: usize| a != b && info[a].1.intersection(&info[b].2).next().is_some();
    let n = info.len();
    let mut done = vec![false; n];
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        // The first constraint, in the current order, whose dependencies are all placed.
        let next =
            (0..n).find(|&i| !done[i] && (0..n).all(|j| done[j] || done[i] || !depends(i, j)));
        match next {
            Some(i) => {
                done[i] = true;
                out.push(info[i].0);
            }
            None => return Some((order, true)),
        }
    }
    (out != sk.constraint_order).then_some((out, false))
}

fn kf_finite<T>(k: &Keyframe<T>, v: impl Fn(&T) -> bool) -> bool {
    v(&k.value)
        && k.in_handle.dt.is_finite()
        && k.in_handle.dv.is_finite()
        && k.out_handle.dt.is_finite()
        && k.out_handle.dv.is_finite()
}

fn color_finite(c: &[f32; 4]) -> bool {
    c.iter().all(|v| v.is_finite())
}

pub(crate) fn key_finite(k: &crate::clip::KeyValue) -> bool {
    use crate::clip::KeyValue as K;
    match k {
        K::Scalar(k) => kf_finite(k, |v| v.is_finite()),
        K::Color(k) => kf_finite(k, color_finite),
        K::Attachment(k) => kf_finite(k, |_| true),
        K::Cel(k) => kf_finite(k, |_| true),
        K::Flags(k) => kf_finite(k, |_| true),
        K::DrawOrder(k) => kf_finite(k, |_| true),
        K::Events(k) => kf_finite(k, |_| true),
        K::Deform(k) => kf_finite(k, |v| v.iter().all(|p| p.is_finite())),
    }
}

pub(crate) fn track_finite(t: &Track) -> bool {
    match t {
        Track::Scalar(k) => k.iter().all(|k| kf_finite(k, |v| v.is_finite())),
        Track::Color(k) => k.iter().all(|k| kf_finite(k, color_finite)),
        Track::Attachment(k) => k.iter().all(|k| kf_finite(k, |_| true)),
        Track::Cel(k) => k.iter().all(|k| kf_finite(k, |_| true)),
        Track::Flags(k) => k.iter().all(|k| kf_finite(k, |_| true)),
        Track::DrawOrder(k) => k.iter().all(|k| kf_finite(k, |_| true)),
        Track::Events(k) => k.iter().all(|k| kf_finite(k, |_| true)),
        Track::Deform(k) => k
            .iter()
            .all(|k| kf_finite(k, |v| v.iter().all(|p| p.is_finite()))),
    }
}

pub(crate) fn track_times(t: &Track) -> Vec<Ticks> {
    match t {
        Track::Scalar(k) => k.iter().map(|k| k.time).collect(),
        Track::Color(k) => k.iter().map(|k| k.time).collect(),
        Track::Attachment(k) => k.iter().map(|k| k.time).collect(),
        Track::Cel(k) => k.iter().map(|k| k.time).collect(),
        Track::Flags(k) => k.iter().map(|k| k.time).collect(),
        Track::DrawOrder(k) => k.iter().map(|k| k.time).collect(),
        Track::Events(k) => k.iter().map(|k| k.time).collect(),
        Track::Deform(k) => k.iter().map(|k| k.time).collect(),
    }
}

/// Keys strictly increasing in time.
pub(crate) fn track_sorted_unique(t: &Track) -> bool {
    track_times(t).windows(2).all(|w| w[0] < w[1])
}

fn fix_keys<T>(mut keys: Vec<Keyframe<T>>) -> Vec<Keyframe<T>> {
    keys.sort_by_key(|k| k.time); // stable: equal times keep original order
    let mut out: Vec<Keyframe<T>> = Vec::with_capacity(keys.len());
    for k in keys {
        match out.last_mut() {
            Some(last) if last.time == k.time => *last = k, // keep the last at a duplicate time
            _ => out.push(k),
        }
    }
    out
}

/// Sort by time and keep the last key at any duplicated time.
pub fn sorted_track(t: &Track) -> Track {
    match t.clone() {
        Track::Scalar(k) => Track::Scalar(fix_keys(k)),
        Track::Color(k) => Track::Color(fix_keys(k)),
        Track::Attachment(k) => Track::Attachment(fix_keys(k)),
        Track::Cel(k) => Track::Cel(fix_keys(k)),
        Track::Flags(k) => Track::Flags(fix_keys(k)),
        Track::DrawOrder(k) => Track::DrawOrder(fix_keys(k)),
        Track::Events(k) => Track::Events(fix_keys(k)),
        Track::Deform(k) => Track::Deform(fix_keys(k)),
    }
}

/// Does a track target exist in `sk`?
pub(crate) fn target_exists(sk: &Skeleton, t: &TrackTarget) -> bool {
    if let Some(b) = t.bone() {
        return sk.bones.contains_key(&b);
    }
    if let Some(s) = t.slot() {
        return sk.slots.contains_key(&s);
    }
    if let TrackTarget::ConstraintMix(c, ch) = t {
        return sk.constraints.get(c).is_some_and(|c| c.has_channel(*ch));
    }
    // Dedicated IK tracks only fit a two-bone IK; FABRIK keeps its stretch flag keyable.
    match t {
        TrackTarget::IkMix(c) | TrackTarget::IkSoftness(c) => {
            return matches!(sk.constraints.get(c), Some(Constraint::TwoBoneIk { .. }));
        }
        TrackTarget::IkFlags(c) => {
            return matches!(
                sk.constraints.get(c),
                Some(Constraint::TwoBoneIk { .. } | Constraint::Fabrik { .. })
            );
        }
        _ => {}
    }
    if let Some(c) = t.constraint() {
        return sk.constraints.contains_key(&c);
    }
    true
}

// ---------------------------------------------------------------------------
// Layer tree and constraint order repairs
// ---------------------------------------------------------------------------

struct TreeFix {
    seen_slots: BTreeSet<SlotId>,
    seen_groups: BTreeSet<LayerGroupId>,
    groups: BTreeMap<LayerGroupId, Vec<LayerNode>>,
    msgs: Vec<String>,
}

fn clean_nodes(sk: &Skeleton, nodes: &[LayerNode], st: &mut TreeFix) -> Vec<LayerNode> {
    let mut out = Vec::with_capacity(nodes.len());
    for n in nodes {
        match *n {
            LayerNode::Layer(s) => {
                if !sk.slots.contains_key(&s) {
                    st.msgs.push(format!("layer tree lists unknown slot {s}"));
                } else if !st.seen_slots.insert(s) {
                    st.msgs
                        .push(format!("layer tree lists slot {s} more than once"));
                } else {
                    out.push(*n);
                }
            }
            LayerNode::Group(g) => {
                if !sk.layer_groups.contains_key(&g) {
                    st.msgs.push(format!("layer tree lists unknown group {g}"));
                } else if !st.seen_groups.insert(g) {
                    st.msgs.push(format!(
                        "layer group {g} is listed twice or contains itself"
                    ));
                } else {
                    let kids = clean_nodes(sk, &sk.layer_groups[&g].children, st);
                    st.groups.insert(g, kids);
                    out.push(*n);
                }
            }
        }
    }
    out
}

/// A cleaned layer tree: top-level list plus every group's children.
pub struct FixedLayerTree {
    pub layers: Vec<LayerNode>,
    pub groups: BTreeMap<LayerGroupId, Vec<LayerNode>>,
}

/// Compute the repaired layer tree and the problems found, or `None` if the tree is valid.
pub fn fix_layer_tree(sk: &Skeleton) -> Option<(FixedLayerTree, Vec<String>)> {
    let mut st = TreeFix {
        seen_slots: BTreeSet::new(),
        seen_groups: BTreeSet::new(),
        groups: BTreeMap::new(),
        msgs: Vec::new(),
    };
    let mut layers = clean_nodes(sk, &sk.layers, &mut st);
    // Groups never reached from the top (not listed, or only inside a cycle) go to the top level.
    for g in sk.layer_groups.keys().copied().collect::<Vec<_>>() {
        if !st.seen_groups.contains(&g) {
            st.msgs
                .push(format!("layer group {g} is missing from the layer tree"));
            let node = [LayerNode::Group(g)];
            layers.extend(clean_nodes(sk, &node, &mut st));
        }
    }
    for s in sk.slots.keys().copied().collect::<Vec<_>>() {
        if !st.seen_slots.contains(&s) {
            st.msgs
                .push(format!("slot {s} is missing from the layer tree"));
            layers.push(LayerNode::Layer(s));
        }
    }
    if st.msgs.is_empty() {
        None
    } else {
        Some((
            FixedLayerTree {
                layers,
                groups: st.groups,
            },
            st.msgs,
        ))
    }
}

/// `constraint_order` repaired to a permutation of `constraints.keys()`, or `None` if it already is.
pub fn fix_constraint_order(sk: &Skeleton) -> Option<Vec<ConstraintId>> {
    let mut seen = BTreeSet::new();
    let mut out: Vec<ConstraintId> = sk
        .constraint_order
        .iter()
        .copied()
        .filter(|c| sk.constraints.contains_key(c) && seen.insert(*c))
        .collect();
    for c in sk.constraints.keys() {
        if seen.insert(*c) {
            out.push(*c);
        }
    }
    if out == sk.constraint_order {
        None
    } else {
        Some(out)
    }
}

// ---------------------------------------------------------------------------
// check_skeleton
// ---------------------------------------------------------------------------

/// Check the 9 structural invariants of design doc section 5 on one skeleton.
pub fn check_skeleton(id: SkeletonId, s: &Skeleton) -> Vec<Problem> {
    let mut out = Vec::new();
    let sk = format!("skeleton {id}");

    // 1. root
    match s.bones.get(&s.root_bone) {
        None => out.push(Problem::err(format!(
            "{sk}: root bone {} does not exist",
            s.root_bone
        ))),
        Some(r) if r.parent.is_some() => out.push(Problem::err(format!(
            "{sk}: root bone {} has a parent",
            s.root_bone
        ))),
        Some(_) => {}
    }
    for (b, bone) in &s.bones {
        if *b != s.root_bone && bone.parent.is_none() {
            out.push(Problem::err(format!(
                "{sk}: bone {b} has no parent but is not the root"
            )));
        }
        // 2. parent exists, acyclic
        if let Some(p) = bone.parent {
            if !s.bones.contains_key(&p) {
                out.push(Problem::err(format!(
                    "{sk}: bone {b} has missing parent {p}"
                )));
            }
        }
        // cycle: walking up must terminate within `len` steps
        let mut cur = bone.parent;
        let mut steps = 0usize;
        while let Some(c) = cur {
            steps += 1;
            if c == *b || steps > s.bones.len() {
                out.push(Problem::err(format!(
                    "{sk}: bone {b} is part of a parent cycle"
                )));
                break;
            }
            cur = s.bones.get(&c).and_then(|x| x.parent);
        }
        // 8 + 9. rest kind, finite, shear
        if let Some(m) = local_problem(&bone.rest, s.kind) {
            out.push(Problem::err(format!("{sk}: bone {b}: {m}")));
        }
        if !bone.length.is_finite() {
            out.push(Problem::err(format!("{sk}: bone {b}: non-finite length")));
        }
    }
    if !s.pixels_per_unit.is_finite() {
        out.push(Problem::err(format!("{sk}: non-finite pixels_per_unit")));
    }

    // 3. slots
    for (sid, slot) in &s.slots {
        if !s.bones.contains_key(&slot.bone) {
            out.push(Problem::err(format!(
                "{sk}: slot {sid} references missing bone {}",
                slot.bone
            )));
        }
        if !slot.color.iter().all(|v| v.is_finite()) {
            out.push(Problem::err(format!("{sk}: slot {sid}: non-finite color")));
        }
    }

    // 4. layer tree
    if let Some((fix, msgs)) = fix_layer_tree(s) {
        let repair = Command::RestoreLayerTree {
            skeleton: id,
            layers: fix.layers,
            groups: fix.groups,
        };
        for m in msgs {
            out.push(Problem::err(format!("{sk}: {m}")).with(Some(repair.clone())));
        }
    }
    for (g, group) in &s.layer_groups {
        if !group.opacity.is_finite() {
            out.push(Problem::err(format!("{sk}: group {g}: non-finite opacity")));
        }
    }

    // 5. default skin
    if !s.skins.contains_key(&s.default_skin) {
        out.push(Problem::err(format!(
            "{sk}: default skin {} does not exist",
            s.default_skin
        )));
    }
    for (skin_id, skin) in &s.skins {
        for ((slot, att), a) in &skin.attachments {
            if !s.slots.contains_key(slot) {
                out.push(Problem::err(format!(
                    "{sk}: skin {skin_id} holds {att} for missing slot {slot}"
                )));
            }
            if let Some(m) = attachment_problem(a) {
                out.push(Problem::err(format!(
                    "{sk}: skin {skin_id} attachment {att}: {m}"
                )));
            }
            if let Some(fix) = fix_mesh(s, *slot, a) {
                let repair = Command::RestoreAttachment {
                    skeleton: id,
                    skin: *skin_id,
                    slot: *slot,
                    attachment: *att,
                    payload: Some(fix.fixed),
                };
                for (is_err, m) in fix.issues {
                    let msg = format!("{sk}: skin {skin_id} mesh {att}: {m}");
                    let p = if is_err {
                        Problem::err(msg)
                    } else {
                        Problem::warn(msg)
                    };
                    out.push(p.with(Some(repair.clone())));
                }
            }
        }
    }

    // 10. clip_to_below needs a non-clipping layer below it in its group.
    let bad_clips = s.invalid_clip_slots();
    if !bad_clips.is_empty() {
        let repair = Command::Transaction {
            label: "Clear invalid clipping".into(),
            ops: s
                .clip_flags_to_clear()
                .iter()
                .map(|slot| Command::SetSlotClip {
                    skeleton: id,
                    slot: *slot,
                    clip_to_below: false,
                })
                .collect(),
        };
        for slot in &bad_clips {
            out.push(
                Problem::err(format!(
                    "{sk}: slot {slot} clips to the layer below but has no non-clipping layer below it in its group"
                ))
                .with(Some(repair.clone())),
            );
        }
    }

    // Events.
    let mut event_names: BTreeSet<&str> = BTreeSet::new();
    for (eid, e) in &s.events {
        if !e.float.is_finite() {
            out.push(Problem::err(format!("{sk}: event {eid}: non-finite float")));
        }
        if !event_names.insert(e.name.as_str()) {
            out.push(Problem::warn(format!(
                "{sk}: event {eid}: name {:?} is used by another event",
                e.name
            )));
        }
    }

    // 6 + 7. constraints
    for (cid, c) in &s.constraints {
        if let Some(m) = constraint_problem(s, c) {
            let repair = fix_constraint(s, c).map(|c| Command::RestoreConstraint {
                skeleton: id,
                id: *cid,
                constraint: Some(c),
            });
            out.push(Problem::err(format!("{sk}: constraint {cid}: {m}")).with(repair));
        }
    }
    if let Some(order) = fix_constraint_order(s) {
        out.push(
            Problem::err(format!(
                "{sk}: constraint_order is not a permutation of the constraints"
            ))
            .with(Some(Command::RestoreConstraintOrder {
                skeleton: id,
                order,
            })),
        );
    } else if let Some((order, cyclic)) = dependency_order(s) {
        if cyclic {
            out.push(Problem::warn(format!(
                "{sk}: constraints depend on each other in a cycle, so no order evaluates them all after what they read"
            )));
        } else {
            out.push(
                Problem::warn(format!(
                    "{sk}: constraint_order evaluates a constraint before one that drives a bone it reads"
                ))
                .with(Some(Command::RestoreConstraintOrder {
                    skeleton: id,
                    order,
                })),
            );
        }
    }

    // Bone masks.
    let mut mask_names: BTreeSet<&str> = BTreeSet::new();
    for (mid, m) in &s.masks {
        if m.name.is_empty() {
            out.push(Problem::warn(format!("{sk}: bone mask {mid} has no name")));
        } else if !mask_names.insert(m.name.as_str()) {
            out.push(Problem::warn(format!(
                "{sk}: bone mask {mid}: name {:?} is used by another mask",
                m.name
            )));
        }
        if m.bones.iter().any(|b| !s.bones.contains_key(b)) {
            let mut fixed = m.clone();
            fixed.bones.retain(|b| s.bones.contains_key(b));
            out.push(
                Problem::err(format!("{sk}: bone mask {mid} lists a missing bone")).with(Some(
                    Command::RestoreBoneMask {
                        skeleton: id,
                        id: *mid,
                        mask: Some(fixed),
                    },
                )),
            );
        }
    }

    // Bone collections: a unique non-empty name each; bones may only join listed ones.
    let mut seen_names: BTreeSet<&str> = BTreeSet::new();
    let mut deduped: Vec<BoneCollection> = Vec::new();
    for c in &s.bone_collections {
        if c.name.is_empty() {
            out.push(Problem::warn(format!(
                "{sk}: a bone collection has no name"
            )));
        }
        if seen_names.insert(c.name.as_str()) {
            deduped.push(c.clone());
        }
    }
    if deduped.len() != s.bone_collections.len() {
        out.push(
            Problem::err(format!("{sk}: two bone collections share a name")).with(Some(
                Command::RestoreBoneCollections {
                    skeleton: id,
                    collections: deduped.clone(),
                },
            )),
        );
    }
    let unlisted: BTreeSet<&String> = s
        .bones
        .values()
        .flat_map(|b| b.collections.iter())
        .filter(|n| !seen_names.contains(n.as_str()))
        .collect();
    if !unlisted.is_empty() {
        let mut all = deduped;
        all.extend(unlisted.iter().map(|n| BoneCollection::new((*n).clone())));
        out.push(
            Problem::warn(format!(
                "{sk}: bones use bone collections the skeleton does not list"
            ))
            .with(Some(Command::RestoreBoneCollections {
                skeleton: id,
                collections: all,
            })),
        );
    }
    out
}

// ---------------------------------------------------------------------------
// check_document
// ---------------------------------------------------------------------------

/// Validate the whole document (skeletons, clips vs targets, cels, images).
/// Repairs that need fresh IDs are left `None`; see [`check_document_with_ids`].
pub fn check_document(doc: &Document) -> Vec<Problem> {
    check_inner(doc, None)
}

/// Like [`check_document`], but fills in repairs that need fresh IDs.
pub fn check_document_with_ids(doc: &Document, ids: &mut IdGen) -> Vec<Problem> {
    check_inner(doc, Some(ids))
}

/// The repair commands for every fixable problem, deduplicated, in discovery order.
pub fn repairs(doc: &Document, ids: &mut IdGen) -> Vec<Command> {
    let mut out: Vec<Command> = Vec::new();
    for p in check_document_with_ids(doc, ids) {
        if let Some(r) = p.repair {
            if !out.contains(&r) {
                out.push(r);
            }
        }
    }
    out
}

/// All repairs bundled into one undoable transaction, or `None` if nothing is fixable.
pub fn repair_all(doc: &Document, ids: &mut IdGen) -> Option<Command> {
    let ops = repairs(doc, ids);
    if ops.is_empty() {
        None
    } else {
        Some(Command::Transaction {
            label: "Repair project".into(),
            ops,
        })
    }
}

fn all_cels(sk: &Skeleton) -> impl Iterator<Item = (SkinId, SlotId, AttachmentId, CelId, &Cel)> {
    sk.skins
        .iter()
        .flat_map(|(skin_id, skin): (&SkinId, &Skin)| {
            skin.attachments
                .iter()
                .flat_map(move |((slot, att), a)| match a {
                    Attachment::Sequence { cels, .. } => cels
                        .iter()
                        .map(|(cid, c)| (*skin_id, *slot, *att, *cid, c))
                        .collect::<Vec<_>>(),
                    _ => Vec::new(),
                })
        })
}

fn check_inner(doc: &Document, mut ids: Option<&mut IdGen>) -> Vec<Problem> {
    let mut out = Vec::new();

    if !doc.settings.default_fps.is_finite() {
        out.push(Problem::err("project settings: non-finite default_fps"));
    }

    // Skeleton invariants and cross-skeleton duplicate IDs.
    let mut bones: BTreeMap<BoneId, SkeletonId> = BTreeMap::new();
    let mut slots: BTreeMap<SlotId, SkeletonId> = BTreeMap::new();
    let mut skins: BTreeMap<SkinId, SkeletonId> = BTreeMap::new();
    let mut cons: BTreeMap<ConstraintId, SkeletonId> = BTreeMap::new();
    let mut groups: BTreeMap<LayerGroupId, SkeletonId> = BTreeMap::new();
    let mut masks: BTreeMap<BoneMaskId, SkeletonId> = BTreeMap::new();
    for (sid, sk) in &doc.skeletons {
        out.extend(check_skeleton(*sid, sk));
        macro_rules! dup {
            ($map:ident, $keys:expr, $what:literal) => {
                for k in $keys {
                    if let Some(other) = $map.insert(*k, *sid) {
                        out.push(Problem::err(format!(
                            concat!("duplicate ", $what, " id {} in skeletons {} and {}"),
                            k, other, sid
                        )));
                    }
                }
            };
        }
        dup!(bones, sk.bones.keys(), "bone");
        dup!(slots, sk.slots.keys(), "slot");
        dup!(skins, sk.skins.keys(), "skin");
        dup!(cons, sk.constraints.keys(), "constraint");
        dup!(groups, sk.layer_groups.keys(), "layer group");
        dup!(masks, sk.masks.keys(), "bone mask");
    }

    // Assets, raster cels.
    let mut image_owner: BTreeMap<ImageId, (SkeletonId, SkinId, SlotId, AttachmentId, CelId)> =
        BTreeMap::new();
    for (sid, sk) in &doc.skeletons {
        for (skin, slot, att, cel, c) in all_cels(sk) {
            if let CelSource::Raster(img) = &c.source {
                if !doc.images.contains_key(img) {
                    out.push(Problem::err(format!(
                        "skeleton {sid}: raster cel {cel} uses missing image {img}"
                    )));
                }
                if let Some(first) = image_owner.get(img) {
                    let repair = ids.as_deref_mut().map(|ids| {
                        let new_img: ImageId = ids.mint();
                        let copy = doc.images.get(img).cloned().unwrap_or_default();
                        Command::Transaction {
                            label: "Copy shared raster image".into(),
                            ops: vec![
                                Command::SetImage {
                                    image: new_img,
                                    payload: Some(copy),
                                },
                                Command::SetCel {
                                    skeleton: *sid,
                                    skin,
                                    slot,
                                    attachment: att,
                                    cel,
                                    payload: Some(Cel {
                                        source: CelSource::Raster(new_img),
                                        offset: c.offset,
                                    }),
                                },
                            ],
                        }
                    });
                    out.push(
                        Problem::err(format!(
                            "raster cels {} and {cel} share image {img}",
                            first.4
                        ))
                        .with(repair),
                    );
                } else {
                    image_owner.insert(*img, (*sid, skin, slot, att, cel));
                }
            }
        }
        for (skin_id, skin) in &sk.skins {
            for ((_, att), a) in &skin.attachments {
                for asset in attachment_assets(a) {
                    if !doc.assets.contains_key(&asset) {
                        out.push(Problem::err(format!(
                            "skeleton {sid}: skin {skin_id} attachment {att} references missing asset {asset}"
                        )));
                    }
                }
            }
        }
    }
    for (img, image) in &doc.images {
        if image.tiles.values().any(|t| !t.is_valid()) {
            out.push(Problem::err(format!(
                "image {img} has a tile of the wrong size"
            )));
        }
    }

    // Clips.
    for (cid, clip) in &doc.clips {
        check_clip(doc, *cid, clip, &mut out);
    }
    out
}

fn cel_exists_anywhere(sk: &Skeleton, slot: SlotId, att: AttachmentId, cel: CelId) -> bool {
    sk.skins.values().any(|s| {
        matches!(s.attachments.get(&(slot, att)), Some(Attachment::Sequence { cels, .. }) if cels.contains_key(&cel))
    })
}

fn check_clip(doc: &Document, cid: ClipId, clip: &AnimationClip, out: &mut Vec<Problem>) {
    let who = format!("clip {cid}");
    if !clip.fps_hint.is_finite() {
        out.push(Problem::err(format!("{who}: non-finite fps_hint")));
    }
    let Some(sk) = doc.skeletons.get(&clip.skeleton) else {
        out.push(Problem::err(format!(
            "{who}: skeleton {} does not exist",
            clip.skeleton
        )));
        return;
    };
    for (target, track) in &clip.tracks {
        let drop = Command::RemoveTrack {
            clip: cid,
            target: target.clone(),
        };
        if !target_exists(sk, target) {
            out.push(
                Problem::err(format!(
                    "{who}: track {target:?} targets something that does not exist"
                ))
                .with(Some(drop)),
            );
            continue;
        }
        if track.value_kind() != target.value_kind() {
            out.push(
                Problem::err(format!(
                    "{who}: track {target:?} holds {:?} keys",
                    track.value_kind()
                ))
                .with(Some(drop)),
            );
            continue;
        }
        if !track_finite(track) {
            out.push(Problem::err(format!(
                "{who}: track {target:?} has non-finite values"
            )));
        }
        if !track_sorted_unique(track) {
            let fixed = sorted_track(track);
            let repair = track_finite(&fixed).then(|| Command::SetTrack {
                clip: cid,
                target: target.clone(),
                track: fixed,
            });
            out.push(
                Problem::err(format!(
                    "{who}: track {target:?} keys are unsorted or share a time"
                ))
                .with(repair),
            );
        }
        if let (TrackTarget::Deform(slot, att), Track::Deform(keys)) = (target, track) {
            if let Some(m) = deform_fit_problem(sk, *slot, *att, keys.iter().map(|k| k.value.len()))
            {
                let counts = mesh_vertex_counts(sk, *slot, *att);
                let want = sk
                    .skins
                    .get(&sk.default_skin)
                    .and_then(|s| match s.attachments.get(&(*slot, *att)) {
                        Some(Attachment::Mesh { vertices, .. }) => Some(vertices.len()),
                        _ => None,
                    })
                    .or_else(|| counts.iter().next().copied());
                let repair = match want {
                    // Skins disagree on the vertex count: no single size is right, so only
                    // dropping the track is offered.
                    _ if counts.len() > 1 => Some(drop.clone()),
                    None => Some(drop.clone()),
                    Some(n) => {
                        let fixed = Track::Deform(
                            keys.iter()
                                .map(|k| {
                                    let mut k = k.clone();
                                    k.value.resize(n, Vec2::ZERO);
                                    k
                                })
                                .collect(),
                        );
                        Some(Command::SetTrack {
                            clip: cid,
                            target: target.clone(),
                            track: fixed,
                        })
                    }
                };
                out.push(Problem::err(format!("{who}: {m}")).with(repair));
            }
        }
        if let (TrackTarget::Cel(slot, att), Track::Cel(keys)) = (target, track) {
            for k in keys {
                if let Some(cel) = k.value {
                    if !cel_exists_anywhere(sk, *slot, *att, cel) {
                        out.push(Problem::warn(format!(
                            "{who}: key at {} shows missing cel {cel}; it plays as an empty cel",
                            k.time.0
                        )));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_keeps_last_at_duplicate() {
        let t = Track::Scalar(vec![
            Keyframe::linear(Ticks(10), 1.0),
            Keyframe::linear(Ticks(0), 2.0),
            Keyframe::linear(Ticks(10), 3.0),
        ]);
        let Track::Scalar(k) = sorted_track(&t) else {
            panic!()
        };
        assert_eq!(k.len(), 2);
        assert_eq!(k[0].value, 2.0);
        assert_eq!(k[1].value, 3.0);
    }
}
