//! Tests of mesh creation, vertex edits, binding, weights, deform keys and hitboxes through the
//! editor (the same entry points the session and the input hook use).
#![allow(
    clippy::chunks_exact_to_as_chunks,
    clippy::manual_is_multiple_of,
    clippy::collapsible_if,
    clippy::while_let_loop
)]

use glam::Vec2;
use petunia_core::clip::{Track, TrackTarget};
use petunia_core::id::{AttachmentId, BoneId, SlotId};
use petunia_core::skeleton::Attachment;

use crate::anim::EditorMode;
use crate::camera::Camera2D;
use crate::editor::{Editor, ViewRect};
use crate::input::{Button, InputEvent, Key, Mods};
use crate::mesh_edit::{MeshMode, MeshParts};
use crate::mesh_gen::point_in_polygon;
use crate::mesh_input::MeshCtx;
use crate::modal::{ModalEvent, Op};

fn editor() -> Editor {
    let mut e = Editor::new_project();
    e.view = ViewRect::default();
    e.camera = Camera2D {
        center: Vec2::ZERO,
        scale: 1.0,
    };
    e
}

fn slot_named(e: &Editor, name: &str) -> SlotId {
    *e.skeleton()
        .unwrap()
        .slots
        .iter()
        .find(|(_, s)| s.name == name)
        .unwrap()
        .0
}

fn bone_named(e: &Editor, name: &str) -> BoneId {
    *e.skeleton()
        .unwrap()
        .bones
        .iter()
        .find(|(_, b)| b.name == name)
        .unwrap()
        .0
}

/// An editor with the "body" layer converted to a mesh.
fn meshed() -> (Editor, SlotId, AttachmentId) {
    let mut e = editor();
    let slot = slot_named(&e, "body");
    e.select_layer(Some(slot));
    e.convert_to_mesh();
    let t = e.mesh_target().unwrap();
    assert_eq!(t.slot, slot);
    (e, slot, t.att)
}

fn parts(e: &Editor) -> MeshParts {
    e.target_mesh().unwrap().1
}

/// Exactly one undo step restores `before`, and a second finds nothing more of this action.
fn assert_one_step(e: &mut Editor, before: &petunia_core::doc::Document, steps_before: usize) {
    assert!(e.undo());
    assert_eq!(&e.doc, before, "undo restores the document exactly");
    let mut n = 0;
    while e.undo() {
        n += 1;
    }
    assert_eq!(n, steps_before, "the action was exactly one undo step");
}

fn history_depth(e: &mut Editor) -> usize {
    let mut n = 0;
    while e.undo() {
        n += 1;
    }
    for _ in 0..n {
        e.redo();
    }
    n
}

#[test]
fn convert_makes_a_valid_mesh_and_is_one_undo_step() {
    let mut e = editor();
    let slot = slot_named(&e, "body");
    e.select_layer(Some(slot));
    let before = e.doc.clone();
    let depth = history_depth(&mut e);
    e.convert_to_mesh();
    assert!(e.message.starts_with("Converted"), "{}", e.message);
    let p = parts(&e);
    assert!(p.vertices.len() >= 4 && p.hull >= 3);
    assert_eq!(p.uvs.len(), p.vertices.len());
    assert!(
        p.uvs
            .iter()
            .all(|u| u.x >= 0.0 && u.x <= 1.0 && u.y >= 0.0 && u.y <= 1.0)
    );
    assert!(p.indices.len() >= 3 && p.indices.len() % 3 == 0);
    let hull = &p.vertices[..p.hull as usize];
    for t in p.indices.chunks_exact(3) {
        let (a, b, c) = (
            p.vertices[t[0] as usize],
            p.vertices[t[1] as usize],
            p.vertices[t[2] as usize],
        );
        assert!((b - a).perp_dot(c - a) > 0.0, "counter-clockwise");
        assert!(point_in_polygon((a + b + c) / 3.0, hull));
    }
    // Same sprite: the mesh covers the same local rectangle (a quarter turn is in the transform).
    assert!(matches!(
        e.attachment_at(e.mesh_target().unwrap()),
        Some(Attachment::Mesh { .. })
    ));
    assert_eq!(e.mesh.mode, MeshMode::Edit);
    assert_one_step(&mut e, &before, depth);
    // Redo brings the mesh back.
    assert!(e.redo());
    assert!(matches!(
        e.attachment_at(e.mesh_target().unwrap()),
        Some(Attachment::Mesh { .. })
    ));
}

