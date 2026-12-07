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
    Attachment, Cel, CelSource, Constraint, LayerNode, LocalTransform, Skeleton, Skin,
};
use crate::time::Ticks;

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
    }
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
    }
    out
}

/// Constraint-level invariants (6 and 7) plus finiteness, against `sk`.
pub(crate) fn constraint_problem(sk: &Skeleton, c: &Constraint) -> Option<String> {
    match c {
        Constraint::TwoBoneIk {
            parent_bone,
            child_bone,
            target_bone,
            mix,
            softness,
            ..
        } => {
            if !mix.is_finite() || !softness.is_finite() {
                return Some("non-finite constraint value".into());
            }
            for b in c.bones() {
                if !sk.bones.contains_key(&b) {
                    return Some(format!("references missing bone {b}"));
                }
            }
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
    }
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
        }
    }

    // 6 + 7. constraints
    for (cid, c) in &s.constraints {
        if let Some(m) = constraint_problem(s, c) {
            out.push(Problem::err(format!("{sk}: constraint {cid}: {m}")));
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
