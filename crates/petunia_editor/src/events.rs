//! Events, draw order keys and the layer flags of the layers panel: event definitions,
//! event keys at the playhead (the Events row of the dope sheet), draw order keys made by
//! moving a layer in Animate mode, and the layer clip toggle.

use petunia_core::clip::{EventKey, KeyValue, Keyframe, Track, TrackTarget};
use petunia_core::doc::Command;
use petunia_core::id::{EventId, SlotId};
use petunia_core::skeleton::{EventDef, LayerNode, Skeleton};
use serde::Serialize;

use crate::anim::EditorMode;
use crate::editor::Editor;
use crate::layers::locate;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EventDefView {
    pub id: String,
    pub name: String,
    pub int: i32,
    pub float: f32,
    pub string: String,
}

/// The one selected event key, for the payload editor.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EventKeyView {
    /// Time in ticks.
    pub t: i64,
    pub frame: i64,
    pub name: String,
    pub int: i32,
    pub float: f32,
    pub string: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventsView {
    pub defs: Vec<EventDefView>,
    pub selected: Option<EventKeyView>,
    /// Events keyed in the active clip.
    pub keys: usize,
}

/// Layer flags of one row of the layers panel.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerExtra {
    pub clip: bool,
    /// Why the clip toggle is disabled (the tooltip), or `None` when it works.
    pub clip_blocked: Option<String>,
    pub can_up: bool,
    pub can_down: bool,
}

fn node_slots(
    sk: &Skeleton,
    nodes: &[LayerNode],
    out: &mut Vec<(SlotId, bool, usize, usize)>,
    depth: usize,
) {
    if depth > 64 {
        return;
    }
    let mut has_base = false;
    let n = nodes.len();
    for (i, node) in nodes.iter().enumerate() {
        match node {
            LayerNode::Layer(s) => {
                let clipping = sk.slots.get(s).is_some_and(|x| x.clip_to_below);
                // Clipping needs a non-clipping layer below in the same group.
                out.push((*s, has_base, i, n));
                if !clipping {
                    has_base = true;
                }
            }
            LayerNode::Group(g) => {
                has_base = false;
                if let Some(grp) = sk.layer_groups.get(g) {
                    node_slots(sk, &grp.children, out, depth + 1);
                }
            }
        }
    }
}

impl Editor {
    // ----- event definitions -----

    pub fn event_add(&mut self) -> Option<EventId> {
        let sk = self.skeleton()?;
        let mut n = sk.events.len() + 1;
        let name = loop {
            let cand = format!("event{n}");
            if sk.events.values().all(|e| e.name != cand) {
                break cand;
            }
            n += 1;
        };
        let id: EventId = self.ids.mint();
        let skeleton = self.skeleton;
        self.run_cmd(Command::AddEvent {
            skeleton,
            id,
            def: EventDef::new(name),
        });
        self.skeleton()
            .is_some_and(|s| s.events.contains_key(&id))
            .then_some(id)
    }

    /// Change a definition (name and default payload). Event keys fire by name, so renaming
    /// leaves keys of the old name alone.
    pub fn event_set(&mut self, id: EventId, def: EventDef) {
        let skeleton = self.skeleton;
        if !def.float.is_finite() {
            return;
        }
        self.run_cmd(Command::SetEvent { skeleton, id, def });
    }

    pub fn event_remove(&mut self, id: EventId) {
        let skeleton = self.skeleton;
        self.run_cmd(Command::RemoveEvent { skeleton, id });
    }

    // ----- event keys -----

    /// Add an event key named `name` at the playhead, with the definition's default payload.
    /// An event key already at that frame is replaced.
    pub fn event_key_add(&mut self, name: &str) {
        if self.mode != EditorMode::Animate {
            self.message = "Switch to Animate mode to key events".into();
            return;
        }
        let Some((clip, _)) = self.active_clip() else {
            return;
        };
        let def = self
            .skeleton()
            .and_then(|s| s.events.values().find(|e| e.name == name))
            .cloned()
            .unwrap_or_else(|| EventDef::new(name));
        let key = EventKey {
            name: def.name,
            int: def.int,
            float_bits: def.float.to_bits(),
            string: def.string,
        };
        let time = self.playhead_ticks();
        self.run_cmd(Command::SetKeyframe {
            clip,
            target: TrackTarget::Events,
            key: KeyValue::Events(Keyframe::stepped(time, key)),
        });
        self.dope.keys.clear();
        self.dope.keys.insert(crate::dopesheet::KeyRef {
            target: TrackTarget::Events,
            time,
        });
    }

