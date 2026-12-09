//! Session methods behind the mesh Tauri commands (see `apps/petunia/src-tauri/src/mesh_commands.rs`).

use petunia_core::id::{AttachmentId, BoneId, Id, parse_hex_id};

use crate::mesh_edit::{BrushMode, FalloffKind, MeshMode};
use crate::session::EditorSession;

impl EditorSession {
    pub fn mesh_set_mode(&mut self, mode: &str) -> Result<(), String> {
        self.end_gesture();
        let m = MeshMode::parse(mode).ok_or_else(|| format!("unknown mesh mode {mode:?}"))?;
        self.editor.set_mesh_mode(m);
        Ok(())
    }

    pub fn mesh_convert(&mut self) {
        if !self.settle() {
            return;
        }
        self.editor.convert_to_mesh();
    }

    /// Detail and density of the next conversion, `0..=1` each.
    pub fn mesh_set_generate(&mut self, detail: f64, density: f64) {
        if detail.is_finite() && density.is_finite() {
            self.editor.mesh.generate.detail = detail.clamp(0.0, 1.0) as f32;
            self.editor.mesh.generate.density = density.clamp(0.0, 1.0) as f32;
        }
    }

    pub fn mesh_retriangulate(&mut self) {
        if !self.settle() {
            return;
        }
        self.editor.retriangulate_mesh();
    }

    pub fn mesh_delete_vertices(&mut self) {
        if !self.settle() {
            return;
        }
        self.editor.delete_selected_vertices();
    }

    /// `what`: `"all"`, `"none"` or `"invert"`.
    pub fn mesh_select(&mut self, what: &str) -> Result<(), String> {
        match what {
            "all" => self.editor.select_all_vertices(),
            "none" => self.editor.select_no_vertices(),
            "invert" => self.editor.invert_vertex_selection(),
            other => return Err(format!("unknown selection {other:?}")),
        }
        Ok(())
    }

    pub fn mesh_bind(&mut self) {
        if !self.settle() {
            return;
        }
        self.editor.bind_to_selected_bones();
    }

    pub fn mesh_auto_weights(&mut self, selected_vertices: bool, selected_bones: bool) {
        if !self.settle() {
            return;
        }
        self.editor.mesh.auto_selected_vertices = selected_vertices;
        self.editor.mesh.auto_selected_bones = selected_bones;
        self.editor.auto_weights();
    }

    pub fn mesh_set_auto_options(&mut self, selected_vertices: bool, selected_bones: bool) {
        self.editor.mesh.auto_selected_vertices = selected_vertices;
        self.editor.mesh.auto_selected_bones = selected_bones;
    }

    pub fn mesh_reset_weights(&mut self) {
        if !self.settle() {
            return;
        }
        self.editor.reset_weights();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn mesh_set_brush(
        &mut self,
        size: f64,
        strength: f64,
        weight: f64,
        falloff: &str,
        mode: &str,
    ) -> Result<(), String> {
        let falloff =
            FalloffKind::parse(falloff).ok_or_else(|| format!("unknown falloff {falloff:?}"))?;
        let mode = BrushMode::parse(mode).ok_or_else(|| format!("unknown brush mode {mode:?}"))?;
        if ![size, strength, weight].iter().all(|v| v.is_finite()) {
            return Err("expected finite numbers".into());
        }
        let b = &mut self.editor.mesh.brush;
        b.size = (size as f32).clamp(1.0, 1000.0);
        b.strength = (strength as f32).clamp(0.0, 1.0);
        b.weight = (weight as f32).clamp(0.0, 1.0);
        b.falloff = falloff;
        b.mode = mode;
        Ok(())
    }

    /// Lock or unlock a bone for weight painting and automatic weights (per-user view state).
    pub fn mesh_toggle_lock(&mut self, bone: &str) -> Result<(), String> {
        let id = parse_hex_id(bone).map(BoneId::from_raw)?;
        self.editor.toggle_bone_lock(id);
        Ok(())
    }

    pub fn mesh_hitbox_start(&mut self) {
        if !self.settle() {
            return;
        }
        self.editor.start_hitbox_draw();
    }

    pub fn mesh_hitbox_finish(&mut self) {
        self.editor.finish_hitbox_draw();
    }

    pub fn mesh_hitbox_cancel(&mut self) {
        self.editor.cancel_hitbox_draw();
    }

    /// Select a hitbox to edit its points (`None` goes back to the mesh).
    pub fn mesh_hitbox_select(&mut self, id: Option<&str>) -> Result<(), String> {
        self.end_gesture();
        let id = match id {
            Some(s) => Some(parse_hex_id(s).map(AttachmentId::from_raw)?),
            None => None,
        };
        self.editor.select_hitbox(id);
        if id.is_some() {
            self.editor.mesh.mode = MeshMode::Edit;
        }
        Ok(())
    }

    pub fn mesh_hitbox_delete(&mut self, id: &str) -> Result<(), String> {
        let id = parse_hex_id(id).map(AttachmentId::from_raw)?;
        if !self.settle() {
            return Ok(());
        }
        self.editor.delete_hitbox(id);
        Ok(())
    }

    pub fn mesh_show_hitboxes(&mut self, on: bool) {
        self.editor.set_show_hitboxes(on);
    }
}