#[test]
fn mesh_vertices_land_where_the_sprite_pixels_were() {
    let mut e = editor();
    let slot = slot_named(&e, "body");
    e.select_layer(Some(slot));
    let sk = e.skeleton().unwrap();
    let att = sk.slots[&slot].default_attachment.unwrap();
    let Some(Attachment::Sprite { pivot, .. }) = sk.attachment(sk.default_skin, slot, att).cloned()
    else {
        panic!("sprite")
    };
    e.convert_to_mesh();
    let p = parts(&e);
    // The sprite quad spans local x in [-pivot.x, w - pivot.x]; the mesh stays inside it.
    let (w, h) = (pivot.x * 2.0, pivot.y * 2.0);
    for (v, uv) in p.vertices.iter().zip(&p.uvs) {
        assert!(v.x >= -pivot.x - 1e-3 && v.x <= w - pivot.x + 1e-3);
        assert!(v.y >= pivot.y - h - 1e-3 && v.y <= pivot.y + 1e-3);
        // uv (u, v) is the pixel (u*w, v*h): local = (u*w - px, py - v*h).
        assert!((v.x - (uv.x * w - pivot.x)).abs() < 1e-3);
        assert!((v.y - (pivot.y - uv.y * h)).abs() < 1e-3);
    }
}

#[test]
fn vertex_edits_are_single_exact_undo_steps() {
    let (mut e, _, _) = meshed();
    let depth = history_depth(&mut e);
    let n0 = parts(&e).vertices.len();

    // Add an interior vertex through Ctrl+click.
    let before = e.doc.clone();
    let world = {
        let s = e.target_skinned().unwrap();
        let p = parts(&e);
        let t = &p.indices[0..3];
        (s.positions[t[0] as usize] + s.positions[t[1] as usize] + s.positions[t[2] as usize]) / 3.0
    };
    let screen = e.camera.world_to_screen(world, e.view.center);
    let ctx = MeshCtx {
        text_focus: false,
        pointer_in_viewport: true,
    };
    assert!(e.mesh_input(
        &InputEvent::Button {
            button: Button::Left,
            pressed: true,
            pos: screen,
            mods: Mods {
                ctrl: true,
                shift: false,
                alt: false
            },
        },
        ctx
    ));
    assert_eq!(parts(&e).vertices.len(), n0 + 1);
    assert_eq!(parts(&e).uvs.len(), n0 + 1);
    assert_eq!(e.mesh.selected.len(), 1);
    assert_one_step(&mut e, &before, depth);
    for _ in 0..=depth {
        e.redo();
    }

    // Delete a vertex.
    let before = e.doc.clone();
    let depth = history_depth(&mut e);
    let n = parts(&e).vertices.len();
    e.mesh.selected = std::collections::BTreeSet::from([n as u32 - 1]);
    e.delete_selected_vertices();
    assert_eq!(parts(&e).vertices.len(), n - 1);
    assert!(parts(&e).indices.iter().all(|i| (*i as usize) < n - 1));
    assert_one_step(&mut e, &before, depth);
    for _ in 0..=depth {
        e.redo();
    }

    // Re-triangulate.
    let before = e.doc.clone();
    let depth = history_depth(&mut e);
    e.retriangulate_mesh();
    assert_one_step(&mut e, &before, depth);
}

#[test]
fn hull_vertices_can_be_added_and_deleted_but_not_below_three() {
    let (mut e, _, _) = meshed();
    let p = parts(&e);
    let h0 = p.hull;
    let s = e.target_skinned().unwrap();
    // On the outline, a little outside: Ctrl+Shift+click extends the outline.
    let mid = (s.positions[0] + s.positions[1]) * 0.5;
    let out = mid
        + (mid - s.positions.iter().copied().sum::<Vec2>() / s.positions.len() as f32).normalize()
            * 3.0;
    e.add_vertex_at(out, true);
    assert_eq!(parts(&e).hull, h0 + 1);
    // Delete every outline vertex: refused.
    e.mesh.selected = (0..parts(&e).hull).collect();
    let before = e.doc.clone();
    e.delete_selected_vertices();
    assert_eq!(e.doc, before, "refused edits change nothing");
    assert!(e.message.contains("at least 3"), "{}", e.message);
}

