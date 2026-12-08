use std::collections::BTreeSet;

use glam::Vec2;
use petunia_core::doc::{Command, Document, ProjectSettings};
use petunia_core::id::*;
use petunia_core::math::Transform2D;
use petunia_core::skeleton::*;
use petunia_paint::{BrushEngine, BrushParams, Falloff, StrokePoint};
use petunia_weights::*;

struct Rig {
    doc: Document,
    mesh: MeshRef,
    a: BoneId,
    b: BoneId,
    root: BoneId,
    nx: usize,
    ny: usize,
}

const STEP: f32 = 2.0;

fn grid(nx: usize, ny: usize, x0: f32) -> (Vec<Vec2>, Vec<u32>) {
    let mut v = Vec::new();
    for j in 0..ny {
        for i in 0..nx {
            v.push(Vec2::new(
                x0 + i as f32 * STEP,
                (j as f32 - (ny as f32 - 1.0) / 2.0) * STEP,
            ));
        }
    }
    let mut idx = Vec::new();
    for j in 0..ny - 1 {
        for i in 0..nx - 1 {
            let q = (j * nx + i) as u32;
            let r = q + nx as u32;
            idx.extend([q, q + 1, r + 1, q, r + 1, r]);
        }
    }
    (v, idx)
}

/// Strip x 0..40, y -4..4; bone A covers x 0..15, bone B x 25..40, both on y = 0.
/// `extra` appends more vertices and indices (islands, degenerate triangles).
fn rig(with_bind: bool, extra: Option<(Vec<Vec2>, Vec<u32>)>) -> Rig {
    let (nx, ny) = (21, 5);
    let (mut verts, mut idx) = grid(nx, ny, 0.0);
    if let Some((ev, ei)) = extra {
        let base = verts.len() as u32;
        verts.extend(ev);
        idx.extend(ei.into_iter().map(|i| i + base));
    }
    let root = BoneId::from_u64(1);
    let a = BoneId::from_u64(2);
    let b = BoneId::from_u64(3);
    let skin = SkinId::from_u64(4);
    let mut sk = Skeleton::new_2d("rig", root, skin);
    sk.bones.insert(
        a,
        Bone::new_2d("a", Some(root), Transform2D::from_xy(0.0, 0.0), 15.0),
    );
    sk.bones.insert(
        b,
        Bone::new_2d("b", Some(root), Transform2D::from_xy(25.0, 0.0), 15.0),
    );
    let slot = SlotId::from_u64(5);
    let att = AttachmentId::from_u64(6);
    sk.slots.insert(slot, Slot::new("body", root));
    sk.layers.push(LayerNode::Layer(slot));
    let n = verts.len();
    let bind = with_bind.then(|| sk.bind_at_rest(root, [a, b]));
    sk.skins.get_mut(&skin).unwrap().attachments.insert(
        (slot, att),
        Attachment::Mesh {
            asset: AssetId::from_u64(7),
            region: None,
            uvs: vec![Vec2::ZERO; n],
            vertices: verts,
            indices: idx,
            hull: 0,
            weights: vec![],
            bind,
            local_transform: Transform2D::IDENTITY,
            import: None,
        },
    );
    let mut doc = Document::new(ProjectSettings::default());
    let skid = SkeletonId::from_u64(8);
    doc.skeletons.insert(skid, sk);
    Rig {
        doc,
        mesh: MeshRef {
            skeleton: skid,
            skin,
            slot,
            attachment: att,
        },
        a,
        b,
        root,
        nx,
        ny,
    }
}

impl Rig {
    fn weights(&self) -> Vec<VertexWeights> {
        match &self.doc.skeletons[&self.mesh.skeleton].skins[&self.mesh.skin].attachments
            [&(self.mesh.slot, self.mesh.attachment)]
        {
            Attachment::Mesh { weights, .. } => weights.clone(),
            _ => unreachable!(),
        }
    }
    fn w(&self, v: usize, bone: BoneId) -> f32 {
        self.weights()
            .get(v)
            .and_then(|w| w.0.iter().find(|(b, _)| *b == bone).map(|(_, x)| *x))
            .unwrap_or(0.0)
    }
    fn centre(&self, i: usize) -> usize {
        (self.ny / 2) * self.nx + i
    }
    fn auto(&mut self, opts: &AutoWeightOptions) -> AutoWeightPlan {
        let plan = plan_auto_weights(&self.doc, self.mesh, opts).unwrap();
        if let Some(c) = plan.command.clone() {
            self.doc.apply(c).unwrap();
        }
        plan
    }
}

