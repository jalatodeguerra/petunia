//! Mesh editing state and operations: converting a sprite or cel to a mesh, vertex edits,
//! re-triangulation and hitboxes. Every document change is one `SetAttachment` (or a
//! transaction), so each user action is one undo step.
//!
//! The selection, brush, bone locks and sub-mode live in [`MeshState`], which is per-user view
//! state (never saved in the document).
#![allow(
    clippy::chunks_exact_to_as_chunks,
    clippy::manual_is_multiple_of,
    clippy::collapsible_if,
    clippy::while_let_loop
)]

use std::collections::BTreeSet;

use glam::{Vec2, Vec3};
use petunia_core::doc::Command;
use petunia_core::id::{AssetId, AttachmentId, BoneId, CelId, SlotId};
use petunia_core::math::Transform2D;
use petunia_core::skeleton::{Attachment, CelSource, ImportSource, MeshBind, VertexWeights};
use serde::Serialize;

use crate::anim::EditorMode;
use crate::editor::Editor;
use crate::mesh_gen::{self, Alpha, GenParams};

/// Which mesh sub-mode the viewport is in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MeshMode {
    /// Normal bone editing.
    #[default]
    Off,
    /// Vertex editing of the target layer's mesh (or hitbox points).
    Edit,
    /// Weight painting.
    Weights,
}

impl MeshMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "off" => Some(Self::Off),
            "edit" => Some(Self::Edit),
            "weights" => Some(Self::Weights),
            _ => None,
        }
    }
}

/// How the weight brush changes the active bone's weight.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushMode {
    #[default]
    Add,
    Subtract,
    Replace,
    Smooth,
}

impl BrushMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "add" => Some(Self::Add),
            "subtract" => Some(Self::Subtract),
            "replace" => Some(Self::Replace),
            "smooth" => Some(Self::Smooth),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FalloffKind {
    Hard,
    Linear,
    #[default]
    Smooth,
}

impl FalloffKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "hard" => Some(Self::Hard),
            "linear" => Some(Self::Linear),
            "smooth" => Some(Self::Smooth),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrushSettings {
    /// Diameter in world units (art pixels).
    pub size: f32,
    /// Opacity of one dab, `0..=1`.
    pub strength: f32,
    /// Target weight of the Replace mode, `0..=1`.
    pub weight: f32,
    pub falloff: FalloffKind,
    pub mode: BrushMode,
}

impl Default for BrushSettings {
    fn default() -> Self {
        Self {
            size: 30.0,
            strength: 0.5,
            weight: 1.0,
            falloff: FalloffKind::Smooth,
            mode: BrushMode::Add,
        }
    }
}

/// A box selection or a vertex drag being decided by the pointer.
#[derive(Clone, Copy, Debug)]
pub enum Drag {
    /// Left button down on empty space: a box select once the pointer moves.
    Box {
        start: Vec2,
        cur: Vec2,
        extend: bool,
    },
    /// Left button down on a vertex: becomes a grab once the pointer moves.
    Tweak {
        start_screen: Vec2,
        vertex: u32,
        shift: bool,
    },
}

/// Un-keyed deform edits (auto-key off): shown at the playhead until it moves, keyed by `I`.
#[derive(Clone, Debug)]
pub struct PendingDeform {
    pub clip: petunia_core::id::ClipId,
    pub time: petunia_core::time::Ticks,
    pub slot: SlotId,
    pub att: AttachmentId,
    pub offsets: Vec<Vec2>,
}