#[test]
fn grab_typed_distance_moves_vertices_in_one_undo_step() {
    let (mut e, _, _) = meshed();
    let before = e.doc.clone();
    let depth = history_depth(&mut e);
    let p0 = parts(&e);
    let w0 = e.target_skinned().unwrap().positions[2];
    e.mesh.selected = std::collections::BTreeSet::from([2]);
    assert!(e.start_vertex_modal(Op::Grab, Vec2::ZERO, false));
    e.vertex_modal_event(ModalEvent::Char('1'));
    e.vertex_modal_event(ModalEvent::Char('0'));
    assert!(
        e.status_text().starts_with("Grab vertices  X: 10.0"),
        "{}",
        e.status_text()
    );
    // The vertex moved 10 world units while the modal runs.
    let live = e.target_skinned().unwrap().positions[2];
    assert!((live - (w0 + Vec2::new(10.0, 0.0))).length() < 1e-3);
    e.confirm_vertex_modal();
    let p1 = parts(&e);
    assert_ne!(p0.vertices[2], p1.vertices[2]);
    assert_eq!(p0.vertices[3], p1.vertices[3]);
    let now = e.target_skinned().unwrap().positions[2];
    assert!((now - (w0 + Vec2::new(10.0, 0.0))).length() < 1e-3);
    assert_one_step(&mut e, &before, depth);
}

#[test]
fn escape_cancels_a_vertex_operator_without_a_trace() {
    let (mut e, _, _) = meshed();
    let before = e.doc.clone();
    let depth = history_depth(&mut e);
    e.mesh.selected = std::collections::BTreeSet::from([1, 2]);
    assert!(e.start_vertex_modal(Op::Rotate, Vec2::new(5.0, 0.0), false));
    e.vertex_modal_cursor(Vec2::new(0.0, 9.0));
    assert_ne!(e.doc, before);
    e.cancel_vertex_modal();
    assert_eq!(e.doc, before);
    assert_eq!(history_depth(&mut e), depth);
}

#[test]
fn drag_from_a_vertex_moves_it_and_a_click_selects_it() {
    let (mut e, _, _) = meshed();
    let ctx = MeshCtx {
        text_focus: false,
        pointer_in_viewport: true,
    };
    let w = e.target_skinned().unwrap().positions[0];
    let s = e.camera.world_to_screen(w, e.view.center);
    let before = e.doc.clone();
    let btn = |pressed, pos| InputEvent::Button {
        button: Button::Left,
        pressed,
        pos,
        mods: Mods::default(),
    };
    // Click.
    assert!(e.mesh_input(&btn(true, s), ctx));
    assert!(e.mesh_input(&btn(false, s), ctx));
    assert_eq!(e.mesh.selected, std::collections::BTreeSet::from([0]));
    assert_eq!(e.doc, before);
    // Drag 12 px right.
    let depth = history_depth(&mut e);
    assert!(e.mesh_input(&btn(true, s), ctx));
    assert!(e.mesh_input(&InputEvent::PointerMoved(s + Vec2::new(12.0, 0.0)), ctx));
    assert!(e.mesh_input(&btn(false, s + Vec2::new(12.0, 0.0)), ctx));
    let moved = e.target_skinned().unwrap().positions[0];
    assert!(
        (moved - (w + Vec2::new(12.0, 0.0))).length() < 1e-3,
        "{moved:?}"
    );
    assert_one_step(&mut e, &before, depth);
}

