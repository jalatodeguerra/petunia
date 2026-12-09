//! [`EditorSession`]: everything the shell needs, behind plain method calls.
//!
//! It wraps the [`Editor`], the input router, the last pointer position and
//! the Properties edit gesture. The shell (Tauri) forwards wire events and
//! commands, then renders [`EditorSession::view`]. No UI toolkit types here.

use glam::Vec2;
use petunia_core::id::{AssetId, BoneId, ClipId, ConstraintId, Id, parse_hex_id};
use petunia_core::math::Transform2D;
use serde::Deserialize;

use crate::anim::{Channel, EditorMode};
use std::path::{Path, PathBuf};

use crate::editor::{Editor, Request, ViewRect};
use crate::gesture::{Gesture, Step};
use crate::input::{Button, InputEvent, InputRouter, Key, Mods, RouterCtx};
use crate::io::{ImportKind, ImportSummary, RecoveryKind};
use crate::modal::Op;
use crate::view::{InheritName, ProjectKind, ViewModel, build_view};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct WireMods {
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub alt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireKey {
    Char(char),
    Enter,
    Escape,
    Backspace,
    Delete,
    Home,
    Space,
    Left,
    Right,
    Up,
    Down,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireButton {
    Left,
    Right,
    Middle,
}

/// One DOM input event. Coordinates are CSS pixels relative to the viewport's top-left corner.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WireEvent {
    Key {
        key: WireKey,
        #[serde(default)]
        mods: WireMods,
    },
    Text {
        ch: String,
    },
    PointerMoved {
        x: f32,
        y: f32,
    },
    Button {
        button: WireButton,
        pressed: bool,
        x: f32,
        y: f32,
        #[serde(default)]
        mods: WireMods,
    },
    Wheel {
        amount: f32,
        x: f32,
        y: f32,
    },
    PointerGone,
    FocusLost,
    /// Pen pressure (`0..=1`) of the pointer events that follow; a mouse is `1`.
    Pressure {
        value: f32,
    },
}

impl WireEvent {
    /// Convert to router events (a `text` event may carry several characters).
    pub fn to_input(&self) -> Vec<InputEvent> {
        let mods = |m: &WireMods| Mods {
            ctrl: m.ctrl,
            shift: m.shift,
            alt: m.alt,
        };
        match self {
            WireEvent::Key { key, mods: m } => {
                let key = match *key {
                    WireKey::Char(c) if c.is_ascii_alphabetic() => {
                        Key::Char(c.to_ascii_lowercase())
                    }
                    WireKey::Char(_) | WireKey::Other => Key::Other,
                    WireKey::Enter => Key::Enter,
                    WireKey::Escape => Key::Escape,
                    WireKey::Backspace => Key::Backspace,
                    WireKey::Delete => Key::Delete,
                    WireKey::Home => Key::Home,
                    WireKey::Space => Key::Space,
                    WireKey::Left => Key::Left,
                    WireKey::Right => Key::Right,
                    WireKey::Up => Key::Up,
                    WireKey::Down => Key::Down,
                };
                vec![InputEvent::Key { key, mods: mods(m) }]
            }
            WireEvent::Text { ch } => ch.chars().map(InputEvent::Text).collect(),
            WireEvent::PointerMoved { x, y } => {
                vec![InputEvent::PointerMoved(Vec2::new(*x, *y))]
            }
            WireEvent::Button {
                button,
                pressed,
                x,
                y,
                mods: m,
            } => vec![InputEvent::Button {
                button: match button {
                    WireButton::Left => Button::Left,
                    WireButton::Right => Button::Right,
                    WireButton::Middle => Button::Middle,
                },
                pressed: *pressed,
                pos: Vec2::new(*x, *y),
                mods: mods(m),
            }],
            WireEvent::Wheel { amount, x, y } => vec![InputEvent::Wheel {
                amount: *amount,
                pos: Vec2::new(*x, *y),
            }],
            WireEvent::PointerGone => vec![InputEvent::PointerGone],
            WireEvent::FocusLost => vec![InputEvent::FocusLost],
            WireEvent::Pressure { .. } => Vec::new(),
        }
    }
}

/// Properties field addressed by [`EditorSession::set_bone_field`]. Rotation and shear are in degrees.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoneField {
    Name,
    Length,
    Inherit,
    X,
    Y,
    Rotation,
    ScaleX,
    ScaleY,
    ShearX,
    ShearY,
}

/// A number, or a string (name, inherit mode).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum FieldValue {
    Number(f64),
    Text(String),
}

/// Parse a wire ID (16 lowercase hex digits).
pub fn parse_bone_id(s: &str) -> Result<BoneId, String> {
    parse_hex_id(s).map(BoneId::from_raw)
}

pub struct EditorSession {
    pub editor: Editor,
    router: InputRouter,
    last_cursor: Vec2,
    pointer_in_viewport: bool,
    /// Owner (field name) of the open Properties edit transaction.
    gesture: Gesture<String>,
    sized: bool,
}

impl Default for EditorSession {
    fn default() -> Self {
        Self::new()
    }
}

impl EditorSession {
    /// A session on the demo project.
    pub fn new() -> Self {
        Self::with_editor(Editor::new_project())
    }

    fn with_editor(editor: Editor) -> Self {
        Self {
            editor,
            router: InputRouter::new(),
            last_cursor: Vec2::ZERO,
            pointer_in_viewport: false,
            gesture: Gesture::default(),
            sized: false,
        }
    }

