//! The "New project" starting state: a small 2D skeleton with a generated
//! pixel-art character, so the shell is usable without assets or importers.

use petunia_core::clip::{AnimationClip, KeyValue, Keyframe};
use petunia_core::doc::{AssetRef, Command, Document, ProjectSettings};
use petunia_core::id::{
    AssetId, AttachmentId, BoneId, CelId, IdGen, LayerGroupId, SkeletonId, SkinId, SlotId,
};
use petunia_core::math::Transform2D;
use petunia_core::skeleton::{Attachment, Bone, Cel, CelSource, LocalTransform, Skeleton, Slot};
use petunia_core::time::Ticks;

use crate::images::{GeneratedImage, encode_png};
use petunia_core::clip::TrackTarget;

/// The demo document plus the pixels of its generated images.
pub struct DemoProject {
    pub doc: Document,
    pub skeleton: SkeletonId,
    pub images: Vec<GeneratedImage>,
}

/// A tiny RGBA canvas for generating the demo art.
struct Canvas {
    w: u32,
    h: u32,
    px: Vec<u8>,
}

type Rgba = [u8; 4];

impl Canvas {
    fn new(w: u32, h: u32) -> Self {
        Self {
            w,
            h,
            px: vec![0; (w * h * 4) as usize],
        }
    }

    fn set(&mut self, x: u32, y: u32, c: Rgba) {
        if x < self.w && y < self.h {
            let i = ((y * self.w + x) * 4) as usize;
            self.px[i..i + 4].copy_from_slice(&c);
        }
    }

    fn fill(&mut self, x: u32, y: u32, w: u32, h: u32, c: Rgba) {
        for yy in y..y + h {
            for xx in x..x + w {
                self.set(xx, yy, c);
            }
        }
    }

    /// A filled rectangle over the whole canvas with a 1 px outline.
    fn block(w: u32, h: u32, fill: Rgba, outline: Rgba) -> Self {
        let mut c = Self::new(w, h);
        c.fill(0, 0, w, h, outline);
        c.fill(1, 1, w - 2, h - 2, fill);
        c
    }

    fn finish(self, asset: AssetId, path: &str) -> GeneratedImage {
        GeneratedImage {
            asset,
            path: path.into(),
            png: encode_png(self.w, self.h, &self.px),
            width: self.w,
            height: self.h,
        }
    }
}

const OUTLINE: Rgba = [0x1c, 0x1a, 0x2e, 255];
const SKIN: Rgba = [0xf0, 0xc2, 0x94, 255];
const SHIRT: Rgba = [0x3d, 0x6f, 0xd6, 255];
const SHIRT_LIGHT: Rgba = [0x5b, 0x8c, 0xee, 255];
const PANTS: Rgba = [0x43, 0x4a, 0x6e, 255];
const HAIR: Rgba = [0x6b, 0x3a, 0x1e, 255];
const BELT: Rgba = [0xe0, 0xa8, 0x32, 255];

fn pelvis() -> Canvas {
    let mut c = Canvas::block(22, 44, PANTS, OUTLINE);
    c.fill(1, 1, 20, 4, BELT);
    c.fill(9, 1, 4, 4, [0xf5, 0xd8, 0x6b, 255]);
    c
}

fn torso() -> Canvas {
    let mut c = Canvas::block(22, 66, SHIRT, OUTLINE);
    c.fill(2, 2, 4, 62, SHIRT_LIGHT);
    c
}

fn head() -> Canvas {
    let mut c = Canvas::block(24, 28, SKIN, OUTLINE);
    c.fill(1, 1, 22, 8, HAIR);
    c.fill(5, 14, 4, 4, OUTLINE);
    c.fill(15, 14, 4, 4, OUTLINE);
    c.fill(9, 22, 6, 1, OUTLINE);
    c
}

fn arm() -> Canvas {
    let mut c = Canvas::block(10, 38, SHIRT, OUTLINE);
    c.fill(1, 1, 8, 9, SKIN);
    c
}

fn leg() -> Canvas {
    let mut c = Canvas::block(12, 32, PANTS, OUTLINE);
    c.fill(1, 27, 10, 4, HAIR);
    c
}

