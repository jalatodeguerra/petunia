//! Runtime-JSON loading must never panic on arbitrary input (design test 14).
#![cfg(feature = "runtime-json")]

use petunia_core::runtime_format::v1;

mod common;
use common::Rng;

const SEED: &str = include_str!("fixtures/rig_v1_snapshot.json");

#[test]
fn seed_fixture_loads() {
    v1::load_json(SEED).expect("pinned fixture is valid");
}

#[test]
fn arbitrary_bytes_do_not_panic() {
    let mut rng = Rng(0xdead_beef_1234_5678);
    for len in [0usize, 1, 2, 7, 64, 500] {
        for _ in 0..200 {
            let bytes: Vec<u8> = (0..len).map(|_| rng.next_u64() as u8).collect();
            let text = String::from_utf8_lossy(&bytes);
            let _ = v1::load_json(&text);
        }
    }
    for s in [
        "",
        "null",
        "[]",
        "{}",
        "{\"format_version\":[1,0]}",
        "{\"format_version\":\"x\"}",
        "{\"format_version\":[1,0],\"rig\":null}",
        "\u{0}",
        "{{{{",
        "1e999",
    ] {
        let _ = v1::load_json(s);
    }
}

#[test]
fn mutated_valid_documents_do_not_panic() {
    let mut rng = Rng(42);
    let bytes = SEED.as_bytes();
    for round in 0..1500 {
        let mut b = bytes.to_vec();
        match round % 4 {
            0 => {
                // flip a few bytes
                for _ in 0..1 + rng.next_u64() % 4 {
                    let i = (rng.next_u64() as usize) % b.len();
                    b[i] = rng.next_u64() as u8;
                }
            }
            1 => b.truncate((rng.next_u64() as usize) % b.len()),
            2 => {
                // swap a digit for another digit (keeps JSON valid, scrambles indices and values)
                for _ in 0..3 {
                    let i = (rng.next_u64() as usize) % b.len();
                    if b[i].is_ascii_digit() {
                        b[i] = b'0' + (rng.next_u64() % 10) as u8;
                    }
                }
            }
            _ => {
                let i = (rng.next_u64() as usize) % b.len();
                let j = (rng.next_u64() as usize) % b.len();
                b.swap(i, j);
            }
        }
        let text = String::from_utf8_lossy(&b);
        if let Ok((rig, clips)) = v1::load_json(&text) {
            // Whatever loads must also be safe to evaluate.
            use petunia_core::eval::*;
            let mut pose = PoseBuffer::new(&rig);
            let mut state = InstanceState::new(1);
            for c in &clips {
                evaluate(&rig, &[ClipSample::new(c, 0.1)], &mut pose, &mut state, 0.0);
            }
            reset(&mut state, &mut pose, &rig);
        }
    }
}

#[test]
fn deep_and_huge_inputs_are_bounded() {
    // Deeply nested JSON must fail cleanly (serde_json's recursion limit), not overflow the stack.
    let deep = "[".repeat(100_000);
    assert!(v1::load_json(&deep).is_err());
    // A long straight chain of bones validates in linear time.
    let n = 20_000;
    let mut bones = String::new();
    for i in 0..n {
        let parent = if i == 0 {
            "null".to_string()
        } else {
            (i - 1).to_string()
        };
        bones.push_str(&format!(
            "{}{{\"name\":\"b{i}\",\"parent\":{parent},\"rest\":{{\"x\":0,\"y\":0,\"rotation\":0,\"scale_x\":1,\"scale_y\":1,\"shear_x\":0,\"shear_y\":0}},\"length\":1,\"inherit\":\"normal\"}}",
            if i == 0 { "" } else { "," }
        ));
    }
    let doc = format!(
        "{{\"format_version\":[1,0],\"rig\":{{\"name\":\"chain\",\"pixels_per_unit\":1,\"bones\":[{bones}],\"slots\":[],\"attachments\":[],\"draw_order\":[],\"constraints\":[]}},\"clips\":[],\"atlas\":{{\"pages\":[],\"regions\":[]}}}}"
    );
    let (rig, _) = v1::load_json(&doc).unwrap();
    assert_eq!(rig.bones.len(), n);
    assert_eq!(rig.bones[0].subtree_end as usize, n);
    let mut pose = petunia_core::eval::PoseBuffer::new(&rig);
    let mut state = petunia_core::eval::InstanceState::new(1);
    petunia_core::eval::evaluate(&rig, &[], &mut pose, &mut state, 0.0);
}
