//! The ViewModel: everything the shell renders, as plain serializable data.
//!
//! World space is Y-up, screen space is Y-down; `sx = w/2 + (wx - centerX) * scale`,
//! `sy = h/2 - (wy - centerY) * scale` (see [`crate::camera::Camera2D`]).
//! IDs are 16-char lowercase hex strings.

use std::collections::{BTreeMap, BTreeSet};

use glam::Vec2;
use petunia_core::doc::ProjectType;
use petunia_core::id::BoneId;
use petunia_core::math::InheritMode;
use petunia_core::skeleton::{BlendMode, LayerNode, Skeleton};
use serde::{Deserialize, Serialize};

use crate::anim::{Channel, EditorMode, clip_frames, relative_of, scalar_key_at};
use crate::animate::PoseFrame;
use crate::camera::grid_step;
use crate::dope_view::{DopeSheetView, OnionView, dope_view, onion_view};
use crate::editor::Editor;
use crate::modal::Op;
use crate::onion::{OnionFrame, onion_frames};
use crate::pose::{bone_segment, rest_2d};
use crate::sprites::{SpriteView, build_sprites};
use petunia_core::skeleton::Constraint;

/// Children of every bone reachable from the root, each bone listed once.
/// Damaged data (a parent cycle through the root) cannot make the outliner
/// recurse forever: a bone that was already reached is not listed again.
pub fn bone_tree(sk: &Skeleton) -> BTreeMap<BoneId, Vec<BoneId>> {
    let mut tree = BTreeMap::new();
    let mut seen = BTreeSet::from([sk.root_bone]);
    let mut stack = vec![sk.root_bone];
    while let Some(id) = stack.pop() {
        let mut kids = Vec::new();
        for c in sk.children(id) {
            if seen.insert(c) {
                kids.push(c);
                stack.push(c);
            }
        }
        tree.insert(id, kids);
    }
    tree
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InheritName {
    Normal,
    OnlyTranslation,
    NoRotationOrReflection,
    NoScale,
    NoScaleOrReflection,
}

impl InheritName {
    /// Parse the wire name (`"only_translation"`, ...).
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "normal" => Self::Normal,
            "only_translation" => Self::OnlyTranslation,
            "no_rotation_or_reflection" => Self::NoRotationOrReflection,
            "no_scale" => Self::NoScale,
            "no_scale_or_reflection" => Self::NoScaleOrReflection,
            _ => return None,
        })
    }
}

impl From<InheritMode> for InheritName {
    fn from(m: InheritMode) -> Self {
        match m {
            InheritMode::Normal => Self::Normal,
            InheritMode::OnlyTranslation => Self::OnlyTranslation,
            InheritMode::NoRotationOrReflection => Self::NoRotationOrReflection,
            InheritMode::NoScale => Self::NoScale,
            InheritMode::NoScaleOrReflection => Self::NoScaleOrReflection,
        }
    }
}

impl From<InheritName> for InheritMode {
    fn from(n: InheritName) -> Self {
        match n {
            InheritName::Normal => Self::Normal,
            InheritName::OnlyTranslation => Self::OnlyTranslation,
            InheritName::NoRotationOrReflection => Self::NoRotationOrReflection,
            InheritName::NoScale => Self::NoScale,
            InheritName::NoScaleOrReflection => Self::NoScaleOrReflection,
        }
    }
}

/// Wire name of a [`ProjectType`] (`"2d"`, `"3d"`, `"mixed"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ProjectKind {
    #[serde(rename = "2d")]
    TwoD,
    #[serde(rename = "3d")]
    ThreeD,
    #[serde(rename = "mixed")]
    Mixed,
}

impl ProjectKind {
    /// Parse the wire name.
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "2d" => Self::TwoD,
            "3d" => Self::ThreeD,
            "mixed" => Self::Mixed,
            _ => return None,
        })
    }
}

impl From<ProjectType> for ProjectKind {
    fn from(t: ProjectType) -> Self {
        match t {
            ProjectType::TwoD => Self::TwoD,
            ProjectType::ThreeD => Self::ThreeD,
            ProjectType::Mixed => Self::Mixed,
        }
    }
}

impl From<ProjectKind> for ProjectType {
    fn from(k: ProjectKind) -> Self {
        match k {
            ProjectKind::TwoD => Self::TwoD,
            ProjectKind::ThreeD => Self::ThreeD,
            ProjectKind::Mixed => Self::Mixed,
        }
    }
}