/// Per-user mesh editing state.
#[derive(Debug)]
pub struct MeshState {
    pub mode: MeshMode,
    pub generate: GenParams,
    /// Selected vertices of the edit target (mesh vertices, or points of the active hitbox).
    pub selected: BTreeSet<u32>,
    /// The hitbox being edited instead of the mesh.
    pub hitbox: Option<AttachmentId>,
    /// Points (world space) of a hitbox being drawn, and the slot it will belong to.
    pub hitbox_draw: Option<(SlotId, Vec<Vec2>)>,
    pub show_hitboxes: bool,
    pub brush: BrushSettings,
    /// Bones whose weights the brush and auto weights leave alone.
    pub locked: BTreeSet<BoneId>,
    /// Auto weights only write the selected vertices / only use the selected bones.
    pub auto_selected_vertices: bool,
    pub auto_selected_bones: bool,
    pub modal: Option<crate::mesh_modal::VertexModal>,
    pub drag: Option<Drag>,
    pub stroke: Option<crate::weights_paint::Stroke>,
    /// Pen pressure of the latest pointer event (`1` for a mouse).
    pub pressure: f32,
    /// Where the weight brush circle is drawn (world), while the pointer is over the mesh.
    pub cursor: Option<Vec2>,
    pub pending: Option<PendingDeform>,
    /// Pointer is over the viewport (for the brush circle).
    pub pointer_in_viewport: bool,
}

impl Default for MeshState {
    fn default() -> Self {
        Self {
            mode: MeshMode::Off,
            generate: GenParams::default(),
            selected: BTreeSet::new(),
            hitbox: None,
            hitbox_draw: None,
            show_hitboxes: true,
            brush: BrushSettings::default(),
            locked: BTreeSet::new(),
            auto_selected_vertices: false,
            auto_selected_bones: false,
            modal: None,
            drag: None,
            stroke: None,
            pressure: 1.0,
            cursor: None,
            pending: None,
            pointer_in_viewport: false,
        }
    }
}

/// The attachment a mesh operation works on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeshTarget {
    pub slot: SlotId,
    pub att: AttachmentId,
}

/// A mesh attachment's fields, for editing.
#[derive(Clone, Debug)]
pub struct MeshParts {
    pub asset: AssetId,
    pub region: Option<[u32; 4]>,
    pub vertices: Vec<Vec2>,
    pub uvs: Vec<Vec2>,
    pub indices: Vec<u32>,
    pub hull: u32,
    pub weights: Vec<VertexWeights>,
    pub bind: Option<MeshBind>,
    pub local_transform: Transform2D,
    pub import: Option<ImportSource>,
}

impl MeshParts {
    pub fn from_attachment(a: &Attachment) -> Option<Self> {
        let Attachment::Mesh {
            asset,
            region,
            vertices,
            uvs,
            indices,
            hull,
            weights,
            bind,
            local_transform,
            import,
        } = a
        else {
            return None;
        };
        Some(Self {
            asset: *asset,
            region: *region,
            vertices: vertices.clone(),
            uvs: uvs.clone(),
            indices: indices.clone(),
            hull: *hull,
            weights: weights.clone(),
            bind: bind.clone(),
            local_transform: *local_transform,
            import: import.clone(),
        })
    }

    pub fn into_attachment(self) -> Attachment {
        Attachment::Mesh {
            asset: self.asset,
            region: self.region,
            vertices: self.vertices,
            uvs: self.uvs,
            indices: self.indices,
            hull: self.hull,
            weights: self.weights,
            bind: self.bind,
            local_transform: self.local_transform,
            import: self.import,
        }
    }
}

/// Barycentric coordinates of `p` in triangle `(a, b, c)`.
fn bary(p: Vec2, a: Vec2, b: Vec2, c: Vec2) -> Option<Vec3> {
    let d = (b - a).perp_dot(c - a);
    if d.abs() < 1e-9 {
        return None;
    }
    let l1 = (p - a).perp_dot(c - a) / d;
    let l2 = (b - a).perp_dot(p - a) / d;
    Some(Vec3::new(1.0 - l1 - l2, l1, l2))
}

/// The triangle `p` is most inside of (extrapolating outside the mesh) and its barycentrics.
pub fn locate(world: &[Vec2], indices: &[u32], p: Vec2) -> Option<([u32; 3], Vec3)> {
    let mut best: Option<(f32, [u32; 3], Vec3)> = None;
    for t in indices.chunks_exact(3) {
        let (Some(a), Some(b), Some(c)) = (
            world.get(t[0] as usize),
            world.get(t[1] as usize),
            world.get(t[2] as usize),
        ) else {
            continue;
        };
        let Some(l) = bary(p, *a, *b, *c) else {
            continue;
        };
        let m = l.min_element();
        if best.as_ref().is_none_or(|(bm, _, _)| m > *bm) {
            best = Some((m, [t[0], t[1], t[2]], l));
        }
    }
    best.map(|(_, t, l)| (t, l))
}

