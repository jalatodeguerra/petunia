mod common;

use std::collections::BTreeMap;

use common::psd::*;
use petunia_core::doc::{Document, ProjectSettings, Severity, check_document};
use petunia_core::id::*;
use petunia_core::skeleton::*;
use petunia_import::*;

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];
const SRC: &str = "assets/hero.psd";

/// bg, group "chars" { body, arm (clipped, 50%, multiply, unicode name) }, ghost (hidden, add),
/// fx (dissolve: unsupported).
fn base() -> PsdEnc {
    let mut e = PsdEnc::new(8, 8);
    let mut bg = pixel("bg", 0, 0, 8, 8, GREEN);
    bg.comp = Comp::Raw;
    let body = pixel("body", 2, 1, 3, 2, RED);
    let mut arm = pixel("\u{8155} arm", -1, 3, 2, 2, BLUE);
    arm.unicode = true;
    arm.opacity = 128;
    arm.blend = *b"mul ";
    arm.clip = true;
    arm.comp = Comp::Zip;
    let mut ghost = pixel("ghost", 0, 0, 1, 1, WHITE);
    ghost.visible = false;
    ghost.blend = *b"lddg";
    let mut fx = pixel("fx", 0, 0, 1, 1, WHITE);
    fx.blend = *b"diss";
    fx.mask_channel = true;
    e.recs = vec![bg, group_begin(), body, arm, group_end("chars"), ghost, fx];
    e
}

