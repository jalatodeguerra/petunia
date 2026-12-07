//! egui glue: docking layout, panels, viewport painting and event translation.
//!
//! Everything here is a thin layer over [`Editor`]. All document edits go
//! through `Editor` methods (commands); drawing only reads the document.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use bevy_egui::egui::{self, Color32, Pos2, Rect, Sense, Shape, Stroke, Ui};
use egui_dock::{DockArea, DockState, NodeIndex, Style, TabViewer};
use glam::Vec2;
use petunia_core::id::BoneId;
use petunia_core::math::{InheritMode, Transform2D};
use petunia_core::skeleton::{LayerNode, Skeleton};

use crate::camera::grid_step;
use crate::editor::{Editor, Request, ViewRect};
use crate::gesture::{Gesture, Step};
use crate::input::{Button, InputEvent, InputRouter, Key, Mods, RouterCtx};
use crate::pose::{WorldPoses, bone_segment};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tab {
    Viewport,
    Outliner,
    Properties,
    Timeline,
}

impl Tab {
    fn title(self) -> &'static str {
        match self {
            Tab::Viewport => "Viewport",
            Tab::Outliner => "Outliner",
            Tab::Properties => "Properties",
            Tab::Timeline => "Timeline",
        }
    }
}

/// Destructive actions that ask before discarding unsaved changes.
#[derive(Clone, Debug)]
enum Pending {
    New,
    Open,
    /// Close the window.
    Quit,
    /// Save As into a folder that already holds files (deletes stale project files there).
    Overwrite(PathBuf, String),
}

/// UI-only state (never part of the document).
pub struct UiState {
    dock: DockState<Tab>,
    router: InputRouter,
    last_cursor: Vec2,
    viewport_hovered: bool,
    frame_pending: bool,
    /// Owner of the open Properties edit transaction (drag or text edit in progress).
    gesture: Gesture<egui::Id>,
    confirm: Option<Pending>,
    /// Set once the user agreed to close the window; the app then exits.
    pub quit: bool,
}

impl Default for UiState {
    fn default() -> Self {
        let mut dock = DockState::new(vec![Tab::Viewport]);
        let tree = dock.main_surface_mut();
        let [center, _right] = tree.split_right(NodeIndex::root(), 0.78, vec![Tab::Properties]);
        let [center, _left] = tree.split_left(center, 0.2, vec![Tab::Outliner]);
        let [_center, _bottom] = tree.split_below(center, 0.75, vec![Tab::Timeline]);
        Self {
            dock,
            router: InputRouter::new(),
            last_cursor: Vec2::ZERO,
            viewport_hovered: false,
            frame_pending: true,
            gesture: Gesture::default(),
            confirm: None,
            quit: false,
        }
    }
}

struct Viewer<'a> {
    editor: &'a mut Editor,
    hovered: &'a mut bool,
    editing: &'a mut Gesture<egui::Id>,
}

impl TabViewer for Viewer<'_> {
    type Tab = Tab;

    fn id(&mut self, tab: &mut Tab) -> egui::Id {
        egui::Id::new(("petunia_tab", *tab))
    }

    fn title(&mut self, tab: &mut Tab) -> egui::WidgetText {
        tab.title().into()
    }

    fn closeable(&mut self, _tab: &mut Tab) -> bool {
        false
    }

    fn scroll_bars(&self, tab: &Tab) -> [bool; 2] {
        if *tab == Tab::Viewport {
            [false, false]
        } else {
            [true, true]
        }
    }

    fn ui(&mut self, ui: &mut Ui, tab: &mut Tab) {
        match tab {
            Tab::Viewport => *self.hovered = viewport_ui(ui, self.editor),
            Tab::Outliner => outliner_ui(ui, self.editor, self.editing),
            Tab::Properties => properties_ui(ui, self.editor, self.editing),
            Tab::Timeline => {
                ui.add_space(6.0);
                ui.weak("Timeline arrives in P1 (dope sheet, layer rows and cels).");
            }
        }
    }
}

