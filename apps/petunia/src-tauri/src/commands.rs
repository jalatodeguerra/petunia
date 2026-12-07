//! Tauri commands. Each one mutates the session, syncs the window title and
//! returns the new ViewModel (see the wire contract in the repo README).

use std::path::PathBuf;
use std::sync::MutexGuard;

use petunia_editor::anim::EditorMode;
use petunia_editor::editor::{Editor, Request};
use petunia_editor::modal::Op;
use petunia_editor::session::{BoneField, EditorSession, FieldValue, WireEvent, parse_bone_id};
use petunia_editor::view::{ProjectKind, ViewModel};
use serde::Serialize;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

use crate::AppState;

pub fn lock<'a>(state: &'a State<'_, AppState>) -> MutexGuard<'a, EditorSession> {
    // A panic in an earlier command must not brick the editor.
    state.0.lock().unwrap_or_else(|e| e.into_inner())
}

/// Snapshot the session and put its title on the native window.
pub(crate) fn finish(app: &AppHandle, s: &EditorSession) -> ViewModel {
    let view = s.view();
    if let Some(w) = app.get_webview_window("main")
        && w.title().map_or(true, |t| t != view.title)
    {
        let _ = w.set_title(&view.title);
    }
    view
}

fn request_name(r: Option<Request>) -> Option<&'static str> {
    r.map(|Request::SaveAs| "save_as")
}

#[derive(Serialize)]
pub struct InputResult {
    view: ViewModel,
    request: Option<&'static str>,
}

#[derive(Serialize)]
pub struct SaveResult {
    view: ViewModel,
    request: Option<&'static str>,
}

#[derive(Serialize)]
pub struct Conflict {
    path: String,
    reason: String,
}

#[derive(Serialize)]
pub struct SaveAsResult {
    view: ViewModel,
    conflict: Option<Conflict>,
}

#[tauri::command]
pub fn get_view(app: AppHandle, state: State<'_, AppState>) -> ViewModel {
    finish(&app, &lock(&state))
}

#[tauri::command]
pub fn resize(app: AppHandle, state: State<'_, AppState>, width: f32, height: f32) -> ViewModel {
    let mut s = lock(&state);
    s.resize(width, height);
    finish(&app, &s)
}

#[tauri::command]
pub fn input(
    app: AppHandle,
    state: State<'_, AppState>,
    events: Vec<WireEvent>,
    text_focus: bool,
    pointer_in_viewport: bool,
) -> InputResult {
    let mut s = lock(&state);
    let request = request_name(s.input(events, text_focus, pointer_in_viewport));
    InputResult {
        view: finish(&app, &s),
        request,
    }
}

#[tauri::command]
pub fn select_bone(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    shift: bool,
) -> ViewModel {
    let mut s = lock(&state);
    match parse_bone_id(&id) {
        Ok(b) => s.select_bone(b, shift),
        Err(e) => s.editor.message = format!("Select failed: {e}"),
    }
    finish(&app, &s)
}

macro_rules! simple {
    ($($name:ident),*) => {$(
        #[tauri::command]
        pub fn $name(app: AppHandle, state: State<'_, AppState>) -> ViewModel {
            let mut s = lock(&state);
            s.$name();
            finish(&app, &s)
        }
    )*};
}
simple!(
    add_bone,
    select_all,
    deselect_all,
    frame_all,
    undo,
    redo,
    play,
    pause,
    new_clip,
    delete_clip,
    insert_key,
    delete_key,
    add_ik,
    bake_ik
);

/// `mode`: `"setup"` or `"animate"` (Weights and Paint use `"setup"`).
#[tauri::command]
pub fn set_mode(app: AppHandle, state: State<'_, AppState>, mode: String) -> ViewModel {
    let mut s = lock(&state);
    match EditorMode::parse(&mode) {
        Some(m) => s.set_mode(m),
        None => s.editor.message = format!("Unknown mode {mode:?}"),
    }
    finish(&app, &s)
}

#[tauri::command]
pub fn set_auto_key(app: AppHandle, state: State<'_, AppState>, on: bool) -> ViewModel {
    let mut s = lock(&state);
    s.set_auto_key(on);
    finish(&app, &s)
}

