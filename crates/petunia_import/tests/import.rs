mod common;

use common::*;
use petunia_core::clip::{Track, TrackTarget};
use petunia_core::doc::{Command, Document, ProjectSettings, Severity, check_document};
use petunia_core::id::*;
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;
use petunia_import::*;

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

pub fn sample() -> Enc {
    let mut e = Enc::new(4, 4);
    e.layers = vec![
        layer("bg", 0),
        group("chars", 0),
        layer("body", 1),
        layer("eyes", 1),
        {
            let mut l = layer("top", 0);
            l.opacity = 128;
            l.flags = 2; // hidden
            l.blend = 1; // multiply
            l
        },
    ];
    let bg = solid(4, 4, GREEN);
    e.frames = vec![
        EncFrame {
            duration: 100,
            cels: vec![
                cel(0, CelKind::Raw, 4, 4, bg.clone()),
                cel(2, CelKind::Compressed, 4, 4, solid(4, 4, RED)),
                {
                    let mut c = cel(3, CelKind::Raw, 2, 2, solid(2, 2, BLUE));
                    c.x = 1;
                    c.y = 1;
                    c.opacity = 128;
                    c
                },
                cel(4, CelKind::Raw, 4, 4, solid(4, 4, BLUE)),
            ],
        },
        EncFrame {
            duration: 50,
            cels: vec![linked(0, 0), cel(4, CelKind::Raw, 4, 4, solid(4, 4, BLUE))],
        },
        EncFrame {
            duration: 83,
            // Same pixels as frame 0 but a separate, non-linked cel: must share a CelId.
            cels: vec![
                cel(0, CelKind::Compressed, 4, 4, bg),
                cel(2, CelKind::Raw, 4, 4, solid(4, 4, GREEN)),
            ],
        },
    ];
    e.tags = vec![
        ("idle".into(), 0, 1, 0, 0),
        ("bounce".into(), 0, 2, 2, 0),
        ("rev".into(), 1, 2, 1, 1),
    ];
    e
}

pub fn doc() -> Document {
    Document::new(ProjectSettings::default())
}

pub fn opts() -> ImportOptions {
    ImportOptions {
        source_path: "assets/hero.aseprite".into(),
        target: ImportTarget::NewSkeleton {
            name: "hero".into(),
        },
        clip_name: None,
        origin: ImportOrigin::TopLeft,
    }
}

fn no_errors(doc: &Document) {
    let errs: Vec<_> = check_document(doc)
        .into_iter()
        .filter(|p| p.severity == Severity::Error)
        .collect();
    assert!(errs.is_empty(), "{errs:?}");
}

fn names(sk: &Skeleton, nodes: &[LayerNode]) -> Vec<String> {
    nodes
        .iter()
        .map(|n| match n {
            LayerNode::Layer(s) => sk.slots[s].name.clone(),
            LayerNode::Group(g) => format!("[{}]", sk.layer_groups[g].name),
        })
        .collect()
}