/// Commit an open Properties transaction (so a later command does not join it).
fn end_gesture(editor: &mut Editor, gesture: &mut Gesture<egui::Id>) {
    if gesture.force_end() {
        editor.end_edit();
    }
}

/// The window was asked to close: finish any running operation and ask
/// before discarding unsaved changes.
pub fn request_close(editor: &mut Editor, state: &mut UiState) {
    end_gesture(editor, &mut state.gesture);
    if editor.modal.is_some() {
        editor.cancel_modal();
    }
    ask_or_do(editor, state, Pending::Quit);
}

/// Run one frame of UI. Returns nothing; the editor is mutated through commands.
pub fn draw(ctx: &egui::Context, editor: &mut Editor, state: &mut UiState) {
    let mut root = Ui::new(
        ctx.clone(),
        "petunia_root".into(),
        egui::UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(ctx.viewport_rect()),
    );

    let mut request = None;
    egui::Panel::top("menu_bar").show(&mut root, |ui| {
        request = menu_bar(ui, editor, state);
    });
    egui::Panel::bottom("status_bar").show(&mut root, |ui| {
        ui.horizontal(|ui| {
            let text = editor.status_text();
            if editor.modal.is_some() {
                ui.colored_label(Color32::from_rgb(255, 190, 90), text);
            } else {
                ui.label(text);
            }
            if let Some(why) = &editor.read_only {
                ui.colored_label(
                    Color32::from_rgb(235, 90, 90),
                    format!("READ-ONLY ({why}): Save As to write a copy"),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.weak(format!(
                    "{}  zoom {:.1}x{}",
                    if editor.is_dirty() {
                        "modified"
                    } else {
                        "saved"
                    },
                    editor.camera.scale,
                    if editor.doc.settings.pixel_mode {
                        "  pixel"
                    } else {
                        ""
                    },
                ));
            });
        });
    });
    let mut hovered = false;
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(&mut root, |ui| {
            let mut viewer = Viewer {
                editor,
                hovered: &mut hovered,
                editing: &mut state.gesture,
            };
            let style = Style::from_egui(ui.style().as_ref());
            DockArea::new(&mut state.dock)
                .style(style)
                .show_inside(ui, &mut viewer);
        });
    state.viewport_hovered = hovered;
    // A field that stopped being drawn (tab switched) loses focus silently.
    let (focused, dragged) = (ctx.memory(|m| m.focused()), ctx.dragged_id());
    if state
        .gesture
        .sweep(|id| focused == Some(id) || dragged == Some(id))
    {
        editor.end_edit();
    }

    if state.frame_pending {
        editor.frame_all();
        state.frame_pending = false;
    }

    confirm_dialog(ctx, editor, state);

    // Input routing happens once, after the UI, so egui focus state is current.
    if let Some(r) = route_input(ctx, editor, state) {
        request = Some(r);
    }
    if let Some(Request::SaveAs) = request {
        save_as_dialog(editor, state);
    }
}