/// Blend per-vertex weights with the given (non-negative) factors.
fn blend_weights(parts: &[(&VertexWeights, f32)]) -> VertexWeights {
    let mut acc: std::collections::BTreeMap<BoneId, f32> = std::collections::BTreeMap::new();
    for (w, f) in parts {
        for (b, x) in &w.0 {
            *acc.entry(*b).or_insert(0.0) += x * f;
        }
    }
    VertexWeights(acc.into_iter().collect()).normalized()
}

impl MeshParts {
    /// Insert a vertex at local position `local`, with uv and weights from the triangle
    /// `(tri, l)` it was located in. `hull_edge` inserts it into the outline after that outline
    /// vertex; otherwise it becomes an interior vertex. Returns the new vertex index. The
    /// triangles are not rebuilt: call [`Self::retriangulate`].
    pub fn insert_vertex(
        &mut self,
        local: Vec2,
        tri: [u32; 3],
        l: Vec3,
        hull_edge: Option<usize>,
    ) -> u32 {
        let lc = l.max(Vec3::ZERO);
        let lc = if lc.element_sum() > 1e-6 {
            lc / lc.element_sum()
        } else {
            Vec3::new(1.0, 0.0, 0.0)
        };
        let uv = (self.uvs[tri[0] as usize] * lc.x
            + self.uvs[tri[1] as usize] * lc.y
            + self.uvs[tri[2] as usize] * lc.z)
            .clamp(Vec2::ZERO, Vec2::ONE);
        let w = (!self.weights.is_empty()).then(|| {
            blend_weights(&[
                (&self.weights[tri[0] as usize], lc.x),
                (&self.weights[tri[1] as usize], lc.y),
                (&self.weights[tri[2] as usize], lc.z),
            ])
        });
        let at = match hull_edge {
            Some(e) => {
                self.hull += 1;
                (e + 1).min(self.hull as usize - 1)
            }
            None => self.vertices.len(),
        };
        self.vertices.insert(at, local);
        self.uvs.insert(at, uv);
        if let Some(w) = w {
            self.weights.insert(at, w);
        }
        at as u32
    }

    /// Remove the given vertices (keeping at least 3 outline vertices). Triangles are not
    /// rebuilt.
    pub fn remove_vertices(&mut self, del: &BTreeSet<u32>) -> Result<(), String> {
        let hull_removed = del.iter().filter(|i| **i < self.hull).count() as u32;
        if self.hull != 0 && self.hull - hull_removed.min(self.hull) < 3 {
            return Err("an outline needs at least 3 vertices".into());
        }
        let keep = |i: usize| !del.contains(&(i as u32));
        let mut k = 0;
        self.vertices.retain(|_| {
            k += 1;
            keep(k - 1)
        });
        let mut k = 0;
        self.uvs.retain(|_| {
            k += 1;
            keep(k - 1)
        });
        if !self.weights.is_empty() {
            let mut k = 0;
            self.weights.retain(|_| {
                k += 1;
                keep(k - 1)
            });
        }
        self.hull -= hull_removed;
        if self.vertices.len() < 3 {
            return Err("a mesh needs at least 3 vertices".into());
        }
        Ok(())
    }

    /// Rebuild the triangles from the outline and interior vertices.
    pub fn retriangulate(&mut self) -> Result<(), String> {
        if self.hull < 3 {
            return Err("this mesh has no outline to triangulate".into());
        }
        self.indices = mesh_gen::triangulate(&self.vertices, self.hull as usize)?;
        Ok(())
    }
}

impl Editor {
    // ----- target resolution -----

    /// The layer mesh tools act on: the one selected in the layers list, else the topmost layer
    /// on the active bone.
    pub fn mesh_target_slot(&self) -> Option<SlotId> {
        let sk = self.skeleton()?;
        if let Some(s) = self.dope.active_layer.filter(|s| sk.slots.contains_key(s)) {
            return Some(s);
        }
        let bone = self.selection.active?;
        sk.flatten_layers()
            .into_iter()
            .rev()
            .map(|(s, _)| s)
            .find(|s| sk.slots.get(s).is_some_and(|sl| sl.bone == bone))
    }