    /// Swap in another editor (after New / Open), keeping the viewport size.
    pub fn replace_editor(&mut self, mut editor: Editor) {
        self.end_gesture();
        // The project being left is gone for good (the shell asked the user first): its
        // journal and snapshot must not come back as a false crash.
        self.editor.retire();
        editor.io.autosave_root = self.editor.io.autosave_root.clone();
        editor.view = self.editor.view;
        // The mode, auto-key and flip are view state of the session, not of a project.
        editor.anim.auto_key = self.editor.anim.auto_key;
        editor.flip = self.editor.flip;
        editor.dope.onion = self.editor.dope.onion;
        editor.image_epoch = self.editor.image_epoch.wrapping_add(1);
        let mode = self.editor.mode;
        self.editor = editor;
        self.editor.set_mode(mode);
        self.router = InputRouter::new();
        self.editor.frame_all();
    }

    // ----- import, live reload, export, recovery (see io.rs and export.rs) -----

    /// Where untitled projects are snapshotted.
    pub fn set_autosave_root(&mut self, root: PathBuf) {
        self.editor.io.autosave_root = Some(root);
    }

    /// At startup: offer the newest snapshot of an untitled project a crash left behind.
    pub fn check_startup_recovery(&mut self) {
        let Some(root) = self.editor.io.autosave_root.clone() else {
            return;
        };
        if self.editor.is_dirty() || self.editor.io.recovery.is_some() {
            return;
        }
        let own = self.editor.io.snapshot_dir();
        if let Some(offer) = Editor::scan_snapshots(&root, own.as_deref())
            .into_iter()
            .next()
        {
            self.editor.io.recovery = Some(offer);
        }
    }

    /// Answer the recovery question. `accept` recovers; otherwise the data is discarded, or with
    /// `keep` left on disk (a refused journal the user wants to look at).
    pub fn resolve_recovery(&mut self, accept: bool, keep: bool) -> Result<(), String> {
        self.end_gesture();
        let Some(offer) = self.editor.io.recovery.clone() else {
            return Ok(());
        };
        match (offer.kind, accept) {
            (RecoveryKind::Untitled, true) => {
                let ed = Editor::from_snapshot(&offer.dir)?;
                // Replace first: `replace_editor` retires the old editor, which must not touch
                // the snapshot being recovered (it belongs to another session id).
                self.replace_editor(ed);
                Editor::remove_snapshot_dir(&offer.dir);
                Ok(())
            }
            (RecoveryKind::Untitled, false) => {
                Editor::remove_snapshot_dir(&offer.dir);
                self.editor.io.recovery = None;
                self.editor.message = "Discarded the autosave".into();
                Ok(())
            }
            (RecoveryKind::Journal, true) => self.editor.accept_recovery(),
            (RecoveryKind::Journal, false) => self.editor.discard_recovery(keep),
        }
    }

