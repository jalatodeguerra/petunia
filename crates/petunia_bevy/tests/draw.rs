//! Geometry and clip coverage: the engine-independent part of rendering.

mod common;

use glam::Vec2;
use petunia_bevy::asset::{Atlas, Region};
use petunia_bevy::clip::rasterize_coverage;
use petunia_bevy::draw::{
    DrawContext, DrawSlot, build_draw_list, build_slot, clip_groups_valid, round_half_up,
};
use petunia_core::eval::{InstanceState, PoseBuffer, reset};
use petunia_core::runtime::{CompiledAttachmentKind, CompiledCel};

fn setup() -> (common::TestRig, Atlas, PoseBuffer) {
    let t = common::build();
    let rig = petunia_bevy::PetuniaRig::from_json(&t.json).unwrap();
    let mut pose = PoseBuffer::new(&t.rig);
    let mut st = InstanceState::new(1);
    reset(&mut st, &mut pose, &t.rig);
    (t, rig.atlas, pose)
}

fn size(_: usize) -> Option<[u32; 2]> {
    Some([64, 64])
}

fn one(t: &common::TestRig, atlas: &Atlas, pose: &PoseBuffer, slot: &str, snap: bool) -> DrawSlot {
    let mut out = DrawSlot::default();
    let mut scratch = Vec::new();
    let s = t.rig.slot_index(slot).unwrap();
    let cx = DrawContext {
        rig: &t.rig,
        pose,
        atlas,
        snap,
        page_size: &size,
    };
    assert!(build_slot(&cx, s, &mut scratch, &mut out));
    out
}

#[test]
fn half_up_rounding() {
    assert_eq!(round_half_up(0.5), 1.0);
    assert_eq!(round_half_up(-0.5), 0.0);
    assert_eq!(round_half_up(1.49), 1.0);
    assert_eq!(round_half_up(-1.5), -1.0);
    assert_eq!(round_half_up(2.0), 2.0);
}

#[test]
fn sprite_quad_follows_the_p1_convention() {
    let (t, atlas, pose) = setup();
    // body: pivot (4,4), 8x8 region 0 at page (0,0); hip origin is (0.5, 10).
    let d = one(&t, &atlas, &pose, "body", false);
    // Image pixel (u, v) -> local (u - px, py - v): TL (0,0) -> (-4, 4), BR (8,8) -> (4, -4).
    assert_eq!(
        d.positions,
        [
            Vec2::new(-3.5, 14.0),
            Vec2::new(4.5, 14.0),
            Vec2::new(4.5, 6.0),
            Vec2::new(-3.5, 6.0)
        ]
    );
    assert_eq!(d.uvs[0], Vec2::new(0.0, 0.0));
    assert_eq!(d.uvs[2], Vec2::new(8.0 / 64.0, 8.0 / 64.0));
    assert_eq!(d.indices, [0, 1, 2, 0, 2, 3]);
    assert_eq!(d.color, [1.0, 1.0, 1.0, 1.0]);
    // Snapped: the origin (0.5, 10) rounds half-up to (1, 10), the whole quad moves with it.
    let s = one(&t, &atlas, &pose, "body", true);
    assert_eq!(s.positions[0], Vec2::new(-3.0, 14.0));
    assert_eq!(s.positions[2], Vec2::new(5.0, 6.0));
}

#[test]
fn cel_quad_uses_offset_and_trim() {
    let (mut t, mut atlas, mut pose) = setup();
    let slot = t.rig.slot_index("body").unwrap();
    let att = pose.attachments[slot as usize].unwrap() as usize;
    t.rig.attachments[att].kind = CompiledAttachmentKind::Sequence {
        cels: vec![CompiledCel {
            region: 0,
            offset: Vec2::new(2.0, 3.0),
        }],
    };
    // The stored 6x5 pixels sit at (1, 2) inside an 8x8 original, at page (10, 20).
    atlas.regions[0] = Region {
        page: 0,
        rect: [10, 20, 6, 5],
        trim: [1, 2],
        original: [8, 8],
    };
    pose.cels[slot as usize] = 0;
    let d = one(&t, &atlas, &pose, "body", false);
    // Cel pixel (u, v) of the original -> layer pixel offset + (u, v) -> local (x, -y); the
    // stored rect starts at original pixel (1, 2): TL = (2 + 1, -(3 + 2)) = (3, -5), plus the hip.
    assert_eq!(d.positions[0], Vec2::new(0.5 + 3.0, 10.0 - 5.0));
    assert_eq!(d.positions[2], Vec2::new(0.5 + 3.0 + 6.0, 10.0 - 5.0 - 5.0));
    assert_eq!(d.uvs[0], Vec2::new(10.0 / 64.0, 20.0 / 64.0));
    assert_eq!(d.uvs[2], Vec2::new(16.0 / 64.0, 25.0 / 64.0));
    // An empty cel draws nothing.
    pose.cels[slot as usize] = -1;
    let mut out = DrawSlot::default();
    let cx = DrawContext {
        rig: &t.rig,
        pose: &pose,
        atlas: &atlas,
        snap: false,
        page_size: &size,
    };
    assert!(!build_slot(&cx, slot, &mut Vec::new(), &mut out));
}