#[test]
fn maps_layers_groups_cels_and_clips() {
    let mut d = doc();
    let out = import_aseprite(&d, &sample().encode(), &opts(), &mut IdGen::seeded(1)).unwrap();
    out.apply(&mut d).unwrap();
    no_errors(&d);
    let sid = out.report.skeleton.unwrap();
    let sk = &d.skeletons[&sid];

    assert_eq!(names(sk, &sk.layers), ["bg", "[chars]", "top"]);
    let g = *sk.layer_groups.keys().next().unwrap();
    assert_eq!(names(sk, &sk.layer_groups[&g].children), ["body", "eyes"]);
    // Hidden, 50% opaque, multiply "top".
    let top = out
        .report
        .slots
        .iter()
        .find(|(p, _)| p == &["top"])
        .unwrap()
        .1;
    assert_eq!(sk.slots[&top].color[3], 128.0 / 255.0);
    assert_eq!(sk.slots[&top].blend_mode, BlendMode::Multiply);
    assert_eq!(out.report.hidden_layers, vec![vec!["top".to_string()]]);
    // Every slot is on the root bone and shows its sequence.
    assert!(sk.slots.values().all(|s| s.bone == sk.root_bone));
    assert!(sk.slots.values().all(|s| s.default_attachment.is_some()));

    let slot = |name: &str| {
        out.report
            .slots
            .iter()
            .find(|(p, _)| p.last().unwrap() == name)
            .unwrap()
            .1
    };
    let seq = |name: &str| -> &std::collections::BTreeMap<CelId, Cel> {
        let s = slot(name);
        let a = sk.slots[&s].default_attachment.unwrap();
        match &sk.skins[&sk.default_skin].attachments[&(s, a)] {
            Attachment::Sequence { cels, import, .. } => {
                let i = import.as_ref().unwrap();
                assert_eq!(i.layer_path.last().unwrap(), name);
                cels
            }
            _ => panic!(),
        }
    };
    // bg: frames 0, 1 (linked) and 2 (identical pixels) are one cel.
    assert_eq!(seq("bg").len(), 1);
    // body: red and green; eyes: one cel with an offset and baked opacity; top: one.
    assert_eq!(seq("body").len(), 2);
    assert_eq!(seq("eyes").len(), 1);
    assert_eq!(seq("eyes").values().next().unwrap().offset.x, 1.0);
    assert_eq!(seq("top").len(), 1);
    assert_eq!(out.files.len(), 1 + 2 + 1 + 1);
    // Eyes PNG has alpha 128 baked in.
    let eyes_cel = seq("eyes").values().next().unwrap().clone();
    let CelSource::Asset { asset, frame, .. } = eyes_cel.source else {
        panic!()
    };
    assert_eq!(frame, Some(0));
    let path = &d.assets[&asset].path;
    assert!(path.starts_with("assets/images/eyes-"), "{path}");
    let f = out.files.iter().find(|f| &f.path == path).unwrap();
    let img = decode_png(&f.bytes).unwrap();
    assert_eq!((img.width, img.height), (2, 2));
    assert_eq!(&img.pixels[..4], &[0, 0, 255, 128]);

    // Clips.
    let clip = |name: &str| {
        let id = out.report.clips.iter().find(|(n, _)| n == name).unwrap().1;
        &d.clips[&id]
    };
    assert_eq!(out.report.clips.len(), 3);
    let tgt = |name: &str| {
        let s = slot(name);
        TrackTarget::Cel(s, sk.slots[&s].default_attachment.unwrap())
    };
    let keys =
        |clip: &petunia_core::clip::AnimationClip, layer: &str| match &clip.tracks[&tgt(layer)] {
            Track::Cel(k) => k.clone(),
            _ => panic!(),
        };
    let idle = clip("idle");
    assert_eq!(idle.duration, Ticks(900));
    assert!(idle.looping);
    let bg = keys(idle, "bg");
    assert_eq!(bg.iter().map(|k| k.time.0).collect::<Vec<_>>(), [0, 600]);
    assert_eq!(bg[0].value, bg[1].value);
    assert!(bg[0].value.is_some());
    // body: red at frame 0, empty at frame 1.
    let body = keys(idle, "body");
    assert!(body[0].value.is_some() && body[1].value.is_none());
    assert!(
        body.iter()
            .all(|k| k.interp == petunia_core::clip::Interp::Stepped)
    );
    // Ping-pong bakes 0,1,2,1 with exact variable durations (100, 50, 83, 50 ms).
    let bounce = clip("bounce");
    let k = keys(bounce, "bg");
    assert_eq!(
        k.iter().map(|k| k.time.0).collect::<Vec<_>>(),
        [0, 600, 900, 1398]
    );
    assert_eq!(bounce.duration, Ticks(1698));
    // Reverse: frames 2, 1.
    let rev = clip("rev");
    assert_eq!(rev.duration, Ticks(798));
    assert!(!rev.looping);
    let k = keys(rev, "body");
    assert_eq!(k.iter().map(|k| k.time.0).collect::<Vec<_>>(), [0, 498]);
    assert!(k[0].value.is_some() && k[1].value.is_none());
    // Layer without cels in a clip still keys "empty".
    assert!(keys(idle, "eyes")[1].value.is_none());
}

#[test]
fn no_tags_gives_one_clip_over_all_frames() {
    let mut e = sample();
    e.tags.clear();
    let mut d = doc();
    let out = import_aseprite(&d, &e.encode(), &opts(), &mut IdGen::seeded(1)).unwrap();
    out.apply(&mut d).unwrap();
    assert_eq!(d.clips.len(), 1);
    let c = d.clips.values().next().unwrap();
    assert_eq!(c.name, "hero");
    assert_eq!(c.duration, Ticks((100 + 50 + 83) * 6));
}

#[test]
fn deterministic_and_undoable() {
    let bytes = sample().encode();
    let d = doc();
    let a = import_aseprite(&d, &bytes, &opts(), &mut IdGen::seeded(7)).unwrap();
    let b = import_aseprite(&d, &bytes, &opts(), &mut IdGen::seeded(7)).unwrap();
    assert_eq!(a.command, b.command);
    assert_eq!(a.files, b.files);
    assert_eq!(a.report, b.report);

    let mut d2 = d.clone();
    let applied = d2.apply(a.command.clone()).unwrap();
    assert_ne!(d2, d);
    d2.apply(applied.inverse).unwrap();
    assert_eq!(d2, d);
    // One transaction.
    assert!(matches!(a.command, Command::Transaction { .. }));
}