fn assert_canonical(r: &Rig) {
    for (i, w) in r.weights().iter().enumerate() {
        assert!(w.is_canonical(), "vertex {i}: {w:?}");
        if !w.0.is_empty() {
            assert!(
                w.0.iter().all(|(_, x)| *x >= 0.01 - 1e-6),
                "tiny weight {w:?}"
            );
        }
    }
}

#[test]
fn strip_with_two_bones_blends_monotonically() {
    let mut r = rig(false, None);
    let before = r.doc.clone();
    let plan = r.auto(&AutoWeightOptions::default());
    assert!(plan.fallback.is_empty());
    assert_canonical(&r);
    // far ends are ~1
    assert!(r.w(r.centre(0), r.a) > 0.97, "{}", r.w(r.centre(0), r.a));
    assert!(r.w(r.centre(20), r.b) > 0.97);
    assert!(r.w(r.centre(5), r.a) > 0.97);
    // smooth blend in the middle
    let mid = r.w(r.centre(10), r.a);
    assert!(mid > 0.05 && mid < 0.95, "{mid}");
    // monotonic along the centre line
    let mut last = 1.0;
    for i in 0..21 {
        let wa = r.w(r.centre(i), r.a);
        assert!(wa <= last + 1e-4, "A not monotonic at {i}: {wa} > {last}");
        let wb = r.w(r.centre(i), r.b);
        assert!((wa + wb - 1.0).abs() < 1e-4);
        last = wa;
    }
    // the unbound mesh got a bind pose in the same command, and undo restores exactly
    let Command::Transaction { ops, .. } = plan.command.clone().unwrap() else {
        panic!("expected a transaction");
    };
    assert!(matches!(ops[0], Command::SetMeshBind { .. }));
    assert!(matches!(ops[1], Command::SetWeights { .. }));
    assert_eq!(ops.len(), 2);
    let mut d = before.clone();
    let applied = d.apply(plan.command.unwrap()).unwrap();
    assert!(d != before);
    d.apply(applied.inverse).unwrap();
    assert!(d == before);
}

#[test]
fn existing_bind_gives_a_bare_set_weights_with_only_changed_vertices() {
    let mut r = rig(true, None);
    let plan = r.auto(&AutoWeightOptions::default());
    assert!(matches!(plan.command, Some(Command::SetWeights { .. })));
    // running again changes nothing
    let again = plan_auto_weights(&r.doc, r.mesh, &AutoWeightOptions::default()).unwrap();
    assert!(again.command.is_none());
    assert_eq!(again.changed, 0);
}

#[test]
fn selected_vertices_only() {
    let mut r = rig(true, None);
    let sel: BTreeSet<u32> = [r.centre(0) as u32, r.centre(20) as u32].into();
    let opts = AutoWeightOptions {
        selected_vertices: Some(sel.clone()),
        ..Default::default()
    };
    let plan = r.auto(&opts);
    let Some(Command::SetWeights { changes, .. }) = plan.command else {
        panic!()
    };
    let got: BTreeSet<u32> = changes.iter().map(|(v, _)| *v).collect();
    assert_eq!(got, sel);
    let w = r.weights();
    for (i, x) in w.iter().enumerate() {
        assert_eq!(x.0.is_empty(), !sel.contains(&(i as u32)));
    }
    assert!(r.w(r.centre(0), r.a) > 0.97);
}