/// Advance playback by `dt_ms` of wall-clock time. The webview calls this once per animation
/// frame while playing, never with a request still in flight.
#[tauri::command]
pub fn tick(app: AppHandle, state: State<'_, AppState>, dt_ms: f64) -> ViewModel {
    let mut s = lock(&state);
    s.tick(dt_ms);
    finish(&app, &s)
}

#[tauri::command]
pub fn set_frame(app: AppHandle, state: State<'_, AppState>, frame: f64) -> ViewModel {
    let mut s = lock(&state);
    s.set_frame(frame);
    finish(&app, &s)
}

#[tauri::command]
pub fn step_frame(app: AppHandle, state: State<'_, AppState>, delta: i64) -> ViewModel {
    let mut s = lock(&state);
    s.step_frames(delta);
    finish(&app, &s)
}

/// `to`: `"start"`, `"end"`, `"prev_key"` or `"next_key"`.
#[tauri::command]
pub fn jump(app: AppHandle, state: State<'_, AppState>, to: String) -> ViewModel {
    let mut s = lock(&state);
    if let Err(e) = s.jump(&to) {
        s.editor.message = e;
    }
    finish(&app, &s)
}

#[tauri::command]
pub fn set_loop(app: AppHandle, state: State<'_, AppState>, on: bool) -> ViewModel {
    let mut s = lock(&state);
    s.set_loop(on);
    finish(&app, &s)
}

#[tauri::command]
pub fn rename_clip(app: AppHandle, state: State<'_, AppState>, name: String) -> ViewModel {
    let mut s = lock(&state);
    s.rename_clip(&name);
    finish(&app, &s)
}

#[tauri::command]
pub fn select_clip(app: AppHandle, state: State<'_, AppState>, id: String) -> ViewModel {
    let mut s = lock(&state);
    if let Err(e) = s.select_clip(&id) {
        s.editor.message = format!("Select clip failed: {e}");
    }
    finish(&app, &s)
}

#[tauri::command]
pub fn set_clip_length(app: AppHandle, state: State<'_, AppState>, frames: i64) -> ViewModel {
    let mut s = lock(&state);
    s.set_clip_length(frames);
    finish(&app, &s)
}

#[tauri::command]
pub fn remove_ik(app: AppHandle, state: State<'_, AppState>, id: String) -> ViewModel {
    let mut s = lock(&state);
    if let Err(e) = s.remove_ik(&id) {
        s.editor.message = format!("Remove IK failed: {e}");
    }
    finish(&app, &s)
}

/// `field`: `"mix"` or `"bend"` (see `EditorSession::set_ik`).
#[tauri::command]
pub fn set_ik(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    field: String,
    value: f64,
) -> ViewModel {
    let mut s = lock(&state);
    if let Err(e) = s.set_ik(&id, &field, value) {
        s.editor.message = format!("Edit IK failed: {e}");
    }
    finish(&app, &s)
}

#[tauri::command]
pub fn set_flip(app: AppHandle, state: State<'_, AppState>, x: bool, y: bool) -> ViewModel {
    let mut s = lock(&state);
    s.set_flip(x, y);
    finish(&app, &s)
}

#[tauri::command]
pub fn set_pixel_mode(app: AppHandle, state: State<'_, AppState>, on: bool) -> ViewModel {
    let mut s = lock(&state);
    s.set_pixel_mode(on);
    finish(&app, &s)
}

/// `kind`: `"2d"`, `"3d"` or `"mixed"`. Undoable.
#[tauri::command]
pub fn set_project_type(app: AppHandle, state: State<'_, AppState>, kind: String) -> ViewModel {
    let mut s = lock(&state);
    match ProjectKind::parse(&kind) {
        Some(k) => s.set_project_type(k),
        None => s.editor.message = format!("Unknown project type {kind:?}"),
    }
    finish(&app, &s)
}

/// Rename the project (wrap in `edit_begin("project_name")` / `edit_end` while typing).
#[tauri::command]
pub fn set_project_name(app: AppHandle, state: State<'_, AppState>, name: String) -> ViewModel {
    let mut s = lock(&state);
    s.set_project_name(&name);
    finish(&app, &s)
}

