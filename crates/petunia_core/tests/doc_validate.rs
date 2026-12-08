#![cfg(feature = "authoring")]
mod doc_common;
use doc_common::*;
use petunia_core::clip::*;
use petunia_core::doc::validate::*;
use petunia_core::doc::*;
use petunia_core::id::*;
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;

fn errors(doc: &Document) -> Vec<Problem> {
    check_document(doc)
        .into_iter()
        .filter(|p| p.severity == Severity::Error)
        .collect()
}

/// The doc has problems; `repair_all` fixes them all in one undoable transaction.
fn assert_repairs(bad: Document, expect_problems: usize) {
    let mut ids = IdGen::seeded(99);
    let problems = check_document(&bad);
    assert!(problems.len() >= expect_problems, "{problems:#?}");
    let repair = repair_all(&bad, &mut ids).expect("a repair");
    let mut doc = bad.clone();
    doc.apply(repair.clone())
        .unwrap_or_else(|e| panic!("repair failed: {e}\n{repair:#?}"));
    let left = check_document(&doc);
    assert!(left.is_empty(), "left over: {left:#?}");
    // repairs can be undone exactly
    let mut h = CommandHistory::new();
    let mut doc2 = bad.clone();
    h.execute(&mut doc2, repair).unwrap();
    h.undo(&mut doc2).unwrap();
    assert_eq!(doc2, bad);
    assert_eq!(ron_of(&doc2), ron_of(&bad));
}

#[test]
fn fixture_is_clean() {
    let (doc, _) = fixture();
    assert!(
        check_document(&doc).is_empty(),
        "{:#?}",
        check_document(&doc)
    );
    for (id, sk) in &doc.skeletons {
        assert!(check_skeleton(*id, sk).is_empty());
    }
}

#[test]
fn dangling_track_is_dropped() {
    let (mut doc, f) = fixture();
    let clip = doc.clips.get_mut(&f.clip).unwrap();
    clip.tracks.insert(
        TrackTarget::BoneX(b(4242)),
        Track::Scalar(vec![Keyframe::linear(Ticks(0), 0.0)]),
    );
    clip.tracks.insert(
        TrackTarget::SlotColor(SlotId::from_u64(4243)),
        Track::Color(vec![Keyframe::linear(Ticks(0), [1.0; 4])]),
    );
    clip.tracks.insert(
        TrackTarget::IkMix(ConstraintId::from_u64(4244)),
        Track::Scalar(vec![Keyframe::linear(Ticks(0), 0.0)]),
    );
    assert_repairs(doc, 3);
}

#[test]
fn track_kind_mismatch_is_dropped() {
    let (mut doc, f) = fixture();
    doc.clips.get_mut(&f.clip).unwrap().tracks.insert(
        TrackTarget::BoneY(f.arm),
        Track::Color(vec![Keyframe::linear(Ticks(0), [1.0; 4])]),
    );
    assert_repairs(doc, 1);
}

#[test]
fn unsorted_and_duplicate_keys_are_sorted_keeping_last() {
    let (mut doc, f) = fixture();
    let t = TrackTarget::BoneY(f.arm);
    doc.clips.get_mut(&f.clip).unwrap().tracks.insert(
        t.clone(),
        Track::Scalar(vec![
            Keyframe::linear(Ticks(10), 1.0),
            Keyframe::linear(Ticks(0), 2.0),
            Keyframe::linear(Ticks(10), 3.0),
        ]),
    );
    let mut ids = IdGen::seeded(1);
    let r = repair_all(&doc, &mut ids).unwrap();
    let mut fixed = doc.clone();
    fixed.apply(r).unwrap();
    let Track::Scalar(k) = &fixed.clips[&f.clip].tracks[&t] else {
        panic!()
    };
    assert_eq!(
        k.iter().map(|k| (k.time.0, k.value)).collect::<Vec<_>>(),
        vec![(0, 2.0), (10, 3.0)]
    );
    assert_repairs(doc, 1);
}