fn opts() -> ImportOptions {
    ImportOptions {
        source_path: SRC.into(),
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

struct Project {
    doc: Document,
    store: BTreeMap<String, Vec<u8>>,
    ids: IdGen,
    report: ImportReport,
}

fn setup(e: &PsdEnc) -> Project {
    let mut doc = Document::new(ProjectSettings::default());
    let mut ids = IdGen::seeded(5);
    let out = import_psd(&doc, &e.encode(), &opts(), &mut ids).unwrap();
    out.apply(&mut doc).unwrap();
    let store = out
        .files
        .iter()
        .map(|f| (f.path.clone(), f.bytes.clone()))
        .collect();
    Project {
        doc,
        store,
        ids,
        report: out.report,
    }
}

impl Project {
    fn reimport(&mut self, e: &PsdEnc) -> ImportOutput {
        reimport_psd(
            &self.doc,
            &e.encode(),
            SRC,
            None,
            ImportOrigin::TopLeft,
            &mut self.ids,
            &self.store,
        )
        .unwrap()
    }
    fn commit(&mut self, out: &ImportOutput) {
        out.apply(&mut self.doc).unwrap();
        for f in &out.files {
            self.store.insert(f.path.clone(), f.bytes.clone());
        }
    }
    fn slot(&self, name: &str) -> SlotId {
        self.report
            .slots
            .iter()
            .find(|(p, _)| p.last().unwrap() == name)
            .unwrap_or_else(|| panic!("no slot {name}"))
            .1
    }
    fn sk(&self) -> &Skeleton {
        self.doc.skeletons.values().next().unwrap()
    }
}

fn path(p: &[&str]) -> Vec<String> {
    p.iter().map(|s| s.to_string()).collect()
}

#[test]
fn parses_layers_groups_and_compression() {
    let f = parse_psd(&base().encode()).unwrap();
    assert_eq!((f.width, f.height), (8, 8));
    let names: Vec<_> = f
        .layers
        .iter()
        .map(|l| (l.name.as_str(), l.depth, l.kind))
        .collect();
    assert_eq!(
        names,
        vec![
            ("bg", 0, PsdLayerKind::Pixel),
            ("chars", 0, PsdLayerKind::Group),
            ("body", 1, PsdLayerKind::Pixel),
            ("\u{8155} arm", 1, PsdLayerKind::Pixel),
            ("ghost", 0, PsdLayerKind::Pixel),
            ("fx", 0, PsdLayerKind::Pixel),
        ]
    );
    // Raw, RLE and ZIP all decode to the same straight RGBA.
    let bg = &f.layers[0];
    assert_eq!(bg.rgba.as_ref().unwrap().len(), 8 * 8 * 4);
    assert_eq!(&bg.rgba.as_ref().unwrap()[..4], &GREEN);
    let body = &f.layers[2];
    assert_eq!((body.x, body.y, body.width, body.height), (2, 1, 3, 2));
    assert!(body.rgba.as_ref().unwrap().chunks(4).all(|p| p == RED));
    let arm = &f.layers[3];
    assert_eq!((arm.x, arm.y), (-1, 3));
    assert!(arm.rgba.as_ref().unwrap().chunks(4).all(|p| p == BLUE));
    assert_eq!(arm.opacity, 128);
    assert_eq!(arm.blend_key, "mul ");
    assert!(arm.clipping && !body.clipping);
    assert!(!f.layers[4].visible && f.layers[0].visible);
    assert_eq!(f.layers[4].blend_key, "lddg");
    assert!(f.warnings.iter().any(|w| w.contains("mask")));
}

#[test]
fn rle_with_repeats_and_literals_round_trips() {
    let mut e = PsdEnc::new(9, 3);
    let mut l = pixel("mix", 0, 0, 9, 3, [0; 4]);
    for (i, p) in l.rgba.chunks_mut(4).enumerate() {
        let v = if i % 9 < 4 { 7 } else { (i * 37 % 251) as u8 };
        p.copy_from_slice(&[v, v ^ 1, v ^ 2, 255 - (i as u8)]);
    }
    let want = l.rgba.clone();
    e.recs = vec![l];
    let f = parse_psd(&e.encode()).unwrap();
    assert_eq!(f.layers[0].rgba.as_ref().unwrap().as_ref(), &want);
}

#[test]
fn grayscale_is_expanded() {
    let mut e = PsdEnc::new(2, 2);
    e.mode = 1;
    e.recs = vec![pixel("g", 0, 0, 2, 2, [90, 90, 90, 200])];
    let f = parse_psd(&e.encode()).unwrap();
    assert_eq!(f.color_mode, PsdColorMode::Grayscale);
    assert_eq!(&f.layers[0].rgba.as_ref().unwrap()[..4], &[90, 90, 90, 200]);
}

#[test]
fn flat_file_imports_its_merged_image() {
    let e = PsdEnc::new(3, 2);
    let f = parse_psd(&e.encode_flat([10, 20, 30])).unwrap();
    assert_eq!(f.layers.len(), 1);
    assert_eq!(&f.layers[0].rgba.as_ref().unwrap()[..4], &[10, 20, 30, 255]);
    assert!(!f.warnings.is_empty());
}

#[test]
fn rejects_unsupported_files() {
    let mut e = base();
    e.depth = 16;
    let err = parse_psd(&e.encode()).unwrap_err();
    assert!(
        matches!(err, PsdError::Unsupported(ref s) if s.contains("16-bit")),
        "{err}"
    );
    let mut e = base();
    e.depth = 32;
    assert!(matches!(
        parse_psd(&e.encode()),
        Err(PsdError::Unsupported(_))
    ));
    let mut e = base();
    e.mode = 4;
    let err = parse_psd(&e.encode()).unwrap_err();
    assert!(err.to_string().contains("CMYK"), "{err}");
    let mut e = base();
    e.version = 2;
    assert!(matches!(
        parse_psd(&e.encode()),
        Err(PsdError::Unsupported(_))
    ));
    assert!(matches!(parse_psd(b"nope"), Err(PsdError::Malformed(_))));
    let bytes = base().encode();
    assert!(parse_psd(&bytes[..bytes.len() / 2]).is_err());
    // Through the import API.
    let doc = Document::new(ProjectSettings::default());
    let mut e = base();
    e.mode = 4;
    let err = import_psd(&doc, &e.encode(), &opts(), &mut IdGen::seeded(1)).unwrap_err();
    assert!(matches!(err, ImportError::Psd(_)));
}

#[test]
fn import_maps_tree_opacity_blend_hidden_and_clipping() {
    let p = setup(&base());
    no_errors(&p.doc);
    let sk = p.sk();
    let r = &p.report;
    assert_eq!(r.slots.len(), 5);
    assert_eq!(r.slots[0].0, path(&["bg"]));
    assert_eq!(r.slots[2].0, path(&["chars", "\u{8155} arm"]));
    // Tree: bg, chars { body, arm }, ghost, fx; back to front.
    assert_eq!(sk.layers.len(), 4);
    assert_eq!(sk.layer_groups.len(), 1);
    let grp = sk.layer_groups.values().next().unwrap();
    assert_eq!(grp.name, "chars");
    assert_eq!(grp.children.len(), 2);
    assert!(matches!(sk.layers[1], LayerNode::Group(_)));
    // Opacity, blend.
    let arm = &sk.slots[&p.slot("\u{8155} arm")];
    assert!((arm.color[3] - 128.0 / 255.0).abs() < 1e-6);
    assert_eq!(arm.blend_mode, BlendMode::Multiply);
    assert_eq!(sk.slots[&p.slot("ghost")].blend_mode, BlendMode::Additive);
    assert_eq!(sk.slots[&p.slot("fx")].blend_mode, BlendMode::Normal);
    assert_eq!(sk.slots[&p.slot("body")].blend_mode, BlendMode::Normal);
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("fx") && w.contains("diss")),
        "{:?}",
        r.warnings
    );
    // Hidden and clipping are reported.
    assert_eq!(r.hidden_layers, vec![path(&["ghost"])]);
    assert_eq!(r.clipped_layers, vec![path(&["chars", "\u{8155} arm"])]);
    // One clip with one frame.
    assert_eq!(r.clips.len(), 1);
    assert_eq!(r.clips[0].0, "hero");
}

