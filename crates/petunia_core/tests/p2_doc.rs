//! P2 authoring commands: meshes, weights, bind pose, clipping, events, deform keys, and the
//! validation and repair rules that go with them.
#![cfg(feature = "authoring")]
mod doc_common;
use doc_common::*;
use glam::{Affine2, Vec2};
use petunia_core::clip::*;
use petunia_core::doc::*;
use petunia_core::id::*;
use petunia_core::math::*;
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;

fn quad(fx: &Fx, weights: Vec<VertexWeights>, bind: Option<MeshBind>) -> Attachment {
    Attachment::Mesh {
        asset: fx.asset,
        region: Some([0, 0, 8, 8]),
        vertices: vec![
            Vec2::new(0.0, 0.0),
            Vec2::new(8.0, 0.0),
            Vec2::new(8.0, -8.0),
            Vec2::new(0.0, -8.0),
        ],
        uvs: vec![
            Vec2::new(0.0, 0.0),
            Vec2::new(1.0, 0.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(0.0, 1.0),
        ],
        indices: vec![0, 1, 2, 0, 2, 3],
        hull: 4,
        weights,
        bind,
        local_transform: Transform2D::IDENTITY,
        import: None,
    }
}

fn att() -> AttachmentId {
    AttachmentId::from_u64(500)
}

fn rest_bind(doc: &Document, fx: &Fx) -> MeshBind {
    doc.skeletons[&fx.sk].bind_at_rest(fx.root, [fx.root, fx.arm])
}

fn set_mesh(doc: &mut Document, fx: &Fx, m: Attachment) {
    must(
        doc,
        Command::SetAttachment {
            skeleton: fx.sk,
            skin: fx.skin,
            slot: fx.spare,
            attachment: att(),
            payload: Some(m),
        },
    );
}

/// The fixture plus an unweighted mesh on `spare` with a rest bind pose.
fn with_mesh() -> (Document, Fx) {
    let (mut doc, fx) = fixture();
    let bind = rest_bind(&doc, &fx);
    set_mesh(&mut doc, &fx, quad(&fx, vec![], Some(bind)));
    (doc, fx)
}

fn mesh_of(doc: &Document, fx: &Fx) -> Attachment {
    doc.skeletons[&fx.sk].skins[&fx.skin].attachments[&(fx.spare, att())].clone()
}

fn weights_of(doc: &Document, fx: &Fx) -> Vec<VertexWeights> {
    match mesh_of(doc, fx) {
        Attachment::Mesh { weights, .. } => weights,
        _ => panic!("not a mesh"),
    }
}

fn set_w(fx: &Fx, changes: Vec<(u32, VertexWeights)>) -> Command {
    Command::SetWeights {
        skeleton: fx.sk,
        skin: fx.skin,
        slot: fx.spare,
        attachment: att(),
        changes,
    }
}

fn vw(v: &[(BoneId, f32)]) -> VertexWeights {
    VertexWeights(v.to_vec())
}

/// Apply, check the inverse restores the document exactly, and that the inverse's inverse
/// re-applies the command.
fn roundtrip(orig: &Document, cmd: Command) -> Command {
    let mut doc = orig.clone();
    let applied = doc.apply(cmd.clone()).expect("apply");
    assert_ne!(&doc, orig, "command changed nothing");
    assert!(!applied.dirty.is_empty());
    let after = doc.clone();
    let inv = doc.apply(applied.inverse.clone()).expect("inverse");
    assert_eq!(&doc, orig, "inverse did not restore");
    assert_eq!(ron_of(&doc), ron_of(orig));
    doc.apply(inv.inverse).expect("redo");
    assert_eq!(doc, after, "inverse of inverse differs");
    applied.inverse
}

// ---------------------------------------------------------------- vertex weights

#[test]
fn vertex_weights_normalize() {
    let (a, b, c) = (b(1), b(2), b(3));
    let w = VertexWeights(vec![(c, 2.0), (a, 1.0), (b, 0.0), (a, 1.0), (c, -1.0)]);
    let n = w.normalized();
    // a merged to 2, c 2 (the negative one dropped), b dropped; sorted by id; sum 1
    assert_eq!(n.0, vec![(a, 0.5), (c, 0.5)]);
    assert!(n.is_canonical());
    assert!(!w.is_canonical());
    assert_eq!(VertexWeights(vec![(a, 0.0)]).normalized().0, vec![]);
    assert_eq!(VertexWeights(vec![(a, f32::NAN)]).normalized().0, vec![]);
    assert!(VertexWeights::default().is_canonical());
    // already canonical stays bit-identical
    assert_eq!(n.normalized(), n);
}

// ---------------------------------------------------------------- attachments

#[test]
fn set_attachment_mesh_and_hitbox_round_trip() {
    let (orig, fx) = fixture();
    roundtrip(
        &orig,
        Command::SetAttachment {
            skeleton: fx.sk,
            skin: fx.skin,
            slot: fx.spare,
            attachment: att(),
            payload: Some(quad(&fx, vec![], None)),
        },
    );
    roundtrip(
        &orig,
        Command::SetAttachment {
            skeleton: fx.sk,
            skin: fx.skin,
            slot: fx.spare,
            attachment: att(),
            payload: Some(Attachment::Hitbox {
                name: "hurt".into(),
                points: vec![Vec2::ZERO, Vec2::X, Vec2::Y],
                import: None,
            }),
        },
    );
    // removal too
    let (doc, fx) = with_mesh();
    roundtrip(
        &doc,
        Command::SetAttachment {
            skeleton: fx.sk,
            skin: fx.skin,
            slot: fx.spare,
            attachment: att(),
            payload: None,
        },
    );
}

#[test]
fn malformed_meshes_are_rejected() {
    let (mut doc, fx) = fixture();
    let ok = quad(&fx, vec![], None);
    let try_set = |doc: &mut Document, m: Attachment| {
        doc.apply(Command::SetAttachment {
            skeleton: fx.sk,
            skin: fx.skin,
            slot: fx.spare,
            attachment: att(),
            payload: Some(m),
        })
    };
    let Attachment::Mesh { .. } = &ok else {
        unreachable!()
    };
    let mut bad = ok.clone();
    if let Attachment::Mesh { indices, .. } = &mut bad {
        indices[5] = 9;
    }
    assert!(matches!(
        try_set(&mut doc, bad),
        Err(CommandError::Invalid(m)) if m.contains("index")
    ));
    let mut bad = ok.clone();
    if let Attachment::Mesh { uvs, .. } = &mut bad {
        uvs.pop();
    }
    assert!(matches!(
        try_set(&mut doc, bad),
        Err(CommandError::Invalid(m)) if m.contains("uvs")
    ));
    let mut bad = ok.clone();
    if let Attachment::Mesh { indices, .. } = &mut bad {
        indices.pop();
    }
    assert!(try_set(&mut doc, bad).is_err());
    let mut bad = ok.clone();
    if let Attachment::Mesh { hull, .. } = &mut bad {
        *hull = 7;
    }
    assert!(try_set(&mut doc, bad).is_err());
    let mut bad = ok.clone();
    if let Attachment::Mesh { vertices, .. } = &mut bad {
        vertices[0].x = f32::NAN;
    }
    assert!(try_set(&mut doc, bad).is_err());
    let mut bad = ok.clone();
    if let Attachment::Mesh { weights, .. } = &mut bad {
        *weights = vec![VertexWeights::default(); 3];
    }
    assert!(try_set(&mut doc, bad).is_err());
    // weights need real bones with a bind pose
    let mut bad = ok.clone();
    if let Attachment::Mesh { weights, .. } = &mut bad {
        *weights = vec![vw(&[(fx.root, 1.0)]); 4];
    }
    assert!(matches!(
        try_set(&mut doc, bad.clone()),
        Err(CommandError::Invalid(m)) if m.contains("bind")
    ));
    if let Attachment::Mesh { bind, .. } = &mut bad {
        *bind = Some(rest_bind(&doc, &fx));
    }
    let mut ghost = bad.clone();
    if let Attachment::Mesh { weights, .. } = &mut ghost {
        weights[2] = vw(&[(b(9999), 1.0)]);
    }
    assert!(matches!(
        try_set(&mut doc, ghost),
        Err(CommandError::NotFound(_))
    ));
    // a missing asset is rejected like for sprites
    let mut bad = ok.clone();
    if let Attachment::Mesh { asset, .. } = &mut bad {
        *asset = AssetId::from_u64(7777);
    }
    assert!(matches!(
        try_set(&mut doc, bad),
        Err(CommandError::NotFound(_))
    ));
    // the document never changed
    assert!(
        !doc.skeletons[&fx.sk].skins[&fx.skin]
            .attachments
            .contains_key(&(fx.spare, att()))
    );
    // and the good one still goes in, with weights normalized by the command
    let mut good = bad_free(&ok);
    if let Attachment::Mesh { weights, bind, .. } = &mut good {
        *bind = Some(rest_bind(&doc, &fx));
        *weights = vec![vw(&[(fx.arm, 3.0), (fx.root, 1.0)]); 4];
    }
    try_set(&mut doc, good).unwrap();
    assert_eq!(
        weights_of(&doc, &fx)[0],
        vw(&[(fx.root, 0.25), (fx.arm, 0.75)])
    );
}

fn bad_free(a: &Attachment) -> Attachment {
    a.clone()
}

#[test]
fn asset_in_use_by_a_mesh_cannot_be_removed() {
    let (mut doc, fx) = with_mesh();
    let r = doc.apply(Command::SetAsset {
        id: fx.asset,
        asset: None,
    });
    assert!(matches!(r, Err(CommandError::StillReferenced(_))));
}

// ---------------------------------------------------------------- SetMeshBind

#[test]
fn set_mesh_bind_round_trip() {
    let (doc, fx) = with_mesh();
    let mut bind = rest_bind(&doc, &fx);
    bind.slot_bone_world = Affine2::from_translation(Vec2::new(3.0, 4.0));
    roundtrip(
        &doc,
        Command::SetMeshBind {
            skeleton: fx.sk,
            skin: fx.skin,
            slot: fx.spare,
            attachment: att(),
            bind: Some(bind),
        },
    );
    roundtrip(
        &doc,
        Command::SetMeshBind {
            skeleton: fx.sk,
            skin: fx.skin,
            slot: fx.spare,
            attachment: att(),
            bind: None,
        },
    );
}

#[test]
fn set_mesh_bind_validation() {
    let (mut doc, fx) = with_mesh();
    let cmd = |bind| Command::SetMeshBind {
        skeleton: fx.sk,
        skin: fx.skin,
        slot: fx.spare,
        attachment: att(),
        bind,
    };
    let mut nan = rest_bind(&doc, &fx);
    nan.slot_bone_world = Affine2::from_translation(Vec2::new(f32::NAN, 0.0));
    assert!(matches!(
        doc.apply(cmd(Some(nan))),
        Err(CommandError::NonFinite(_))
    ));
    let mut ghost = rest_bind(&doc, &fx);
    ghost.inverse_binds.insert(b(4242), Affine2::IDENTITY);
    assert!(matches!(
        doc.apply(cmd(Some(ghost))),
        Err(CommandError::NotFound(_))
    ));
    // not a mesh
    let r = doc.apply(Command::SetMeshBind {
        skeleton: fx.sk,
        skin: fx.skin,
        slot: fx.body,
        attachment: fx.att_body,
        bind: None,
    });
    assert!(matches!(r, Err(CommandError::NotFound(_))));
    // cannot drop the bind of a weighted bone
    must(&mut doc, set_w(&fx, vec![(0, vw(&[(fx.arm, 1.0)]))]));
    let mut only_root = rest_bind(&doc, &fx);
    only_root.inverse_binds.remove(&fx.arm);
    assert!(matches!(
        doc.apply(cmd(Some(only_root))),
        Err(CommandError::Invalid(_))
    ));
    assert!(matches!(
        doc.apply(cmd(None)),
        Err(CommandError::Invalid(_))
    ));
}

// ---------------------------------------------------------------- SetWeights

#[test]
fn set_weights_round_trip_and_inverse_shape() {
    let (mut doc, fx) = with_mesh();
    // Unweighted -> weighted: the inverse restores the whole payload.
    let first = set_w(
        &fx,
        vec![
            (1, vw(&[(fx.root, 0.5), (fx.arm, 0.5)])),
            (2, vw(&[(fx.arm, 1.0)])),
        ],
    );
    let inv = roundtrip(&doc, first.clone());
    assert!(matches!(inv, Command::RestoreAttachment { .. }));
    must(&mut doc, first);
    assert_eq!(weights_of(&doc, &fx).len(), 4);
    assert_eq!(weights_of(&doc, &fx)[0], VertexWeights::default());
    // Weighted -> weighted: the inverse is a SetWeights holding the previous weights.
    let second = set_w(
        &fx,
        vec![(1, vw(&[(fx.root, 1.0)])), (3, vw(&[(fx.arm, 1.0)]))],
    );
    let inv = roundtrip(&doc, second);
    assert_eq!(
        inv,
        set_w(
            &fx,
            vec![
                (1, vw(&[(fx.root, 0.5), (fx.arm, 0.5)])),
                (3, VertexWeights::default())
            ]
        )
    );
}

#[test]
fn set_weights_normalizes_and_canonicalizes() {
    let (mut doc, fx) = with_mesh();
    let (lo, hi) = if fx.root < fx.arm {
        (fx.root, fx.arm)
    } else {
        (fx.arm, fx.root)
    };
    must(
        &mut doc,
        set_w(
            &fx,
            vec![
                // unsorted, duplicated, zero and unnormalized
                (0, vw(&[(hi, 3.0), (lo, 0.0), (hi, 1.0), (lo, 4.0)])),
                // later entry for the same vertex wins
                (1, vw(&[(lo, 1.0)])),
                (1, vw(&[(hi, 2.0)])),
                // all zero -> empty (follows the slot bone)
                (2, vw(&[(lo, 0.0)])),
            ],
        ),
    );
    let w = weights_of(&doc, &fx);
    assert_eq!(w[0], vw(&[(lo, 0.5), (hi, 0.5)]));
    assert_eq!(w[1], vw(&[(hi, 1.0)]));
    assert_eq!(w[2], VertexWeights::default());
    assert!(w.iter().all(|w| w.is_canonical()));
}

#[test]
fn set_weights_rejections_leave_the_document_alone() {
    let (mut doc, fx) = with_mesh();
    let before = doc.clone();
    let ok = vw(&[(fx.root, 1.0)]);
    let cases: Vec<(Command, &str)> = vec![
        (set_w(&fx, vec![(4, ok.clone())]), "vertex out of range"),
        (set_w(&fx, vec![(0, vw(&[(b(4242), 1.0)]))]), "unknown bone"),
        (
            set_w(&fx, vec![(0, vw(&[(fx.root, f32::INFINITY)]))]),
            "non-finite",
        ),
        (set_w(&fx, vec![(0, vw(&[(fx.root, -0.5)]))]), "negative"),
        (
            // a valid change followed by a bad one: atomic
            set_w(&fx, vec![(0, ok.clone()), (9, ok.clone())]),
            "second change bad",
        ),
        (
            // known bone without a bind entry
            set_w(&fx, vec![(0, vw(&[(fx.hand, 1.0)]))]),
            "no bind",
        ),
        (
            Command::SetWeights {
                skeleton: fx.sk,
                skin: fx.skin,
                slot: fx.body,
                attachment: fx.att_body,
                changes: vec![(0, ok.clone())],
            },
            "not a mesh",
        ),
        (
            Command::SetWeights {
                skeleton: fx.sk,
                skin: fx.skin2,
                slot: fx.spare,
                attachment: att(),
                changes: vec![],
            },
            "mesh not in that skin",
        ),
    ];
    for (c, why) in cases {
        assert!(doc.apply(c).is_err(), "{why}");
        assert_eq!(doc, before, "{why}: document changed");
    }
    // An empty change set is a no-op that still succeeds.
    let a = doc.apply(set_w(&fx, vec![])).unwrap();
    assert_eq!(doc, before);
    assert!(a.dirty.skins.len() == 1);
}

#[test]
fn set_weights_in_a_transaction_rolls_back() {
    let (mut doc, fx) = with_mesh();
    let before = doc.clone();
    let r = doc.apply(Command::Transaction {
        label: "paint".into(),
        ops: vec![
            set_w(&fx, vec![(0, vw(&[(fx.arm, 1.0)]))]),
            set_w(&fx, vec![(77, vw(&[(fx.arm, 1.0)]))]),
        ],
    });
    assert!(r.is_err());
    assert_eq!(doc, before);
}

#[test]
fn remove_bone_fails_while_a_mesh_weight_uses_it() {
    let (mut doc, fx) = with_mesh();
    // `extra` has no slot, child or constraint, so only the weight pins it.
    let mut bind = rest_bind(&doc, &fx);
    bind.inverse_binds.insert(fx.extra, Affine2::IDENTITY);
    must(
        &mut doc,
        Command::SetMeshBind {
            skeleton: fx.sk,
            skin: fx.skin,
            slot: fx.spare,
            attachment: att(),
            bind: Some(bind),
        },
    );
    // the fixture's clip keys `extra`; drop that track first
    must(
        &mut doc,
        Command::RemoveTrack {
            clip: fx.clip,
            target: TrackTarget::BoneX(fx.extra),
        },
    );
    must(&mut doc, set_w(&fx, vec![(0, vw(&[(fx.extra, 1.0)]))]));
    let remove = Command::RemoveBone {
        skeleton: fx.sk,
        bone: fx.extra,
    };
    assert!(matches!(
        doc.apply(remove.clone()),
        Err(CommandError::StillReferenced(m)) if m.contains("bone")
    ));
    // moving the weight to the parent (the editor's "Delete bone" does this) unblocks it
    must(&mut doc, set_w(&fx, vec![(0, vw(&[(fx.root, 1.0)]))]));
    // ... but the bind pose still has an inverse bind for it, which also pins the bone
    assert!(matches!(
        doc.apply(remove.clone()),
        Err(CommandError::StillReferenced(m)) if m.contains("bone")
    ));
    let mut bind = rest_bind(&doc, &fx);
    bind.inverse_binds.remove(&fx.extra);
    must(
        &mut doc,
        Command::SetMeshBind {
            skeleton: fx.sk,
            skin: fx.skin,
            slot: fx.spare,
            attachment: att(),
            bind: Some(bind),
        },
    );
    doc.apply(remove).unwrap();
}

// ---------------------------------------------------------------- clipping

fn clip_cmd(fx: &Fx, slot: SlotId, on: bool) -> Command {
    Command::SetSlotClip {
        skeleton: fx.sk,
        slot,
        clip_to_below: on,
    }
}

#[test]
fn set_slot_clip_round_trip_and_rule() {
    let (mut doc, fx) = fixture();
    // `layers` is [body, group(front)[head], empty_group, spare] after the fixture's inserts.
    // Put one more layer right above `body`, so there is something that can clip to it.
    must(
        &mut doc,
        Command::AddSlot {
            skeleton: fx.sk,
            id: SlotId::from_u64(950),
            slot: Slot::new("above", fx.root),
            parent: None,
            index: 1,
        },
    );
    let sk = &doc.skeletons[&fx.sk];
    let top = sk.layers.clone();
    let slots_top: Vec<SlotId> = top
        .iter()
        .filter_map(|n| match n {
            LayerNode::Layer(s) => Some(*s),
            _ => None,
        })
        .collect();
    // The bottom-most top-level layer cannot clip; anything above a non-clipping one can.
    let bottom = slots_top[0];
    let above = slots_top[1];
    assert_eq!(above, SlotId::from_u64(950));
    let mut d = doc.clone();
    // `spare` sits above a group: groups break the clip chain, so it cannot clip to `body`
    assert!(matches!(
        d.apply(clip_cmd(&fx, fx.spare, true)),
        Err(CommandError::Invalid(_))
    ));
    assert!(matches!(
        d.apply(clip_cmd(&fx, bottom, true)),
        Err(CommandError::Invalid(_))
    ));
    assert_eq!(d, doc);
    roundtrip(&doc, clip_cmd(&fx, above, true));
    // head is alone in its group: nothing below it
    assert!(matches!(
        d.apply(clip_cmd(&fx, fx.head, true)),
        Err(CommandError::Invalid(_))
    ));
    // unknown slot
    assert!(matches!(
        d.apply(clip_cmd(&fx, SlotId::from_u64(31337), true)),
        Err(CommandError::NotFound(_))
    ));
    // clearing is always allowed, and a no-flag-change is a harmless no-op
    d.apply(clip_cmd(&fx, bottom, false)).unwrap();
}

#[test]
fn consecutive_clipping_layers_share_one_base_and_edits_that_break_it_are_rejected() {
    let (mut doc, fx) = fixture();
    let sk = fx.sk;
    // top level: [body, group, empty, spare]. Put clip slots directly above `body`.
    let extra1 = SlotId::from_u64(900);
    let extra2 = SlotId::from_u64(901);
    for (id, idx) in [(extra1, 1), (extra2, 2)] {
        must(
            &mut doc,
            Command::AddSlot {
                skeleton: sk,
                id,
                slot: Slot::new("c", fx.root),
                parent: None,
                index: idx,
            },
        );
    }
    let layers: Vec<LayerNode> = doc.skeletons[&sk].layers.clone();
    let pos = |s: SlotId| {
        layers
            .iter()
            .position(|n| *n == LayerNode::Layer(s))
            .unwrap()
    };
    assert!(pos(fx.body) < pos(extra1) && pos(extra1) < pos(extra2));
    must(&mut doc, clip_cmd(&fx, extra1, true));
    must(&mut doc, clip_cmd(&fx, extra2, true));
    let bases = doc.skeletons[&sk].clip_bases();
    // `extra1` is right above `body`? Only if nothing non-clipping sits between: find the base.
    let b1 = bases[&extra1];
    let b2 = bases[&extra2];
    assert_eq!(b1, b2, "consecutive clipping layers share one base");
    assert!(pos(b1) < pos(extra1));
    // Making the base clip would leave the clip layers (and itself) without a base below.
    let before = doc.clone();
    let r = doc.apply(clip_cmd(&fx, b1, true));
    assert!(matches!(r, Err(CommandError::Invalid(_))) || doc != before);
    // reset in case it was allowed (it has a base below)
    let mut doc = before.clone();
    // Removing the base slot is rejected when it strands a clipping layer.
    let r = doc.apply(Command::RemoveSlot {
        skeleton: sk,
        slot: b1,
    });
    assert!(r.is_err());
    assert_eq!(doc, before);
    // Moving a clipping layer to the bottom of its group is rejected.
    let r = doc.apply(Command::MoveLayerNode {
        skeleton: sk,
        node: LayerNode::Layer(extra1),
        parent: None,
        index: 0,
    });
    assert!(matches!(r, Err(CommandError::Invalid(_))));
    assert_eq!(doc, before);
    // Adding a slot that clips at the bottom is rejected; one with a base below is fine.
    let mut clipped = Slot::new("x", fx.root);
    clipped.clip_to_below = true;
    let r = doc.apply(Command::AddSlot {
        skeleton: sk,
        id: SlotId::from_u64(902),
        slot: clipped.clone(),
        parent: None,
        index: 0,
    });
    assert!(matches!(r, Err(CommandError::Invalid(_))));
    assert_eq!(doc, before);
    doc.apply(Command::AddSlot {
        skeleton: sk,
        id: SlotId::from_u64(902),
        slot: clipped,
        parent: None,
        index: 9,
    })
    .unwrap();
}

#[test]
fn a_group_breaks_the_clip_chain_and_group_edits_cannot_cross_it() {
    let (mut doc, fx) = fixture();
    let sk = fx.sk;
    // [body, group, empty, spare]: spare may not clip to body across the groups
    assert!(matches!(
        doc.apply(clip_cmd(&fx, fx.spare, true)),
        Err(CommandError::Invalid(_))
    ));
    // [body, hat(clip), spare]: valid. Inserting a group between body and hat is rejected,
    let hat = SlotId::from_u64(960);
    must(
        &mut doc,
        Command::AddSlot {
            skeleton: sk,
            id: hat,
            slot: Slot::new("hat", fx.root),
            parent: None,
            index: 1,
        },
    );
    must(&mut doc, clip_cmd(&fx, hat, true));
    let before = doc.clone();
    let r = doc.apply(Command::AddLayerGroup {
        skeleton: sk,
        id: LayerGroupId::from_u64(961),
        name: "g".into(),
        parent: None,
        index: 1,
    });
    assert!(matches!(r, Err(CommandError::Invalid(_))), "{r:?}");
    assert_eq!(doc, before);
    // as is moving an existing group there,
    let r = doc.apply(Command::MoveLayerNode {
        skeleton: sk,
        node: LayerNode::Group(fx.empty_group),
        parent: None,
        index: 1,
    });
    assert!(matches!(r, Err(CommandError::Invalid(_))), "{r:?}");
    assert_eq!(doc, before);
    // while a group right above the clip chain is fine
    let n = doc.skeletons[&sk].layers.len() as u32;
    doc.apply(Command::AddLayerGroup {
        skeleton: sk,
        id: LayerGroupId::from_u64(962),
        name: "g2".into(),
        parent: None,
        index: n,
    })
    .unwrap();
    assert!(doc.skeletons[&sk].invalid_clip_slots().is_empty());
}

#[test]
fn clipping_is_per_group() {
    // The bottom layer of a group cannot clip even when layers below the group exist.
    let (mut doc, fx) = fixture();
    let sk = &doc.skeletons[&fx.sk];
    assert!(sk.layer_groups[&fx.group].children == vec![LayerNode::Layer(fx.head)]);
    let r = doc.apply(clip_cmd(&fx, fx.head, true));
    assert!(matches!(r, Err(CommandError::Invalid(_))));
    // add a second layer above it in the group: that one may clip, to `head`
    let top = SlotId::from_u64(910);
    must(
        &mut doc,
        Command::AddSlot {
            skeleton: fx.sk,
            id: top,
            slot: Slot::new("hat", fx.arm),
            parent: Some(fx.group),
            index: 1,
        },
    );
    must(&mut doc, clip_cmd(&fx, top, true));
    assert_eq!(doc.skeletons[&fx.sk].clip_bases()[&top], fx.head);
    assert!(doc.skeletons[&fx.sk].invalid_clip_slots().is_empty());
}

// ---------------------------------------------------------------- events

fn ev(name: &str) -> EventDef {
    EventDef {
        name: name.into(),
        int: 3,
        float: 0.25,
        string: "x".into(),
    }
}

#[test]
fn event_commands_round_trip() {
    let (doc, fx) = fixture();
    let id = EventId::from_u64(950);
    let add = Command::AddEvent {
        skeleton: fx.sk,
        id,
        def: ev("footstep"),
    };
    roundtrip(&doc, add.clone());
    let mut d = doc.clone();
    must(&mut d, add);
    roundtrip(
        &d,
        Command::SetEvent {
            skeleton: fx.sk,
            id,
            def: ev("step"),
        },
    );
    roundtrip(
        &d,
        Command::RemoveEvent {
            skeleton: fx.sk,
            id,
        },
    );
    // editing an event is a structural change (it changes the compiled rig)
    let applied = d
        .clone()
        .apply(Command::SetEvent {
            skeleton: fx.sk,
            id,
            def: ev("step"),
        })
        .unwrap();
    assert!(applied.dirty.structure_changed);
    // a no-op rename to the same name is fine (own name does not clash)
    d.apply(Command::SetEvent {
        skeleton: fx.sk,
        id,
        def: EventDef {
            int: 9,
            ..ev("footstep")
        },
    })
    .unwrap();
}

#[test]
fn event_command_rules() {
    let (mut doc, fx) = fixture();
    let (a, b2) = (EventId::from_u64(951), EventId::from_u64(952));
    must(
        &mut doc,
        Command::AddEvent {
            skeleton: fx.sk,
            id: a,
            def: ev("a"),
        },
    );
    let add = |id, def| Command::AddEvent {
        skeleton: fx.sk,
        id,
        def,
    };
    assert!(matches!(
        doc.apply(add(a, ev("other"))),
        Err(CommandError::AlreadyExists(_))
    ));
    assert!(matches!(
        doc.apply(add(b2, ev("a"))),
        Err(CommandError::AlreadyExists(_))
    ));
    assert!(matches!(
        doc.apply(add(b2, ev(""))),
        Err(CommandError::Invalid(_))
    ));
    assert!(matches!(
        doc.apply(add(
            b2,
            EventDef {
                float: f32::NAN,
                ..ev("n")
            }
        )),
        Err(CommandError::NonFinite(_))
    ));
    must(&mut doc, add(b2, ev("b")));
    assert!(matches!(
        doc.apply(Command::SetEvent {
            skeleton: fx.sk,
            id: b2,
            def: ev("a")
        }),
        Err(CommandError::AlreadyExists(_))
    ));
    assert!(matches!(
        doc.apply(Command::SetEvent {
            skeleton: fx.sk,
            id: EventId::from_u64(1),
            def: ev("z")
        }),
        Err(CommandError::NotFound(_))
    ));
    assert!(matches!(
        doc.apply(Command::RemoveEvent {
            skeleton: fx.sk,
            id: EventId::from_u64(1)
        }),
        Err(CommandError::NotFound(_))
    ));
}

#[test]
fn event_keys_keep_working_without_definitions() {
    let (mut doc, fx) = fixture();
    // An EventKey fires by name; it needs no EventDef, and removing a def does not touch keys.
    let key = KeyValue::Events(Keyframe::stepped(
        Ticks(100),
        EventKey {
            name: "undefined".into(),
            int: 1,
            float_bits: 0,
            string: String::new(),
        },
    ));
    must(
        &mut doc,
        Command::SetKeyframe {
            clip: fx.clip,
            target: TrackTarget::Events,
            key,
        },
    );
    let id = EventId::from_u64(953);
    must(
        &mut doc,
        Command::AddEvent {
            skeleton: fx.sk,
            id,
            def: ev("undefined"),
        },
    );
    must(
        &mut doc,
        Command::RemoveEvent {
            skeleton: fx.sk,
            id,
        },
    );
    assert!(
        doc.clips[&fx.clip]
            .tracks
            .contains_key(&TrackTarget::Events)
    );
    assert!(check_document(&doc).is_empty());
}

// ---------------------------------------------------------------- deform keys

fn deform_key(t: i64, n: usize, x: f32) -> KeyValue {
    KeyValue::Deform(Keyframe::linear(Ticks(t), vec![Vec2::new(x, 0.0); n]))
}

fn deform_target(fx: &Fx) -> TrackTarget {
    TrackTarget::Deform(fx.spare, att())
}

#[test]
fn deform_keys_round_trip_and_validate() {
    let (doc, fx) = with_mesh();
    let t = deform_target(&fx);
    assert_eq!(t.value_kind(), ValueKind::Deform);
    assert_eq!(t.slot(), Some(fx.spare));
    let set = Command::SetKeyframe {
        clip: fx.clip,
        target: t.clone(),
        key: deform_key(0, 4, 1.0),
    };
    roundtrip(&doc, set.clone());
    let mut d = doc.clone();
    must(&mut d, set);
    // second key, then removal of keys and the track
    roundtrip(
        &d,
        Command::SetKeyframe {
            clip: fx.clip,
            target: t.clone(),
            key: deform_key(500, 4, 2.0),
        },
    );
    roundtrip(
        &d,
        Command::RemoveKeyframe {
            clip: fx.clip,
            target: t.clone(),
            time: Ticks(0),
        },
    );
    roundtrip(
        &d,
        Command::RemoveTrack {
            clip: fx.clip,
            target: t.clone(),
        },
    );
    // wrong vertex count, non-finite offset, kind mismatch, non-mesh target, missing slot
    for (key, target, why) in [
        (deform_key(1, 3, 0.0), t.clone(), "length"),
        (deform_key(1, 5, 0.0), t.clone(), "length"),
        (deform_key(1, 4, f32::NAN), t.clone(), "nan"),
        (key(1, 1.0), t.clone(), "kind"),
        (
            deform_key(1, 4, 0.0),
            TrackTarget::Deform(fx.body, fx.att_body),
            "sprite, not a mesh",
        ),
        (
            deform_key(1, 4, 0.0),
            TrackTarget::Deform(SlotId::from_u64(31337), att()),
            "slot",
        ),
    ] {
        let mut dd = doc.clone();
        let r = dd.apply(Command::SetKeyframe {
            clip: fx.clip,
            target,
            key,
        });
        assert!(r.is_err(), "{why}");
        assert_eq!(dd, doc, "{why}");
    }
}

#[test]
fn deform_track_pins_the_mesh_vertex_count_and_the_slot() {
    let (mut doc, fx) = with_mesh();
    must(
        &mut doc,
        Command::SetKeyframe {
            clip: fx.clip,
            target: deform_target(&fx),
            key: deform_key(0, 4, 1.0),
        },
    );
    let before = doc.clone();
    // a triangle instead of a quad: the keys no longer fit
    let mut tri = quad(&fx, vec![], None);
    if let Attachment::Mesh {
        vertices,
        uvs,
        indices,
        hull,
        ..
    } = &mut tri
    {
        vertices.pop();
        uvs.pop();
        *indices = vec![0, 1, 2];
        *hull = 3;
    }
    let r = doc.apply(Command::SetAttachment {
        skeleton: fx.sk,
        skin: fx.skin,
        slot: fx.spare,
        attachment: att(),
        payload: Some(tri),
    });
    assert!(matches!(r, Err(CommandError::StillReferenced(_))));
    // removing the mesh, the skin and the slot are blocked too
    for c in [
        Command::SetAttachment {
            skeleton: fx.sk,
            skin: fx.skin,
            slot: fx.spare,
            attachment: att(),
            payload: None,
        },
        Command::RemoveSlot {
            skeleton: fx.sk,
            slot: fx.spare,
        },
    ] {
        assert!(matches!(
            doc.apply(c),
            Err(CommandError::StillReferenced(_))
        ));
    }
    assert_eq!(doc, before);
    // Same vertex count (moved vertices, new weights) is fine.
    let mut same = quad(&fx, vec![], None);
    if let Attachment::Mesh { vertices, .. } = &mut same {
        vertices[0].x = -1.0;
    }
    must(
        &mut doc,
        Command::SetAttachment {
            skeleton: fx.sk,
            skin: fx.skin,
            slot: fx.spare,
            attachment: att(),
            payload: Some(same),
        },
    );
}

#[test]
fn deform_blend_factor_uses_the_scalar_curves() {
    let mut k0 = Keyframe::linear(Ticks(0), ());
    let k1 = Keyframe::linear(Ticks(100), ());
    assert_eq!(blend_factor(&k0, &k1, 25.0), 0.25);
    k0.interp = Interp::Stepped;
    assert_eq!(blend_factor(&k0, &k1, 99.0), 0.0);
    k0.interp = Interp::Bezier;
    // flat handles (dv 0) ease in and out; the midpoint stays at 0.5 by symmetry
    k0.out_handle = Handle {
        dt: 40.0,
        dv: 0.0,
        kind: HandleKind::Free,
    };
    let mut k1b = k1.clone();
    k1b.in_handle = Handle {
        dt: -40.0,
        dv: 0.0,
        kind: HandleKind::Free,
    };
    let mid = blend_factor(&k0, &k1b, 50.0);
    assert!((mid - 0.5).abs() < 1e-4, "{mid}");
    let early = blend_factor(&k0, &k1b, 10.0);
    assert!(early < 0.1, "eased start: {early}");
    // it is exactly the scalar solver on a 0 -> 1 segment
    let a = Keyframe {
        value: 0.0f32,
        time: k0.time,
        interp: Interp::Bezier,
        in_handle: k0.in_handle,
        out_handle: k0.out_handle,
    };
    let b2 = Keyframe {
        value: 1.0f32,
        time: k1b.time,
        interp: Interp::Bezier,
        in_handle: k1b.in_handle,
        out_handle: k1b.out_handle,
    };
    assert_eq!(bezier_value(&a, &b2, 10.0), early);
}

// ---------------------------------------------------------------- validation and repair

fn problems(doc: &Document) -> Vec<Problem> {
    check_document(doc)
}

fn repair_and_undo(doc: &mut Document) {
    let before = doc.clone();
    let mut ids = IdGen::seeded(1);
    let cmd = repair_all(doc, &mut ids).expect("a repair exists");
    let applied = doc.apply(cmd).expect("repair applies");
    assert!(
        problems(doc).iter().all(|p| p.severity != Severity::Error),
        "{:?}",
        problems(doc)
    );
    let fixed = doc.clone();
    doc.apply(applied.inverse).expect("undo repair");
    assert_eq!(doc, &before, "undo restores the broken state exactly");
    *doc = fixed;
}

fn mesh_mut<'a>(doc: &'a mut Document, fx: &Fx) -> &'a mut Attachment {
    doc.skeletons
        .get_mut(&fx.sk)
        .unwrap()
        .skins
        .get_mut(&fx.skin)
        .unwrap()
        .attachments
        .get_mut(&(fx.spare, att()))
        .unwrap()
}