#[test]
fn layer_tree_repairs() {
    let ls = |mut doc: Document, f: &Fx, edit: &dyn Fn(&mut Skeleton, &Fx)| {
        edit(doc.skeletons.get_mut(&f.sk).unwrap(), f);
        doc
    };
    let (d, f) = fixture();
    // slot missing from tree
    assert_repairs(
        ls(d.clone(), &f, &|s, f| {
            s.layers.retain(|n| *n != LayerNode::Layer(f.body))
        }),
        1,
    );
    // slot listed twice
    assert_repairs(
        ls(d.clone(), &f, &|s, f| {
            s.layers.push(LayerNode::Layer(f.body))
        }),
        1,
    );
    // slot in two places (top and group)
    assert_repairs(
        ls(d.clone(), &f, &|s, f| {
            s.layer_groups
                .get_mut(&f.group)
                .unwrap()
                .children
                .push(LayerNode::Layer(f.body))
        }),
        1,
    );
    // unknown slot and unknown group
    assert_repairs(
        ls(d.clone(), &f, &|s, _| {
            s.layers.push(LayerNode::Layer(SlotId::from_u64(555)));
            s.layers.push(LayerNode::Group(LayerGroupId::from_u64(556)));
        }),
        2,
    );
    // group missing from tree
    assert_repairs(
        ls(d.clone(), &f, &|s, f| {
            s.layers.retain(|n| *n != LayerNode::Group(f.empty_group))
        }),
        1,
    );
    // group inside itself (reachable)
    assert_repairs(
        ls(d.clone(), &f, &|s, f| {
            s.layer_groups
                .get_mut(&f.group)
                .unwrap()
                .children
                .push(LayerNode::Group(f.group))
        }),
        1,
    );
    // unreachable cycle: A <-> B, both off the top level, slot inside
    assert_repairs(
        ls(d.clone(), &f, &|s, f| {
            s.layers.retain(|n| !matches!(n, LayerNode::Group(_)));
            s.layer_groups
                .get_mut(&f.group)
                .unwrap()
                .children
                .push(LayerNode::Group(f.empty_group));
            s.layer_groups
                .get_mut(&f.empty_group)
                .unwrap()
                .children
                .push(LayerNode::Group(f.group));
        }),
        1,
    );
    // the first copy is kept
    let mut doc = ls(d, &f, &|s, f| s.layers.push(LayerNode::Layer(f.body)));
    let mut ids = IdGen::seeded(1);
    doc.apply(repair_all(&doc.clone(), &mut ids).unwrap())
        .unwrap();
    assert_eq!(
        doc.skeletons[&f.sk]
            .layers
            .iter()
            .filter(|n| **n == LayerNode::Layer(f.body))
            .count(),
        1
    );
    assert_eq!(
        doc.skeletons[&f.sk].layers[0],
        LayerNode::Layer(f.body).min(doc.skeletons[&f.sk].layers[0])
    );
}

#[test]
fn constraint_order_repair() {
    let (mut d, f) = fixture();
    let g = ConstraintId::from_u64(7777);
    d.skeletons.get_mut(&f.sk).unwrap().constraint_order = vec![f.ik1, g, f.ik1];
    assert_repairs(d.clone(), 1);
    d.skeletons.get_mut(&f.sk).unwrap().constraint_order = vec![];
    assert_repairs(d, 1);
}

#[test]
fn shared_raster_image_gets_a_copy_with_a_fresh_id() {
    let (mut d, f) = fixture();
    // cel3 shares cel2's image
    let sk = d.skeletons.get_mut(&f.sk).unwrap();
    let Some(Attachment::Sequence { cels, .. }) = sk
        .skins
        .get_mut(&f.skin)
        .unwrap()
        .attachments
        .get_mut(&(f.head, f.att_head))
    else {
        panic!()
    };
    cels.insert(
        f.cel3,
        Cel {
            source: CelSource::Raster(f.img),
            offset: glam::Vec2::ZERO,
        },
    );
    // unrepairable without an id generator, but reported
    assert!(
        check_document(&d)
            .iter()
            .any(|p| p.message.contains("share image") && p.repair.is_none())
    );
    assert_repairs(d.clone(), 1);
    let mut ids = IdGen::seeded(5);
    let mut fixed = d.clone();
    fixed.apply(repair_all(&d, &mut ids).unwrap()).unwrap();
    assert_eq!(fixed.images.len(), 2);
    let new_img = fixed.images.keys().find(|k| **k != f.img).unwrap();
    assert_eq!(fixed.images[new_img], fixed.images[&f.img]);
    // same seed -> same fresh id
    let mut ids2 = IdGen::seeded(5);
    assert_eq!(
        repair_all(&d, &mut ids2),
        repair_all(&d, &mut IdGen::seeded(5))
    );
}