#[test]
fn import_writes_pixels_like_aseprite_does() {
    let mut doc = Document::new(ProjectSettings::default());
    let mut ids = IdGen::seeded(9);
    let out = import_psd(&doc, &base().encode(), &opts(), &mut ids).unwrap();
    out.apply(&mut doc).unwrap();
    assert_eq!(out.files.len(), 5);
    for f in &out.files {
        assert!(f.path.starts_with("assets/images/") && f.path.ends_with(".png"));
        assert!(doc.assets.values().any(|a| a.path == f.path));
    }
    let sk = doc.skeletons.values().next().unwrap();
    let body = out
        .report
        .slots
        .iter()
        .find(|(p, _)| p.last().unwrap() == "body")
        .unwrap()
        .1;
    let att = sk.slots[&body].default_attachment.unwrap();
    let Attachment::Sequence {
        cels,
        import: Some(src),
        local_transform,
    } = &sk.skins[&sk.default_skin].attachments[&(body, att)]
    else {
        panic!()
    };
    assert_eq!(src.layer_path, path(&["chars", "body"]));
    assert_eq!(src.file, out.report.source_asset.unwrap());
    assert_eq!(cels.len(), 1);
    let cel = cels.values().next().unwrap();
    assert_eq!((cel.offset.x, cel.offset.y), (2.0, 1.0));
    let CelSource::Asset { asset, .. } = &cel.source else {
        panic!()
    };
    let file = out
        .files
        .iter()
        .find(|f| f.path == doc.assets[asset].path)
        .unwrap();
    let img = decode_png(&file.bytes).unwrap();
    assert_eq!((img.width, img.height), (3, 2));
    assert!(img.pixels.chunks(4).all(|p| p == RED));
    assert_eq!(
        *local_transform,
        origin_transform(ImportOrigin::TopLeft, 8, 8)
    );
    // Importing again is refused.
    let err = import_psd(&doc, &base().encode(), &opts(), &mut ids).unwrap_err();
    assert!(matches!(err, ImportError::AlreadyImported(_)));
}

#[test]
fn nested_groups_and_duplicate_names() {
    let mut e = PsdEnc::new(4, 4);
    e.recs = vec![
        group_begin(),
        group_begin(),
        pixel("a", 0, 0, 1, 1, RED),
        group_end("inner"),
        pixel("a", 0, 0, 1, 1, RED),
        pixel("a", 0, 0, 1, 1, BLUE),
        group_end("outer"),
    ];
    let p = setup(&e);
    no_errors(&p.doc);
    let paths: Vec<_> = p.report.slots.iter().map(|s| s.0.clone()).collect();
    assert_eq!(
        paths,
        vec![
            path(&["outer", "inner", "a"]),
            path(&["outer", "a"]),
            path(&["outer", "a (2)"]),
        ]
    );
    assert_eq!(p.sk().layer_groups.len(), 2);
}

#[test]
fn reimport_unchanged_is_a_noop() {
    let e = base();
    let mut p = setup(&e);
    let out = p.reimport(&e);
    assert!(out.is_noop(), "{:?}", out.command);
    assert!(out.report.changed_assets.is_empty());
    assert_eq!(out.report.clipped_layers.len(), 1);
}