#[test]
fn valid_p2_data_has_no_problems() {
    let (mut doc, fx) = with_mesh();
    must(
        &mut doc,
        set_w(
            &fx,
            vec![
                (0, vw(&[(fx.root, 1.0)])),
                (1, vw(&[(fx.root, 0.5), (fx.arm, 0.5)])),
            ],
        ),
    );
    must(
        &mut doc,
        Command::SetKeyframe {
            clip: fx.clip,
            target: deform_target(&fx),
            key: deform_key(0, 4, 1.0),
        },
    );
    assert_eq!(problems(&doc), vec![]);
}

#[test]
fn mesh_weight_on_a_missing_bone_is_dropped_and_renormalized() {
    let (mut doc, fx) = with_mesh();
    must(
        &mut doc,
        set_w(&fx, vec![(1, vw(&[(fx.root, 0.5), (fx.arm, 0.5)]))]),
    );
    // Delete the bone out from under the mesh (what a bad merge does).
    doc.skeletons.get_mut(&fx.sk).unwrap().bones.remove(&fx.arm);
    // remove everything else that referenced it so only the mesh problem remains
    let sk = doc.skeletons.get_mut(&fx.sk).unwrap();
    sk.slots.get_mut(&fx.head).unwrap().bone = fx.root;
    sk.constraints.clear();
    sk.constraint_order.clear();
    for b in sk.bones.values_mut() {
        if b.parent == Some(fx.arm) {
            b.parent = Some(fx.root);
        }
    }
    for c in doc.clips.values_mut() {
        c.tracks
            .retain(|t, _| t.bone() != Some(fx.arm) && t.constraint().is_none());
    }
    let ps = problems(&doc);
    let mesh_ps: Vec<_> = ps.iter().filter(|p| p.message.contains("mesh")).collect();
    assert!(
        mesh_ps
            .iter()
            .any(|p| p.severity == Severity::Error && p.message.contains("missing bones")),
        "{ps:?}"
    );
    assert!(mesh_ps.iter().all(|p| p.repair.is_some()));
    repair_and_undo(&mut doc);
    assert_eq!(weights_of(&doc, &fx)[1], vw(&[(fx.root, 1.0)]));
    let Attachment::Mesh { bind, .. } = mesh_of(&doc, &fx) else {
        unreachable!()
    };
    assert!(!bind.unwrap().inverse_binds.contains_key(&fx.arm));
    assert!(problems(&doc).is_empty(), "{:?}", problems(&doc));
}