fn menu_bar(ui: &mut Ui, editor: &mut Editor, state: &mut UiState) -> Option<Request> {
    let mut request = None;
    let idle = editor.modal.is_none();
    egui::MenuBar::new().ui(ui, |ui| {
        ui.menu_button("File", |ui| {
            ui.add_enabled_ui(idle, |ui| {
                if ui.button("New").clicked() {
                    end_gesture(editor, &mut state.gesture);
                    ui.close();
                    ask_or_do(editor, state, Pending::New);
                }
                if ui.button("Open Folder...").clicked() {
                    end_gesture(editor, &mut state.gesture);
                    ui.close();
                    ask_or_do(editor, state, Pending::Open);
                }
                if ui.button("Save    Ctrl+S").clicked() {
                    end_gesture(editor, &mut state.gesture);
                    ui.close();
                    request = editor.apply_action(crate::input::Action::Save, state.last_cursor);
                }
                if ui.button("Save As...    Ctrl+Shift+S").clicked() {
                    end_gesture(editor, &mut state.gesture);
                    ui.close();
                    request = Some(Request::SaveAs);
                }
            });
        });
        ui.menu_button("Edit", |ui| {
            if ui
                .add_enabled(
                    editor.history.can_undo(),
                    egui::Button::new("Undo    Ctrl+Z"),
                )
                .clicked()
            {
                end_gesture(editor, &mut state.gesture);
                editor.undo();
                ui.close();
            }
            if ui
                .add_enabled(
                    editor.history.can_redo(),
                    egui::Button::new("Redo    Ctrl+Shift+Z"),
                )
                .clicked()
            {
                end_gesture(editor, &mut state.gesture);
                editor.redo();
                ui.close();
            }
            ui.separator();
            if ui
                .add_enabled(idle, egui::Button::new("Add Bone"))
                .clicked()
            {
                end_gesture(editor, &mut state.gesture);
                editor.add_bone();
                ui.close();
            }
            if ui.button("Select All    A").clicked() {
                end_gesture(editor, &mut state.gesture);
                editor.select_all();
                ui.close();
            }
        });
        ui.menu_button("View", |ui| {
            if ui.button("Frame All    Home").clicked() {
                editor.frame_all();
                ui.close();
            }
            let mut pixel = editor.doc.settings.pixel_mode;
            if ui.checkbox(&mut pixel, "Pixel mode").changed() && idle {
                end_gesture(editor, &mut state.gesture);
                editor.set_pixel_mode(pixel);
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.strong(editor.title());
        });
    });
    request
}

fn ask_or_do(editor: &mut Editor, state: &mut UiState, what: Pending) {
    if editor.is_dirty() && !matches!(what, Pending::Overwrite(..)) {
        state.confirm = Some(what);
    } else {
        perform(editor, state, what);
    }
}

fn perform(editor: &mut Editor, state: &mut UiState, what: Pending) {
    match what {
        Pending::Quit => state.quit = true,
        Pending::Overwrite(dir, _) => {
            if let Err(e) = editor.save_to_overwriting(&dir) {
                editor.message = format!("Save failed: {e}");
            }
        }
        Pending::New => {
            *editor = Editor::new_project();
            state.frame_pending = true;
        }
        Pending::Open => {
            if let Some(dir) = rfd::FileDialog::new()
                .set_title("Open Petunia project folder")
                .pick_folder()
            {
                match Editor::open(&dir) {
                    Ok(e) => {
                        *editor = e;
                        state.frame_pending = true;
                    }
                    Err(msg) => editor.message = format!("Open failed: {msg}"),
                }
            }
        }
    }
}

fn confirm_dialog(ctx: &egui::Context, editor: &mut Editor, state: &mut UiState) {
    let Some(what) = state.confirm.clone() else {
        return;
    };
    let (title, text, yes) = match &what {
        Pending::Overwrite(_, why) => (
            "Overwrite folder?",
            format!("{why}. Overwrite it?"),
            "Overwrite",
        ),
        Pending::Quit => (
            "Unsaved changes",
            "Discard the changes to the current project and quit?".to_string(),
            "Discard",
        ),
        _ => (
            "Unsaved changes",
            "Discard the changes to the current project?".to_string(),
            "Discard",
        ),
    };
    let mut choice = None;
    egui::Window::new(title)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.label(text);
            ui.horizontal(|ui| {
                if ui.button(yes).clicked() {
                    choice = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(false);
                }
            });
        });
    match choice {
        Some(true) => {
            state.confirm = None;
            perform(editor, state, what);
        }
        Some(false) => state.confirm = None,
        None => {}
    }
}

fn save_as_dialog(editor: &mut Editor, state: &mut UiState) {
    let dir: Option<PathBuf> = rfd::FileDialog::new()
        .set_title("Save Petunia project folder")
        .pick_folder();
    let Some(dir) = dir else { return };
    if let Some(why) = editor.save_conflict(&dir) {
        state.confirm = Some(Pending::Overwrite(dir, why));
        return;
    }
    if let Err(e) = editor.save_to(&dir) {
        editor.message = format!("Save failed: {e}");
    }
}

// ---------------------------------------------------------------- input

fn to_vec(p: Pos2) -> Vec2 {
    Vec2::new(p.x, p.y)
}

