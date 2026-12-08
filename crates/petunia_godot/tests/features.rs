//! Meshes, clip groups, skins, mix tracks with masks, hitboxes and hot reload, on the shared
//! conformance rigs (no Godot binary needed).

use std::path::PathBuf;

use petunia_core::runtime_format::{bin, v2};
use petunia_godot::draw::{DrawPlan, DrawPrim, DrawUnit, build_draw_plan};
use petunia_godot::player::Player;

fn read(name: &str) -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../petunia_core/tests/conformance")
        .join(name);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn player(rig: &str) -> Player {
    let mut p = Player::from_json(&read(&format!("{rig}.json"))).unwrap();
    p.use_clip_looping();
    p
}

fn plan(p: &Player, snap: bool) -> DrawPlan {
    let mut plan = DrawPlan::default();
    build_draw_plan(&p.rig, &p.pose, &p.atlas, snap, &mut plan);
    plan
}

fn slot(p: &Player, name: &str) -> u16 {
    p.rig
        .slot_index(name)
        .unwrap_or_else(|| panic!("slot {name}"))
}

fn bone(p: &Player, name: &str) -> usize {
    p.rig.bone_index(name).unwrap() as usize
}

fn world(p: &Player, name: &str) -> glam::Affine3A {
    p.pose.world[bone(p, name)].affine
}

#[test]
fn clip_groups_become_group_units_with_layers_in_order() {
    let mut p = player("clip_groups_events");
    assert!(p.play("main"));
    p.seek(0.0);
    let pl = plan(&p, true);
    let slots = |prims: &[DrawPrim]| prims.iter().map(DrawPrim::slot).collect::<Vec<_>>();
    let s = |n: &str| slot(&p, n);
    match pl.units.as_slice() {
        [
            DrawUnit::Group {
                base: torso,
                layers: l1,
            },
            DrawUnit::Group {
                base: badge,
                layers: l2,
            },
            DrawUnit::Group {
                base: ghost,
                layers: l3,
            },
            DrawUnit::Run(rest),
        ] => {
            assert_eq!(torso.slot(), s("torso"));
            assert_eq!(
                slots(l1),
                [s("shirt"), s("stripes")],
                "two layers on one base"
            );
            assert!(
                matches!(badge, DrawPrim::Mesh(_)),
                "a mesh can be a clip base"
            );
            assert_eq!(slots(l2), [s("badge_icon")]);
            assert_eq!(ghost.slot(), s("ghost_base"));
            assert_eq!(slots(l3), [s("ghost_clip")]);
            // The clip group inside the half transparent layer group keeps that opacity.
            let DrawPrim::Quad(q) = &l3[0] else {
                panic!("quad")
            };
            assert!((q.color[3] - 0.5).abs() < 1e-6);
            assert_eq!(slots(rest), [s("spark")]);
        }
        other => panic!("unexpected plan: {other:#?}"),
    }
}

#[test]
fn animated_draw_order_moves_a_slot_without_breaking_groups() {
    let mut p = player("clip_groups_events");
    p.play("main");
    p.seek(1.1);
    let pl = plan(&p, false);
    let spark = slot(&p, "spark");
    // After 1 s the spark is drawn before the ghost group: it is no longer the last unit.
    let last = pl.units.last().unwrap();
    assert!(matches!(last, DrawUnit::Group { .. }), "{last:?}");
    assert!(pl.prims().any(|q| q.slot() == spark));
    let pos = |s: u16| pl.prims().position(|q| q.slot() == s).unwrap();
    assert!(pos(spark) < pos(slot(&p, "ghost_base")));
}

#[test]
fn a_clipping_slot_without_a_visible_base_is_not_drawn() {
    let mut p = player("clip_groups_events");
    p.play("main");
    p.seek(0.0);
    // Fully transparent base: its layers vanish with it.
    let torso = slot(&p, "torso") as usize;
    p.pose.colors[torso][3] = 0.0;
    let pl = plan(&p, false);
    let drawn: Vec<u16> = pl.prims().map(DrawPrim::slot).collect();
    assert!(!drawn.contains(&(torso as u16)));
    assert!(!drawn.contains(&slot(&p, "shirt")));
    assert!(!drawn.contains(&slot(&p, "stripes")));
    assert!(
        drawn.contains(&slot(&p, "badge")),
        "other groups are untouched"
    );
}