/// A new document containing a root, a few demo bones, one layer group and the layers of
/// a small pixel-art character. Built as the base state (not an undo step), with fresh random IDs.
pub fn demo_document() -> (Document, SkeletonId) {
    let p = demo_project_with(&mut IdGen::from_entropy());
    (p.doc, p.skeleton)
}

/// Same as [`demo_document`] with a caller-provided ID generator (deterministic in tests).
pub fn demo_document_with(ids: &mut IdGen) -> (Document, SkeletonId) {
    let p = demo_project_with(ids);
    (p.doc, p.skeleton)
}

/// The demo project: skeleton, sprites (as generated images), one "Idle" clip.
pub fn demo_project() -> DemoProject {
    demo_project_with(&mut IdGen::from_entropy())
}

pub fn demo_project_with(ids: &mut IdGen) -> DemoProject {
    let mut doc = Document::new(ProjectSettings {
        name: "Untitled".into(),
        ..ProjectSettings::default()
    });
    let sk_id: SkeletonId = ids.mint();
    let root: BoneId = ids.mint();
    let skin: SkinId = ids.mint();
    let mut sk = Skeleton::new_2d("Demo", root, skin);
    {
        let r = sk.bones.get_mut(&root).expect("root");
        r.rest = LocalTransform::D2(Transform2D {
            y: -60.0,
            rotation: std::f32::consts::FRAC_PI_2,
            ..Transform2D::IDENTITY
        });
        r.length = 60.0;
    }
    doc.apply(Command::AddSkeleton {
        id: sk_id,
        skeleton: sk,
    })
    .expect("add skeleton");

    let mut add = |doc: &mut Document, name: &str, parent: BoneId, t: Transform2D, len: f32| {
        let id: BoneId = ids.mint();
        doc.apply(Command::AddBone {
            skeleton: sk_id,
            id,
            bone: Bone::new_2d(name, Some(parent), t, len),
        })
        .expect("add bone");
        id
    };
    let spine = add(
        &mut doc,
        "spine",
        root,
        Transform2D::from_xy(60.0, 0.0),
        70.0,
    );
    let head_bone = add(
        &mut doc,
        "head",
        spine,
        Transform2D::from_xy(70.0, 0.0),
        40.0,
    );
    let arm_l = add(
        &mut doc,
        "arm_l",
        spine,
        Transform2D {
            x: 55.0,
            rotation: 1.9,
            ..Transform2D::IDENTITY
        },
        40.0,
    );
    let arm_r = add(
        &mut doc,
        "arm_r",
        spine,
        Transform2D {
            x: 55.0,
            rotation: -1.9,
            ..Transform2D::IDENTITY
        },
        40.0,
    );
    // Legs hang down from the hips (the root points up, so "down" is a half turn).
    let down = std::f32::consts::PI;
    let thigh_l = add(
        &mut doc,
        "thigh_l",
        root,
        Transform2D {
            x: 12.0,
            y: 7.0,
            rotation: down,
            ..Transform2D::IDENTITY
        },
        32.0,
    );
    let shin_l = add(
        &mut doc,
        "shin_l",
        thigh_l,
        Transform2D::from_xy(32.0, 0.0),
        32.0,
    );
    let thigh_r = add(
        &mut doc,
        "thigh_r",
        root,
        Transform2D {
            x: 12.0,
            y: -7.0,
            rotation: down,
            ..Transform2D::IDENTITY
        },
        32.0,
    );
    let shin_r = add(
        &mut doc,
        "shin_r",
        thigh_r,
        Transform2D::from_xy(32.0, 0.0),
        32.0,
    );
    // An IK target for the left leg: the foot's rest position, in root space.
    let _foot_l = add(
        &mut doc,
        "foot_l",
        root,
        Transform2D::from_xy(-46.0, 7.0),
        12.0,
    );

    // Sprites. Each image is upright in the PNG; the attachment rotates it a quarter turn
    // clockwise so the image's up runs along the bone (+X), and centres it at `along`.
    let group: LayerGroupId = ids.mint();
    doc.apply(Command::AddLayerGroup {
        skeleton: sk_id,
        id: group,
        name: "Character".into(),
        parent: None,
        index: 0,
    })
    .expect("add group");
    let quarter = -std::f32::consts::FRAC_PI_2;
    // (slot name, bone, image, asset file, centre along the bone). Back to front.
    let layers: Vec<(&str, BoneId, Canvas, &str, f32)> = vec![
        ("arm_r", arm_r, arm(), "arm_r", 20.0),
        ("leg_r_lower", shin_r, leg(), "leg_r_lower", 16.0),
        ("leg_r_upper", thigh_r, leg(), "leg_r_upper", 16.0),
        ("pelvis", root, pelvis(), "pelvis", 32.0),
        ("leg_l_lower", shin_l, leg(), "leg_l_lower", 16.0),
        ("leg_l_upper", thigh_l, leg(), "leg_l_upper", 16.0),
        ("body", spine, torso(), "body", 34.0),
        ("arm_l", arm_l, arm(), "arm_l", 20.0),
        ("head", head_bone, head(), "head", 15.0),
    ];
    let mut images = Vec::new();
    for (i, (name, bone, canvas, file, along)) in layers.into_iter().enumerate() {
        let slot: SlotId = ids.mint();
        doc.apply(Command::AddSlot {
            skeleton: sk_id,
            id: slot,
            slot: Slot::new(name, bone),
            parent: Some(group),
            index: i as u32,
        })
        .expect("add slot");
        let asset: AssetId = ids.mint();
        let path = format!("assets/demo/{file}.png");
        doc.apply(Command::SetAsset {
            id: asset,
            asset: Some(AssetRef { path: path.clone() }),
        })
        .expect("add asset");
        let (w, h) = (canvas.w as f32, canvas.h as f32);
        let att: AttachmentId = ids.mint();
        doc.apply(Command::SetAttachment {
            skeleton: sk_id,
            skin,
            slot,
            attachment: att,
            payload: Some(Attachment::Sprite {
                asset,
                region: None,
                pivot: glam::Vec2::new(w / 2.0, h / 2.0),
                local_transform: Transform2D {
                    x: along,
                    rotation: quarter,
                    ..Transform2D::IDENTITY
                },
                import: None,
            }),
        })
        .expect("add attachment");
        doc.apply(Command::SetSlotDefaultAttachment {
            skeleton: sk_id,
            slot,
            attachment: Some(att),
        })
        .expect("default attachment");
        images.push(canvas.finish(asset, &path));
    }

    // Two frame-by-frame layers on the head: blinking eyes and a talking mouth, each a
    // Sequence of cels (the mouth's first cel is shown again later, a linked cel).
    let mut cel_layer = |doc: &mut Document,
                         images: &mut Vec<GeneratedImage>,
                         name: &str,
                         index: u32,
                         // (x, y) of the cel's top-left in head-image pixels, relative to the head's centre
                         offset: (f32, f32),
                         cels: Vec<Canvas>|
     -> (SlotId, AttachmentId, Vec<CelId>) {
        let slot: SlotId = ids.mint();
        doc.apply(Command::AddSlot {
            skeleton: sk_id,
            id: slot,
            slot: Slot::new(name, head_bone),
            parent: Some(group),
            index,
        })
        .expect("add cel slot");
        let att: AttachmentId = ids.mint();
        let mut map = std::collections::BTreeMap::new();
        let mut order = Vec::new();
        for (i, canvas) in cels.into_iter().enumerate() {
            let asset: AssetId = ids.mint();
            let path = format!("assets/demo/{name}_{}.png", i + 1);
            doc.apply(Command::SetAsset {
                id: asset,
                asset: Some(AssetRef { path: path.clone() }),
            })
            .expect("add cel asset");
            let cel: CelId = ids.mint();
            map.insert(
                cel,
                Cel {
                    source: CelSource::Asset {
                        asset,
                        region: None,
                        frame: None,
                    },
                    offset: glam::Vec2::new(offset.0, offset.1),
                },
            );
            order.push(cel);
            images.push(canvas.finish(asset, &path));
        }
        doc.apply(Command::SetAttachment {
            skeleton: sk_id,
            skin,
            slot,
            attachment: att,
            payload: Some(Attachment::Sequence {
                cels: map,
                local_transform: Transform2D {
                    x: 15.0,
                    rotation: quarter,
                    ..Transform2D::IDENTITY
                },
                import: None,
            }),
        })
        .expect("add cel attachment");
        doc.apply(Command::SetSlotDefaultAttachment {
            skeleton: sk_id,
            slot,
            attachment: Some(att),
        })
        .expect("default cel attachment");
        (slot, att, order)
    };
    let eye = |lid: u32, pupil: bool| {
        let mut c = Canvas::new(14, 4);
        for x0 in [0u32, 10] {
            c.fill(x0, 0, 4, 4, [0xf4, 0xf4, 0xff, 255]);
            if pupil {
                c.fill(x0 + 1, 1, 2, 2, OUTLINE);
            }
            if lid > 0 {
                c.fill(x0, 0, 4, lid, SKIN);
            }
            if lid >= 4 {
                c.fill(x0, 2, 4, 1, OUTLINE);
            }
        }
        c
    };
    let (eyes_slot, eyes_att, eyes) = cel_layer(
        &mut doc,
        &mut images,
        "eyes",
        9,
        (-7.0, 0.0),
        vec![eye(4, false), eye(2, true), eye(0, true)],
    );
    let mouth = |h: u32| {
        let mut c = Canvas::new(6, 3);
        c.fill(0, 0, 6, h, OUTLINE);
        if h > 1 {
            c.fill(1, 1, 4, h - 1, [0xc2, 0x3b, 0x4a, 255]);
        }
        c
    };
    let (mouth_slot, mouth_att, mouth) = cel_layer(
        &mut doc,
        &mut images,
        "mouth",
        10,
        (-3.0, 8.0),
        vec![mouth(1), mouth(3)],
    );

    // One looping clip so Animate mode has something to play.
    let fps = doc.settings.default_fps;
    let clip_id = ids.mint();
    let mut clip = AnimationClip::new("Idle", sk_id, Ticks(6000), fps);
    clip.looping = true;
    doc.apply(Command::AddClip { id: clip_id, clip })
        .expect("add clip");
    let mut key = |target: TrackTarget, frame: i64, v: f32| {
        doc.apply(Command::SetKeyframe {
            clip: clip_id,
            target,
            key: KeyValue::Scalar(Keyframe::linear(Ticks(frame * 250), v)),
        })
        .expect("key");
    };
    for (f, v) in [(0, 0.0), (12, 2.5), (24, 0.0)] {
        key(TrackTarget::BoneY(spine), f, v);
    }
    for (f, v) in [(0, 0.0), (12, 0.12), (24, 0.0)] {
        key(TrackTarget::BoneRotation(head_bone), f, v);
    }
    for (f, v) in [(0, 0.0), (12, 0.35), (24, 0.0)] {
        key(TrackTarget::BoneRotation(arm_l), f, v);
        key(TrackTarget::BoneRotation(arm_r), f, -v);
    }
    // Frame-by-frame keys: eyes closed, half open, open; the mouth opens and closes (cel 1 again).
    let mut cel_key = |slot: SlotId, att: AttachmentId, frame: i64, cel: CelId| {
        doc.apply(Command::SetKeyframe {
            clip: clip_id,
            target: TrackTarget::Cel(slot, att),
            key: KeyValue::Cel(Keyframe::stepped(Ticks(frame * 250), Some(cel))),
        })
        .expect("cel key");
    };
    for (f, i) in [(0, 0), (3, 1), (6, 2)] {
        cel_key(eyes_slot, eyes_att, f, eyes[i]);
    }
    for (f, i) in [(0, 0), (4, 1), (8, 0)] {
        cel_key(mouth_slot, mouth_att, f, mouth[i]);
    }
    DemoProject {
        doc,
        skeleton: sk_id,
        images,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use petunia_core::doc::check_document;

    #[test]
    fn demo_is_valid() {
        let (doc, sk_id) = demo_document();
        assert!(
            check_document(&doc).is_empty(),
            "{:?}",
            check_document(&doc)
        );
        let sk = &doc.skeletons[&sk_id];
        assert_eq!(sk.bones.len(), 10);
        assert_eq!(sk.draw_order().len(), 11);
    }
}
