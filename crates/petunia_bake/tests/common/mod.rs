#![allow(dead_code)]
//! Small hand-built documents with generated pixels.

use std::collections::BTreeMap;

use glam::Vec2;
use petunia_bake::{Image, MemoryImages};
use petunia_core::clip::{AnimationClip, Keyframe, Track, TrackTarget};
use petunia_core::doc::{AssetRef, Document, ProjectSettings};
use petunia_core::id::*;
use petunia_core::math::Transform2D;
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;

pub const RED: [u8; 4] = [255, 0, 0, 255];
pub const BLUE: [u8; 4] = [0, 0, 255, 255];
pub const CEL_COLORS: [[u8; 4]; 3] = [[0, 255, 0, 255], [255, 255, 0, 255], [255, 0, 255, 255]];

pub struct Fixture {
    pub doc: Document,
    pub sk: SkeletonId,
    pub images: MemoryImages,
    pub ids: IdGen,
    pub root: BoneId,
    pub arm: BoneId,
    pub body_slot: SlotId,
    pub body_asset: AssetId,
    pub arm_slot: SlotId,
    pub cel_slot: SlotId,
    pub cel_att: AttachmentId,
    /// Cel ids in index order (BTreeMap order).
    pub cels: Vec<CelId>,
    pub wave: ClipId,
    pub flip: ClipId,
    pub bob: ClipId,
}

fn clip(name: &str, sk: SkeletonId, ms: i64, fps: f32) -> AnimationClip {
    AnimationClip::new(name, sk, Ticks::from_ms(ms), fps)
}