#[test]
fn draw_list_skips_hitboxes_and_missing_pages_and_orders_back_to_front() {
    let (t, atlas, pose) = setup();
    let mut list = Vec::new();
    build_draw_list(&t.rig, &pose, &atlas, false, &size, &mut list);
    let slots: Vec<u16> = list.iter().map(|d| d.slot).collect();
    let hurt = t.rig.slot_index("hurt").unwrap();
    assert!(!slots.contains(&hurt));
    assert_eq!(slots.len(), t.rig.slots.len() - 1);
    assert!(
        slots
            .windows(2)
            .all(|w| pose.draw_order.iter().position(|s| *s == w[0])
                < pose.draw_order.iter().position(|s| *s == w[1]))
    );
    // Clipping layers know their base.
    let base = t.rig.slot_index("base").unwrap();
    for name in ["paint1", "paint2"] {
        let d = list
            .iter()
            .find(|d| d.slot == t.rig.slot_index(name).unwrap())
            .unwrap();
        assert_eq!(d.clip_base, Some(base));
    }
    // Pages not loaded yet: nothing to draw, no panic.
    build_draw_list(&t.rig, &pose, &atlas, false, &|_| None, &mut list);
    assert!(list.is_empty());
}

#[test]
fn mesh_uvs_are_normalised_over_the_original_image() {
    let (t, mut atlas, pose) = setup();
    let slot = t.rig.slot_index("skinned").unwrap();
    let att = pose.attachments[slot as usize].unwrap() as usize;
    let CompiledAttachmentKind::Mesh(m) = &t.rig.attachments[att].kind else {
        panic!()
    };
    atlas.regions[m.region as usize] = Region {
        page: 0,
        rect: [16, 8, 6, 6],
        trim: [1, 1],
        original: [8, 8],
    };
    let d = one(&t, &atlas, &pose, "skinned", false);
    // uv (0,0) is original pixel (0,0) = stored (-1,-1); uv (1,1) is original (8,8) = stored (7,7).
    assert_eq!(d.uvs[0], Vec2::new(15.0 / 64.0, 7.0 / 64.0));
    assert_eq!(d.uvs[2], Vec2::new(23.0 / 64.0, 15.0 / 64.0));
    assert_eq!(d.positions.len(), 4);
    assert_eq!(d.indices.len(), 6);
}

/// Alpha 0 in page column 3 (relative to each 8-wide region), 255 elsewhere.
fn alpha(x: u32, _y: u32) -> u8 {
    if x % 8 == 3 { 0 } else { 255 }
}

#[test]
fn coverage_matches_the_drawn_pixels() {
    let (t, atlas, pose) = setup();
    let d = one(&t, &atlas, &pose, "base", false);
    // base quad spans x -3.5..4.5, y 6..14, region 1 (page x 8..16): column 3 of the region is
    // transparent. Pixel centres are on the integer grid + 0.5.
    let c = rasterize_coverage(&d, [64, 64], &|x, y| alpha(x, y), 1).unwrap();
    assert_eq!((c.left, c.top), (-4.0, 14.0));
    assert_eq!((c.width, c.height), (9, 8));
    // Pixel centre (-3.5, 13.5) is the region's first column: covered. World x -0.5 is image
    // column 3 (u = x + 3.5 = 3.0..: centre -0.5 -> u 3.0 is the boundary; check by sample).
    // The quad's left edge is x = -3.5, so texel column 0 (x -4..-3, centre -3.5) sits on the
    // edge: half-open texels include the left/top edge and exclude the right/bottom one.
    assert_eq!(c.sample(Vec2::new(-3.5, 13.5)), 1.0, "left edge included");
    assert_eq!(c.sample(Vec2::new(4.5, 13.5)), 0.0, "right edge excluded");
    assert_eq!(c.sample(Vec2::new(0.5, 6.5)), 1.0, "last row");
    assert_eq!(c.sample(Vec2::new(0.5, 5.5)), 0.0, "below the bottom edge");
    assert_eq!(c.sample(Vec2::new(-2.5, 13.5)), 1.0);
    // Texel centre x = -0.5 is image u = x + 3.5 = 3: the transparent column.
    assert_eq!(c.sample(Vec2::new(-0.5, 13.5)), 0.0);
    assert_eq!(c.sample(Vec2::new(0.5, 13.5)), 1.0);
    assert_eq!(c.sample(Vec2::new(100.0, 0.0)), 0.0);
}

