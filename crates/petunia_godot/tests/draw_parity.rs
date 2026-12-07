//! The draw list, rasterised with a tiny nearest sampler, must equal what `petunia_bake` renders.

mod common;
use common::demo;

use petunia_bake::{Image, RenderOptions, Scene, WorldRect, render_pose_at};
use petunia_godot::atlas::Atlas;
use petunia_godot::draw::{DrawQuad, build_draw_list};
use petunia_godot::player::Player;

const RECT: WorldRect = WorldRect {
    left: -24,
    top: 40,
    width: 48,
    height: 44,
};

/// Nearest-neighbour software draw of Godot-space quads (Y down) onto a canvas whose world
/// rectangle is `RECT`. Opaque or transparent source pixels only, so "over" is a plain overwrite.
fn raster(quads: &[DrawQuad], pages: &[Image]) -> Image {
    let mut img = Image::new(RECT.width, RECT.height);
    for q in quads {
        let inv = q.xf.inverse().expect("invertible");
        let page = &pages[q.page];
        for py in 0..RECT.height {
            for px in 0..RECT.width {
                // Pixel centre; world y = top - py - 0.5, Godot y = -world y.
                let g = [
                    RECT.left as f32 + px as f32 + 0.5,
                    py as f32 + 0.5 - RECT.top as f32,
                ];
                let l = inv.apply(g);
                let (u, v) = (l[0] - q.dst[0], l[1] - q.dst[1]);
                if u < 0.0 || v < 0.0 || u >= q.dst[2] || v >= q.dst[3] {
                    continue;
                }
                let sx = (q.src[0] + u.floor()) as u32;
                let sy = (q.src[1] + v.floor()) as u32;
                let p = page.pixel(sx, sy);
                if p[3] > 0 {
                    img.set_pixel(px, py, p);
                }
            }
        }
    }
    img
}

fn diff(a: &Image, b: &Image) -> usize {
    a.data
        .chunks_exact(4)
        .zip(b.data.chunks_exact(4))
        .filter(|(x, y)| x != y)
        .count()
}

struct Setup {
    demo: demo::Demo,
    json: String,
    pages: Vec<Image>,
}

fn setup() -> Setup {
    let demo = demo::build();
    let export = demo::export(&demo);
    let pages = export
        .pages
        .iter()
        .map(|p| Image::from_png(&p.bytes).unwrap())
        .collect();
    Setup {
        json: export.json.clone(),
        demo,
        pages,
    }
}

fn compare(flip_h: bool, flip_v: bool, clip: &str, times: &[f64]) {
    let s = setup();
    let scene = Scene::new(&s.demo.doc, s.demo.skeleton, &s.demo.images).unwrap();
    let id = s
        .demo
        .doc
        .clips
        .iter()
        .find(|(_, c)| c.name == clip)
        .map(|(id, _)| *id)
        .unwrap();
    let sc = scene.compile_clip(&s.demo.doc.clips[&id]).unwrap();
    let opts = RenderOptions {
        pixel_snap: Some(true),
        flip_x: flip_h,
        flip_y: flip_v,
        ..Default::default()
    };
    let mut player = Player::from_json(&s.json).unwrap();
    player.set_flip(flip_h, flip_v);
    assert!(player.play(clip));
    let mut quads = Vec::new();
    for &t in times {
        player.seek(t);
        build_draw_list(&player.rig, &player.pose, &player.atlas, true, &mut quads);
        let got = raster(&quads, &s.pages);
        let want = render_pose_at(&scene, &sc, t, RECT, &opts).unwrap();
        assert!(
            want.data.chunks_exact(4).any(|p| p[3] > 0),
            "reference frame is empty"
        );
        assert_eq!(
            diff(&got, &want),
            0,
            "{clip} at {t}s flip=({flip_h},{flip_v})"
        );
    }
}

#[test]
fn walk_matches_bake() {
    compare(
        false,
        false,
        "walk",
        &[0.0, 0.1, 0.25, 0.4, 0.55, 0.65, 0.79],
    );
}

#[test]
fn idle_matches_bake() {
    compare(false, false, "idle", &[0.0, 0.3, 0.95]);
}

#[test]
fn flipped_matches_bake() {
    compare(true, false, "walk", &[0.0, 0.3, 0.65]);
    compare(false, true, "walk", &[0.2]);
}

#[test]
fn atlas_regions_resolve() {
    let s = setup();
    let player = Player::from_json(&s.json).unwrap();
    let a: &Atlas = &player.atlas;
    assert_eq!(a.pages, vec!["hero.atlas.png".to_string()]);
    assert!(!a.regions.is_empty());
}