fn mods_from(m: &egui::Modifiers) -> Mods {
    Mods {
        ctrl: m.command,
        shift: m.shift,
        alt: m.alt,
    }
}

fn key_from(k: egui::Key) -> Key {
    match k {
        egui::Key::Enter => Key::Enter,
        egui::Key::Escape => Key::Escape,
        egui::Key::Backspace => Key::Backspace,
        egui::Key::Delete => Key::Delete,
        egui::Key::Home => Key::Home,
        other => {
            let name = other.name();
            let mut chars = name.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if c.is_ascii_alphabetic() => Key::Char(c.to_ascii_lowercase()),
                _ => Key::Other,
            }
        }
    }
}

fn translate(ev: &egui::Event, ctx: &egui::Context) -> Vec<InputEvent> {
    match ev {
        egui::Event::Key {
            key,
            pressed: true,
            repeat,
            modifiers,
            ..
        } => {
            let k = key_from(*key);
            if *repeat && k != Key::Backspace {
                return vec![];
            }
            vec![InputEvent::Key {
                key: k,
                mods: mods_from(modifiers),
            }]
        }
        egui::Event::PointerGone => vec![InputEvent::PointerGone],
        egui::Event::WindowFocused(false) => vec![InputEvent::FocusLost],
        egui::Event::Text(t) => t.chars().map(InputEvent::Text).collect(),
        egui::Event::PointerMoved(p) => vec![InputEvent::PointerMoved(to_vec(*p))],
        egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        } => {
            let b = match button {
                egui::PointerButton::Primary => Button::Left,
                egui::PointerButton::Secondary => Button::Right,
                egui::PointerButton::Middle => Button::Middle,
                _ => return vec![],
            };
            vec![InputEvent::Button {
                button: b,
                pressed: *pressed,
                pos: to_vec(*pos),
                mods: mods_from(modifiers),
            }]
        }
        egui::Event::MouseWheel { unit, delta, .. } => {
            let amount = match unit {
                egui::MouseWheelUnit::Line => delta.y,
                egui::MouseWheelUnit::Page => delta.y * 10.0,
                egui::MouseWheelUnit::Point => delta.y / 40.0,
            };
            let pos = ctx.pointer_latest_pos().map_or(Vec2::ZERO, to_vec);
            vec![InputEvent::Wheel { amount, pos }]
        }
        _ => vec![],
    }
}

/// The single place that decides who gets input (see [`crate::input`]).
fn route_input(ctx: &egui::Context, editor: &mut Editor, state: &mut UiState) -> Option<Request> {
    let events = ctx.input(|i| i.events.clone());
    let text_focus = ctx.egui_wants_keyboard_input();
    let mut request = None;
    for ev in &events {
        for ie in translate(ev, ctx) {
            if let InputEvent::PointerMoved(p) | InputEvent::Button { pos: p, .. } = ie {
                state.last_cursor = p;
            }
            let rctx = RouterCtx {
                text_focus,
                pointer_in_viewport: state.viewport_hovered,
                modal: editor.modal_op(),
            };
            let action = state.router.route(&ie, &rctx);
            if action.is_some() {
                end_gesture(editor, &mut state.gesture);
            }
            if let Some(action) = action
                && let Some(r) = editor.apply_action(action, state.last_cursor)
            {
                request = Some(r);
            }
        }
    }
    request
}

// ---------------------------------------------------------------- viewport

fn p2(v: Vec2) -> Pos2 {
    Pos2::new(v.x, v.y)
}

fn viewport_ui(ui: &mut Ui, editor: &mut Editor) -> bool {
    let rect = ui.available_rect_before_wrap();
    let resp = ui.allocate_rect(rect, Sense::click_and_drag());
    editor.view = ViewRect {
        center: to_vec(rect.center()),
        size: Vec2::new(rect.width(), rect.height()),
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, Color32::from_rgb(38, 38, 42));
    draw_grid(&painter, editor, rect);
    draw_bones(&painter, editor);
    draw_modal_guides(&painter, editor);
    if resp.hovered() {
        painter.text(
            rect.left_bottom() + egui::vec2(8.0, -6.0),
            egui::Align2::LEFT_BOTTOM,
            "G grab  R rotate  S scale  X/Y axis  A select all  Home frame  MMB pan  wheel zoom",
            egui::FontId::proportional(11.0),
            Color32::from_gray(120),
        );
    }
    resp.hovered()
}

