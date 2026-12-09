//! The P2 editor panels in one place: the graph editor, skins, events, draw order, layer clip,
//! constraints, masks, mix tracks and bone collections.
//!
//! The shell sends one [`PanelAction`] per gesture (one Tauri command, `panel_action`) and
//! renders [`PanelsView`], which is part of the ViewModel. The logic lives in `graph`, `skins`,
//! `events` and `rigging`; this module is the wire layer and the view-level state they share.

use glam::Vec2;
use petunia_core::clip::EventKey;
use petunia_core::id::{Id, SkinId, parse_hex_id};
use petunia_core::skeleton::EventDef;
use serde::{Deserialize, Serialize};

use crate::editor::Editor;
use crate::events::{EventsView, LayerExtra};
use crate::graph::{GraphState, GraphView};
use crate::rigging::{ConstraintEdit, MixEdit, MixTrack, RiggingView};
use crate::session::EditorSession;
use crate::skins::SkinsView;

/// Parse a wire id (16 hex digits) into any id type.
pub fn pid<T: Id>(s: &str) -> Result<T, String> {
    parse_hex_id(s).map(T::from_raw)
}

/// View-level state of the panels (not saved with the project).
#[derive(Default)]
pub struct PanelState {
    pub graph: GraphState,
    /// The skin the viewport previews; `None` = the default skin.
    pub preview_skin: Option<SkinId>,
    /// Attachment edits go to the preview skin's own payloads.
    pub edit_in_skin: bool,
    pub mix: Vec<MixTrack>,
    pub next_mix: u32,
}

/// Everything the P2 panels render.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelsView {
    pub graph: GraphView,
    pub skins: SkinsView,
    pub events: EventsView,
    pub rigging: RiggingView,
    /// Layer clip and reorder flags by dope sheet row id (`l:<slot>`).
    pub layers: std::collections::BTreeMap<String, LayerExtra>,
}

