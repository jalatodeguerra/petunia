//! Tauri commands. Each one mutates the session, syncs the window title and
//! returns the new ViewModel (see the wire contract in the repo README).

use std::path::PathBuf;
use std::sync::MutexGuard;

use petunia_editor::anim::EditorMode;
use petunia_editor::editor::{Editor, Request};
use petunia_editor::export::ExportKind;
use petunia_editor::io::{ImportKind, ImportSummary};
use petunia_editor::modal::Op;
use petunia_editor::session::{BoneField, EditorSession, FieldValue, WireEvent, parse_bone_id};
use petunia_editor::view::{ProjectKind, ViewModel};
use petunia_format::ExportSettings;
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
pub fn quit(app: AppHandle, state: State<'_, AppState>) {
    // Quitting is a decision (the shell asked about unsaved changes first), not a crash:
    // the recovery data of the project being left must not come back as a false recovery.
    lock(&state).discard_recovery_data();
    app.exit(0);
}

// ----- import, live reload, export, recovery -----

/// A debug-build shortcut for scripted checks: an environment variable stands in for a native
/// dialog. Never compiled into release builds.
#[cfg(debug_assertions)]
fn dev_path(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from)
}
#[cfg(not(debug_assertions))]
fn dev_path(_var: &str) -> Option<PathBuf> {
    None
}

#[derive(Serialize)]
pub struct ImportResult {
    view: ViewModel,
    report: Option<ImportSummary>,
    /// Shown by the shell as a dialog; also in the status bar.
    error: Option<String>,
}

/// `kind`: `"aseprite"` or `"png"`. `target`: `"current"` (into the current skeleton) or
/// `"new"` (a new project; the caller guards unsaved changes first).
#[tauri::command]
pub async fn import_file(
    app: AppHandle,
    state: State<'_, AppState>,
    kind: String,
    target: String,
) -> Result<ImportResult, String> {
    let Some(kind) = ImportKind::parse(&kind) else {
        return Err(format!("unknown import kind {kind:?}"));
    };
    let picked = match dev_path("PETUNIA_IMPORT") {
        Some(p) => Some(p),
        None => {
            let (label, exts): (&str, &[&str]) = match kind {
                ImportKind::Aseprite => ("Aseprite", &["aseprite", "ase"]),
                ImportKind::Psd => ("Photoshop", &["psd"]),
                ImportKind::Png => ("PNG image", &["png"]),
            };
            app.dialog()
                .file()
                .set_title("Import")
                .add_filter(label, exts)
                .blocking_pick_file()
                .and_then(|p| p.into_path().ok())
        }
    };
    let mut s = lock(&state);
    let (mut report, mut error) = (None, None);
    if let Some(file) = picked {
        match s.import_file(&file, kind, target == "new") {
            Ok(r) => report = Some(r),
            Err(e) => {
                s.editor.message = format!("Import failed: {e}");
                error = Some(e);
            }
        }
    }
    Ok(ImportResult {
        view: finish(&app, &s),
        report,
        error,
    })
}

/// The settings the export dialog starts from (last used, per project).
#[tauri::command]
pub fn export_settings(state: State<'_, AppState>) -> ExportSettings {
    lock(&state).editor.io.export.clone()
}

#[derive(Serialize)]
pub struct ExportResult {
    view: ViewModel,
    ok: bool,
    cancelled: bool,
    message: String,
}

