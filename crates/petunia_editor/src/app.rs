//! Bevy glue: window, egui plugin and the one UI system.

use bevy::prelude::*;
use bevy::window::{PrimaryWindow, WindowCloseRequested};
use bevy_egui::{EguiContexts, EguiPlugin, EguiPrimaryContextPass};

use crate::editor::Editor;
use crate::ui::{self, UiState};

/// Editor state as a non-send resource: it keeps the UI (and native file
/// dialogs) on the main thread, which macOS requires.
pub struct EditorApp {
    pub editor: Editor,
    pub ui: UiState,
}

pub fn run() {
    App::new()
        .insert_resource(ClearColor(Color::srgb(0.12, 0.12, 0.13)))
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            // Closing goes through the unsaved-changes dialog (see `ui_system`).
            close_when_requested: false,
            primary_window: Some(Window {
                title: "Petunia".into(),
                resolution: (1400, 860).into(),
                ..default()
            }),
            ..default()
        }))
        .add_plugins(EguiPlugin::default())
        .insert_non_send(EditorApp {
            editor: Editor::new_project(),
            ui: UiState::default(),
        })
        .add_systems(Startup, |mut commands: Commands| {
            commands.spawn(Camera2d);
        })
        .add_systems(EguiPrimaryContextPass, ui_system)
        .add_systems(Update, window_title_system)
        .run();
}

fn ui_system(
    mut contexts: EguiContexts,
    mut app: NonSendMut<EditorApp>,
    mut close: MessageReader<WindowCloseRequested>,
    mut exit: MessageWriter<AppExit>,
) -> Result {
    let ctx = contexts.ctx_mut()?;
    let app = &mut *app;
    if close.read().count() > 0 {
        ui::request_close(&mut app.editor, &mut app.ui);
    }
    ui::draw(ctx, &mut app.editor, &mut app.ui);
    if app.ui.quit {
        exit.write(AppExit::Success);
    }
    Ok(())
}

fn window_title_system(
    app: NonSend<EditorApp>,
    mut window: Single<&mut Window, With<PrimaryWindow>>,
) {
    let title = app.editor.title();
    if window.title != title {
        window.title = title;
    }
}
