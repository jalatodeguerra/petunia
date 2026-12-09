//! The one Tauri command of the P2 panels (graph editor, skins, events, constraints, masks,
//! mix tracks, bone collections, layer clip and draw order). The action is a tagged JSON
//! object (`petunia_editor::panels::PanelAction`); the command runs it on the session and
//! returns the new ViewModel like every other command. An error goes to the status line.

use petunia_editor::panels::PanelAction;
use petunia_editor::view::ViewModel;
use tauri::{AppHandle, State};

use crate::AppState;
use crate::commands::{finish, lock};

#[tauri::command]
pub fn panel_action(app: AppHandle, state: State<'_, AppState>, action: PanelAction) -> ViewModel {
    let mut s = lock(&state);
    if let Err(e) = s.panel(action) {
        s.editor.message = format!("Panel action failed: {e}");
    }
    finish(&app, &s)
}