#[test]
fn reimport_keeps_ids_and_rewrites_only_changed_pixels() {
    let e = base();
    let mut p = setup(&e);
    let before = p.doc.clone();
    let slots = p.report.slots.clone();
    let mut e2 = e.clone();
    // body: red -> white, same size and place.
    e2.recs[2] = pixel("body", 2, 1, 3, 2, WHITE);
    let out = p.reimport(&e2);
    assert_eq!(out.files.len(), 1);
    assert_eq!(out.report.changed_assets.len(), 1);
    assert!(out.report.added_layers.is_empty());
    assert!(out.report.missing_layers.is_empty());
    assert_eq!(out.report.slots, slots);
    let img = decode_png(&out.files[0].bytes).unwrap();
    assert!(img.pixels.chunks(4).all(|p| p == WHITE));
    p.commit(&out);
    assert_eq!(p.doc, before);
    assert!(p.reimport(&e2).is_noop());
}

#[test]
fn reimport_adds_moves_and_reports_missing_layers() {
    let e = base();
    let mut p = setup(&e);
    let body = p.slot("body");
    let bg = p.slot("bg");
    let mut e2 = e.clone();
    // Move body, drop ghost, add "new" inside the group, above arm.
    e2.recs[2] = pixel("body", 4, 4, 3, 2, RED);
    e2.recs.remove(5);
    e2.recs.insert(4, pixel("new", 0, 0, 2, 2, BLUE));
    let out = p.reimport(&e2);
    assert_eq!(out.report.added_layers, vec![path(&["chars", "new"])]);
    assert_eq!(out.report.missing_layers, vec![path(&["ghost"])]);
    p.commit(&out);
    no_errors(&p.doc);
    let sk = p.sk();
    assert!(sk.slots.contains_key(&body) && sk.slots.contains_key(&bg));
    assert!(sk.slots.contains_key(&p.slot("ghost")), "kept, not deleted");
    let grp = sk.layer_groups.values().next().unwrap();
    assert_eq!(grp.children.len(), 3);
    // The new layer is placed after arm in the group.
    let LayerNode::Layer(last) = grp.children[2] else {
        panic!()
    };
    assert_eq!(sk.slots[&last].name, "new");
    // body's cel only moved.
    let att = sk.slots[&body].default_attachment.unwrap();
    let Attachment::Sequence { cels, .. } = &sk.skins[&sk.default_skin].attachments[&(body, att)]
    else {
        panic!()
    };
    let c = cels.values().next().unwrap();
    assert_eq!((c.offset.x, c.offset.y), (4.0, 4.0));
    assert!(out.files.is_empty() || out.files.iter().all(|f| f.path.contains("new")));
}

#[test]
fn reimport_before_import_fails() {
    let doc = Document::new(ProjectSettings::default());
    let err = reimport_psd(
        &doc,
        &base().encode(),
        SRC,
        None,
        ImportOrigin::TopLeft,
        &mut IdGen::seeded(1),
        &BTreeMap::<String, Vec<u8>>::new(),
    )
    .unwrap_err();
    assert!(matches!(err, ImportError::NotImported(_)));
}

#[test]
fn clipped_layer_gets_the_clip_flag() {
    let p = setup(&base());
    no_errors(&p.doc);
    let sk = p.sk();
    assert!(sk.slots[&p.slot("\u{8155} arm")].clip_to_below);
    assert!(!sk.slots[&p.slot("body")].clip_to_below);
    assert!(!sk.slots[&p.slot("bg")].clip_to_below);
    assert_eq!(
        p.report.clipped_layers,
        vec![path(&["chars", "\u{8155} arm"])]
    );
    assert!(
        !p.report
            .warnings
            .iter()
            .any(|w| w.contains("clipped to the layer below")),
        "{:?}",
        p.report.warnings
    );
}

