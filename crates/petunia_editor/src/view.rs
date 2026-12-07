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

use crate::camera::grid_step;
use crate::editor::Editor;
use crate::modal::Op;
use crate::pose::{bone_segment, rest_2d};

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

fn properties_view(sk: &Skeleton, editor: &Editor) -> Option<PropertiesView> {
    let active = editor
        .selection
        .active
        .filter(|b| sk.bones.contains_key(b))?;
    let t = rest_2d(sk, active)?;
    let bone = sk.bones.get(&active)?;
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
    })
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
    if let Some(sk) = editor.skeleton() {
        let poses = editor.poses();
        for (&id, pose) in &poses {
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
        properties = properties_view(sk, editor);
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
