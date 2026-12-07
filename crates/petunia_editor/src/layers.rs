//! Layer panel operations: visibility and lock (per-user view state), opacity, blend mode,
//! rename, reorder, grouping. Document edits are core commands; view-state toggles never
//! touch the document, so they do not dirty the project or enter the undo stack.

use std::collections::BTreeSet;

use petunia_core::doc::Command;
use petunia_core::id::{LayerGroupId, SlotId};
use petunia_core::skeleton::{BlendMode, LayerNode, Skeleton};
use petunia_format::ViewState;

use crate::editor::Editor;

/// Deepest layer-group nesting walked (guards against cyclic damaged data).
const MAX_DEPTH: usize = 64;

/// A layer row id in the dope sheet and layers list: a layer (slot) or a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerRef {
    Layer(SlotId),
    Group(LayerGroupId),
}

impl LayerRef {
    pub fn node(self) -> LayerNode {
        match self {
            LayerRef::Layer(s) => LayerNode::Layer(s),
            LayerRef::Group(g) => LayerNode::Group(g),
        }
    }
}

/// Slots hidden or locked by themselves or by an enclosing group.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LayerFlags {
    pub hidden: BTreeSet<SlotId>,
    pub locked: BTreeSet<SlotId>,
}

/// Effective hidden and locked slots (a group's flag applies to everything inside it).
pub fn layer_flags(sk: &Skeleton, vs: &ViewState) -> LayerFlags {
    fn walk(
        sk: &Skeleton,
        vs: &ViewState,
        nodes: &[LayerNode],
        hidden: bool,
        locked: bool,
        depth: usize,
        out: &mut LayerFlags,
    ) {
        if depth > MAX_DEPTH {
            return;
        }
        for n in nodes {
            match *n {
                LayerNode::Layer(s) => {
                    if hidden || vs.hidden_slots.contains(&s) {
                        out.hidden.insert(s);
                    }
                    if locked || vs.locked_slots.contains(&s) {
                        out.locked.insert(s);
                    }
                }
                LayerNode::Group(g) => {
                    if let Some(group) = sk.layer_groups.get(&g) {
                        walk(
                            sk,
                            vs,
                            &group.children,
                            hidden || vs.hidden_layer_groups.contains(&g),
                            locked || vs.locked_layer_groups.contains(&g),
                            depth + 1,
                            out,
                        );
                    }
                }
            }
        }
    }
    let mut out = LayerFlags::default();
    walk(sk, vs, &sk.layers, false, false, 0, &mut out);
    out
}

