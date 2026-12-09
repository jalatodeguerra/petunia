//! Petunia editor shell: a Tauri window around `petunia_editor`.
//!
//! The webview only renders the ViewModel and forwards input; all editor
//! logic lives in the headless `petunia_editor` crate.

// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod dope_commands;
mod mesh_commands;
mod paint_commands;
mod panel_commands;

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
            panel_commands::panel_action,
            commands::import_file,
            commands::export_settings,
            commands::set_import_origin,
            commands::run_export,
            commands::set_source_live,
            commands::reload_source,
            commands::rescan_sources,
            commands::resolve_recovery,
            mesh_commands::mesh_set_mode,
            mesh_commands::mesh_convert,
            mesh_commands::mesh_set_generate,
            mesh_commands::mesh_retriangulate,
            mesh_commands::mesh_delete_vertices,
            mesh_commands::mesh_select,
            mesh_commands::mesh_bind,
            mesh_commands::mesh_auto_weights,
            mesh_commands::mesh_set_auto_options,
            mesh_commands::mesh_reset_weights,
            mesh_commands::mesh_set_brush,
            mesh_commands::mesh_toggle_lock,
            mesh_commands::mesh_hitbox_start,
            mesh_commands::mesh_hitbox_finish,
            mesh_commands::mesh_hitbox_cancel,
            mesh_commands::mesh_hitbox_select,
            mesh_commands::mesh_hitbox_delete,
            mesh_commands::mesh_show_hitboxes,
            paint_commands::paint_begin,
            paint_commands::paint_points,
            paint_commands::paint_end,
            paint_commands::paint_cancel,
            paint_commands::paint_image,
            paint_commands::paint_convert,
            paint_commands::paint_set_tool,
            paint_commands::paint_set_option,
            paint_commands::paint_set_color,
            paint_commands::paint_swap_colors,
            paint_commands::paint_default_colors,
            paint_commands::paint_deselect,
            paint_commands::palette_select,
            paint_commands::palette_new,
            paint_commands::palette_remove,
            paint_commands::palette_rename,
            paint_commands::palette_add_color,
            paint_commands::palette_remove_color,
            paint_commands::palette_pick,
            paint_commands::palette_import,
            paint_commands::palette_export,
        ])
        .setup(|app| {
            use tauri::Manager;
            // Untitled projects are snapshotted here; a crash leaves them for the next start.
            let root = app.path().app_data_dir().ok().map(|d| d.join("autosave"));
            {
                let state = app.state::<AppState>();
                let mut s = commands::lock(&state);
                if let Some(root) = root {
                    s.set_autosave_root(root);
                    s.check_startup_recovery();
                }
            }
            // The pump: due live reloads, journal flushes, snapshots. Pushes the new view to
            // the webview only when something it shows changed.
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    let state = handle.state::<AppState>();
                    let view = {
                        let mut s = match state.0.try_lock() {
                            Ok(s) => s,
                            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
                            Err(std::sync::TryLockError::WouldBlock) => continue,
                        };
                        if !s.poll() {
                            continue;
                        }
                        commands::finish(&handle, &s)
                    };
                    let _ = handle.emit("view-updated", view);
                }
            });
            Ok(())
        })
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
                    // Whatever happens next, the journal must hold everything up to now.
                    s.flush_pending();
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
