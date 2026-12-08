#![allow(dead_code)]
//! Procedural pixel-art demo character, built as a Petunia document and exported with
//! `petunia_bake::export_runtime`. Fully deterministic: the demo assets are reproducible.

use std::collections::BTreeMap;

use glam::Vec2;
use petunia_bake::{Image, MemoryImages, RuntimeExport, RuntimeExportOptions, export_runtime};
use petunia_core::clip::{AnimationClip, EventKey, Keyframe, Track, TrackTarget};
use petunia_core::doc::{AssetRef, Document, ProjectSettings};
use petunia_core::id::*;
use petunia_core::math::Transform2D;
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;

const OUTLINE: [u8; 4] = [34, 28, 38, 255];
const SKIN: [u8; 4] = [240, 190, 150, 255];
const HAIR: [u8; 4] = [96, 58, 38, 255];
const SHIRT: [u8; 4] = [64, 128, 200, 255];
const SHIRT_DARK: [u8; 4] = [44, 92, 160, 255];
const PANTS: [u8; 4] = [70, 70, 100, 255];
const SHOE: [u8; 4] = [120, 60, 40, 255];
const EYE: [u8; 4] = [34, 28, 38, 255];

/// A box with a 1 px outline and a fill.
fn boxed(w: u32, h: u32, fill: [u8; 4]) -> Image {
    let mut img = Image::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let edge = x == 0 || y == 0 || x == w - 1 || y == h - 1;
            img.set_pixel(x, y, if edge { OUTLINE } else { fill });
        }
    }
    img
}

fn torso() -> Image {
    let mut img = boxed(8, 10, SHIRT);
    for y in 1..9 {
        img.set_pixel(6, y, SHIRT_DARK);
    }
    img
}

fn head() -> Image {
    let mut img = boxed(8, 8, SKIN);
    for x in 0..8 {
        img.set_pixel(x, 0, OUTLINE);
        img.set_pixel(x, 1, if x == 0 || x == 7 { OUTLINE } else { HAIR });
        img.set_pixel(x, 2, if x == 0 || x == 7 { OUTLINE } else { HAIR });
    }
    img
}

fn face(blink: bool) -> Image {
    let mut img = Image::new(8, 8);
    if blink {
        img.set_pixel(4, 4, EYE);
        img.set_pixel(5, 4, EYE);
    } else {
        img.set_pixel(4, 3, EYE);
        img.set_pixel(5, 3, EYE);
        img.set_pixel(4, 4, EYE);
        img.set_pixel(5, 4, EYE);
    }
    img.set_pixel(5, 6, OUTLINE);
    img
}

fn leg() -> Image {
    let mut img = boxed(3, 12, PANTS);
    for y in 9..11 {
        for x in 1..2 {
            img.set_pixel(x, y, SHOE);
        }
    }
    img.set_pixel(0, 10, SHOE);
    img.set_pixel(2, 10, SHOE);
    img.set_pixel(1, 10, SHOE);
    img
}

fn arm() -> Image {
    let mut img = boxed(3, 9, SHIRT);
    img.set_pixel(1, 7, SKIN);
    img.set_pixel(1, 6, SKIN);
    img
}

pub struct Demo {
    pub doc: Document,
    pub skeleton: SkeletonId,
    pub images: MemoryImages,
}

