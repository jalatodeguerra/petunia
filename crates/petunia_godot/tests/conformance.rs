//! The shared conformance rigs (`crates/petunia_core/tests/conformance`) played through the
//! code the `PetuniaSkeleton2D` node runs (`Player`, `build_draw_plan`, `convert`), converted
//! back from Godot axes to core space and compared with core's goldens.

use std::path::PathBuf;

use petunia_core::conformance::*;
use petunia_core::runtime::CompiledAttachmentKind;
use petunia_core::runtime_format::{bin, v2};
use petunia_godot::convert::{from_godot_2d_point, to_core_mat6};
use petunia_godot::draw::{DrawPlan, DrawPrim, DrawUnit, bone_transform, build_draw_plan};
use petunia_godot::player::Player;

const RIGS: [&str; 4] = [
    "mesh_skins",
    "clip_groups_events",
    "constraints_masks",
    "gate",
];

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../petunia_core/tests/conformance")
}

fn read(name: &str) -> String {
    let p = dir().join(name);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// Play one scenario on a player and collect core-space frames from what the node would draw.
fn run(p: &mut Player, sc: &Scenario) -> Vec<Frame> {
    assert_eq!(sc.times[0], 0.0, "scenarios start at 0");
    p.use_clip_looping();
    p.speed = 1.0;
    p.stop();
    let skins: Vec<&str> = sc.skins.iter().map(String::as_str).collect();
    assert!(p.set_skins(&skins), "{}: skins {:?}", sc.name, sc.skins);
    p.set_flip(sc.scale[0] < 0.0, sc.scale[1] < 0.0);
    for (i, t) in sc.tracks.iter().enumerate() {
        p.play_track(i, &t.clip, t.mask.as_deref(), t.weight, t.additive)
            .unwrap_or_else(|e| panic!("{}: {e}", sc.name));
    }
    let mut frames = Vec::new();
    let mut plan = DrawPlan::default();
    let mut prev = 0.0;
    for &t in &sc.times {
        let out = p.advance(t - prev);
        prev = t;
        // No snapping: conformance compares geometry, snapping has its own test.
        build_draw_plan(&p.rig, &p.pose, &p.atlas, false, &mut plan);
        let mut f = Frame {
            time: t,
            slot_attachment: p.pose.attachments.clone(),
            slot_color: p.pose.colors.clone(),
            draw_order: p.pose.draw_order.clone(),
            ..Frame::default()
        };
        for i in 0..p.rig.bones.len() {
            let m = bone_transform(&p.pose, i).unwrap();
            f.bone_world.push(to_core_mat6(&m));
            f.bone_flipped.push(m.determinant() < 0.0);
        }
        for prim in plan.prims() {
            if let DrawPrim::Mesh(m) = prim {
                f.mesh_vertices.push(MeshOut {
                    slot: m.slot,
                    attachment: m.attachment,
                    vertices: m.points.iter().map(|q| from_godot_2d_point(*q)).collect(),
                });
            }
        }
        f.mesh_vertices.sort_by_key(|m| m.slot);
        for prim in plan.prims() {
            if let DrawPrim::Quad(q) = prim {
                // The quad is the stored (trimmed) rect; the golden has the original image's
                // corners, so undo the trim.
                let r = p.atlas.region(q.region).expect("drawn region exists");
                let [x, y, _, _] = q.dst;
                let (x, y) = (x - r.trim[0] as f32, y - r.trim[1] as f32);
                let (w, h) = (r.original[0] as f32, r.original[1] as f32);
                let pt = |px: f32, py: f32| from_godot_2d_point(q.xf.apply([px, py]));
                f.sprites.push(SpriteOut {
                    slot: q.slot,
                    attachment: q.attachment,
                    cel: match &p.rig.attachments[q.attachment as usize].kind {
                        CompiledAttachmentKind::Sequence { .. } => p.pose.cels[q.slot as usize],
                        _ => -1,
                    },
                    region: q.region,
                    corners: [pt(x, y), pt(x + w, y), pt(x + w, y + h), pt(x, y + h)],
                });
            }
        }
        f.sprites.sort_by_key(|s| s.slot);
        for (i, a) in p.rig.attachments.iter().enumerate() {
            if let CompiledAttachmentKind::Hitbox { name, .. } = &a.kind {
                f.hitboxes.push(HitboxOut {
                    attachment: i as u16,
                    name: name.clone(),
                    points: p
                        .hitbox(name)
                        .unwrap()
                        .iter()
                        .map(|q| from_godot_2d_point(*q))
                        .collect(),
                });
            }
        }
        for u in &plan.units {
            if let DrawUnit::Group { base, layers } = u {
                f.clip_groups.push(ClipGroup {
                    base: base.slot(),
                    layers: layers.iter().map(DrawPrim::slot).collect(),
                });
            }
        }
        f.events = out
            .events
            .iter()
            .map(|e| EventOut {
                name: e.name.clone(),
                int: e.int,
                float: e.float,
                string: e.string.clone(),
            })
            .collect();
        // What the plan draws is the golden draw order restricted to visible slots.
        let visible: Vec<u16> = f
            .draw_order
            .iter()
            .copied()
            .filter(|s| is_visible(p, &f, *s))
            .collect();
        let drawn: Vec<u16> = plan.prims().map(DrawPrim::slot).collect();
        let mut sorted_visible = visible.clone();
        let mut sorted_drawn = drawn.clone();
        sorted_visible.sort_unstable();
        sorted_drawn.sort_unstable();
        // Clipping layers whose base is hidden are dropped, which `is_visible` cannot see.
        for s in &sorted_drawn {
            assert!(
                sorted_visible.contains(s),
                "{}: slot {s} drawn but hidden",
                sc.name
            );
        }
        assert_eq!(
            drawn,
            in_plan_order(&visible, &drawn),
            "{}: draw order",
            sc.name
        );
        frames.push(f);
    }
    frames
}

fn in_plan_order(visible: &[u16], drawn: &[u16]) -> Vec<u16> {
    visible
        .iter()
        .copied()
        .filter(|s| drawn.contains(s))
        .collect()
}

fn is_visible(p: &Player, f: &Frame, slot: u16) -> bool {
    let Some(a) = f.slot_attachment[slot as usize] else {
        return false;
    };
    let Some(att) = p.rig.attachments.get(a as usize) else {
        return false;
    };
    let alpha = f.slot_color[slot as usize][3].clamp(0.0, 1.0)
        * p.rig.slots[slot as usize].group_alpha.clamp(0.0, 1.0);
    alpha > 0.0
        && match &att.kind {
            CompiledAttachmentKind::Hitbox { .. } => false,
            CompiledAttachmentKind::Sequence { cels } => {
                usize::try_from(f.slot_attachment_cel(slot, p)).is_ok_and(|c| c < cels.len())
            }
            _ => true,
        }
}

trait CelOf {
    fn slot_attachment_cel(&self, slot: u16, p: &Player) -> i32;
}
impl CelOf for Frame {
    fn slot_attachment_cel(&self, slot: u16, p: &Player) -> i32 {
        p.pose.cels[slot as usize]
    }
}

fn check(rig_name: &str, bytes: &[u8]) {
    let golden = parse_golden(&read(&format!("{rig_name}.golden.json"))).unwrap();
    assert_eq!(golden.rig_file, format!("{rig_name}.json"));
    let mut p = Player::from_bytes(bytes).unwrap();
    for sc in &golden.scenarios {
        let frames = run(&mut p, sc);
        let diffs = compare_scenario(sc, &frames, golden.tolerance);
        assert!(
            diffs.is_empty(),
            "{rig_name}/{}: {} mismatches, first: {:#?}",
            sc.name,
            diffs.len(),
            &diffs[..diffs.len().min(8)]
        );
    }
}

#[test]
fn json_rigs_match_the_goldens_through_the_godot_path() {
    for name in RIGS {
        check(name, read(&format!("{name}.json")).as_bytes());
    }
}

#[test]
fn binary_rigs_match_the_goldens_through_the_godot_path() {
    for name in RIGS {
        let file = v2::parse_json(&read(&format!("{name}.json"))).unwrap();
        let bytes = bin::encode_file(&file);
        assert!(bin::is_binary(&bytes));
        check(name, &bytes);
    }
}

#[test]
fn the_goldens_have_something_to_check() {
    let mut meshes = 0;
    let mut events = 0;
    let mut groups = 0;
    let mut hitboxes = 0;
    for name in RIGS {
        let g = parse_golden(&read(&format!("{name}.golden.json"))).unwrap();
        for f in g.scenarios.iter().flat_map(|s| &s.frames) {
            meshes += f.mesh_vertices.len();
            events += f.events.len();
            groups += f.clip_groups.len();
            hitboxes += f.hitboxes.len();
        }
    }
    assert!(meshes > 0 && events > 0 && groups > 0 && hitboxes > 0);
    let g = parse_golden(&read("mesh_skins.golden.json")).unwrap();
    let sprites = g
        .scenarios
        .iter()
        .flat_map(|s| &s.frames)
        .flat_map(|f| &f.sprites);
    assert!(
        sprites.clone().any(|s| s.cel >= 0),
        "cel quads are compared"
    );
    assert!(
        sprites.clone().any(|s| s.cel < 0),
        "sprite quads are compared"
    );
}

#[test]
fn a_wrong_adapter_would_be_caught() {
    let golden = parse_golden(&read("mesh_skins.golden.json")).unwrap();
    let sc = &golden.scenarios[0];
    let mut p = Player::from_json(&read("mesh_skins.json")).unwrap();
    let good = run(&mut p, sc);
    assert!(compare_scenario(sc, &good, golden.tolerance).is_empty());
    // A missing Y flip, a skewed vertex, a wrong draw order, a lost event: each is reported.
    let mut bad = good.clone();
    bad[1].bone_world[1][5] = -bad[1].bone_world[1][5];
    assert!(!compare_scenario(sc, &bad, golden.tolerance).is_empty());
    let mut bad = good.clone();
    bad[2].mesh_vertices[0].vertices[0][0] += 0.01;
    assert!(!compare_scenario(sc, &bad, golden.tolerance).is_empty());
    let mut bad = good.clone();
    bad[0].draw_order.reverse();
    assert!(!compare_scenario(sc, &bad, golden.tolerance).is_empty());
    let mut bad = good;
    bad.pop();
    assert!(!compare_scenario(sc, &bad, golden.tolerance).is_empty());
}