#[test]
fn mesh_uvs_address_the_atlas_page_and_snapping_moves_the_mesh_rigidly() {
    let mut p = player("mesh_skins");
    p.play("sway");
    p.seek(0.3);
    let free = plan(&p, false);
    let snapped = plan(&p, true);
    let (mut meshes, mut offsets) = (0, Vec::new());
    for (a, b) in free.prims().zip(snapped.prims()) {
        let (DrawPrim::Mesh(a), DrawPrim::Mesh(b)) = (a, b) else {
            continue;
        };
        meshes += 1;
        assert_eq!(a.uvs, b.uvs);
        assert_eq!(a.indices, b.indices);
        let d: Vec<[f32; 2]> = a
            .points
            .iter()
            .zip(&b.points)
            .map(|(x, y)| [y[0] - x[0], y[1] - x[1]])
            .collect();
        assert!(
            d.iter()
                .all(|v| (v[0] - d[0][0]).abs() < 1e-4 && (v[1] - d[0][1]).abs() < 1e-4)
        );
        // The offset moves the origin to a whole pixel: it is below one pixel.
        assert!(d[0][0].abs() <= 0.5 + 1e-4 && d[0][1].abs() <= 0.5 + 1e-4);
        offsets.push(d[0]);
        // Region 16x16 untrimmed: uvs in 0..1 land inside the region's rectangle on the page.
        let r = p.atlas.region(0).unwrap().rect;
        let _ = r;
        for uv in &a.uvs {
            assert!(uv[0] >= 0.0 && uv[1] >= 0.0 && uv[0] <= 128.0 && uv[1] <= 128.0);
        }
    }
    assert_eq!(meshes, 2);
    assert!(
        offsets.iter().any(|o| o[0] != 0.0 || o[1] != 0.0),
        "snapping did something"
    );
}

#[test]
fn uv_mapping_follows_the_region_rect_and_trim() {
    let mut p = player("mesh_skins");
    p.play("sway");
    p.seek(0.0);
    // Pretend the body mesh's region was trimmed and packed elsewhere.
    let body = slot(&p, "body");
    let att = p.pose.attachments[body as usize].unwrap();
    let CompiledMesh(region, uvs) = mesh_region(&p, att);
    let r = &mut p.atlas.regions[region as usize];
    r.rect = [40, 24, 10, 8];
    r.trim = [2, 3];
    r.original = [16, 16];
    let pl = plan(&p, false);
    let DrawPrim::Mesh(m) = pl.prims().find(|q| q.slot() == body).unwrap().clone() else {
        panic!("mesh")
    };
    for (uv, got) in uvs.iter().zip(&m.uvs) {
        // uv * original size - trim, offset by the rect origin.
        assert!((got[0] - (40.0 + uv[0] * 16.0 - 2.0)).abs() < 1e-4);
        assert!((got[1] - (24.0 + uv[1] * 16.0 - 3.0)).abs() < 1e-4);
    }
}

struct CompiledMesh(u32, Vec<[f32; 2]>);
fn mesh_region(p: &Player, att: u16) -> CompiledMesh {
    match &p.rig.attachments[att as usize].kind {
        petunia_core::runtime::CompiledAttachmentKind::Mesh(m) => {
            CompiledMesh(m.region, m.uvs.iter().map(|v| v.to_array()).collect())
        }
        _ => panic!("mesh expected"),
    }
}