    /// The slot's current attachment: the default in Setup mode, the evaluated one in Animate.
    pub fn current_attachment(&self, slot: SlotId) -> Option<AttachmentId> {
        let sk = self.skeleton()?;
        if self.mode == EditorMode::Animate {
            return self.pose_frame().attachment.get(&slot).copied().flatten();
        }
        sk.slots.get(&slot)?.default_attachment
    }

    pub fn mesh_target(&self) -> Option<MeshTarget> {
        let slot = self.mesh_target_slot()?;
        let att = self.current_attachment(slot)?;
        Some(MeshTarget { slot, att })
    }

    pub fn attachment_at(&self, t: MeshTarget) -> Option<&Attachment> {
        let sk = self.skeleton()?;
        sk.attachment(self.edit_skin_of(sk), t.slot, t.att)
    }

    /// The mesh of the target layer, as editable parts.
    pub fn target_mesh(&self) -> Option<(MeshTarget, MeshParts)> {
        let t = self.mesh_target()?;
        Some((t, MeshParts::from_attachment(self.attachment_at(t)?)?))
    }

    /// Replace the payload of an attachment (one undo step, or part of an open transaction).
    pub(crate) fn set_attachment_cmd(&self, t: MeshTarget, payload: Attachment) -> Command {
        let sk = self.skeleton().expect("skeleton");
        Command::SetAttachment {
            skeleton: self.skeleton,
            skin: self.edit_skin_of(sk),
            slot: t.slot,
            attachment: t.att,
            payload: Some(payload),
        }
    }

    fn run_mesh(&mut self, cmd: Command) -> bool {
        match self.history.execute(&mut self.doc, cmd) {
            Ok(_) => true,
            Err(e) => {
                self.message = format!("Mesh edit failed: {e}");
                false
            }
        }
    }

    /// Apply `f` to the target mesh as one `SetAttachment` (one undo step).
    fn edit_mesh(
        &mut self,
        what: &str,
        f: impl FnOnce(&mut MeshParts) -> Result<(), String>,
    ) -> bool {
        if self.modal.is_some() || self.mesh.modal.is_some() {
            return false;
        }
        let Some((t, mut parts)) = self.target_mesh() else {
            self.message = "Select a layer with a mesh first".into();
            return false;
        };
        if let Err(e) = f(&mut parts) {
            self.message = format!("{what}: {e}");
            return false;
        }
        let cmd = self.set_attachment_cmd(t, parts.into_attachment());
        self.run_mesh(cmd)
    }

    // ----- mode and options -----

    pub fn set_mesh_mode(&mut self, mode: MeshMode) {
        if self.modal.is_some() || self.mesh.modal.is_some() {
            return;
        }
        self.cancel_mesh_gesture();
        self.mesh.mode = mode;
        self.mesh.selected.clear();
        self.mesh.hitbox_draw = None;
        if mode == MeshMode::Weights && self.mode == EditorMode::Animate {
            self.set_mode(EditorMode::Setup);
        }
        self.message = match mode {
            MeshMode::Edit => "Mesh edit: click or box-select vertices, G R S move them, Ctrl+click adds one, X deletes".into(),
            MeshMode::Weights => "Weight paint: drag on the mesh to paint the active bone".into(),
            MeshMode::Off => String::new(),
        };
    }

    /// Drop a running stroke, drag or modal (mode changes, undo).
    pub fn cancel_mesh_gesture(&mut self) {
        self.cancel_vertex_modal();
        self.mesh.drag = None;
        self.cancel_stroke();
    }

    pub(crate) fn mesh_after_history(&mut self) {
        let n = self.target_mesh().map_or(0, |(_, p)| p.vertices.len());
        let hb = self.hitbox_len();
        let limit = if self.mesh.hitbox.is_some() { hb } else { n };
        self.mesh.selected.retain(|i| (*i as usize) < limit);
        if self.mesh.hitbox.is_some() && hb == 0 {
            self.mesh.hitbox = None;
        }
    }

    // ----- conversion -----