/// Start a G / R / S operator from a toolbar button. `op`: `"grab"`, `"rotate"` or `"scale"`.
#[tauri::command]
pub fn start_modal(app: AppHandle, state: State<'_, AppState>, op: String) -> ViewModel {
    let mut s = lock(&state);
    match op.as_str() {
        "grab" => s.start_modal(Op::Grab),
        "rotate" => s.start_modal(Op::Rotate),
        "scale" => s.start_modal(Op::Scale),
        _ => s.editor.message = format!("Unknown operator {op:?}"),
    }
    finish(&app, &s)
}

#[tauri::command]
pub fn edit_begin(app: AppHandle, state: State<'_, AppState>, field: String) -> ViewModel {
    let mut s = lock(&state);
    s.edit_begin(&field);
    finish(&app, &s)
}

#[tauri::command]
pub fn edit_end(app: AppHandle, state: State<'_, AppState>, field: String) -> ViewModel {
    let mut s = lock(&state);
    s.edit_end(&field);
    finish(&app, &s)
}

/// Bad ids or values are reported in the status bar, not as a rejected promise.
#[tauri::command]
pub fn set_bone_field(
    app: AppHandle,
    state: State<'_, AppState>,
    bone: String,
    field: BoneField,
    value: FieldValue,
) -> ViewModel {
    let mut s = lock(&state);
    if let Err(e) = parse_bone_id(&bone).and_then(|b| s.set_bone_field(b, field, value)) {
        s.editor.message = format!("Edit failed: {e}");
    }
    finish(&app, &s)
}

#[tauri::command]
pub fn new_project(app: AppHandle, state: State<'_, AppState>) -> ViewModel {
    let mut s = lock(&state);
    s.replace_editor(Editor::new_project());
    finish(&app, &s)
}

/// Native folder picker (blocking, off the session lock), then load.
#[tauri::command]
pub async fn open_project(app: AppHandle, state: State<'_, AppState>) -> Result<ViewModel, String> {
    let picked = app
        .dialog()
        .file()
        .set_title("Open Petunia project folder")
        .blocking_pick_folder();
    let Some(dir) = picked.and_then(|p| p.into_path().ok()) else {
        return Ok(finish(&app, &lock(&state)));
    };
    let opened = Editor::open(&dir);
    let mut s = lock(&state);
    match opened {
        Ok(e) => s.replace_editor(e),
        Err(msg) => s.editor.message = format!("Open failed: {msg}"),
    }
    Ok(finish(&app, &s))
}

#[tauri::command]
pub fn save(app: AppHandle, state: State<'_, AppState>) -> SaveResult {
    let mut s = lock(&state);
    s.end_gesture();
    let request = match s.editor.save() {
        Ok(true) => None,
        Ok(false) => Some("save_as"),
        Err(e) => {
            s.editor.message = format!("Save failed: {e}");
            None
        }
    };
    SaveResult {
        view: finish(&app, &s),
        request,
    }
}

#[tauri::command]
pub async fn save_as(app: AppHandle, state: State<'_, AppState>) -> Result<SaveAsResult, String> {
    lock(&state).end_gesture();
    let picked = app
        .dialog()
        .file()
        .set_title("Save Petunia project folder")
        .blocking_pick_folder();
    let mut s = lock(&state);
    let mut conflict = None;
    if let Some(dir) = picked.and_then(|p| p.into_path().ok()) {
        if let Some(reason) = s.editor.save_conflict(&dir) {
            conflict = Some(Conflict {
                path: dir.to_string_lossy().into_owned(),
                reason,
            });
        } else if let Err(e) = s.editor.save_to(&dir) {
            s.editor.message = format!("Save failed: {e}");
        }
    }
    Ok(SaveAsResult {
        view: finish(&app, &s),
        conflict,
    })
}

#[tauri::command]
pub fn save_as_overwrite(app: AppHandle, state: State<'_, AppState>, path: String) -> ViewModel {
    let mut s = lock(&state);
    s.end_gesture();
    if let Err(e) = s.editor.save_to_overwriting(&PathBuf::from(path)) {
        s.editor.message = format!("Save failed: {e}");
    }
    finish(&app, &s)
}

#[tauri::command]
pub fn quit(app: AppHandle) {
    app.exit(0);
}
