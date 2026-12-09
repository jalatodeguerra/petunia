#![allow(dead_code)]
//! A small authored rig for the Bevy tests: bones, sprite slots, a clip group, a weighted mesh,
//! a hitbox, a bone mask and two clips, exported to runtime JSON through core's v2 writer.

use glam::Vec2;
use petunia_core::clip::*;
use petunia_core::id::*;
use petunia_core::math::Transform2D;
use petunia_core::runtime::*;
use petunia_core::runtime_format::v2;
use petunia_core::skeleton::*;
use petunia_core::time::{TICKS_PER_SECOND, Ticks};

pub const SEC: i64 = TICKS_PER_SECOND;

pub struct TestRig {
    pub rig: CompiledRig,
    pub clips: Vec<CompiledClip>,
    pub json: String,
}

fn t(x: f32, y: f32) -> Transform2D {
    Transform2D::from_xy(x, y)
}

fn slot_with(
    sk: &mut Skeleton,
    ids: &mut IdGen,
    name: &str,
    bone: BoneId,
    att: Attachment,
    edit: impl FnOnce(&mut Slot),
) -> (SlotId, AttachmentId) {
    let slot: SlotId = ids.mint();
    let aid: AttachmentId = ids.mint();
    let mut s = Slot::new(name, bone);
    s.default_attachment = Some(aid);
    edit(&mut s);
    sk.slots.insert(slot, s);
    sk.layers.push(LayerNode::Layer(slot));
    let skin = sk.default_skin;
    sk.skins
        .get_mut(&skin)
        .unwrap()
        .attachments
        .insert((slot, aid), att);
    (slot, aid)
}

fn sprite(ids: &mut IdGen, pivot: Vec2) -> Attachment {
    let asset: AssetId = ids.mint();
    Attachment::Sprite {
        asset,
        region: Some([0, 0, 8, 8]),
        pivot,
        local_transform: Transform2D::IDENTITY,
        import: None,
    }
}

