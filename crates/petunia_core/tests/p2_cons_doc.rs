//! P2 constraint, bone mask and bone collection commands: exact inverses, rejection of invalid
//! input, validation and repair, RON round trips.
#![cfg(feature = "authoring")]
mod doc_common;
use doc_common::*;
use petunia_core::clip::*;
use petunia_core::doc::*;
use petunia_core::id::*;
use petunia_core::math::Transform2D;
use petunia_core::runtime::{compile_clip, compile_rig};
use petunia_core::skeleton::*;

fn roundtrip(doc: &mut Document, cmd: Command) {
    let before = ron_of(doc);
    let mut h = CommandHistory::new();
    h.execute(doc, cmd).expect("command applies");
    let after = ron_of(doc);
    assert_ne!(before, after, "command changed nothing");
    assert!(h.undo(doc).is_some(), "undo failed");
    assert_eq!(ron_of(doc), before, "undo not exact");
    assert!(h.redo(doc).is_some(), "redo failed");
    assert_eq!(ron_of(doc), after, "redo not exact");
    assert!(h.undo(doc).is_some(), "second undo failed");
    assert_eq!(ron_of(doc), before, "second undo not exact");
    assert!(h.redo(doc).is_some());
}

fn fid() -> ConstraintId {
    ConstraintId::from_u64(700)
}

fn tid() -> ConstraintId {
    ConstraintId::from_u64(701)
}

fn fabrik(fx: &Fx) -> Constraint {
    Constraint::Fabrik {
        name: "tail".into(),
        chain: vec![fx.arm, fx.forearm],
        target_bone: fx.hand,
        iterations: 10,
        tolerance: 0.01,
        mix: 1.0,
        stretch: false,
    }
}

fn transform(fx: &Fx) -> Constraint {
    Constraint::Transform {
        name: "copy".into(),
        bones: vec![fx.extra],
        target_bone: fx.foot,
        mix: TransformChannels::ONE,
        offset: TransformChannels::ZERO,
        local: false,
    }
}

fn add(doc: &mut Document, fx: &Fx, id: ConstraintId, c: Constraint) {
    must(
        doc,
        Command::AddConstraint {
            skeleton: fx.sk,
            id,
            constraint: c,
        },
    );
}

fn sk<'a>(doc: &'a mut Document, fx: &Fx) -> &'a mut Skeleton {
    doc.skeletons.get_mut(&fx.sk).unwrap()
}

fn err(doc: &mut Document, c: Command) -> CommandError {
    let before = doc.clone();
    let e = doc.apply(c).expect_err("command must fail");
    assert_eq!(doc, &before, "a failed command leaves the document alone");
    e
}

// ---------------------------------------------------------------- constraint commands

#[test]
fn fabrik_and_transform_constraint_commands_have_exact_inverses() {
    let (mut doc, fx) = fixture();
    roundtrip(
        &mut doc,
        Command::AddConstraint {
            skeleton: fx.sk,
            id: fid(),
            constraint: fabrik(&fx),
        },
    );
    roundtrip(
        &mut doc,
        Command::AddConstraint {
            skeleton: fx.sk,
            id: tid(),
            constraint: transform(&fx),
        },
    );
    let mut c = fabrik(&fx);
    if let Constraint::Fabrik {
        iterations,
        stretch,
        chain,
        ..
    } = &mut c
    {
        *iterations = 3;
        *stretch = true;
        chain.pop();
    }
    roundtrip(
        &mut doc,
        Command::SetConstraint {
            skeleton: fx.sk,
            constraint: fid(),
            value: c,
        },
    );
    let order = vec![tid(), fx.ik1, fid(), fx.ik2];
    roundtrip(
        &mut doc,
        Command::SetConstraintOrder {
            skeleton: fx.sk,
            order,
        },
    );
    roundtrip(
        &mut doc,
        Command::RemoveConstraint {
            skeleton: fx.sk,
            constraint: fid(),
        },
    );
    assert!(
        check_document(&doc)
            .iter()
            .all(|p| p.severity != Severity::Error)
    );
}

