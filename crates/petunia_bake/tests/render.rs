mod common;
use common::*;

use glam::Vec2;
use petunia_bake::*;
use petunia_core::clip::AnimationClip;
use petunia_core::doc::{RasterImage, TileCoord, TileData};
use petunia_core::id::*;
use petunia_core::math::Transform2D;
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;

fn scene(f: &Fixture) -> Scene {
    Scene::new(&f.doc, f.sk, &f.images).unwrap()
}

fn clip_of(f: &Fixture, s: &Scene, id: ClipId) -> SceneClip {
    s.compile_clip(&f.doc.clips[&id]).unwrap()
}

#[test]
fn wave_frames_are_pixel_exact_with_a_shared_origin() {
    let f = fixture();
    let s = scene(&f);
    let wave = clip_of(&f, &s, f.wave);
    let r = render_clip(&s, &wave, &RenderOptions::default()).unwrap();
    // Union of body (-2..2), arm (4..8, y up to 8) and cels (10..14, y -4..0).
    assert_eq!(
        r.bounds,
        WorldRect {
            left: -2,
            top: 8,
            width: 16,
            height: 12
        }
    );
    assert_eq!(r.origin_px(), (2, 8));
    assert_eq!(r.frames.len(), 4);
    for (i, fr) in r.frames.iter().enumerate() {
        assert_eq!((fr.image.width, fr.image.height), (16, 12));
        assert_eq!(fr.duration(), Ticks::from_ms(250), "frame {i}");
        let up = 2 * i as i32;
        let img = &fr.image;
        // Body never moves.
        assert_eq!(at(img, -2, 8, 0, 0), RED);
        assert_eq!(at(img, -2, 8, -2, -2), RED);
        assert_eq!(at(img, -2, 8, 1, 1), RED);
        assert_eq!(at(img, -2, 8, 2, 0), CLEAR);
        // Arm: x 4..8, y (-2+up)..(2+up).
        assert_eq!(at(img, -2, 8, 4, -2 + up), BLUE);
        assert_eq!(at(img, -2, 8, 7, 1 + up), BLUE);
        assert_eq!(at(img, -2, 8, 4, -3 + up), CLEAR);
        if 2 + up < 8 {
            assert_eq!(at(img, -2, 8, 4, 2 + up), CLEAR);
        }
        // Cel 0 (green) at x 10..14, y -4..0.
        assert_eq!(at(img, -2, 8, 10, -1), CEL_COLORS[0]);
        assert_eq!(at(img, -2, 8, 13, -4), CEL_COLORS[0]);
        assert_eq!(at(img, -2, 8, 10, 0), CLEAR);
        assert_eq!(at(img, -2, 8, 9, -1), CLEAR);
    }
}

#[test]
fn discrete_key_sampling_keeps_variable_cel_durations() {
    let f = fixture();
    let s = scene(&f);
    let flip = clip_of(&f, &s, f.flip);
    let opts = RenderOptions {
        sampling: Sampling::DiscreteKeys,
        ..Default::default()
    };
    let r = render_clip(&s, &flip, &opts).unwrap();
    let ms: Vec<i64> = r.frames.iter().map(|x| x.duration().0 / 6).collect();
    assert_eq!(ms, vec![250, 500, 250]);
    // Cel k shows on frame k; frame cel index follows the CelId order, which the fixture lists.
    let wanted = [CEL_COLORS[0], CEL_COLORS[1], CEL_COLORS[2]];
    let (left, top) = (r.bounds.left, r.bounds.top);
    for (fr, w) in r.frames.iter().zip(wanted) {
        assert_eq!(at(&fr.image, left, top, 11, -2), w);
    }
}