fn blend_label(b: BlendMode) -> &'static str {
    match b {
        BlendMode::Normal => "Normal",
        BlendMode::Additive => "Additive",
        BlendMode::Multiply => "Multiply",
        BlendMode::Screen => "Screen",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraView {
    pub center_x: f32,
    pub center_y: f32,
    pub scale: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BoneView {
    pub id: String,
    pub name: String,
    pub head: [f32; 2],
    pub tail: [f32; 2],
    pub selected: bool,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TreeNode {
    pub id: String,
    pub name: String,
    pub selected: bool,
    pub active: bool,
    pub children: Vec<TreeNode>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LayerNodeView {
    #[serde(rename_all = "camelCase")]
    Layer {
        name: String,
        bone_id: String,
        bone_name: String,
        /// `"Normal"`, `"Additive"`, `"Multiply"` or `"Screen"`.
        blend_mode: &'static str,
        selected: bool,
    },
    Group {
        name: String,
        children: Vec<LayerNodeView>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OutlinerView {
    pub bones: Option<TreeNode>,
    pub layers: Vec<LayerNodeView>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PropertiesView {
    pub bone_id: String,
    pub selected_count: usize,
    pub editable: bool,
    pub name: String,
    pub length: f32,
    pub inherit: InheritName,
    pub x: f32,
    pub y: f32,
    pub rotation_deg: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub shear_x_deg: f32,
    pub shear_y_deg: f32,
    /// Animate mode: the transform fields are offsets from the rest pose (scale is a factor).
    pub relative: bool,
    /// Name, length and inherit mode belong to the setup pose (Setup mode only).
    pub setup_editable: bool,
    /// Per transform channel (`"x"`, `"rotation"`, `"scale_x"`, ...): `"none"`, `"animated"`
    /// (the clip has a track), `"keyed"` (a key at the playhead) or `"pending"` (un-keyed edit).
    pub key_state: std::collections::BTreeMap<&'static str, &'static str>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ClipItem {
    pub id: String,
    pub name: String,
    pub frames: i64,
    pub fps: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnimationView {
    pub auto_key: bool,
    pub playing: bool,
    pub looping: bool,
    pub fps: f32,
    /// Whole frame under the playhead.
    pub frame: i64,
    /// Playhead in (fractional) frames, for a smooth playhead while playing.
    pub frame_f: f64,
    /// Last frame of the active clip.
    pub end: i64,
    pub clip: Option<String>,
    pub clips: Vec<ClipItem>,
    /// Frames with a key on any selected bone.
    pub keys: Vec<i64>,
    /// Un-keyed pose edits are pending at the playhead.
    pub pending: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConstraintView {
    pub id: String,
    pub name: String,
    pub kind: &'static str,
    pub parent: String,
    pub child: String,
    pub target: String,
    pub mix: f32,
    pub bend_positive: bool,
    /// One of the selected bones is part of the constraint.
    pub involves_selected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModalOp {
    Grab,
    Rotate,
    Scale,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct ModalView {
    pub op: ModalOp,
    pub pivot: [f32; 2],
    pub cursor: [f32; 2],
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewModel {
    pub title: String,
    pub project_name: String,
    pub project_type: ProjectKind,
    pub fps: f32,
    pub skeleton_name: String,
    pub bone_count: usize,
    pub slot_count: usize,
    pub status: String,
    pub dirty: bool,
    pub pixel_mode: bool,
    pub read_only: Option<String>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub camera: CameraView,
    pub view_size: [f32; 2],
    pub grid_step: f32,
    pub bones: Vec<BoneView>,
    pub outliner: OutlinerView,
    pub properties: Option<PropertiesView>,
    pub modal: Option<ModalView>,
    pub mode: EditorMode,
    pub animation: AnimationView,
    pub sprites: Vec<SpriteView>,
    /// Dope sheet rows, keys and cels (layers in draw order, then bones).
    pub dope: DopeSheetView,
    /// Onion skin settings.
    pub onion: OnionView,
    /// Ghost frames around the playhead; empty unless onion skinning is on in Animate mode.
    pub onion_frames: Vec<OnionFrame>,
    pub constraints: Vec<ConstraintView>,
    /// Skeleton flip preview `[x, y]`.
    pub flip: [bool; 2],
    /// Changes when the image files change; keys the webview's texture cache.
    pub image_epoch: u32,
    /// An unanswered "recover unsaved changes?" question.
    pub recovery: Option<crate::io::RecoveryView>,
    /// Imported source files, for the live-reload dialog.
    pub sources: Vec<crate::io::SourceView>,
    /// Where imports put the bone origin (a per-user preference).
    pub import_origin: petunia_import::ImportOrigin,
    /// Skinned meshes, the mesh edit and weight overlays, hitboxes and the mesh panel.
    pub mesh: crate::mesh_view::MeshViewModel,
    /// Graph editor, skins, events, constraints, masks, mix tracks and bone collections.
    pub panels: crate::panels::PanelsView,
    /// Paint tool, colours, palettes, the stroke target and the selection.
    pub paint: crate::paint_mode::PaintView,
}

fn arr(v: Vec2) -> [f32; 2] {
    [v.x, v.y]
}

/// Deepest layer-group nesting listed (guards against cyclic damaged data).
const MAX_LAYER_DEPTH: usize = 64;

fn layer_views(
    sk: &Skeleton,
    nodes: &[LayerNode],
    editor: &Editor,
    depth: usize,
) -> Vec<LayerNodeView> {
    if depth > MAX_LAYER_DEPTH {
        return Vec::new();
    }
    let mut out = Vec::new();
    // Front-most layer first, like Aseprite and Blender.
    for node in nodes.iter().rev() {
        match *node {
            LayerNode::Layer(s) => {
                if let Some(slot) = sk.slots.get(&s) {
                    out.push(LayerNodeView::Layer {
                        name: slot.name.clone(),
                        bone_id: slot.bone.to_string(),
                        bone_name: sk
                            .bones
                            .get(&slot.bone)
                            .map_or_else(|| "?".to_string(), |b| b.name.clone()),
                        blend_mode: blend_label(slot.blend_mode),
                        selected: editor.selection.contains(slot.bone),
                    });
                }
            }
            LayerNode::Group(g) => {
                if let Some(group) = sk.layer_groups.get(&g) {
                    out.push(LayerNodeView::Group {
                        name: group.name.clone(),
                        children: layer_views(sk, &group.children, editor, depth + 1),
                    });
                }
            }
        }
    }
    out
}

/// Build the bone tree without recursion (damaged data may be very deep).
fn bone_tree_view(sk: &Skeleton, editor: &Editor) -> Option<TreeNode> {
    if !sk.bones.contains_key(&sk.root_bone) {
        return None;
    }
    let tree = bone_tree(sk);
    let mut order = Vec::new();
    let mut stack = vec![sk.root_bone];
    while let Some(id) = stack.pop() {
        order.push(id);
        if let Some(kids) = tree.get(&id) {
            stack.extend(kids.iter().rev().copied());
        }
    }
    let mut built: BTreeMap<BoneId, TreeNode> = BTreeMap::new();
    // Descendants come after their parent in `order`, so reversed they are built first.
    for &id in order.iter().rev() {
        let Some(bone) = sk.bones.get(&id) else {
            continue;
        };
        let children = tree
            .get(&id)
            .map(|kids| kids.iter().filter_map(|k| built.remove(k)).collect())
            .unwrap_or_default();
        built.insert(
            id,
            TreeNode {
                id: id.to_string(),
                name: bone.name.clone(),
                selected: editor.selection.contains(id),
                active: editor.selection.active == Some(id),
                children,
            },
        );
    }
    built.remove(&sk.root_bone)
}

fn properties_view(sk: &Skeleton, editor: &Editor, frame: &PoseFrame) -> Option<PropertiesView> {
    let active = editor
        .selection
        .active
        .filter(|b| sk.bones.contains_key(b))?;
    let rest = rest_2d(sk, active)?;
    let bone = sk.bones.get(&active)?;
    let animate = editor.mode == EditorMode::Animate;
    // Animate mode shows the pose as offsets from the rest pose, like the keys store it.
    let t = if animate {
        relative_of(&rest, frame.local.get(&active).unwrap_or(&rest))
    } else {
        rest
    };
    let mut key_state = std::collections::BTreeMap::new();
    if animate {
        let clip = editor.active_clip().map(|(_, c)| c);
        let time = editor.playhead_ticks();
        for ch in Channel::ALL {
            let target = ch.target(active);
            let state = if editor.anim.temp.contains_key(&(active, ch)) {
                "pending"
            } else if clip.is_some_and(|c| scalar_key_at(c, &target, time).is_some()) {
                "keyed"
            } else if clip.is_some_and(|c| c.tracks.contains_key(&target)) {
                "animated"
            } else {
                "none"
            };
            key_state.insert(ch.name(), state);
        }
    }
    Some(PropertiesView {
        bone_id: active.to_string(),
        selected_count: editor.selection.bones.len(),
        editable: editor.modal.is_none(),
        name: bone.name.clone(),
        length: bone.length,
        inherit: bone.inherit_mode.into(),
        x: t.x,
        y: t.y,
        rotation_deg: t.rotation.to_degrees(),
        scale_x: t.scale_x,
        scale_y: t.scale_y,
        shear_x_deg: t.shear_x.to_degrees(),
        shear_y_deg: t.shear_y.to_degrees(),
        relative: animate,
        setup_editable: !animate && editor.modal.is_none(),
        key_state,
    })
}

fn constraint_views(sk: &Skeleton, editor: &Editor) -> Vec<ConstraintView> {
    let name = |b: petunia_core::id::BoneId| {
        sk.bones
            .get(&b)
            .map_or_else(|| "?".to_string(), |b| b.name.clone())
    };
    sk.constraint_order
        .iter()
        .filter_map(|id| Some((id, sk.constraints.get(id)?)))
        .filter_map(|(id, c)| {
            // The panel lists IK only; FABRIK and transform constraints get UI later.
            let Constraint::TwoBoneIk {
                name: cname,
                parent_bone,
                child_bone,
                target_bone,
                mix,
                bend_positive,
                ..
            } = c
            else {
                return None;
            };
            Some(ConstraintView {
                id: id.to_string(),
                name: cname.clone(),
                kind: "ik",
                parent: name(*parent_bone),
                child: name(*child_bone),
                target: name(*target_bone),
                mix: *mix,
                bend_positive: *bend_positive,
                involves_selected: c.bones().iter().any(|b| editor.selection.contains(*b)),
            })
        })
        .collect()
}

fn animation_view(editor: &Editor) -> AnimationView {
    let ft = editor.anim_frame_ticks();
    let (clip, looping) = match editor.active_clip() {
        Some((id, c)) => (Some(id.to_string()), c.looping),
        None => (None, true),
    };
    let sel = &editor.selection.bones;
    AnimationView {
        auto_key: editor.anim.auto_key,
        playing: editor.anim.playing,
        looping,
        fps: editor.anim_fps(),
        frame: editor.frame(),
        frame_f: editor.playhead() / ft as f64,
        end: editor.end_frame(),
        clip,
        clips: editor
            .clip_list()
            .into_iter()
            .map(|(id, c)| ClipItem {
                id: id.to_string(),
                name: c.name.clone(),
                frames: clip_frames(c.duration, c.fps_hint),
                fps: c.fps_hint,
            })
            .collect(),
        keys: editor.key_frames(|b| sel.contains(&b)),
        pending: editor
            .anim
            .temp
            .keys()
            .any(|(b, _)| sel.contains(b) || sel.is_empty()),
    }
}

/// Snapshot the editor for the shell.
pub fn build_view(editor: &Editor) -> ViewModel {
    let mut bones = Vec::new();
    let mut outliner = OutlinerView {
        bones: None,
        layers: Vec::new(),
    };
    let mut properties = None;
    let (mut skeleton_name, mut bone_count, mut slot_count) = (String::new(), 0, 0);
    let frame = editor.pose_frame();
    let (mut sprites, mut constraints) = (Vec::new(), Vec::new());
    if let Some(sk) = editor.skeleton() {
        sprites = build_sprites(editor, &frame);
        constraints = constraint_views(sk, editor);
        for (&id, pose) in &frame.world {
            if crate::rigging::bone_hidden(sk, id) {
                continue;
            }
            let Some((head, tail)) = bone_segment(sk, pose, id) else {
                continue;
            };
            bones.push(BoneView {
                id: id.to_string(),
                name: sk
                    .bones
                    .get(&id)
                    .map(|b| b.name.clone())
                    .unwrap_or_default(),
                head: arr(head),
                tail: arr(tail),
                selected: editor.selection.contains(id),
                active: editor.selection.active == Some(id),
            });
        }
        outliner = OutlinerView {
            bones: bone_tree_view(sk, editor),
            layers: layer_views(sk, &sk.layers, editor, 0),
        };
        properties = properties_view(sk, editor, &frame);
        skeleton_name = sk.name.clone();
        bone_count = sk.bones.len();
        slot_count = sk.slots.len();
    }
    let cam = &editor.camera;
    ViewModel {
        title: editor.title(),
        project_name: editor.doc.settings.name.clone(),
        project_type: editor.doc.settings.project_type.into(),
        fps: editor.doc.settings.default_fps,
        skeleton_name,
        bone_count,
        slot_count,
        status: editor.status_text(),
        dirty: editor.is_dirty(),
        pixel_mode: editor.doc.settings.pixel_mode,
        read_only: editor.read_only.clone(),
        can_undo: editor.history.can_undo(),
        can_redo: editor.history.can_redo(),
        camera: CameraView {
            center_x: cam.center.x,
            center_y: cam.center.y,
            scale: cam.scale,
        },
        view_size: arr(editor.view.size),
        grid_step: grid_step(cam.scale, 14.0),
        bones,
        outliner,
        properties,
        modal: editor.modal.as_ref().map(|m| ModalView {
            op: match m.op {
                Op::Grab => ModalOp::Grab,
                Op::Rotate => ModalOp::Rotate,
                Op::Scale => ModalOp::Scale,
            },
            pivot: arr(m.pivot),
            cursor: arr(m.cursor),
        }),
        mode: editor.mode,
        animation: animation_view(editor),
        sprites,
        dope: dope_view(editor, &frame),
        onion: onion_view(editor),
        onion_frames: onion_frames(editor),
        constraints,
        flip: editor.flip,
        image_epoch: editor.image_epoch,
        recovery: editor.recovery_view(),
        sources: editor.sources_view(),
        import_origin: editor.io.import_origin,
        mesh: crate::mesh_view::build_mesh_view(editor, &frame),
        panels: crate::panels::panels_view(editor),
        paint: crate::paint_mode::paint_view(editor),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bone_tree_terminates_on_parent_cycle() {
        let (doc, _) = crate::demo::demo_document();
        let mut sk = doc.skeletons.values().next().unwrap().clone();
        let root = sk.root_bone;
        let n = sk.bones.len();
        let tree = bone_tree(&sk);
        assert_eq!(tree.len(), n);
        // Make the root a child of one of its own descendants.
        let leaf = *tree[&root].first().unwrap();
        sk.bones.get_mut(&root).unwrap().parent = Some(leaf);
        let tree = bone_tree(&sk);
        let listed: usize = tree.values().map(Vec::len).sum();
        assert!(listed < n, "each bone appears once, root never as a child");
        assert!(tree.keys().all(|k| sk.bones.contains_key(k)));
    }

    fn count(n: &TreeNode) -> usize {
        1 + n.children.iter().map(count).sum::<usize>()
    }

    #[test]
    fn view_lists_every_bone_in_both_trees() {
        let ed = Editor::new_project();
        let v = build_view(&ed);
        let n = ed.skeleton().unwrap().bones.len();
        assert_eq!(v.bones.len(), n);
        assert_eq!(count(v.outliner.bones.as_ref().unwrap()), n);
        assert!(!v.outliner.layers.is_empty());
        assert!(v.bones.iter().all(|b| b.id.len() == 16));
        assert!(v.properties.is_some());
        assert!(v.modal.is_none());
    }

    #[test]
    fn view_reports_project_and_counts() {
        let mut ed = Editor::new_project();
        let v = build_view(&ed);
        let sk = ed.skeleton().unwrap();
        assert_eq!(v.bone_count, sk.bones.len());
        assert_eq!(v.slot_count, sk.slots.len());
        assert_eq!(v.skeleton_name, sk.name);
        assert_eq!(v.project_name, ed.doc.settings.name);
        assert_eq!(v.project_type, ProjectKind::TwoD);
        assert_eq!(v.fps, ed.doc.settings.default_fps);
        ed.set_project_type(ProjectKind::Mixed.into());
        let json = serde_json::to_value(build_view(&ed)).unwrap();
        assert_eq!(json["projectType"], "mixed");
        assert_eq!(json["boneCount"], v.bone_count);
    }

    #[test]
    fn layer_rows_carry_blend_mode() {
        let ed = Editor::new_project();
        let v = build_view(&ed);
        fn first_layer(n: &[LayerNodeView]) -> Option<&'static str> {
            n.iter().find_map(|x| match x {
                LayerNodeView::Layer { blend_mode, .. } => Some(*blend_mode),
                LayerNodeView::Group { children, .. } => first_layer(children),
            })
        }
        assert!(first_layer(&v.outliner.layers).is_some());
        let json = serde_json::to_value(&v.outliner.layers).unwrap();
        assert!(json.to_string().contains("blendMode"));
    }

    #[test]
    fn project_kind_parses_wire_names() {
        assert_eq!(ProjectKind::parse("2d"), Some(ProjectKind::TwoD));
        assert_eq!(ProjectKind::parse("3d"), Some(ProjectKind::ThreeD));
        assert_eq!(ProjectKind::parse("mixed"), Some(ProjectKind::Mixed));
        assert_eq!(ProjectKind::parse("4d"), None);
    }
}