pub fn build() -> TestRig {
    let mut ids = IdGen::seeded(11);
    let root: BoneId = ids.mint();
    let skin: SkinId = ids.mint();
    let mut sk = Skeleton::new_2d("bevy_test", root, skin);
    let mut bone = |sk: &mut Skeleton, name: &str, parent: BoneId, x: f32, y: f32| -> BoneId {
        let id: BoneId = ids.mint();
        sk.bones.insert(
            id,
            Bone::new_2d(name, Some(parent), Transform2D::from_xy(x, y), 8.0),
        );
        id
    };
    let hip = bone(&mut sk, "hip", root, 0.5, 10.0);
    let arm = bone(&mut sk, "arm", hip, 6.0, 0.0);
    let hand = bone(&mut sk, "hand", arm, 8.0, 0.0);
    let m: BoneMaskId = ids.mint();
    sk.masks
        .insert(m, BoneMask::new("arm_only", [arm]).with_descendants());

    // Sprites: a body, a clip base with two clipping layers, a half-transparent group member,
    // an additive glow.
    let a = sprite(&mut ids, Vec2::new(4.0, 4.0));
    slot_with(&mut sk, &mut ids, "body", hip, a, |_| {});
    let a = sprite(&mut ids, Vec2::new(4.0, 4.0));
    slot_with(&mut sk, &mut ids, "base", hip, a, |_| {});
    let a = sprite(&mut ids, Vec2::new(2.0, 2.0));
    slot_with(&mut sk, &mut ids, "paint1", hip, a, |s| {
        s.clip_to_below = true;
        s.color = [1.0, 0.5, 0.25, 1.0];
    });
    let a = sprite(&mut ids, Vec2::new(6.0, 6.0));
    slot_with(&mut sk, &mut ids, "paint2", hip, a, |s| {
        s.clip_to_below = true
    });

    // A weighted mesh over hip and arm.
    let verts = vec![
        Vec2::new(0.0, 0.0),
        Vec2::new(8.0, 0.0),
        Vec2::new(8.0, 8.0),
        Vec2::new(0.0, 8.0),
    ];
    let weights = vec![
        VertexWeights(vec![(hip, 1.0)]),
        VertexWeights(vec![(hip, 0.4), (arm, 0.6)]),
        VertexWeights(vec![(arm, 1.0)]),
        VertexWeights(vec![(hip, 0.5), (arm, 0.5)]),
    ];
    let bind = sk.bind_at_rest(hip, [hip, arm]);
    let asset: AssetId = ids.mint();
    slot_with(
        &mut sk,
        &mut ids,
        "skinned",
        hip,
        Attachment::Mesh {
            asset,
            region: None,
            vertices: verts,
            uvs: vec![
                Vec2::new(0.0, 0.0),
                Vec2::new(1.0, 0.0),
                Vec2::new(1.0, 1.0),
                Vec2::new(0.0, 1.0),
            ],
            indices: vec![0, 1, 2, 0, 2, 3],
            hull: 4,
            weights,
            bind: Some(bind),
            local_transform: Transform2D::IDENTITY,
            import: None,
        },
        |_| {},
    );

    slot_with(
        &mut sk,
        &mut ids,
        "hurt",
        hand,
        Attachment::Hitbox {
            name: "hurtbox".into(),
            points: vec![
                Vec2::new(0.0, 0.0),
                Vec2::new(4.0, 0.0),
                Vec2::new(4.0, 4.0),
                Vec2::new(0.0, 4.0),
            ],
            import: None,
        },
        |_| {},
    );
    let a = sprite(&mut ids, Vec2::new(4.0, 4.0));
    slot_with(&mut sk, &mut ids, "glow", arm, a, |s| {
        s.blend_mode = BlendMode::Additive;
        s.color = [1.0, 1.0, 1.0, 0.5];
    });

    let rig = compile_rig(&sk).unwrap();
    let skid = SkeletonId::from_u64(1);

    let mut walk = AnimationClip::new("walk", skid, Ticks(SEC), 60.0);
    walk.tracks.insert(
        TrackTarget::BoneX(hip),
        Track::Scalar(vec![
            Keyframe::linear(Ticks(0), 0.5),
            Keyframe::linear(Ticks(SEC / 2), 4.25),
            Keyframe::linear(Ticks(SEC), 0.5),
        ]),
    );
    walk.tracks.insert(
        TrackTarget::BoneRotation(arm),
        Track::Scalar(vec![
            Keyframe::linear(Ticks(0), 0.0),
            Keyframe::linear(Ticks(SEC / 2), 0.9),
            Keyframe::linear(Ticks(SEC), 0.0),
        ]),
    );
    walk.tracks.insert(
        TrackTarget::BoneRotation(hip),
        Track::Scalar(vec![
            Keyframe::linear(Ticks(0), 0.0),
            Keyframe::linear(Ticks(SEC), 0.3),
        ]),
    );
    walk.tracks.insert(
        TrackTarget::Events,
        Track::Events(vec![Keyframe::stepped(
            Ticks(SEC / 2),
            EventKey {
                name: "step".into(),
                int: 3,
                float_bits: 1.5f32.to_bits(),
                string: "foot".into(),
            },
        )]),
    );
    walk.tracks.insert(
        TrackTarget::DrawOrder,
        Track::DrawOrder(vec![Keyframe::stepped(
            Ticks(SEC / 2),
            vec![(rig_slot(&sk, "body"), 2)],
        )]),
    );
    let mut wave = AnimationClip::new("wave", skid, Ticks(SEC / 2), 60.0);
    wave.looping = false;
    wave.tracks.insert(
        TrackTarget::BoneRotation(arm),
        Track::Scalar(vec![
            Keyframe::linear(Ticks(0), 0.0),
            Keyframe::linear(Ticks(SEC / 2), 1.25),
        ]),
    );
    wave.tracks.insert(
        TrackTarget::BoneRotation(hip),
        Track::Scalar(vec![
            Keyframe::linear(Ticks(0), 0.0),
            Keyframe::linear(Ticks(SEC / 2), -0.5),
        ]),
    );
    let clips = vec![
        compile_clip(&rig, &walk).unwrap(),
        compile_clip(&rig, &wave).unwrap(),
    ];

    // Atlas: one 64x64 page, an 8x8 region per compiled region index.
    let n = rig
        .attachments
        .iter()
        .flat_map(|a| match &a.kind {
            CompiledAttachmentKind::Sprite { region, .. } => vec![*region],
            CompiledAttachmentKind::Mesh(m) => vec![m.region],
            CompiledAttachmentKind::Sequence { cels } => cels.iter().map(|c| c.region).collect(),
            CompiledAttachmentKind::Hitbox { .. } => vec![],
        })
        .max()
        .map_or(0, |m| m + 1);
    let atlas = v2::Atlas {
        pages: vec![v2::AtlasPage {
            image_path: "test.atlas.png".into(),
        }],
        regions: (0..n)
            .map(|i| v2::AtlasRegion {
                page: 0,
                rect: [8 * i, 0, 8, 8],
                rotated: false,
                trim_offset: [0, 0],
                original_size: [8, 8],
            })
            .collect(),
    };
    let json = v2::to_json(&v2::to_runtime_file(&rig, &clips, atlas, false));
    TestRig { rig, clips, json }
}