    /// Replace the target layer's sprite or cel by a mesh traced from its alpha outline.
    pub fn convert_to_mesh(&mut self) {
        if self.modal.is_some() || self.mesh.modal.is_some() {
            return;
        }
        if self.mode == EditorMode::Animate {
            self.message = "Switch to Setup mode to convert a layer to a mesh".into();
            return;
        }
        let Some(t) = self.mesh_target() else {
            self.message = "Select a layer first (click it in the Layers list)".into();
            return;
        };
        let Some(att) = self.attachment_at(t).cloned() else {
            return;
        };
        // (asset, region, mapping from region pixels to attachment-local space, transform, import)
        let (asset, region, offset_or_pivot, lt, import): (
            AssetId,
            Option<[u32; 4]>,
            PxMap,
            Transform2D,
            Option<ImportSource>,
        ) = match att {
            Attachment::Sprite {
                asset,
                region,
                pivot,
                local_transform,
                import,
            } => (asset, region, PxMap::Pivot(pivot), local_transform, import),
            Attachment::Sequence {
                cels,
                local_transform,
                import,
            } => {
                let cel_id: Option<CelId> = self
                    .pose_frame()
                    .cel
                    .get(&t.slot)
                    .copied()
                    .flatten()
                    .or_else(|| cels.keys().next().copied());
                let Some(cel) = cel_id.and_then(|c| cels.get(&c)) else {
                    self.message = "This layer has no cel to convert".into();
                    return;
                };
                match &cel.source {
                    CelSource::Asset { asset, region, .. } => (
                        *asset,
                        *region,
                        PxMap::Offset(cel.offset),
                        local_transform,
                        import,
                    ),
                    CelSource::Raster(_) => {
                        self.message =
                            "Drawn (raster) cels cannot be converted to meshes yet".into();
                        return;
                    }
                }
            }
            Attachment::Mesh { .. } => {
                self.message = "This layer is already a mesh".into();
                return;
            }
            Attachment::Hitbox { .. } => {
                self.message = "A hitbox cannot be converted to a mesh".into();
                return;
            }
        };
        let Some(png) = self.images.png(&self.doc, self.path.as_deref(), asset) else {
            self.message = "Convert to mesh: the image is not available".into();
            return;
        };
        let Some(full) = Alpha::from_png(&png) else {
            self.message = "Convert to mesh: could not read the image".into();
            return;
        };
        let rect = region.unwrap_or([0, 0, full.w, full.h]);
        let Some(alpha) = full.crop(rect) else {
            self.message = "Convert to mesh: the image region is out of range".into();
            return;
        };
        let Some(traced) = mesh_gen::generate(&alpha, &self.mesh.generate) else {
            self.message = "Convert to mesh: the image is fully transparent".into();
            return;
        };
        let (w, h) = (alpha.w as f32, alpha.h as f32);
        let mut local: Vec<Vec2> = traced
            .points
            .iter()
            .map(|p| offset_or_pivot.map(*p))
            .collect();
        let mut px = traced.points.clone();
        if mesh_gen::orient_hull_ccw(&mut local, traced.hull) {
            px[..traced.hull].reverse();
        }
        let indices = match mesh_gen::triangulate(&local, traced.hull) {
            Ok(i) => i,
            Err(e) => {
                self.message = format!("Convert to mesh: {e}");
                return;
            }
        };
        let uvs: Vec<Vec2> = px
            .iter()
            .map(|p| Vec2::new(p.x / w, p.y / h).clamp(Vec2::ZERO, Vec2::ONE))
            .collect();
        let n = local.len();
        let tris = indices.len() / 3;
        let parts = MeshParts {
            asset,
            region,
            vertices: local,
            uvs,
            indices,
            hull: traced.hull as u32,
            weights: Vec::new(),
            bind: None,
            local_transform: lt,
            import,
        };
        let cmd = self.set_attachment_cmd(t, parts.into_attachment());
        if self.run_mesh(cmd) {
            self.mesh.selected.clear();
            self.mesh.hitbox = None;
            self.mesh.mode = MeshMode::Edit;
            self.message = format!("Converted to a mesh: {n} vertices, {tris} triangles");
        }
    }