#[test]
fn invalid_constraints_are_rejected() {
    let (mut doc, fx) = fixture();
    let add_cmd = |c: Constraint| Command::AddConstraint {
        skeleton: fx.sk,
        id: fid(),
        constraint: c,
    };
    let with = |f: &dyn Fn(&mut Constraint)| {
        let mut c = fabrik(&fx);
        f(&mut c);
        c
    };
    // Not a parent chain (arm and hand are both children of the root).
    let e = err(
        &mut doc,
        add_cmd(with(&|c| {
            if let Constraint::Fabrik { chain, .. } = c {
                *chain = vec![fx.arm, fx.hand];
            }
        })),
    );
    assert!(
        matches!(e, CommandError::Invalid(ref m) if m.contains("parent chain")),
        "{e}"
    );
    // Reversed chain.
    err(
        &mut doc,
        add_cmd(with(&|c| {
            if let Constraint::Fabrik { chain, .. } = c {
                chain.reverse();
            }
        })),
    );
    // Missing bone, empty chain, target inside the chain.
    err(
        &mut doc,
        add_cmd(with(&|c| {
            if let Constraint::Fabrik { chain, .. } = c {
                chain.push(b(4242));
            }
        })),
    );
    err(
        &mut doc,
        add_cmd(with(&|c| {
            if let Constraint::Fabrik { chain, .. } = c {
                chain.clear();
            }
        })),
    );
    err(
        &mut doc,
        add_cmd(with(&|c| {
            if let Constraint::Fabrik { target_bone, .. } = c {
                *target_bone = fx.forearm;
            }
        })),
    );
    // Iterations, tolerance, non-finite mix.
    for f in [
        (&|c: &mut Constraint| {
            if let Constraint::Fabrik { iterations, .. } = c {
                *iterations = 0;
            }
        }) as &dyn Fn(&mut Constraint),
        &|c| {
            if let Constraint::Fabrik { iterations, .. } = c {
                *iterations = MAX_FABRIK_ITERATIONS + 1;
            }
        },
        &|c| {
            if let Constraint::Fabrik { tolerance, .. } = c {
                *tolerance = -1.0;
            }
        },
    ] {
        err(&mut doc, add_cmd(with(f)));
    }
    let e = err(
        &mut doc,
        add_cmd(with(&|c| {
            if let Constraint::Fabrik { mix, .. } = c {
                *mix = f32::NAN;
            }
        })),
    );
    assert!(matches!(e, CommandError::NonFinite(_)), "{e}");
    // Transform: no bones, repeated bone, target is a constrained bone or below one.
    for bones in [vec![], vec![fx.extra, fx.extra], vec![fx.foot]] {
        let mut c = transform(&fx);
        if let Constraint::Transform { bones: bb, .. } = &mut c {
            *bb = bones;
        }
        err(&mut doc, add_cmd(c));
    }
    let mut c = transform(&fx);
    if let Constraint::Transform {
        target_bone, bones, ..
    } = &mut c
    {
        *bones = vec![fx.arm];
        *target_bone = fx.forearm;
    }
    err(&mut doc, add_cmd(c));
    let mut c = transform(&fx);
    if let Constraint::Transform { offset, .. } = &mut c {
        offset.x = f32::INFINITY;
    }
    assert!(matches!(
        err(&mut doc, add_cmd(c)),
        CommandError::NonFinite(_)
    ));
    // A used id.
    add(&mut doc, &fx, fid(), fabrik(&fx));
    assert!(matches!(
        err(&mut doc, add_cmd(fabrik(&fx))),
        CommandError::AlreadyExists(_)
    ));
    // Bones used by a constraint cannot be removed.
    assert!(matches!(
        err(
            &mut doc,
            Command::RemoveBone {
                skeleton: fx.sk,
                bone: fx.forearm
            }
        ),
        CommandError::StillReferenced(_)
    ));
}