#[test]
fn weights_that_do_not_sum_to_one_are_renormalized() {
    let (mut doc, fx) = with_mesh();
    must(&mut doc, set_w(&fx, vec![(0, vw(&[(fx.root, 1.0)]))]));
    if let Attachment::Mesh { weights, .. } = mesh_mut(&mut doc, &fx) {
        weights[0] = vw(&[(fx.root, 0.2), (fx.arm, 0.2)]);
        weights[1] = vw(&[(fx.arm, 2.0), (fx.root, 2.0)]); // unsorted too
    }
    let ps = problems(&doc);
    assert!(
        ps.iter()
            .any(|p| p.severity == Severity::Warning && p.message.contains("not normalized")),
        "{ps:?}"
    );
    repair_and_undo(&mut doc);
    let w = weights_of(&doc, &fx);
    assert!(w.iter().all(|w| w.is_canonical()));
    assert_eq!(w[0].0.iter().map(|(_, x)| *x).sum::<f32>(), 1.0);
    assert!(problems(&doc).is_empty());
}

#[test]
fn weighted_bone_without_a_bind_pose_gets_one_from_the_rest_pose() {
    let (mut doc, fx) = with_mesh();
    if let Attachment::Mesh { weights, bind, .. } = mesh_mut(&mut doc, &fx) {
        *weights = vec![vw(&[(fx.arm, 1.0)]); 4];
        *bind = None;
    }
    let ps = problems(&doc);
    assert!(
        ps.iter()
            .any(|p| p.severity == Severity::Error && p.message.contains("no bind pose")),
        "{ps:?}"
    );
    repair_and_undo(&mut doc);
    let expect = rest_bind(&doc, &fx).inverse_binds[&fx.arm];
    let Attachment::Mesh { bind, .. } = mesh_of(&doc, &fx) else {
        unreachable!()
    };
    assert_eq!(bind.unwrap().inverse_binds[&fx.arm], expect);
}