#[test]
fn selected_bones_only_leave_other_weights_alone() {
    let mut r = rig(true, None);
    // Pin the right end to B first.
    let right: Vec<(u32, VertexWeights)> = (0..r.ny)
        .map(|j| ((j * r.nx + 20) as u32, VertexWeights(vec![(r.b, 1.0)])))
        .collect();
    let set = Command::SetWeights {
        skeleton: r.mesh.skeleton,
        skin: r.mesh.skin,
        slot: r.mesh.slot,
        attachment: r.mesh.attachment,
        changes: right,
    };
    r.doc.apply(set).unwrap();
    let opts = AutoWeightOptions {
        selected_bones: Some([r.a].into()),
        ..Default::default()
    };
    r.auto(&opts);
    assert_canonical(&r);
    // The pinned B column keeps B; vertices that were empty are given to A only.
    assert_eq!(r.w(r.centre(20), r.b), 1.0);
    assert_eq!(r.w(r.centre(20), r.a), 0.0);
    assert!((r.w(r.centre(3), r.a) - 1.0).abs() < 1e-5);
    assert_eq!(r.w(r.centre(3), r.b), 0.0);
}

#[test]
fn locked_bones_keep_their_weights() {
    let mut r = rig(true, None);
    // A holds 0.6 on a few vertices, B holds 0.4.
    let sel: Vec<u32> = (0..r.nx * r.ny).step_by(7).map(|v| v as u32).collect();
    let changes: Vec<(u32, VertexWeights)> = sel
        .iter()
        .map(|v| (*v, VertexWeights(vec![(r.a, 0.6), (r.b, 0.4)])))
        .collect();
    r.doc
        .apply(Command::SetWeights {
            skeleton: r.mesh.skeleton,
            skin: r.mesh.skin,
            slot: r.mesh.slot,
            attachment: r.mesh.attachment,
            changes,
        })
        .unwrap();
    let opts = AutoWeightOptions {
        locked_bones: [r.a].into(),
        // only B is free; the locked bone's mass stays.
        ..Default::default()
    };
    let plan = r.auto(&opts);
    assert_canonical(&r);
    for v in &sel {
        assert_eq!(r.w(*v as usize, r.a), 0.6, "locked weight moved at {v}");
        assert!((r.w(*v as usize, r.b) - 0.4).abs() < 1e-5);
    }
    // Vertices without locked mass all went to the only free bone.
    let untouched = (0..r.nx * r.ny)
        .find(|v| !sel.contains(&(*v as u32)))
        .unwrap();
    assert!((r.w(untouched, r.b) - 1.0).abs() < 1e-5);
    assert!(plan.changed > 0);
    // Locking everything leaves NoBones.
    let all = AutoWeightOptions {
        locked_bones: [r.a, r.b].into(),
        ..Default::default()
    };
    assert_eq!(
        plan_auto_weights(&r.doc, r.mesh, &all).unwrap_err(),
        PlanError::Weights(WeightError::NoBones)
    );
}

#[test]
fn disconnected_island_uses_the_fallback() {
    let (iv, ii) = grid(4, 3, 60.0);
    let n_main = 21 * 5;
    let mut r = rig(true, Some((iv, ii)));
    let plan = r.auto(&AutoWeightOptions::default());
    let island: Vec<u32> = (n_main as u32..(n_main + 12) as u32).collect();
    assert_eq!(plan.fallback, island);
    assert_canonical(&r);
    // Nearest bone is B; inverse distance makes it dominant but both are bound.
    let v = n_main + 1;
    assert!(r.w(v, r.b) > r.w(v, r.a));
    assert!(r.w(v, r.b) > 0.5);
    // The main strip still solved by heat.
    assert!(r.w(r.centre(0), r.a) > 0.97);
}

#[test]
fn degenerate_triangles_and_stray_vertices_are_reported() {
    // Three collinear extra vertices forming one zero-area triangle, far above the strip.
    let ev = vec![
        Vec2::new(5.0, 30.0),
        Vec2::new(6.0, 30.0),
        Vec2::new(7.0, 30.0),
    ];
    let mut r = rig(true, Some((ev, vec![0, 1, 2])));
    let plan = r.auto(&AutoWeightOptions::default());
    let n = 21 * 5;
    assert_eq!(plan.fallback, vec![n as u32, n as u32 + 1, n as u32 + 2]);
    assert!(!r.weights()[n].0.is_empty());
    assert_canonical(&r);
}