fn draw_grid(painter: &egui::Painter, editor: &Editor, rect: Rect) {
    let cam = &editor.camera;
    let c = editor.view.center;
    let step = grid_step(cam.scale, 14.0);
    let tl = cam.screen_to_world(to_vec(rect.left_top()), c);
    let br = cam.screen_to_world(to_vec(rect.right_bottom()), c);
    let (x0, x1) = (tl.x.min(br.x), tl.x.max(br.x));
    let (y0, y1) = (tl.y.min(br.y), tl.y.max(br.y));
    let major = step * 5.0;
    let line = |a: Vec2, b: Vec2, col: Color32, w: f32| {
        painter.line_segment(
            [p2(cam.world_to_screen(a, c)), p2(cam.world_to_screen(b, c))],
            Stroke::new(w, col),
        );
    };
    let n = |lo: f32, hi: f32| ((lo / step).floor() as i64, (hi / step).ceil() as i64);
    let (i0, i1) = n(x0, x1);
    for i in i0..=i1.min(i0 + 400) {
        let x = i as f32 * step;
        let is_major = (x / major).fract().abs() < 1e-4 || (x / major).fract().abs() > 1.0 - 1e-4;
        let col = if is_major {
            Color32::from_gray(62)
        } else {
            Color32::from_gray(48)
        };
        line(Vec2::new(x, y0), Vec2::new(x, y1), col, 1.0);
    }
    let (j0, j1) = n(y0, y1);
    for j in j0..=j1.min(j0 + 400) {
        let y = j as f32 * step;
        let is_major = (y / major).fract().abs() < 1e-4 || (y / major).fract().abs() > 1.0 - 1e-4;
        let col = if is_major {
            Color32::from_gray(62)
        } else {
            Color32::from_gray(48)
        };
        line(Vec2::new(x0, y), Vec2::new(x1, y), col, 1.0);
    }
    // Axes: +X red, +Y green (Y up).
    line(
        Vec2::new(x0, 0.0),
        Vec2::new(x1, 0.0),
        Color32::from_rgb(150, 60, 60),
        1.5,
    );
    line(
        Vec2::new(0.0, y0),
        Vec2::new(0.0, y1),
        Color32::from_rgb(70, 140, 70),
        1.5,
    );
}

/// Spine/Blender-like tapered bone outline in screen space.
fn bone_outline(head: Vec2, tail: Vec2) -> Vec<Pos2> {
    let d = tail - head;
    let len = d.length();
    if len < 1.0 {
        return Vec::new();
    }
    let dir = d / len;
    let n = Vec2::new(-dir.y, dir.x);
    let w = (len * 0.14).clamp(3.0, 10.0);
    let mid = head + d * 0.18;
    vec![p2(head), p2(mid + n * w), p2(tail), p2(mid - n * w)]
}

fn draw_bones(painter: &egui::Painter, editor: &Editor) {
    let Some(sk) = editor.skeleton() else { return };
    let poses: WorldPoses = editor.poses();
    let cam = &editor.camera;
    let c = editor.view.center;
    // Draw unselected first so selection stays on top.
    for pass in [false, true] {
        for (&id, pose) in &poses {
            let selected = editor.selection.contains(id);
            if selected != pass {
                continue;
            }
            let Some((h, t)) = bone_segment(sk, pose, id) else {
                continue;
            };
            let (hs, ts) = (cam.world_to_screen(h, c), cam.world_to_screen(t, c));
            let active = editor.selection.active == Some(id);
            let (fill, edge) = match (selected, active) {
                (true, true) => (Color32::from_rgb(255, 170, 60), Color32::WHITE),
                (true, false) => (Color32::from_rgb(220, 120, 40), Color32::from_gray(230)),
                _ => (Color32::from_rgb(110, 140, 190), Color32::from_gray(25)),
            };
            let outline = bone_outline(hs, ts);
            if outline.is_empty() {
                painter.circle_filled(p2(hs), 5.0, fill);
            } else {
                painter.add(Shape::convex_polygon(outline, fill, Stroke::new(1.0, edge)));
            }
            painter.circle_filled(p2(hs), 3.5, edge);
            painter.circle_stroke(p2(hs), 3.5, Stroke::new(1.0, Color32::BLACK));
            if selected {
                painter.text(
                    p2(hs) + egui::vec2(6.0, -6.0),
                    egui::Align2::LEFT_BOTTOM,
                    sk.bones.get(&id).map_or("?", |b| b.name.as_str()),
                    egui::FontId::proportional(11.0),
                    Color32::WHITE,
                );
            }
        }
    }
}