#[test]
fn broken_mesh_shape_is_reported_without_a_repair() {
    let (mut doc, fx) = with_mesh();
    if let Attachment::Mesh { indices, uvs, .. } = mesh_mut(&mut doc, &fx) {
        indices[2] = 40;
        uvs.pop();
    }
    let ps = problems(&doc);
    assert!(ps.iter().any(|p| p.message.contains("uvs")), "{ps:?}");
    assert!(
        ps.iter()
            .filter(|p| p.message.contains("mesh"))
            .all(|p| p.severity == Severity::Error && p.repair.is_none()),
        "{ps:?}"
    );
    // and compile refuses it
    let r = petunia_core::runtime::compile_rig(&doc.skeletons[&fx.sk]);
    assert!(matches!(
        r,
        Err(petunia_core::runtime::CompileError::InvalidMesh { .. })
    ));
    // out-of-range index only
    let (mut doc, fx) = with_mesh();
    if let Attachment::Mesh { indices, .. } = mesh_mut(&mut doc, &fx) {
        indices[2] = 40;
    }
    assert!(
        problems(&doc)
            .iter()
            .any(|p| p.message.contains("index out of range"))
    );
}

#[test]
fn deform_track_length_mismatch_is_repaired_by_resizing() {
    let (mut doc, fx) = with_mesh();
    let t = deform_target(&fx);
    doc.clips.get_mut(&fx.clip).unwrap().tracks.insert(
        t.clone(),
        Track::Deform(vec![
            Keyframe::linear(Ticks(0), vec![Vec2::ONE; 2]),
            Keyframe::linear(Ticks(5), vec![Vec2::ONE; 6]),
        ]),
    );
    let ps = problems(&doc);
    assert!(ps.iter().any(|p| p.message.contains("offsets")), "{ps:?}");
    repair_and_undo(&mut doc);
    let Track::Deform(keys) = &doc.clips[&fx.clip].tracks[&t] else {
        unreachable!()
    };
    assert!(keys.iter().all(|k| k.value.len() == 4));
    assert_eq!(keys[0].value[0], Vec2::ONE);
    assert_eq!(keys[0].value[3], Vec2::ZERO, "padded with zero offsets");
}