pub fn build() -> Demo {
    let mut ids = IdGen::seeded(2024);
    let root: BoneId = ids.mint();
    let skin: SkinId = ids.mint();
    let mut sk = Skeleton::new_2d("hero", root, skin);
    let bone = |sk: &mut Skeleton, ids: &mut IdGen, name: &str, parent, x, y| -> BoneId {
        let id: BoneId = ids.mint();
        sk.bones.insert(
            id,
            Bone::new_2d(name, Some(parent), Transform2D::from_xy(x, y), 8.0),
        );
        id
    };
    let hip = bone(&mut sk, &mut ids, "hip", root, 0.0, 12.0);
    let head_b = bone(&mut sk, &mut ids, "head", hip, 0.0, 10.0);
    let leg_l = bone(&mut sk, &mut ids, "leg_l", hip, -2.0, 0.0);
    let leg_r = bone(&mut sk, &mut ids, "leg_r", hip, 2.0, 0.0);
    let arm_l = bone(&mut sk, &mut ids, "arm_l", hip, -4.0, 9.0);
    let arm_r = bone(&mut sk, &mut ids, "arm_r", hip, 5.0, 9.0);

    let mut images = MemoryImages::default();
    let mut assets = BTreeMap::new();
    let mut add_asset = |ids: &mut IdGen, name: &str, img: Image| -> AssetId {
        let id: AssetId = ids.mint();
        assets.insert(
            id,
            AssetRef {
                path: format!("assets/{name}.png"),
            },
        );
        images.insert(id, img);
        id
    };

    let sprite = |sk: &mut Skeleton, ids: &mut IdGen, name: &str, b, asset, pivot: Vec2| {
        let slot: SlotId = ids.mint();
        let att: AttachmentId = ids.mint();
        let mut s = Slot::new(name, b);
        s.default_attachment = Some(att);
        sk.slots.insert(slot, s);
        sk.layers.push(LayerNode::Layer(slot));
        let d = sk.default_skin;
        sk.skins.get_mut(&d).unwrap().attachments.insert(
            (slot, att),
            Attachment::Sprite {
                asset,
                region: None,
                pivot,
                local_transform: Transform2D::IDENTITY,
                import: None,
            },
        );
    };
    let arm_a = add_asset(&mut ids, "arm", arm());
    let leg_a = add_asset(&mut ids, "leg", leg());
    let torso_a = add_asset(&mut ids, "torso", torso());
    let head_a = add_asset(&mut ids, "head", head());
    // Back to front.
    sprite(
        &mut sk,
        &mut ids,
        "arm_back",
        arm_r,
        arm_a,
        Vec2::new(1.0, 1.0),
    );
    sprite(
        &mut sk,
        &mut ids,
        "leg_back",
        leg_r,
        leg_a,
        Vec2::new(1.0, 0.0),
    );
    sprite(
        &mut sk,
        &mut ids,
        "torso",
        hip,
        torso_a,
        Vec2::new(4.0, 10.0),
    );
    sprite(
        &mut sk,
        &mut ids,
        "head",
        head_b,
        head_a,
        Vec2::new(4.0, 8.0),
    );

    // Face: a cel layer (open eyes, blink) on the head bone. Cel indices follow CelId order.
    let face_slot: SlotId = ids.mint();
    let face_att: AttachmentId = ids.mint();
    let mut s = Slot::new("face", head_b);
    s.default_attachment = Some(face_att);
    sk.slots.insert(face_slot, s);
    sk.layers.push(LayerNode::Layer(face_slot));
    let mut cel_ids: Vec<CelId> = (0..2).map(|_| ids.mint()).collect();
    cel_ids.sort();
    let mut cels = BTreeMap::new();
    for (i, blink) in [false, true].into_iter().enumerate() {
        let a = add_asset(&mut ids, &format!("face{i}"), face(blink));
        cels.insert(
            cel_ids[i],
            Cel {
                source: CelSource::Asset {
                    asset: a,
                    region: None,
                    frame: Some(i as u32),
                },
                // Layer pixels, Y down: the 8x8 cel sits on top of the head bone.
                offset: Vec2::new(-4.0, -8.0),
            },
        );
    }
    let d = sk.default_skin;
    sk.skins.get_mut(&d).unwrap().attachments.insert(
        (face_slot, face_att),
        Attachment::Sequence {
            cels,
            local_transform: Transform2D::IDENTITY,
            import: None,
        },
    );

    sprite(
        &mut sk,
        &mut ids,
        "leg_front",
        leg_l,
        leg_a,
        Vec2::new(1.0, 0.0),
    );
    sprite(
        &mut sk,
        &mut ids,
        "arm_front",
        arm_l,
        arm_a,
        Vec2::new(1.0, 1.0),
    );

    let sk_id: SkeletonId = ids.mint();
    let mut doc = Document::new(ProjectSettings {
        name: "godot demo".into(),
        pixel_mode: true,
        ..ProjectSettings::default()
    });
    doc.assets = assets;
    doc.skeletons.insert(sk_id, sk);

    // Clips.
    let lin = |ms: i64, v: f32| Keyframe::linear(Ticks::from_ms(ms), v);
    let blink = |ms: i64, i: usize| Keyframe::stepped(Ticks::from_ms(ms), Some(cel_ids[i]));
    let rad = |deg: f32| deg.to_radians();

    let mut walk = AnimationClip::new("walk", sk_id, Ticks::from_ms(800), 10.0);
    let swing = |sign: f32, amp: f32| {
        Track::Scalar(
            (0..=8)
                .map(|i| {
                    let phase = i as f32 / 8.0 * std::f32::consts::TAU;
                    lin(i * 100, rad(amp) * sign * phase.sin())
                })
                .collect(),
        )
    };
    walk.tracks
        .insert(TrackTarget::BoneRotation(leg_l), swing(1.0, 35.0));
    walk.tracks
        .insert(TrackTarget::BoneRotation(leg_r), swing(-1.0, 35.0));
    walk.tracks
        .insert(TrackTarget::BoneRotation(arm_l), swing(-1.0, 30.0));
    walk.tracks
        .insert(TrackTarget::BoneRotation(arm_r), swing(1.0, 30.0));
    // The body dips twice per cycle, when both legs are spread.
    walk.tracks.insert(
        TrackTarget::BoneY(hip),
        Track::Scalar(
            (0..=4)
                .map(|i| lin(i * 200, if i % 2 == 0 { -1.0 } else { 0.0 }))
                .collect(),
        ),
    );
    walk.tracks.insert(
        TrackTarget::Cel(face_slot, face_att),
        Track::Cel(vec![blink(0, 0), blink(600, 1), blink(700, 0)]),
    );
    let step = |ms: i64, side: &str, n: i32| {
        Keyframe::stepped(
            Ticks::from_ms(ms),
            EventKey {
                name: "footstep".into(),
                int: n,
                float_bits: 0.5f32.to_bits(),
                string: side.into(),
            },
        )
    };
    walk.tracks.insert(
        TrackTarget::Events,
        Track::Events(vec![step(200, "left", 0), step(600, "right", 1)]),
    );

    let mut idle = AnimationClip::new("idle", sk_id, Ticks::from_ms(1200), 10.0);
    idle.tracks.insert(
        TrackTarget::BoneY(hip),
        Track::Scalar(vec![lin(0, 0.0), lin(600, -1.0), lin(1200, 0.0)]),
    );
    idle.tracks.insert(
        TrackTarget::BoneRotation(arm_l),
        Track::Scalar(vec![lin(0, 0.0), lin(600, rad(4.0)), lin(1200, 0.0)]),
    );
    idle.tracks.insert(
        TrackTarget::BoneRotation(arm_r),
        Track::Scalar(vec![lin(0, 0.0), lin(600, rad(-4.0)), lin(1200, 0.0)]),
    );
    idle.tracks.insert(
        TrackTarget::Cel(face_slot, face_att),
        Track::Cel(vec![blink(0, 0), blink(900, 1), blink(1000, 0)]),
    );
    let (walk_id, idle_id): (ClipId, ClipId) = (ids.mint(), ids.mint());
    doc.clips.insert(idle_id, idle);
    doc.clips.insert(walk_id, walk);
    Demo {
        doc,
        skeleton: sk_id,
        images,
    }
}

pub fn export(demo: &Demo) -> RuntimeExport {
    export_runtime(
        &demo.doc,
        demo.skeleton,
        None,
        &demo.images,
        &RuntimeExportOptions {
            name: "hero".into(),
            // The JSON the scene loads, plus the same rig as `hero.bin` (set `json_path` to it
            // to try the binary).
            include_bone_ids: true,
            format: petunia_bake::RuntimeFormat::Both,
            ..Default::default()
        },
    )
    .expect("demo exports")
}
