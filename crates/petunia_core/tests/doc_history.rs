#![cfg(feature = "authoring")]
mod doc_common;
use doc_common::*;
use petunia_core::clip::*;
use petunia_core::doc::*;
use petunia_core::id::*;
use petunia_core::math::*;
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;

fn rest(x: f32) -> LocalTransform {
    LocalTransform::D2(Transform2D::from_xy(x, 0.0))
}

#[test]
fn execute_undo_redo_reproduces_ids() {
    let (mut doc, f) = fixture();
    let orig = doc.clone();
    let mut h = CommandHistory::new();
    let mut ids = IdGen::seeded(7);
    let id: BoneId = ids.mint();
    let cmd = Command::AddBone {
        skeleton: f.sk,
        id,
        bone: Bone::new_2d("n", Some(f.root), Transform2D::IDENTITY, 1.0),
    };
    h.execute(&mut doc, cmd).unwrap();
    let after = doc.clone();
    assert!(doc.skeletons[&f.sk].bones.contains_key(&id));
    h.undo(&mut doc).unwrap();
    assert_eq!(doc, orig);
    h.redo(&mut doc).unwrap();
    assert_eq!(doc, after);
    assert_eq!(ron_of(&doc), ron_of(&after));
    assert!(h.undo(&mut doc).is_some());
    assert!(h.undo(&mut doc).is_none());
    assert!(h.redo(&mut doc).is_some());
    assert!(h.redo(&mut doc).is_none());
}

#[test]
fn failed_execute_leaves_history_alone() {
    let (mut doc, f) = fixture();
    let mut h = CommandHistory::new();
    assert!(
        h.execute(
            &mut doc,
            Command::RemoveBone {
                skeleton: f.sk,
                bone: f.arm
            }
        )
        .is_err()
    );
    assert!(h.undo(&mut doc).is_none());
    assert!(!h.is_dirty());
}

#[test]
fn drag_transaction_commits_as_one_undo_step_and_coalesces() {
    let (mut doc, f) = fixture();
    let orig = doc.clone();
    let mut h = CommandHistory::new();
    h.begin_transaction("drag");
    for i in 1..=10 {
        h.push_to_transaction(
            &mut doc,
            Command::SetBoneRest {
                skeleton: f.sk,
                bone: f.arm,
                rest: rest(i as f32),
            },
        )
        .unwrap();
    }
    h.push_to_transaction(
        &mut doc,
        Command::SetBoneLength {
            skeleton: f.sk,
            bone: f.arm,
            length: 3.0,
        },
    )
    .unwrap();
    for i in 1..=3 {
        h.push_to_transaction(
            &mut doc,
            Command::SetBoneLength {
                skeleton: f.sk,
                bone: f.arm,
                length: 3.0 + i as f32,
            },
        )
        .unwrap();
    }
    assert!(h.is_dirty());
    h.commit_transaction();
    let after = doc.clone();
    // one undo step
    h.undo(&mut doc).unwrap();
    assert_eq!(doc, orig);
    assert_eq!(ron_of(&doc), ron_of(&orig));
    assert!(h.undo(&mut doc).is_none());
    h.redo(&mut doc).unwrap();
    assert_eq!(doc, after);
    assert_eq!(doc.skeletons[&f.sk].bones[&f.arm].length, 6.0);
}

#[test]
fn coalescing_merges_to_two_ops() {
    let (mut doc, f) = fixture();
    let mut h = CommandHistory::new();
    h.begin_transaction("drag");
    for i in 1..=5 {
        h.push_to_transaction(
            &mut doc,
            Command::SetBoneRest {
                skeleton: f.sk,
                bone: f.arm,
                rest: rest(i as f32),
            },
        )
        .unwrap();
    }
    h.push_to_transaction(
        &mut doc,
        Command::RenameBone {
            skeleton: f.sk,
            bone: f.arm,
            name: "z".into(),
        },
    )
    .unwrap();
    h.commit_transaction();
    // undo, then inspect the redo forward through the journal
    h.take_journal_events();
    h.undo(&mut doc).unwrap();
    h.redo(&mut doc).unwrap();
    let ev = h.take_journal_events();
    let HistoryEvent::Redo(Command::Transaction { ops, .. }) = &ev[1] else {
        panic!("{ev:?}")
    };
    assert_eq!(ops.len(), 2);
    assert_eq!(
        ops[0],
        Command::SetBoneRest {
            skeleton: f.sk,
            bone: f.arm,
            rest: rest(5.0)
        }
    );
    let HistoryEvent::Undo(Command::Transaction { ops, .. }) = &ev[0] else {
        panic!()
    };
    // first inverse kept: the original rest transform
    let Command::RestoreBone {
        bone: Some(orig), ..
    } = &ops[1]
    else {
        panic!("{:?}", ops[1])
    };
    assert_eq!(
        orig.rest,
        LocalTransform::D2(Transform2D::from_xy(5.0, 0.0))
    );
}

