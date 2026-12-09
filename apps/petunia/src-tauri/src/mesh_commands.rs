//! Tauri commands of the mesh tools: convert to mesh, vertex edits, bind, automatic weights,
//! weight brush settings, bone locks and hitboxes. Each mutates the session and returns the new
//! ViewModel, like the commands in `commands.rs`.

use petunia_editor::session::EditorSession;
use petunia_editor::view::ViewModel;
use tauri::{AppHandle, State};

use crate::AppState;
use crate::commands::{finish, lock};

/// Run `f` on the session; an `Err` goes to the status line.
fn with(
    app: &AppHandle,
    state: &State<'_, AppState>,
    what: &str,
    f: impl FnOnce(&mut EditorSession) -> Result<(), String>,
) -> ViewModel {
    let mut s = lock(state);
    if let Err(e) = f(&mut s) {
        s.editor.message = format!("{what} failed: {e}");
    }
    finish(app, &s)
}

/// `mode`: `"off"`, `"edit"` or `"weights"`.
#[tauri::command]
pub fn mesh_set_mode(app: AppHandle, state: State<'_, AppState>, mode: String) -> ViewModel {
    with(&app, &state, "Mesh mode", |s| s.mesh_set_mode(&mode))
}

#[tauri::command]
pub fn mesh_convert(app: AppHandle, state: State<'_, AppState>) -> ViewModel {
    with(&app, &state, "Convert to mesh", |s| {
        s.mesh_convert();
        Ok(())
    })
}

#[tauri::command]
pub fn mesh_set_generate(
    app: AppHandle,
    state: State<'_, AppState>,
    detail: f64,
    density: f64,
) -> ViewModel {
    with(&app, &state, "Mesh options", |s| {
        s.mesh_set_generate(detail, density);
        Ok(())
    })
}

#[tauri::command]
pub fn mesh_retriangulate(app: AppHandle, state: State<'_, AppState>) -> ViewModel {
    with(&app, &state, "Re-triangulate", |s| {
        s.mesh_retriangulate();
        Ok(())
    })
}

#[tauri::command]
pub fn mesh_delete_vertices(app: AppHandle, state: State<'_, AppState>) -> ViewModel {
    with(&app, &state, "Delete vertices", |s| {
        s.mesh_delete_vertices();
        Ok(())
    })
}

/// `what`: `"all"`, `"none"` or `"invert"`.
#[tauri::command]
pub fn mesh_select(app: AppHandle, state: State<'_, AppState>, what: String) -> ViewModel {
    with(&app, &state, "Select vertices", |s| s.mesh_select(&what))
}

#[tauri::command]
pub fn mesh_bind(app: AppHandle, state: State<'_, AppState>) -> ViewModel {
    with(&app, &state, "Bind", |s| {
        s.mesh_bind();
        Ok(())
    })
}

#[tauri::command]
pub fn mesh_auto_weights(
    app: AppHandle,
    state: State<'_, AppState>,
    selected_vertices: bool,
    selected_bones: bool,
) -> ViewModel {
    with(&app, &state, "Auto weights", |s| {
        s.mesh_auto_weights(selected_vertices, selected_bones);
        Ok(())
    })
}

#[tauri::command]
pub fn mesh_set_auto_options(
    app: AppHandle,
    state: State<'_, AppState>,
    selected_vertices: bool,
    selected_bones: bool,
) -> ViewModel {
    with(&app, &state, "Auto weights options", |s| {
        s.mesh_set_auto_options(selected_vertices, selected_bones);
        Ok(())
    })
}

#[tauri::command]
pub fn mesh_reset_weights(app: AppHandle, state: State<'_, AppState>) -> ViewModel {
    with(&app, &state, "Reset weights", |s| {
        s.mesh_reset_weights();
        Ok(())
    })
}

/// `falloff`: `"hard"`, `"linear"` or `"smooth"`. `mode`: `"add"`, `"subtract"`, `"replace"` or `"smooth"`.
#[tauri::command]
pub fn mesh_set_brush(
    app: AppHandle,
    state: State<'_, AppState>,
    size: f64,
    strength: f64,
    weight: f64,
    falloff: String,
    mode: String,
) -> ViewModel {
    with(&app, &state, "Brush", |s| {
        s.mesh_set_brush(size, strength, weight, &falloff, &mode)
    })
}

#[tauri::command]
pub fn mesh_toggle_lock(app: AppHandle, state: State<'_, AppState>, bone: String) -> ViewModel {
    with(&app, &state, "Bone lock", |s| s.mesh_toggle_lock(&bone))
}

#[tauri::command]
pub fn mesh_hitbox_start(app: AppHandle, state: State<'_, AppState>) -> ViewModel {
    with(&app, &state, "Add hitbox", |s| {
        s.mesh_hitbox_start();
        Ok(())
    })
}

#[tauri::command]
pub fn mesh_hitbox_finish(app: AppHandle, state: State<'_, AppState>) -> ViewModel {
    with(&app, &state, "Add hitbox", |s| {
        s.mesh_hitbox_finish();
        Ok(())
    })
}

#[tauri::command]
pub fn mesh_hitbox_cancel(app: AppHandle, state: State<'_, AppState>) -> ViewModel {
    with(&app, &state, "Add hitbox", |s| {
        s.mesh_hitbox_cancel();
        Ok(())
    })
}

/// `id`: a hitbox attachment ID, or `null` to go back to editing the mesh.
#[tauri::command]
pub fn mesh_hitbox_select(
    app: AppHandle,
    state: State<'_, AppState>,
    id: Option<String>,
) -> ViewModel {
    with(&app, &state, "Select hitbox", |s| {
        s.mesh_hitbox_select(id.as_deref())
    })
}

#[tauri::command]
pub fn mesh_hitbox_delete(app: AppHandle, state: State<'_, AppState>, id: String) -> ViewModel {
    with(&app, &state, "Delete hitbox", |s| s.mesh_hitbox_delete(&id))
}

#[tauri::command]
pub fn mesh_show_hitboxes(app: AppHandle, state: State<'_, AppState>, on: bool) -> ViewModel {
    with(&app, &state, "Hitboxes", |s| {
        s.mesh_show_hitboxes(on);
        Ok(())
    })
}