#[test]
fn constraint_mix_tracks_follow_the_constraint_kind() {
    let (mut doc, fx) = fixture();
    add(&mut doc, &fx, fid(), fabrik(&fx));
    add(&mut doc, &fx, tid(), transform(&fx));
    let set = |target: TrackTarget| Command::SetKeyframe {
        clip: fx.clip,
        target,
        key: key(0, 0.5),
    };
    // The channels each kind has.
    roundtrip(
        &mut doc,
        set(TrackTarget::ConstraintMix(fid(), ConstraintChannel::Mix)),
    );
    for ch in [
        ConstraintChannel::Rotate,
        ConstraintChannel::X,
        ConstraintChannel::Y,
        ConstraintChannel::ScaleX,
        ConstraintChannel::ScaleY,
        ConstraintChannel::ShearY,
    ] {
        roundtrip(&mut doc, set(TrackTarget::ConstraintMix(tid(), ch)));
    }
    // And the ones they lack, including `Mix` on a two-bone IK (that keeps `IkMix`).
    for bad in [
        TrackTarget::ConstraintMix(fid(), ConstraintChannel::Rotate),
        TrackTarget::ConstraintMix(tid(), ConstraintChannel::Mix),
        TrackTarget::ConstraintMix(fx.ik1, ConstraintChannel::Mix),
        TrackTarget::ConstraintMix(ConstraintId::from_u64(9999), ConstraintChannel::Mix),
    ] {
        assert!(matches!(err(&mut doc, set(bad)), CommandError::NotFound(_)));
    }
    // IK keeps its own tracks.
    roundtrip(&mut doc, set(TrackTarget::IkSoftness(fx.ik1)));
    // A keyed constraint cannot be removed, nor changed into a kind without the channel.
    assert!(matches!(
        err(
            &mut doc,
            Command::RemoveConstraint {
                skeleton: fx.sk,
                constraint: fid()
            }
        ),
        CommandError::StillReferenced(_)
    ));
    assert!(matches!(
        err(
            &mut doc,
            Command::SetConstraint {
                skeleton: fx.sk,
                constraint: fid(),
                value: transform(&fx)
            }
        ),
        CommandError::StillReferenced(_)
    ));
    // Removing the track frees the constraint, again with exact inverses.
    roundtrip(
        &mut doc,
        Command::RemoveTrack {
            clip: fx.clip,
            target: TrackTarget::ConstraintMix(fid(), ConstraintChannel::Mix),
        },
    );
    roundtrip(
        &mut doc,
        Command::RemoveConstraint {
            skeleton: fx.sk,
            constraint: fid(),
        },
    );
}

// ---------------------------------------------------------------- bone masks

fn mask(fx: &Fx) -> BoneMask {
    BoneMask::new("arm", [fx.arm, fx.extra]).with_descendants()
}

fn mid() -> BoneMaskId {
    BoneMaskId::from_u64(800)
}

#[test]
fn bone_mask_commands_have_exact_inverses_and_validate() {
    let (mut doc, fx) = fixture();
    roundtrip(
        &mut doc,
        Command::AddBoneMask {
            skeleton: fx.sk,
            id: mid(),
            mask: mask(&fx),
        },
    );
    roundtrip(
        &mut doc,
        Command::SetBoneMask {
            skeleton: fx.sk,
            id: mid(),
            mask: BoneMask::new("arm renamed", [fx.leg]),
        },
    );
    roundtrip(
        &mut doc,
        Command::AddBoneMask {
            skeleton: fx.sk,
            id: BoneMaskId::from_u64(801),
            mask: BoneMask::new("legs", []),
        },
    );
    roundtrip(
        &mut doc,
        Command::RemoveBoneMask {
            skeleton: fx.sk,
            id: mid(),
        },
    );
    // Rejections.
    let add_mask = |id: u64, m: BoneMask| Command::AddBoneMask {
        skeleton: fx.sk,
        id: BoneMaskId::from_u64(id),
        mask: m,
    };
    assert!(matches!(
        err(&mut doc, add_mask(802, BoneMask::new("x", [b(555)]))),
        CommandError::NotFound(_)
    ));
    assert!(matches!(
        err(&mut doc, add_mask(802, BoneMask::new("legs", []))),
        CommandError::AlreadyExists(_)
    ));
    assert!(matches!(
        err(&mut doc, add_mask(801, BoneMask::new("fresh", []))),
        CommandError::AlreadyExists(_)
    ));
    assert!(matches!(
        err(&mut doc, add_mask(802, BoneMask::new("", []))),
        CommandError::Invalid(_)
    ));
    assert!(matches!(
        err(
            &mut doc,
            Command::RemoveBoneMask {
                skeleton: fx.sk,
                id: mid()
            }
        ),
        CommandError::NotFound(_)
    ));
    // The id is unique across skeletons.
    let other = Skeleton::new_2d("o", b(300), SkinId::from_u64(301));
    must(
        &mut doc,
        Command::AddSkeleton {
            id: SkeletonId::from_u64(3),
            skeleton: other,
        },
    );
    assert!(matches!(
        err(
            &mut doc,
            Command::AddBoneMask {
                skeleton: SkeletonId::from_u64(3),
                id: BoneMaskId::from_u64(801),
                mask: BoneMask::new("legs", []),
            }
        ),
        CommandError::AlreadyExists(_)
    ));
    // A bone a mask lists cannot be removed.
    must(
        &mut doc,
        Command::AddBoneMask {
            skeleton: fx.sk,
            id: mid(),
            mask: BoneMask::new("extra", [fx.extra]),
        },
    );
    assert!(matches!(
        err(
            &mut doc,
            Command::RemoveBone {
                skeleton: fx.sk,
                bone: fx.extra
            }
        ),
        CommandError::StillReferenced(_)
    ));
}