#[test]
fn deform_track_repair_with_disagreeing_skins_only_drops_the_track() {
    let (mut doc, fx) = with_mesh();
    // a second skin stores a 3-vertex mesh under the same (slot, attachment)
    let mut m = mesh_of(&doc, &fx);
    if let Attachment::Mesh {
        vertices,
        uvs,
        indices,
        hull,
        ..
    } = &mut m
    {
        vertices.truncate(3);
        uvs.truncate(3);
        *indices = vec![0, 1, 2];
        *hull = 3;
    }
    doc.skeletons
        .get_mut(&fx.sk)
        .unwrap()
        .skins
        .get_mut(&fx.skin2)
        .unwrap()
        .attachments
        .insert((fx.spare, att()), m);
    let t = deform_target(&fx);
    doc.clips.get_mut(&fx.clip).unwrap().tracks.insert(
        t.clone(),
        Track::Deform(vec![Keyframe::linear(Ticks(0), vec![Vec2::ONE; 4])]),
    );
    let ps = problems(&doc);
    let p = ps
        .iter()
        .find(|p| p.message.contains("offsets") || p.message.contains("vertex"))
        .unwrap_or_else(|| panic!("{ps:?}"));
    assert!(matches!(
        p.repair,
        Some(Command::RemoveTrack { .. }) | Some(Command::Transaction { .. })
    ));
    repair_and_undo(&mut doc);
    assert!(!doc.clips[&fx.clip].tracks.contains_key(&t));
}