#[test]
fn bone_segments_come_from_the_rest_pose() {
    let r = rig(true, None);
    let d = MeshData::read(&r.doc, r.mesh).unwrap();
    let segs = d.bone_segments(&r.doc, [r.a, r.b]);
    assert_eq!(segs.len(), 2);
    assert_eq!(segs[0].head, Vec2::new(0.0, 0.0));
    assert_eq!(segs[0].tail, Vec2::new(15.0, 0.0));
    assert_eq!(segs[1].head, Vec2::new(25.0, 0.0));
    assert_eq!(segs[1].tail, Vec2::new(40.0, 0.0));
    assert_eq!(d.positions.len(), 21 * 5);
    let _ = r.root;
}

#[test]
fn a_bone_across_a_gap_is_not_visible() {
    // A "C" shape: two arms joined on the left, a gap between them. The tip of the top arm is
    // nearer (in a straight line) to the bottom bone, but the line leaves the mesh.
    let xs = [0.0, 2.0, 10.0];
    let ys = [0.0, 4.0, 6.0, 10.0];
    let mut pos = Vec::new();
    for x in xs {
        for y in ys {
            pos.push(Vec2::new(x, y));
        }
    }
    // index = xi * 4 + yi
    let q = |xi: u32, yi: u32| xi * 4 + yi;
    let mut idx = Vec::new();
    let mut quad = |a: u32, b: u32, c: u32, d: u32| idx.extend([a, b, c, a, c, d]);
    quad(q(0, 0), q(1, 0), q(1, 1), q(0, 1)); // bottom left
    quad(q(1, 0), q(2, 0), q(2, 1), q(1, 1)); // bottom arm
    quad(q(0, 1), q(1, 1), q(1, 2), q(0, 2)); // connector
    quad(q(0, 2), q(1, 2), q(1, 3), q(0, 3)); // top left
    quad(q(1, 2), q(2, 2), q(2, 3), q(1, 3)); // top arm
    let (low, high) = (BoneId::from_u64(1), BoneId::from_u64(2));
    let bones = [
        BoneSegment {
            id: low,
            head: Vec2::new(2.0, 3.5),
            tail: Vec2::new(9.0, 3.5),
        },
        BoneSegment {
            id: high,
            head: Vec2::new(2.0, 9.0),
            tail: Vec2::new(3.0, 9.0),
        },
    ];
    let res = solve_auto_weights(&pos, &idx, &bones, &[], &AutoWeightOptions::default()).unwrap();
    let weight = |v: u32, b: BoneId| {
        res.weights[v as usize]
            .0
            .iter()
            .find(|(x, _)| *x == b)
            .map_or(0.0, |(_, w)| *w)
    };
    let tip = q(2, 2); // (10, 6): straight-line nearest is `low`, but it is occluded
    assert_eq!(pos[tip as usize], Vec2::new(10.0, 6.0));
    assert!(weight(tip, high) > 0.8, "{}", weight(tip, high));
    assert!(weight(q(2, 1), low) > 0.9);
    assert!(res.fallback.is_empty());
}

// ------------------------------------------------------------------ painting

fn dab_params(size: f32) -> BrushParams {
    BrushParams {
        size,
        spacing: 0.25,
        hardness: 1.0,
        falloff: Falloff::Linear,
        opacity: 1.0,
        ..Default::default()
    }
}

fn paint(
    r: &Rig,
    mode: WeightPaintMode,
    size: f32,
    opacity: f32,
    locked: &[BoneId],
    bone: BoneId,
    at: Vec2,
) -> WeightBrushTarget {
    let mut t = WeightBrushTarget::from_document(&r.doc, r.mesh, bone, mode)
        .unwrap()
        .with_locked(locked.iter().copied().collect());
    let mut p = dab_params(size);
    p.opacity = opacity;
    let mut eng = BrushEngine::new(p);
    eng.stroke(
        &mut t,
        &[
            StrokePoint::new(at),
            StrokePoint::new(at + Vec2::new(0.5, 0.0)),
        ],
    );
    t
}

