//! Skins in the runtime file: validation of the `skins` list and layering with `with_skins`.
#![cfg(feature = "runtime-json")]

use petunia_core::runtime::CompiledAttachmentKind;
use petunia_core::runtime_format::v2;

fn base() -> serde_json::Value {
    let p = format!(
        "{}/tests/conformance/mesh_skins.json",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn load(v: &serde_json::Value) -> Result<(), String> {
    v2::load_json(&v.to_string())
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[test]
fn skin_layers_replace_attachments_in_order() {
    let (rig, _) = v2::load_json(&base().to_string()).unwrap();
    assert_eq!(rig.default_skin, "default");
    let names: Vec<_> = rig.skins.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["red", "tall"]);
    assert_eq!(rig.skin_index("tall"), Some(1));
    assert_eq!(rig.skin_index("default"), None);
    // The default rig is untouched by layering and an empty layer list is the default skin.
    assert_eq!(rig.with_skins(&[]).attachments, rig.attachments);
    assert_eq!(
        rig.with_skins(&[9]).attachments,
        rig.attachments,
        "unknown layers are ignored"
    );
    let red = rig.with_skins(&[0]);
    let changed: Vec<usize> = (0..rig.attachments.len())
        .filter(|i| red.attachments[*i] != rig.attachments[*i])
        .collect();
    assert_eq!(changed.len(), rig.skins[0].attachments.len());
    // Later layers win and earlier ones stay where the later one is silent.
    let both = rig.with_skins(&[0, 1]);
    for e in &rig.skins[1].attachments {
        assert_eq!(both.attachments[e.attachment as usize], e.payload);
    }
    for e in &rig.skins[0].attachments {
        if !rig.skins[1]
            .attachments
            .iter()
            .any(|t| t.attachment == e.attachment)
        {
            assert_eq!(both.attachments[e.attachment as usize], e.payload);
        }
    }
    // The skin-only hat is an empty stand-in in the default skin.
    let hat = rig.slot_index("hat").unwrap();
    let a = rig.slots[hat as usize].default_attachment.unwrap();
    assert!(matches!(
        &rig.attachments[a as usize].kind,
        CompiledAttachmentKind::Sequence { cels } if cels.is_empty()
    ));
    assert!(matches!(
        &rig.with_skins(&[1]).attachments[a as usize].kind,
        CompiledAttachmentKind::Sprite { .. }
    ));
}

#[test]
fn bad_skins_are_rejected() {
    assert!(load(&base()).is_ok());
    let mut v = base();
    v["rig"]["skins"][0]["attachments"][0]["attachment"] = 999.into();
    assert!(load(&v).unwrap_err().contains("out of range"));
    let mut v = base();
    v["rig"]["skins"][0]["attachments"]
        .as_array_mut()
        .unwrap()
        .reverse();
    assert!(load(&v).unwrap_err().contains("sorted"));
    let mut v = base();
    v["rig"]["skins"][0]["attachments"][0]["transform"]["x"] = serde_json::Value::Null;
    assert!(load(&v).is_err());
    // A skin mesh that points at a region the atlas does not have.
    let mut v = base();
    v["atlas"]["regions"] = serde_json::json!([]);
    assert!(load(&v).unwrap_err().contains("atlas region"));
    // ids.skins must match the skin count.
    let mut v = base();
    v["ids"]["skins"].as_array_mut().unwrap().pop();
    assert!(load(&v).is_err());
    // Older files (no skins, no default_skin) still load.
    let mut v = base();
    v["rig"].as_object_mut().unwrap().remove("skins");
    v["rig"].as_object_mut().unwrap().remove("default_skin");
    v.as_object_mut().unwrap().remove("ids");
    assert!(load(&v).is_ok());
}