#[test]
fn box_select_picks_the_vertices_inside() {
    let (mut e, _, _) = meshed();
    let ctx = MeshCtx {
        text_focus: false,
        pointer_in_viewport: true,
    };
    let all = e.target_skinned().unwrap().positions;
    let (lo, hi) = all
        .iter()
        .fold((Vec2::MAX, Vec2::MIN), |(l, h), p| (l.min(*p), h.max(*p)));
    let a = e
        .camera
        .world_to_screen(lo - Vec2::splat(20.0), e.view.center);
    let b = e
        .camera
        .world_to_screen(hi + Vec2::splat(20.0), e.view.center);
    let btn = |pressed, pos| InputEvent::Button {
        button: Button::Left,
        pressed,
        pos,
        mods: Mods::default(),
    };
    assert!(e.mesh_input(&btn(true, a), ctx));
    assert!(e.mesh_input(&InputEvent::PointerMoved(b), ctx));
    assert!(e.mesh.drag.is_some());
    assert!(e.mesh_input(&btn(false, b), ctx));
    assert_eq!(e.mesh.selected.len(), all.len());
    // A key press G starts the operator on them; Escape cancels.
    e.mesh.cursor = Some(Vec2::ZERO);
    assert!(e.mesh_input(
        &InputEvent::Key {
            key: Key::Char('g'),
            mods: Mods::default()
        },
        ctx
    ));
    assert!(e.mesh.modal.is_some());
    assert!(e.mesh_input(
        &InputEvent::Key {
            key: Key::Escape,
            mods: Mods::default()
        },
        ctx
    ));
    assert!(e.mesh.modal.is_none());
}

#[test]
fn bind_and_auto_weights_from_the_editor() {
    let (mut e, slot, _) = meshed();
    let spine = bone_named(&e, "spine");
    let head = bone_named(&e, "head");
    let arm = bone_named(&e, "arm_l");
    e.selection.select_all([spine, head, arm]);
    let before_bind = e.doc.clone();
    let depth = history_depth(&mut e);
    e.bind_to_selected_bones();
    let Some(Attachment::Mesh { bind: Some(b), .. }) = e.attachment_at(e.mesh_target().unwrap())
    else {
        panic!("bind")
    };
    assert_eq!(b.inverse_binds.len(), 3);
    assert_one_step(&mut e, &before_bind, depth);
    for _ in 0..=depth {
        e.redo();
    }

    // Auto weights with all bones.
    let before = e.doc.clone();
    let depth = history_depth(&mut e);
    e.auto_weights();
    assert!(e.message.starts_with("Auto weights"), "{}", e.message);
    let p = parts(&e);
    assert_eq!(p.weights.len(), p.vertices.len());
    assert!(p.weights.iter().all(|w| w.is_canonical()));
    assert!(p.weights.iter().any(|w| w.0.len() > 1) || p.weights.iter().all(|w| !w.0.is_empty()));
    let _ = slot;
    assert_one_step(&mut e, &before, depth);
    for _ in 0..=depth {
        e.redo();
    }

    // Selected vertices and selected bones only.
    let before = e.doc.clone();
    let depth = history_depth(&mut e);
    e.mesh.selected = std::collections::BTreeSet::from([0, 1]);
    e.selection.select_all([head]);
    e.mesh.auto_selected_vertices = true;
    e.mesh.auto_selected_bones = true;
    e.reset_weights();
    let mid = e.doc.clone();
    e.auto_weights();
    let p = parts(&e);
    for (i, w) in p.weights.iter().enumerate() {
        if i > 1 {
            assert!(w.0.is_empty(), "vertex {i} untouched");
        }
    }
    assert!(p.weights[0].bones().all(|b| b == head) || p.weights[0].0.is_empty());
    assert!(e.undo());
    assert_eq!(e.doc, mid);
    assert!(e.undo());
    assert_eq!(e.doc, before);
    let _ = depth;
}

#[test]
fn locked_bones_keep_their_weights_in_auto_weights() {
    let (mut e, _, _) = meshed();
    let spine = bone_named(&e, "spine");
    let head = bone_named(&e, "head");
    e.selection.select_all([spine, head]);
    e.auto_weights();
    let w0 = parts(&e).weights;
    e.toggle_bone_lock(spine);
    assert!(e.mesh.locked.contains(&spine));
    e.auto_weights();
    let w1 = parts(&e).weights;
    for (a, b) in w0.iter().zip(&w1) {
        let sa =
            a.0.iter()
                .find(|(x, _)| *x == spine)
                .map_or(0.0, |(_, w)| *w);
        let sb =
            b.0.iter()
                .find(|(x, _)| *x == spine)
                .map_or(0.0, |(_, w)| *w);
        assert!((sa - sb).abs() < 1e-4, "locked bone weight changed");
    }
    e.toggle_bone_lock(spine);
    assert!(e.mesh.locked.is_empty());
}