fn apply_and_undo(r: &mut Rig, cmd: Command) {
    let before = r.doc.clone();
    let applied = r.doc.apply(cmd).unwrap();
    assert!(r.doc != before);
    assert_canonical(r);
    let after = r.doc.clone();
    let undone = r.doc.apply(applied.inverse).unwrap();
    assert!(r.doc == before, "undo must restore exactly");
    r.doc.apply(undone.inverse).unwrap();
    assert!(r.doc == after, "redo must reproduce the stroke");
    // the document is left in the redone state
}

#[test]
fn brush_add_subtract_and_one_command() {
    let mut r = rig(true, None);
    r.auto(&AutoWeightOptions::default());
    // Add B in the middle of A's area: only vertices under the dab change.
    let at = Vec2::new(6.0, 0.0);
    let t = paint(&r, WeightPaintMode::Add, 6.0, 0.5, &[], r.b, at);
    let cmd = t.finish(&r.doc).unwrap().expect("changes");
    let Command::SetWeights { changes, .. } = &cmd else {
        panic!("bind already covers B, expected a bare SetWeights")
    };
    assert!(!changes.is_empty());
    assert!(changes.len() < r.nx * r.ny);
    for (v, _) in changes {
        let p = Vec2::new(
            (*v as usize % r.nx) as f32 * STEP,
            ((*v as usize / r.nx) as f32 - 2.0) * STEP,
        );
        assert!(p.distance(at) <= 3.5 + 0.5 + 1e-3, "vertex {v} at {p}");
    }
    let centre = r.centre(3);
    let a_before = r.w(centre, r.a);
    apply_and_undo(&mut r, cmd.clone());
    assert!(r.w(centre, r.b) > 0.3 && r.w(centre, r.a) < a_before);

    // Subtract B again with a hard, full-strength brush: B disappears under it.
    let t = paint(&r, WeightPaintMode::Subtract, 6.0, 1.0, &[], r.b, at);
    let cmd = t.finish(&r.doc).unwrap().unwrap();
    apply_and_undo(&mut r, cmd.clone());
    assert_eq!(r.w(centre, r.b), 0.0);
    assert!((r.w(centre, r.a) - 1.0).abs() < 1e-5);
}

#[test]
fn brush_on_an_unweighted_mesh_and_missing_bind() {
    // Mesh with no weights and no bind: painting yields Transaction[SetMeshBind, SetWeights].
    let mut r = rig(false, None);
    let t = paint(
        &r,
        WeightPaintMode::Replace,
        6.0,
        1.0,
        &[],
        r.a,
        Vec2::new(10.0, 0.0),
    );
    let cmd = t.finish(&r.doc).unwrap().unwrap();
    let Command::Transaction { ops, .. } = &cmd else {
        panic!("expected transaction")
    };
    assert!(matches!(ops[0], Command::SetMeshBind { .. }));
    assert!(matches!(ops[1], Command::SetWeights { .. }));
    apply_and_undo(&mut r, cmd);
}

