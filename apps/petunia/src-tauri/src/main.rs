//! Petunia editor shell: a Tauri window around `petunia_editor`.
//!
//! The webview only renders the ViewModel and forwards input; all editor
//! logic lives in the headless `petunia_editor` crate.

// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod dope_commands;

use std::sync::Mutex;

use petunia_editor::session::EditorSession;
use tauri::{Emitter, WindowEvent};

/// The one editor session. Never hold the lock across a native dialog.
pub struct AppState(pub Mutex<EditorSession>);

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState(Mutex::new(EditorSession::new())))
        .register_uri_scheme_protocol("petunia", |ctx, request| {
            use tauri::Manager;
            use tauri::http::{Response, StatusCode, header};
            // `petunia://localhost/<epoch>/<asset id>`: the PNG bytes of one sprite image.
            let asset = request
                .uri()
                .path()
                .rsplit('/')
                .next()
                .unwrap_or("")
                .to_string();
            let png = {
                let state = ctx.app_handle().state::<AppState>();
                let s = commands::lock(&state);
                s.image_png(&asset)
            };
            let builder = Response::builder().header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*");
            match png {
                Some(bytes) => builder
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "image/png")
                    .header(header::CACHE_CONTROL, "no-store")
                    .body(bytes),
                None => builder.status(StatusCode::NOT_FOUND).body(Vec::new()),
            }
            .unwrap_or_else(|_| Response::new(Vec::new()))
        })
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
            commands::set_mode,
            commands::set_auto_key,
            commands::tick,
            commands::play,
            commands::pause,
            commands::set_frame,
            commands::step_frame,
            commands::jump,
            commands::set_loop,
            commands::new_clip,
            commands::delete_clip,
            commands::rename_clip,
            commands::select_clip,
            commands::set_clip_length,
            commands::insert_key,
            commands::delete_key,
            commands::add_ik,
            commands::remove_ik,
            commands::set_ik,
            commands::bake_ik,
            commands::set_flip,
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
            dope_commands::dope_select,
            dope_commands::dope_select_all,
            dope_commands::dope_clear_selection,
            dope_commands::dope_move,
            dope_commands::dope_duplicate,
            dope_commands::dope_delete,
            dope_commands::dope_set_cel,
            dope_commands::dope_unlink,
            dope_commands::dope_frame_duration,
            dope_commands::dope_add_frame,
            dope_commands::dope_remove_frame,
            dope_commands::layer_toggle,
            dope_commands::select_layer,
            dope_commands::set_layer_opacity,
            dope_commands::set_layer_blend,
            dope_commands::rename_layer,
            dope_commands::move_layer,
            dope_commands::new_group,
            dope_commands::ungroup,
            dope_commands::set_onion,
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