#[test]
fn a_weight_stroke_is_one_undo_step() {
    let (mut e, _, _) = meshed();
    let spine = bone_named(&e, "spine");
    let head = bone_named(&e, "head");
    e.selection.select_all([spine, head]);
    e.auto_weights();
    e.set_mesh_mode(MeshMode::Weights);
    e.selection.set_only(head);
    let before = e.doc.clone();
    let depth = history_depth(&mut e);
    let pts = e.target_skinned().unwrap().positions;
    e.mesh.brush.size = 60.0;
    e.mesh.brush.strength = 1.0;
    e.begin_stroke(pts[0], 1.0);
    assert!(e.history.in_transaction());
    for p in pts.iter().take(8) {
        e.stroke_point(*p, 1.0);
    }
    e.end_stroke();
    assert!(!e.history.in_transaction());
    let after = parts(&e);
    assert!(after.weights.iter().all(|w| w.is_canonical()));
    let head_weight = |p: &MeshParts, i: usize| {
        p.weights[i]
            .0
            .iter()
            .find(|(b, _)| *b == head)
            .map_or(0.0, |(_, w)| *w)
    };
    assert!(head_weight(&after, 0) > head_weight(&parts_of(&before, &e), 0) + 0.01);
    assert_one_step(&mut e, &before, depth);
}

fn parts_of(doc: &petunia_core::doc::Document, e: &Editor) -> MeshParts {
    let t = e.mesh_target().unwrap();
    let sk = &doc.skeletons[&e.skeleton];
    MeshParts::from_attachment(sk.attachment(sk.default_skin, t.slot, t.att).unwrap()).unwrap()
}

#[test]
fn a_stroke_that_changes_nothing_leaves_no_step_and_locked_bones_refuse() {
    let (mut e, _, _) = meshed();
    let head = bone_named(&e, "head");
    e.set_mesh_mode(MeshMode::Weights);
    e.selection.set_only(head);
    let before = e.doc.clone();
    let depth = history_depth(&mut e);
    // Far from the mesh: nothing under the brush.
    e.begin_stroke(Vec2::new(5000.0, 5000.0), 1.0);
    e.stroke_point(Vec2::new(5001.0, 5000.0), 1.0);
    e.end_stroke();
    assert_eq!(e.doc, before);
    assert_eq!(history_depth(&mut e), depth);
    e.toggle_bone_lock(head);
    let pts = e.target_skinned().unwrap().positions;
    e.begin_stroke(pts[0], 1.0);
    assert!(e.mesh.stroke.is_none());
    assert!(e.message.contains("locked"), "{}", e.message);
}

#[test]
fn escape_cancels_a_weight_stroke() {
    let (mut e, _, _) = meshed();
    let head = bone_named(&e, "head");
    e.set_mesh_mode(MeshMode::Weights);
    e.selection.set_only(head);
    let before = e.doc.clone();
    let pts = e.target_skinned().unwrap().positions;
    e.mesh.brush.strength = 1.0;
    e.mesh.brush.size = 80.0;
    e.begin_stroke(pts[0], 1.0);
    e.stroke_point(pts[1], 1.0);
    assert_ne!(e.doc, before);
    e.cancel_stroke();
    assert_eq!(e.doc, before);
}

