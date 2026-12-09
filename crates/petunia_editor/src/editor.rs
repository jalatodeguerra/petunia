//! Editor state and operations, independent of any UI toolkit.
//!
//! [`Editor`] owns the `Document` and its `CommandHistory`. Every mutation of
//! the document goes through the history (execute / transactions / undo /
//! redo); the UI and the viewport only call methods here.

use std::path::{Path, PathBuf};

use glam::Vec2;
use petunia_core::doc::{Command, CommandHistory, Document, ProjectType};
use petunia_core::id::{BoneId, IdGen, SkeletonId};
use petunia_core::math::{InheritMode, Transform2D};
use petunia_core::skeleton::{Bone, LocalTransform, Skeleton};
use petunia_format::{load_project, save_project};

use crate::anim::{AnimState, EditorMode};
use crate::camera::{Camera2D, take_notches};
use crate::demo::demo_project;
use crate::images::ImageStore;
use crate::input::Action;
use crate::io::IoState;
use crate::modal::{ModalEvent, ModalSession, Op};
use crate::picking::pick_bone;
use crate::pose::{WorldPoses, bone_segment, rest_2d};
use crate::selection::Selection;

/// Click tolerance for picking, in screen pixels.
pub const PICK_TOLERANCE_PX: f32 = 8.0;

/// Where the viewport is on screen (viewport-local CSS pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewRect {
    pub center: Vec2,
    pub size: Vec2,
}

impl Default for ViewRect {
    fn default() -> Self {
        Self {
            center: Vec2::new(400.0, 300.0),
            size: Vec2::new(800.0, 600.0),
        }
    }
}

/// Something the UI layer must do after an action (needs a dialog).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    SaveAs,
}

pub struct Editor {
    pub doc: Document,
    pub history: CommandHistory,
    pub selection: Selection,
    pub skeleton: SkeletonId,
    pub path: Option<PathBuf>,
    pub camera: Camera2D,
    pub view: ViewRect,
    pub modal: Option<ModalSession>,
    pub ids: IdGen,
    /// Last message for the status bar (save errors, load notes).
    pub message: String,
    /// Why saving to the opened path is refused (the loader flagged the
    /// project read-only). Saving to a different folder is still allowed.
    pub read_only: Option<String>,
    /// Wheel notches not yet applied to the pixel-mode zoom.
    wheel_accum: f32,
    /// Which pose the viewport shows and edits.
    pub mode: EditorMode,
    pub anim: AnimState,
    /// Skeleton flip preview `[x, y]` (instance-level `skeleton_scale`), a view setting.
    pub flip: [bool; 2],
    /// Pixels of sprite attachments that are not files yet (the demo character).
    pub images: ImageStore,
    /// What the running modal operator writes to.
    pub(crate) modal_kind: ModalKind,
    /// Bumped whenever the set of image files may have changed (New / Open), so the
    /// webview drops its texture cache.
    pub image_epoch: u32,
    /// Per-user view state (layer visibility, lock, collapse). Saved in `.petunia/view.ron`,
    /// never in the document, so toggling it does not dirty the project.
    pub view_state: petunia_format::ViewState,
    /// Dope sheet selection, active layer and onion skin settings (view-level, not saved).
    pub dope: crate::dopesheet::DopeState,
    /// Import, live reload, journal and snapshot state (see `io.rs`).
    pub io: IoState,
    /// Mesh editing, weight painting and hitbox state (see `mesh_edit.rs`).
    pub mesh: crate::mesh_edit::MeshState,
    /// View state of the P2 panels: graph editor, skins, mix tracks (see `panels.rs`).
    pub panels: crate::panels::PanelState,
    /// Paint mode: tool, options, colours, selection, running stroke (see `paint_mode`).
    pub paint: crate::paint_mode::PaintState,
}

/// Where a running G / R / S writes its result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum ModalKind {
    /// Rest pose, through an open history transaction.
    #[default]
    Rest,
    /// Keys at the playhead (auto-key), through an open history transaction.
    Keys,
    /// Pending pose edits (auto-key off), nothing in the document.
    Pending,
}

impl Editor {
    /// A new project with the demo skeleton.
    pub fn new_project() -> Self {
        let demo = demo_project();
        let mut ed = Self::from_document(demo.doc, demo.skeleton, None);
        ed.images = ImageStore::new(demo.images);
        ed.message = "New project".into();
        ed.frame_all();
        ed
    }

    /// An empty untitled project: no skeleton yet (an import creates it).
    pub fn blank_project() -> Self {
        let doc = Document::new(petunia_core::doc::ProjectSettings {
            name: "Untitled".into(),
            pixel_mode: true,
            ..petunia_core::doc::ProjectSettings::default()
        });
        let mut ed = Self::from_document(doc, IdGen::from_entropy().mint::<SkeletonId>(), None);
        ed.message = "New project".into();
        ed
    }

    fn from_document(doc: Document, skeleton: SkeletonId, path: Option<PathBuf>) -> Self {
        let mut ed = Self {
            doc,
            history: CommandHistory::new(),
            selection: Selection::default(),
            skeleton,
            path,
            camera: Camera2D::default(),
            view: ViewRect::default(),
            modal: None,
            ids: IdGen::from_entropy(),
            message: String::new(),
            read_only: None,
            wheel_accum: 0.0,
            mode: EditorMode::Setup,
            anim: AnimState::default(),
            flip: [false, false],
            images: ImageStore::default(),
            modal_kind: ModalKind::Rest,
            image_epoch: 0,
            view_state: petunia_format::ViewState::default(),
            dope: crate::dopesheet::DopeState::default(),
            io: IoState::default(),
            mesh: crate::mesh_edit::MeshState::default(),
            panels: crate::panels::PanelState::default(),
            paint: crate::paint_mode::PaintState::default(),
        };
        let root = ed.skeleton().map(|s| s.root_bone);
        if let Some(r) = root {
            ed.selection.set_only(r);
        }
        ed
    }

