//! Shared fixture for the doc tests (included with `mod doc_common;`).
#![cfg(feature = "authoring")]
#![allow(dead_code)]

use glam::Vec2;
use petunia_core::clip::*;
use petunia_core::doc::*;
use petunia_core::id::*;
use petunia_core::math::*;
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;

pub struct Fx {
    pub sk: SkeletonId,
    pub sk2: SkeletonId,
    pub root: BoneId,
    pub arm: BoneId,
    pub forearm: BoneId,
    pub hand: BoneId,
    pub leg: BoneId,
    pub shin: BoneId,
    pub foot: BoneId,
    pub extra: BoneId,
    pub body: SlotId,
    pub head: SlotId,
    pub spare: SlotId,
    pub group: LayerGroupId,
    pub empty_group: LayerGroupId,
    pub skin: SkinId,
    pub skin2: SkinId,
    pub att_body: AttachmentId,
    pub att_head: AttachmentId,
    pub cel1: CelId,
    pub cel2: CelId,
    pub cel3: CelId,
    pub ik1: ConstraintId,
    pub ik2: ConstraintId,
    pub clip: ClipId,
    pub clip2: ClipId,
    pub asset: AssetId,
    pub asset2: AssetId,
    pub img: ImageId,
    pub img2: ImageId,
}

pub fn b(n: u64) -> BoneId {
    BoneId::from_u64(n)
}

pub fn tile(v: u8) -> TileData {
    TileData(vec![v; TileData::BYTES])
}

pub fn must(doc: &mut Document, c: Command) {
    if let Err(e) = doc.apply(c.clone()) {
        panic!("fixture command failed: {e}\n{c:?}");
    }
}