#[test]
fn brush_respects_locks() {
    let mut r = rig(true, None);
    let all: Vec<(u32, VertexWeights)> = (0..(r.nx * r.ny) as u32)
        .map(|v| (v, VertexWeights(vec![(r.a, 0.5), (r.b, 0.5)])))
        .collect();
    r.doc
        .apply(Command::SetWeights {
            skeleton: r.mesh.skeleton,
            skin: r.mesh.skin,
            slot: r.mesh.slot,
            attachment: r.mesh.attachment,
            changes: all,
        })
        .unwrap();
    // Painting a locked bone does nothing.
    let t = paint(
        &r,
        WeightPaintMode::Add,
        10.0,
        1.0,
        &[r.a],
        r.a,
        Vec2::new(20.0, 0.0),
    );
    assert!(t.finish(&r.doc).unwrap().is_none());
    // A is locked, so painting B can only use the 0.5 left over.
    let t = paint(
        &r,
        WeightPaintMode::Add,
        10.0,
        1.0,
        &[r.a],
        r.b,
        Vec2::new(20.0, 0.0),
    );
    // B is the only free bone, already holding all the free mass: nothing to do.
    assert!(t.finish(&r.doc).unwrap().is_none());
    // Painting B up with A unlocked moves mass away from A.
    let t = paint(
        &r,
        WeightPaintMode::Add,
        10.0,
        1.0,
        &[],
        r.b,
        Vec2::new(20.0, 0.0),
    );
    let c = r.centre(10);
    assert!((t.weights()[c].0.iter().find(|(b, _)| *b == r.b).unwrap().1 - 1.0).abs() < 1e-5);
    // With C locked in the mix: three bones, lock the root.
    let mut r2 = rig(true, None);
    let bind = r2.doc.skeletons[&r2.mesh.skeleton].bind_at_rest(r2.root, [r2.root, r2.a, r2.b]);
    r2.doc
        .apply(Command::SetMeshBind {
            skeleton: r2.mesh.skeleton,
            skin: r2.mesh.skin,
            slot: r2.mesh.slot,
            attachment: r2.mesh.attachment,
            bind: Some(bind),
        })
        .unwrap();
    let all: Vec<(u32, VertexWeights)> = (0..(r2.nx * r2.ny) as u32)
        .map(|v| {
            (
                v,
                VertexWeights(vec![(r2.root, 0.25), (r2.a, 0.5), (r2.b, 0.25)]),
            )
        })
        .collect();
    r2.doc
        .apply(Command::SetWeights {
            skeleton: r2.mesh.skeleton,
            skin: r2.mesh.skin,
            slot: r2.mesh.slot,
            attachment: r2.mesh.attachment,
            changes: all,
        })
        .unwrap();
    let t = paint(
        &r2,
        WeightPaintMode::Add,
        10.0,
        1.0,
        &[r2.root],
        r2.b,
        Vec2::new(20.0, 0.0),
    );
    let w = &t.weights()[r2.centre(10)];
    let get = |b| w.0.iter().find(|(x, _)| *x == b).map_or(0.0, |(_, v)| *v);
    assert_eq!(get(r2.root), 0.25, "locked bone moved");
    assert!((get(r2.b) - 0.75).abs() < 1e-5);
    assert_eq!(get(r2.a), 0.0);
    let cmd = t.finish(&r2.doc).unwrap().unwrap();
    apply_and_undo(&mut r2, cmd);
}

#[test]
fn brush_smooth_blends_a_hard_edge() {
    let mut r = rig(true, None);
    let all: Vec<(u32, VertexWeights)> = (0..(r.nx * r.ny))
        .map(|v| {
            let bone = if v % r.nx < 10 { r.a } else { r.b };
            (v as u32, VertexWeights(vec![(bone, 1.0)]))
        })
        .collect();
    r.doc
        .apply(Command::SetWeights {
            skeleton: r.mesh.skeleton,
            skin: r.mesh.skin,
            slot: r.mesh.slot,
            attachment: r.mesh.attachment,
            changes: all,
        })
        .unwrap();
    let edge = Vec2::new(19.0, 0.0);
    let t = paint(&r, WeightPaintMode::Smooth, 8.0, 1.0, &[], r.a, edge);
    let cmd = t.finish(&r.doc).unwrap().unwrap();
    let Command::SetWeights { changes, .. } = &cmd else {
        panic!()
    };
    // far vertices stay hard
    assert!(
        changes
            .iter()
            .all(|(v, _)| (*v as usize % r.nx) >= 6 && (*v as usize % r.nx) <= 13)
    );
    apply_and_undo(&mut r, cmd.clone());
    let (i9, i10) = (r.centre(9), r.centre(10));
    assert!(r.w(i9, r.b) > 0.0 && r.w(i9, r.a) < 1.0);
    assert!(r.w(i10, r.a) > 0.0 && r.w(i10, r.b) < 1.0);
    assert_canonical(&r);
}

fn one_dab(at: Vec2, opacity: f32) -> petunia_paint::Dab {
    petunia_paint::Dab {
        pos: at,
        radius: 1.0,
        opacity,
        hardness: 1.0,
        falloff: Falloff::Linear,
        tilt: None,
    }
}