#[test]
fn deform_track_on_a_non_mesh_or_missing_target_is_dropped() {
    let (mut doc, fx) = fixture();
    let t = TrackTarget::Deform(fx.body, fx.att_body); // a sprite
    doc.clips.get_mut(&fx.clip).unwrap().tracks.insert(
        t.clone(),
        Track::Deform(vec![Keyframe::linear(Ticks(0), vec![Vec2::ZERO; 2])]),
    );
    let t2 = TrackTarget::Deform(SlotId::from_u64(31337), att());
    doc.clips.get_mut(&fx.clip).unwrap().tracks.insert(
        t2.clone(),
        Track::Deform(vec![Keyframe::linear(Ticks(0), vec![Vec2::ZERO; 2])]),
    );
    // a deform target with scalar keys is a kind mismatch
    let t3 = TrackTarget::Deform(fx.head, fx.att_head);
    doc.clips.get_mut(&fx.clip).unwrap().tracks.insert(
        t3.clone(),
        Track::Scalar(vec![Keyframe::linear(Ticks(0), 1.0)]),
    );
    assert!(problems(&doc).len() >= 3, "{:?}", problems(&doc));
    repair_and_undo(&mut doc);
    let tracks = &doc.clips[&fx.clip].tracks;
    assert!(!tracks.contains_key(&t) && !tracks.contains_key(&t2) && !tracks.contains_key(&t3));
}