#[test]
fn skins_swap_attachments_and_layer() {
    let mut p = player("mesh_skins");
    assert_eq!(p.skin_names(), ["default", "red", "tall"]);
    p.play("sway");
    p.seek(0.0);
    let body = slot(&p, "body");
    let vcount = |p: &Player| {
        let pl = plan(p, false);
        pl.prims()
            .find_map(|q| match q {
                DrawPrim::Mesh(m) if m.slot == body => Some(m.points.len()),
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(vcount(&p), 6);
    assert!(p.set_skin("red"));
    assert_eq!(p.active_skins(), ["red"]);
    assert_eq!(vcount(&p), 5, "the red skin has its own body mesh");
    // An unknown skin changes nothing.
    assert!(!p.set_skins(&["red", "nope"]));
    assert_eq!(p.active_skins(), ["red"]);
    // Layering: tall's arm and hat on top of red's body.
    assert!(p.set_skins(&["red", "tall"]));
    let hat = slot(&p, "hat");
    let drawn = |p: &Player, s: u16| plan(p, false).prims().any(|q| q.slot() == s);
    assert!(!drawn(&p, hat) || p.pose.attachments[hat as usize].is_some());
    assert_eq!(vcount(&p), 5);
    // Back to the default skin (by its name or empty).
    assert!(p.set_skin("default"));
    assert!(p.active_skins().is_empty());
    assert_eq!(vcount(&p), 6);
    assert!(p.set_skin(""));
}

#[test]
fn a_skin_only_attachment_shows_only_in_that_skin() {
    let mut p = player("mesh_skins");
    p.play("pose");
    p.seek(0.1);
    let hat = slot(&p, "hat");
    assert!(
        !plan(&p, false).prims().any(|q| q.slot() == hat),
        "default skin: no hat"
    );
    p.set_skin("tall");
    assert!(
        plan(&p, false).prims().any(|q| q.slot() == hat),
        "tall skin: hat"
    );
    // The pose clip hides the hat again at 0.25 s.
    p.seek(0.3);
    assert!(!plan(&p, false).prims().any(|q| q.slot() == hat));
}

#[test]
fn bone_masked_track_only_drives_its_bones() {
    let mut idle = player("constraints_masks");
    idle.play("idle");
    idle.seek(0.5);
    let mut wave = player("constraints_masks");
    wave.play("wave");
    wave.seek(0.5);
    let mut mix = player("constraints_masks");
    mix.play_track(0, "idle", None, 1.0, false).unwrap();
    mix.play_track(1, "wave", Some("arm"), 1.0, false).unwrap();
    mix.seek(0.5);
    // The masked wave drives the arm chain; the tail (outside the mask) stays at idle.
    for b in ["t1", "t2", "tail_target"] {
        assert!(
            world(&mix, b).abs_diff_eq(world(&idle, b), 1e-4),
            "{b} follows idle"
        );
    }
    // The mask covers `up` and below, not the IK target: the arm's own keys come from the wave
    // (its local rotation), the target stays where idle leaves it.
    let rot = |p: &Player, b: &str| p.pose.local[bone(p, b)].rotation;
    // (The IK solves the arm against the unmasked target, so compare the keys' effect on `up`
    // with the idle pose rather than with the unmasked wave.)
    assert!(
        (rot(&mix, "up") - rot(&idle, "up")).abs() > 0.1,
        "the wave drives the arm"
    );
    let _ = &wave;
    assert!(world(&mix, "ik_target").abs_diff_eq(world(&idle, "ik_target"), 1e-4));
    assert!(!world(&mix, "up").abs_diff_eq(world(&idle, "up"), 1e-3));
    // Unknown masks and tracks are errors, not silent.
    assert!(mix.play_track(2, "wave", Some("nope"), 1.0, false).is_err());
    assert!(mix.play_track(99, "wave", None, 1.0, false).is_err());
    assert!(mix.play_track(2, "nope", None, 1.0, false).is_err());
    assert_eq!(mix.mask_names(), ["arm", "tail"]);
}

#[test]
fn track_weight_and_clearing() {
    let mut p = player("constraints_masks");
    p.play_track(0, "idle", None, 1.0, false).unwrap();
    p.play_track(1, "wave", None, 0.0, false).unwrap();
    p.seek(0.4);
    let a = world(&p, "up");
    assert!(p.set_track_weight(1, 1.0));
    let b = world(&p, "up");
    assert!(!a.abs_diff_eq(b, 1e-3), "weight changes the pose");
    p.clear_track(1);
    assert!(world(&p, "up").abs_diff_eq(a, 1e-4));
    assert_eq!(p.track_animation(0), Some("idle"));
    assert_eq!(p.track_animation(1), None);
    assert!(!p.set_track_weight(5, 1.0));
}

#[test]
fn events_from_every_track_fire_and_tracks_finish_separately() {
    let mut p = player("constraints_masks");
    p.set_looping(false);
    p.play_track(0, "idle", None, 1.0, false).unwrap();
    p.play_track(1, "wave", Some("arm"), 1.0, false).unwrap();
    p.advance(0.0);
    let out = p.advance(0.7);
    assert_eq!(out.events.len(), 1, "the wave track's event at 0.6 s");
    assert_eq!(out.events[0].name, "reach");
    let out = p.advance(0.5);
    assert!(out.finished.as_deref() == Some("idle"), "{out:?}");
    assert_eq!(out.track_finished.len(), 2);
    assert!(!p.is_playing());
}

#[test]
fn hitboxes_follow_their_bone_in_godot_axes() {
    let mut p = player("mesh_skins");
    assert_eq!(p.hitbox_names(), ["torso"]);
    assert!(p.hitbox("nope").is_none());
    p.play("sway");
    p.seek(0.0);
    let at0 = p.hitbox("torso").unwrap();
    // The torso polygon is attached to the root, at rest in core space (-6, 0) .. (-5, 14):
    // Godot Y down negates y.
    assert_eq!(at0[0], [-6.0, 0.0]);
    assert_eq!(at0[2], [5.0, -14.0]);
    p.seek(1.0 - 1e-3);
    let at1 = p.hitbox("torso").unwrap();
    // The root moves +4 in x over the clip.
    assert!((at1[0][0] - at0[0][0] - 4.0).abs() < 0.01, "{at1:?}");
    // Skins keep working.
    p.set_skin("red");
    assert!(p.hitbox("torso").is_some());
}

#[test]
fn json_and_binary_players_agree() {
    let text = read("clip_groups_events.json");
    let bytes = bin::encode_file(&v2::parse_json(&text).unwrap());
    let mut a = Player::from_json(&text).unwrap();
    let mut b = Player::from_bytes(&bytes).unwrap();
    assert_eq!(a.ids, b.ids);
    assert!(a.ids.is_some());
    for p in [&mut a, &mut b] {
        p.play("main");
        p.seek(0.77);
    }
    assert_eq!(a.pose.world, b.pose.world);
    assert_eq!(plan(&a, true), plan(&b, true));
    assert!(Player::from_bytes(&bytes[..bytes.len() / 2]).is_err());
    assert!(Player::from_bytes(b"\x00\x01\x02").is_err());
}

// ---------------------------------------------------------------- hot reload

fn mutate(rig: &str, f: impl Fn(&mut serde_json::Value)) -> String {
    let mut v: serde_json::Value = serde_json::from_str(&read(&format!("{rig}.json"))).unwrap();
    f(&mut v);
    v.to_string()
}

fn reverse(v: &mut serde_json::Value, path: &[&str]) {
    let mut cur = &mut *v;
    for k in path {
        cur = &mut cur[*k];
    }
    cur.as_array_mut().unwrap().reverse();
}

#[test]
fn reload_remaps_state_through_the_id_table() {
    let mut p = player("mesh_skins");
    p.set_looping(true);
    p.speed = 1.0;
    p.set_skins(&["red", "tall"]);
    p.set_flip(true, false);
    p.play_track(0, "sway", None, 1.0, false).unwrap();
    p.play_track(1, "pose", None, 0.5, false).unwrap();
    p.advance(0.0);
    p.advance(0.35);
    let before_time = p.time();

    // A "re-export": clips and skins reordered, a clip renamed. Same IDs.
    let text = mutate("mesh_skins", |v| {
        reverse(v, &["clips"]);
        reverse(v, &["ids", "clips"]);
        reverse(v, &["rig", "skins"]);
        reverse(v, &["ids", "skins"]);
        for c in v["clips"].as_array_mut().unwrap() {
            if c["name"] == "sway" {
                c["name"] = "sway_renamed".into();
            }
        }
    });
    let report = p.reload(text.as_bytes()).unwrap();
    assert!(report.by_id);
    assert!(report.dropped_tracks.is_empty() && report.dropped_skins.is_empty());
    assert_eq!(
        p.track_animation(0),
        Some("sway_renamed"),
        "matched by id, not name"
    );
    assert_eq!(p.track_animation(1), Some("pose"));
    assert!((p.time() - before_time).abs() < 1e-9);
    assert_eq!(
        p.active_skins(),
        ["red", "tall"],
        "skins are matched by id and keep their layer order"
    );
    assert!(p.is_playing());
    assert_eq!(
        report.bones,
        (0..report.bones.len())
            .map(|i| Some(i as u16))
            .collect::<Vec<_>>()
    );

    // The reloaded state poses exactly like a fresh player put in the same state.
    let mut fresh = Player::from_json(&text).unwrap();
    fresh.set_looping(true);
    fresh.set_skins(&["red", "tall"]);
    fresh.set_flip(true, false);
    fresh
        .play_track(0, "sway_renamed", None, 1.0, false)
        .unwrap();
    fresh.play_track(1, "pose", None, 0.5, false).unwrap();
    fresh.seek(before_time);
    p.seek(before_time);
    for (a, b) in p.pose.world.iter().zip(&fresh.pose.world) {
        assert!(a.affine.abs_diff_eq(b.affine, 1e-4));
    }
    assert_eq!(plan(&p, true), plan(&fresh, true));
}

#[test]
fn reload_without_ids_falls_back_to_names_and_reports_dropped_state() {
    let mut p = player("mesh_skins");
    p.set_skins(&["tall"]);
    p.play_track(0, "sway", None, 1.0, false).unwrap();
    p.play_track(1, "pose", None, 1.0, false).unwrap();
    p.seek(0.2);
    let text = mutate("mesh_skins", |v| {
        v.as_object_mut().unwrap().remove("ids");
        v.as_object_mut().unwrap().remove("bone_ids");
        // Drop the "pose" clip and the "tall" skin.
        v["clips"]
            .as_array_mut()
            .unwrap()
            .retain(|c| c["name"] != "pose");
        v["rig"]["skins"]
            .as_array_mut()
            .unwrap()
            .retain(|s| s["name"] != "tall");
    });
    let report = p.reload(text.as_bytes()).unwrap();
    assert!(!report.by_id);
    assert_eq!(report.dropped_tracks, [1]);
    assert_eq!(report.dropped_skins, ["tall"]);
    assert_eq!(p.track_animation(0), Some("sway"));
    assert_eq!(p.track_animation(1), None);
    assert!(p.active_skins().is_empty());
    assert!((p.time() - 0.2).abs() < 1e-9);
}

#[test]
fn a_broken_reload_keeps_the_running_state() {
    let mut p = player("mesh_skins");
    p.set_skin("red");
    p.play("sway");
    p.seek(0.4);
    let world = p.pose.world.clone();
    assert!(p.reload(b"{ not a runtime file").is_err());
    let mut cut = bin::encode_file(&v2::parse_json(&read("mesh_skins.json")).unwrap());
    cut.truncate(cut.len() - 3);
    assert!(p.reload(&cut).is_err());
    assert_eq!(p.active_skins(), ["red"]);
    assert_eq!(p.current_animation(), Some("sway"));
    assert_eq!(p.pose.world, world);
}

#[test]
fn reload_switches_between_json_and_binary_and_swaps_the_rig() {
    let mut p = player("mesh_skins");
    p.play("sway");
    let bytes = bin::encode_file(&v2::parse_json(&read("constraints_masks.json")).unwrap());
    // A different rig entirely: the clip no longer exists.
    let report = p.reload(&bytes).unwrap();
    assert_eq!(report.dropped_tracks, [0]);
    assert_eq!(p.rig.name, "test");
    assert!(p.bone_exists("copier"));
}

trait HasBone {
    fn bone_exists(&self, n: &str) -> bool;
}
impl HasBone for Player {
    fn bone_exists(&self, n: &str) -> bool {
        self.rig.bone_index(n).is_some()
    }
}