#[test]
fn bone_mask_resolves_descendants() {
    let (doc, fx) = fixture();
    let sk = &doc.skeletons[&fx.sk];
    let plain = BoneMask::new("m", [fx.arm]);
    assert_eq!(plain.resolve(sk), [fx.arm].into());
    assert_eq!(
        plain.clone().with_descendants().resolve(sk),
        [fx.arm, fx.forearm].into()
    );
    // Unknown bones are ignored.
    assert!(
        BoneMask::new("m", [b(1)])
            .with_descendants()
            .resolve(sk)
            .is_empty()
    );
}

// ---------------------------------------------------------------- bone collections

fn coll(name: &str) -> BoneCollection {
    BoneCollection::new(name)
}

#[test]
fn bone_collection_commands_have_exact_inverses() {
    let (mut doc, fx) = fixture();
    let s = fx.sk;
    roundtrip(
        &mut doc,
        Command::AddBoneCollection {
            skeleton: s,
            index: 0,
            collection: coll("arms"),
        },
    );
    roundtrip(
        &mut doc,
        Command::AddBoneCollection {
            skeleton: s,
            index: 1,
            collection: BoneCollection {
                name: "legs".into(),
                visible: false,
            },
        },
    );
    roundtrip(
        &mut doc,
        Command::AddBoneCollection {
            skeleton: s,
            index: 0,
            collection: coll("first"),
        },
    );
    let names = |doc: &Document| -> Vec<String> {
        doc.skeletons[&s]
            .bone_collections
            .iter()
            .map(|c| c.name.clone())
            .collect()
    };
    assert_eq!(names(&doc), ["first", "arms", "legs"]);
    roundtrip(
        &mut doc,
        Command::SetBoneCollectionVisible {
            skeleton: s,
            name: "legs".into(),
            visible: true,
        },
    );
    // Membership, then rename: members follow the name.
    must(
        &mut doc,
        Command::AddBoneCollection {
            skeleton: s,
            index: 3,
            collection: coll("other"),
        },
    );
    for bone in [fx.arm, fx.forearm] {
        must(
            &mut doc,
            Command::SetBoneCollections {
                skeleton: s,
                bone,
                collections: ["arms".to_string(), "other".to_string()].into(),
            },
        );
    }
    roundtrip(
        &mut doc,
        Command::RenameBoneCollection {
            skeleton: s,
            name: "arms".into(),
            new_name: "upper".into(),
        },
    );
    let bones = &doc.skeletons[&s].bones;
    assert!(bones[&fx.arm].collections.contains("upper"));
    assert!(!bones[&fx.arm].collections.contains("arms"));
    assert!(bones[&fx.arm].collections.contains("other"));
    assert!(bones[&fx.leg].collections.is_empty());
    // A collection with members cannot be removed; an empty one can.
    assert!(matches!(
        err(
            &mut doc,
            Command::RemoveBoneCollection {
                skeleton: s,
                name: "upper".into()
            }
        ),
        CommandError::StillReferenced(_)
    ));
    roundtrip(
        &mut doc,
        Command::RemoveBoneCollection {
            skeleton: s,
            name: "legs".into(),
        },
    );
    // Rejections.
    let bad = |c: Command| (c, "x");
    for (c, _) in [
        bad(Command::AddBoneCollection {
            skeleton: s,
            index: 0,
            collection: coll("upper"),
        }),
        bad(Command::AddBoneCollection {
            skeleton: s,
            index: 0,
            collection: coll(""),
        }),
        bad(Command::AddBoneCollection {
            skeleton: s,
            index: 9,
            collection: coll("new"),
        }),
        bad(Command::RenameBoneCollection {
            skeleton: s,
            name: "upper".into(),
            new_name: "first".into(),
        }),
        bad(Command::RenameBoneCollection {
            skeleton: s,
            name: "nope".into(),
            new_name: "z".into(),
        }),
        bad(Command::RemoveBoneCollection {
            skeleton: s,
            name: "nope".into(),
        }),
        bad(Command::SetBoneCollectionVisible {
            skeleton: s,
            name: "nope".into(),
            visible: false,
        }),
    ] {
        err(&mut doc, c);
    }
}