#[test]
fn nan_coverage_changes_nothing() {
    use petunia_paint::BrushTarget;
    let r = rig(true, None);
    let mut t =
        WeightBrushTarget::from_document(&r.doc, r.mesh, r.a, WeightPaintMode::Replace).unwrap();
    let at = Vec2::new(10.0, 0.0);
    t.stamp(&one_dab(at, f32::NAN));
    t.stamp(&one_dab(Vec2::new(f32::NAN, 0.0), 1.0));
    assert!(t.changed().is_empty());
    assert!(t.finish(&r.doc).unwrap().is_none());
}

#[test]
fn painting_an_unweighted_vertex_moves_mass_off_the_slot_bone() {
    use petunia_paint::BrushTarget;
    let r = rig(true, None);
    assert!(r.weights().is_empty(), "rig starts unweighted");
    let v = r.centre(5);
    let at = Vec2::new(10.0, 0.0);
    let mut t = WeightBrushTarget::from_document(&r.doc, r.mesh, r.a, WeightPaintMode::Add)
        .unwrap()
        .with_value(0.05);
    t.stamp(&one_dab(at, 0.1));
    let w = &t.weights()[v];
    let get = |b: BoneId| w.0.iter().find(|(x, _)| *x == b).map_or(0.0, |(_, x)| *x);
    assert!((get(r.a) - 0.005).abs() < 1e-4, "{w:?}");
    assert!((get(r.root) - 0.995).abs() < 1e-4, "{w:?}");
    assert!((w.0.iter().map(|(_, x)| x).sum::<f32>() - 1.0).abs() < 1e-5);

    // Painting the slot bone itself onto an unweighted vertex is a no-op, not explicit weights.
    let mut t =
        WeightBrushTarget::from_document(&r.doc, r.mesh, r.root, WeightPaintMode::Add).unwrap();
    t.stamp(&one_dab(at, 1.0));
    assert!(t.changed().is_empty());

    // A raw target with no implicit bone keeps the old behaviour (weight appears from nothing).
    let mut raw =
        WeightBrushTarget::new(vec![Vec2::ZERO], &[], &[], r.a, WeightPaintMode::Add, None);
    raw.stamp(&one_dab(Vec2::ZERO, 1.0));
    assert_eq!(raw.weights()[0].0, vec![(r.a, 1.0)]);
}

#[test]
fn raw_target_errors_instead_of_silently_finishing() {
    use petunia_paint::BrushTarget;
    let r = rig(true, None);
    let mut raw =
        WeightBrushTarget::new(vec![Vec2::ZERO], &[], &[], r.a, WeightPaintMode::Add, None);
    raw.stamp(&one_dab(Vec2::ZERO, 1.0));
    assert_eq!(raw.finish(&r.doc).unwrap_err(), PlanError::NoMesh);
    assert!(raw.finish_for(r.mesh).is_some());
    assert!(raw.clone().with_positions(vec![Vec2::ZERO; 3]).is_err());
    assert!(raw.with_positions(vec![Vec2::ONE]).is_ok());
}

#[test]
fn exclude_bones_and_root_are_skipped() {
    let mut r = rig(true, None);
    // Give the root a length so it is a candidate by default.
    let sk = r.doc.skeletons.get_mut(&r.mesh.skeleton).unwrap();
    sk.bones.get_mut(&r.root).unwrap().length = 40.0;
    let plan = plan_auto_weights(&r.doc, r.mesh, &AutoWeightOptions::default()).unwrap();
    let used = weighted_bones(&plan.command.unwrap());
    assert!(!used.contains(&r.root), "root skipped by default");
    assert!(used.contains(&r.a) && used.contains(&r.b));

    let opts = AutoWeightOptions {
        exclude_bones: [r.b].into(),
        ..Default::default()
    };
    let used = weighted_bones(
        &plan_auto_weights(&r.doc, r.mesh, &opts)
            .unwrap()
            .command
            .unwrap(),
    );
    assert!(used.contains(&r.a) && !used.contains(&r.b) && !used.contains(&r.root));

    // Naming the root explicitly includes it.
    let opts = AutoWeightOptions {
        selected_bones: Some([r.root, r.a].into()),
        ..Default::default()
    };
    let used = weighted_bones(
        &plan_auto_weights(&r.doc, r.mesh, &opts)
            .unwrap()
            .command
            .unwrap(),
    );
    assert!(used.contains(&r.root));
}