/// Every slot inside a group, nested groups included.
pub fn group_slots(sk: &Skeleton, g: LayerGroupId) -> Vec<SlotId> {
    fn walk(sk: &Skeleton, nodes: &[LayerNode], depth: usize, out: &mut Vec<SlotId>) {
        if depth > MAX_DEPTH {
            return;
        }
        for n in nodes {
            match *n {
                LayerNode::Layer(s) => out.push(s),
                LayerNode::Group(g) => {
                    if let Some(group) = sk.layer_groups.get(&g) {
                        walk(sk, &group.children, depth + 1, out);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    if let Some(group) = sk.layer_groups.get(&g) {
        walk(sk, &group.children, 0, &mut out);
    }
    out
}

/// Where a node sits: its parent group and index among the siblings.
pub fn locate(sk: &Skeleton, node: LayerNode) -> Option<(Option<LayerGroupId>, usize)> {
    if let Some(i) = sk.layers.iter().position(|n| *n == node) {
        return Some((None, i));
    }
    for (g, group) in &sk.layer_groups {
        if let Some(i) = group.children.iter().position(|n| *n == node) {
            return Some((Some(*g), i));
        }
    }
    None
}

fn toggle<T: Ord + Copy>(set: &mut BTreeSet<T>, v: T) -> bool {
    if !set.remove(&v) {
        set.insert(v);
        true
    } else {
        false
    }
}

impl Editor {
    /// Show or hide a layer or group in the viewport (view state, not undoable, not dirty).
    pub fn toggle_layer_hidden(&mut self, r: LayerRef) {
        match r {
            LayerRef::Layer(s) => toggle(&mut self.view_state.hidden_slots, s),
            LayerRef::Group(g) => toggle(&mut self.view_state.hidden_layer_groups, g),
        };
    }

    /// Lock or unlock a layer or group (view state). Locked layers refuse cel and key edits.
    pub fn toggle_layer_locked(&mut self, r: LayerRef) {
        match r {
            LayerRef::Layer(s) => toggle(&mut self.view_state.locked_slots, s),
            LayerRef::Group(g) => toggle(&mut self.view_state.locked_layer_groups, g),
        };
    }

    /// Fold or unfold a group row (view state).
    pub fn toggle_group_collapsed(&mut self, g: LayerGroupId) {
        toggle(&mut self.view_state.collapsed_layer_groups, g);
    }

    /// Open or close the channel rows of a bone in the dope sheet (view state).
    pub fn toggle_bone_expanded(&mut self, b: petunia_core::id::BoneId) {
        toggle(&mut self.view_state.expanded_timeline_bones, b);
    }

    pub fn select_layer(&mut self, s: Option<SlotId>) {
        self.dope.active_layer =
            s.filter(|s| self.skeleton().is_some_and(|sk| sk.slots.contains_key(s)));
    }

    /// Opacity of a layer (the alpha of its colour) or a group, 0 to 1. One undo step.
    pub fn set_layer_opacity(&mut self, r: LayerRef, opacity: f32) {
        if !opacity.is_finite() {
            return;
        }
        let opacity = opacity.clamp(0.0, 1.0);
        let skeleton = self.skeleton;
        let Some(sk) = self.skeleton() else { return };
        let cmd = match r {
            LayerRef::Layer(slot) => {
                let Some(s) = sk.slots.get(&slot) else { return };
                let mut color = s.color;
                color[3] = opacity;
                Command::SetSlotColor {
                    skeleton,
                    slot,
                    color,
                }
            }
            LayerRef::Group(group) => {
                let Some(g) = sk.layer_groups.get(&group) else {
                    return;
                };
                Command::SetLayerGroup {
                    skeleton,
                    group,
                    name: g.name.clone(),
                    opacity,
                }
            }
        };
        self.run_cmd(cmd);
    }

    pub fn set_layer_blend(&mut self, slot: SlotId, blend_mode: BlendMode) {
        let skeleton = self.skeleton;
        if self
            .skeleton()
            .and_then(|sk| sk.slots.get(&slot))
            .is_some_and(|s| s.blend_mode != blend_mode)
        {
            self.run_cmd(Command::SetSlotBlendMode {
                skeleton,
                slot,
                blend_mode,
            });
        }
    }

    pub fn rename_layer(&mut self, r: LayerRef, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        let skeleton = self.skeleton;
        let Some(sk) = self.skeleton() else { return };
        let cmd = match r {
            LayerRef::Layer(slot) => {
                if sk.slots.get(&slot).is_none_or(|s| s.name == name) {
                    return;
                }
                Command::RenameSlot {
                    skeleton,
                    slot,
                    name: name.to_string(),
                }
            }
            LayerRef::Group(group) => {
                let Some(g) = sk.layer_groups.get(&group) else {
                    return;
                };
                if g.name == name {
                    return;
                }
                Command::SetLayerGroup {
                    skeleton,
                    group,
                    name: name.to_string(),
                    opacity: g.opacity,
                }
            }
        };
        self.run_cmd(cmd);
    }

    /// Move a layer or group into `parent` at `index` (back-to-front order, as stored).
    /// One undo step. Refused when a group would land inside itself.
    pub fn move_layer(&mut self, r: LayerRef, parent: Option<LayerGroupId>, index: u32) {
        let skeleton = self.skeleton;
        let node = r.node();
        // No-op moves (same place) would only fill the undo stack.
        let same =
            self.skeleton().and_then(|sk| locate(sk, node)) == Some((parent, index as usize));
        if same {
            return;
        }
        self.run_cmd(Command::MoveLayerNode {
            skeleton,
            node,
            parent,
            index,
        });
    }

    /// A new group. With a layer or group selected the group takes its place and wraps it;
    /// otherwise an empty group goes on top. One undo step.
    pub fn new_layer_group(&mut self, wrap: Option<LayerRef>) -> Option<LayerGroupId> {
        let skeleton = self.skeleton;
        let (parent, index) = match wrap {
            Some(r) => {
                let (p, i) = self.skeleton().and_then(|sk| locate(sk, r.node()))?;
                (p, i as u32)
            }
            None => (None, self.skeleton()?.layers.len() as u32),
        };
        let id: LayerGroupId = self.ids.mint();
        let n = self.skeleton().map_or(0, |sk| sk.layer_groups.len()) + 1;
        let mut ops = vec![Command::AddLayerGroup {
            skeleton,
            id,
            name: format!("Group {n}"),
            parent,
            index,
        }];
        if let Some(r) = wrap {
            ops.push(Command::MoveLayerNode {
                skeleton,
                node: r.node(),
                parent: Some(id),
                index: 0,
            });
        }
        self.run_transaction("New group", ops);
        self.skeleton()
            .is_some_and(|sk| sk.layer_groups.contains_key(&id))
            .then_some(id)
    }

    /// Dissolve a group: its children take its place, in order. One undo step.
    pub fn ungroup(&mut self, group: LayerGroupId) {
        let skeleton = self.skeleton;
        let Some(sk) = self.skeleton() else { return };
        let Some(g) = sk.layer_groups.get(&group) else {
            return;
        };
        let Some((parent, index)) = locate(sk, LayerNode::Group(group)) else {
            return;
        };
        let mut ops = Vec::new();
        // Each child goes just before the group, in order; the group then slides right.
        for (i, child) in g.children.iter().enumerate() {
            ops.push(Command::MoveLayerNode {
                skeleton,
                node: *child,
                parent,
                index: (index + i) as u32,
            });
        }
        ops.push(Command::RemoveLayerGroup { skeleton, group });
        self.run_transaction("Ungroup", ops);
        self.view_state.hidden_layer_groups.remove(&group);
        self.view_state.locked_layer_groups.remove(&group);
        self.view_state.collapsed_layer_groups.remove(&group);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::Camera2D;
    use crate::editor::ViewRect;

    fn editor() -> Editor {
        let mut e = Editor::new_project();
        e.view = ViewRect::default();
        e.camera = Camera2D::default();
        e
    }

    fn slot(e: &Editor, name: &str) -> SlotId {
        let sk = e.skeleton().unwrap();
        *sk.slots.iter().find(|(_, s)| s.name == name).unwrap().0
    }

    #[test]
    fn view_state_toggles_do_not_dirty_or_enter_undo() {
        let mut e = editor();
        let head = slot(&e, "head");
        let group = *e.skeleton().unwrap().layer_groups.keys().next().unwrap();
        assert!(!e.is_dirty());
        e.toggle_layer_hidden(LayerRef::Layer(head));
        e.toggle_layer_locked(LayerRef::Layer(head));
        e.toggle_layer_hidden(LayerRef::Group(group));
        e.toggle_group_collapsed(group);
        assert!(!e.is_dirty(), "view state is not document state");
        assert!(!e.history.can_undo());
        assert!(e.view_state.hidden_slots.contains(&head));
        assert!(e.view_state.locked_slots.contains(&head));
        e.toggle_layer_hidden(LayerRef::Layer(head));
        assert!(!e.view_state.hidden_slots.contains(&head));
    }

    #[test]
    fn a_group_flag_covers_every_layer_inside() {
        let mut e = editor();
        let group = *e.skeleton().unwrap().layer_groups.keys().next().unwrap();
        e.toggle_layer_hidden(LayerRef::Group(group));
        e.toggle_layer_locked(LayerRef::Group(group));
        let sk = e.skeleton().unwrap();
        let flags = layer_flags(sk, &e.view_state);
        assert_eq!(flags.hidden.len(), sk.slots.len());
        assert_eq!(flags.locked.len(), sk.slots.len());
    }

    #[test]
    fn opacity_blend_and_rename_are_single_undo_steps() {
        let mut e = editor();
        let head = slot(&e, "head");
        e.set_layer_opacity(LayerRef::Layer(head), 0.5);
        assert_eq!(e.skeleton().unwrap().slots[&head].color[3], 0.5);
        assert!(e.undo());
        assert_eq!(e.skeleton().unwrap().slots[&head].color[3], 1.0);
        e.set_layer_blend(head, BlendMode::Multiply);
        assert_eq!(
            e.skeleton().unwrap().slots[&head].blend_mode,
            BlendMode::Multiply
        );
        assert!(e.undo());
        e.rename_layer(LayerRef::Layer(head), "  face ");
        assert_eq!(e.skeleton().unwrap().slots[&head].name, "face");
        assert!(e.undo());
        assert_eq!(e.skeleton().unwrap().slots[&head].name, "head");
        let group = *e.skeleton().unwrap().layer_groups.keys().next().unwrap();
        e.set_layer_opacity(LayerRef::Group(group), 0.25);
        assert_eq!(e.skeleton().unwrap().layer_groups[&group].opacity, 0.25);
        e.rename_layer(LayerRef::Group(group), "Hero");
        let g = &e.skeleton().unwrap().layer_groups[&group];
        assert_eq!((g.name.as_str(), g.opacity), ("Hero", 0.25));
    }

    #[test]
    fn reorder_moves_a_layer_and_undoes_in_one_step() {
        let mut e = editor();
        let group = *e.skeleton().unwrap().layer_groups.keys().next().unwrap();
        let head = slot(&e, "head");
        let before = e.skeleton().unwrap().layer_groups[&group].children.clone();
        let head_at = before
            .iter()
            .position(|n| *n == LayerNode::Layer(head))
            .unwrap();
        assert!(head_at > 0);
        e.move_layer(LayerRef::Layer(head), Some(group), 0);
        let after = e.skeleton().unwrap().layer_groups[&group].children.clone();
        assert_eq!(after.first(), Some(&LayerNode::Layer(head)));
        assert_eq!(after.len(), before.len());
        assert!(e.undo());
        assert_eq!(e.skeleton().unwrap().layer_groups[&group].children, before);
        // Same place: nothing recorded.
        let n = e.history.can_undo();
        e.move_layer(LayerRef::Layer(head), Some(group), head_at as u32);
        assert_eq!(e.history.can_undo(), n);
        // A group cannot move into itself.
        e.move_layer(LayerRef::Group(group), Some(group), 0);
        assert!(e.message.contains("failed"), "{}", e.message);
    }

    #[test]
    fn new_group_wraps_and_ungroup_restores_order() {
        let mut e = editor();
        let head = slot(&e, "head");
        let top: Vec<LayerNode> = e.skeleton().unwrap().layers.clone();
        let g = e.new_layer_group(Some(LayerRef::Layer(head))).unwrap();
        let sk = e.skeleton().unwrap();
        assert_eq!(sk.layer_groups[&g].children, vec![LayerNode::Layer(head)]);
        assert_eq!(locate(sk, LayerNode::Layer(head)), Some((Some(g), 0)));
        assert!(e.undo(), "wrapping is one undo step");
        assert!(!e.skeleton().unwrap().layer_groups.contains_key(&g));
        assert_eq!(e.skeleton().unwrap().layers, top);
        assert!(e.redo());
        e.ungroup(g);
        let sk = e.skeleton().unwrap();
        assert!(!sk.layer_groups.contains_key(&g));
        assert!(locate(sk, LayerNode::Layer(head)).is_some());
        // Ungrouping the demo's own group keeps every layer in order.
        let demo = *sk
            .layer_groups
            .iter()
            .find(|(_, g)| g.name == "Character")
            .unwrap()
            .0;
        let kids = sk.layer_groups[&demo].children.clone();
        let flat_before = sk.flatten_layers();
        e.ungroup(demo);
        let sk = e.skeleton().unwrap();
        assert_eq!(sk.flatten_layers(), flat_before, "draw order is unchanged");
        assert!(kids.iter().all(|k| locate(sk, *k).is_some()));
        assert!(e.undo());
        assert_eq!(e.skeleton().unwrap().layer_groups[&demo].children, kids);
    }

    #[test]
    fn empty_group_goes_on_top() {
        let mut e = editor();
        let g = e.new_layer_group(None).unwrap();
        let sk = e.skeleton().unwrap();
        assert_eq!(sk.layers.last(), Some(&LayerNode::Group(g)));
    }
}
