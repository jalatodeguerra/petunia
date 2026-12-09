//! Rigging panels: FABRIK and transform constraints (with keyable mix fields), bone masks,
//! mix track preview and bone collections.
//!
//! The mix tracks are view state: they decide what the viewport evaluates in Animate mode and
//! are never saved. Masks and collections are document data edited through commands.

use std::collections::BTreeSet;

use petunia_core::clip::{ConstraintChannel, Track, TrackTarget};
use petunia_core::doc::Command;
use petunia_core::eval::{SampleMode, sample_scalar};
use petunia_core::id::{BoneId, BoneMaskId, ClipId, ConstraintId};
use petunia_core::runtime::MAX_FABRIK_ITERATIONS;
use petunia_core::skeleton::{BoneCollection, BoneMask, Constraint, Skeleton, TransformChannels};
use serde::Serialize;

use crate::anim::EditorMode;
use crate::editor::Editor;
use crate::graph::{constraint_channel_name, parse_constraint_channel};

const TRANSFORM_CHANNELS: [ConstraintChannel; 6] = [
    ConstraintChannel::Rotate,
    ConstraintChannel::X,
    ConstraintChannel::Y,
    ConstraintChannel::ScaleX,
    ConstraintChannel::ScaleY,
    ConstraintChannel::ShearY,
];

/// One edit of a FABRIK or transform constraint from the panel.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(tag = "field", rename_all = "snake_case")]
pub enum ConstraintEdit {
    Name {
        value: String,
    },
    /// Target bone id.
    Target {
        value: String,
    },
    Iterations {
        value: f64,
    },
    Tolerance {
        value: f64,
    },
    /// FABRIK mix, or the mix of one transform channel (`channel`).
    Mix {
        channel: String,
        value: f64,
    },
    Offset {
        channel: String,
        value: f64,
    },
    Stretch {
        value: bool,
    },
    Local {
        value: bool,
    },
}

/// Preview mix track (view state).
#[derive(Clone, Debug, PartialEq)]
pub struct MixTrack {
    pub id: u32,
    pub clip: ClipId,
    pub weight: f32,
    pub additive: bool,
    pub mask: Option<BoneMaskId>,
    pub enabled: bool,
}