fn draw_modal_guides(painter: &egui::Painter, editor: &Editor) {
    let Some(m) = &editor.modal else { return };
    let cam = &editor.camera;
    let c = editor.view.center;
    let pivot = p2(cam.world_to_screen(m.pivot, c));
    let cursor = p2(cam.world_to_screen(m.cursor, c));
    let col = Color32::from_rgba_unmultiplied(255, 200, 100, 200);
    painter.circle_stroke(pivot, 5.0, Stroke::new(1.5, col));
    painter.line_segment([pivot, cursor], Stroke::new(1.0, col));
}

// ---------------------------------------------------------------- outliner

fn outliner_ui(ui: &mut Ui, editor: &mut Editor, gesture: &mut Gesture<egui::Id>) {
    let Some(sk) = editor.skeleton().cloned() else {
        return;
    };
    let shift = ui.input(|i| i.modifiers.shift);
    let idle = editor.modal.is_none();
    let mut clicked: Option<BoneId> = None;
    let tree = bone_tree(&sk);
    egui::CollapsingHeader::new("Bones")
        .default_open(true)
        .show(ui, |ui| {
            bone_node(ui, &sk, &tree, sk.root_bone, editor, &mut clicked);
        });
    egui::CollapsingHeader::new("Layers")
        .default_open(true)
        .show(ui, |ui| {
            if sk.layers.is_empty() {
                ui.weak("No layers");
            }
            layer_nodes(ui, &sk, &sk.layers, editor, &mut clicked);
        });
    ui.add_space(6.0);
    if ui
        .add_enabled(idle, egui::Button::new("+ Add Bone"))
        .clicked()
    {
        end_gesture(editor, gesture);
        editor.add_bone();
    }
    if let Some(b) = clicked {
        end_gesture(editor, gesture);
        if shift {
            editor.selection.toggle(b);
        } else {
            editor.selection.set_only(b);
        }
    }
}

/// Children of every bone reachable from the root, each bone listed once.
/// Damaged data (a parent cycle through the root) cannot make the outliner
/// recurse forever: a bone that was already reached is not listed again.
pub fn bone_tree(sk: &Skeleton) -> BTreeMap<BoneId, Vec<BoneId>> {
    let mut tree = BTreeMap::new();
    let mut seen = BTreeSet::from([sk.root_bone]);
    let mut stack = vec![sk.root_bone];
    while let Some(id) = stack.pop() {
        let mut kids = Vec::new();
        for c in sk.children(id) {
            if seen.insert(c) {
                kids.push(c);
                stack.push(c);
            }
        }
        tree.insert(id, kids);
    }
    tree
}

fn bone_node(
    ui: &mut Ui,
    sk: &Skeleton,
    tree: &BTreeMap<BoneId, Vec<BoneId>>,
    id: BoneId,
    editor: &Editor,
    clicked: &mut Option<BoneId>,
) {
    let Some(bone) = sk.bones.get(&id) else {
        return;
    };
    let selected = editor.selection.contains(id);
    let children = tree.get(&id).cloned().unwrap_or_default();
    if children.is_empty() {
        if ui.selectable_label(selected, &bone.name).clicked() {
            *clicked = Some(id);
        }
    } else {
        let state = egui::collapsing_header::CollapsingState::load_with_default_open(
            ui.ctx(),
            ui.make_persistent_id(("bone", id)),
            true,
        );
        state
            .show_header(ui, |ui| {
                if ui.selectable_label(selected, &bone.name).clicked() {
                    *clicked = Some(id);
                }
            })
            .body(|ui| {
                for c in children {
                    bone_node(ui, sk, tree, c, editor, clicked);
                }
            });
    }
}