    /// Edit the payload of the event key at `time` (ticks).
    pub fn event_key_set(&mut self, time: i64, key: EventKey) {
        let Some((clip, c)) = self.active_clip() else {
            return;
        };
        let Some(Track::Events(keys)) = c.tracks.get(&TrackTarget::Events) else {
            return;
        };
        let Some(old) = keys.iter().find(|k| k.time.0 == time) else {
            return;
        };
        if !f32::from_bits(key.float_bits).is_finite() {
            return;
        }
        let mut k = old.clone();
        k.value = key;
        self.run_cmd(Command::SetKeyframe {
            clip,
            target: TrackTarget::Events,
            key: KeyValue::Events(k),
        });
    }

    pub fn events_view(&self) -> EventsView {
        let defs = self
            .skeleton()
            .map(|sk| {
                sk.events
                    .iter()
                    .map(|(id, e)| EventDefView {
                        id: id.to_string(),
                        name: e.name.clone(),
                        int: e.int,
                        float: e.float,
                        string: e.string.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut selected = None;
        let mut keys = 0;
        if let Some((_, clip)) = self.active_clip()
            && let Some(Track::Events(ks)) = clip.tracks.get(&TrackTarget::Events)
        {
            keys = ks.len();
            let sel: Vec<_> = self
                .dope
                .keys
                .iter()
                .filter(|k| k.target == TrackTarget::Events)
                .collect();
            if let [one] = sel.as_slice()
                && let Some(k) = ks.iter().find(|k| k.time == one.time)
            {
                selected = Some(EventKeyView {
                    t: k.time.0,
                    frame: k.time.0 / self.anim_frame_ticks().max(1),
                    name: k.value.name.clone(),
                    int: k.value.int,
                    float: f32::from_bits(k.value.float_bits),
                    string: k.value.string.clone(),
                });
            }
        }
        EventsView {
            defs,
            selected,
            keys,
        }
    }

    // ----- draw order -----

    /// Move a layer one step towards the front (`delta > 0`) or the back. In Setup mode this
    /// reorders the layer inside its group. In Animate mode with auto-key it keys the draw
    /// order at the playhead: the order shown now with the layer moved, stored as sparse
    /// offsets from the setup order.
    pub fn layer_reorder(&mut self, slot: SlotId, delta: i32) {
        if delta == 0 || self.modal.is_some() {
            return;
        }
        if self.mode == EditorMode::Animate {
            self.draw_order_key_move(slot, delta);
            return;
        }
        let Some(sk) = self.skeleton() else { return };
        let Some((parent, idx)) = locate(sk, LayerNode::Layer(slot)) else {
            return;
        };
        let len = match parent {
            Some(g) => sk.layer_groups.get(&g).map_or(0, |g| g.children.len()),
            None => sk.layers.len(),
        };
        let new = idx as i64 + delta as i64;
        if new < 0 || new >= len as i64 {
            return;
        }
        let skeleton = self.skeleton;
        self.run_cmd(Command::MoveLayerNode {
            skeleton,
            node: LayerNode::Layer(slot),
            parent,
            index: new as u32,
        });
    }

    fn draw_order_key_move(&mut self, slot: SlotId, delta: i32) {
        if !self.anim.auto_key {
            self.message = "Turn on auto-key to key the draw order".into();
            return;
        }
        let Some((clip, _)) = self.active_clip() else {
            return;
        };
        let Some(sk) = self.skeleton() else { return };
        let setup: Vec<SlotId> = sk.flatten_layers().into_iter().map(|(s, _)| s).collect();
        let mut order = self.pose_frame().draw_order;
        if order.len() != setup.len() {
            order = setup.clone();
        }
        let Some(from) = order.iter().position(|s| *s == slot) else {
            return;
        };
        let to = (from as i64 + delta as i64).clamp(0, order.len() as i64 - 1) as usize;
        if to == from {
            return;
        }
        let s = order.remove(from);
        order.insert(to, s);
        let offsets = draw_order_offsets(&setup, &order);
        let time = self.playhead_ticks();
        self.run_cmd(Command::SetKeyframe {
            clip,
            target: TrackTarget::DrawOrder,
            key: KeyValue::DrawOrder(Keyframe::stepped(time, offsets)),
        });
        self.dope.keys.clear();
        self.dope.keys.insert(crate::dopesheet::KeyRef {
            target: TrackTarget::DrawOrder,
            time,
        });
    }

    // ----- layer clipping and per-layer flags -----

    /// Turn "clip to the layer below" on or off. Refused with a message when the layer has
    /// no non-clipping layer below it in its group.
    pub fn layer_set_clip(&mut self, slot: SlotId, on: bool) {
        let skeleton = self.skeleton;
        self.run_cmd(Command::SetSlotClip {
            skeleton,
            slot,
            clip_to_below: on,
        });
    }

    /// Per-layer flags keyed by dope sheet row id (`l:<slot>`).
    pub fn layer_extras(&self) -> std::collections::BTreeMap<String, LayerExtra> {
        let mut out = std::collections::BTreeMap::new();
        let Some(sk) = self.skeleton() else {
            return out;
        };
        let mut all = Vec::new();
        node_slots(sk, &sk.layers, &mut all, 0);
        let flat = sk.flatten_layers();
        let animate = self.mode == EditorMode::Animate;
        for (slot, has_base, idx, len) in all {
            let Some(s) = sk.slots.get(&slot) else {
                continue;
            };
            let clip = s.clip_to_below;
            let blocked = (!clip && !has_base)
                .then(|| "Needs a non-clipping layer below it in its group to clip to".to_string());
            let pos = flat.iter().position(|(x, _)| *x == slot).unwrap_or(0);
            let (can_down, can_up) = if animate {
                (pos > 0, pos + 1 < flat.len())
            } else {
                (idx > 0, idx + 1 < len)
            };
            out.insert(
                crate::dopesheet::RowId::Layer(slot).format(),
                LayerExtra {
                    clip,
                    clip_blocked: blocked,
                    can_up,
                    can_down,
                },
            );
        }
        out
    }
}

/// Sparse draw order offsets turning `setup` into `order` (slots whose index changed).
pub fn draw_order_offsets(setup: &[SlotId], order: &[SlotId]) -> Vec<(SlotId, i32)> {
    let mut out: Vec<(SlotId, i32)> = setup
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let j = order.iter().position(|o| o == s)?;
            (i != j).then_some((*s, j as i32 - i as i32))
        })
        .collect();
    out.sort_by_key(|(s, _)| *s);
    out
}

/// Layers back to front with their group alpha: the setup order, or the order with the draw
/// order keys of the pose applied when the pose carries one.
pub fn layer_order(sk: &Skeleton, frame: &crate::animate::PoseFrame) -> Vec<(SlotId, f32)> {
    let flat = sk.flatten_layers();
    if frame.draw_order.len() != flat.len() {
        return flat;
    }
    let alpha: std::collections::BTreeMap<SlotId, f32> = flat.into_iter().collect();
    frame
        .draw_order
        .iter()
        .filter_map(|s| Some((*s, *alpha.get(s)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::EditorMode;
    use petunia_core::skeleton::LayerNode;

    fn animating() -> Editor {
        let mut e = Editor::new_project();
        e.set_mode(EditorMode::Animate);
        e
    }

    fn slots(e: &Editor) -> Vec<SlotId> {
        e.skeleton()
            .unwrap()
            .flatten_layers()
            .into_iter()
            .map(|(s, _)| s)
            .collect()
    }

    #[test]
    fn event_definitions_add_edit_remove() {
        let mut e = Editor::new_project();
        let id = e.event_add().unwrap();
        e.event_set(
            id,
            EventDef {
                name: "footstep".into(),
                int: 2,
                float: 0.5,
                string: "left".into(),
            },
        );
        assert_eq!(e.skeleton().unwrap().events[&id].name, "footstep");
        let v = e.events_view();
        assert_eq!(v.defs.len(), 1);
        assert_eq!(v.defs[0].int, 2);
        e.event_remove(id);
        assert!(e.skeleton().unwrap().events.is_empty());
    }

    #[test]
    fn event_keys_use_the_definition_defaults_and_can_be_edited_and_moved() {
        let mut e = animating();
        let id = e.event_add().unwrap();
        e.event_set(
            id,
            EventDef {
                name: "footstep".into(),
                int: 7,
                float: 1.5,
                string: "s".into(),
            },
        );
        e.set_frame(4.0);
        e.event_key_add("footstep");
        let (_, clip) = e.active_clip().unwrap();
        let Track::Events(keys) = &clip.tracks[&TrackTarget::Events] else {
            panic!()
        };
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].time.0, 4 * 250);
        assert_eq!(keys[0].value.int, 7);
        assert_eq!(f32::from_bits(keys[0].value.float_bits), 1.5);
        // The selected key is shown for editing.
        let v = e.events_view();
        assert_eq!(v.selected.as_ref().unwrap().frame, 4);
        // Edit the payload.
        e.event_key_set(
            1000,
            EventKey {
                name: "footstep".into(),
                int: 9,
                float_bits: 2.0f32.to_bits(),
                string: "right".into(),
            },
        );
        assert_eq!(e.events_view().selected.unwrap().string, "right");
        // Move it with the dope sheet (+3 frames), then delete it.
        e.dope_move_keys(3);
        let (_, clip) = e.active_clip().unwrap();
        let Track::Events(keys) = &clip.tracks[&TrackTarget::Events] else {
            panic!()
        };
        assert_eq!(keys[0].time.0, 7 * 250);
        e.dope_delete_keys();
        assert!(
            !e.active_clip()
                .unwrap()
                .1
                .tracks
                .contains_key(&TrackTarget::Events)
        );
    }

    #[test]
    fn event_keys_need_animate_mode() {
        let mut e = Editor::new_project();
        e.event_key_add("x");
        assert!(
            e.doc
                .clips
                .values()
                .all(|c| !c.tracks.contains_key(&TrackTarget::Events))
        );
    }

    #[test]
    fn moving_a_layer_in_animate_mode_keys_the_draw_order_and_leaves_setup_alone() {
        let mut e = animating();
        let setup = slots(&e);
        assert!(setup.len() >= 2);
        e.set_frame(2.0);
        e.layer_reorder(setup[0], 1);
        assert_eq!(slots(&e), setup, "the setup order is untouched");
        let (_, clip) = e.active_clip().unwrap();
        let Track::DrawOrder(keys) = &clip.tracks[&TrackTarget::DrawOrder] else {
            panic!()
        };
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].time.0, 500);
        let mut want = setup.clone();
        want.swap(0, 1);
        // The evaluated order at the playhead is the moved one.
        assert_eq!(e.pose_frame().draw_order, want);
        // Before the key the setup order shows.
        e.set_frame(0.0);
        assert_eq!(e.pose_frame().draw_order, setup);
        // One undo step.
        e.history.undo(&mut e.doc);
        assert!(
            !e.active_clip()
                .unwrap()
                .1
                .tracks
                .contains_key(&TrackTarget::DrawOrder)
        );
    }

    #[test]
    fn draw_order_keys_need_auto_key_and_setup_mode_reorders_the_layer_tree() {
        let mut e = animating();
        let setup = slots(&e);
        e.anim.auto_key = false;
        e.layer_reorder(setup[0], 1);
        assert!(
            !e.active_clip()
                .unwrap()
                .1
                .tracks
                .contains_key(&TrackTarget::DrawOrder)
        );
        e.set_mode(EditorMode::Setup);
        e.layer_reorder(setup[0], 1);
        let after = slots(&e);
        assert_ne!(after, setup);
        assert_eq!(after.len(), setup.len());
        // Reordering past the end does nothing.
        let top = *after.last().unwrap();
        e.layer_reorder(top, 1);
        assert_eq!(slots(&e), after);
    }

    #[test]
    fn offsets_between_orders_are_sparse() {
        let a = SlotId::from_u64(1);
        let b = SlotId::from_u64(2);
        let c = SlotId::from_u64(3);
        assert!(draw_order_offsets(&[a, b, c], &[a, b, c]).is_empty());
        let o = draw_order_offsets(&[a, b, c], &[b, a, c]);
        assert_eq!(o, vec![(a, 1), (b, -1)]);
        let _ = LayerNode::Layer(a);
    }

    #[test]
    fn clip_toggle_is_blocked_on_the_bottom_layer_and_works_above() {
        let mut e = Editor::new_project();
        let setup = slots(&e);
        let extras = e.layer_extras();
        let bottom = &extras[&crate::dopesheet::RowId::Layer(setup[0]).format()];
        assert!(bottom.clip_blocked.is_some());
        let upper = &extras[&crate::dopesheet::RowId::Layer(setup[1]).format()];
        assert!(upper.clip_blocked.is_none());
        e.layer_set_clip(setup[1], true);
        assert!(e.skeleton().unwrap().slots[&setup[1]].clip_to_below);
        assert!(e.layer_extras()[&crate::dopesheet::RowId::Layer(setup[1]).format()].clip);
        // The bottom layer is refused by the core.
        e.layer_set_clip(setup[0], true);
        assert!(!e.skeleton().unwrap().slots[&setup[0]].clip_to_below);
        assert!(e.message.contains("failed"));
    }
}