    // ----- vertex edits -----

    fn hitbox_len(&self) -> usize {
        let (Some(t), Some(id)) = (self.mesh_target_slot(), self.mesh.hitbox) else {
            return 0;
        };
        let sk = self.skeleton();
        match sk.and_then(|s| s.attachment(self.edit_skin_of(s), t, id)) {
            Some(Attachment::Hitbox { points, .. }) => points.len(),
            _ => 0,
        }
    }

    pub fn select_all_vertices(&mut self) {
        let n = if self.mesh.hitbox.is_some() {
            self.hitbox_len()
        } else {
            self.target_mesh().map_or(0, |(_, p)| p.vertices.len())
        };
        self.mesh.selected = (0..n as u32).collect();
    }

    pub fn select_no_vertices(&mut self) {
        self.mesh.selected.clear();
    }

    pub fn invert_vertex_selection(&mut self) {
        let n = if self.mesh.hitbox.is_some() {
            self.hitbox_len()
        } else {
            self.target_mesh().map_or(0, |(_, p)| p.vertices.len())
        } as u32;
        self.mesh.selected = (0..n).filter(|i| !self.mesh.selected.contains(i)).collect();
    }

    /// Rebuild the triangles of the target mesh (one undo step).
    pub fn retriangulate_mesh(&mut self) {
        if self.edit_mesh("Re-triangulate", |p| p.retriangulate()) {
            self.message = "Re-triangulated the mesh".into();
        }
    }

    /// Delete the selected vertices of the mesh or hitbox (one undo step); the triangles are
    /// rebuilt.
    pub fn delete_selected_vertices(&mut self) {
        if self.mode == EditorMode::Animate {
            self.message = "Switch to Setup mode to add or delete vertices".into();
            return;
        }
        if self.mesh.selected.is_empty() {
            self.message = "Select vertices to delete".into();
            return;
        }
        if self.mesh.hitbox.is_some() {
            self.delete_hitbox_points();
            return;
        }
        let del = self.mesh.selected.clone();
        let count = del.len();
        let ok = self.edit_mesh("Delete vertices", |p| {
            p.remove_vertices(&del)?;
            if p.hull >= 3 {
                p.retriangulate()?;
            } else {
                // No outline: drop triangles that used a removed vertex.
                p.indices.clear();
            }
            Ok(())
        });
        if ok {
            self.mesh.selected.clear();
            self.message = format!("Deleted {count} vertices");
        }
    }

    /// Add a vertex at world position `world`: on the outline when `on_hull` (inserted into the
    /// nearest outline edge), else inside the mesh. One undo step; the triangles are rebuilt.
    pub fn add_vertex_at(&mut self, world: Vec2, on_hull: bool) {
        if self.mode == EditorMode::Animate {
            self.message = "Switch to Setup mode to add or delete vertices".into();
            return;
        }
        if self.mesh.hitbox.is_some() {
            self.add_hitbox_point(world);
            return;
        }
        let Some((t, parts)) = self.target_mesh() else {
            self.message = "Select a layer with a mesh first".into();
            return;
        };
        let Some(sk_world) = self.mesh_world_positions(t.slot, &[]) else {
            return;
        };
        let Some((tri, l)) = locate(&sk_world, &parts.indices, world) else {
            self.message = "Cannot add a vertex to an empty mesh".into();
            return;
        };
        let inside = l.min_element() >= -1e-4;
        let hull_edge = if on_hull && parts.hull >= 3 {
            // The outline edge nearest to the click.
            let h = parts.hull as usize;
            (0..h).min_by(|&a, &b| {
                let da = crate::picking::point_segment_distance(
                    world,
                    sk_world[a],
                    sk_world[(a + 1) % h],
                );
                let db = crate::picking::point_segment_distance(
                    world,
                    sk_world[b],
                    sk_world[(b + 1) % h],
                );
                da.total_cmp(&db)
            })
        } else {
            None
        };
        if hull_edge.is_none() && !inside {
            self.message =
                "Click inside the outline to add a vertex (Ctrl+Shift+click extends the outline)"
                    .into();
            return;
        }
        // Local position through the triangle's own affine map.
        let local = parts.vertices[tri[0] as usize] * l.x
            + parts.vertices[tri[1] as usize] * l.y
            + parts.vertices[tri[2] as usize] * l.z;
        let mut new_index = 0;
        let ok = self.edit_mesh("Add vertex", |p| {
            new_index = p.insert_vertex(local, tri, l, hull_edge);
            p.retriangulate()
        });
        if ok {
            self.mesh.selected = BTreeSet::from([new_index]);
            self.message = "Added a vertex".into();
        }
    }