fn rig_slot(sk: &Skeleton, name: &str) -> SlotId {
    *sk.slots.iter().find(|(_, s)| s.name == name).unwrap().0
}

#[cfg(feature = "render")]
/// A 64x64 opaque-white image with one transparent column, as an atlas page.
pub fn page_image() -> bevy::image::Image {
    use bevy::asset::RenderAssetUsages;
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
    let mut data = vec![255u8; 64 * 64 * 4];
    for y in 0..64 {
        // Column 3 of every region is transparent, so masks have a visible gap.
        for region in 0..8 {
            let x = region * 8 + 3;
            data[(y * 64 + x) * 4 + 3] = 0;
        }
    }
    bevy::image::Image::new(
        Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    )
}

/// A much smaller rig: two bones, one slot, one clip ("walk"). For swapping under a handle.
pub fn build_small() -> TestRig {
    let mut ids = IdGen::seeded(12);
    let root: BoneId = ids.mint();
    let skin: SkinId = ids.mint();
    let mut sk = Skeleton::new_2d("bevy_small", root, skin);
    let hip: BoneId = ids.mint();
    sk.bones.insert(
        hip,
        Bone::new_2d("hip", Some(root), Transform2D::from_xy(0.5, 10.0), 8.0),
    );
    let a = sprite(&mut ids, Vec2::new(4.0, 4.0));
    slot_with(&mut sk, &mut ids, "body", hip, a, |_| {});
    let rig = compile_rig(&sk).unwrap();
    let skid = SkeletonId::from_u64(2);
    let mut walk = AnimationClip::new("walk", skid, Ticks(SEC), 60.0);
    walk.tracks.insert(
        TrackTarget::BoneRotation(hip),
        Track::Scalar(vec![
            Keyframe::linear(Ticks(0), 0.0),
            Keyframe::linear(Ticks(SEC), 0.3),
        ]),
    );
    let clips = vec![compile_clip(&rig, &walk).unwrap()];
    let atlas = v2::Atlas {
        pages: vec![v2::AtlasPage {
            image_path: "test.atlas.png".into(),
        }],
        regions: vec![v2::AtlasRegion {
            page: 0,
            rect: [0, 0, 8, 8],
            rotated: false,
            trim_offset: [0, 0],
            original_size: [8, 8],
        }],
    };
    let json = v2::to_json(&v2::to_runtime_file(&rig, &clips, atlas, false));
    TestRig { rig, clips, json }
}