#[test]
fn fps_option_overrides_the_clip_rate() {
    let f = fixture();
    let s = scene(&f);
    let wave = clip_of(&f, &s, f.wave);
    for (fps, n) in [(2.0, 2usize), (8.0, 8), (30.0, 30)] {
        let r = render_clip(
            &s,
            &wave,
            &RenderOptions {
                sampling: Sampling::Fps(fps),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r.frames.len(), n);
        assert_eq!(r.frames.last().unwrap().end, Ticks::from_ms(1000));
        assert_eq!(r.frames[0].start, Ticks::ZERO);
        for w in r.frames.windows(2) {
            assert_eq!(w[0].end, w[1].start);
        }
    }
}

#[test]
fn fixed_canvas_scale_and_margin() {
    let f = fixture();
    let s = scene(&f);
    let wave = clip_of(&f, &s, f.wave);
    let fixed = RenderOptions {
        canvas: Canvas::Fixed {
            width: 20,
            height: 10,
            origin_x: 4,
            origin_y: 5,
        },
        scale: 3,
        ..Default::default()
    };
    let r = render_clip(&s, &wave, &fixed).unwrap();
    assert_eq!(r.frame_size(), (60, 30));
    assert_eq!(r.origin_px(), (12, 15));
    let img = &r.frames[0].image;
    assert_eq!((img.width, img.height), (60, 30));
    // Body cell (0,0) sits at canvas (4, 4) at 1x -> 3x3 block at (12, 12).
    for dy in 0..3 {
        for dx in 0..3 {
            assert_eq!(img.pixel(12 + dx, 12 + dy), RED);
        }
    }
    assert_eq!(img.pixel(5, 12), CLEAR);
    assert_eq!(img.pixel(6, 12), RED);
    let m = render_clip(
        &s,
        &wave,
        &RenderOptions {
            margin: 2,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!((m.bounds.width, m.bounds.height), (20, 16));
    assert_eq!((m.bounds.left, m.bounds.top), (-4, 10));
}

#[test]
fn pixel_snap_rounds_each_attachment_once_and_never_the_bones() {
    let mut f = fixture();
    // Half-pixel offset on the body bone: unsnapped sampling and snapped placement differ.
    {
        let sk = f.doc.skeletons.get_mut(&f.sk).unwrap();
        sk.bones.get_mut(&f.root).unwrap().rest =
            petunia_core::math::LocalTransform::D2(Transform2D::from_xy(0.5, 0.0));
    }
    let s = scene(&f);
    let wave = clip_of(&f, &s, f.wave);
    let rect = WorldRect {
        left: -4,
        top: 4,
        width: 10,
        height: 8,
    };
    let snapped = render_pose_at(
        &s,
        &wave,
        0.0,
        rect,
        &RenderOptions {
            pixel_snap: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    let free = render_pose_at(
        &s,
        &wave,
        0.0,
        rect,
        &RenderOptions {
            pixel_snap: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    // Body origin x = 0.5: rounds up to 1 -> cells -1..3. Free sampling keeps -1.5..2.5, whose
    // pixel centres -1.5 (u = 0.0) .. 1.5 hit cells -2..2.
    assert_eq!(at(&snapped, -4, 4, -1, 0), RED);
    assert_eq!(at(&snapped, -4, 4, -2, 0), CLEAR);
    assert_eq!(at(&snapped, -4, 4, 2, 0), RED);
    assert_eq!(at(&free, -4, 4, -2, 0), RED);
    assert_eq!(at(&free, -4, 4, 2, 0), CLEAR);
    // Default follows the project's pixel mode (on in the fixture).
    let dflt = render_pose_at(&s, &wave, 0.0, rect, &RenderOptions::default()).unwrap();
    assert_eq!(dflt, snapped);
    // The arm hangs off the (unsnapped) root at 0.5 + 4 = 4.5 and is snapped on its own: 5.
    assert_eq!(at(&snapped, -4, 4, 5, 0), BLUE);
    assert_eq!(at(&snapped, -4, 4, 4, 0), CLEAR);
}

#[test]
fn child_bone_is_not_snapped_before_the_attachment() {
    // parent at 0.4, child at +0.4: world 0.8 -> 1. Snapping bones first would give 0.
    let mut f = fixture();
    {
        let sk = f.doc.skeletons.get_mut(&f.sk).unwrap();
        sk.bones.get_mut(&f.root).unwrap().rest =
            petunia_core::math::LocalTransform::D2(Transform2D::from_xy(0.4, 0.0));
        sk.bones.get_mut(&f.arm).unwrap().rest =
            petunia_core::math::LocalTransform::D2(Transform2D::from_xy(0.4, 0.0));
    }
    let s = scene(&f);
    let wave = clip_of(&f, &s, f.wave);
    let rect = WorldRect {
        left: -4,
        top: 4,
        width: 10,
        height: 8,
    };
    let img = render_pose_at(&s, &wave, 0.0, rect, &RenderOptions::default()).unwrap();
    // Arm pivot (0, 2) at x = 0.8 -> 1: arm covers cells 1..5; body (origin 0.4 -> 0) covers -2..2.
    assert_eq!(at(&img, -4, 4, 0, 0), RED);
    assert_eq!(at(&img, -4, 4, 1, 0), BLUE, "arm origin 0.8 snaps to 1");
    assert_eq!(at(&img, -4, 4, 4, 0), BLUE);
    assert_eq!(at(&img, -4, 4, 5, 0), CLEAR);
}

#[test]
fn rotation_samples_nearest_neighbour() {
    // 4x4 gradient: pixel (u, v) = (u*60, v*60, 0, 255).
    let mut f = fixture();
    let mut g = Image::new(4, 4);
    for v in 0..4u32 {
        for u in 0..4u32 {
            g.set_pixel(u, v, [u as u8 * 60, v as u8 * 60, 0, 255]);
        }
    }
    let asset = f.body_asset;
    // Replace the body image and rotate its bone by 90 degrees (counter-clockwise).
    f.images.insert(asset, g);
    {
        let sk = f.doc.skeletons.get_mut(&f.sk).unwrap();
        sk.bones.get_mut(&f.root).unwrap().rest =
            petunia_core::math::LocalTransform::D2(Transform2D {
                rotation: core::f32::consts::FRAC_PI_2,
                ..Transform2D::IDENTITY
            });
        // Park the other slots away from the body.
        sk.slots.get_mut(&f.arm_slot).unwrap().default_attachment = None;
        sk.slots.get_mut(&f.cel_slot).unwrap().default_attachment = None;
        // Body pivot (0, 0): image corner at the origin.
        let d = sk.default_skin;
        let key = sk.skins[&d]
            .attachments
            .keys()
            .find(|k| k.0 == f.body_slot)
            .copied()
            .unwrap();
        if let Some(Attachment::Sprite { pivot, .. }) =
            sk.skins.get_mut(&d).unwrap().attachments.get_mut(&key)
        {
            *pivot = Vec2::ZERO;
        }
    }
    let s = scene(&f);
    // The red body asset is whichever the fixture put first in the map; make sure it is it.
    let wave = clip_of(&f, &s, f.wave);
    let rect = WorldRect {
        left: -1,
        top: 6,
        width: 8,
        height: 8,
    };
    let img = render_pose_at(&s, &wave, 0.0, rect, &RenderOptions::default()).unwrap();
    // Image pixel (u, v) -> local cell (u, -v-1); rotated 90 deg CCW (x, y) -> (-y, x): cell (v, u).
    let mut seen = 0;
    for v in 0..4i32 {
        for u in 0..4i32 {
            let px = at(&img, -1, 6, v, u);
            if px != CLEAR {
                seen += 1;
                assert_eq!(px, [u as u8 * 60, v as u8 * 60, 0, 255], "u={u} v={v}");
            }
        }
    }
    assert_eq!(seen, 16);
}

/// A one-slot document drawing two overlapping 2x2 squares to test colour handling.
fn two_layer_doc(
    bottom: [u8; 4],
    top: [u8; 4],
    top_color: [f32; 4],
    mode: BlendMode,
    group: Option<f32>,
) -> (Scene, SceneClip) {
    let mut ids = IdGen::seeded(5);
    let root: BoneId = ids.mint();
    let skin: SkinId = ids.mint();
    let mut sk = Skeleton::new_2d("blend", root, skin);
    let mut images = MemoryImages::default();
    let mut assets = std::collections::BTreeMap::new();
    let mut slot = |sk: &mut Skeleton, ids: &mut IdGen, c: [u8; 4], color, mode| {
        let a: AssetId = ids.mint();
        images.insert(a, Image::solid(2, 2, c));
        assets.insert(
            a,
            petunia_core::doc::AssetRef {
                path: "x.png".into(),
            },
        );
        let s: SlotId = ids.mint();
        let at: AttachmentId = ids.mint();
        let mut sl = Slot::new("s", root);
        sl.default_attachment = Some(at);
        sl.color = color;
        sl.blend_mode = mode;
        sk.slots.insert(s, sl);
        sk.skins.get_mut(&skin).unwrap().attachments.insert(
            (s, at),
            Attachment::Sprite {
                asset: a,
                region: None,
                pivot: Vec2::ZERO,
                local_transform: Transform2D::IDENTITY,
                import: None,
            },
        );
        s
    };
    let b = slot(&mut sk, &mut ids, bottom, [1.0; 4], BlendMode::Normal);
    let t = slot(&mut sk, &mut ids, top, top_color, mode);
    sk.layers.push(LayerNode::Layer(b));
    match group {
        None => sk.layers.push(LayerNode::Layer(t)),
        Some(op) => {
            let g: LayerGroupId = ids.mint();
            sk.layer_groups.insert(
                g,
                LayerGroup {
                    name: "g".into(),
                    opacity: op,
                    children: vec![LayerNode::Layer(t)],
                },
            );
            sk.layers.push(LayerNode::Group(g));
        }
    }
    let sk_id: SkeletonId = ids.mint();
    let mut doc = petunia_core::doc::Document::new(Default::default());
    doc.assets = assets;
    doc.skeletons.insert(sk_id, sk);
    let clip = AnimationClip::new("c", sk_id, Ticks::from_ms(100), 10.0);
    let scene = Scene::new(&doc, sk_id, &images).unwrap();
    let sc = scene.compile_clip(&clip).unwrap();
    (scene, sc)
}

fn blend_px(
    bottom: [u8; 4],
    top: [u8; 4],
    color: [f32; 4],
    mode: BlendMode,
    group: Option<f32>,
) -> [u8; 4] {
    let (s, c) = two_layer_doc(bottom, top, color, mode, group);
    let r = render_clip(&s, &c, &RenderOptions::default()).unwrap();
    assert_eq!((r.frames[0].image.width, r.frames[0].image.height), (2, 2));
    r.frames[0].image.pixel(1, 1)
}

#[test]
fn blend_modes_in_straight_srgb() {
    let cb = [255, 128, 0, 255];
    let cs = [128, 128, 128, 255];
    let w = [1.0; 4];
    assert_eq!(blend_px(cb, cs, w, BlendMode::Normal, None), cs);
    assert_eq!(
        blend_px(cb, cs, w, BlendMode::Multiply, None),
        [128, 64, 0, 255]
    );
    assert_eq!(
        blend_px(cb, cs, w, BlendMode::Screen, None),
        [255, 192, 128, 255]
    );
    assert_eq!(
        blend_px(cb, cs, w, BlendMode::Additive, None),
        [255, 255, 128, 255]
    );
}

#[test]
fn slot_alpha_tint_and_group_opacity() {
    let cb = [255, 128, 0, 255];
    let blue = [0, 0, 255, 255];
    // 25% of blue over opaque (255,128,0).
    assert_eq!(
        blend_px(cb, blue, [1.0, 1.0, 1.0, 0.25], BlendMode::Normal, None),
        [191, 96, 64, 255]
    );
    // Group opacity multiplies in exactly like slot alpha.
    assert_eq!(
        blend_px(cb, blue, [1.0; 4], BlendMode::Normal, Some(0.25)),
        [191, 96, 64, 255]
    );
    assert_eq!(
        blend_px(cb, blue, [1.0, 1.0, 1.0, 0.5], BlendMode::Normal, Some(0.5)),
        [191, 96, 64, 255]
    );
    // Tint multiplies RGB: white * (0.5, 1, 0) over transparent.
    let (s, c) = two_layer_doc(
        [0, 0, 0, 0],
        [255, 255, 255, 255],
        [0.5, 1.0, 0.0, 1.0],
        BlendMode::Normal,
        None,
    );
    let r = render_clip(&s, &c, &RenderOptions::default()).unwrap();
    assert_eq!(r.frames[0].image.pixel(0, 0), [128, 255, 0, 255]);
    // Straight alpha over nothing keeps the colour: alpha 0.25 -> 64.
    let (s, c) = two_layer_doc(
        [0, 0, 0, 0],
        [10, 20, 30, 255],
        [1.0, 1.0, 1.0, 0.25],
        BlendMode::Normal,
        None,
    );
    let r = render_clip(&s, &c, &RenderOptions::default()).unwrap();
    assert_eq!(r.frames[0].image.pixel(0, 0), [10, 20, 30, 64]);
}

#[test]
fn raster_cels_render_with_tile_origin() {
    let mut f = fixture();
    // Tile (-1, 0): its last column (x = 63) is raster pixel x = -1; paint (63, 0) opaque.
    let mut tile = TileData::transparent();
    tile.0[(63 * 4)..(63 * 4 + 4)].copy_from_slice(&[9, 8, 7, 255]);
    let mut raster = RasterImage::default();
    raster.tiles.insert(TileCoord { x: -1, y: 0 }, tile);
    let img: ImageId = f.ids.mint();
    f.doc.images.insert(img, raster);
    {
        let sk = f.doc.skeletons.get_mut(&f.sk).unwrap();
        let d = sk.default_skin;
        let att = sk
            .skins
            .get_mut(&d)
            .unwrap()
            .attachments
            .get_mut(&(f.cel_slot, f.cel_att))
            .unwrap();
        if let Attachment::Sequence { cels, .. } = att {
            for c in cels.values_mut() {
                c.source = CelSource::Raster(img);
                c.offset = Vec2::new(20.0, 0.0);
            }
            // One owner per image: keep a single cel.
            let first = *cels.keys().next().unwrap();
            cels.retain(|k, _| *k == first);
        }
    }
    let s = scene(&f);
    let flip = clip_of(&f, &s, f.wave);
    let rect = WorldRect {
        left: 15,
        top: 4,
        width: 10,
        height: 8,
    };
    let out = render_pose_at(&s, &flip, 0.0, rect, &RenderOptions::default()).unwrap();
    // Layer pixel (20 - 1, 0) -> local cell (19, -1).
    assert_eq!(at(&out, 15, 4, 19, -1), [9, 8, 7, 255]);
    assert_eq!(at(&out, 15, 4, 20, -1), CLEAR);
    assert_eq!(at(&out, 15, 4, 18, -1), CLEAR);
}

#[test]
fn flipping_mirrors_the_character() {
    let f = fixture();
    let s = scene(&f);
    let wave = clip_of(&f, &s, f.wave);
    let r = render_clip(
        &s,
        &wave,
        &RenderOptions {
            flip_x: true,
            ..Default::default()
        },
    )
    .unwrap();
    // Arm now extends to x = -8..-4.
    assert_eq!(r.bounds.left, -14);
    assert_eq!(
        at(&r.frames[0].image, r.bounds.left, r.bounds.top, -5, 0),
        BLUE
    );
}

#[test]
fn errors_are_reported() {
    let f = fixture();
    let s = scene(&f);
    let wave = clip_of(&f, &s, f.wave);
    assert!(matches!(
        render_clip(
            &s,
            &wave,
            &RenderOptions {
                scale: 0,
                ..Default::default()
            }
        ),
        Err(BakeError::Invalid(_))
    ));
    let none = MemoryImages::default();
    assert!(matches!(
        Scene::new(&f.doc, f.sk, &none),
        Err(BakeError::MissingAsset(_))
    ));
    let bad: SkeletonId = SkeletonId::from_u64(99);
    assert!(matches!(
        Scene::new(&f.doc, bad, &f.images),
        Err(BakeError::MissingSkeleton(_))
    ));
}

#[test]
fn rendering_is_deterministic() {
    let f = fixture();
    let s = scene(&f);
    let wave = clip_of(&f, &s, f.wave);
    let a = render_clip(&s, &wave, &RenderOptions::default()).unwrap();
    let b = render_clip(&s, &wave, &RenderOptions::default()).unwrap();
    assert_eq!(a, b);
}

/// Body (red, x -2..2, y -2..2) is the base; the arm (blue) is moved to x 0..4 and clips to it.
fn clip_fixture(body_alpha: f32) -> Fixture {
    let mut f = fixture();
    let sk = f.doc.skeletons.get_mut(&f.sk).unwrap();
    sk.bones.get_mut(&f.arm).unwrap().rest =
        petunia_core::math::LocalTransform::D2(Transform2D::from_xy(0.0, 0.0));
    sk.slots.get_mut(&f.arm_slot).unwrap().clip_to_below = true;
    sk.slots.get_mut(&f.body_slot).unwrap().color[3] = body_alpha;
    f
}

fn clip_render(f: &Fixture) -> (Image, WorldRect) {
    let s = scene(f);
    let wave = clip_of(f, &s, f.wave);
    let rect = WorldRect {
        left: -4,
        top: 4,
        width: 10,
        height: 8,
    };
    let img = render_pose_at(&s, &wave, 0.0, rect, &RenderOptions::default()).unwrap();
    (img, rect)
}

#[test]
fn clipping_layers_only_show_where_the_base_is() {
    let f = clip_fixture(1.0);
    let (img, r) = clip_render(&f);
    // base alone where the arm does not reach
    assert_eq!(at(&img, r.left, r.top, -1, 0), RED);
    assert_eq!(at(&img, r.left, r.top, -2, 1), RED);
    // arm drawn over the base where they overlap (x 0..2)
    assert_eq!(at(&img, r.left, r.top, 0, 0), BLUE);
    assert_eq!(at(&img, r.left, r.top, 1, -2), BLUE);
    // arm pixels outside the base (x 2..4) are masked away
    assert_eq!(at(&img, r.left, r.top, 2, 0), CLEAR);
    assert_eq!(at(&img, r.left, r.top, 3, 1), CLEAR);
    // without the flag the arm is drawn in full
    let mut g = clip_fixture(1.0);
    g.doc
        .skeletons
        .get_mut(&g.sk)
        .unwrap()
        .slots
        .get_mut(&g.arm_slot)
        .unwrap()
        .clip_to_below = false;
    let (img, r) = clip_render(&g);
    assert_eq!(at(&img, r.left, r.top, 3, 1), BLUE);
}

#[test]
fn clipping_multiplies_alpha_by_the_base_coverage() {
    let f = clip_fixture(0.5);
    let (img, r) = clip_render(&f);
    // Base: red at alpha 0.5 (outside the arm). The arm clips: alpha 1 * 0.5 coverage.
    // Normal over: a = 0.5 + 0.5 * 0.5 = 0.75; r = 0.5*0.5*1 / 0.75; b = 0.5 * (0.5 + 0.5) / 0.75.
    assert_eq!(at(&img, r.left, r.top, -1, 0), [255, 0, 0, 128]);
    assert_eq!(at(&img, r.left, r.top, 1, 0), [85, 0, 170, 191]);
    assert_eq!(at(&img, r.left, r.top, 3, 0), CLEAR);
}