#[test]
fn import_into_existing_skeleton_on_chosen_bone() {
    let mut d = doc();
    let base = import_aseprite(&d, &sample().encode(), &opts(), &mut IdGen::seeded(1)).unwrap();
    base.apply(&mut d).unwrap();
    let sid = base.report.skeleton.unwrap();
    let bone: BoneId = IdGen::seeded(99).mint();
    d.apply(Command::AddBone {
        skeleton: sid,
        id: bone,
        bone: Bone::new_2d(
            "arm",
            Some(d.skeletons[&sid].root_bone),
            petunia_core::math::Transform2D::IDENTITY,
            4.0,
        ),
    })
    .unwrap();
    let mut e = Enc::new(2, 2);
    e.layers = vec![layer("hat", 0)];
    e.frames = vec![EncFrame {
        duration: 100,
        cels: vec![cel(0, CelKind::Raw, 2, 2, solid(2, 2, RED))],
    }];
    let o = ImportOptions {
        source_path: "assets/hat.aseprite".into(),
        target: ImportTarget::Existing {
            skeleton: sid,
            bone: Some(bone),
        },
        clip_name: Some("hat".into()),
        origin: ImportOrigin::TopLeft,
    };
    let out = import_aseprite(&d, &e.encode(), &o, &mut IdGen::seeded(2)).unwrap();
    out.apply(&mut d).unwrap();
    no_errors(&d);
    let hat = out.report.slots[0].1;
    assert_eq!(d.skeletons[&sid].slots[&hat].bone, bone);
    // Importing the same file again is refused; use reimport.
    assert!(matches!(
        import_aseprite(&d, &e.encode(), &o, &mut IdGen::seeded(3)),
        Err(ImportError::AlreadyImported(_))
    ));
}

#[test]
fn indexed_grayscale_and_palettes() {
    // Indexed with new palette: index 0 transparent, 1 red, 2 half-alpha green, 7 unset (opaque black).
    let mut e = Enc::new(2, 2);
    e.depth = 8;
    e.transparent_index = 0;
    e.palette = Some(vec![[9, 9, 9, 255], [255, 0, 0, 255], [0, 255, 0, 128]]);
    e.layers = vec![layer("a", 0)];
    e.frames = vec![EncFrame {
        duration: 100,
        cels: vec![cel(0, CelKind::Compressed, 2, 2, vec![0, 1, 2, 7])],
    }];
    let f = parse_aseprite(&e.encode()).unwrap();
    assert_eq!(f.color_mode, ColorMode::Indexed);
    let px = &f.frames[0].cels[&0].rgba;
    assert_eq!(
        px.as_slice(),
        &[0, 0, 0, 0, 255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 0, 255]
    );

    // Old palette chunk (0x0004).
    let mut e2 = e.clone();
    e2.palette = None;
    e2.old_palette = Some(vec![[1, 2, 3], [10, 20, 30], [40, 50, 60]]);
    let f = parse_aseprite(&e2.encode()).unwrap();
    assert_eq!(&f.frames[0].cels[&0].rgba[4..8], &[10, 20, 30, 255]);

    // Grayscale.
    let mut g = Enc::new(2, 1);
    g.depth = 16;
    g.layers = vec![layer("a", 0)];
    g.frames = vec![EncFrame {
        duration: 100,
        cels: vec![cel(0, CelKind::Raw, 2, 1, vec![10, 255, 200, 64])],
    }];
    let f = parse_aseprite(&g.encode()).unwrap();
    assert_eq!(
        f.frames[0].cels[&0].rgba.as_slice(),
        &[10, 10, 10, 255, 200, 200, 200, 64]
    );
}

#[test]
fn tilemap_layers_are_skipped_with_a_warning() {
    let mut e = sample();
    e.layers.insert(
        1,
        EncLayer {
            kind: 2,
            ..layer("tiles", 0)
        },
    );
    // Shift every cel layer index above the inserted layer.
    for f in &mut e.frames {
        for c in &mut f.cels {
            if c.layer >= 1 {
                c.layer += 1;
            }
        }
    }
    let mut d = doc();
    let out = import_aseprite(&d, &e.encode(), &opts(), &mut IdGen::seeded(1)).unwrap();
    out.apply(&mut d).unwrap();
    assert!(out.report.warnings.iter().any(|w| w.contains("tiles")));
    assert_eq!(out.report.slots.len(), 4);
    no_errors(&d);
}

#[test]
fn duplicate_names_are_made_unique_and_bad_files_error() {
    let mut e = Enc::new(1, 1);
    e.layers = vec![layer("x", 0), layer("x", 0)];
    e.frames = vec![EncFrame {
        duration: 10,
        cels: vec![
            cel(0, CelKind::Raw, 1, 1, solid(1, 1, RED)),
            cel(1, CelKind::Raw, 1, 1, solid(1, 1, BLUE)),
        ],
    }];
    let out = import_aseprite(&doc(), &e.encode(), &opts(), &mut IdGen::seeded(1)).unwrap();
    let paths: Vec<_> = out.report.slots.iter().map(|s| s.0.join("/")).collect();
    assert_eq!(paths, ["x", "x (2)"]);

    assert!(parse_aseprite(b"nope").is_err());
    let bytes = sample().encode();
    for cut in [10, 100, 200, bytes.len() - 3] {
        let _ = parse_aseprite(&bytes[..cut]); // must not panic
    }
}