#[test]
fn clip_without_a_base_is_cleared_by_repair() {
    let (mut doc, fx) = fixture();
    let sk = doc.skeletons.get_mut(&fx.sk).unwrap();
    // flag the bottom-most layer and the layer above it
    let bottom = sk
        .layers
        .iter()
        .find_map(|n| match n {
            LayerNode::Layer(s) => Some(*s),
            _ => None,
        })
        .unwrap();
    sk.slots.get_mut(&bottom).unwrap().clip_to_below = true;
    sk.slots.get_mut(&fx.head).unwrap().clip_to_below = true; // alone in its group
    let ps = problems(&doc);
    assert_eq!(
        ps.iter()
            .filter(|p| p.message.contains("clips to the layer below"))
            .count(),
        2,
        "{ps:?}"
    );
    // compile refuses an invalid flag too
    assert!(matches!(
        petunia_core::runtime::compile_rig(&doc.skeletons[&fx.sk]),
        Err(petunia_core::runtime::CompileError::ClipWithoutBase(_))
    ));
    repair_and_undo(&mut doc);
    assert!(doc.skeletons[&fx.sk].invalid_clip_slots().is_empty());
    assert!(
        doc.skeletons[&fx.sk]
            .slots
            .values()
            .all(|s| !s.clip_to_below)
    );
}