#[test]
fn cancel_restores_exact_state_without_touching_history() {
    let (mut doc, f) = fixture();
    let mut h = CommandHistory::new();
    h.execute(
        &mut doc,
        Command::SetBoneLength {
            skeleton: f.sk,
            bone: f.arm,
            length: 2.0,
        },
    )
    .unwrap();
    h.mark_saved();
    let before = doc.clone();
    let before_ron = ron_of(&doc);
    h.begin_transaction("drag");
    h.push_to_transaction(
        &mut doc,
        Command::SetBoneRest {
            skeleton: f.sk,
            bone: f.arm,
            rest: rest(40.0),
        },
    )
    .unwrap();
    h.push_to_transaction(
        &mut doc,
        Command::RemoveKeyframe {
            clip: f.clip,
            target: TrackTarget::BoneRotation(f.arm),
            time: Ticks(0),
        },
    )
    .unwrap();
    h.push_to_transaction(
        &mut doc,
        Command::RenameSlot {
            skeleton: f.sk,
            slot: f.body,
            name: "q".into(),
        },
    )
    .unwrap();
    assert!(h.is_dirty());
    let dirty = h.cancel_transaction(&mut doc).unwrap();
    assert!(!dirty.is_empty());
    assert_eq!(doc, before);
    assert_eq!(ron_of(&doc), before_ron);
    assert!(!h.is_dirty());
    assert!(!h.in_transaction());
    // undo history is untouched: exactly one step
    h.undo(&mut doc).unwrap();
    assert!(h.undo(&mut doc).is_none());
}

#[test]
fn failed_op_inside_transaction_is_not_recorded() {
    let (mut doc, f) = fixture();
    let mut h = CommandHistory::new();
    h.begin_transaction("t");
    h.push_to_transaction(
        &mut doc,
        Command::SetBoneLength {
            skeleton: f.sk,
            bone: f.arm,
            length: 2.0,
        },
    )
    .unwrap();
    assert!(
        h.push_to_transaction(
            &mut doc,
            Command::SetBoneLength {
                skeleton: f.sk,
                bone: f.arm,
                length: f32::NAN
            }
        )
        .is_err()
    );
    h.commit_transaction();
    assert_eq!(doc.skeletons[&f.sk].bones[&f.arm].length, 2.0);
    h.undo(&mut doc).unwrap();
    assert_eq!(doc.skeletons[&f.sk].bones[&f.arm].length, 10.0);
}

#[test]
fn transaction_rollback_mid_failure_leaves_document_unchanged() {
    let (mut doc, f) = fixture();
    let orig = doc.clone();
    let before = ron_of(&doc);
    let tx = Command::Transaction {
        label: "bad".into(),
        ops: vec![
            Command::RenameBone {
                skeleton: f.sk,
                bone: f.arm,
                name: "x".into(),
            },
            Command::RemoveTrack {
                clip: f.clip,
                target: TrackTarget::BoneX(f.extra),
            },
            Command::RemoveSlot {
                skeleton: f.sk,
                slot: f.spare,
            },
            Command::RemoveLayerGroup {
                skeleton: f.sk,
                group: f.empty_group,
            },
            Command::SetKeyframe {
                clip: f.clip,
                target: TrackTarget::BoneX(f.arm),
                key: key(0, 1.0),
            },
            Command::RemoveBone {
                skeleton: f.sk,
                bone: f.arm,
            }, // fails: still referenced
            Command::RenameBone {
                skeleton: f.sk,
                bone: f.arm,
                name: "never".into(),
            },
        ],
    };
    let e = doc.apply(tx.clone()).unwrap_err();
    let CommandError::InTransaction { index, error } = e else {
        panic!("{e}")
    };
    assert_eq!(index, 5);
    assert!(matches!(*error, CommandError::StillReferenced(_)));
    assert_eq!(doc, orig);
    assert_eq!(ron_of(&doc), before);
    // through the history too
    let mut h = CommandHistory::new();
    assert!(h.execute(&mut doc, tx).is_err());
    assert_eq!(doc, orig);
    assert!(h.undo(&mut doc).is_none());
}