pub fn fixture() -> (Document, Fx) {
    let fx = Fx {
        sk: SkeletonId::from_u64(1),
        sk2: SkeletonId::from_u64(2),
        root: b(10),
        arm: b(11),
        forearm: b(12),
        hand: b(13),
        leg: b(14),
        shin: b(15),
        foot: b(16),
        extra: b(17),
        body: SlotId::from_u64(20),
        head: SlotId::from_u64(21),
        spare: SlotId::from_u64(22),
        group: LayerGroupId::from_u64(30),
        empty_group: LayerGroupId::from_u64(31),
        skin: SkinId::from_u64(40),
        skin2: SkinId::from_u64(41),
        att_body: AttachmentId::from_u64(50),
        att_head: AttachmentId::from_u64(51),
        cel1: CelId::from_u64(60),
        cel2: CelId::from_u64(61),
        cel3: CelId::from_u64(62),
        ik1: ConstraintId::from_u64(70),
        ik2: ConstraintId::from_u64(71),
        clip: ClipId::from_u64(80),
        clip2: ClipId::from_u64(81),
        asset: AssetId::from_u64(90),
        asset2: AssetId::from_u64(91),
        img: ImageId::from_u64(100),
        img2: ImageId::from_u64(101),
    };
    let mut doc = Document::new(ProjectSettings::default());
    must(
        &mut doc,
        Command::SetAsset {
            id: fx.asset,
            asset: Some(AssetRef {
                path: "art/hero.png".into(),
            }),
        },
    );
    must(
        &mut doc,
        Command::SetAsset {
            id: fx.asset2,
            asset: Some(AssetRef {
                path: "art/unused.png".into(),
            }),
        },
    );
    must(
        &mut doc,
        Command::AddSkeleton {
            id: fx.sk,
            skeleton: Skeleton::new_2d("hero", fx.root, fx.skin),
        },
    );
    let s = fx.sk;
    let bone = |name: &str, p: BoneId, x: f32| {
        Bone::new_2d(name, Some(p), Transform2D::from_xy(x, 0.0), 10.0)
    };
    for (id, name, parent, x) in [
        (fx.arm, "arm", fx.root, 5.0),
        (fx.forearm, "forearm", fx.arm, 10.0),
        (fx.hand, "hand", fx.root, 30.0),
        (fx.leg, "leg", fx.root, -5.0),
        (fx.shin, "shin", fx.leg, 10.0),
        (fx.foot, "foot", fx.root, -30.0),
        (fx.extra, "extra", fx.root, 1.0),
    ] {
        must(
            &mut doc,
            Command::AddBone {
                skeleton: s,
                id,
                bone: bone(name, parent, x),
            },
        );
    }
    must(
        &mut doc,
        Command::AddLayerGroup {
            skeleton: s,
            id: fx.group,
            name: "front".into(),
            parent: None,
            index: 0,
        },
    );
    must(
        &mut doc,
        Command::AddLayerGroup {
            skeleton: s,
            id: fx.empty_group,
            name: "empty".into(),
            parent: None,
            index: 5,
        },
    );
    must(
        &mut doc,
        Command::SetLayerGroup {
            skeleton: s,
            group: fx.empty_group,
            name: "empty".into(),
            opacity: 0.5,
        },
    );
    must(
        &mut doc,
        Command::AddSlot {
            skeleton: s,
            id: fx.body,
            slot: Slot::new("body", fx.root),
            parent: None,
            index: 0,
        },
    );
    must(
        &mut doc,
        Command::AddSlot {
            skeleton: s,
            id: fx.head,
            slot: Slot::new("head", fx.arm),
            parent: Some(fx.group),
            index: 0,
        },
    );
    must(
        &mut doc,
        Command::AddSlot {
            skeleton: s,
            id: fx.spare,
            slot: Slot::new("spare", fx.root),
            parent: None,
            index: 9,
        },
    );
    must(
        &mut doc,
        Command::AddSkin {
            skeleton: s,
            id: fx.skin2,
            skin: Skin {
                name: "alt".into(),
                attachments: Default::default(),
            },
        },
    );
    must(
        &mut doc,
        Command::SetAttachment {
            skeleton: s,
            skin: fx.skin,
            slot: fx.body,
            attachment: fx.att_body,
            payload: Some(Attachment::Sprite {
                asset: fx.asset,
                region: Some([0, 0, 8, 8]),
                pivot: Vec2::new(4.0, 4.0),
                local_transform: Transform2D::IDENTITY,
                import: None,
            }),
        },
    );
    must(
        &mut doc,
        Command::SetImage {
            image: fx.img,
            payload: Some(RasterImage::default()),
        },
    );
    must(
        &mut doc,
        Command::SetTiles {
            image: fx.img,
            tiles: vec![(TileCoord { x: 0, y: 0 }, Some(tile(7)))],
        },
    );
    must(
        &mut doc,
        Command::SetAttachment {
            skeleton: s,
            skin: fx.skin,
            slot: fx.head,
            attachment: fx.att_head,
            payload: Some(Attachment::Sequence {
                cels: [
                    (
                        fx.cel1,
                        Cel {
                            source: CelSource::Asset {
                                asset: fx.asset,
                                region: None,
                                frame: Some(0),
                            },
                            offset: Vec2::ZERO,
                        },
                    ),
                    (
                        fx.cel2,
                        Cel {
                            source: CelSource::Raster(fx.img),
                            offset: Vec2::new(1.0, 2.0),
                        },
                    ),
                ]
                .into(),
                local_transform: Transform2D::IDENTITY,
                import: None,
            }),
        },
    );
    let ik = |p, c, t| Constraint::TwoBoneIk {
        name: "ik".into(),
        parent_bone: p,
        child_bone: c,
        target_bone: t,
        mix: 1.0,
        softness: 0.0,
        bend_positive: true,
        compress: false,
        stretch: false,
    };
    must(
        &mut doc,
        Command::AddConstraint {
            skeleton: s,
            id: fx.ik2,
            constraint: ik(fx.leg, fx.shin, fx.foot),
        },
    );
    must(
        &mut doc,
        Command::AddConstraint {
            skeleton: s,
            id: fx.ik1,
            constraint: ik(fx.arm, fx.forearm, fx.hand),
        },
    );
    must(
        &mut doc,
        Command::AddSkeleton {
            id: fx.sk2,
            skeleton: Skeleton::new_2d("other", b(200), SkinId::from_u64(201)),
        },
    );
    must(
        &mut doc,
        Command::AddClip {
            id: fx.clip,
            clip: AnimationClip::new("walk", s, Ticks(6000), 24.0),
        },
    );
    must(
        &mut doc,
        Command::AddClip {
            id: fx.clip2,
            clip: AnimationClip::new("idle", s, Ticks(3000), 24.0),
        },
    );
    let c = fx.clip;
    for (t, v) in [(0, 0.0), (1000, 1.0), (2000, 0.5)] {
        must(
            &mut doc,
            Command::SetKeyframe {
                clip: c,
                target: TrackTarget::BoneRotation(fx.arm),
                key: KeyValue::Scalar(Keyframe::linear(Ticks(t), v)),
            },
        );
    }
    must(
        &mut doc,
        Command::SetKeyframe {
            clip: c,
            target: TrackTarget::IkMix(fx.ik1),
            key: KeyValue::Scalar(Keyframe::linear(Ticks(0), 1.0)),
        },
    );
    must(
        &mut doc,
        Command::SetKeyframe {
            clip: c,
            target: TrackTarget::BoneX(fx.extra),
            key: KeyValue::Scalar(Keyframe::linear(Ticks(5), 1.0)),
        },
    );
    for (t, cel) in [(0, Some(fx.cel1)), (500, Some(fx.cel2)), (900, None)] {
        must(
            &mut doc,
            Command::SetKeyframe {
                clip: c,
                target: TrackTarget::Cel(fx.head, fx.att_head),
                key: KeyValue::Cel(Keyframe::stepped(Ticks(t), cel)),
            },
        );
    }
    (doc, fx)
}

pub fn key(t: i64, v: f32) -> KeyValue {
    KeyValue::Scalar(Keyframe::linear(Ticks(t), v))
}

pub fn ron_of(doc: &Document) -> String {
    ron::to_string(doc).expect("ron")
}