// ---------------------------------------------------------------- validation and repair

fn repair_and_undo(doc: &mut Document) {
    let before = doc.clone();
    let mut ids = IdGen::seeded(1);
    let cmd = repair_all(doc, &mut ids).expect("a repair exists");
    let applied = doc.apply(cmd).expect("repair applies");
    let left = check_document(doc);
    assert!(
        left.iter().all(|p| p.severity != Severity::Error),
        "{left:?}"
    );
    let fixed = doc.clone();
    doc.apply(applied.inverse).expect("undo repair");
    assert_eq!(doc, &before, "undo restores the broken state exactly");
    *doc = fixed;
}

fn has(doc: &Document, sev: Severity, needle: &str) -> bool {
    check_document(doc)
        .iter()
        .any(|p| p.severity == sev && p.message.contains(needle))
}

/// Fresh bones `t1 -> t2` under `extra` and a lone `t3` under the root, used by no other
/// constraint or slot.
fn tail_bones(doc: &mut Document, fx: &Fx) -> (BoneId, BoneId, BoneId) {
    let (t1, t2, t3) = (b(900), b(901), b(902));
    for (id, parent) in [(t1, fx.extra), (t2, t1), (t3, fx.root)] {
        must(
            doc,
            Command::AddBone {
                skeleton: fx.sk,
                id,
                bone: Bone::new_2d("t", Some(parent), Transform2D::from_xy(5.0, 0.0), 5.0),
            },
        );
    }
    (t1, t2, t3)
}

#[test]
fn a_chain_that_stops_being_a_parent_chain_is_reported_and_cut() {
    let (mut doc, fx) = fixture();
    let (t1, t2, _) = tail_bones(&mut doc, &fx);
    let mut c = fabrik(&fx);
    if let Constraint::Fabrik { chain, .. } = &mut c {
        *chain = vec![t1, t2];
    }
    add(&mut doc, &fx, fid(), c);
    assert!(
        check_document(&doc)
            .iter()
            .all(|p| p.severity != Severity::Error)
    );
    // A merge reparented the second bone: the chain breaks after the first.
    sk(&mut doc, &fx).bones.get_mut(&t2).unwrap().parent = Some(fx.root);
    assert!(has(&doc, Severity::Error, "parent chain"));
    repair_and_undo(&mut doc);
    match &doc.skeletons[&fx.sk].constraints[&fid()] {
        Constraint::Fabrik { chain, .. } => assert_eq!(chain, &vec![t1]),
        c => panic!("{c:?}"),
    }
    // The compile path agrees with validation.
    assert!(petunia_core::runtime::compile_rig(&doc.skeletons[&fx.sk]).is_ok());
}

#[test]
fn constraints_with_missing_bones_are_reported_and_repaired() {
    let (mut doc, fx) = fixture();
    let (t1, t2, t3) = tail_bones(&mut doc, &fx);
    let mut c = fabrik(&fx);
    if let Constraint::Fabrik { chain, .. } = &mut c {
        *chain = vec![t1, t2];
    }
    add(&mut doc, &fx, fid(), c);
    let mut t = transform(&fx);
    if let Constraint::Transform { bones, .. } = &mut t {
        *bones = vec![t3, fx.leg];
    }
    add(&mut doc, &fx, tid(), t);
    // A repeated bone sneaks in behind the command layer's back.
    if let Constraint::Transform { bones, .. } =
        sk(&mut doc, &fx).constraints.get_mut(&tid()).unwrap()
    {
        bones.push(t3);
    }
    assert!(has(&doc, Severity::Error, "twice"));
    // The second chain bone and `t3` vanish.
    sk(&mut doc, &fx).bones.remove(&t2);
    sk(&mut doc, &fx).bones.remove(&t3);
    assert!(has(&doc, Severity::Error, "missing bone"));
    repair_and_undo(&mut doc);
    let s = &doc.skeletons[&fx.sk];
    match (&s.constraints[&fid()], &s.constraints[&tid()]) {
        (Constraint::Fabrik { chain, .. }, Constraint::Transform { bones, .. }) => {
            assert_eq!(chain, &vec![t1]);
            assert_eq!(bones, &vec![fx.leg]);
        }
        c => panic!("{c:?}"),
    }
    // A target that vanished has no repair: the problem stays for the user.
    sk(&mut doc, &fx).bones.remove(&fx.hand);
    assert!(has(&doc, Severity::Error, "missing bone"));
    assert!(
        check_document(&doc)
            .iter()
            .any(|p| p.severity == Severity::Error && p.repair.is_none())
    );
}