fn layer_nodes(
    ui: &mut Ui,
    sk: &Skeleton,
    nodes: &[LayerNode],
    editor: &Editor,
    clicked: &mut Option<BoneId>,
) {
    // Front-most layer first, like Aseprite and Blender.
    for node in nodes.iter().rev() {
        match *node {
            LayerNode::Layer(s) => {
                if let Some(slot) = sk.slots.get(&s) {
                    let bone_name = sk.bones.get(&slot.bone).map_or("?", |b| b.name.as_str());
                    let selected = editor.selection.contains(slot.bone);
                    if ui
                        .selectable_label(selected, format!("{}  ({bone_name})", slot.name))
                        .clicked()
                    {
                        *clicked = Some(slot.bone);
                    }
                }
            }
            LayerNode::Group(g) => {
                if let Some(group) = sk.layer_groups.get(&g) {
                    egui::CollapsingHeader::new(&group.name)
                        .id_salt(("group", g))
                        .default_open(true)
                        .show(ui, |ui| {
                            layer_nodes(ui, sk, &group.children, editor, clicked);
                        });
                }
            }
        }
    }
}

// ---------------------------------------------------------------- properties

/// Drags and text edits of a Properties field are wrapped in one transaction,
/// so a whole gesture is a single undo step. The widget that started it owns
/// it (see [`Gesture`]); other fields and menu commands cannot join.
fn gesture(editing: &mut Gesture<egui::Id>, editor: &mut Editor, resp: &egui::Response) {
    if resp.drag_started() || resp.gained_focus() {
        match editing.start(resp.id) {
            Step::Begin => editor.begin_edit("Edit bone"),
            Step::Switch => {
                editor.end_edit();
                editor.begin_edit("Edit bone");
            }
            Step::Keep => {}
        }
    }
    // Callers apply `changed()` after this returns; the transaction stays open
    // until the gesture ends, which is handled by `finish_gesture`.
}

fn finish_gesture(editing: &mut Gesture<egui::Id>, editor: &mut Editor, resp: &egui::Response) {
    if (resp.drag_stopped() || resp.lost_focus()) && editing.stop(resp.id) {
        editor.end_edit();
    }
}

