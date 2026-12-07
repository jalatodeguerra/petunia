//! Petunia editor shell: a Tauri window around `petunia_editor`.
//!
//! The webview only renders the ViewModel and forwards input; all editor
//! logic lives in the headless `petunia_editor` crate.

// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;

use std::sync::Mutex;

use petunia_editor::session::EditorSession;
use tauri::{Emitter, WindowEvent};

/// The one editor session. Never hold the lock across a native dialog.
pub struct AppState(pub Mutex<EditorSession>);

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState(Mutex::new(EditorSession::new())))
        .invoke_handler(tauri::generate_handler![
            commands::get_view,
            commands::resize,
            commands::input,
            commands::select_bone,
            commands::add_bone,
            commands::select_all,
            commands::deselect_all,
            commands::frame_all,
            commands::undo,
            commands::redo,
            commands::set_pixel_mode,
            commands::set_project_type,
            commands::set_project_name,
            commands::start_modal,
            commands::edit_begin,
            commands::edit_end,
            commands::set_bone_field,
            commands::new_project,
            commands::open_project,
            commands::save,
            commands::save_as,
            commands::save_as_overwrite,
            commands::quit,
        ])
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                use tauri::Manager;
                let state = window.state::<AppState>();
                let dirty = {
                    let mut s = commands::lock(&state);
                    // Finish any running operation, as the old shell did.
                    s.end_gesture();
                    if s.editor.modal.is_some() {
                        s.editor.cancel_modal();
                    }
                    s.editor.is_dirty()
                };
                if dirty {
                    api.prevent_close();
                    let _ = window.emit("close-requested", ());
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running the Petunia editor");
}