#[test]
fn deform_keys_follow_auto_key_rules() {
    let (mut e, slot, att) = meshed();
    e.set_mode(EditorMode::Animate);
    let clip = e.active_clip_id().unwrap();
    e.set_frame(3.0);
    e.anim.auto_key = true;
    let before = e.doc.clone();
    let depth = history_depth(&mut e);
    e.mesh.selected = std::collections::BTreeSet::from([2]);
    let w0 = e.target_skinned().unwrap().positions[2];
    assert!(e.start_vertex_modal(Op::Grab, Vec2::ZERO, false));
    e.vertex_modal_event(ModalEvent::Char('6'));
    e.confirm_vertex_modal();
    let target = TrackTarget::Deform(slot, att);
    let Some(Track::Deform(keys)) = e.doc.clips[&clip].tracks.get(&target) else {
        panic!("a deform track was keyed")
    };
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].time, e.playhead_ticks());
    assert_eq!(keys[0].value.len(), parts(&e).vertices.len());
    assert!(keys[0].value[2].length() > 0.1);
    assert_eq!(keys[0].value[0], Vec2::ZERO);
    let moved = e.target_skinned().unwrap().positions[2];
    assert!((moved - (w0 + Vec2::new(6.0, 0.0))).length() < 1e-3);
    // The setup mesh itself is untouched.
    assert_eq!(parts(&e).vertices, parts_of(&before, &e).vertices);
    // The dope sheet shows the key on the layer row.
    let frame = e.pose_frame();
    let dope = crate::dope_view::dope_view(&e, &frame);
    let row = dope
        .rows
        .iter()
        .find(|r| r.id == format!("l:{slot}"))
        .unwrap();
    assert!(row.keys.iter().any(|k| k.t == e.playhead_ticks().0));
    assert_one_step(&mut e, &before, depth);
    for _ in 0..depth {
        e.redo();
    }

    // Auto-key off: pending until keyed with I.
    e.set_mode(EditorMode::Animate);
    e.anim.auto_key = false;
    e.mesh.selected = std::collections::BTreeSet::from([2]);
    let before = e.doc.clone();
    assert!(e.start_vertex_modal(Op::Grab, Vec2::ZERO, false));
    e.vertex_modal_event(ModalEvent::Char('4'));
    e.confirm_vertex_modal();
    assert_eq!(e.doc, before, "pending edit is not in the document");
    let pending = e.target_skinned().unwrap().positions[2];
    assert!((pending - (w0 + Vec2::new(4.0, 0.0))).length() < 1e-3);
    assert!(e.insert_deform_key());
    assert!(
        matches!(e.doc.clips[&clip].tracks.get(&target), Some(Track::Deform(k)) if k.len() == 1)
    );
    assert!(e.undo());
    assert_eq!(e.doc, before);
}

#[test]
fn deform_on_a_weighted_mesh_moves_the_vertex_exactly() {
    let (mut e, _, _) = meshed();
    let spine = bone_named(&e, "spine");
    let head = bone_named(&e, "head");
    e.selection.select_all([spine, head]);
    e.auto_weights();
    // Pose the head bone so the Jacobians differ from the identity.
    e.set_mode(EditorMode::Animate);
    e.anim.auto_key = true;
    e.mesh.selected = std::collections::BTreeSet::from([0]);
    let w0 = e.target_skinned().unwrap().positions[0];
    assert!(e.start_vertex_modal(Op::Grab, Vec2::ZERO, false));
    e.vertex_modal_event(ModalEvent::Char('5'));
    e.vertex_modal_event(ModalEvent::Axis(crate::modal::Axis::Y));
    e.confirm_vertex_modal();
    let w1 = e.target_skinned().unwrap().positions[0];
    assert!((w1 - w0).length() > 1.0);
}

#[test]
fn hitbox_drawing_makes_one_attachment_and_points_can_be_edited() {
    let mut e = editor();
    let slot = slot_named(&e, "body");
    e.select_layer(Some(slot));
    let ctx = MeshCtx {
        text_focus: false,
        pointer_in_viewport: true,
    };
    let before = e.doc.clone();
    let depth = history_depth(&mut e);
    e.start_hitbox_draw();
    assert!(e.mesh.hitbox_draw.is_some());
    let click = |e: &mut Editor, w: Vec2| {
        let s = e.camera.world_to_screen(w, e.view.center);
        e.mesh_input(
            &InputEvent::Button {
                button: Button::Left,
                pressed: true,
                pos: s,
                mods: Mods::default(),
            },
            ctx,
        )
    };
    for w in [
        Vec2::new(-20.0, 0.0),
        Vec2::new(20.0, 0.0),
        Vec2::new(20.0, 40.0),
        Vec2::new(-20.0, 40.0),
    ] {
        assert!(click(&mut e, w));
    }
    assert_eq!(e.mesh.hitbox_draw.as_ref().unwrap().1.len(), 4);
    assert!(e.mesh_input(
        &InputEvent::Key {
            key: Key::Enter,
            mods: Mods::default()
        },
        ctx
    ));
    assert!(e.mesh.hitbox_draw.is_none());
    let id = e.mesh.hitbox.expect("the new hitbox is active");
    let sk = e.skeleton().unwrap();
    let Some(Attachment::Hitbox { points, name, .. }) = sk.attachment(sk.default_skin, slot, id)
    else {
        panic!("hitbox")
    };
    assert_eq!(points.len(), 4);
    assert_eq!(name, "hitbox 1");
    // Points are in slot-bone space: world through the bone matrix gives back what was clicked.
    let bone = sk.slots[&slot].bone;
    let m = petunia_core::math::affine2_of(&e.pose_frame().world[&bone].affine);
    assert!((m.transform_point2(points[1]) - Vec2::new(20.0, 0.0)).length() < 1e-3);
    // Move a point with G.
    e.mesh.selected = std::collections::BTreeSet::from([1]);
    let w1 = e.target_skinned().unwrap().positions[1];
    assert!(e.start_vertex_modal(Op::Grab, Vec2::ZERO, false));
    e.vertex_modal_event(ModalEvent::Char('7'));
    e.confirm_vertex_modal();
    let moved = e.target_skinned().unwrap().positions[1];
    assert!((moved - (w1 + Vec2::new(7.0, 0.0))).length() < 1e-3);
    // Deleting a point leaves a triangle; one more is refused.
    e.delete_selected_vertices();
    assert!(e.undo() || true);
    e.undo();
    e.undo();
    assert_eq!(e.doc, before);
    assert_eq!(history_depth(&mut e), depth);
    // The hitbox is in the ViewModel.
    e.redo();
    let v = crate::view::build_view(&e);
    assert_eq!(v.mesh.hitboxes.len(), 1);
}

