//! Skin names, slot-qualified hitboxes and skin selection on the player.

use petunia_core::runtime_format::v2::{self, AttachmentKind, RuntimeFile};
use petunia_godot::player::Player;

fn file() -> RuntimeFile {
    let p = format!(
        "{}/../petunia_core/tests/conformance/mesh_skins.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut f = v2::parse_json(&std::fs::read_to_string(p).unwrap()).unwrap();
    // The ID table would have to grow with every edit; these tests do not need it.
    f.ids = None;
    f.bone_ids = None;
    f
}

fn player(f: &RuntimeFile) -> Result<Player, String> {
    Player::from_json(&v2::to_json(f))
}

#[test]
fn duplicate_skin_names_are_rejected_on_load() {
    let f = file();
    assert!(player(&f).is_ok());
    let mut dup = f.clone();
    dup.rig.skins[1].name = dup.rig.skins[0].name.clone();
    let err = player(&dup).err().expect("duplicate names");
    assert!(err.contains("duplicate skin name"), "{err}");
    // A skin named like the default skin is ambiguous too.
    let mut dup = f;
    dup.rig.skins[0].name = dup.rig.default_skin.clone();
    assert!(player(&dup).is_err());
}

#[test]
fn unknown_skin_changes_nothing() {
    let mut p = player(&file()).unwrap();
    assert!(p.set_skins(&["red"]));
    assert!(!p.set_skins(&["tall", "nope"]));
    assert_eq!(
        p.active_skins(),
        ["red"],
        "a failed call keeps the shown skins"
    );
}

#[test]
fn hitboxes_can_be_picked_by_slot() {
    let mut f = file();
    let (i, hit) = f
        .rig
        .attachments
        .iter()
        .enumerate()
        .find(|(_, a)| matches!(a.kind, AttachmentKind::Hitbox { .. }))
        .map(|(i, a)| (i, a.clone()))
        .expect("the fixture has a hitbox");
    // The same name on another slot, shifted so the two differ.
    let other_slot = f
        .rig
        .slots
        .iter()
        .position(|s| s.name == "head")
        .expect("head slot") as u16;
    assert_ne!(other_slot, f.rig.attachments[i].slot);
    let mut copy = hit;
    copy.slot = other_slot;
    copy.transform.x += 5.0;
    f.rig.attachments.push(copy);
    let p = player(&f).unwrap();
    let body = f.rig.slots[f.rig.attachments[i].slot as usize].name.clone();
    let first = p.hitbox("torso").unwrap();
    assert_eq!(p.hitbox_in(&body, "torso").unwrap(), first);
    assert_eq!(p.hitbox_in("", "torso").unwrap(), first);
    let head = p
        .hitbox_in("head", "torso")
        .expect("hitbox on the head slot");
    assert_ne!(head, first);
    assert!(p.hitbox_in("arm", "torso").is_none());
}