#[test]
fn constraint_order_problems_are_reported_and_repaired() {
    let (mut doc, fx) = fixture();
    // A transform that copies the foot, which the leg IK (ik2) drives.
    let mut t = transform(&fx);
    if let Constraint::Transform { target_bone, .. } = &mut t {
        *target_bone = fx.shin;
    }
    add(&mut doc, &fx, tid(), t);
    // Appended last: after ik2, as it should be.
    assert!(
        check_document(&doc).is_empty(),
        "{:?}",
        check_document(&doc)
    );
    // Evaluated first: warned, and repaired by reordering.
    let first = vec![tid(), fx.ik2, fx.ik1];
    must(
        &mut doc,
        Command::SetConstraintOrder {
            skeleton: fx.sk,
            order: first,
        },
    );
    assert!(has(&doc, Severity::Warning, "before one that drives"));
    let mut ids = IdGen::seeded(2);
    let cmd = repair_all(&doc, &mut ids).expect("reorder repair");
    doc.apply(cmd).unwrap();
    assert!(check_document(&doc).is_empty());
    let order = &doc.skeletons[&fx.sk].constraint_order;
    let pos = |c| order.iter().position(|x| *x == c).unwrap();
    assert!(pos(fx.ik2) < pos(tid()));
    // Duplicates and strays in the order are errors with a repair.
    sk(&mut doc, &fx).constraint_order = vec![tid(), tid(), ConstraintId::from_u64(5)];
    assert!(has(&doc, Severity::Error, "permutation"));
    repair_and_undo(&mut doc);
    assert_eq!(doc.skeletons[&fx.sk].constraint_order.len(), 3);
    // Two constraints that read what the other drives cannot be ordered: warned, no repair.
    let a = ConstraintId::from_u64(710);
    let c = ConstraintId::from_u64(711);
    add(
        &mut doc,
        &fx,
        a,
        Constraint::Transform {
            name: "a".into(),
            bones: vec![fx.arm],
            target_bone: fx.foot,
            mix: TransformChannels::ONE,
            offset: TransformChannels::ZERO,
            local: false,
        },
    );
    add(
        &mut doc,
        &fx,
        c,
        Constraint::Transform {
            name: "c".into(),
            bones: vec![fx.foot],
            target_bone: fx.arm,
            mix: TransformChannels::ONE,
            offset: TransformChannels::ZERO,
            local: false,
        },
    );
    assert!(has(&doc, Severity::Warning, "cycle"));
    let mut ids = IdGen::seeded(3);
    assert!(repair_all(&doc, &mut ids).is_none());
}

#[test]
fn keyed_mix_of_a_changed_constraint_is_reported_and_dropped() {
    let (mut doc, fx) = fixture();
    add(&mut doc, &fx, fid(), fabrik(&fx));
    must(
        &mut doc,
        Command::SetKeyframe {
            clip: fx.clip,
            target: TrackTarget::ConstraintMix(fid(), ConstraintChannel::Mix),
            key: key(0, 1.0),
        },
    );
    assert!(
        check_document(&doc)
            .iter()
            .all(|p| p.severity != Severity::Error)
    );
    // The constraint became a transform behind the command layer's back.
    *sk(&mut doc, &fx).constraints.get_mut(&fid()).unwrap() = transform(&fx);
    assert!(has(&doc, Severity::Error, "does not exist"));
    repair_and_undo(&mut doc);
    assert!(
        !doc.clips[&fx.clip]
            .tracks
            .contains_key(&TrackTarget::ConstraintMix(fid(), ConstraintChannel::Mix))
    );
}