    // ----- hitboxes -----

    /// Start drawing a hitbox polygon on the target layer: click points, Enter or a click on the
    /// first point closes it, Esc cancels.
    pub fn start_hitbox_draw(&mut self) {
        if self.mode == EditorMode::Animate {
            self.message = "Switch to Setup mode to add a hitbox".into();
            return;
        }
        let Some(slot) = self.mesh_target_slot() else {
            self.message = "Select a layer first (click it in the Layers list)".into();
            return;
        };
        self.cancel_mesh_gesture();
        self.mesh.mode = MeshMode::Edit;
        self.mesh.hitbox = None;
        self.mesh.selected.clear();
        self.mesh.hitbox_draw = Some((slot, Vec::new()));
        self.message =
            "Hitbox: click points, Enter or click the first point to close, Esc cancels".into();
    }

    pub fn cancel_hitbox_draw(&mut self) {
        if self.mesh.hitbox_draw.take().is_some() {
            self.message = "Hitbox cancelled".into();
        }
    }

    pub fn add_hitbox_draw_point(&mut self, world: Vec2, tol_world: f32) {
        let Some((_, pts)) = self.mesh.hitbox_draw.as_mut() else {
            return;
        };
        if pts.len() >= 3 && pts[0].distance(world) <= tol_world {
            self.finish_hitbox_draw();
            return;
        }
        pts.push(world);
    }

    /// Close the polygon being drawn and add it as a hitbox attachment (one undo step).
    pub fn finish_hitbox_draw(&mut self) {
        let Some((slot, pts)) = self.mesh.hitbox_draw.clone() else {
            return;
        };
        if pts.len() < 3 {
            self.message = "A hitbox needs at least 3 points".into();
            return;
        }
        let Some(inv) = self.slot_bone_inverse(slot) else {
            return;
        };
        let points: Vec<Vec2> = pts.iter().map(|p| inv.transform_point2(*p)).collect();
        let (n, skin) = {
            let sk = self.skeleton().expect("skeleton");
            let n = sk
                .skins
                .values()
                .flat_map(|s| s.attachments.iter())
                .filter(|((s, _), a)| *s == slot && matches!(a, Attachment::Hitbox { .. }))
                .count();
            (n, self.edit_skin_of(sk))
        };
        let id: AttachmentId = self.ids.mint();
        let cmd = Command::SetAttachment {
            skeleton: self.skeleton,
            skin,
            slot,
            attachment: id,
            payload: Some(Attachment::Hitbox {
                name: format!("hitbox {}", n + 1),
                points,
                import: None,
            }),
        };
        if self.run_mesh(cmd) {
            self.mesh.hitbox_draw = None;
            self.mesh.hitbox = Some(id);
            self.mesh.selected.clear();
            self.message = "Added a hitbox".into();
        }
    }

    /// Inverse of the slot bone's world matrix (the space hitbox points live in).
    pub(crate) fn slot_bone_inverse(&self, slot: SlotId) -> Option<glam::Affine2> {
        let sk = self.skeleton()?;
        let bone = sk.slots.get(&slot)?.bone;
        let w = self.pose_frame().world.get(&bone).copied()?;
        let m = petunia_core::math::affine2_of(&w.affine);
        (m.matrix2.determinant().abs() > 1e-9).then(|| m.inverse())
    }

    pub fn select_hitbox(&mut self, id: Option<AttachmentId>) {
        self.cancel_vertex_modal();
        self.mesh.selected.clear();
        self.mesh.hitbox = id;
    }