    /// Open a project folder. Problems found on load are reported in `message`
    /// (the loader never refuses damaged content).
    pub fn open(dir: &Path) -> Result<Self, String> {
        let loaded = load_project(dir).map_err(|e| e.to_string())?;
        let mut notes = Vec::new();
        let read_only = loaded.report.read_only.clone();
        if let Some(r) = &read_only {
            notes.push(format!("read-only: {r}"));
        }
        if !loaded.report.issues.is_empty() {
            notes.push(format!("{} load issue(s)", loaded.report.issues.len()));
        }
        if !loaded.report.validation.is_empty() {
            notes.push(format!(
                "{} validation problem(s)",
                loaded.report.validation.len()
            ));
        }
        let doc = loaded.doc;
        let first = doc.skeletons.keys().next().copied();
        let skeleton = first.unwrap_or_else(|| IdGen::from_entropy().mint::<SkeletonId>());
        let mut ed = Self::from_document(doc, skeleton, Some(dir.to_path_buf()));
        ed.read_only = read_only;
        notes.extend(ed.io_after_open(dir));
        // A project without a skeleton gets an empty one as an undoable step, unless a journal
        // is waiting: the question comes first and the skeleton after the answer.
        if ed.io.recovery.is_none() {
            ed.ensure_skeleton();
        }
        ed.message = if notes.is_empty() {
            format!("Opened {}", dir.display())
        } else {
            format!("Opened {} ({})", dir.display(), notes.join(", "))
        };
        ed.frame_all();
        Ok(ed)
    }

    pub fn skeleton(&self) -> Option<&Skeleton> {
        self.doc.skeletons.get(&self.skeleton)
    }

    pub fn poses(&self) -> WorldPoses {
        self.pose_frame().world
    }

    pub fn is_dirty(&self) -> bool {
        self.history.is_dirty()
    }

    /// `name* - Petunia` (the star marks unsaved changes).
    pub fn title(&self) -> String {
        format!(
            "{}{} - Petunia",
            self.doc.settings.name,
            if self.is_dirty() { "*" } else { "" }
        )
    }

    /// Status bar text: the modal operator state, else the last message.
    pub fn status_text(&self) -> String {
        match (&self.modal, &self.mesh.modal) {
            (Some(m), _) => m.status(),
            (None, Some(m)) => m.status(),
            _ => self.message.clone(),
        }
    }

    // ----- save / load -----

    /// Save to the current path. `Err` carries a message; `Ok(false)` means there is no path yet.
    pub fn save(&mut self) -> Result<bool, String> {
        let Some(dir) = self.path.clone() else {
            return Ok(false);
        };
        self.save_to(&dir)?;
        Ok(true)
    }

    fn same_dir(a: &Path, b: &Path) -> bool {
        match (a.canonicalize(), b.canonicalize()) {
            (Ok(x), Ok(y)) => x == y,
            _ => a == b,
        }
    }