#[test]
fn mask_and_collection_problems_are_reported_and_repaired() {
    let (mut doc, fx) = fixture();
    must(
        &mut doc,
        Command::AddBoneMask {
            skeleton: fx.sk,
            id: mid(),
            mask: mask(&fx),
        },
    );
    sk(&mut doc, &fx).bones.remove(&fx.extra);
    assert!(has(&doc, Severity::Error, "bone mask"));
    repair_and_undo(&mut doc);
    assert_eq!(doc.skeletons[&fx.sk].masks[&mid()].bones, [fx.arm].into());
    // Bones in collections the skeleton does not list: a warning that adds them to the list.
    sk(&mut doc, &fx)
        .bones
        .get_mut(&fx.arm)
        .unwrap()
        .collections = ["arms".to_string()].into();
    assert!(has(&doc, Severity::Warning, "does not list"));
    let mut ids = IdGen::seeded(4);
    let cmd = repair_all(&doc, &mut ids).unwrap();
    doc.apply(cmd).unwrap();
    assert!(
        check_document(&doc).is_empty(),
        "{:?}",
        check_document(&doc)
    );
    assert_eq!(doc.skeletons[&fx.sk].bone_collections, vec![coll("arms")]);
    // A duplicated name is an error with a repair.
    sk(&mut doc, &fx).bone_collections.push(coll("arms"));
    assert!(has(&doc, Severity::Error, "share a name"));
    repair_and_undo(&mut doc);
    assert_eq!(doc.skeletons[&fx.sk].bone_collections.len(), 1);
    // Duplicate mask ids across skeletons are errors.
    let other = Skeleton::new_2d("o", b(300), SkinId::from_u64(301));
    must(
        &mut doc,
        Command::AddSkeleton {
            id: SkeletonId::from_u64(3),
            skeleton: other,
        },
    );
    doc.skeletons
        .get_mut(&SkeletonId::from_u64(3))
        .unwrap()
        .masks
        .insert(mid(), BoneMask::new("dup", []));
    assert!(has(&doc, Severity::Error, "duplicate bone mask id"));
}

// ---------------------------------------------------------------- serialization

#[test]
fn constraints_masks_and_collections_round_trip_through_ron() {
    let (mut doc, fx) = fixture();
    add(&mut doc, &fx, fid(), fabrik(&fx));
    add(&mut doc, &fx, tid(), transform(&fx));
    must(
        &mut doc,
        Command::AddBoneMask {
            skeleton: fx.sk,
            id: mid(),
            mask: mask(&fx),
        },
    );
    must(
        &mut doc,
        Command::AddBoneCollection {
            skeleton: fx.sk,
            index: 0,
            collection: BoneCollection {
                name: "hidden".into(),
                visible: false,
            },
        },
    );
    must(
        &mut doc,
        Command::SetKeyframe {
            clip: fx.clip,
            target: TrackTarget::ConstraintMix(fid(), ConstraintChannel::Mix),
            key: key(0, 0.25),
        },
    );
    let text = ron::to_string(&doc).unwrap();
    let back: Document = ron::from_str(&text).unwrap();
    assert_eq!(back, doc);
    assert_eq!(ron::to_string(&back).unwrap(), text, "stable bytes");
}