#[test]
fn png_import_makes_one_sprite_slot() {
    let png = encode_png(4, 2, &solid(4, 2, RED));
    let mut d = doc();
    let o = ImportOptions {
        source_path: "assets/hat.png".into(),
        target: ImportTarget::NewSkeleton { name: "p".into() },
        clip_name: None,
        origin: ImportOrigin::Center,
    };
    let out = import_png(&d, &png, &o, &mut IdGen::seeded(1)).unwrap();
    out.apply(&mut d).unwrap();
    no_errors(&d);
    assert!(out.files.is_empty());
    let sk = d.skeletons.values().next().unwrap();
    assert_eq!(sk.slots.len(), 1);
    let a = sk.skins[&sk.default_skin]
        .attachments
        .values()
        .next()
        .unwrap();
    let Attachment::Sprite { pivot, import, .. } = a else {
        panic!()
    };
    assert_eq!((pivot.x, pivot.y), (2.0, 1.0));
    assert_eq!(import.as_ref().unwrap().layer_path, ["hat"]);
}

/// Local position (bone space, y up) of canvas pixel `(x, y)` of the first layer's first cel.
fn pixel_local(d: &Document, out: &ImportOutput, x: f32, y: f32) -> (f32, f32) {
    let sk = &d.skeletons[&out.report.skeleton.unwrap()];
    let slot = out.report.slots[0].1;
    let att = sk.slots[&slot].default_attachment.unwrap();
    match sk.attachment(sk.default_skin, slot, att).unwrap() {
        Attachment::Sequence {
            local_transform, ..
        } => (x + local_transform.x, -y + local_transform.y),
        _ => panic!("not a sequence"),
    }
}

fn import_with(origin: ImportOrigin, w: u32, h: u32) -> (Document, ImportOutput) {
    let mut e = Enc::new(w as u16, h as u16);
    e.layers = vec![layer("body", 0)];
    e.frames = vec![EncFrame {
        duration: 100,
        cels: vec![cel(0, CelKind::Raw, 1, 1, solid(1, 1, RED))],
    }];
    let mut d = doc();
    let o = ImportOptions { origin, ..opts() };
    let out = import_aseprite(&d, &e.encode(), &o, &mut IdGen::seeded(1)).unwrap();
    out.apply(&mut d).unwrap();
    (d, out)
}

#[test]
fn origin_puts_the_chosen_canvas_point_on_the_bone() {
    // Odd sizes: floor keeps the shift on the pixel grid.
    for (origin, point) in [
        (ImportOrigin::BottomCenter, (5.0, 7.0)),
        (ImportOrigin::Center, (5.0, 3.0)),
        (ImportOrigin::TopLeft, (0.0, 0.0)),
    ] {
        let (d, out) = import_with(origin, 11, 7);
        assert_eq!(
            pixel_local(&d, &out, point.0, point.1),
            (0.0, 0.0),
            "{origin:?}"
        );
    }
    // Feet: the bottom-left pixel row sits just above the origin, left of it.
    let (d, out) = import_with(ImportOrigin::BottomCenter, 10, 8);
    assert_eq!(pixel_local(&d, &out, 0.0, 7.0), (-5.0, 1.0));
    assert_eq!(ImportOrigin::default(), ImportOrigin::BottomCenter);
}

#[test]
fn png_pivot_follows_origin() {
    let png = encode_png(4, 2, &solid(4, 2, RED));
    for (origin, want) in [
        (ImportOrigin::TopLeft, (0.0, 0.0)),
        (ImportOrigin::Center, (2.0, 1.0)),
        (ImportOrigin::BottomCenter, (2.0, 2.0)),
    ] {
        let mut d = doc();
        let o = ImportOptions {
            source_path: "assets/p.png".into(),
            target: ImportTarget::NewSkeleton { name: "p".into() },
            clip_name: None,
            origin,
        };
        let out = import_png(&d, &png, &o, &mut IdGen::seeded(1)).unwrap();
        out.apply(&mut d).unwrap();
        let sk = d.skeletons.values().next().unwrap();
        let pivot = sk.skins[&sk.default_skin]
            .attachments
            .values()
            .find_map(|a| match a {
                Attachment::Sprite { pivot, .. } => Some((pivot.x, pivot.y)),
                _ => None,
            })
            .unwrap();
        assert_eq!(pivot, want, "{origin:?}");
    }
}