/// `kind`: `"sheet"`, `"gif"` or `"runtime"`. Asks where to write, then renders off the session
/// lock so the editor stays responsive.
#[tauri::command]
pub async fn run_export(
    app: AppHandle,
    state: State<'_, AppState>,
    kind: String,
    settings: ExportSettings,
) -> Result<ExportResult, String> {
    let Some(kind) = ExportKind::parse(&kind) else {
        return Err(format!("unknown export kind {kind:?}"));
    };
    let (name, start_dir) = {
        let s = lock(&state);
        let stem = petunia_format::slugify(&s.editor.doc.settings.name);
        let dir = Some(settings.last_dir.clone())
            .filter(|d| !d.is_empty() && std::path::Path::new(d).is_dir());
        (stem, dir)
    };
    let dest = match dev_path("PETUNIA_EXPORT_DIR") {
        Some(dir) if kind == ExportKind::Sheet => Some(dir.join(format!("{name}.png"))),
        Some(dir) => Some(dir),
        None => {
            let mut dlg = app.dialog().file();
            if let Some(d) = &start_dir {
                dlg = dlg.set_directory(d);
            }
            match kind {
                ExportKind::Sheet => dlg
                    .set_title("Export sprite sheet")
                    .set_file_name(format!("{name}.png"))
                    .add_filter("PNG image", &["png"])
                    .blocking_save_file(),
                ExportKind::Gif => dlg
                    .set_title("Export GIFs to folder")
                    .blocking_pick_folder(),
                ExportKind::Runtime => dlg
                    .set_title("Export runtime JSON to folder")
                    .blocking_pick_folder(),
            }
            .and_then(|p| p.into_path().ok())
        }
    };
    let Some(dest) = dest else {
        return Ok(ExportResult {
            view: finish(&app, &lock(&state)),
            ok: false,
            cancelled: true,
            message: String::new(),
        });
    };
    let job = {
        let mut s = lock(&state);
        s.editor.message = "Exporting...".into();
        s.editor.prepare_export(kind, settings, &dest)
    };
    let result = match job {
        Ok(job) => tauri::async_runtime::spawn_blocking(move || job.run())
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r),
        Err(e) => Err(e),
    };
    let mut s = lock(&state);
    s.editor.finish_export(&result);
    let (ok, message) = match result {
        Ok(r) => (true, r.message),
        Err(e) => (false, e),
    };
    Ok(ExportResult {
        view: finish(&app, &s),
        ok,
        cancelled: false,
        message,
    })
}

/// Pause or resume live reload of one imported file (`path` is its project-relative path).
#[tauri::command]
pub fn set_source_live(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    live: bool,
) -> ViewModel {
    let mut s = lock(&state);
    if let Err(e) = s.set_source_live(&path, live) {
        s.editor.message = e;
    }
    finish(&app, &s)
}

/// Reload one imported file now.
#[tauri::command]
pub fn reload_source(app: AppHandle, state: State<'_, AppState>, path: String) -> ViewModel {
    let mut s = lock(&state);
    if let Err(e) = s.reload_source_now(&path) {
        s.editor.message = format!("Reload failed: {e}");
    }
    finish(&app, &s)
}

/// The window gained focus: check every live source for a change the watcher may have missed.
#[tauri::command]
pub fn rescan_sources(app: AppHandle, state: State<'_, AppState>) -> ViewModel {
    let mut s = lock(&state);
    s.rescan_sources();
    s.poll();
    finish(&app, &s)
}

/// Answer the "recover unsaved changes?" question. `keep` leaves a refused journal on disk.
#[tauri::command]
pub fn resolve_recovery(
    app: AppHandle,
    state: State<'_, AppState>,
    accept: bool,
    keep: bool,
) -> ViewModel {
    let mut s = lock(&state);
    if let Err(e) = s.resolve_recovery(accept, keep) {
        s.editor.message = format!("Recovery failed: {e}");
    }
    finish(&app, &s)
}

/// `origin`: `"bottom_center"` (feet, the default), `"center"` or `"top_left"`. Which canvas
/// point later imports put on the bone origin; saved per project in the view state.
#[tauri::command]
pub fn set_import_origin(
    app: AppHandle,
    state: State<'_, AppState>,
    origin: String,
) -> Result<ViewModel, String> {
    let origin = match origin.as_str() {
        "bottom_center" => petunia_import::ImportOrigin::BottomCenter,
        "center" => petunia_import::ImportOrigin::Center,
        "top_left" => petunia_import::ImportOrigin::TopLeft,
        other => return Err(format!("unknown import origin {other:?}")),
    };
    let mut s = lock(&state);
    s.editor.set_import_origin(origin);
    Ok(finish(&app, &s))
}