#[test]
fn older_skeletons_without_the_new_fields_still_load() {
    // A default skeleton writes neither field, so files from before the fields are unchanged.
    let (doc, fx) = fixture();
    let text = ron::to_string(&doc.skeletons[&fx.sk]).unwrap();
    assert!(
        !text.contains("masks") && !text.contains("bone_collections"),
        "{text}"
    );
    let back: Skeleton = ron::from_str(&text).unwrap();
    assert!(back.masks.is_empty() && back.bone_collections.is_empty());
    assert_eq!(back, doc.skeletons[&fx.sk]);
    // A FABRIK without `stretch` (written before the flag existed) loads with it off.
    let c: Constraint = ron::from_str(
        r#"Fabrik(name:"t",chain:["000000000000000b"],target_bone:"000000000000000d",iterations:4,tolerance:0.5,mix:1.0)"#,
    )
    .unwrap();
    assert!(matches!(
        c,
        Constraint::Fabrik {
            stretch: false,
            iterations: 4,
            ..
        }
    ));
    // A transform constraint without `offset` and `local`.
    let c: Constraint = ron::from_str(
        r#"Transform(name:"t",bones:["000000000000000b"],target_bone:"000000000000000d",mix:(rotation:1.0,x:1.0,y:1.0,scale_x:1.0,scale_y:1.0,shear_y:1.0))"#,
    )
    .unwrap();
    assert!(matches!(c, Constraint::Transform { local: false, .. }));
    // A collection without `visible` is visible.
    let c: BoneCollection = ron::from_str(r#"(name:"x")"#).unwrap();
    assert!(c.visible);
}

fn flags_key(t: i64) -> KeyValue {
    KeyValue::Flags(Keyframe::stepped(
        petunia_core::time::Ticks(t),
        IkFlags {
            bend_positive: true,
            compress: false,
            stretch: true,
        },
    ))
}

#[test]
fn constraint_tracks_are_restricted_to_the_constraint_kind() {
    let (mut doc, fx) = fixture();
    add(&mut doc, &fx, fid(), fabrik(&fx));
    add(&mut doc, &fx, tid(), transform(&fx));
    for target in [
        TrackTarget::IkMix(fid()),
        TrackTarget::IkSoftness(fid()),
        TrackTarget::IkMix(tid()),
        TrackTarget::IkSoftness(tid()),
        TrackTarget::IkFlags(tid()),
        TrackTarget::ConstraintMix(fid(), ConstraintChannel::Rotate),
        TrackTarget::ConstraintMix(tid(), ConstraintChannel::Mix),
    ] {
        let e = err(
            &mut doc,
            Command::SetKeyframe {
                clip: fx.clip,
                target: target.clone(),
                key: if matches!(target, TrackTarget::IkFlags(_)) {
                    flags_key(0)
                } else {
                    key(0, 1.0)
                },
            },
        );
        assert!(matches!(e, CommandError::NotFound(_)), "{target:?}: {e:?}");
    }
    // The valid combinations still work (FABRIK keeps its stretch flag keyable).
    must(
        &mut doc,
        Command::SetKeyframe {
            clip: fx.clip,
            target: TrackTarget::IkFlags(fid()),
            key: flags_key(0),
        },
    );
    must(
        &mut doc,
        Command::SetKeyframe {
            clip: fx.clip,
            target: TrackTarget::ConstraintMix(tid(), ConstraintChannel::Rotate),
            key: key(0, 0.5),
        },
    );
}

#[test]
fn compile_clip_rejects_constraint_tracks_of_the_wrong_kind() {
    let (mut doc, fx) = fixture();
    add(&mut doc, &fx, fid(), fabrik(&fx));
    add(&mut doc, &fx, tid(), transform(&fx));
    let rig = compile_rig(&doc.skeletons[&fx.sk]).unwrap();
    let base = doc.clips[&fx.clip].clone();
    let ramp = || Track::Scalar(vec![Keyframe::linear(petunia_core::time::Ticks(0), 1.0)]);
    for target in [
        TrackTarget::IkMix(fid()),
        TrackTarget::IkSoftness(fid()),
        TrackTarget::IkMix(tid()),
    ] {
        let mut clip = base.clone();
        clip.tracks.insert(target.clone(), ramp());
        assert!(
            matches!(
                compile_clip(&rig, &clip),
                Err(petunia_core::runtime::CompileError::UnknownTarget(_))
            ),
            "{target:?}"
        );
    }
    let mut clip = base;
    clip.tracks.insert(
        TrackTarget::ConstraintMix(fid(), ConstraintChannel::Mix),
        ramp(),
    );
    clip.tracks.insert(
        TrackTarget::ConstraintMix(tid(), ConstraintChannel::X),
        ramp(),
    );
    compile_clip(&rig, &clip).unwrap();
}

#[test]
fn set_bone_collections_rejects_unlisted_names() {
    let (mut doc, fx) = fixture();
    let e = err(
        &mut doc,
        Command::SetBoneCollections {
            skeleton: fx.sk,
            bone: fx.arm,
            collections: ["nowhere".to_string()].into(),
        },
    );
    assert!(matches!(e, CommandError::NotFound(_)), "{e:?}");
}