#[test]
fn clipping_layer_without_a_base_is_not_set_and_warns() {
    // Bottom of group "g" clips, and a top-level layer clips above a group (a group breaks
    // the chain). Neither has a base.
    let mut e = PsdEnc::new(4, 4);
    let mut low = pixel("low", 0, 0, 2, 2, RED);
    low.clip = true;
    let top = pixel("top", 0, 0, 2, 2, BLUE);
    let mut over = pixel("over", 0, 0, 2, 2, GREEN);
    over.clip = true;
    e.recs = vec![group_begin(), low, top, group_end("g"), over];
    let p = setup(&e);
    no_errors(&p.doc);
    let sk = p.sk();
    assert!(!sk.slots[&p.slot("low")].clip_to_below);
    assert!(!sk.slots[&p.slot("over")].clip_to_below);
    assert!(!sk.slots[&p.slot("top")].clip_to_below);
    assert_eq!(
        p.report.clipped_layers,
        vec![path(&["g", "low"]), path(&["over"])]
    );
    let warned: Vec<_> = p
        .report
        .warnings
        .iter()
        .filter(|w| w.contains("clipped to the layer below"))
        .collect();
    assert_eq!(warned.len(), 2, "{:?}", p.report.warnings);
    assert!(warned.iter().any(|w| w.contains("g/low")));
    assert!(warned.iter().any(|w| w.contains("over")));
}

#[test]
fn reimport_sets_the_clip_flag_on_new_layers_only() {
    let e = base();
    let mut p = setup(&e);
    let arm = p.slot("\u{8155} arm");
    let body = p.slot("body");
    let mut e2 = e.clone();
    // New clipping layer above arm, inside the group: its base is body (arm clips too).
    let mut new = pixel("new", 0, 0, 2, 2, BLUE);
    new.clip = true;
    e2.recs.insert(4, new);
    let out = p.reimport(&e2);
    assert!(
        !out.report
            .warnings
            .iter()
            .any(|w| w.contains("clipped to the layer below")),
        "{:?}",
        out.report.warnings
    );
    p.commit(&out);
    no_errors(&p.doc);
    let sk = p.sk();
    let new_slot = out
        .report
        .slots
        .iter()
        .find(|(p, _)| p.last().unwrap() == "new")
        .unwrap()
        .1;
    assert!(sk.slots[&new_slot].clip_to_below);
    assert!(sk.slots[&arm].clip_to_below);
    assert!(!sk.slots[&body].clip_to_below);
    // Reimporting the same file again changes nothing.
    assert!(p.reimport(&e2).is_noop());
}

/// Raw bytes of a PSD that declares `layers` layers of `side` x `side` pixels, each with four
/// ZIP channels whose data is a few junk bytes.
fn huge_layers_file(layers: usize, side: u32) -> Vec<u8> {
    let mut o = Vec::new();
    o.extend(b"8BPS");
    o.extend(1u16.to_be_bytes());
    o.extend([0u8; 6]);
    o.extend(4u16.to_be_bytes());
    o.extend(8u32.to_be_bytes());
    o.extend(8u32.to_be_bytes());
    o.extend(8u16.to_be_bytes());
    o.extend(3u16.to_be_bytes());
    o.extend(0u32.to_be_bytes());
    o.extend(0u32.to_be_bytes());
    let chan = [0u8, 2, 0x78, 0x9c]; // compression 2, then a zlib header
    let mut recs = Vec::new();
    let mut data = Vec::new();
    for _ in 0..layers {
        for v in [0u32, 0, side, side] {
            recs.extend(v.to_be_bytes());
        }
        recs.extend(4u16.to_be_bytes());
        for id in [-1i16, 0, 1, 2] {
            recs.extend(id.to_be_bytes());
            recs.extend((chan.len() as u32).to_be_bytes());
            data.extend(chan);
        }
        recs.extend(b"8BIMnorm");
        recs.extend([255, 0, 0, 0]);
        let extra = [0u8; 12]; // no mask, no ranges, empty name (padded)
        recs.extend((extra.len() as u32).to_be_bytes());
        recs.extend(extra);
    }
    let mut info = Vec::new();
    info.extend((layers as i16).to_be_bytes());
    info.extend(recs);
    info.extend(data);
    if info.len() % 2 == 1 {
        info.push(0);
    }
    let mut section = Vec::new();
    section.extend((info.len() as u32).to_be_bytes());
    section.extend(info);
    section.extend(0u32.to_be_bytes());
    o.extend((section.len() as u32).to_be_bytes());
    o.extend(section);
    o.extend(0u16.to_be_bytes());
    o.extend(vec![0u8; 8 * 8 * 4]);
    o
}