#[test]
fn clearing_the_bottom_flag_keeps_valid_flags_above_it() {
    let (mut doc, fx) = fixture();
    let sk = doc.skeletons.get_mut(&fx.sk).unwrap();
    // a layer directly above `body` (the fixture's `spare` sits above a group)
    let above = SlotId::from_u64(951);
    sk.slots.insert(above, Slot::new("above", fx.root));
    sk.layers.insert(1, LayerNode::Layer(above));
    let tops: Vec<SlotId> = sk
        .layers
        .iter()
        .filter_map(|n| match n {
            LayerNode::Layer(s) => Some(*s),
            _ => None,
        })
        .collect();
    // bottom + the one above it both flagged: only the bottom one is invalid.
    sk.slots.get_mut(&tops[0]).unwrap().clip_to_below = true;
    sk.slots.get_mut(&tops[1]).unwrap().clip_to_below = true;
    assert_eq!(sk.invalid_clip_slots().len(), 2);
    let mut ids = IdGen::seeded(2);
    let cmd = repair_all(&doc, &mut ids).unwrap();
    doc.apply(cmd).unwrap();
    let sk = &doc.skeletons[&fx.sk];
    assert!(sk.invalid_clip_slots().is_empty());
    // the bottom was cleared and became the base of the next one, which keeps its flag
    assert!(!sk.slots[&tops[0]].clip_to_below);
    assert!(sk.slots[&tops[1]].clip_to_below);
}

#[test]
fn duplicate_event_names_are_a_warning() {
    let (mut doc, fx) = fixture();
    let sk = doc.skeletons.get_mut(&fx.sk).unwrap();
    sk.events.insert(EventId::from_u64(1), ev("same"));
    sk.events.insert(EventId::from_u64(2), ev("same"));
    let ps = problems(&doc);
    assert_eq!(ps.len(), 1);
    assert_eq!(ps[0].severity, Severity::Warning);
    let sk = doc.skeletons.get_mut(&fx.sk).unwrap();
    sk.events.get_mut(&EventId::from_u64(2)).unwrap().float = f32::NAN;
    assert!(problems(&doc).iter().any(|p| p.severity == Severity::Error));
}

#[test]
fn set_weights_undo_is_bit_exact_for_random_weights() {
    // deterministic xorshift, no dependencies
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let (doc0, fx) = with_mesh();
    let bones = [fx.root, fx.arm];
    for case in 0..300 {
        let rand_changes = |next: &mut dyn FnMut() -> u64| -> Vec<(u32, VertexWeights)> {
            let mut out = Vec::new();
            for v in 0..4u32 {
                if next() % 4 == 0 {
                    continue;
                }
                let n = (next() % 4) as usize;
                let mut list = Vec::new();
                for _ in 0..n {
                    let b = bones[(next() % 2) as usize];
                    // awkward magnitudes make the f32 sum rarely exactly 1
                    let w = ((next() >> 40) as f32 / (1u64 << 24) as f32) * 3.7 + 1e-3;
                    list.push((b, w));
                }
                out.push((v, VertexWeights(list)));
            }
            out
        };
        let mut doc = doc0.clone();
        let first = rand_changes(&mut next);
        if first.is_empty() {
            continue;
        }
        must(&mut doc, set_w(&fx, first));
        let snapshot = doc.clone();
        let second = rand_changes(&mut next);
        if second.is_empty() {
            continue;
        }
        let applied = doc.apply(set_w(&fx, second)).unwrap();
        // the stored weights are canonical, so renormalizing is a no-op
        assert!(weights_of(&doc, &fx).iter().all(|w| w.is_canonical()));
        let after = doc.clone();
        let inv = doc.apply(applied.inverse).unwrap();
        assert_eq!(doc, snapshot, "case {case}: undo not exact");
        assert_eq!(ron_of(&doc), ron_of(&snapshot), "case {case}: RON differs");
        doc.apply(inv.inverse).unwrap();
        assert_eq!(doc, after, "case {case}: redo not exact");
    }
}
