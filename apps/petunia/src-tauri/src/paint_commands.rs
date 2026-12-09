//! Tauri commands of Paint mode. Strokes return their dirty tiles as raw bytes
//! (`tauri::ipc::Response`, layout in `petunia_editor::paint_wire`), never JSON; every other
//! command mutates the session and returns the new ViewModel like the commands in `commands.rs`.

use petunia_editor::paint_mode::{BeginInfo, PaintTool};
use petunia_editor::paint_wire::TilePayload;
use petunia_editor::session::EditorSession;
use petunia_editor::view::ViewModel;
use tauri::ipc::Response;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::AppState;
use crate::commands::{finish, lock};

fn raw(p: TilePayload) -> Response {
    Response::new(p.encode())
}

/// Start a stroke. `x`, `y` are viewport CSS pixels like every pointer event.
#[tauri::command]
pub fn paint_begin(
    state: State<'_, AppState>,
    x: f32,
    y: f32,
    pressure: f32,
    shift: bool,
    alt: bool,
    ctrl: bool,
) -> BeginInfo {
    let mut s = lock(&state);
    s.end_gesture();
    s.editor
        .paint_begin_at(x, y, pressure.clamp(0.0, 1.0), shift, alt, ctrl)
}

/// More samples of the running stroke: `[x, y, pressure]` triples, oldest first.
#[tauri::command]
pub fn paint_points(state: State<'_, AppState>, points: Vec<[f32; 3]>) -> Response {
    raw(lock(&state).editor.paint_points(&points))
}

/// Finish the stroke (optionally with a last sample): one undo step.
#[tauri::command]
pub fn paint_end(state: State<'_, AppState>, last: Option<[f32; 3]>) -> Response {
    raw(lock(&state).editor.paint_end(last))
}

#[tauri::command]
pub fn paint_cancel(state: State<'_, AppState>) -> Response {
    raw(lock(&state).editor.paint_cancel())
}

/// Every tile of a drawn image (hex id), as a full-image payload.
#[tauri::command]
pub fn paint_image(state: State<'_, AppState>, image: String) -> Result<Response, String> {
    let id = petunia_editor::paint_mode::parse_image_id(&image)?;
    Ok(raw(lock(&state).editor.paint_image_payload(id)))
}

macro_rules! view_cmd {
    ($name:ident ($($arg:ident : $ty:ty),*) |$s:ident| $body:expr) => {
        #[tauri::command]
        pub fn $name(app: AppHandle, state: State<'_, AppState>, $($arg: $ty),*) -> ViewModel {
            let mut $s = lock(&state);
            $s.end_gesture();
            #[allow(clippy::redundant_closure_call)]
            let r: Result<(), String> = (|| $body)();
            if let Err(e) = r {
                $s.editor.message = format!("{} failed: {e}", stringify!($name));
            }
            finish(&app, &$s)
        }
    };
}

fn with_editor(
    s: &mut EditorSession,
    f: impl FnOnce(&mut petunia_editor::editor::Editor),
) -> Result<(), String> {
    f(&mut s.editor);
    Ok(())
}

view_cmd!(paint_convert() | s | s.editor.paint_convert());
view_cmd!(paint_set_tool(tool: String) |s| {
    let t = PaintTool::from_name(&tool).ok_or_else(|| format!("unknown tool {tool:?}"))?;
    with_editor(&mut s, |e| e.paint_set_tool(t))
});
view_cmd!(paint_set_option(key: String, value: f64) |s| s.editor.paint_set_option(&key, value));
view_cmd!(paint_set_color(which: String, rgba: [u8; 4], remember: bool) |s| {
    s.editor.paint_set_color(&which, rgba, remember)
});
view_cmd!(paint_swap_colors() | s | with_editor(&mut s, |e| e.paint_swap_colors()));
view_cmd!(paint_default_colors() | s | with_editor(&mut s, |e| e.paint_default_colors()));
view_cmd!(paint_deselect() | s | with_editor(&mut s, |e| e.paint_deselect()));
view_cmd!(palette_select(index: usize) |s| with_editor(&mut s, |e| e.palette_select(index)));
view_cmd!(palette_new(name: String, from_recent: bool) |s| {
    let colors = if from_recent {
        s.editor.paint.colors.recent.clone()
    } else {
        Vec::new()
    };
    s.editor.palette_new(&name, &colors)
});
view_cmd!(palette_remove(index: usize) |s| s.editor.palette_remove(index));
view_cmd!(palette_rename(index: usize, name: String) |s| s.editor.palette_rename(index, &name));
view_cmd!(palette_add_color(index: usize, rgba: [u8; 4]) |s| s.editor.palette_add_color(index, rgba));
view_cmd!(palette_remove_color(index: usize, color: usize) |s| s.editor.palette_remove_color(index, color));
view_cmd!(palette_pick(index: usize, color: usize, background: bool) |s| {
    with_editor(&mut s, |e| e.palette_pick(index, color, background))
});

/// A debug-build shortcut for scripted checks (never in release builds).
#[cfg(debug_assertions)]
fn dev_path(var: &str) -> Option<std::path::PathBuf> {
    std::env::var_os(var).map(std::path::PathBuf::from)
}
#[cfg(not(debug_assertions))]
fn dev_path(_var: &str) -> Option<std::path::PathBuf> {
    None
}

/// Native file picker (off the session lock), then add the file's colours as a palette.
/// `PETUNIA_PALETTE` names a file to load without a dialog (for scripted runs).
#[tauri::command]
pub async fn palette_import(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<ViewModel, String> {
    let picked = match dev_path("PETUNIA_PALETTE") {
        Some(p) => Some(p),
        None => app
            .dialog()
            .file()
            .set_title("Load palette")
            .add_filter("Palette", &["gpl", "json"])
            .blocking_pick_file()
            .and_then(|p| p.into_path().ok()),
    };
    let mut s = lock(&state);
    if let Some(file) = picked {
        let path = file.to_string_lossy().into_owned();
        let r = std::fs::read_to_string(&file)
            .map_err(|e| e.to_string())
            .and_then(|text| s.editor.palette_import(&path, &text));
        if let Err(e) = r {
            s.editor.message = format!("Load palette failed: {e}");
        }
    }
    Ok(finish(&app, &s))
}

/// Native save dialog (`.gpl` or `.json` by extension), then write palette `index`.
#[tauri::command]
pub async fn palette_export(
    app: AppHandle,
    state: State<'_, AppState>,
    index: usize,
) -> Result<ViewModel, String> {
    let picked = app
        .dialog()
        .file()
        .set_title("Save palette")
        .add_filter("GIMP palette", &["gpl"])
        .add_filter("JSON palette", &["json"])
        .blocking_save_file()
        .and_then(|p| p.into_path().ok());
    let mut s = lock(&state);
    if let Some(file) = picked {
        let path = file.to_string_lossy().into_owned();
        let r = s
            .editor
            .palette_export(index, &path)
            .and_then(|text| std::fs::write(&file, text).map_err(|e| e.to_string()));
        s.editor.message = match r {
            Ok(()) => format!("Saved palette to {path}"),
            Err(e) => format!("Save palette failed: {e}"),
        };
    }
    Ok(finish(&app, &s))
}
