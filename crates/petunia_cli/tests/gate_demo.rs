//! The P2 gate demo is reproducible: the committed Petunia project (`examples/p2-gate/project`)
//! and the committed runtime export (`examples/godot-demo/assets/gate.*`) are exactly what the
//! generator (`cargo run -p petunia_cli --example gen_gate`) produces, the project passes
//! `petunia-cli check --strict`, and `petunia-cli export` reproduces the assets byte for byte.

#[path = "common/gate.rs"]
mod gate;

use std::fs;
use std::path::{Path, PathBuf};

const GATE: &str = "run `cargo run -p petunia_cli --example gen_gate`";

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples")
}

fn cli(args: &[&str]) -> (u8, String, String) {
    let mut full = vec!["petunia-cli"];
    full.extend_from_slice(args);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = petunia_cli::run(full, &mut out, &mut err);
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

/// Project-relative paths of every file under `dir`.
fn list(dir: &Path, prefix: &str, out: &mut Vec<String>) {
    for e in fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        let rel = format!("{prefix}{}", e.file_name().to_str().unwrap());
        if e.file_type().unwrap().is_dir() {
            list(&e.path(), &format!("{rel}/"), out);
        } else {
            out.push(rel);
        }
    }
}

#[test]
fn committed_project_is_current() {
    let dir = examples().join("p2-gate/project");
    let built = gate::build();
    // Deterministic across runs.
    assert_eq!(built.project_files(), gate::build().project_files());
    let files = built.project_files();
    for (rel, bytes) in &files {
        let on_disk =
            fs::read(dir.join(rel)).unwrap_or_else(|e| panic!("missing {rel}: {e}; {GATE}"));
        assert!(on_disk == *bytes, "{rel} is stale; {GATE}");
    }
    let mut disk = Vec::new();
    list(&dir, "", &mut disk);
    disk.sort();
    let expected: Vec<&String> = files.iter().map(|f| &f.0).collect();
    assert_eq!(
        disk.iter().collect::<Vec<_>>(),
        expected,
        "stray files; {GATE}"
    );
}

#[test]
fn project_passes_check() {
    let dir = examples().join("p2-gate/project");
    let (code, out, err) = cli(&["check", dir.to_str().unwrap(), "--strict"]);
    assert_eq!(code, 0, "check failed:\n{out}\n{err}");
}

#[test]
fn cli_export_reproduces_the_committed_assets() {
    let project = examples().join("p2-gate/project");
    let committed = examples().join("godot-demo/assets");
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("out");
    let (code, stdout, stderr) = cli(&[
        "export",
        project.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--format",
        "both",
        "--bone-ids",
        "--pixel-perfect",
        "--name",
        "gate",
    ]);
    assert_eq!(code, 0, "export failed:\n{stdout}\n{stderr}");
    let mut files = Vec::new();
    list(&out, "", &mut files);
    files.sort();
    assert_eq!(files, ["gate.atlas.png", "gate.bin", "gate.json"]);
    for f in &files {
        let made = fs::read(out.join(f)).unwrap();
        let on_disk =
            fs::read(committed.join(f)).unwrap_or_else(|e| panic!("missing {f}: {e}; {GATE}"));
        assert!(made == on_disk, "{f} is stale; {GATE}");
    }
    // The shared conformance copy is the same file.
    let shared = examples().join("../crates/petunia_core/tests/conformance/gate.json");
    assert_eq!(
        fs::read(&shared).unwrap(),
        fs::read(out.join("gate.json")).unwrap(),
        "conformance gate.json is stale; {GATE}, then PETUNIA_BLESS=1 on conformance_gen"
    );
}

/// The exported file carries what the gate promises.
#[test]
fn export_has_the_advertised_features() {
    use petunia_core::runtime::CompiledAttachmentKind;
    let json = fs::read_to_string(examples().join("godot-demo/assets/gate.json")).unwrap();
    let (rig, clips) = petunia_core::runtime_format::v2::load_json(&json).unwrap();
    for bone in [
        "spine1",
        "spine2",
        "spine3",
        "thigh_front",
        "shin_front",
        "cape3",
    ] {
        assert!(rig.bone_index(bone).is_some(), "bone {bone}");
    }
    assert!(rig.skin_index("casual").is_some() && rig.skin_index("armor").is_some());
    assert_eq!(rig.constraints.len(), 3);
    assert!(rig.slots.iter().any(|s| s.clip_to_below));
    let meshes = rig
        .skins
        .iter()
        .flat_map(|s| s.attachments.iter())
        .filter(|e| matches!(&e.payload.kind, CompiledAttachmentKind::Mesh(m) if m.is_weighted()))
        .count();
    assert_eq!(meshes, 4, "a torso and a cape per outfit");
    assert!(
        rig.attachments
            .iter()
            .any(|a| matches!(a.kind, CompiledAttachmentKind::Sequence { .. }))
    );
    assert_eq!(clips.len(), 2);
    assert!(clips.iter().any(|c| !c.deform_tracks.is_empty()));
    assert!(clips.iter().any(|c| !c.events.is_empty()));
    assert!(rig.masks.len() == 2 && rig.events.iter().any(|e| e.name == "footstep"));
}