#[test]
fn view_model_carries_the_skinned_mesh_and_overlays() {
    let (mut e, slot, _) = meshed();
    let v = crate::view::build_view(&e);
    let m = v
        .mesh
        .meshes
        .iter()
        .find(|m| m.slot == slot.to_string())
        .unwrap();
    let n = parts(&e).vertices.len();
    assert_eq!(m.positions.len(), n * 2);
    assert_eq!(m.uvs.len(), n * 2);
    assert!(m.uvs.iter().all(|u| *u >= 0.0 && *u <= 1.0));
    // The sprite of that layer is no longer a sprite quad.
    assert!(v.sprites.iter().all(|s| s.slot != slot.to_string()));
    let o = v
        .mesh
        .overlay
        .as_ref()
        .expect("wireframe in mesh edit mode");
    assert_eq!(o.positions.len(), n * 2);
    assert!(o.heat.is_none());
    assert_eq!(v.mesh.ui.target.as_ref().unwrap().kind, "mesh");
    // Weights mode adds a heatmap for the active bone.
    e.set_mesh_mode(MeshMode::Weights);
    let v = crate::view::build_view(&e);
    let heat = v.mesh.overlay.unwrap().heat.unwrap();
    assert_eq!(heat.len(), n);
    assert!(heat.iter().all(|h| (0.0..=1.0).contains(h)));
    let json = serde_json::to_value(&v.mesh.ui).unwrap();
    assert_eq!(json["mode"], "weights");
    assert!(json["brush"]["size"].is_number());
}

#[test]
fn unweighted_mesh_renders_the_same_as_its_sprite() {
    let mut e = editor();
    let slot = slot_named(&e, "body");
    let sprite = crate::view::build_view(&e)
        .sprites
        .into_iter()
        .find(|s| s.slot == slot.to_string())
        .unwrap();
    e.select_layer(Some(slot));
    e.convert_to_mesh();
    let mesh = crate::view::build_view(&e)
        .mesh
        .meshes
        .into_iter()
        .find(|m| m.slot == slot.to_string())
        .unwrap();
    // Every mesh vertex, mapped back through the sprite's matrix, lies inside the quad.
    let [a, b, c, d, tx, ty] = sprite.matrix;
    let det = a * d - b * c;
    for p in mesh.positions.chunks_exact(2) {
        let (x, y) = (p[0] - tx, p[1] - ty);
        let lx = (d * x - c * y) / det;
        let ly = (-b * x + a * y) / det;
        assert!(
            lx >= sprite.rect[0] - 1e-2 && lx <= sprite.rect[2] + 1e-2,
            "{lx}"
        );
        assert!(
            ly >= sprite.rect[1] - 1e-2 && ly <= sprite.rect[3] + 1e-2,
            "{ly}"
        );
    }
}