pub fn panels_view(ed: &Editor) -> PanelsView {
    PanelsView {
        graph: ed.graph_view(),
        skins: ed.skins_view(),
        events: ed.events_view(),
        rigging: ed.rigging_view(),
        layers: ed.layer_extras(),
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PanelAction {
    // ----- graph editor -----
    GraphOpen {
        open: bool,
    },
    GraphResize {
        width: f32,
        height: f32,
    },
    /// `phase`: `down`, `move`, `up`. `button`: `left`, `middle`, `right`.
    GraphPointer {
        phase: String,
        button: String,
        x: f32,
        y: f32,
        #[serde(default)]
        shift: bool,
    },
    GraphWheel {
        x: f32,
        y: f32,
        amount: f32,
        #[serde(default)]
        ctrl: bool,
        #[serde(default)]
        shift: bool,
    },
    GraphKey {
        key: String,
        #[serde(default)]
        ctrl: bool,
        #[serde(default)]
        alt: bool,
    },
    GraphMenu {
        index: usize,
    },
    GraphPointerLeave,
    GraphFrameAll,
    GraphOnlySelected {
        on: bool,
    },
    // ----- skins -----
    SkinAdd,
    SkinRename {
        skin: String,
        name: String,
    },
    SkinRemove {
        skin: String,
    },
    /// `skin: null` previews the default skin.
    SkinPreview {
        skin: Option<String>,
    },
    SkinEditIn {
        on: bool,
    },
    SkinOverride {
        slot: String,
        attachment: String,
        on: bool,
    },
    // ----- events -----
    EventAdd,
    EventSet {
        id: String,
        name: String,
        int: i32,
        float: f32,
        string: String,
    },
    EventRemove {
        id: String,
    },
    EventKeyAdd {
        name: String,
    },
    EventKeySet {
        time: i64,
        name: String,
        int: i32,
        float: f32,
        string: String,
    },
    // ----- layers -----
    LayerReorder {
        slot: String,
        delta: i32,
    },
    LayerClip {
        slot: String,
        on: bool,
    },
    // ----- constraints -----
    ConstraintAddFabrik,
    ConstraintAddTransform,
    ConstraintEdit {
        id: String,
        #[serde(flatten)]
        edit: ConstraintEdit,
    },
    ConstraintKey {
        id: String,
        channel: String,
    },
    ConstraintRemove {
        id: String,
    },
    // ----- masks and mix tracks -----
    MaskAdd {
        include_descendants: bool,
    },
    MaskEdit {
        id: String,
        name: Option<String>,
        include_descendants: Option<bool>,
        #[serde(default)]
        from_selection: bool,
    },
    MaskRemove {
        id: String,
    },
    MixAdd,
    MixRemove {
        id: u32,
    },
    MixEdit {
        id: u32,
        #[serde(flatten)]
        edit: MixEdit,
    },
    // ----- bone collections -----
    CollectionAdd,
    CollectionRename {
        name: String,
        new_name: String,
    },
    CollectionRemove {
        name: String,
    },
    CollectionVisible {
        name: String,
        visible: bool,
    },
    CollectionAssign {
        name: String,
        assign: bool,
    },
    CollectionSelect {
        name: String,
    },
}

impl PanelAction {
    /// Edits made from sliders and text fields inside a Properties gesture (edit_begin /
    /// edit_end): they must not close the gesture's transaction.
    fn keeps_gesture(&self) -> bool {
        matches!(
            self,
            PanelAction::ConstraintEdit { .. }
                | PanelAction::MixEdit { .. }
                | PanelAction::EventSet { .. }
                | PanelAction::EventKeySet { .. }
        )
    }

    /// Graph pointer traffic never touches Properties gestures.
    fn is_graph(&self) -> bool {
        matches!(
            self,
            PanelAction::GraphOpen { .. }
                | PanelAction::GraphResize { .. }
                | PanelAction::GraphPointer { .. }
                | PanelAction::GraphWheel { .. }
                | PanelAction::GraphKey { .. }
                | PanelAction::GraphMenu { .. }
                | PanelAction::GraphPointerLeave
                | PanelAction::GraphFrameAll
                | PanelAction::GraphOnlySelected { .. }
        )
    }
}

impl Editor {
    /// Apply one panel action. Errors go to the status line.
    pub fn panel_action(&mut self, a: PanelAction) -> Result<(), String> {
        use PanelAction as A;
        match a {
            A::GraphOpen { open } => self.graph_set_open(open),
            A::GraphResize { width, height } => self.graph_resize(width, height),
            A::GraphPointer {
                phase,
                button,
                x,
                y,
                shift,
            } => self.graph_pointer(&phase, &button, Vec2::new(x, y), shift),
            A::GraphWheel {
                x,
                y,
                amount,
                ctrl,
                shift,
            } => self.graph_wheel(Vec2::new(x, y), amount, ctrl, shift),
            A::GraphKey { key, ctrl, alt } => {
                self.graph_key(&key, ctrl, alt);
            }
            A::GraphMenu { index } => self.graph_menu_choose(index),
            A::GraphPointerLeave => self.graph_pointer_leave(),
            A::GraphFrameAll => self.graph_frame_all(),
            A::GraphOnlySelected { on } => self.graph_set_only_selected(on),
            A::SkinAdd => {
                self.skin_add();
            }
            A::SkinRename { skin, name } => self.skin_rename(pid(&skin)?, &name),
            A::SkinRemove { skin } => self.skin_remove(pid(&skin)?),
            A::SkinPreview { skin } => self.skin_set_preview(skin.as_deref().map(pid).transpose()?),
            A::SkinEditIn { on } => self.skin_set_edit_in(on),
            A::SkinOverride {
                slot,
                attachment,
                on,
            } => self.skin_set_override(pid(&slot)?, pid(&attachment)?, on),
            A::EventAdd => {
                self.event_add();
            }
            A::EventSet {
                id,
                name,
                int,
                float,
                string,
            } => self.event_set(
                pid(&id)?,
                EventDef {
                    name,
                    int,
                    float,
                    string,
                },
            ),
            A::EventRemove { id } => self.event_remove(pid(&id)?),
            A::EventKeyAdd { name } => self.event_key_add(&name),
            A::EventKeySet {
                time,
                name,
                int,
                float,
                string,
            } => self.event_key_set(
                time,
                EventKey {
                    name,
                    int,
                    float_bits: float.to_bits(),
                    string,
                },
            ),
            A::LayerReorder { slot, delta } => self.layer_reorder(pid(&slot)?, delta),
            A::LayerClip { slot, on } => self.layer_set_clip(pid(&slot)?, on),
            A::ConstraintAddFabrik => {
                self.add_fabrik_from_selection();
            }
            A::ConstraintAddTransform => {
                self.add_transform_from_selection();
            }
            A::ConstraintEdit { id, edit } => self.edit_constraint(pid(&id)?, &edit)?,
            A::ConstraintKey { id, channel } => self.toggle_constraint_key(pid(&id)?, &channel)?,
            A::ConstraintRemove { id } => self.remove_constraint_full(pid(&id)?),
            A::MaskAdd {
                include_descendants,
            } => {
                self.mask_add_from_selection(include_descendants);
            }
            A::MaskEdit {
                id,
                name,
                include_descendants,
                from_selection,
            } => self.mask_edit(
                pid(&id)?,
                name.as_deref(),
                include_descendants,
                from_selection,
            ),
            A::MaskRemove { id } => self.mask_remove(pid(&id)?),
            A::MixAdd => self.mix_add(),
            A::MixRemove { id } => self.mix_remove(id),
            A::MixEdit { id, edit } => self.mix_edit(id, &edit)?,
            A::CollectionAdd => self.collection_add(),
            A::CollectionRename { name, new_name } => self.collection_rename(&name, &new_name),
            A::CollectionRemove { name } => self.collection_remove(&name),
            A::CollectionVisible { name, visible } => self.collection_set_visible(&name, visible),
            A::CollectionAssign { name, assign } => self.collection_assign_selected(&name, assign),
            A::CollectionSelect { name } => self.collection_select(&name),
        }
        Ok(())
    }
}

impl EditorSession {
    /// Run a panel action from the shell.
    pub fn panel(&mut self, action: PanelAction) -> Result<(), String> {
        if !action.keeps_gesture() && !action.is_graph() {
            if !self.settle() {
                return Ok(());
            }
        } else if !action.is_graph() && (self.editor.mesh_busy() || self.editor.paint.stroking()) {
            return Ok(());
        }
        if self.editor.modal.is_some() && !action.is_graph() {
            return Ok(());
        }
        self.editor.panel_action(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::EditorMode;

    fn act(s: &mut EditorSession, json: &str) {
        let a: PanelAction = serde_json::from_str(json).unwrap();
        s.panel(a).unwrap();
    }

    #[test]
    fn actions_deserialize_from_the_wire_and_the_view_serializes() {
        let mut s = EditorSession::new();
        act(&mut s, r#"{"type":"skin_add"}"#);
        act(&mut s, r#"{"type":"event_add"}"#);
        act(&mut s, r#"{"type":"collection_add"}"#);
        act(&mut s, r#"{"type":"graph_open","open":true}"#);
        let v = serde_json::to_value(s.view()).unwrap();
        assert_eq!(v["panels"]["skins"]["skins"].as_array().unwrap().len(), 2);
        assert_eq!(v["panels"]["events"]["defs"].as_array().unwrap().len(), 1);
        assert_eq!(
            v["panels"]["rigging"]["collections"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(v["panels"]["graph"]["open"], true);
        // Flattened edits parse.
        let a: PanelAction = serde_json::from_str(
            r#"{"type":"constraint_edit","id":"0000000000000001","field":"mix","channel":"rotate","value":0.5}"#,
        )
        .unwrap();
        assert!(matches!(a, PanelAction::ConstraintEdit { .. }));
        let a: PanelAction =
            serde_json::from_str(r#"{"type":"mix_edit","id":1,"field":"weight","value":0.5}"#)
                .unwrap();
        assert!(matches!(a, PanelAction::MixEdit { .. }));
        assert!(serde_json::from_str::<PanelAction>(r#"{"type":"nope"}"#).is_err());
        // A bad id is an error, not a panic.
        assert!(
            s.panel(PanelAction::SkinRemove { skin: "zz".into() })
                .is_err()
        );
    }

    #[test]
    fn a_constraint_slider_drag_is_one_undo_step() {
        let mut s = EditorSession::new();
        let e = &mut s.editor;
        let sk = e.skeleton().unwrap();
        let find = |n: &str| *sk.bones.iter().find(|(_, b)| b.name == n).unwrap().0;
        let (a, b) = (find("arm_l"), find("arm_r"));
        e.selection.bones = [a, b].into_iter().collect();
        e.selection.active = Some(b);
        let id = e.add_transform_from_selection().unwrap();
        let undo_len = |s: &EditorSession| s.editor.history.can_undo();
        assert!(undo_len(&s));
        s.edit_begin("c_mix");
        for v in [0.1, 0.2, 0.3, 0.4] {
            s.panel(PanelAction::ConstraintEdit {
                id: id.to_string(),
                edit: ConstraintEdit::Mix {
                    channel: "rotate".into(),
                    value: v,
                },
            })
            .unwrap();
        }
        s.edit_end("c_mix");
        s.undo();
        let c = &s.editor.skeleton().unwrap().constraints[&id];
        let petunia_core::skeleton::Constraint::Transform { mix, .. } = c else {
            panic!()
        };
        assert_eq!(mix.rotation, 1.0, "the whole drag undone at once");
        assert!(s.editor.skeleton().unwrap().constraints.contains_key(&id));
        let _ = EditorMode::Setup;
    }
}