#[test]
fn total_pixel_budget_is_checked_before_decoding() {
    // 40 layers of 4096x4096 on an 8x8 canvas: 2.5 GiB declared by a ~2 KB file.
    let bytes = huge_layers_file(40, 4096);
    assert!(bytes.len() < 8 * 1024);
    let err = parse_psd(&bytes).unwrap_err();
    assert!(
        matches!(err, PsdError::Malformed(ref s) if s.contains("allowed")),
        "{err}"
    );
    // A single such layer is over the canvas-relative budget too, and is rejected before its
    // (junk) channel data is looked at.
    let err = parse_psd(&huge_layers_file(1, 4096)).unwrap_err();
    assert!(
        matches!(err, PsdError::Malformed(ref s) if s.contains("allowed")),
        "{err}"
    );
}

#[test]
fn unknown_and_duplicate_channels_are_not_decoded() {
    let mut e = PsdEnc::new(2, 2);
    e.recs = vec![{
        let mut l = pixel("m", 0, 0, 2, 2, RED);
        l.mask_channel = true;
        l
    }];
    let f = parse_psd(&e.encode()).unwrap();
    assert!(
        f.layers[0]
            .rgba
            .as_ref()
            .unwrap()
            .chunks(4)
            .all(|p| p == RED)
    );
}

#[test]
fn deep_group_nesting_is_rejected_without_overflowing_the_stack() {
    let h = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let mut e = PsdEnc::new(4, 4);
            let n = 10_000;
            for _ in 0..n {
                e.recs.push(group_begin());
            }
            e.recs.push(pixel("leaf", 0, 0, 1, 1, RED));
            for i in 0..n {
                e.recs.push(group_end(&format!("g{i}")));
            }
            let bytes = e.encode();
            match parse_psd(&bytes) {
                Err(PsdError::Malformed(s)) => assert!(s.contains("nested"), "{s}"),
                other => panic!(
                    "expected a nesting error, got {:?}",
                    other.map(|f| f.layers.len())
                ),
            }
        })
        .unwrap();
    h.join().unwrap();
}

#[test]
fn merged_image_rejects_absurd_channel_counts() {
    let mut bytes = PsdEnc::new(3, 2).encode_flat([10, 20, 30]);
    bytes[12..14].copy_from_slice(&57u16.to_be_bytes());
    assert!(matches!(parse_psd(&bytes), Err(PsdError::Malformed(_))));
}

#[test]
fn reimport_unclips_a_layer_whose_base_is_separated_by_a_new_group() {
    let mut e = PsdEnc::new(8, 8);
    let body = pixel("body", 0, 0, 3, 3, RED);
    let mut arm = pixel("arm", 0, 0, 2, 2, BLUE);
    arm.clip = true;
    e.recs = vec![body, arm.clone()];
    let mut p = setup(&e);
    let arm_slot = p.slot("arm");
    assert!(p.sk().slots[&arm_slot].clip_to_below);

    let mut e2 = e.clone();
    e2.recs = vec![
        e.recs[0].clone(),
        group_begin(),
        pixel("leaf", 0, 0, 1, 1, GREEN),
        group_end("sub"),
        arm,
    ];
    let out = p.reimport(&e2);
    assert!(
        out.report
            .warnings
            .iter()
            .any(|w| w.contains("arm") && w.contains("clipping removed")),
        "{:?}",
        out.report.warnings
    );
    p.commit(&out);
    no_errors(&p.doc);
    assert!(!p.sk().slots[&arm_slot].clip_to_below);
    assert_eq!(p.sk().layer_groups.len(), 1);
    // Idempotent afterwards, apart from the flag warning.
    assert!(p.reimport(&e2).is_noop());
}

#[test]
fn reimport_warns_when_a_clip_flag_differs() {
    let mut e = PsdEnc::new(8, 8);
    let mut arm = pixel("arm", 0, 0, 2, 2, BLUE);
    arm.clip = true;
    e.recs = vec![pixel("body", 0, 0, 3, 3, RED), arm];
    let mut p = setup(&e);
    let mut e2 = e.clone();
    e2.recs[1].clip = false;
    let out = p.reimport(&e2);
    assert!(
        out.report
            .warnings
            .iter()
            .any(|w| w.contains("arm") && w.contains("no longer clips")),
        "{:?}",
        out.report.warnings
    );
}
