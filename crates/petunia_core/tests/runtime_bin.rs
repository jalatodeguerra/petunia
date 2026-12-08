//! Binary runtime format on real files (the conformance rigs): JSON and binary load to the same
//! rig, the binary is smaller, corrupt input never panics, and the hot-reload ID table survives.
#![cfg(all(feature = "runtime-json", feature = "runtime-bin"))]

use petunia_core::runtime_format::bin;
use petunia_core::runtime_format::load_file_json;
use petunia_core::runtime_format::v2::{self, IdTable};

const RIGS: [&str; 3] = ["mesh_skins", "clip_groups_events", "constraints_masks"];

fn json_of(name: &str) -> String {
    let p = format!(
        "{}/tests/conformance/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e}"))
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn json_and_binary_load_to_the_same_rig() {
    for name in RIGS {
        let text = json_of(name);
        let from_json = load_file_json(&text).unwrap();
        let file = v2::parse_json(&text).unwrap();
        let bytes = bin::encode_file(&file);
        // The file itself is preserved, including ids and bone_ids.
        assert_eq!(bin::decode_file(&bytes).unwrap(), file, "{name}");
        let from_bin = bin::load_bin(&bytes).unwrap();
        assert_eq!(from_bin.rig, from_json.rig, "{name}");
        assert_eq!(from_bin.clips, from_json.clips, "{name}");
        assert_eq!(from_bin.atlas, from_json.atlas, "{name}");
        assert_eq!(from_bin.ids, from_json.ids, "{name}");
        assert_eq!(from_bin.bone_ids, from_json.bone_ids, "{name}");
        assert!(from_bin.ids.is_some());
    }
}

#[test]
fn rig_to_binary_to_rig_is_equal() {
    for name in RIGS {
        let text = json_of(name);
        let l = load_file_json(&text).unwrap();
        // From compiled data to bytes and back (no ids: a loaded rig carries none).
        let bytes = bin::encode(&l.rig, &l.clips, l.atlas.clone(), false);
        let back = bin::load_bin(&bytes).unwrap();
        assert_eq!(back.rig, l.rig, "{name}");
        assert_eq!(back.clips, l.clips, "{name}");
        assert_eq!(back.atlas, l.atlas, "{name}");
        // And through JSON again.
        let json = v2::to_json(&v2::to_runtime_file(
            &back.rig,
            &back.clips,
            back.atlas.clone(),
            false,
        ));
        let again = load_file_json(&json).unwrap();
        assert_eq!((again.rig, again.clips), (l.rig, l.clips), "{name}");
    }
}

#[test]
fn binary_is_smaller_than_json() {
    for name in RIGS {
        let text = json_of(name);
        let compact =
            serde_json::to_string(&serde_json::from_str::<serde_json::Value>(&text).unwrap())
                .unwrap();
        let bytes = bin::encode_file(&v2::parse_json(&text).unwrap());
        println!(
            "{name}: pretty json {} B, compact json {} B, binary {} B",
            text.len(),
            compact.len(),
            bytes.len()
        );
        assert!(
            bytes.len() < compact.len() / 2,
            "{name}: {} vs {}",
            bytes.len(),
            compact.len()
        );
        assert!(bytes.len() < text.len() / 4, "{name}");
    }
}

#[test]
fn truncated_and_mutated_real_files_never_panic() {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    for name in RIGS {
        let bytes = bin::encode_file(&v2::parse_json(&json_of(name)).unwrap());
        for n in (0..bytes.len()).step_by(7).chain([bytes.len() - 1]) {
            assert!(bin::load_bin(&bytes[..n]).is_err(), "{name}: prefix {n}");
        }
        for round in 0..1500 {
            let mut b = bytes.clone();
            for _ in 0..1 + round % 3 {
                let i = rng.next() as usize % b.len();
                match rng.next() % 3 {
                    0 => b[i] = rng.next() as u8,
                    1 => b[i] ^= 1 << (rng.next() % 8),
                    _ => b[i] = 0xff,
                }
            }
            let _ = bin::load_bin(&b);
            if round % 2 == 0 {
                // A header that agrees with the length reaches the section parsers.
                let n = b.len() as u32;
                b[12..16].copy_from_slice(&n.to_le_bytes());
                let _ = bin::load_bin(&b);
            }
        }
    }
}

#[test]
fn hot_reload_id_table_covers_everything_and_remaps() {
    let l = load_file_json(&json_of("mesh_skins")).unwrap();
    let ids = l.ids.clone().unwrap();
    assert_eq!(ids.bones.len(), l.rig.bones.len());
    assert_eq!(ids.slots.len(), l.rig.slots.len());
    assert_eq!(ids.attachments.len(), l.rig.attachments.len());
    assert_eq!(ids.skins.len(), l.rig.skins.len());
    assert_eq!(ids.clips.len(), l.clips.len());
    assert_eq!(l.bone_ids.as_ref(), Some(&ids.bones));
    // A reload where a bone was inserted before the others and one was removed.
    let mut new = ids.bones.clone();
    let removed = new.remove(2);
    new.insert(0, "00000000000000ff".into());
    let map = IdTable::remap(&ids.bones, &new);
    assert_eq!(map[0], Some(1));
    assert_eq!(map[1], Some(2));
    assert_eq!(map[2], None, "{removed} is gone");
    assert_eq!(map[3], Some(3));
}

#[test]
fn id_table_is_validated() {
    let text = json_of("constraints_masks");
    let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
    v["ids"]["bones"].as_array_mut().unwrap().pop();
    assert!(load_file_json(&v.to_string()).is_err(), "short list");
    let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let dup = v["ids"]["slots"][0].clone();
    v["ids"]["slots"][1] = dup;
    assert!(load_file_json(&v.to_string()).is_err(), "duplicate id");
    let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
    v["ids"]["clips"][0] = "XYZ".into();
    assert!(load_file_json(&v.to_string()).is_err(), "malformed id");
    // Files without ids (or without a list) still load.
    let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
    v.as_object_mut().unwrap().remove("ids");
    assert!(load_file_json(&v.to_string()).unwrap().ids.is_none());
}
