mod common;

use std::collections::BTreeMap;

use common::*;
use petunia_core::clip::{KeyValue, Keyframe, Track, TrackTarget};
use petunia_core::doc::{Command, Document, ProjectSettings, Severity, check_document};
use petunia_core::id::*;
use petunia_core::math::Transform2D;
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;
use petunia_import::*;

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];
const SRC: &str = "assets/hero.aseprite";

fn base() -> Enc {
    let mut e = Enc::new(4, 4);
    e.layers = vec![layer("bg", 0), group("chars", 0), layer("body", 1)];
    e.frames = vec![
        EncFrame {
            duration: 100,
            cels: vec![
                cel(0, CelKind::Raw, 4, 4, solid(4, 4, GREEN)),
                cel(2, CelKind::Raw, 4, 4, solid(4, 4, RED)),
            ],
        },
        EncFrame {
            duration: 100,
            cels: vec![linked(0, 0), cel(2, CelKind::Raw, 4, 4, solid(4, 4, BLUE))],
        },
        EncFrame {
            duration: 100,
            cels: vec![linked(0, 0)],
        },
    ];
    e.tags = vec![("walk".into(), 0, 2, 0, 0)];
    e
}

struct Project {
    doc: Document,
    store: BTreeMap<String, Vec<u8>>,
    ids: IdGen,
    report: ImportReport,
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

fn setup(e: &Enc) -> Project {
    let mut doc = Document::new(ProjectSettings::default());
    let mut ids = IdGen::seeded(5);
    let out = import_aseprite(&doc, &e.encode(), &opts(), &mut ids).unwrap();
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
    fn reimport(&mut self, e: &Enc) -> ImportOutput {
        reimport(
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
            .unwrap()
            .1
    }
    fn sk(&self) -> &Skeleton {
        self.doc.skeletons.values().next().unwrap()
    }
    fn cels(&self, name: &str) -> BTreeMap<CelId, Cel> {
        let s = self.slot(name);
        let a = self.sk().slots[&s].default_attachment.unwrap();
        match &self.sk().skins[&self.sk().default_skin].attachments[&(s, a)] {
            Attachment::Sequence { cels, .. } => cels.clone(),
            _ => panic!(),
        }
    }
    fn target(&self, name: &str) -> TrackTarget {
        let s = self.slot(name);
        TrackTarget::Cel(s, self.sk().slots[&s].default_attachment.unwrap())
    }
}

fn no_errors(doc: &Document) {
    let errs: Vec<_> = check_document(doc)
        .into_iter()
        .filter(|p| p.severity == Severity::Error)
        .collect();
    assert!(errs.is_empty(), "{errs:?}");
}

#[test]
fn unchanged_file_is_a_noop() {
    let e = base();
    let mut p = setup(&e);
    let out = p.reimport(&e);
    assert!(out.is_noop(), "{:?}", out.command);
    assert!(out.report.changed_assets.is_empty());
}

#[test]
fn pixel_change_touches_only_that_cel() {
    let e = base();
    let mut p = setup(&e);
    let before = p.doc.clone();
    let body_before = p.cels("body");
    let mut e2 = e.clone();
    // Frame 1 of "body" goes from blue to white.
    e2.frames[1].cels[1] = cel(2, CelKind::Raw, 4, 4, solid(4, 4, WHITE));
    let out = p.reimport(&e2);
    // Same cel ids, same offsets, same frame: no document ops at all, one PNG rewritten.
    let Command::Transaction { ops, .. } = &out.command else {
        panic!()
    };
    assert!(ops.is_empty(), "{ops:?}");
    assert_eq!(out.files.len(), 1);
    assert_eq!(out.report.changed_assets.len(), 1);
    let blue_cel = body_before
        .iter()
        .find(|(_, c)| matches!(c.source, CelSource::Asset { frame: Some(1), .. }))
        .unwrap();
    let CelSource::Asset { asset, .. } = &blue_cel.1.source else {
        panic!()
    };
    assert_eq!(out.report.changed_assets[0], *asset);
    assert_eq!(out.files[0].path, before.assets[asset].path);
    let img = decode_png(&out.files[0].bytes).unwrap();
    assert_eq!(&img.pixels[..4], &WHITE);
    p.commit(&out);
    assert_eq!(p.doc, before);
    assert_eq!(p.cels("body"), body_before);
    // Reimporting the new file again changes nothing.
    assert!(p.reimport(&e2).is_noop());
}

#[test]
fn user_rig_data_survives_and_changes_are_applied() {
    let e = base();
    let mut p = setup(&e);
    let sid = p.report.skeleton.unwrap();
    let root = p.sk().root_bone;
    // User rigging: a bone, body moved onto it, a bone track, a user clip keying a cel.
    let bone: BoneId = IdGen::seeded(77).mint();
    let body = p.slot("body");
    let walk_id = p.report.clips[0].1;
    for c in [
        Command::AddBone {
            skeleton: sid,
            id: bone,
            bone: Bone::new_2d("arm", Some(root), Transform2D::IDENTITY, 3.0),
        },
        Command::SetSlotColor {
            skeleton: sid,
            slot: body,
            color: [0.5, 0.5, 0.5, 1.0],
        },
        Command::SetKeyframe {
            clip: walk_id,
            target: TrackTarget::BoneX(bone),
            key: KeyValue::Scalar(Keyframe::linear(Ticks(0), 3.0)),
        },
    ] {
        p.doc.apply(c).unwrap();
    }
    let ids_before: Vec<CelId> = p.cels("body").keys().copied().collect();

    // File changes: frame 1 longer, a new frame 3, a new layer "fx" inside the group, a new tag,
    // and "bg" gone.
    let mut e2 = base();
    e2.layers = vec![group("chars", 0), layer("body", 1), layer("fx", 1)];
    e2.frames = vec![
        EncFrame {
            duration: 100,
            cels: vec![
                cel(1, CelKind::Raw, 4, 4, solid(4, 4, RED)),
                cel(2, CelKind::Raw, 1, 1, solid(1, 1, WHITE)),
            ],
        },
        EncFrame {
            duration: 250,
            cels: vec![cel(1, CelKind::Raw, 4, 4, solid(4, 4, BLUE))],
        },
        EncFrame {
            duration: 100,
            cels: vec![],
        },
        EncFrame {
            duration: 100,
            cels: vec![cel(1, CelKind::Raw, 4, 4, solid(4, 4, GREEN))],
        },
    ];
    e2.tags = vec![("walk".into(), 0, 3, 0, 0), ("jump".into(), 1, 2, 0, 0)];
    let before = p.doc.clone();
    let out = p.reimport(&e2);
    p.commit(&out);
    no_errors(&p.doc);

    // Stable ids; body kept both old cels and gained a third for frame 3.
    let ids_after = p.cels("body");
    assert!(ids_before.iter().all(|i| ids_after.contains_key(i)));
    assert_eq!(ids_after.len(), 3);
    assert_eq!(out.report.added_cels, 1 + 1); // body green + fx white
    // Slot colour and bone survive; the new layer sits in the group after body.
    assert_eq!(p.sk().slots[&body].color, [0.5, 0.5, 0.5, 1.0]);
    assert!(p.sk().bones.contains_key(&bone));
    assert_eq!(
        out.report.added_layers,
        vec![vec!["chars".to_string(), "fx".to_string()]]
    );
    let g = *p.sk().layer_groups.keys().next().unwrap();
    let kids = &p.sk().layer_groups[&g].children;
    assert_eq!(kids.len(), 2);
    assert_eq!(kids[0], LayerNode::Layer(body));
    // bg is reported, not deleted.
    assert_eq!(out.report.missing_layers, vec![vec!["bg".to_string()]]);
    assert!(p.sk().slots.values().any(|s| s.name == "bg"));
    // Bone track and clip identity kept; durations updated.
    let walk = &p.doc.clips[&walk_id];
    assert!(walk.tracks.contains_key(&TrackTarget::BoneX(bone)));
    assert_eq!(walk.duration, Ticks((100 + 250 + 100 + 100) * 6));
    let Track::Cel(keys) = &walk.tracks[&p.target("body")] else {
        panic!()
    };
    assert_eq!(
        keys.iter().map(|k| k.time.0).collect::<Vec<_>>(),
        [0, 600, 2100, 2700]
    );
    assert!(keys[2].value.is_none() && keys[3].value.is_some());
    // New tag became a new clip.
    assert!(p.doc.clips.values().any(|c| c.name == "jump"));
    // New PNGs come with the output.
    assert_eq!(out.files.len(), 2);
    assert!(
        out.files
            .iter()
            .all(|f| p.doc.assets.values().any(|a| a.path == f.path))
    );

    // Undo restores everything.
    let mut d = before.clone();
    let applied = d.apply(out.command.clone()).unwrap();
    d.apply(applied.inverse).unwrap();
    assert_eq!(d, before);
}

#[test]
fn removed_frames_drop_cels_unless_a_user_clip_keys_them() {
    let e = base();
    let mut p = setup(&e);
    // A user clip that reuses the "body" cels.
    let walk = p.doc.clips[&p.report.clips[0].1].clone();
    let mut user = walk.clone();
    user.name = "mine".into();
    let uid: ClipId = IdGen::seeded(1234).mint();
    p.doc
        .apply(Command::AddClip {
            id: uid,
            clip: user,
        })
        .unwrap();

    // Body now has only the red frame.
    let mut e2 = base();
    e2.frames[1].cels.remove(1);
    let out = p.reimport(&e2);
    p.commit(&out);
    no_errors(&p.doc);
    // The blue cel is still keyed by "mine", so it is kept.
    assert_eq!(out.report.kept_cels, 1);
    assert_eq!(out.report.removed_cels, 0);
    assert_eq!(p.cels("body").len(), 2);

    // Without the user clip the cel goes away together with its asset.
    let mut p = setup(&e);
    let assets_before = p.doc.assets.len();
    let out = p.reimport(&e2);
    p.commit(&out);
    no_errors(&p.doc);
    assert_eq!(out.report.removed_cels, 1);
    assert_eq!(p.cels("body").len(), 1);
    assert_eq!(p.doc.assets.len(), assets_before - 1);
    assert_eq!(out.report.orphaned_files.len(), 1);
}

#[test]
fn offset_change_updates_cel_without_rewriting_png() {
    let e = base();
    let mut p = setup(&e);
    let mut e2 = e.clone();
    e2.frames[0].cels[1].x = 2;
    let out = p.reimport(&e2);
    assert!(out.files.is_empty());
    let Command::Transaction { ops, .. } = &out.command else {
        panic!()
    };
    assert_eq!(ops.len(), 1);
    assert!(matches!(ops[0], Command::SetCel { .. }));
    p.commit(&out);
    assert!(p.cels("body").values().any(|c| c.offset.x == 2.0));
}

#[test]
fn reimport_of_unknown_file_errors() {
    let d = Document::new(ProjectSettings::default());
    let r = reimport(
        &d,
        &base().encode(),
        SRC,
        None,
        ImportOrigin::TopLeft,
        &mut IdGen::seeded(1),
        &BTreeMap::<String, Vec<u8>>::new(),
    );
    assert!(matches!(r, Err(ImportError::NotImported(_))));
}

#[test]
fn reimport_never_changes_an_existing_local_transform() {
    let e = base();
    let mut p = setup(&e);
    let slot = p.slot("body");
    let sk_id = *p.doc.skeletons.keys().next().unwrap();
    let (skin, att) = {
        let sk = &p.doc.skeletons[&sk_id];
        (sk.default_skin, sk.slots[&slot].default_attachment.unwrap())
    };
    let moved = Transform2D::from_xy(13.0, -7.0);
    let mut payload = p.doc.skeletons[&sk_id]
        .attachment(skin, slot, att)
        .unwrap()
        .clone();
    match &mut payload {
        Attachment::Sequence {
            local_transform, ..
        } => *local_transform = moved,
        _ => panic!("not a sequence"),
    }
    p.doc
        .apply(Command::SetAttachment {
            skeleton: sk_id,
            skin,
            slot,
            attachment: att,
            payload: Some(payload),
        })
        .unwrap();
    // A changed file, reimported with a different origin than the first import used.
    let mut e2 = base();
    e2.frames[0].cels[0].x += 1;
    let out = reimport(
        &p.doc,
        &e2.encode(),
        SRC,
        None,
        ImportOrigin::BottomCenter,
        &mut p.ids,
        &p.store,
    )
    .unwrap();
    assert!(!out.is_noop());
    p.commit(&out);
    match p.doc.skeletons[&sk_id].attachment(skin, slot, att).unwrap() {
        Attachment::Sequence {
            local_transform, ..
        } => assert_eq!(*local_transform, moved),
        _ => panic!("not a sequence"),
    }
}
