//! Tauri commands of the dope sheet, layers list and onion skin. Each mutates the session and
//! returns the new ViewModel, like the commands in `commands.rs`.

use petunia_editor::view::ViewModel;
use tauri::{AppHandle, State};

use crate::AppState;
use crate::commands::{finish, lock};

/// Run `f` on the session; an `Err` goes to the status line.
fn with(
    app: &AppHandle,
    state: &State<'_, AppState>,
    what: &str,
    f: impl FnOnce(&mut petunia_editor::session::EditorSession) -> Result<(), String>,
) -> ViewModel {
    let mut s = lock(state);
    if let Err(e) = f(&mut s) {
        s.editor.message = format!("{what} failed: {e}");
    }
    finish(app, &s)
}

/// `keys`: `[row id, time in ticks]` pairs. `mode`: `"set"`, `"add"` or `"toggle"`.
#[tauri::command]
pub fn dope_select(
    app: AppHandle,
    state: State<'_, AppState>,
    keys: Vec<(String, i64)>,
    mode: String,
) -> ViewModel {
    with(&app, &state, "Select keys", |s| s.dope_select(&keys, &mode))
}

#[tauri::command]
pub fn dope_select_all(app: AppHandle, state: State<'_, AppState>) -> ViewModel {
    with(&app, &state, "Select", |s| {
        s.dope_select_all();
        Ok(())
    })
}

#[tauri::command]
pub fn dope_clear_selection(app: AppHandle, state: State<'_, AppState>) -> ViewModel {
    with(&app, &state, "Select", |s| {
        s.dope_clear_selection();
        Ok(())
    })
}

#[tauri::command]
pub fn dope_move(app: AppHandle, state: State<'_, AppState>, delta_frames: i64) -> ViewModel {
    with(&app, &state, "Move keys", |s| {
        s.dope_move(delta_frames);
        Ok(())
    })
}

#[tauri::command]
pub fn dope_duplicate(app: AppHandle, state: State<'_, AppState>, delta_frames: i64) -> ViewModel {
    with(&app, &state, "Duplicate keys", |s| {
        s.dope_duplicate(delta_frames);
        Ok(())
    })
}

#[tauri::command]
pub fn dope_delete(app: AppHandle, state: State<'_, AppState>) -> ViewModel {
    with(&app, &state, "Delete keys", |s| {
        s.dope_delete();
        Ok(())
    })
}

/// `choice`: `"empty"`, `"copy"` or a cel id.
#[tauri::command]
pub fn dope_set_cel(
    app: AppHandle,
    state: State<'_, AppState>,
    layer: String,
    frame: i64,
    choice: String,
) -> ViewModel {
    with(&app, &state, "Set cel", |s| {
        s.dope_set_cel(&layer, frame, &choice)
    })
}

#[tauri::command]
pub fn dope_unlink(app: AppHandle, state: State<'_, AppState>) -> ViewModel {
    with(&app, &state, "Unlink", |s| {
        s.dope_unlink();
        Ok(())
    })
}

#[tauri::command]
pub fn dope_frame_duration(app: AppHandle, state: State<'_, AppState>, ms: f64) -> ViewModel {
    with(&app, &state, "Frame duration", |s| {
        s.dope_frame_duration(ms);
        Ok(())
    })
}

#[tauri::command]
pub fn dope_add_frame(app: AppHandle, state: State<'_, AppState>) -> ViewModel {
    with(&app, &state, "Add frame", |s| {
        s.dope_add_frame();
        Ok(())
    })
}

#[tauri::command]
pub fn dope_remove_frame(app: AppHandle, state: State<'_, AppState>) -> ViewModel {
    with(&app, &state, "Remove frame", |s| {
        s.dope_remove_frame();
        Ok(())
    })
}

/// `what`: `"hidden"`, `"locked"`, `"collapsed"` or `"expanded"`.
#[tauri::command]
pub fn layer_toggle(
    app: AppHandle,
    state: State<'_, AppState>,
    row: String,
    what: String,
) -> ViewModel {
    with(&app, &state, "Layer", |s| s.layer_toggle(&row, &what))
}

#[tauri::command]
pub fn select_layer(app: AppHandle, state: State<'_, AppState>, row: String) -> ViewModel {
    with(&app, &state, "Select layer", |s| s.select_layer(&row))
}

#[tauri::command]
pub fn set_layer_opacity(
    app: AppHandle,
    state: State<'_, AppState>,
    row: String,
    percent: f64,
) -> ViewModel {
    with(&app, &state, "Opacity", |s| {
        s.set_layer_opacity(&row, percent)
    })
}

#[tauri::command]
pub fn set_layer_blend(
    app: AppHandle,
    state: State<'_, AppState>,
    row: String,
    blend: String,
) -> ViewModel {
    with(&app, &state, "Blend mode", |s| {
        s.set_layer_blend(&row, &blend)
    })
}

#[tauri::command]
pub fn rename_layer(
    app: AppHandle,
    state: State<'_, AppState>,
    row: String,
    name: String,
) -> ViewModel {
    with(&app, &state, "Rename", |s| s.rename_layer(&row, &name))
}

#[tauri::command]
pub fn move_layer(
    app: AppHandle,
    state: State<'_, AppState>,
    row: String,
    parent: Option<String>,
    index: u32,
) -> ViewModel {
    with(&app, &state, "Move layer", |s| {
        s.move_layer(&row, parent.as_deref(), index)
    })
}

#[tauri::command]
pub fn new_group(app: AppHandle, state: State<'_, AppState>, wrap: Option<String>) -> ViewModel {
    with(&app, &state, "New group", |s| s.new_group(wrap.as_deref()))
}

#[tauri::command]
pub fn ungroup(app: AppHandle, state: State<'_, AppState>, row: String) -> ViewModel {
    with(&app, &state, "Ungroup", |s| s.ungroup(&row))
}

#[tauri::command]
pub fn set_onion(
    app: AppHandle,
    state: State<'_, AppState>,
    on: bool,
    before: u32,
    after: u32,
    opacity: f64,
) -> ViewModel {
    with(&app, &state, "Onion skin", |s| {
        s.set_onion(on, before, after, opacity);
        Ok(())
    })
}