/// A 2-bone character plus a 3-cel layer.
///
/// World layout at rest (Y up, cells are `[x, x+1) x [y, y+1)`):
/// - body: red 4x4, pivot centre, on `root`: x in -2..2, y in -2..2
/// - arm: blue 4x4, pivot (0, 2), on `arm` (at x = 4): x in 4..8, y in -2..2
/// - cel layer on `root`: three 4x4 cels (green, yellow, magenta) at layer offset (10, 0):
///   x in 10..14, y in -4..0
///
/// Clips (all 1 s, looping):
/// - `wave` (4 fps): arm Y rises 2 px per frame (0, 2, 4, 6); cel key at 0 only.
/// - `flip`: cel keys 0 -> cel 0, 250 ms -> cel 1, 750 ms -> cel 2 (stepped).
/// - `bob` (4 fps): arm Y stepped 0, 2, 0, 2 (frames 0 and 2 identical, 1 and 3 identical).
pub fn fixture() -> Fixture {
    let mut ids = IdGen::seeded(11);
    let root: BoneId = ids.mint();
    let skin: SkinId = ids.mint();
    let mut sk = Skeleton::new_2d("hero", root, skin);
    let arm: BoneId = ids.mint();
    sk.bones.insert(
        arm,
        Bone::new_2d("arm", Some(root), Transform2D::from_xy(4.0, 0.0), 4.0),
    );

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
    let red = add_asset(&mut ids, "body", Image::solid(4, 4, RED));
    let blue = add_asset(&mut ids, "arm", Image::solid(4, 4, BLUE));

    let sprite_slot = |sk: &mut Skeleton, ids: &mut IdGen, name: &str, bone, asset, pivot| {
        let slot: SlotId = ids.mint();
        let att: AttachmentId = ids.mint();
        let mut s = Slot::new(name, bone);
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
        (slot, att)
    };
    let (body_slot, _) = sprite_slot(&mut sk, &mut ids, "body", root, red, Vec2::new(2.0, 2.0));
    let (arm_slot, _) = sprite_slot(&mut sk, &mut ids, "arm", arm, blue, Vec2::new(0.0, 2.0));

    // Cel layer.
    let cel_slot: SlotId = ids.mint();
    let cel_att: AttachmentId = ids.mint();
    let mut s = Slot::new("cels", root);
    s.default_attachment = Some(cel_att);
    sk.slots.insert(cel_slot, s);
    sk.layers.push(LayerNode::Layer(cel_slot));
    let mut cels = BTreeMap::new();
    // Cel indices follow CelId order, so hand the colours out in that order.
    let mut cel_ids_sorted: Vec<CelId> = (0..3).map(|_| ids.mint()).collect();
    cel_ids_sorted.sort();
    for (i, c) in CEL_COLORS.iter().enumerate() {
        let a = add_asset(&mut ids, &format!("cel{i}"), Image::solid(4, 4, *c));
        let cid = cel_ids_sorted[i];
        cels.insert(
            cid,
            Cel {
                source: CelSource::Asset {
                    asset: a,
                    region: None,
                    frame: Some(i as u32),
                },
                offset: Vec2::new(10.0, 0.0),
            },
        );
    }
    let cel_ids: Vec<CelId> = cels.keys().copied().collect();
    let d = sk.default_skin;
    sk.skins.get_mut(&d).unwrap().attachments.insert(
        (cel_slot, cel_att),
        Attachment::Sequence {
            cels,
            local_transform: Transform2D::IDENTITY,
            import: None,
        },
    );

    let sk_id: SkeletonId = ids.mint();
    let mut doc = Document::new(ProjectSettings {
        name: "test".into(),
        pixel_mode: true,
        ..ProjectSettings::default()
    });
    doc.assets = assets;
    doc.skeletons.insert(sk_id, sk);

    let cel_key = |ms: i64, i: usize| Keyframe::stepped(Ticks::from_ms(ms), Some(cel_ids[i]));

    let mut wave = clip("wave", sk_id, 1000, 4.0);
    wave.tracks.insert(
        TrackTarget::BoneY(arm),
        Track::Scalar(vec![
            Keyframe::linear(Ticks::from_ms(0), 0.0),
            Keyframe::linear(Ticks::from_ms(250), 2.0),
            Keyframe::linear(Ticks::from_ms(500), 4.0),
            Keyframe::linear(Ticks::from_ms(750), 6.0),
            Keyframe::linear(Ticks::from_ms(1000), 8.0),
        ]),
    );
    wave.tracks.insert(
        TrackTarget::Cel(cel_slot, cel_att),
        Track::Cel(vec![cel_key(0, 0)]),
    );
    let mut flip = clip("flip", sk_id, 1000, 4.0);
    flip.tracks.insert(
        TrackTarget::Cel(cel_slot, cel_att),
        Track::Cel(vec![cel_key(0, 0), cel_key(250, 1), cel_key(750, 2)]),
    );
    let mut bob = clip("bob", sk_id, 1000, 4.0);
    bob.tracks.insert(
        TrackTarget::BoneY(arm),
        Track::Scalar(vec![
            Keyframe::stepped(Ticks::from_ms(0), 0.0),
            Keyframe::stepped(Ticks::from_ms(250), 2.0),
            Keyframe::stepped(Ticks::from_ms(500), 0.0),
            Keyframe::stepped(Ticks::from_ms(750), 2.0),
        ]),
    );
    bob.tracks.insert(
        TrackTarget::Cel(cel_slot, cel_att),
        Track::Cel(vec![cel_key(0, 0)]),
    );
    let (wave_id, flip_id, bob_id): (ClipId, ClipId, ClipId) = (ids.mint(), ids.mint(), ids.mint());
    doc.clips.insert(wave_id, wave);
    doc.clips.insert(flip_id, flip);
    doc.clips.insert(bob_id, bob);

    Fixture {
        doc,
        sk: sk_id,
        images,
        ids,
        root,
        arm,
        body_slot,
        body_asset: red,
        arm_slot,
        cel_slot,
        cel_att,
        cels: cel_ids,
        wave: wave_id,
        flip: flip_id,
        bob: bob_id,
    }
}

/// Pixel at world cell `(x, y)` (the unit square starting there) of a frame whose canvas has
/// its top-left corner at world `(left, top)`.
pub fn at(img: &Image, left: i32, top: i32, x: i32, y: i32) -> [u8; 4] {
    let (cx, cy) = (x - left, top - y - 1);
    assert!(
        cx >= 0 && cy >= 0 && (cx as u32) < img.width && (cy as u32) < img.height,
        "cell ({x},{y}) outside {}x{} canvas at ({left},{top})",
        img.width,
        img.height
    );
    img.pixel(cx as u32, cy as u32)
}

pub const CLEAR: [u8; 4] = [0, 0, 0, 0];