    pub fn delete_hitbox(&mut self, id: AttachmentId) {
        let Some(slot) = self.mesh_target_slot() else {
            return;
        };
        let sk = self.skeleton().expect("skeleton");
        if !matches!(
            sk.attachment(self.edit_skin_of(sk), slot, id),
            Some(Attachment::Hitbox { .. })
        ) {
            return;
        }
        let cmd = Command::SetAttachment {
            skeleton: self.skeleton,
            skin: self.edit_skin_of(sk),
            slot,
            attachment: id,
            payload: None,
        };
        if self.run_mesh(cmd) {
            if self.mesh.hitbox == Some(id) {
                self.mesh.hitbox = None;
            }
            self.mesh.selected.clear();
            self.message = "Deleted the hitbox".into();
        }
    }

    pub fn set_show_hitboxes(&mut self, on: bool) {
        self.mesh.show_hitboxes = on;
    }

    fn hitbox_points(&self) -> Option<(SlotId, AttachmentId, String, Vec<Vec2>)> {
        let slot = self.mesh_target_slot()?;
        let id = self.mesh.hitbox?;
        let sk = self.skeleton()?;
        match sk.attachment(self.edit_skin_of(sk), slot, id)? {
            Attachment::Hitbox { name, points, .. } => {
                Some((slot, id, name.clone(), points.clone()))
            }
            _ => None,
        }
    }

    pub(crate) fn hitbox_cmd(&self, points: Vec<Vec2>) -> Option<Command> {
        let (slot, id, name, _) = self.hitbox_points()?;
        let sk = self.skeleton()?;
        let import = match sk.attachment(self.edit_skin_of(sk), slot, id)? {
            Attachment::Hitbox { import, .. } => import.clone(),
            _ => None,
        };
        Some(Command::SetAttachment {
            skeleton: self.skeleton,
            skin: self.edit_skin_of(sk),
            slot,
            attachment: id,
            payload: Some(Attachment::Hitbox {
                name,
                points,
                import,
            }),
        })
    }

    fn delete_hitbox_points(&mut self) {
        let Some((_, _, _, mut pts)) = self.hitbox_points() else {
            return;
        };
        let del = self.mesh.selected.clone();
        if pts.len() - del.iter().filter(|i| (**i as usize) < pts.len()).count() < 3 {
            self.message = "A hitbox needs at least 3 points (delete the hitbox instead)".into();
            return;
        }
        let mut k = 0;
        pts.retain(|_| {
            k += 1;
            !del.contains(&(k as u32 - 1))
        });
        if let Some(cmd) = self.hitbox_cmd(pts) {
            if self.run_mesh(cmd) {
                self.mesh.selected.clear();
            }
        }
    }

    /// Insert a point into the hitbox outline, after the edge nearest to `world`.
    fn add_hitbox_point(&mut self, world: Vec2) {
        let Some((slot, _, _, mut pts)) = self.hitbox_points() else {
            return;
        };
        let Some(inv) = self.slot_bone_inverse(slot) else {
            return;
        };
        let p = inv.transform_point2(world);
        let n = pts.len();
        let edge = (0..n)
            .min_by(|&a, &b| {
                let da = crate::picking::point_segment_distance(p, pts[a], pts[(a + 1) % n]);
                let db = crate::picking::point_segment_distance(p, pts[b], pts[(b + 1) % n]);
                da.total_cmp(&db)
            })
            .unwrap_or(0);
        pts.insert(edge + 1, p);
        if let Some(cmd) = self.hitbox_cmd(pts) {
            if self.run_mesh(cmd) {
                self.mesh.selected = BTreeSet::from([(edge + 1) as u32]);
            }
        }
    }
}

/// How a pixel of the source region maps into attachment-local space.
#[derive(Clone, Copy)]
enum PxMap {
    /// Sprite: `(u - pivot.x, pivot.y - v)`.
    Pivot(Vec2),
    /// Cel: `(offset.x + u, -(offset.y + v))`.
    Offset(Vec2),
}

impl PxMap {
    fn map(self, p: Vec2) -> Vec2 {
        match self {
            PxMap::Pivot(pv) => Vec2::new(p.x - pv.x, pv.y - p.y),
            PxMap::Offset(o) => Vec2::new(o.x + p.x, -(o.y + p.y)),
        }
    }
}