#[test]
fn save_point_tracking() {
    let (mut doc, f) = fixture();
    let mut h = CommandHistory::new();
    let len = |d: &mut Document, h: &mut CommandHistory, v: f32| {
        h.execute(
            d,
            Command::SetBoneLength {
                skeleton: f.sk,
                bone: f.arm,
                length: v,
            },
        )
        .unwrap();
    };
    assert!(!h.is_dirty());
    len(&mut doc, &mut h, 1.0);
    assert!(h.is_dirty());
    h.undo(&mut doc);
    assert!(!h.is_dirty());
    h.redo(&mut doc);
    h.mark_saved();
    assert!(!h.is_dirty());
    len(&mut doc, &mut h, 2.0);
    assert!(h.is_dirty());
    h.undo(&mut doc);
    assert!(!h.is_dirty());
    h.undo(&mut doc);
    assert!(h.is_dirty());
    h.redo(&mut doc);
    assert!(!h.is_dirty());
    // undo past the save point, then new work discards the branch holding it
    h.undo(&mut doc);
    assert!(h.is_dirty());
    len(&mut doc, &mut h, 3.0);
    assert!(h.is_dirty());
    h.undo(&mut doc);
    assert!(h.is_dirty(), "save point is unreachable");
    h.redo(&mut doc);
    assert!(h.is_dirty());
    h.mark_saved();
    assert!(!h.is_dirty());
    // an open drag makes the document dirty
    h.begin_transaction("d");
    h.push_to_transaction(
        &mut doc,
        Command::SetBoneLength {
            skeleton: f.sk,
            bone: f.arm,
            length: 4.0,
        },
    )
    .unwrap();
    assert!(h.is_dirty());
    h.cancel_transaction(&mut doc).unwrap();
    assert!(!h.is_dirty());
}

#[test]
fn journal_events_replay_to_live_state() {
    let (base, f) = fixture();
    let mut doc = base.clone();
    let mut h = CommandHistory::new();
    h.execute(
        &mut doc,
        Command::SetBoneLength {
            skeleton: f.sk,
            bone: f.arm,
            length: 2.0,
        },
    )
    .unwrap();
    h.begin_transaction("drag");
    h.push_to_transaction(
        &mut doc,
        Command::SetBoneRest {
            skeleton: f.sk,
            bone: f.arm,
            rest: rest(9.0),
        },
    )
    .unwrap();
    h.push_to_transaction(
        &mut doc,
        Command::SetBoneRest {
            skeleton: f.sk,
            bone: f.arm,
            rest: rest(10.0),
        },
    )
    .unwrap();
    h.cancel_transaction(&mut doc).unwrap();
    h.execute(
        &mut doc,
        Command::RenameSlot {
            skeleton: f.sk,
            slot: f.body,
            name: "n".into(),
        },
    )
    .unwrap();
    h.undo(&mut doc);
    h.redo(&mut doc);
    h.begin_transaction("drag2");
    h.push_to_transaction(
        &mut doc,
        Command::SetBoneRest {
            skeleton: f.sk,
            bone: f.arm,
            rest: rest(1.0),
        },
    )
    .unwrap();
    h.commit_transaction();
    h.undo(&mut doc);
    let events = h.take_journal_events();
    assert!(h.take_journal_events().is_empty());
    assert!(matches!(events[0], HistoryEvent::Execute(_)));
    assert!(events.iter().any(|e| matches!(e, HistoryEvent::Undo(_))));
    assert!(events.iter().any(|e| matches!(e, HistoryEvent::Redo(_))));
    let mut replay = base;
    for e in &events {
        replay.apply(e.command().clone()).unwrap();
    }
    assert_eq!(replay, doc);
    assert_eq!(ron_of(&replay), ron_of(&doc));
}