#[test]
fn coverage_scales_with_base_alpha_and_handles_rotation_and_meshes() {
    let (t, atlas, mut pose) = setup();
    // Half-transparent base scales the mask.
    let mut d = one(&t, &atlas, &pose, "base", false);
    d.color[3] = 0.5;
    let c = rasterize_coverage(&d, [64, 64], &|_, _| 255, 1).unwrap();
    assert_eq!(c.sample(Vec2::new(-2.5, 13.5)), 128.0 / 255.0);
    // A rotated hip: the quad no longer fits an axis-aligned pixel grid; the mask still covers
    // exactly the texels whose centres fall inside.
    pose.world[1].affine =
        petunia_core::glam::Affine3A::from_rotation_z(0.6) * pose.world[1].affine;
    let d = one(&t, &atlas, &pose, "base", false);
    let c = rasterize_coverage(&d, [64, 64], &|_, _| 255, 1).unwrap();
    let area = c.data.iter().filter(|v| **v == 255).count() as f32;
    assert!(
        (area - 64.0).abs() <= 8.0,
        "rotated 8x8 quad covers about 64 texels, got {area}"
    );
    // A skinned mesh base works the same way (any DrawSlot does).
    let m = one(&t, &atlas, &pose, "skinned", false);
    let cm = rasterize_coverage(&m, [64, 64], &|_, _| 255, 2).unwrap();
    assert_eq!(cm.scale, 2);
    assert_eq!(cm.data.len() as u32, cm.width * cm.height);
    assert!(cm.data.contains(&255));
    // Nothing visible: no mask.
    assert!(rasterize_coverage(&d, [64, 64], &|_, _| 0, 1).is_none());
}

fn quad(slot: u16, clip_base: Option<u16>) -> DrawSlot {
    DrawSlot {
        slot,
        clip_base,
        ..Default::default()
    }
}

#[test]
fn clipping_slots_must_directly_follow_their_base() {
    let mut ok = Vec::new();
    // base(1), clip(2 -> 1), clip(3 -> 1): one group.
    let list = [
        quad(0, None),
        quad(1, None),
        quad(2, Some(1)),
        quad(3, Some(1)),
    ];
    clip_groups_valid(&list, &mut ok);
    assert_eq!(ok, [true; 4]);
    // Something in between ends the group: the late clip of slot 1 draws nothing.
    let list = [
        quad(1, None),
        quad(2, Some(1)),
        quad(0, None),
        quad(3, Some(1)),
    ];
    clip_groups_valid(&list, &mut ok);
    assert_eq!(ok, [true, true, true, false]);
    // A clip layer whose base is not directly below it (or missing) is not drawn; one after
    // a different base's clip group still is not part of it.
    let list = [quad(1, None), quad(2, Some(1)), quad(4, Some(9))];
    clip_groups_valid(&list, &mut ok);
    assert_eq!(ok, [true, true, false]);
    let list = [quad(5, Some(1)), quad(1, None)];
    clip_groups_valid(&list, &mut ok);
    assert_eq!(ok, [false, true]);
}

#[test]
fn mask_fill_rule_is_the_bakers_for_pixel_centres_on_edges() {
    // A quad whose top and bottom edges pass through pixel centres (y = 0.5 and 3.5), as two
    // triangles sharing a diagonal. Baker rule: a centre on a bottom (rightward) edge is
    // inside, on a top (leftward) edge it is not, left edges are inside, right edges are not.
    let d = DrawSlot {
        positions: vec![
            Vec2::new(0.0, 0.5),
            Vec2::new(4.0, 0.5),
            Vec2::new(4.0, 3.5),
            Vec2::new(0.0, 3.5),
        ],
        uvs: vec![Vec2::ZERO; 4],
        indices: vec![0, 1, 2, 0, 2, 3],
        color: [1.0; 4],
        ..Default::default()
    };
    let c = rasterize_coverage(&d, [8, 8], &|_, _| 255, 1).unwrap();
    assert_eq!((c.left, c.top, c.width, c.height), (0.0, 4.0, 4, 4));
    let row = |y: f32| -> Vec<f32> {
        (0..4)
            .map(|x| c.sample(Vec2::new(x as f32 + 0.5, y)))
            .collect()
    };
    assert_eq!(row(3.5), [0.0; 4], "top edge not owned");
    assert_eq!(row(2.5), [1.0; 4]);
    assert_eq!(row(1.5), [1.0; 4]);
    assert_eq!(row(0.5), [1.0; 4], "bottom edge owned");
    // The shared diagonal is drawn exactly once (no gap): all inner centres covered above.
    assert_eq!(c.data.iter().filter(|v| **v == 255).count(), 12);
}