#[test]
#[allow(clippy::type_complexity)]
fn unrepairable_problems_are_reported() {
    let (d, f) = fixture();
    // cel key naming a missing cel: warning only
    let mut w = d.clone();
    w.clips.get_mut(&f.clip).unwrap().tracks.insert(
        TrackTarget::Cel(f.head, f.att_head),
        Track::Cel(vec![Keyframe::stepped(
            Ticks(0),
            Some(CelId::from_u64(31337)),
        )]),
    );
    let ps = check_document(&w);
    assert_eq!(ps.len(), 1);
    assert_eq!(ps[0].severity, Severity::Warning);
    assert!(errors(&w).is_empty());

    let cases: Vec<(&str, Box<dyn Fn(&mut Document)>)> = vec![
        (
            "clip skeleton",
            Box::new(|d| d.clips.get_mut(&f.clip).unwrap().skeleton = SkeletonId::from_u64(5)),
        ),
        (
            "raster image missing",
            Box::new(|d| {
                d.images.clear();
            }),
        ),
        (
            "asset missing",
            Box::new(|d| {
                d.assets.clear();
            }),
        ),
        (
            "slot bone missing",
            Box::new(|d| {
                d.skeletons
                    .get_mut(&f.sk)
                    .unwrap()
                    .slots
                    .get_mut(&f.body)
                    .unwrap()
                    .bone = b(1234)
            }),
        ),
        (
            "parent cycle",
            Box::new(|d| {
                d.skeletons
                    .get_mut(&f.sk)
                    .unwrap()
                    .bones
                    .get_mut(&f.arm)
                    .unwrap()
                    .parent = Some(f.forearm)
            }),
        ),
        (
            "extra root",
            Box::new(|d| {
                d.skeletons
                    .get_mut(&f.sk)
                    .unwrap()
                    .bones
                    .get_mut(&f.arm)
                    .unwrap()
                    .parent = None
            }),
        ),
        (
            "missing root",
            Box::new(|d| d.skeletons.get_mut(&f.sk).unwrap().root_bone = b(1)),
        ),
        (
            "default skin",
            Box::new(|d| d.skeletons.get_mut(&f.sk).unwrap().default_skin = SkinId::from_u64(1)),
        ),
        (
            "nan",
            Box::new(|d| {
                d.skeletons
                    .get_mut(&f.sk)
                    .unwrap()
                    .bones
                    .get_mut(&f.arm)
                    .unwrap()
                    .length = f32::NAN
            }),
        ),
        (
            "shear",
            Box::new(|d| {
                let b = d
                    .skeletons
                    .get_mut(&f.sk)
                    .unwrap()
                    .bones
                    .get_mut(&f.arm)
                    .unwrap();
                b.rest = petunia_core::math::LocalTransform::D2(petunia_core::math::Transform2D {
                    shear_y: 2.0,
                    ..petunia_core::math::Transform2D::IDENTITY
                });
            }),
        ),
        (
            "ik",
            Box::new(|d| {
                let Constraint::TwoBoneIk { child_bone, .. } = d
                    .skeletons
                    .get_mut(&f.sk)
                    .unwrap()
                    .constraints
                    .get_mut(&f.ik1)
                    .unwrap()
                else {
                    unreachable!()
                };
                *child_bone = f.shin;
            }),
        ),
        (
            "constraint bone",
            Box::new(|d| {
                let Constraint::TwoBoneIk { target_bone, .. } = d
                    .skeletons
                    .get_mut(&f.sk)
                    .unwrap()
                    .constraints
                    .get_mut(&f.ik1)
                    .unwrap()
                else {
                    unreachable!()
                };
                *target_bone = b(4321);
            }),
        ),
        (
            "nan key",
            Box::new(|d| {
                d.clips.get_mut(&f.clip).unwrap().tracks.insert(
                    TrackTarget::BoneY(f.arm),
                    Track::Scalar(vec![Keyframe::linear(Ticks(0), f32::INFINITY)]),
                );
            }),
        ),
        (
            "duplicate bone id across skeletons",
            Box::new(|d| {
                let bone = d.skeletons[&f.sk].bones[&f.arm].clone();
                d.skeletons
                    .get_mut(&f.sk2)
                    .unwrap()
                    .bones
                    .insert(f.arm, bone);
            }),
        ),
    ];
    for (name, edit) in cases {
        let mut bad = d.clone();
        edit(&mut bad);
        let es = errors(&bad);
        assert!(!es.is_empty(), "{name}: no error reported");
    }
}

#[test]
fn repair_all_with_mixed_problems_and_nothing_to_repair() {
    let (mut d, f) = fixture();
    let mut ids = IdGen::seeded(3);
    assert!(repair_all(&d, &mut ids).is_none());
    d.skeletons.get_mut(&f.sk).unwrap().layers.clear();
    d.skeletons
        .get_mut(&f.sk)
        .unwrap()
        .constraint_order
        .reverse();
    d.skeletons
        .get_mut(&f.sk)
        .unwrap()
        .constraint_order
        .push(f.ik1);
    d.clips.get_mut(&f.clip).unwrap().tracks.insert(
        TrackTarget::BoneX(b(4242)),
        Track::Scalar(vec![Keyframe::linear(Ticks(0), 0.0)]),
    );
    d.clips.get_mut(&f.clip).unwrap().tracks.insert(
        TrackTarget::BoneY(f.arm),
        Track::Scalar(vec![
            Keyframe::linear(Ticks(9), 0.0),
            Keyframe::linear(Ticks(3), 0.0),
        ]),
    );
    assert_repairs(d, 4);
}