    /// Whether saving to `dir` would write over another project's folder:
    /// `dir` is not the current path and is not empty. Returns the reason.
    pub fn save_conflict(&self, dir: &Path) -> Option<String> {
        if self.path.as_deref().is_some_and(|p| Self::same_dir(p, dir)) {
            return None;
        }
        let has_project = dir.join("project.ron").exists();
        let non_empty = std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_some());
        if has_project {
            Some(format!(
                "{} already contains a Petunia project; saving here would delete its skeletons and clips that are not in this one",
                dir.display()
            ))
        } else if non_empty {
            Some(format!("{} is not empty", dir.display()))
        } else {
            None
        }
    }

    /// Save to `dir`. Refuses when the project was opened read-only (and
    /// `dir` is the opened folder) or when `dir` holds other files; use
    /// [`Self::save_to_overwriting`] after the user confirmed the latter.
    pub fn save_to(&mut self, dir: &Path) -> Result<(), String> {
        if let Some(why) = self.save_conflict(dir) {
            return Err(format!(
                "{why}. Choose an empty folder or confirm overwriting"
            ));
        }
        self.save_to_overwriting(dir)
    }

    /// Like [`Self::save_to`] but without the folder-contents check.
    pub fn save_to_overwriting(&mut self, dir: &Path) -> Result<(), String> {
        if self.history.in_transaction() {
            return Err("Finish the running operation before saving".into());
        }
        let is_current = self.path.as_deref().is_some_and(|p| Self::same_dir(p, dir));
        if is_current && let Some(why) = &self.read_only {
            return Err(format!(
                "this project was opened read-only ({why}); use Save As to write a copy elsewhere"
            ));
        }
        if self.io.recovery.is_some() {
            return Err("Answer the recovery question before saving".into());
        }
        self.images
            .write_generated(&self.doc, dir)
            .map_err(|e| format!("could not write the generated images: {e}"))?;
        self.images
            .write_staged(dir, false)
            .map_err(|e| format!("could not write the imported files: {e}"))?;
        // Save As into another folder: keep the project self-contained by bringing its files along.
        if let Some(old) = self.path.clone().filter(|_| !is_current) {
            self.copy_assets(&old, dir);
        }
        save_project(&self.doc, dir).map_err(|e| e.to_string())?;
        self.images.clear_staged();
        self.history.mark_saved();
        // Per-user view state; a failure to write it never fails the save.
        let _ = petunia_format::save_view_state(dir, &self.full_view_state());
        self.path = Some(dir.to_path_buf());
        // A copy written to a new folder is a normal project.
        self.read_only = None;
        self.io_after_save();
        self.message = format!("Saved {}", dir.display());
        Ok(())
    }

    /// Copy the files the document refers to (images, sources) from `from` to `to`, skipping
    /// what is already there.
    fn copy_assets(&self, from: &Path, to: &Path) {
        for a in self.doc.assets.values() {
            let (Some(src), Some(rel)) = (
                crate::images::resolve_asset(from, &a.path),
                Some(a.path.replace('\\', "/")),
            ) else {
                continue;
            };
            let dst = to.join(&rel);
            if dst.exists() || rel.split('/').any(|c| c == "..") {
                continue;
            }
            if let Some(parent) = dst.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::copy(src, dst);
        }
    }

    // ----- undo / redo -----

    pub fn undo(&mut self) -> bool {
        if self.paint.stroking() {
            return false; // a running paint stroke owns the pixels; finish or cancel it first
        }
        let ok = self.history.undo(&mut self.doc).is_some();
        self.after_history_change();
        ok
    }

    pub fn redo(&mut self) -> bool {
        if self.paint.stroking() {
            return false;
        }
        let ok = self.history.redo(&mut self.doc).is_some();
        self.after_history_change();
        ok
    }

    pub(crate) fn after_history_change(&mut self) {
        // Undo and redo change pixels the webview did not draw itself.
        self.paint.bump_epoch();
        // The playhead stays, but a deleted clip or removed track must not linger.
        self.anim.temp.clear();
        self.anim.clip = self.active_clip_id();
        self.anim.time = self.playhead();
        let exists: std::collections::BTreeSet<BoneId> = self
            .skeleton()
            .map(|s| s.bones.keys().copied().collect())
            .unwrap_or_default();
        self.selection.retain_existing(|b| exists.contains(&b));
        self.mesh_after_history();
    }

    // ----- editing through commands -----

    /// Set a bone's rest transform (one undo step, or part of the open transaction).
    pub fn set_rest(&mut self, bone: BoneId, t: Transform2D) {
        let cmd = Command::SetBoneRest {
            skeleton: self.skeleton,
            bone,
            rest: LocalTransform::D2(t),
        };
        self.run(cmd);
    }

    pub fn set_length(&mut self, bone: BoneId, length: f32) {
        let cmd = Command::SetBoneLength {
            skeleton: self.skeleton,
            bone,
            length,
        };
        self.run(cmd);
    }

    pub fn set_inherit(&mut self, bone: BoneId, mode: InheritMode) {
        let cmd = Command::SetInheritMode {
            skeleton: self.skeleton,
            bone,
            mode,
        };
        self.run(cmd);
    }

    pub fn rename_bone(&mut self, bone: BoneId, name: String) {
        let cmd = Command::RenameBone {
            skeleton: self.skeleton,
            bone,
            name,
        };
        self.run(cmd);
    }

    pub fn set_pixel_mode(&mut self, on: bool) {
        let mut settings = self.doc.settings.clone();
        settings.pixel_mode = on;
        self.run(Command::SetProjectSettings { settings });
        if on {
            self.camera.snap_to_integer(self.view.center);
        }
    }

    /// Change the project type (undoable, UI-only meaning for now).
    pub fn set_project_type(&mut self, kind: ProjectType) {
        if self.doc.settings.project_type == kind {
            return;
        }
        let mut settings = self.doc.settings.clone();
        settings.project_type = kind;
        self.run(Command::SetProjectSettings { settings });
    }

    /// Rename the project (undoable). Blank names are ignored.
    pub fn set_project_name(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() || self.doc.settings.name == name {
            return;
        }
        let mut settings = self.doc.settings.clone();
        settings.name = name.to_string();
        self.run(Command::SetProjectSettings { settings });
    }

    fn run(&mut self, cmd: Command) {
        if let Err(e) = self.history.execute(&mut self.doc, cmd) {
            self.message = format!("Edit failed: {e}");
        }
    }

    /// Open a drag-edit transaction (Properties drag values). Pair with [`Self::end_edit`].
    pub fn begin_edit(&mut self, label: &str) {
        if self.modal.is_none() {
            if !self.history.in_transaction() {
                self.anim.pending_refresh.clear();
            }
            self.history.begin_transaction(label);
        }
    }

    pub fn end_edit(&mut self) {
        if self.modal.is_none() {
            if self.history.transaction_depth() == 1 {
                self.flush_pending_refresh();
            }
            self.history.commit_transaction();
        }
    }

    /// Add a bone as a child of the active bone (or the root) and select it.
    pub fn add_bone(&mut self) -> Option<BoneId> {
        let sk = self.skeleton()?;
        let parent = self
            .selection
            .active
            .filter(|b| sk.bones.contains_key(b))
            .unwrap_or(sk.root_bone);
        let Some(parent_len) = sk.bones.get(&parent).map(|b| b.length) else {
            self.message = "Add bone failed: the skeleton has no root bone".into();
            return None;
        };
        let mut n = sk.bones.len();
        let name = loop {
            let cand = format!("bone{n}");
            if sk.bones.values().all(|b| b.name != cand) {
                break cand;
            }
            n += 1;
        };
        let id: BoneId = self.ids.mint();
        let bone = Bone::new_2d(
            name,
            Some(parent),
            Transform2D::from_xy(parent_len, 0.0),
            40.0,
        );
        let cmd = Command::AddBone {
            skeleton: self.skeleton,
            id,
            bone,
        };
        match self.history.execute(&mut self.doc, cmd) {
            Ok(_) => {
                self.selection.set_only(id);
                Some(id)
            }
            Err(e) => {
                self.message = format!("Add bone failed: {e}");
                None
            }
        }
    }

    // ----- selection / camera -----

    pub fn select_all(&mut self) {
        if let Some(sk) = self.skeleton() {
            let all: Vec<_> = sk
                .bones
                .keys()
                .copied()
                .filter(|b| !crate::rigging::bone_hidden(sk, *b))
                .collect();
            self.selection.select_all(all);
        }
    }

    pub fn cursor_world(&self, screen: Vec2) -> Vec2 {
        self.camera.screen_to_world(screen, self.view.center)
    }

    pub fn click(&mut self, screen: Vec2, shift: bool) {
        let world = self.cursor_world(screen);
        let tol = PICK_TOLERANCE_PX / self.camera.scale;
        let picked = self.skeleton().and_then(|sk| {
            // Bones of hidden collections cannot be picked.
            let mut poses = self.poses();
            poses.retain(|b, _| !crate::rigging::bone_hidden(sk, *b));
            pick_bone(sk, &poses, world, tol)
        });
        match (picked, shift) {
            (Some(b), false) => self.selection.set_only(b),
            (Some(b), true) => self.selection.toggle(b),
            (None, false) => self.selection.clear(),
            (None, true) => {}
        }
    }

    /// Frame every bone in the viewport.
    pub fn frame_all(&mut self) {
        let Some(sk) = self.skeleton() else { return };
        let poses = self.poses();
        let mut min = Vec2::splat(f32::MAX);
        let mut max = Vec2::splat(f32::MIN);
        for (&id, pose) in &poses {
            if let Some((h, t)) = bone_segment(sk, pose, id) {
                for p in [h, t] {
                    min = min.min(p);
                    max = max.max(p);
                }
            }
        }
        // Sprites count too: a freshly imported file may have a single bone and all its size in pixels.
        let frame = self.pose_frame();
        for s in crate::sprites::build_sprites(self, &frame) {
            let [a, b, c, d, tx, ty] = s.matrix;
            let [x0, y0, x1, y1] = s.rect;
            for (x, y) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
                let p = Vec2::new(a * x + c * y + tx, b * x + d * y + ty);
                min = min.min(p);
                max = max.max(p);
            }
        }
        if min.x > max.x {
            return;
        }
        let pixel = self.doc.settings.pixel_mode;
        self.camera.frame(min, max, self.view.size, pixel);
    }

    // ----- modal operators -----

    pub fn modal_op(&self) -> Option<Op> {
        self.modal.as_ref().map(|m| m.op)
    }

    /// Start G / R / S on the selection. In Setup mode it edits the rest pose; in Animate mode
    /// the pose at the playhead (keyed when auto-key is on, else a pending edit). Keyed and
    /// rest edits open one history transaction, so the gesture is one undo step.
    pub fn start_modal(&mut self, op: Op, cursor_screen: Vec2) -> bool {
        if self.modal.is_some() || self.history.in_transaction() {
            return false;
        }
        if self.mode == EditorMode::Animate {
            if self.active_clip_id().is_none() {
                self.message = "Create a clip first".into();
                return false;
            }
            if self.anim.playing {
                self.pause();
            }
        }
        let cursor = self.cursor_world(cursor_screen);
        let frame = self.pose_frame();
        let Some(sk) = self.skeleton() else {
            return false;
        };
        let Some(session) = ModalSession::begin_with(
            sk,
            &self.selection.bones,
            op,
            cursor,
            self.flip_scale(),
            &|b| frame.local.get(&b).copied(),
            &|b| frame.world.get(&b).copied(),
        ) else {
            self.message = "Select a bone first".into();
            return false;
        };
        self.modal_kind = match (self.mode, self.anim.auto_key) {
            (EditorMode::Setup | EditorMode::Paint, _) => ModalKind::Rest,
            (EditorMode::Animate, true) => ModalKind::Keys,
            (EditorMode::Animate, false) => ModalKind::Pending,
        };
        if self.modal_kind == ModalKind::Pending {
            self.anim.temp_backup = Some(self.anim.temp.clone());
        } else {
            self.history.begin_transaction(op.name());
        }
        self.modal = Some(session);
        true
    }

    /// Feed an event to the running operator and push the new absolute rests
    /// into the open transaction (coalesced into one undo step).
    pub fn modal_event(&mut self, ev: ModalEvent) {
        let Some(m) = &mut self.modal else { return };
        m.handle(ev);
        let results = m.results();
        let label = m.op.name();
        let origs: std::collections::BTreeMap<_, _> =
            m.targets.iter().map(|t| (t.bone, t.orig)).collect();
        if self.modal_kind == ModalKind::Pending {
            let mut temp = self.anim.temp_backup.clone().unwrap_or_default();
            for (bone, ch, v) in self.pose_changes(&results, &origs) {
                temp.insert((bone, ch), v);
            }
            self.anim.temp = temp;
            return;
        }
        // Absolute results are recomputed from the start state on every event, so
        // replace the previous ones instead of stacking (coalescing only merges
        // consecutive ops on the same bone, which would grow with bones x moves).
        if let Err(e) = self.history.cancel_transaction(&mut self.doc) {
            self.message = format!("Transform failed: {e}");
            return;
        }
        self.history.begin_transaction(label);
        let cmds: Vec<Command> = if self.modal_kind == ModalKind::Keys {
            match self.active_clip_id() {
                Some(clip) => self
                    .pose_changes(&results, &origs)
                    .into_iter()
                    .map(|(bone, ch, v)| self.key_cmd(clip, bone, ch, v))
                    .collect(),
                None => Vec::new(),
            }
        } else {
            results
                .into_iter()
                .map(|(bone, t)| Command::SetBoneRest {
                    skeleton: self.skeleton,
                    bone,
                    rest: LocalTransform::D2(t),
                })
                .collect()
        };
        for cmd in cmds {
            if let Err(e) = self.history.push_to_transaction(&mut self.doc, cmd) {
                self.message = format!("Transform failed: {e}");
            }
        }
    }

    pub fn modal_cursor(&mut self, screen: Vec2) {
        let w = self.cursor_world(screen);
        self.modal_event(ModalEvent::Cursor(w));
    }

    pub fn confirm_modal(&mut self) {
        if self.modal.take().is_some() {
            if self.modal_kind == ModalKind::Pending {
                self.anim.temp_backup = None;
            } else {
                self.history.commit_transaction();
            }
        }
    }

    pub fn cancel_modal(&mut self) {
        if self.modal.take().is_none() {
            return;
        }
        if self.modal_kind == ModalKind::Pending {
            if let Some(b) = self.anim.temp_backup.take() {
                self.anim.temp = b;
            }
        } else if let Err(e) = self.history.cancel_transaction(&mut self.doc) {
            self.message = format!("Cancel failed: {e}");
        }
    }

    // ----- routed actions -----

    /// Apply a routed input action. `cursor` is the last known pointer position (screen).
    pub fn apply_action(&mut self, action: Action, cursor: Vec2) -> Option<Request> {
        match action {
            Action::Undo => {
                self.undo();
            }
            Action::Redo => {
                self.redo();
            }
            Action::Save => match self.save() {
                Ok(true) => {}
                Ok(false) => return Some(Request::SaveAs),
                Err(e) => self.message = format!("Save failed: {e}"),
            },
            Action::SaveAs => return Some(Request::SaveAs),
            Action::SelectAll => self.select_all(),
            Action::DeselectAll => self.selection.clear(),
            Action::FrameAll => self.frame_all(),
            Action::StartModal(op) => {
                self.start_modal(op, cursor);
            }
            Action::TogglePlay => self.toggle_play(),
            Action::StepFrame(d) => self.step_frames(d as i64),
            Action::JumpStart => self.jump_start(),
            Action::JumpEnd => self.jump_end(),
            Action::JumpKey(d) => self.jump_key(d),
            Action::InsertKey => self.insert_keys(),
            Action::DeleteKey => self.delete_keys(),
            Action::AddIk => {
                self.add_ik_from_selection();
            }
            Action::ModalAxis(a) => self.modal_event(ModalEvent::Axis(a)),
            Action::ModalChar(c) => self.modal_event(ModalEvent::Char(c)),
            Action::ModalBackspace => self.modal_event(ModalEvent::Backspace),
            Action::ModalConfirm => self.confirm_modal(),
            Action::ModalCancel => self.cancel_modal(),
            Action::ModalCursor(p) => self.modal_cursor(p),
            Action::Click { pos, shift } => self.click(pos, shift),
            Action::Pan(d) => self.camera.pan_by_screen(d),
            Action::Zoom { amount, pos } => {
                if self.doc.settings.pixel_mode {
                    let notches = take_notches(&mut self.wheel_accum, amount);
                    let dir = notches.signum() as f32;
                    for _ in 0..notches.unsigned_abs().min(20) {
                        self.camera.zoom_step_pixel(dir, pos, self.view.center);
                    }
                } else {
                    self.wheel_accum = 0.0;
                    self.camera.zoom_at(amount, pos, self.view.center);
                }
            }
        }
        None
    }

    /// Rest transform of the active bone, for the Properties panel.
    pub fn active_rest(&self) -> Option<(BoneId, Transform2D)> {
        let b = self.selection.active?;
        Some((b, rest_2d(self.skeleton()?, b)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{InputEvent, InputRouter, Key, Mods, RouterCtx};
    use crate::modal::Axis;
    use petunia_format::project::render_project;

    fn editor() -> Editor {
        let mut e = Editor::new_project();
        e.view = ViewRect::default();
        e.camera = Camera2D {
            center: Vec2::ZERO,
            scale: 1.0,
        };
        e
    }

    fn rest(e: &Editor, b: BoneId) -> Transform2D {
        rest_2d(e.skeleton().unwrap(), b).unwrap()
    }

    fn bone_named(e: &Editor, name: &str) -> BoneId {
        e.skeleton()
            .unwrap()
            .bones
            .iter()
            .find(|(_, b)| b.name == name)
            .map(|(id, _)| *id)
            .unwrap()
    }

    fn origin(e: &Editor, b: BoneId) -> Vec2 {
        let p = e.poses()[&b];
        Vec2::new(p.affine.translation.x, p.affine.translation.y)
    }

    #[test]
    fn grab_x_typed_10_is_one_exact_undo_step() {
        let mut e = editor();
        let root = e.skeleton().unwrap().root_bone;
        e.selection.set_only(root);
        let before = e.doc.clone();
        let x0 = rest(&e, root).x;
        assert!(e.start_modal(Op::Grab, Vec2::new(400.0, 300.0)));
        e.modal_cursor(Vec2::new(450.0, 280.0));
        e.modal_event(ModalEvent::Axis(Axis::X));
        e.modal_event(ModalEvent::Char('1'));
        e.modal_event(ModalEvent::Char('0'));
        assert!(
            e.status_text().starts_with("Grab  X: 10.0  Y: 0.0"),
            "{}",
            e.status_text()
        );
        e.confirm_modal();
        assert_eq!(rest(&e, root).x, x0 + 10.0);
        assert_eq!(
            rest(&e, root).y,
            rest_2d(before.skeletons.values().next().unwrap(), root)
                .unwrap()
                .y
        );
        assert!(e.is_dirty());
        // Exactly one undo step restores the original document.
        assert!(e.undo());
        assert_eq!(e.doc, before);
        assert!(!e.undo(), "only one step was recorded");
        assert!(!e.is_dirty());
        assert!(e.redo());
        assert_eq!(rest(&e, root).x, x0 + 10.0);
    }

    #[test]
    fn escape_restores_byte_identical() {
        let mut e = editor();
        let head = bone_named(&e, "head");
        e.selection.set_only(head);
        let bytes = render_project(&e.doc).unwrap();
        let before = e.doc.clone();
        e.start_modal(Op::Grab, Vec2::ZERO);
        for i in 0..20 {
            e.modal_cursor(Vec2::new(i as f32 * 3.0, -(i as f32)));
        }
        assert_ne!(e.doc, before);
        e.cancel_modal();
        assert_eq!(e.doc, before);
        assert_eq!(render_project(&e.doc).unwrap(), bytes);
        assert!(!e.undo(), "cancel leaves no undo step");
        assert!(!e.is_dirty());
        assert!(e.modal.is_none());
    }

    #[test]
    fn mouse_drag_coalesces_into_one_step() {
        let mut e = editor();
        let head = bone_named(&e, "head");
        e.selection.set_only(head);
        let before = e.doc.clone();
        e.start_modal(Op::Grab, Vec2::ZERO);
        for i in 1..=50 {
            e.modal_cursor(Vec2::new(i as f32, i as f32 * 0.5));
        }
        e.confirm_modal();
        assert!(e.undo());
        assert_eq!(e.doc, before);
        assert!(!e.undo());
    }

    #[test]
    fn rotate_typed_degrees() {
        let mut e = editor();
        let root = e.skeleton().unwrap().root_bone;
        e.selection.set_only(root);
        let r0 = rest(&e, root).rotation;
        e.start_modal(Op::Rotate, Vec2::new(500.0, 300.0));
        for c in "90".chars() {
            e.modal_event(ModalEvent::Char(c));
        }
        assert!(e.status_text().starts_with("Rotate  90.0"));
        e.confirm_modal();
        assert!((rest(&e, root).rotation - (r0 + std::f32::consts::FRAC_PI_2)).abs() < 1e-5);
        // Position of the bone origin is unchanged (pivot is its own origin).
        assert_eq!(rest(&e, root).y, -60.0);
        // Negative and multi-turn values.
        e.start_modal(Op::Rotate, Vec2::ZERO);
        for c in "-720".chars() {
            e.modal_event(ModalEvent::Char(c));
        }
        e.confirm_modal();
        assert!(
            (rest(&e, root).rotation
                - (r0 + std::f32::consts::FRAC_PI_2 - 4.0 * std::f32::consts::PI))
                .abs()
                < 1e-4
        );
    }

    #[test]
    fn rotate_by_mouse_sweeps_angle() {
        let mut e = editor();
        let root = e.skeleton().unwrap().root_bone;
        e.selection.set_only(root);
        let r0 = rest(&e, root).rotation;
        let pivot_screen = e.camera.world_to_screen(origin(&e, root), e.view.center);
        e.start_modal(Op::Rotate, pivot_screen + Vec2::new(100.0, 0.0));
        // Move to straight above the pivot on screen = +90 degrees CCW in Y-up.
        e.modal_cursor(pivot_screen + Vec2::new(0.0, -100.0));
        e.confirm_modal();
        assert!((rest(&e, root).rotation - (r0 + std::f32::consts::FRAC_PI_2)).abs() < 1e-4);
    }

    #[test]
    fn scale_with_axis_lock() {
        let mut e = editor();
        let head = bone_named(&e, "head");
        e.selection.set_only(head);
        let t0 = rest(&e, head);
        e.start_modal(Op::Scale, Vec2::new(10.0, 10.0));
        // Second press = the bone's own X axis (the global lock is tested in `modal`).
        e.modal_event(ModalEvent::Axis(Axis::X));
        e.modal_event(ModalEvent::Axis(Axis::X));
        e.modal_event(ModalEvent::Char('2'));
        e.confirm_modal();
        let t = rest(&e, head);
        assert_eq!(t.scale_x, t0.scale_x * 2.0);
        assert_eq!(t.scale_y, t0.scale_y);
        assert_eq!((t.x, t.y), (t0.x, t0.y));
        // Uniform by mouse: double the distance from the pivot.
        let o = e.camera.world_to_screen(origin(&e, head), e.view.center);
        e.start_modal(Op::Scale, o + Vec2::new(50.0, 0.0));
        e.modal_cursor(o + Vec2::new(100.0, 0.0));
        e.confirm_modal();
        assert!((rest(&e, head).scale_y - 2.0 * t0.scale_y).abs() < 1e-4);
    }

    #[test]
    fn grab_under_rotated_scaled_parent_matches_cursor() {
        let mut e = editor();
        let root = e.skeleton().unwrap().root_bone;
        let head = bone_named(&e, "head");
        // Make the ancestors non-trivial: non-uniform scale and a shear on the spine.
        let t = rest(&e, root);
        e.set_rest(
            root,
            Transform2D {
                scale_x: 2.0,
                scale_y: 0.5,
                rotation: 0.7,
                ..t
            },
        );
        let spine = bone_named(&e, "spine");
        let s = rest(&e, spine);
        e.set_rest(
            spine,
            Transform2D {
                rotation: -0.4,
                ..s
            },
        );
        e.selection.set_only(head);
        let start_world = origin(&e, head);
        let start_screen = e.camera.world_to_screen(start_world, e.view.center);
        e.start_modal(Op::Grab, start_screen);
        let target_screen = start_screen + Vec2::new(37.0, -21.0);
        e.modal_cursor(target_screen);
        let want = e.cursor_world(target_screen);
        let got = origin(&e, head);
        assert!((got - want).length() < 1e-3, "{got:?} vs {want:?}");
        // Axis lock X: world X moves by the mouse, world Y stays.
        e.modal_event(ModalEvent::Axis(Axis::X));
        let got = origin(&e, head);
        assert!((got.y - start_world.y).abs() < 1e-3);
        assert!((got.x - want.x).abs() < 1e-3);
        // Local X lock: motion is along the bone's own (original) X axis.
        let axis = {
            let p = e.poses()[&head];
            Vec2::new(p.affine.matrix3.x_axis.x, p.affine.matrix3.x_axis.y).normalize()
        };
        let before_local = origin(&e, head);
        e.modal_event(ModalEvent::Axis(Axis::X));
        let moved = origin(&e, head) - start_world;
        assert!(moved.length() > 1.0);
        assert!(
            moved.perp_dot(axis).abs() < 1e-2 * moved.length(),
            "{moved:?} vs {axis:?}"
        );
        let _ = before_local;
        e.cancel_modal();
        assert!((origin(&e, head) - start_world).length() < 1e-4);
    }

    #[test]
    fn child_of_selected_parent_is_not_double_moved() {
        let mut e = editor();
        let spine = bone_named(&e, "spine");
        let head = bone_named(&e, "head");
        e.selection.select_all([spine, head]);
        let head_local = rest(&e, head);
        let head_world = origin(&e, head);
        e.start_modal(Op::Grab, Vec2::ZERO);
        e.modal_cursor(Vec2::new(30.0, 0.0));
        e.confirm_modal();
        assert_eq!(
            rest(&e, head),
            head_local,
            "descendant keeps its local rest"
        );
        // ...and follows the parent in world space by exactly the cursor delta.
        let moved = origin(&e, head) - head_world;
        assert!((moved - Vec2::new(30.0, 0.0)).length() < 1e-3, "{moved:?}");
    }

    #[test]
    fn routed_keys_drive_the_operator() {
        // End to end through the router: G, X, "10", Enter.
        let mut e = editor();
        let root = e.skeleton().unwrap().root_bone;
        e.selection.set_only(root);
        let before = e.doc.clone();
        let mut router = InputRouter::new();
        let cursor = Vec2::new(400.0, 300.0);
        let mut feed = |e: &mut Editor, ev: InputEvent, text_focus: bool| {
            let ctx = RouterCtx {
                text_focus,
                pointer_in_viewport: true,
                modal: e.modal_op(),
            };
            if let Some(a) = router.route(&ev, &ctx) {
                e.apply_action(a, cursor);
            }
        };
        let k = |c| InputEvent::Key {
            key: Key::Char(c),
            mods: Mods::default(),
        };
        // Typing in a text field: G is ignored.
        feed(&mut e, k('g'), true);
        assert!(e.modal.is_none());
        feed(&mut e, k('g'), false);
        assert_eq!(e.modal_op(), Some(Op::Grab));
        feed(&mut e, k('x'), false);
        feed(&mut e, InputEvent::Text('1'), false);
        feed(&mut e, InputEvent::Text('0'), false);
        // Undo is blocked while the operator runs.
        feed(
            &mut e,
            InputEvent::Key {
                key: Key::Char('z'),
                mods: Mods {
                    ctrl: true,
                    ..Mods::default()
                },
            },
            false,
        );
        feed(
            &mut e,
            InputEvent::Key {
                key: Key::Enter,
                mods: Mods::default(),
            },
            false,
        );
        assert!(e.modal.is_none());
        assert_eq!(rest(&e, root).x, 10.0);
        e.undo();
        assert_eq!(e.doc, before);
    }

    #[test]
    fn click_selects_and_shift_toggles() {
        let mut e = editor();
        let head = bone_named(&e, "head");
        let arm = bone_named(&e, "arm_l");
        let p = |e: &Editor, b: BoneId| {
            let sk = e.skeleton().unwrap();
            let (h, t) = bone_segment(sk, &e.poses()[&b], b).unwrap();
            e.camera.world_to_screen((h + t) * 0.5, e.view.center)
        };
        let sh = p(&e, head);
        e.click(sh, false);
        assert_eq!(e.selection.bones.len(), 1);
        assert!(e.selection.contains(head));
        let sa = p(&e, arm);
        e.click(sa, true);
        assert!(e.selection.contains(head) && e.selection.contains(arm));
        e.click(sa, true);
        assert!(!e.selection.contains(arm));
        e.click(Vec2::new(-5000.0, -5000.0), false);
        assert!(e.selection.is_empty());
    }

    #[test]
    fn add_bone_is_undoable_and_selects() {
        let mut e = editor();
        let head = bone_named(&e, "head");
        e.selection.set_only(head);
        let n = e.skeleton().unwrap().bones.len();
        let before = e.doc.clone();
        let id = e.add_bone().unwrap();
        assert_eq!(e.skeleton().unwrap().bones.len(), n + 1);
        assert_eq!(e.skeleton().unwrap().bones[&id].parent, Some(head));
        assert_eq!(e.selection.active, Some(id));
        e.undo();
        assert_eq!(e.doc, before);
        assert!(!e.selection.contains(id), "selection drops removed bones");
    }

    #[test]
    fn property_drag_is_one_step_and_dirty_tracks_save() {
        let mut e = editor();
        let head = bone_named(&e, "head");
        let before = e.doc.clone();
        let t0 = rest(&e, head);
        e.begin_edit("Edit bone");
        for i in 1..=10 {
            e.set_rest(
                head,
                Transform2D {
                    x: t0.x + i as f32,
                    ..t0
                },
            );
        }
        e.end_edit();
        assert_eq!(rest(&e, head).x, t0.x + 10.0);
        assert!(e.undo());
        assert_eq!(e.doc, before);
        assert!(!e.undo());

        // Dirty marker: save clears it, edit sets it, undo back to the saved state clears it.
        let dir = tempfile::tempdir().unwrap();
        e.set_rest(head, Transform2D { x: 1.0, ..t0 });
        assert!(e.is_dirty() && e.title().contains('*'));
        e.save_to(dir.path()).unwrap();
        assert!(!e.is_dirty() && !e.title().contains('*'));
        e.set_length(head, 77.0);
        assert!(e.is_dirty());
        e.undo();
        assert!(!e.is_dirty());
    }

    #[test]
    fn save_load_save_roundtrip() {
        let mut e = editor();
        let head = bone_named(&e, "head");
        e.set_rest(head, Transform2D::from_xy(3.0, 4.0));
        e.add_bone();
        let d1 = tempfile::tempdir().unwrap();
        let d2 = tempfile::tempdir().unwrap();
        e.save_to(d1.path()).unwrap();
        let mut loaded = Editor::open(d1.path()).unwrap();
        assert_eq!(loaded.doc, e.doc);
        assert!(!loaded.is_dirty());
        assert!(!loaded.history.can_undo());
        loaded.save_to(d2.path()).unwrap();
        assert_eq!(
            petunia_format::hash_project_files(d1.path()).unwrap(),
            petunia_format::hash_project_files(d2.path()).unwrap()
        );
        // Editing after open is undoable back to the loaded state.
        let h2 = loaded
            .skeleton()
            .unwrap()
            .bones
            .keys()
            .next()
            .copied()
            .unwrap();
        let snapshot = loaded.doc.clone();
        loaded.set_length(h2, 5.0);
        loaded.undo();
        assert_eq!(loaded.doc, snapshot);
    }

    #[test]
    fn pixel_mode_snaps_zoom() {
        let mut e = editor();
        e.camera.scale = 2.4;
        e.set_pixel_mode(true);
        assert_eq!(e.camera.scale, 2.0);
        e.apply_action(
            Action::Zoom {
                amount: 1.0,
                pos: Vec2::new(10.0, 10.0),
            },
            Vec2::ZERO,
        );
        assert_eq!(e.camera.scale, 3.0);
        assert!(e.undo(), "pixel mode toggle is a command");
        assert!(!e.doc.settings.pixel_mode);
    }

    fn saved_project_dir() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("proj");
        let mut e = editor();
        e.save_to(&dir).unwrap();
        (tmp, dir)
    }

    #[test]
    fn read_only_project_refuses_save_to_its_own_path() {
        let (_tmp, dir) = saved_project_dir();
        let mut e = Editor::open(&dir).unwrap();
        e.read_only = Some("newer schema".into());
        let before = std::fs::read(dir.join("project.ron")).unwrap();
        let err = e.save().unwrap_err();
        assert!(
            err.contains("read-only") && err.contains("newer schema"),
            "{err}"
        );
        assert_eq!(std::fs::read(dir.join("project.ron")).unwrap(), before);
        // Save As to an empty folder works and clears the flag.
        let other = dir.parent().unwrap().join("copy");
        e.save_to(&other).unwrap();
        assert!(e.read_only.is_none());
        assert!(e.save().unwrap());
    }

    #[test]
    fn save_as_into_existing_project_needs_confirmation() {
        let (tmp, dir) = saved_project_dir();
        let mut e = editor();
        let err = e.save_to(&dir).unwrap_err();
        assert!(err.contains("already contains a Petunia project"), "{err}");
        assert!(e.path.is_none() && e.is_dirty() == e.history.is_dirty());
        assert!(e.save_conflict(&dir).is_some());
        // A non-empty folder without a project also asks.
        let junk = tmp.path().join("junk");
        std::fs::create_dir(&junk).unwrap();
        std::fs::write(junk.join("a.txt"), "x").unwrap();
        assert!(e.save_to(&junk).is_err());
        // Confirmed overwrite goes through.
        e.save_to_overwriting(&dir).unwrap();
        assert_eq!(e.path.as_deref(), Some(dir.as_path()));
        // The current path itself never conflicts.
        assert!(e.save_conflict(&dir).is_none());
        assert!(e.save().unwrap());
    }

    #[test]
    fn add_bone_without_root_does_not_panic() {
        let mut e = editor();
        let root = e.skeleton().unwrap().root_bone;
        let sk = e.doc.skeletons.get_mut(&e.skeleton).unwrap();
        sk.bones.remove(&root);
        e.selection.clear();
        assert!(e.add_bone().is_none());
        assert!(e.message.contains("no root"));
    }

    #[test]
    fn multi_bone_modal_has_bounded_ops_and_one_undo_step() {
        let mut e = editor();
        let ids: Vec<BoneId> = ["head", "arm_l", "arm_r"]
            .iter()
            .map(|n| bone_named(&e, n))
            .collect();
        e.selection.select_all(ids);
        let before = e.doc.clone();
        assert!(e.start_modal(Op::Rotate, Vec2::new(100.0, 0.0)));
        let n_targets = e.modal.as_ref().unwrap().targets.len();
        assert_eq!(n_targets, 3);
        for i in 0..100 {
            e.modal_cursor(Vec2::new(100.0 - i as f32, i as f32));
        }
        assert_ne!(e.doc, before);
        e.confirm_modal();
        // The undo entry holds forward + inverse ops: bounded by the target count,
        // not by targets x moves. (The journal queue is not the undo entry.)
        e.history.take_journal_events();
        let ops = format!("{:?}", e.history).matches("SetBoneRest").count();
        assert!(ops <= 2 * n_targets, "{ops} ops recorded");
        assert!(e.undo());
        assert_eq!(e.doc, before);
        assert!(!e.undo());
        // Esc after many moves restores exactly.
        e.start_modal(Op::Grab, Vec2::ZERO);
        for i in 0..100 {
            e.modal_cursor(Vec2::new(i as f32, 2.0 * i as f32));
        }
        e.cancel_modal();
        assert_eq!(e.doc, before);
        assert!(!e.undo());
    }

    #[test]
    fn edits_are_queued_for_the_journal() {
        let mut e = editor();
        let head = bone_named(&e, "head");
        e.set_rest(head, Transform2D::from_xy(1.0, 2.0));
        assert!(!e.history.take_journal_events().is_empty());
    }
}
