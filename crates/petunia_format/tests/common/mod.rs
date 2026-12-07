#![allow(dead_code)]
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use petunia_core::clip::*;
use petunia_core::doc::*;
use petunia_core::glam::Vec2;
use petunia_core::id::*;
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Unique, auto-removed temp directory.
pub struct TempDir(pub PathBuf);
impl TempDir {
    pub fn new(tag: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let p =
            std::env::temp_dir().join(format!("petunia_fmt_{}_{}_{}", std::process::id(), tag, n));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// All files under `dir` (relative path -> bytes), excluding `.petunia`.
pub fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, cur: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(cur).unwrap().flatten() {
            let p = e.path();
            let rel = p
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if rel == ".petunia" {
                continue;
            }
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                out.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

pub fn bid(n: u64) -> BoneId {
    BoneId::from_u64(n)
}

pub fn fixture_doc() -> Document {
    let mut doc = Document::new(ProjectSettings {
        name: "Fixture Hero".into(),
        project_type: ProjectType::Mixed,
        pixel_mode: true,
        default_fps: 12.0,
    });
    let asset = AssetId::from_u64(0xa0a0_0000_0000_0001);
    doc.assets.insert(
        asset,
        AssetRef {
            path: "assets/hero.png".into(),
        },
    );

    let image_id = ImageId::from_u64(0x1111_2222_3333_4444);
    let mut img = RasterImage::default();
    let mut px = vec![0u8; TileData::BYTES];
    for (i, b) in px.iter_mut().enumerate() {
        *b = (i * 7 % 251) as u8;
    }
    img.tiles.insert(TileCoord { x: 0, y: 0 }, TileData(px));
    img.tiles
        .insert(TileCoord { x: -1, y: 2 }, TileData::transparent());
    doc.images.insert(image_id, img);

    let sk_id = SkeletonId::from_u64(0x1a2b_3c4d_0000_0001);
    let root = bid(0x10);
    let arm = bid(0x11);
    let hand = bid(0x12);
    let target = bid(0x13);
    let skin = SkinId::from_u64(0x20);
    let mut sk = Skeleton::new_2d("Hero Éclair", root, skin);
    sk.pixels_per_unit = 2.0;
    sk.bones.get_mut(&root).unwrap().length = 16.0;
    sk.bones.get_mut(&root).unwrap().rest = LocalTransform::D2(Transform2D {
        x: -0.0,
        ..Transform2D::IDENTITY
    });
    let mut a = Bone::new_2d(
        "arm",
        Some(root),
        Transform2D {
            x: 10.0,
            y: -0.0,
            rotation: 0.5,
            ..Transform2D::IDENTITY
        },
        12.5,
    );
    a.inherit_mode = InheritMode::NoScaleOrReflection;
    a.editor_color = Some([255, 0, 128]);
    a.collections = BTreeSet::from(["arms".to_string(), "left \"quoted\" -0.0".to_string()]);
    sk.bones.insert(arm, a);
    let mut h = Bone::new_2d(
        "hand",
        Some(arm),
        Transform2D {
            shear_x: 0.1,
            scale_x: -1.0,
            ..Transform2D::IDENTITY
        },
        4.0,
    );
    h.inherit_mode = InheritMode::OnlyTranslation;
    sk.bones.insert(hand, h);
    sk.bones.insert(
        target,
        Bone::new_2d(
            "ik_target",
            Some(root),
            Transform2D::from_xy(30.0, 5.0),
            1.0,
        ),
    );

    let s_body = SlotId::from_u64(0x30);
    let s_arm = SlotId::from_u64(0x31);
    let s_fx = SlotId::from_u64(0x32);
    let a_body = AttachmentId::from_u64(0x40);
    let a_arm = AttachmentId::from_u64(0x41);
    let a_fx = AttachmentId::from_u64(0x42);
    let mut slot = Slot::new("body", root);
    slot.default_attachment = Some(a_body);
    slot.blend_mode = BlendMode::Additive;
    sk.slots.insert(s_body, slot);
    sk.slots.insert(s_arm, Slot::new("arm", arm));
    let mut fx = Slot::new("fx", hand);
    fx.color = [1.0, 0.5, -0.0, 0.75];
    sk.slots.insert(s_fx, fx);

    let g1 = LayerGroupId::from_u64(0x50);
    let g2 = LayerGroupId::from_u64(0x51);
    sk.layer_groups.insert(
        g2,
        LayerGroup {
            name: "inner".into(),
            opacity: 0.5,
            children: vec![LayerNode::Layer(s_fx)],
        },
    );
    sk.layer_groups.insert(
        g1,
        LayerGroup {
            name: "outer".into(),
            opacity: 1.0,
            children: vec![LayerNode::Layer(s_arm), LayerNode::Group(g2)],
        },
    );
    sk.layers = vec![LayerNode::Layer(s_body), LayerNode::Group(g1)];

    let skin_obj = sk.skins.get_mut(&skin).unwrap();
    skin_obj.attachments.insert(
        (s_body, a_body),
        Attachment::Sprite {
            asset,
            region: Some([0, 0, 32, 48]),
            pivot: Vec2::new(16.0, -0.0),
            local_transform: Transform2D::IDENTITY,
            import: Some(ImportSource {
                file: asset,
                layer_path: vec!["Body".into(), "Torso".into()],
                frame: Some(2),
            }),
        },
    );
    let (c1, c2, c3) = (
        CelId::from_u64(0x60),
        CelId::from_u64(0x61),
        CelId::from_u64(0x62),
    );
    let mut cels = BTreeMap::new();
    cels.insert(
        c1,
        Cel {
            source: CelSource::Asset {
                asset,
                region: None,
                frame: Some(0),
            },
            offset: Vec2::new(1.0, 2.0),
        },
    );
    cels.insert(
        c2,
        Cel {
            source: CelSource::Raster(image_id),
            offset: Vec2::ZERO,
        },
    );
    cels.insert(
        c3,
        Cel {
            source: CelSource::Asset {
                asset,
                region: Some([1, 2, 3, 4]),
                frame: None,
            },
            offset: Vec2::new(-0.0, 0.5),
        },
    );
    skin_obj.attachments.insert(
        (s_arm, a_arm),
        Attachment::Sequence {
            cels,
            local_transform: Transform2D::from_xy(1.0, 1.0),
            import: None,
        },
    );
    sk.skins.insert(
        SkinId::from_u64(0x21),
        Skin {
            name: "alt".into(),
            attachments: BTreeMap::new(),
        },
    );
    let _ = a_fx;

    let ik = ConstraintId::from_u64(0x70);
    sk.constraints.insert(
        ik,
        Constraint::TwoBoneIk {
            name: "arm ik".into(),
            parent_bone: arm,
            child_bone: hand,
            target_bone: target,
            mix: 1.0,
            softness: 0.0,
            bend_positive: true,
            compress: false,
            stretch: true,
        },
    );
    sk.constraint_order = vec![ik];
    doc.skeletons.insert(sk_id, sk);

    // Clip with every track kind.
    let mut clip = AnimationClip::new("Idle/Walk", sk_id, Ticks::from_ms(1000), 12.0);
    clip.tracks.insert(
        TrackTarget::BoneRotation(arm),
        Track::Scalar(vec![
            Keyframe::linear(Ticks(0), -0.0),
            Keyframe {
                time: Ticks(3000),
                value: 1.5,
                interp: Interp::Bezier,
                in_handle: Handle {
                    dt: -100.0,
                    dv: -0.0,
                    kind: HandleKind::Aligned,
                },
                out_handle: Handle {
                    dt: 100.0,
                    dv: 0.25,
                    kind: HandleKind::Free,
                },
            },
        ]),
    );
    clip.tracks.insert(
        TrackTarget::BoneX(root),
        Track::Scalar(vec![Keyframe::stepped(Ticks(0), 2.0)]),
    );
    clip.tracks.insert(
        TrackTarget::SlotColor(s_fx),
        Track::Color(vec![
            Keyframe::linear(Ticks(0), [1.0, 1.0, 1.0, 1.0]),
            Keyframe::linear(Ticks(600), [0.0, -0.0, 0.5, 0.0]),
        ]),
    );
    clip.tracks.insert(
        TrackTarget::SlotAttachment(s_body),
        Track::Attachment(vec![
            Keyframe::stepped(Ticks(0), Some(a_body)),
            Keyframe::stepped(Ticks(60), None),
        ]),
    );
    clip.tracks.insert(
        TrackTarget::Cel(s_arm, a_arm),
        Track::Cel(vec![
            Keyframe::stepped(Ticks(0), Some(c1)),
            Keyframe::stepped(Ticks(300), Some(c2)),
            Keyframe::stepped(Ticks(600), None),
        ]),
    );
    clip.tracks.insert(
        TrackTarget::IkFlags(ik),
        Track::Flags(vec![Keyframe::stepped(
            Ticks(0),
            IkFlags {
                bend_positive: false,
                compress: true,
                stretch: false,
            },
        )]),
    );
    clip.tracks.insert(
        TrackTarget::IkMix(ik),
        Track::Scalar(vec![Keyframe::linear(Ticks(0), 0.5)]),
    );
    clip.tracks.insert(
        TrackTarget::DrawOrder,
        Track::DrawOrder(vec![Keyframe::stepped(
            Ticks(120),
            vec![(s_body, 1), (s_arm, -1)],
        )]),
    );
    clip.tracks.insert(
        TrackTarget::Events,
        Track::Events(vec![Keyframe::stepped(
            Ticks(0),
            EventKey {
                name: "footstep".into(),
                int: 3,
                float_bits: 1.5f32.to_bits(),
                string: "a \"q\" -0.0\nz".into(),
            },
        )]),
    );
    let clip_id = ClipId::from_u64(0x7f3a_9c12_0000_0001);
    doc.clips.insert(clip_id, clip);
    let mut clip2 = AnimationClip::new("", sk_id, Ticks(600), 24.0);
    clip2.looping = false;
    doc.clips
        .insert(ClipId::from_u64(0x7f3a_9c12_0000_0002), clip2);
    doc
}

/// Create the asset file the fixture document references.
pub fn write_fixture_asset(dir: &Path) {
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::write(dir.join("assets/hero.png"), b"not really a png\n").unwrap();
}

/// Save the fixture document plus its asset file.
pub fn save_fixture(doc: &Document, dir: &Path) {
    write_fixture_asset(dir);
    petunia_format::save_project(doc, dir).unwrap();
}