fn properties_ui(ui: &mut Ui, editor: &mut Editor, editing: &mut Gesture<egui::Id>) {
    let Some(sk) = editor.skeleton().cloned() else {
        return;
    };
    let n = editor.selection.bones.len();
    let Some(active) = editor.selection.active.filter(|b| sk.bones.contains_key(b)) else {
        ui.add_space(6.0);
        ui.weak("No bone selected");
        return;
    };
    if n > 1 {
        ui.weak(format!("{n} bones selected (showing the active one)"));
    }
    let Some((_, rest)) = editor.active_rest() else {
        return;
    };
    let Some(bone) = sk.bones.get(&active).cloned() else {
        return;
    };
    let enabled = editor.modal.is_none();
    ui.add_enabled_ui(enabled, |ui| {
        egui::CollapsingHeader::new("Bone")
            .default_open(true)
            .show(ui, |ui| {
                egui::Grid::new("bone_grid").num_columns(2).show(ui, |ui| {
                    ui.label("Name");
                    let mut name = bone.name.clone();
                    let resp = ui.text_edit_singleline(&mut name);
                    gesture(editing, editor, &resp);
                    if resp.changed() {
                        editor.rename_bone(active, name);
                    }
                    finish_gesture(editing, editor, &resp);
                    ui.end_row();

                    ui.label("Length");
                    let mut len = bone.length;
                    let resp = ui.add(
                        egui::DragValue::new(&mut len)
                            .speed(0.5)
                            .range(0.0..=f32::MAX),
                    );
                    gesture(editing, editor, &resp);
                    if resp.changed() {
                        editor.set_length(active, len);
                    }
                    finish_gesture(editing, editor, &resp);
                    ui.end_row();

                    ui.label("Inherit");
                    let mut mode = bone.inherit_mode;
                    egui::ComboBox::from_id_salt("inherit")
                        .selected_text(inherit_name(mode))
                        .show_ui(ui, |ui| {
                            for m in [
                                InheritMode::Normal,
                                InheritMode::OnlyTranslation,
                                InheritMode::NoRotationOrReflection,
                                InheritMode::NoScale,
                                InheritMode::NoScaleOrReflection,
                            ] {
                                ui.selectable_value(&mut mode, m, inherit_name(m));
                            }
                        });
                    if mode != bone.inherit_mode {
                        editor.set_inherit(active, mode);
                    }
                    ui.end_row();
                });
            });
        egui::CollapsingHeader::new("Transform")
            .default_open(true)
            .show(ui, |ui| {
                egui::Grid::new("xf_grid").num_columns(2).show(ui, |ui| {
                    let mut t: Transform2D = rest;
                    macro_rules! field {
                        ($label:expr, $get:expr, $speed:expr, $suffix:expr, $set:expr) => {
                            ui.label($label);
                            let resp_val = {
                                let mut v: f32 = $get;
                                let resp = ui.add(
                                    egui::DragValue::new(&mut v)
                                        .speed($speed)
                                        .suffix($suffix)
                                        .max_decimals(3),
                                );
                                gesture(editing, editor, &resp);
                                let out = resp.changed().then_some(v);
                                (resp, out)
                            };
                            if let Some(v) = resp_val.1 {
                                let set: fn(&mut Transform2D, f32) = $set;
                                set(&mut t, v);
                                // Apply immediately so later fields in this frame see it.
                                editor.set_rest(active, t);
                            }
                            finish_gesture(editing, editor, &resp_val.0);
                            ui.end_row();
                        };
                    }
                    field!("X", t.x, 0.5, "", |t, v| t.x = v);
                    field!("Y", t.y, 0.5, "", |t, v| t.y = v);
                    field!(
                        "Rotation",
                        t.rotation.to_degrees(),
                        0.5,
                        "\u{b0}",
                        |t, v| { t.rotation = v.to_radians() }
                    );
                    field!("Scale X", t.scale_x, 0.01, "", |t, v| t.scale_x = v);
                    field!("Scale Y", t.scale_y, 0.01, "", |t, v| t.scale_y = v);
                    field!("Shear X", t.shear_x.to_degrees(), 0.5, "\u{b0}", |t, v| {
                        t.shear_x = v.to_radians()
                    });
                    field!("Shear Y", t.shear_y.to_degrees(), 0.5, "\u{b0}", |t, v| {
                        t.shear_y = v.to_radians()
                    });
                });
            });
    });
}

fn inherit_name(m: InheritMode) -> &'static str {
    match m {
        InheritMode::Normal => "Normal",
        InheritMode::OnlyTranslation => "Only translation",
        InheritMode::NoRotationOrReflection => "No rotation or reflection",
        InheritMode::NoScale => "No scale",
        InheritMode::NoScaleOrReflection => "No scale or reflection",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bone_tree_terminates_on_parent_cycle() {
        let (doc, _) = crate::demo::demo_document();
        let mut sk = doc.skeletons.values().next().unwrap().clone();
        let root = sk.root_bone;
        let n = sk.bones.len();
        let tree = bone_tree(&sk);
        assert_eq!(tree.len(), n);
        // Make the root a child of one of its own descendants.
        let leaf = *tree[&root].first().unwrap();
        sk.bones.get_mut(&root).unwrap().parent = Some(leaf);
        let tree = bone_tree(&sk);
        let listed: usize = tree.values().map(Vec::len).sum();
        assert!(listed < n, "each bone appears once, root never as a child");
        assert!(tree.keys().all(|k| sk.bones.contains_key(k)));
    }
}