    /// Import a file into the current skeleton, or into a new project.
    pub fn import_file(
        &mut self,
        file: &Path,
        kind: ImportKind,
        into_new_project: bool,
    ) -> Result<ImportSummary, String> {
        self.end_gesture();
        if !into_new_project {
            return self.editor.import_file(file, kind);
        }
        let mut ed = Editor::blank_project();
        let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned());
        if let Some(stem) = stem {
            ed.doc.settings.name = stem;
        }
        let summary = ed.import_file(file, kind)?;
        self.replace_editor(ed);
        Ok(summary)
    }

    /// Run due reloads, journal flushes and snapshots. True when the view changed.
    pub fn poll(&mut self) -> bool {
        let now = self.editor.io.now_ms();
        self.editor.poll_background(now)
    }

    /// Window focus: check every live source for a change right away.
    pub fn rescan_sources(&mut self) {
        self.editor.rescan_sources();
    }

    pub fn set_source_live(&mut self, path: &str, live: bool) -> Result<(), String> {
        self.editor.set_source_paused(path, !live)
    }

    /// Reload one source now, whatever the watcher says.
    pub fn reload_source_now(&mut self, path: &str) -> Result<(), String> {
        self.end_gesture();
        self.editor.reload_source(path, true).map(|_| ())
    }

    /// Before the app closes: write what is pending, so a crash right after loses nothing.
    pub fn flush_pending(&mut self) {
        self.editor.flush_now();
    }

    /// The user quit and chose not to save: delete the recovery data.
    pub fn discard_recovery_data(&mut self) {
        self.editor.retire();
    }

    /// Viewport size in CSS pixels. The first call also frames everything.
    pub fn resize(&mut self, width: f32, height: f32) {
        if !(width.is_finite() && height.is_finite()) || width < 1.0 || height < 1.0 {
            return;
        }
        let size = Vec2::new(width, height);
        self.editor.view = ViewRect {
            center: size / 2.0,
            size,
        };
        if !self.sized {
            self.sized = true;
            self.editor.frame_all();
        }
    }

    /// Before an action that edits the document outside the running operator: end the gesture,
    /// confirm a running vertex operator, and report whether it is now safe to edit. `false`
    /// while a weight stroke, drag or other transaction is still open (the action must be
    /// refused so it cannot join that transaction).
    pub(crate) fn settle(&mut self) -> bool {
        self.end_gesture();
        if self.editor.mesh.modal.is_some() {
            self.editor.confirm_vertex_modal();
        }
        if self.editor.mesh_busy()
            || self.editor.paint.stroking()
            || self.editor.history.in_transaction()
        {
            self.editor.message = "Finish the current operation first".into();
            return false;
        }
        true
    }

    /// Commit an open Properties transaction (so a later command does not join it).
    pub fn end_gesture(&mut self) {
        if self.gesture.force_end() {
            self.editor.end_edit();
        }
    }

    /// Route a batch of DOM events. Returns a request when a dialog is needed.
    pub fn input(
        &mut self,
        events: Vec<WireEvent>,
        text_focus: bool,
        pointer_in_viewport: bool,
    ) -> Option<Request> {
        self.pointer_in_viewport = pointer_in_viewport;
        let mut request = None;
        for ev in &events {
            if let WireEvent::Pressure { value } = ev
                && value.is_finite()
            {
                self.editor.mesh.pressure = value.clamp(0.0, 1.0);
            }
            for ie in ev.to_input() {
                if let InputEvent::PointerMoved(p) | InputEvent::Button { pos: p, .. } = ie {
                    self.last_cursor = p;
                }
                // Paint mode owns its hotkeys and left clicks (strokes use the paint commands).
                if crate::paint_mode::route_event(
                    &mut self.editor,
                    &ie,
                    text_focus,
                    pointer_in_viewport,
                ) {
                    continue;
                }
                // Mesh edit and weight paint (Setup sub-modes) see the event next.
                if self.editor.mode != crate::anim::EditorMode::Paint
                    && self.editor.mesh_input(
                        &ie,
                        crate::mesh_input::MeshCtx {
                            text_focus,
                            pointer_in_viewport,
                        },
                    )
                {
                    self.end_gesture();
                    continue;
                }
                let ctx = RouterCtx {
                    text_focus,
                    pointer_in_viewport,
                    modal: self.editor.modal_op(),
                };
                let Some(action) = self.router.route(&ie, &ctx) else {
                    continue;
                };
                self.end_gesture();
                if let Some(r) = self.editor.apply_action(action, self.last_cursor) {
                    request = Some(r);
                }
            }
        }
        request
    }

    pub fn select_bone(&mut self, id: BoneId, shift: bool) {
        self.end_gesture();
        let exists = self
            .editor
            .skeleton()
            .is_some_and(|s| s.bones.contains_key(&id));
        if !exists {
            return;
        }
        if shift {
            self.editor.selection.toggle(id);
        } else {
            self.editor.selection.set_only(id);
        }
    }

    pub fn add_bone(&mut self) {
        self.end_gesture();
        if self.editor.mode == EditorMode::Animate {
            self.editor.message = "Switch to Setup mode to add bones".into();
        } else if self.editor.modal.is_none() {
            self.editor.add_bone();
        }
    }

    pub fn select_all(&mut self) {
        self.end_gesture();
        if self.editor.mesh.mode == crate::mesh_edit::MeshMode::Edit {
            self.editor.select_all_vertices();
            return;
        }
        self.editor.select_all();
    }

    pub fn deselect_all(&mut self) {
        self.end_gesture();
        if self.editor.mesh.mode == crate::mesh_edit::MeshMode::Edit {
            self.editor.select_no_vertices();
            return;
        }
        if self.editor.modal.is_none() {
            self.editor.selection.clear();
        }
    }

    pub fn frame_all(&mut self) {
        self.end_gesture();
        self.editor.frame_all();
    }

    pub fn undo(&mut self) {
        self.end_gesture();
        if self.editor.modal.is_none() && !self.editor.mesh_busy() && !self.editor.paint.stroking()
        {
            self.editor.undo();
        }
    }

    pub fn redo(&mut self) {
        self.end_gesture();
        if self.editor.modal.is_none() && !self.editor.mesh_busy() && !self.editor.paint.stroking()
        {
            self.editor.redo();
        }
    }

    pub fn set_pixel_mode(&mut self, on: bool) {
        self.end_gesture();
        if self.editor.modal.is_none() && self.editor.doc.settings.pixel_mode != on {
            self.editor.set_pixel_mode(on);
        }
    }

    /// Start G / R / S from a shell button, at the last known pointer position.
    pub fn start_modal(&mut self, op: Op) {
        self.end_gesture();
        if self.editor.mesh.mode == crate::mesh_edit::MeshMode::Edit {
            let w = self.editor.cursor_world(self.last_cursor);
            self.editor.start_vertex_modal(op, w, false);
            return;
        }
        self.editor.start_modal(op, self.last_cursor);
    }

    pub fn set_project_type(&mut self, kind: ProjectKind) {
        self.end_gesture();
        if self.editor.modal.is_none() {
            self.editor.set_project_type(kind.into());
        }
    }

    /// Rename the project. Call between `edit_begin("project_name")` / `edit_end` while typing.
    pub fn set_project_name(&mut self, name: &str) {
        if self.editor.modal.is_none() {
            self.editor.set_project_name(name);
        }
    }

    /// A Properties field starts a drag or text edit: open (or take over) the transaction.
    pub fn edit_begin(&mut self, field: &str) {
        let label = if self.editor.mode == EditorMode::Animate {
            "Edit pose"
        } else {
            "Edit bone"
        };
        match self.gesture.start(field.to_string()) {
            Step::Begin => self.editor.begin_edit(label),
            Step::Switch => {
                self.editor.end_edit();
                self.editor.begin_edit(label);
            }
            Step::Keep => {}
        }
    }

    /// The field's drag or edit ended. Ignored when another field owns the transaction.
    pub fn edit_end(&mut self, field: &str) {
        if self.gesture.stop(field.to_string()) {
            self.editor.end_edit();
        }
    }

    pub fn set_bone_field(
        &mut self,
        bone: BoneId,
        field: BoneField,
        value: FieldValue,
    ) -> Result<(), String> {
        if self.editor.modal.is_some() {
            return Ok(());
        }
        let sk = self.editor.skeleton().ok_or("no skeleton")?;
        if !sk.bones.contains_key(&bone) {
            return Err("no such bone".into());
        }
        let num = |v: &FieldValue| match v {
            FieldValue::Number(n) if n.is_finite() => Ok(*n as f32),
            _ => Err("expected a finite number".to_string()),
        };
        if self.editor.mode == EditorMode::Animate {
            // Animate edits the pose at the playhead; values are offsets from the rest pose.
            let (ch, v) = match field {
                BoneField::X => (Channel::X, num(&value)?),
                BoneField::Y => (Channel::Y, num(&value)?),
                BoneField::Rotation => (Channel::Rotation, num(&value)?.to_radians()),
                BoneField::ScaleX => (Channel::ScaleX, num(&value)?),
                BoneField::ScaleY => (Channel::ScaleY, num(&value)?),
                BoneField::ShearX => (Channel::ShearX, num(&value)?.to_radians()),
                BoneField::ShearY => (Channel::ShearY, num(&value)?.to_radians()),
                BoneField::Name | BoneField::Length | BoneField::Inherit => {
                    self.editor.message = "Switch to Setup mode to edit the setup pose".into();
                    return Ok(());
                }
            };
            self.editor.set_pose_channel(bone, ch, v);
            return Ok(());
        }
        match field {
            BoneField::Name => {
                let FieldValue::Text(name) = value else {
                    return Err("expected a string".into());
                };
                if sk.bones[&bone].name != name {
                    self.editor.rename_bone(bone, name);
                }
            }
            BoneField::Length => {
                let len = num(&value)?.max(0.0);
                self.editor.set_length(bone, len);
            }
            BoneField::Inherit => {
                let FieldValue::Text(s) = &value else {
                    return Err("expected a string".into());
                };
                let name =
                    InheritName::parse(s).ok_or_else(|| format!("unknown inherit mode {s:?}"))?;
                self.editor.set_inherit(bone, name.into());
            }
            f => {
                let v = num(&value)?;
                let mut t: Transform2D = crate::pose::rest_2d(sk, bone).ok_or("not a 2D bone")?;
                match f {
                    BoneField::X => t.x = v,
                    BoneField::Y => t.y = v,
                    BoneField::Rotation => t.rotation = v.to_radians(),
                    BoneField::ScaleX => t.scale_x = v,
                    BoneField::ScaleY => t.scale_y = v,
                    BoneField::ShearX => t.shear_x = v.to_radians(),
                    BoneField::ShearY => t.shear_y = v.to_radians(),
                    BoneField::Name | BoneField::Length | BoneField::Inherit => unreachable!(),
                }
                self.editor.set_rest(bone, t);
            }
        }
        Ok(())
    }

    pub fn view(&self) -> ViewModel {
        build_view(&self.editor)
    }

    /// PNG bytes of an asset image for the webview (`None` when unknown, missing or not a PNG).
    pub fn image_png(&self, asset: &str) -> Option<Vec<u8>> {
        let id = parse_hex_id(asset).ok().map(AssetId::from_raw)?;
        self.editor
            .images
            .png(&self.editor.doc, self.editor.path.as_deref(), id)
    }

    // ----- animation -----

    /// Switch between Setup and Animate (Paint and Weights use Setup's rest pose).
    pub fn set_mode(&mut self, mode: EditorMode) {
        self.end_gesture();
        self.editor.set_mode(mode);
    }

    pub fn set_auto_key(&mut self, on: bool) {
        self.end_gesture();
        if self.editor.modal.is_none() {
            self.editor.anim.auto_key = on;
        }
    }

    /// Advance playback by `dt_ms` milliseconds (one call per animation frame while playing).
    pub fn tick(&mut self, dt_ms: f64) {
        if dt_ms.is_finite() {
            // A stalled frame (hidden window, debugger) must not skip seconds of the clip.
            self.editor.tick(dt_ms.clamp(0.0, 100.0) / 1000.0);
        }
    }

    pub fn play(&mut self) {
        self.end_gesture();
        self.editor.play();
    }

    pub fn pause(&mut self) {
        self.end_gesture();
        self.editor.pause();
    }

    pub fn set_frame(&mut self, frame: f64) {
        self.end_gesture();
        if frame.is_finite() {
            self.editor.set_frame(frame);
        }
    }

    pub fn step_frames(&mut self, delta: i64) {
        self.end_gesture();
        self.editor.step_frames(delta);
    }

    /// `to`: `"start"`, `"end"`, `"prev_key"` or `"next_key"`.
    pub fn jump(&mut self, to: &str) -> Result<(), String> {
        self.end_gesture();
        match to {
            "start" => self.editor.jump_start(),
            "end" => self.editor.jump_end(),
            "prev_key" => self.editor.jump_key(-1),
            "next_key" => self.editor.jump_key(1),
            other => return Err(format!("unknown jump target {other:?}")),
        }
        Ok(())
    }

    pub fn set_loop(&mut self, on: bool) {
        self.end_gesture();
        if self.editor.modal.is_none() {
            self.editor.set_clip_looping(on);
        }
    }

    pub fn new_clip(&mut self) {
        self.end_gesture();
        if self.editor.modal.is_none() {
            self.editor.new_clip();
        }
    }

    pub fn delete_clip(&mut self) {
        self.end_gesture();
        if self.editor.modal.is_none() {
            self.editor.delete_clip();
        }
    }

    pub fn rename_clip(&mut self, name: &str) {
        if self.editor.modal.is_none() {
            self.editor.rename_clip(name);
        }
    }

    pub fn select_clip(&mut self, id: &str) -> Result<(), String> {
        self.end_gesture();
        let id = parse_hex_id(id).map(ClipId::from_raw)?;
        if self.editor.modal.is_none() {
            self.editor.select_clip(id);
        }
        Ok(())
    }

    pub fn set_clip_length(&mut self, frames: i64) {
        self.end_gesture();
        if self.editor.modal.is_none() {
            self.editor.set_clip_length(frames);
        }
    }

    pub fn insert_key(&mut self) {
        self.end_gesture();
        if self.editor.mesh.mode == crate::mesh_edit::MeshMode::Edit
            && self.editor.mode == EditorMode::Animate
            && self.editor.insert_deform_key()
        {
            return;
        }
        self.editor.insert_keys();
    }

    pub fn delete_key(&mut self) {
        self.end_gesture();
        self.editor.delete_keys();
    }

    pub fn add_ik(&mut self) {
        self.end_gesture();
        self.editor.add_ik_from_selection();
    }

    pub fn remove_ik(&mut self, id: &str) -> Result<(), String> {
        self.end_gesture();
        let id = parse_hex_id(id).map(ConstraintId::from_raw)?;
        if self.editor.modal.is_none() {
            self.editor.remove_ik(id);
        }
        Ok(())
    }

    /// `field`: `"mix"` (0 to 1) or `"bend"` (1 = positive, 0 = negative). Wrap sliders in `edit_begin` / `edit_end`.
    pub fn set_ik(&mut self, id: &str, field: &str, value: f64) -> Result<(), String> {
        let id = parse_hex_id(id).map(ConstraintId::from_raw)?;
        if self.editor.modal.is_some() {
            return Ok(());
        }
        match field {
            "mix" => self.editor.set_ik_mix(id, value as f32),
            "bend" => self.editor.set_ik_bend(id, value >= 0.5),
            other => return Err(format!("unknown IK field {other:?}")),
        }
        Ok(())
    }

    pub fn bake_ik(&mut self) {
        self.end_gesture();
        self.editor.bake_ik();
    }

    pub fn set_flip(&mut self, x: bool, y: bool) {
        self.end_gesture();
        self.editor.set_flip(x, y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::Camera2D;
    use crate::pose::rest_2d;
    use serde_json::{Value, json};

    fn session() -> EditorSession {
        let mut s = EditorSession::new();
        s.resize(800.0, 600.0);
        s.editor.camera = Camera2D {
            center: Vec2::ZERO,
            scale: 1.0,
        };
        s
    }

    fn evs(v: Value) -> Vec<WireEvent> {
        serde_json::from_value(v).expect("wire events")
    }

    fn key(c: &str) -> Value {
        json!({"type":"key","key":{"char":c},"mods":{"ctrl":false,"shift":false,"alt":false}})
    }

    fn root_x(s: &EditorSession) -> f32 {
        let sk = s.editor.skeleton().unwrap();
        rest_2d(sk, sk.root_bone).unwrap().x
    }

    fn bone_named(s: &EditorSession, name: &str) -> BoneId {
        let sk = s.editor.skeleton().unwrap();
        *sk.bones.iter().find(|(_, b)| b.name == name).unwrap().0
    }

    #[test]
    fn wire_events_deserialize_and_convert() {
        let e = evs(json!([
            {"type":"key","key":{"char":"g"},"mods":{"ctrl":false,"shift":true,"alt":false}},
            {"type":"key","key":"escape","mods":{"ctrl":true,"shift":false,"alt":false}},
            {"type":"key","key":"other","mods":{"ctrl":false,"shift":false,"alt":false}},
            {"type":"text","ch":"7"},
            {"type":"pointer_moved","x":1.5,"y":2.0},
            {"type":"button","button":"middle","pressed":true,"x":3.0,"y":4.0,
             "mods":{"ctrl":false,"shift":false,"alt":true}},
            {"type":"wheel","amount":-1.0,"x":5.0,"y":6.0},
            {"type":"pointer_gone"},
            {"type":"focus_lost"},
        ]));
        let ins: Vec<InputEvent> = e.iter().flat_map(WireEvent::to_input).collect();
        assert_eq!(
            ins[0],
            InputEvent::Key {
                key: Key::Char('g'),
                mods: Mods {
                    ctrl: false,
                    shift: true,
                    alt: false
                }
            }
        );
        assert!(matches!(
            ins[1],
            InputEvent::Key {
                key: Key::Escape,
                mods: Mods { ctrl: true, .. }
            }
        ));
        assert!(matches!(
            ins[2],
            InputEvent::Key {
                key: Key::Other,
                ..
            }
        ));
        assert_eq!(ins[3], InputEvent::Text('7'));
        assert_eq!(ins[4], InputEvent::PointerMoved(Vec2::new(1.5, 2.0)));
        assert!(matches!(
            ins[5],
            InputEvent::Button {
                button: Button::Middle,
                pressed: true,
                mods: Mods { alt: true, .. },
                ..
            }
        ));
        assert_eq!(
            ins[6],
            InputEvent::Wheel {
                amount: -1.0,
                pos: Vec2::new(5.0, 6.0)
            }
        );
        assert_eq!(ins[7], InputEvent::PointerGone);
        assert_eq!(ins[8], InputEvent::FocusLost);
        // Non-letter chars are not hotkeys.
        let k = WireEvent::Key {
            key: WireKey::Char('1'),
            mods: WireMods::default(),
        };
        assert!(matches!(
            k.to_input()[0],
            InputEvent::Key {
                key: Key::Other,
                ..
            }
        ));
        assert!(serde_json::from_value::<WireEvent>(json!({"type":"bogus"})).is_err());
    }

    #[test]
    fn g_drag_confirm_undo_through_input() {
        let mut s = session();
        let x0 = root_x(&s);
        let before = s.editor.doc.clone();
        let r = s.input(
            evs(json!([
                {"type":"pointer_moved","x":400.0,"y":300.0},
                key("g"),
                {"type":"pointer_moved","x":430.0,"y":300.0},
            ])),
            false,
            true,
        );
        assert!(r.is_none());
        let v = s.view();
        assert_eq!(v.modal.as_ref().unwrap().op, crate::view::ModalOp::Grab);
        assert!(!v.properties.unwrap().editable);
        s.input(
            evs(json!([
                {"type":"button","button":"left","pressed":true,"x":430.0,"y":300.0,
                 "mods":{"ctrl":false,"shift":false,"alt":false}},
            ])),
            false,
            true,
        );
        assert!(s.view().modal.is_none());
        assert!(root_x(&s) != x0);
        assert!(s.view().dirty);
        // Ctrl+Z through the router, pointer anywhere.
        s.input(
            evs(json!([
                {"type":"key","key":{"char":"z"},"mods":{"ctrl":true,"shift":false,"alt":false}}
            ])),
            false,
            false,
        );
        assert_eq!(s.editor.doc, before);
        assert!(!s.view().can_undo);
        assert!(s.view().can_redo);
    }

    #[test]
    fn text_focus_swallows_hotkeys_and_save_requests_save_as() {
        let mut s = session();
        s.input(evs(json!([key("g")])), true, true);
        assert!(s.editor.modal.is_none());
        let r = s.input(
            evs(json!([
                {"type":"key","key":{"char":"s"},"mods":{"ctrl":true,"shift":false,"alt":false}}
            ])),
            false,
            false,
        );
        assert_eq!(r, Some(Request::SaveAs), "no path yet");
    }

    #[test]
    fn properties_drag_is_one_undo_step() {
        let mut s = session();
        let root = s.editor.skeleton().unwrap().root_bone;
        let x0 = root_x(&s);
        let before = s.editor.doc.clone();
        s.edit_begin("x");
        for i in 1..=10 {
            s.set_bone_field(
                root,
                BoneField::X,
                FieldValue::Number(f64::from(x0) + i as f64),
            )
            .unwrap();
        }
        s.edit_end("x");
        assert_eq!(root_x(&s), x0 + 10.0);
        // Switching fields without edit_end commits the previous one.
        s.edit_begin("y");
        s.set_bone_field(root, BoneField::Y, FieldValue::Number(5.0))
            .unwrap();
        s.edit_begin("rotation");
        s.set_bone_field(root, BoneField::Rotation, FieldValue::Number(45.0))
            .unwrap();
        // A stale end from the previous owner is ignored.
        s.edit_end("y");
        s.set_bone_field(root, BoneField::Rotation, FieldValue::Number(50.0))
            .unwrap();
        s.edit_end("rotation");
        let v = s.view().properties.unwrap();
        assert!((v.rotation_deg - 50.0).abs() < 1e-3);
        s.undo();
        assert!((s.view().properties.unwrap().rotation_deg - 90.0).abs() < 1e-3);
        s.undo();
        assert_eq!(s.view().properties.unwrap().y, -60.0);
        s.undo();
        assert_eq!(s.editor.doc, before);
        assert!(!s.view().can_undo);
    }

    #[test]
    fn other_commands_end_an_open_gesture() {
        let mut s = session();
        let root = s.editor.skeleton().unwrap().root_bone;
        let x0 = root_x(&s);
        s.edit_begin("x");
        s.set_bone_field(root, BoneField::X, FieldValue::Number(1.0))
            .unwrap();
        s.add_bone();
        s.undo();
        assert_eq!(root_x(&s), 1.0, "add bone was its own step");
        s.undo();
        assert_eq!(root_x(&s), x0);
    }

    #[test]
    fn set_bone_field_validates_and_edits() {
        let mut s = session();
        let head = bone_named(&s, "head");
        s.set_bone_field(head, BoneField::Name, FieldValue::Text("skull".into()))
            .unwrap();
        s.set_bone_field(head, BoneField::Length, FieldValue::Number(-5.0))
            .unwrap();
        s.set_bone_field(
            head,
            BoneField::Inherit,
            FieldValue::Text("no_scale".into()),
        )
        .unwrap();
        s.set_bone_field(head, BoneField::ShearX, FieldValue::Number(10.0))
            .unwrap();
        s.set_bone_field(head, BoneField::ScaleY, FieldValue::Number(2.0))
            .unwrap();
        s.select_bone(head, false);
        let p = s.view().properties.unwrap();
        assert_eq!(p.name, "skull");
        assert_eq!(p.length, 0.0);
        assert_eq!(p.inherit, InheritName::NoScale);
        assert!((p.shear_x_deg - 10.0).abs() < 1e-3);
        assert_eq!(p.scale_y, 2.0);
        assert!(
            s.set_bone_field(head, BoneField::X, FieldValue::Text("a".into()))
                .is_err()
        );
        assert!(
            s.set_bone_field(head, BoneField::X, FieldValue::Number(f64::NAN))
                .is_err()
        );
        assert!(
            s.set_bone_field(head, BoneField::Inherit, FieldValue::Text("zzz".into()))
                .is_err()
        );
        assert!(
            s.set_bone_field(BoneId::from_u64(7), BoneField::X, FieldValue::Number(1.0))
                .is_err()
        );
        let v: FieldValue = serde_json::from_value(json!(3.5)).unwrap();
        assert_eq!(v, FieldValue::Number(3.5));
        let v: FieldValue = serde_json::from_value(json!("x")).unwrap();
        assert_eq!(v, FieldValue::Text("x".into()));
        let f: BoneField = serde_json::from_value(json!("shear_y")).unwrap();
        assert_eq!(f, BoneField::ShearY);
    }

    #[test]
    fn field_edits_ignored_while_modal_runs() {
        let mut s = session();
        let root = s.editor.skeleton().unwrap().root_bone;
        s.input(
            evs(json!([{"type":"pointer_moved","x":10.0,"y":10.0}, key("r")])),
            false,
            true,
        );
        assert!(s.editor.modal.is_some());
        let x0 = root_x(&s);
        s.set_bone_field(root, BoneField::X, FieldValue::Number(99.0))
            .unwrap();
        s.add_bone();
        s.undo();
        assert_eq!(root_x(&s), x0);
        assert!(s.editor.modal.is_some());
    }

    #[test]
    fn outliner_select_and_shift_toggle() {
        let mut s = session();
        let spine = bone_named(&s, "spine");
        let head = bone_named(&s, "head");
        s.select_bone(spine, false);
        let v = s.view();
        assert_eq!(v.properties.as_ref().unwrap().bone_id, spine.to_string());
        assert_eq!(v.bones.iter().filter(|b| b.selected).count(), 1);
        s.select_bone(head, true);
        let v = s.view();
        assert_eq!(v.properties.as_ref().unwrap().selected_count, 2);
        assert!(
            v.bones
                .iter()
                .find(|b| b.id == head.to_string())
                .unwrap()
                .active
        );
        s.select_bone(head, true);
        assert_eq!(s.view().properties.unwrap().selected_count, 1);
        s.select_all();
        assert_eq!(
            s.view().properties.unwrap().selected_count,
            s.editor.skeleton().unwrap().bones.len()
        );
    }

    #[test]
    fn first_resize_frames_and_pixel_mode_toggles() {
        let mut s = EditorSession::new();
        s.editor.camera = Camera2D {
            center: Vec2::new(1000.0, 1000.0),
            scale: 0.5,
        };
        s.resize(1000.0, 500.0);
        let v = s.view();
        assert_eq!(v.view_size, [1000.0, 500.0]);
        assert!(v.camera.center_x.abs() < 1000.0 && v.camera.scale > 0.5);
        let c = s.editor.camera;
        s.resize(500.0, 500.0);
        assert_eq!(s.editor.camera, c, "later resizes do not reframe");
        s.set_pixel_mode(true);
        assert!(s.view().pixel_mode);
        assert!(s.view().dirty);
        s.set_pixel_mode(false);
        assert!(!s.view().pixel_mode);
    }

    #[test]
    fn view_json_shape() {
        let s = session();
        let v: Value = serde_json::to_value(s.view()).unwrap();
        for k in [
            "title",
            "status",
            "dirty",
            "pixelMode",
            "readOnly",
            "canUndo",
            "canRedo",
            "camera",
            "viewSize",
            "gridStep",
            "bones",
            "outliner",
            "properties",
            "modal",
        ] {
            assert!(v.get(k).is_some(), "missing {k}");
        }
        assert!(v["title"].as_str().unwrap().ends_with(" - Petunia"));
        assert!(v["readOnly"].is_null() && v["modal"].is_null());
        let cam = &v["camera"];
        assert!(
            cam["centerX"].is_number() && cam["centerY"].is_number() && cam["scale"].is_number()
        );
        assert_eq!(v["viewSize"], json!([800.0, 600.0]));
        let b = &v["bones"][0];
        let is_hex = |x: &Value| {
            let t = x.as_str().unwrap();
            t.len() == 16
                && t.bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        };
        assert!(is_hex(&b["id"]));
        assert!(b["head"].as_array().unwrap().len() == 2 && b["tail"].is_array());
        assert!(b["selected"].is_boolean() && b["active"].is_boolean());
        let root = &v["outliner"]["bones"];
        assert!(is_hex(&root["id"]) && root["children"].is_array());
        let layers = v["outliner"]["layers"].as_array().unwrap();
        fn find_layer(n: &[Value]) -> Option<&Value> {
            n.iter().find_map(|x| {
                if x["kind"] == "layer" {
                    Some(x)
                } else {
                    find_layer(x["children"].as_array()?)
                }
            })
        }
        let l = find_layer(layers).expect("demo has layers");
        assert!(is_hex(&l["boneId"]) && l["boneName"].is_string() && l["selected"].is_boolean());
        assert!(layers.iter().any(|x| x["kind"] == "group"));
        let p = &v["properties"];
        assert!(is_hex(&p["boneId"]));
        for k in [
            "selectedCount",
            "editable",
            "name",
            "length",
            "inherit",
            "x",
            "y",
            "rotationDeg",
            "scaleX",
            "scaleY",
            "shearXDeg",
            "shearYDeg",
        ] {
            assert!(p.get(k).is_some(), "missing properties.{k}");
        }
        assert_eq!(p["inherit"], "normal");
    }

    #[test]
    fn modal_view_uses_world_coordinates() {
        let mut s = session();
        s.input(
            evs(json!([{"type":"pointer_moved","x":400.0,"y":300.0}, key("g")])),
            false,
            true,
        );
        let v: Value = serde_json::to_value(s.view()).unwrap();
        assert_eq!(v["modal"]["op"], "grab");
        assert_eq!(v["modal"]["cursor"], json!([0.0, 0.0]));
        assert!(v["modal"]["pivot"].is_array());
    }

    #[test]
    fn replace_editor_keeps_viewport_and_frames() {
        let mut s = session();
        s.edit_begin("x");
        s.replace_editor(Editor::new_project());
        assert_eq!(s.view().view_size, [800.0, 600.0]);
        assert!(!s.view().dirty);
        assert!(parse_bone_id("zz").is_err());
        let id = s.editor.skeleton().unwrap().root_bone;
        assert_eq!(parse_bone_id(&id.to_string()), Ok(id));
    }

    #[test]
    fn deselect_all_clears_selection_but_not_during_modal() {
        let mut s = session();
        assert!(!s.editor.selection.is_empty());
        s.start_modal(Op::Grab);
        s.deselect_all();
        assert!(!s.editor.selection.is_empty());
        s.editor.cancel_modal();
        s.deselect_all();
        assert!(s.editor.selection.is_empty());
    }

    #[test]
    fn start_modal_uses_last_cursor_and_needs_a_selection() {
        let mut s = session();
        s.input(
            evs(json!([{"type":"pointer_moved","x":420.0,"y":300.0}])),
            false,
            false,
        );
        s.start_modal(Op::Grab);
        let m = s.editor.modal.as_ref().expect("modal started");
        assert_eq!(m.op, Op::Grab);
        assert_eq!(m.cursor, s.editor.cursor_world(Vec2::new(420.0, 300.0)));
        // A second start while running is ignored; Esc cancels cleanly.
        s.start_modal(Op::Rotate);
        assert_eq!(s.editor.modal_op(), Some(Op::Grab));
        s.input(evs(json!([{"type":"key","key":"escape"}])), false, true);
        assert!(s.editor.modal.is_none());
        s.editor.selection.clear();
        s.start_modal(Op::Scale);
        assert!(s.editor.modal.is_none());
    }

    #[test]
    fn project_type_and_name_are_undoable() {
        let mut s = session();
        let name0 = s.editor.doc.settings.name.clone();
        s.set_project_type(ProjectKind::Mixed);
        assert_eq!(s.view().project_type, ProjectKind::Mixed);
        assert!(s.editor.is_dirty());
        s.set_project_type(ProjectKind::ThreeD);
        s.undo();
        assert_eq!(s.view().project_type, ProjectKind::Mixed);
        s.undo();
        assert_eq!(s.view().project_type, ProjectKind::TwoD);
        // Typing a name inside one edit gesture is a single undo step.
        s.edit_begin("project_name");
        s.set_project_name("k");
        s.set_project_name("kn");
        s.set_project_name("   ");
        s.edit_end("project_name");
        assert_eq!(s.view().project_name, "kn");
        s.undo();
        assert_eq!(s.view().project_name, name0);
    }

    #[test]
    fn transport_keys_drive_playback_through_the_wire() {
        let mut s = session();
        s.set_mode(EditorMode::Animate);
        let space = evs(
            json!([{"type":"key","key":"space","mods":{"ctrl":false,"shift":false,"alt":false}}]),
        );
        s.input(space.clone(), false, false);
        assert!(s.view().animation.playing);
        for _ in 0..6 {
            s.tick(100.0);
        }
        assert_eq!(s.view().animation.frame, 14);
        s.input(space, false, false);
        let v = s.view();
        assert!(!v.animation.playing);
        let at = v.animation.frame;
        let right = evs(
            json!([{"type":"key","key":"right","mods":{"ctrl":false,"shift":false,"alt":false}}]),
        );
        s.input(right, false, true);
        assert_eq!(s.view().animation.frame, at + 1);
        // A long stall never skips more than 100 ms of the clip.
        s.play();
        s.tick(5000.0);
        assert!(s.view().animation.frame_f <= (at + 1) as f64 + 2.5 + 1e-6);
    }

    #[test]
    fn mode_and_flip_survive_a_new_project() {
        let mut s = session();
        s.set_mode(EditorMode::Animate);
        s.set_flip(true, false);
        s.set_auto_key(false);
        s.replace_editor(Editor::new_project());
        let v = s.view();
        assert_eq!(v.mode, EditorMode::Animate);
        assert_eq!(v.flip, [true, false]);
        assert!(!v.animation.auto_key);
        assert!(v.animation.clip.is_some());
    }

    #[test]
    fn animate_properties_edit_keys_relative_values() {
        let mut s = session();
        s.set_mode(EditorMode::Animate);
        let head = bone_named(&s, "head");
        s.select_bone(head, false);
        s.set_frame(4.0);
        s.edit_begin("rotation");
        s.set_bone_field(head, BoneField::Rotation, FieldValue::Number(30.0))
            .unwrap();
        s.edit_end("rotation");
        let p = s.view().properties.unwrap();
        assert!(p.relative);
        assert!((p.rotation_deg - 30.0).abs() < 1e-3);
        assert_eq!(p.key_state["rotation"], "keyed");
        // Setup fields are refused in Animate mode.
        s.set_bone_field(head, BoneField::Length, FieldValue::Number(99.0))
            .unwrap();
        assert_ne!(s.editor.skeleton().unwrap().bones[&head].length, 99.0);
        // The rest pose is untouched.
        assert_eq!(
            rest_2d(s.editor.skeleton().unwrap(), head)
                .unwrap()
                .rotation,
            0.0
        );
    }
}