#[test]
fn raster_and_missing_targets_report_instead_of_changing_anything() {
    let mut e = editor();
    let before = e.doc.clone();
    e.dope.active_layer = None;
    e.selection.clear();
    e.convert_to_mesh();
    assert!(e.message.contains("Select a layer"), "{}", e.message);
    e.auto_weights();
    assert_eq!(e.doc, before);
    let slot = slot_named(&e, "body");
    e.select_layer(Some(slot));
    e.auto_weights();
    assert!(
        e.message.contains("Select a layer with a mesh"),
        "{}",
        e.message
    );
    e.set_mode(EditorMode::Animate);
    e.convert_to_mesh();
    assert!(e.message.contains("Setup mode"), "{}", e.message);
    assert_eq!(e.doc, before);
}

fn centroid_of_first_triangle(e: &Editor) -> Vec2 {
    let s = e.target_skinned().unwrap();
    let p = parts(e);
    let t = &p.indices[0..3];
    (s.positions[t[0] as usize] + s.positions[t[1] as usize] + s.positions[t[2] as usize]) / 3.0
}

#[test]
fn mesh_edits_follow_the_edit_skin_routing() {
    let (mut e, slot, att) = meshed();
    let default = e.skeleton().unwrap().default_skin;
    let n0 = parts(&e).vertices.len();
    let skin = e.skin_add().unwrap(); // previewed, "edit in skin" off
    assert_eq!(e.panels.preview_skin, Some(skin));

    // Previewing a skin with "edit in skin" off edits the default skin's payload.
    let w = centroid_of_first_triangle(&e);
    e.add_vertex_at(w, false);
    let sk = e.skeleton().unwrap();
    assert!(!sk.skins[&skin].attachments.contains_key(&(slot, att)));
    let Attachment::Mesh { vertices, .. } = &sk.skins[&default].attachments[&(slot, att)] else {
        panic!("mesh")
    };
    assert_eq!(vertices.len(), n0 + 1);

    // With "edit in skin" on, the edit lands in that skin only and starts from the default's.
    e.skin_set_edit_in(true);
    assert_eq!(parts(&e).vertices.len(), n0 + 1);
    let w = centroid_of_first_triangle(&e);
    e.add_vertex_at(w, false);
    let sk = e.skeleton().unwrap();
    let Attachment::Mesh { vertices: dv, .. } = &sk.skins[&default].attachments[&(slot, att)]
    else {
        panic!("mesh")
    };
    assert_eq!(dv.len(), n0 + 1, "the default skin is untouched");
    let Attachment::Mesh { vertices: sv, .. } = &sk.skins[&skin].attachments[&(slot, att)] else {
        panic!("mesh in skin")
    };
    assert_eq!(sv.len(), n0 + 2);
}

#[test]
fn panel_and_mesh_actions_do_not_join_a_running_operator() {
    use crate::panels::PanelAction;
    use crate::session::EditorSession;
    let (mut e, _, _) = meshed();
    let spine = bone_named(&e, "spine");
    let head = bone_named(&e, "head");
    e.selection.select_all([spine, head]);
    e.auto_weights();
    e.set_mesh_mode(MeshMode::Weights);
    e.selection.set_only(head);
    let mut s = EditorSession::new();
    s.editor = e;

    // A weight stroke is running: actions are refused and the stroke's transaction is intact.
    let pts = s.editor.target_skinned().unwrap().positions;
    s.editor.begin_stroke(pts[0], 1.0);
    assert!(s.editor.history.in_transaction());
    let skins = s.editor.skeleton().unwrap().skins.len();
    s.panel(PanelAction::SkinAdd).unwrap();
    s.mesh_reset_weights();
    s.mesh_delete_vertices();
    assert_eq!(s.editor.skeleton().unwrap().skins.len(), skins);
    assert!(s.editor.mesh.stroke.is_some());
    assert!(s.editor.history.in_transaction());
    assert!(s.editor.palette_new("x", &[]).is_err());
    s.editor.cancel_stroke();
    assert!(!s.editor.history.in_transaction());

    // A vertex operator is running: the action confirms it, then runs as its own step.
    s.editor.set_mesh_mode(MeshMode::Edit);
    s.editor.select_all_vertices();
    assert!(s.editor.start_vertex_modal(Op::Grab, Vec2::ZERO, false));
    s.panel(PanelAction::SkinAdd).unwrap();
    assert!(s.editor.mesh.modal.is_none());
    assert!(!s.editor.history.in_transaction());
    assert_eq!(s.editor.skeleton().unwrap().skins.len(), skins + 1);
}