/// Edit of a preview mix track.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(tag = "field", rename_all = "snake_case")]
pub enum MixEdit {
    Clip {
        value: String,
    },
    Weight {
        value: f64,
    },
    Additive {
        value: bool,
    },
    /// Mask id, or `""` for the whole rig.
    Mask {
        value: String,
    },
    Enabled {
        value: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConstraintCard {
    pub id: String,
    pub name: String,
    /// `"fabrik"` or `"transform"`.
    pub kind: &'static str,
    pub target: String,
    pub bones: Vec<String>,
    pub involves_selected: bool,
    pub iterations: u32,
    pub max_iterations: u32,
    pub tolerance: f32,
    pub stretch: bool,
    pub local: bool,
    /// FABRIK: the mix at index 0. Transform: rotation, x, y, scale x, scale y, shear y.
    pub mix: Vec<f32>,
    pub offset: Vec<f32>,
    pub channels: Vec<&'static str>,
    /// Per channel: `"none"`, `"animated"` or `"keyed"` (Animate mode only).
    pub key_state: Vec<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NameId {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MaskItem {
    pub id: String,
    pub name: String,
    pub bones: Vec<String>,
    pub include_descendants: bool,
    /// Bones the mask covers (descendants included).
    pub covered: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MixItem {
    pub id: u32,
    pub clip: String,
    pub weight: f32,
    pub additive: bool,
    pub mask: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionItem {
    pub name: String,
    pub visible: bool,
    pub bones: usize,
    /// Selected bones that belong to it.
    pub selected: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RiggingView {
    pub constraints: Vec<ConstraintCard>,
    pub bones: Vec<NameId>,
    pub masks: Vec<MaskItem>,
    pub mix: Vec<MixItem>,
    pub clips: Vec<NameId>,
    pub collections: Vec<CollectionItem>,
    pub selected_bones: usize,
}

fn unique_name<'a>(base: &str, taken: impl Iterator<Item = &'a str> + Clone) -> String {
    let mut n = 1;
    loop {
        let cand = format!("{base} {n}");
        if taken.clone().all(|t| t != cand) {
            return cand;
        }
        n += 1;
    }
}

/// Bones of `sk` in tree order (parents first), for pickers.
pub fn bones_in_order(sk: &Skeleton) -> Vec<BoneId> {
    let tree = crate::view::bone_tree(sk);
    let mut out = Vec::new();
    let mut stack = vec![sk.root_bone];
    while let Some(b) = stack.pop() {
        out.push(b);
        if let Some(k) = tree.get(&b) {
            stack.extend(k.iter().rev().copied());
        }
    }
    out
}

fn depth(sk: &Skeleton, mut b: BoneId) -> usize {
    let mut d = 0;
    while let Some(p) = sk.bones.get(&b).and_then(|x| x.parent) {
        d += 1;
        b = p;
        if d > sk.bones.len() {
            break;
        }
    }
    d
}

/// Whether a bone is hidden by its collections: it belongs to at least one collection and
/// every collection it belongs to is hidden. Bones in no collection are always shown.
pub fn bone_hidden(sk: &Skeleton, b: BoneId) -> bool {
    let Some(bone) = sk.bones.get(&b) else {
        return false;
    };
    let mut any = false;
    for name in &bone.collections {
        match sk.bone_collections.iter().find(|c| &c.name == name) {
            Some(c) => {
                any = true;
                if c.visible {
                    return false;
                }
            }
            None => return false,
        }
    }
    any
}

impl Editor {
    // ----- constraints -----

    fn new_constraint_id(&mut self) -> petunia_core::id::ConstraintId {
        self.ids.mint()
    }

    fn selection_chain(&self) -> Option<(Vec<BoneId>, BoneId)> {
        let sk = self.skeleton()?;
        let sel = &self.selection;
        let target = sel.active.filter(|a| sel.contains(*a))?;
        let mut chain: Vec<BoneId> = sel.bones.iter().copied().filter(|b| *b != target).collect();
        chain.sort_by_key(|b| depth(sk, *b));
        if chain.is_empty() {
            return None;
        }
        Some((chain, target))
    }

    /// Add a FABRIK chain from the selection: the selected bones form the chain (a parent
    /// chain) and the active bone is the target.
    pub fn add_fabrik_from_selection(&mut self) -> Option<ConstraintId> {
        if self.modal.is_some() {
            return None;
        }
        let Some((chain, target)) = self.selection_chain() else {
            self.message =
                "FABRIK needs a chain of selected bones and the active bone as target".into();
            return None;
        };
        let sk = self.skeleton()?;
        let linked = chain
            .windows(2)
            .all(|w| sk.bones.get(&w[1]).and_then(|b| b.parent) == Some(w[0]));
        if !linked || chain.iter().any(|b| sk.is_descendant_or_self(target, *b)) {
            self.message =
                "FABRIK needs the selected bones to form one parent chain, with the target outside it (the active bone)".into();
            return None;
        }
        let name = unique_name("FABRIK", sk.constraints.values().map(|c| c.name()));
        let id = self.new_constraint_id();
        self.add_constraint(
            id,
            Constraint::Fabrik {
                name,
                chain,
                target_bone: target,
                iterations: 10,
                tolerance: 0.01,
                mix: 1.0,
                stretch: false,
            },
        )
    }

    /// Add a transform constraint: the active bone is the target and the other selected bones
    /// are constrained to it.
    pub fn add_transform_from_selection(&mut self) -> Option<ConstraintId> {
        if self.modal.is_some() {
            return None;
        }
        let Some((bones, target)) = self.selection_chain() else {
            self.message =
                "Transform constraint needs bones to constrain and the active bone as target"
                    .into();
            return None;
        };
        let sk = self.skeleton()?;
        if bones.iter().any(|b| sk.is_descendant_or_self(target, *b)) {
            self.message =
                "The target of a transform constraint cannot be a child of a constrained bone"
                    .into();
            return None;
        }
        let name = unique_name("Transform", sk.constraints.values().map(|c| c.name()));
        let id = self.new_constraint_id();
        self.add_constraint(
            id,
            Constraint::Transform {
                name,
                bones,
                target_bone: target,
                mix: TransformChannels::ONE,
                offset: TransformChannels::ZERO,
                local: false,
            },
        )
    }

    fn add_constraint(&mut self, id: ConstraintId, constraint: Constraint) -> Option<ConstraintId> {
        let skeleton = self.skeleton;
        match self.history.execute(
            &mut self.doc,
            Command::AddConstraint {
                skeleton,
                id,
                constraint,
            },
        ) {
            Ok(_) => Some(id),
            Err(e) => {
                self.message = format!("Add constraint failed: {e}");
                None
            }
        }
    }

    /// Remove a constraint together with the tracks that key it (one undo step).
    pub fn remove_constraint_full(&mut self, id: ConstraintId) {
        let skeleton = self.skeleton;
        let mut cmds = Vec::new();
        for (cid, clip) in &self.doc.clips {
            for t in clip.tracks.keys() {
                if t.constraint() == Some(id) {
                    cmds.push(Command::RemoveTrack {
                        clip: *cid,
                        target: t.clone(),
                    });
                }
            }
        }
        cmds.push(Command::RemoveConstraint {
            skeleton,
            constraint: id,
        });
        self.run_transaction("Remove constraint", cmds);
    }

    fn channel_of(c: &Constraint, name: &str) -> Option<ConstraintChannel> {
        let ch = parse_constraint_channel(name)?;
        c.has_channel(ch).then_some(ch)
    }

    /// The mix a channel shows at the playhead: the keyed curve when animated, else the field.
    fn constraint_mix_at(&self, id: ConstraintId, c: &Constraint, ch: ConstraintChannel) -> f32 {
        if let Some((_, clip)) = self.active_clip()
            && self.mode == EditorMode::Animate
            && let Some(Track::Scalar(keys)) = clip.tracks.get(&TrackTarget::ConstraintMix(id, ch))
            && let Some(v) = sample_scalar(keys, self.playhead())
        {
            return v;
        }
        match (c, ch.transform_index()) {
            (Constraint::Fabrik { mix, .. }, None) => *mix,
            (Constraint::Transform { mix, .. }, Some(i)) => mix.to_array()[i],
            _ => 0.0,
        }
    }

    fn channel_key_state(&self, id: ConstraintId, ch: ConstraintChannel) -> &'static str {
        if self.mode != EditorMode::Animate {
            return "none";
        }
        let Some((_, clip)) = self.active_clip() else {
            return "none";
        };
        match clip.tracks.get(&TrackTarget::ConstraintMix(id, ch)) {
            Some(Track::Scalar(keys)) if keys.iter().any(|k| k.time == self.playhead_ticks()) => {
                "keyed"
            }
            Some(_) => "animated",
            None => "none",
        }
    }

    /// Edit a FABRIK or transform constraint. A mix field of an animated channel writes a key
    /// at the playhead (with auto-key), like Blender; otherwise the constraint's own value.
    pub fn edit_constraint(
        &mut self,
        id: ConstraintId,
        edit: &ConstraintEdit,
    ) -> Result<(), String> {
        let Some(c) = self
            .skeleton()
            .and_then(|s| s.constraints.get(&id))
            .cloned()
        else {
            return Err("no such constraint".into());
        };
        if matches!(c, Constraint::TwoBoneIk { .. }) {
            return Err("two-bone IK is edited in its own panel".into());
        }
        let finite = |v: f64| {
            if v.is_finite() {
                Ok(v as f32)
            } else {
                Err("not a number".to_string())
            }
        };
        let mut c = c;
        match (edit, &mut c) {
            (
                ConstraintEdit::Name { value },
                Constraint::Fabrik { name, .. } | Constraint::Transform { name, .. },
            ) => {
                let v = value.trim();
                if v.is_empty() {
                    return Ok(());
                }
                *name = v.to_string();
            }
            (
                ConstraintEdit::Target { value },
                Constraint::Fabrik { target_bone, .. } | Constraint::Transform { target_bone, .. },
            ) => *target_bone = crate::panels::pid(value)?,
            (ConstraintEdit::Iterations { value }, Constraint::Fabrik { iterations, .. }) => {
                *iterations =
                    (finite(*value)?.round() as i64).clamp(1, MAX_FABRIK_ITERATIONS as i64) as u32;
            }
            (ConstraintEdit::Tolerance { value }, Constraint::Fabrik { tolerance, .. }) => {
                *tolerance = finite(*value)?.max(0.0);
            }
            (ConstraintEdit::Stretch { value }, Constraint::Fabrik { stretch, .. }) => {
                *stretch = *value
            }
            (ConstraintEdit::Local { value }, Constraint::Transform { local, .. }) => {
                *local = *value
            }
            (ConstraintEdit::Mix { channel, value }, _) => {
                let ch = Self::channel_of(&c, channel).ok_or("no such channel")?;
                let v = finite(*value)?.clamp(0.0, 1.0);
                if self.mode == EditorMode::Animate && self.constraint_channel_animated(id, ch) {
                    if !self.anim.auto_key {
                        self.message =
                            "This mix is animated: turn on auto-key or use the key button".into();
                        return Ok(());
                    }
                    self.graph_insert_scalar_key(TrackTarget::ConstraintMix(id, ch), v);
                    return Ok(());
                }
                match (&mut c, ch.transform_index()) {
                    (Constraint::Fabrik { mix, .. }, None) => *mix = v,
                    (Constraint::Transform { mix, .. }, Some(i)) => {
                        let mut a = mix.to_array();
                        a[i] = v;
                        *mix = TransformChannels::from_array(a);
                    }
                    _ => return Err("no such channel".into()),
                }
            }
            (ConstraintEdit::Offset { channel, value }, Constraint::Transform { offset, .. }) => {
                let ch = parse_constraint_channel(channel).ok_or("no such channel")?;
                let i = ch.transform_index().ok_or("no such channel")?;
                let mut a = offset.to_array();
                a[i] = finite(*value)?;
                *offset = TransformChannels::from_array(a);
            }
            _ => return Err("that field does not belong to this constraint".into()),
        }
        let skeleton = self.skeleton;
        self.run_cmd(Command::SetConstraint {
            skeleton,
            constraint: id,
            value: c,
        });
        Ok(())
    }

    fn constraint_channel_animated(&self, id: ConstraintId, ch: ConstraintChannel) -> bool {
        self.active_clip()
            .is_some_and(|(_, c)| c.tracks.contains_key(&TrackTarget::ConstraintMix(id, ch)))
    }

    /// The diamond button of a mix field: key the current value at the playhead, or remove the
    /// key that is there (Animate mode).
    pub fn toggle_constraint_key(&mut self, id: ConstraintId, channel: &str) -> Result<(), String> {
        if self.mode != EditorMode::Animate {
            self.message = "Switch to Animate mode to key a mix".into();
            return Ok(());
        }
        let c = self
            .skeleton()
            .and_then(|s| s.constraints.get(&id))
            .cloned()
            .ok_or("no such constraint")?;
        let ch = Self::channel_of(&c, channel).ok_or("no such channel")?;
        let target = TrackTarget::ConstraintMix(id, ch);
        if self.channel_key_state(id, ch) == "keyed" {
            let Some((clip, _)) = self.active_clip() else {
                return Ok(());
            };
            let time = self.playhead_ticks();
            self.run_cmd(Command::RemoveKeyframe { clip, target, time });
        } else {
            let v = self.constraint_mix_at(id, &c, ch);
            self.graph_insert_scalar_key(target, v);
        }
        Ok(())
    }

    fn constraint_cards(&self, sk: &Skeleton) -> Vec<ConstraintCard> {
        let name = |b: BoneId| {
            sk.bones
                .get(&b)
                .map_or_else(|| "?".to_string(), |b| b.name.clone())
        };
        sk.constraint_order
            .iter()
            .filter_map(|id| Some((*id, sk.constraints.get(id)?)))
            .filter_map(|(id, c)| {
                let involves_selected = c.bones().iter().any(|b| self.selection.contains(*b));
                match c {
                    Constraint::TwoBoneIk { .. } => None,
                    Constraint::Fabrik {
                        name: n,
                        chain,
                        target_bone,
                        iterations,
                        tolerance,
                        stretch,
                        ..
                    } => Some(ConstraintCard {
                        id: id.to_string(),
                        name: n.clone(),
                        kind: "fabrik",
                        target: target_bone.to_string(),
                        bones: chain.iter().map(|b| name(*b)).collect(),
                        involves_selected,
                        iterations: *iterations,
                        max_iterations: MAX_FABRIK_ITERATIONS,
                        tolerance: *tolerance,
                        stretch: *stretch,
                        local: false,
                        mix: vec![self.constraint_mix_at(id, c, ConstraintChannel::Mix)],
                        offset: Vec::new(),
                        channels: vec!["mix"],
                        key_state: vec![self.channel_key_state(id, ConstraintChannel::Mix)],
                    }),
                    Constraint::Transform {
                        name: n,
                        bones,
                        target_bone,
                        offset,
                        local,
                        ..
                    } => Some(ConstraintCard {
                        id: id.to_string(),
                        name: n.clone(),
                        kind: "transform",
                        target: target_bone.to_string(),
                        bones: bones.iter().map(|b| name(*b)).collect(),
                        involves_selected,
                        iterations: 0,
                        max_iterations: 0,
                        tolerance: 0.0,
                        stretch: false,
                        local: *local,
                        mix: TRANSFORM_CHANNELS
                            .iter()
                            .map(|ch| self.constraint_mix_at(id, c, *ch))
                            .collect(),
                        offset: offset.to_array().to_vec(),
                        channels: TRANSFORM_CHANNELS
                            .iter()
                            .map(|c| constraint_channel_name(*c))
                            .collect(),
                        key_state: TRANSFORM_CHANNELS
                            .iter()
                            .map(|ch| self.channel_key_state(id, *ch))
                            .collect(),
                    }),
                }
            })
            .collect()
    }

    // ----- masks -----

    /// Create a bone mask from the selected bones.
    pub fn mask_add_from_selection(&mut self, include_descendants: bool) -> Option<BoneMaskId> {
        let sk = self.skeleton()?;
        if self.selection.is_empty() {
            self.message = "Select the bones the mask should cover first".into();
            return None;
        }
        let name = unique_name("Mask", sk.masks.values().map(|m| m.name.as_str()));
        let mut mask = BoneMask::new(name, self.selection.bones.iter().copied());
        mask.include_descendants = include_descendants;
        let id: BoneMaskId = self.ids.mint();
        let skeleton = self.skeleton;
        self.run_cmd(Command::AddBoneMask { skeleton, id, mask });
        self.skeleton()
            .is_some_and(|s| s.masks.contains_key(&id))
            .then_some(id)
    }

    /// Edit a mask: rename, toggle "include descendants", or replace its bones with the selection.
    pub fn mask_edit(
        &mut self,
        id: BoneMaskId,
        name: Option<&str>,
        include_descendants: Option<bool>,
        from_selection: bool,
    ) {
        let Some(mut m) = self.skeleton().and_then(|s| s.masks.get(&id)).cloned() else {
            return;
        };
        if let Some(n) = name {
            let n = n.trim();
            if n.is_empty() {
                return;
            }
            m.name = n.to_string();
        }
        if let Some(d) = include_descendants {
            m.include_descendants = d;
        }
        if from_selection {
            if self.selection.is_empty() {
                self.message = "Select bones to set the mask from".into();
                return;
            }
            m.bones = self.selection.bones.iter().copied().collect();
        }
        let skeleton = self.skeleton;
        self.run_cmd(Command::SetBoneMask {
            skeleton,
            id,
            mask: m,
        });
    }

    pub fn mask_remove(&mut self, id: BoneMaskId) {
        let skeleton = self.skeleton;
        self.run_cmd(Command::RemoveBoneMask { skeleton, id });
        for t in &mut self.panels.mix {
            if t.mask == Some(id) {
                t.mask = None;
            }
        }
    }

    // ----- mix track preview -----

    pub fn mix_add(&mut self) {
        let active = self.active_clip_id();
        let clip = self
            .clip_list()
            .into_iter()
            .map(|(id, _)| id)
            .find(|id| Some(*id) != active)
            .or(active);
        let Some(clip) = clip else {
            self.message = "Create a clip to mix first".into();
            return;
        };
        self.panels.next_mix += 1;
        let id = self.panels.next_mix;
        self.panels.mix.push(MixTrack {
            id,
            clip,
            weight: 1.0,
            additive: false,
            mask: None,
            enabled: true,
        });
    }

    pub fn mix_remove(&mut self, id: u32) {
        self.panels.mix.retain(|t| t.id != id);
    }

    pub fn mix_edit(&mut self, id: u32, edit: &MixEdit) -> Result<(), String> {
        let Some(t) = self.panels.mix.iter_mut().find(|t| t.id == id) else {
            return Err("no such mix track".into());
        };
        match edit {
            MixEdit::Clip { value } => t.clip = crate::panels::pid(value)?,
            MixEdit::Weight { value } if value.is_finite() => {
                t.weight = (*value as f32).clamp(0.0, 1.0)
            }
            MixEdit::Weight { .. } => {}
            MixEdit::Additive { value } => t.additive = *value,
            MixEdit::Mask { value } => {
                t.mask = if value.is_empty() {
                    None
                } else {
                    Some(crate::panels::pid(value)?)
                }
            }
            MixEdit::Enabled { value } => t.enabled = *value,
        }
        Ok(())
    }

    /// The enabled preview mix tracks as clips to sample: `(clip, weight, mode, mask name)`.
    /// Tracks whose clip is the active one or is gone are skipped.
    pub fn mix_preview_clips(
        &self,
    ) -> Vec<(
        petunia_core::clip::AnimationClip,
        f32,
        SampleMode,
        Option<String>,
    )> {
        let active = self.active_clip_id();
        let sk = self.skeleton();
        self.panels
            .mix
            .iter()
            .filter(|t| t.enabled && Some(t.clip) != active)
            .filter_map(|t| {
                let clip = self.doc.clips.get(&t.clip)?.clone();
                let mask = t
                    .mask
                    .and_then(|m| sk.and_then(|s| s.masks.get(&m)))
                    .map(|m| m.name.clone());
                let mode = if t.additive {
                    SampleMode::Additive
                } else {
                    SampleMode::Override
                };
                Some((clip, t.weight, mode, mask))
            })
            .collect()
    }

    // ----- bone collections -----

    pub fn collection_add(&mut self) {
        let Some(sk) = self.skeleton() else { return };
        let name = unique_name(
            "Collection",
            sk.bone_collections.iter().map(|c| c.name.as_str()),
        );
        let skeleton = self.skeleton;
        let index = sk.bone_collections.len() as u32;
        self.run_cmd(Command::AddBoneCollection {
            skeleton,
            index,
            collection: BoneCollection::new(name),
        });
    }

    pub fn collection_rename(&mut self, name: &str, new_name: &str) {
        let new_name = new_name.trim();
        if new_name.is_empty() || new_name == name {
            return;
        }
        let skeleton = self.skeleton;
        self.run_cmd(Command::RenameBoneCollection {
            skeleton,
            name: name.to_string(),
            new_name: new_name.to_string(),
        });
    }

    /// Remove a collection; its member bones just leave it (one undo step).
    pub fn collection_remove(&mut self, name: &str) {
        let Some(sk) = self.skeleton() else { return };
        let skeleton = self.skeleton;
        let mut cmds: Vec<Command> = sk
            .bones
            .iter()
            .filter(|(_, b)| b.collections.contains(name))
            .map(|(id, b)| {
                let mut c = b.collections.clone();
                c.remove(name);
                Command::SetBoneCollections {
                    skeleton,
                    bone: *id,
                    collections: c,
                }
            })
            .collect();
        cmds.push(Command::RemoveBoneCollection {
            skeleton,
            name: name.to_string(),
        });
        self.run_transaction("Remove bone collection", cmds);
    }

    pub fn collection_set_visible(&mut self, name: &str, visible: bool) {
        let skeleton = self.skeleton;
        self.run_cmd(Command::SetBoneCollectionVisible {
            skeleton,
            name: name.to_string(),
            visible,
        });
        // A hidden bone cannot stay selected.
        let hidden: Vec<BoneId> = self
            .skeleton()
            .map(|s| {
                self.selection
                    .bones
                    .iter()
                    .copied()
                    .filter(|b| bone_hidden(s, *b))
                    .collect()
            })
            .unwrap_or_default();
        for b in hidden {
            self.selection.bones.remove(&b);
        }
        if self
            .selection
            .active
            .is_some_and(|a| !self.selection.bones.contains(&a))
        {
            self.selection.active = self.selection.bones.iter().next().copied();
        }
    }

    /// Add the selected bones to a collection, or take them out of it.
    pub fn collection_assign_selected(&mut self, name: &str, assign: bool) {
        let Some(sk) = self.skeleton() else { return };
        if !sk.bone_collections.iter().any(|c| c.name == name) {
            return;
        }
        let skeleton = self.skeleton;
        let cmds: Vec<Command> = self
            .selection
            .bones
            .iter()
            .filter_map(|b| {
                let bone = sk.bones.get(b)?;
                let mut c: BTreeSet<String> = bone.collections.clone();
                let changed = if assign {
                    c.insert(name.to_string())
                } else {
                    c.remove(name)
                };
                changed.then_some(Command::SetBoneCollections {
                    skeleton,
                    bone: *b,
                    collections: c,
                })
            })
            .collect();
        self.run_transaction(
            if assign {
                "Assign to bone collection"
            } else {
                "Remove from bone collection"
            },
            cmds,
        );
    }

    /// Select every bone of a collection (hidden bones excluded).
    pub fn collection_select(&mut self, name: &str) {
        let Some(sk) = self.skeleton() else { return };
        let bones: Vec<BoneId> = sk
            .bones
            .iter()
            .filter(|(id, b)| b.collections.contains(name) && !bone_hidden(sk, **id))
            .map(|(id, _)| *id)
            .collect();
        if bones.is_empty() {
            return;
        }
        self.selection.select_all(bones.clone());
        self.selection.bones = bones.iter().copied().collect();
        self.selection.active = bones.first().copied();
    }

    // ----- view -----

    pub fn rigging_view(&self) -> RiggingView {
        let Some(sk) = self.skeleton() else {
            return RiggingView {
                constraints: Vec::new(),
                bones: Vec::new(),
                masks: Vec::new(),
                mix: Vec::new(),
                clips: Vec::new(),
                collections: Vec::new(),
                selected_bones: 0,
            };
        };
        let bones = bones_in_order(sk)
            .into_iter()
            .filter_map(|b| {
                Some(NameId {
                    id: b.to_string(),
                    name: sk.bones.get(&b)?.name.clone(),
                })
            })
            .collect();
        let masks = sk
            .masks
            .iter()
            .map(|(id, m)| MaskItem {
                id: id.to_string(),
                name: m.name.clone(),
                bones: m
                    .bones
                    .iter()
                    .filter_map(|b| sk.bones.get(b).map(|b| b.name.clone()))
                    .collect(),
                include_descendants: m.include_descendants,
                covered: m.resolve(sk).len(),
            })
            .collect();
        let clips: Vec<NameId> = self
            .clip_list()
            .into_iter()
            .map(|(id, c)| NameId {
                id: id.to_string(),
                name: c.name.clone(),
            })
            .collect();
        let mix = self
            .panels
            .mix
            .iter()
            .map(|t| MixItem {
                id: t.id,
                clip: t.clip.to_string(),
                weight: t.weight,
                additive: t.additive,
                mask: t.mask.map(|m| m.to_string()).unwrap_or_default(),
                enabled: t.enabled,
            })
            .collect();
        let collections = sk
            .bone_collections
            .iter()
            .map(|c| CollectionItem {
                name: c.name.clone(),
                visible: c.visible,
                bones: sk
                    .bones
                    .values()
                    .filter(|b| b.collections.contains(&c.name))
                    .count(),
                selected: self
                    .selection
                    .bones
                    .iter()
                    .filter(|b| {
                        sk.bones
                            .get(b)
                            .is_some_and(|b| b.collections.contains(&c.name))
                    })
                    .count(),
            })
            .collect();
        RiggingView {
            constraints: self.constraint_cards(sk),
            bones,
            masks,
            mix,
            clips,
            collections,
            selected_bones: self.selection.bones.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use petunia_core::clip::{Interp, KeyValue, Keyframe};

    fn bone(e: &Editor, name: &str) -> BoneId {
        let sk = e.skeleton().unwrap();
        *sk.bones.iter().find(|(_, b)| b.name == name).unwrap().0
    }

    fn select(e: &mut Editor, names: &[&str], active: &str) {
        let ids: Vec<BoneId> = names.iter().map(|n| bone(e, n)).collect();
        e.selection.bones = ids.iter().copied().collect();
        e.selection.active = Some(bone(e, active));
    }

    #[test]
    fn fabrik_from_a_selected_chain_and_a_target() {
        let mut e = Editor::new_project();
        // root -> spine is a chain; head hangs off spine, so it is a valid outside target.
        select(&mut e, &["root", "spine", "head"], "head");
        assert!(
            e.add_fabrik_from_selection().is_none(),
            "head is a child of the chain"
        );
        select(&mut e, &["spine", "arm_l", "root"], "root");
        let id = e.add_fabrik_from_selection();
        // spine -> arm_l is a chain; the root is above it, so it is a valid target.
        let id = id.expect("chain with an outside target");
        let Constraint::Fabrik {
            chain,
            target_bone,
            iterations,
            ..
        } = &e.skeleton().unwrap().constraints[&id]
        else {
            panic!()
        };
        assert_eq!(chain.len(), 2);
        assert_eq!(*target_bone, bone(&e, "root"));
        assert_eq!(*iterations, 10);
        // A broken chain is refused with a message.
        select(&mut e, &["root", "arm_l"], "head");
        assert!(e.add_fabrik_from_selection().is_none());
        assert!(e.message.contains("chain"));
    }

    #[test]
    fn transform_constraint_edits_are_commands_with_core_validation() {
        let mut e = Editor::new_project();
        select(&mut e, &["arm_l", "arm_r"], "arm_r");
        let id = e.add_transform_from_selection().unwrap();
        e.edit_constraint(
            id,
            &ConstraintEdit::Mix {
                channel: "rotate".into(),
                value: 0.25,
            },
        )
        .unwrap();
        e.edit_constraint(
            id,
            &ConstraintEdit::Offset {
                channel: "x".into(),
                value: 4.0,
            },
        )
        .unwrap();
        e.edit_constraint(id, &ConstraintEdit::Local { value: true })
            .unwrap();
        let Constraint::Transform {
            mix, offset, local, ..
        } = &e.skeleton().unwrap().constraints[&id]
        else {
            panic!()
        };
        assert_eq!(mix.rotation, 0.25);
        assert_eq!(offset.x, 4.0);
        assert!(*local);
        // A field of the other kind is refused.
        assert!(
            e.edit_constraint(id, &ConstraintEdit::Iterations { value: 3.0 })
                .is_err()
        );
        // A bad channel is refused.
        assert!(
            e.edit_constraint(
                id,
                &ConstraintEdit::Mix {
                    channel: "mix".into(),
                    value: 1.0
                }
            )
            .is_err()
        );
        // Undo restores step by step.
        e.history.undo(&mut e.doc);
        e.history.undo(&mut e.doc);
        e.history.undo(&mut e.doc);
        let Constraint::Transform { mix, .. } = &e.skeleton().unwrap().constraints[&id] else {
            panic!()
        };
        assert_eq!(mix.rotation, 1.0);
    }

    #[test]
    fn keying_a_mix_field_creates_constraint_mix_keys_and_animate_edits_key() {
        let mut e = Editor::new_project();
        select(&mut e, &["spine", "arm_l", "root"], "root");
        let id = e.add_fabrik_from_selection().unwrap();
        // Setup mode refuses.
        e.toggle_constraint_key(id, "mix").unwrap();
        assert!(
            e.doc
                .clips
                .values()
                .all(|c| c.tracks.keys().all(|t| t.constraint() != Some(id)))
        );
        e.set_mode(EditorMode::Animate);
        e.toggle_constraint_key(id, "mix").unwrap();
        let target = TrackTarget::ConstraintMix(id, ConstraintChannel::Mix);
        let (_, clip) = e.active_clip().unwrap();
        let Track::Scalar(keys) = &clip.tracks[&target] else {
            panic!()
        };
        assert_eq!(keys[0].value, 1.0);
        assert_eq!(e.rigging_view().constraints[0].key_state, vec!["keyed"]);
        // Editing the animated mix with auto-key writes a key, not the constraint.
        e.set_frame(4.0);
        e.edit_constraint(
            id,
            &ConstraintEdit::Mix {
                channel: "mix".into(),
                value: 0.5,
            },
        )
        .unwrap();
        let (_, clip) = e.active_clip().unwrap();
        let Track::Scalar(keys) = &clip.tracks[&target] else {
            panic!()
        };
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[1].value, 0.5);
        let Constraint::Fabrik { mix, .. } = &e.skeleton().unwrap().constraints[&id] else {
            panic!()
        };
        assert_eq!(*mix, 1.0);
        // The card shows the animated value; the diamond removes the key again.
        assert_eq!(e.rigging_view().constraints[0].mix, vec![0.5]);
        e.toggle_constraint_key(id, "mix").unwrap();
        let (_, clip) = e.active_clip().unwrap();
        let Track::Scalar(keys) = &clip.tracks[&target] else {
            panic!()
        };
        assert_eq!(keys.len(), 1);
        // The key is a plain linear key (graph interpolation can change it).
        assert_eq!(keys[0].interp, Interp::Linear);
        // Removing the constraint removes its tracks in one undo step.
        e.remove_constraint_full(id);
        assert!(e.skeleton().unwrap().constraints.is_empty());
        assert!(!e.active_clip().unwrap().1.tracks.contains_key(&target));
        e.history.undo(&mut e.doc);
        assert!(e.active_clip().unwrap().1.tracks.contains_key(&target));
    }

    #[test]
    fn masks_from_the_selection_include_descendants() {
        let mut e = Editor::new_project();
        select(&mut e, &["spine"], "spine");
        let id = e.mask_add_from_selection(true).unwrap();
        let v = e.rigging_view();
        let m = v.masks.iter().find(|m| m.id == id.to_string()).unwrap();
        assert!(m.include_descendants);
        assert!(m.covered > 1, "spine and its children");
        e.mask_edit(id, Some("Upper body"), Some(false), false);
        let v = e.rigging_view();
        assert_eq!(v.masks[0].name, "Upper body");
        assert_eq!(v.masks[0].covered, 1);
        select(&mut e, &["arm_l", "arm_r"], "arm_l");
        e.mask_edit(id, None, None, true);
        assert_eq!(e.rigging_view().masks[0].covered, 2);
        e.mask_remove(id);
        assert!(e.rigging_view().masks.is_empty());
        // Nothing selected: no mask.
        e.selection.clear();
        assert!(e.mask_add_from_selection(false).is_none());
    }

    fn keyed_clip(e: &mut Editor, name: &str, b: &str, deg: f32) -> ClipId {
        let id = e.new_clip().unwrap();
        e.rename_clip(name);
        let bone = bone(e, b);
        e.run_cmd(Command::SetKeyframe {
            clip: id,
            target: TrackTarget::BoneRotation(bone),
            key: KeyValue::Scalar(Keyframe::linear(
                petunia_core::time::Ticks(0),
                deg.to_radians(),
            )),
        });
        id
    }

    #[test]
    fn mix_preview_blends_a_masked_clip_over_the_active_one() {
        let mut e = Editor::new_project();
        e.set_mode(EditorMode::Animate);
        let base = keyed_clip(&mut e, "base", "arm_l", 20.0);
        let other = keyed_clip(&mut e, "wave", "arm_r", 40.0);
        e.select_clip(base);
        let arm_r = bone(&e, "arm_r");
        let arm_l = bone(&e, "arm_l");
        let rot = |e: &Editor, b: BoneId| e.pose_frame().local[&b].rotation;
        let _ = arm_l;
        let before = rot(&e, arm_r);
        e.mix_add();
        let tid = e.panels.mix[0].id;
        e.mix_edit(
            tid,
            &MixEdit::Clip {
                value: other.to_string(),
            },
        )
        .unwrap();
        assert_eq!(e.panels.mix[0].clip, other);
        let with_mix = rot(&e, arm_r);
        assert!(
            (with_mix - before - 40f32.to_radians()).abs() < 1e-3,
            "{with_mix} vs {before}"
        );
        // Half weight.
        e.mix_edit(tid, &MixEdit::Weight { value: 0.5 }).unwrap();
        assert!((rot(&e, arm_r) - before - 20f32.to_radians()).abs() < 1e-3);
        // A mask that excludes arm_r leaves it untouched.
        select(&mut e, &["arm_l"], "arm_l");
        let mask = e.mask_add_from_selection(false).unwrap();
        e.mix_edit(
            tid,
            &MixEdit::Mask {
                value: mask.to_string(),
            },
        )
        .unwrap();
        assert!((rot(&e, arm_r) - before).abs() < 1e-4);
        // A disabled track does nothing and the doc was never touched by the preview.
        e.mix_edit(
            tid,
            &MixEdit::Mask {
                value: String::new(),
            },
        )
        .unwrap();
        e.mix_edit(tid, &MixEdit::Enabled { value: false }).unwrap();
        assert!((rot(&e, arm_r) - before).abs() < 1e-4);
        e.mix_remove(tid);
        assert!(e.panels.mix.is_empty());
    }

    #[test]
    fn collections_assign_hide_and_remove() {
        let mut e = Editor::new_project();
        e.collection_add();
        let name = e.skeleton().unwrap().bone_collections[0].name.clone();
        select(&mut e, &["arm_l", "arm_r"], "arm_r");
        e.collection_assign_selected(&name, true);
        let sk = e.skeleton().unwrap();
        assert!(sk.bones[&bone(&e, "arm_l")].collections.contains(&name));
        assert_eq!(e.rigging_view().collections[0].bones, 2);
        // Hiding the collection hides its bones from the viewport and the selection.
        e.collection_set_visible(&name, false);
        let v = crate::view::build_view(&e);
        assert!(
            v.bones
                .iter()
                .all(|b| b.name != "arm_l" && b.name != "arm_r")
        );
        assert!(e.selection.bones.is_empty() || !e.selection.contains(bone(&e, "arm_l")));
        // A bone in a visible collection too stays shown.
        e.collection_add();
        let other = e.skeleton().unwrap().bone_collections[1].name.clone();
        e.selection.set_only(bone(&e, "arm_l"));
        e.collection_assign_selected(&other, true);
        assert!(!bone_hidden(e.skeleton().unwrap(), bone(&e, "arm_l")));
        assert!(bone_hidden(e.skeleton().unwrap(), bone(&e, "arm_r")));
        e.collection_set_visible(&name, true);
        // Rename keeps membership; remove drops it from the bones in one undo step.
        e.collection_rename(&other, "Left");
        assert!(
            e.skeleton().unwrap().bones[&bone(&e, "arm_l")]
                .collections
                .contains("Left")
        );
        e.collection_remove("Left");
        assert!(
            !e.skeleton().unwrap().bones[&bone(&e, "arm_l")]
                .collections
                .contains("Left")
        );
        assert_eq!(e.skeleton().unwrap().bone_collections.len(), 1);
        e.history.undo(&mut e.doc);
        assert_eq!(e.skeleton().unwrap().bone_collections.len(), 2);
        assert!(
            e.skeleton().unwrap().bones[&bone(&e, "arm_l")]
                .collections
                .contains("Left")
        );
        // Unassign.
        e.collection_assign_selected("Left", false);
        assert!(
            !e.skeleton().unwrap().bones[&bone(&e, "arm_l")]
                .collections
                .contains("Left")
        );
    }
}
