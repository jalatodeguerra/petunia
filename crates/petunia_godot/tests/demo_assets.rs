//! The committed demo assets are exactly what the generator produces.
//! Regenerate with `cargo run -p petunia_godot --example gen_demo`.

mod common;
use common::demo;
use std::path::Path;

#[test]
fn committed_demo_assets_are_current() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/godot-demo/assets");
    let export = demo::export(&demo::build());
    // Deterministic across runs.
    assert_eq!(export, demo::export(&demo::build()));
    for f in export.files() {
        let on_disk = std::fs::read(dir.join(&f.path))
            .unwrap_or_else(|e| panic!("missing {}: {e}; run the gen_demo example", f.path));
        assert!(
            on_disk == f.bytes,
            "{} is stale; run the gen_demo example",
            f.path
        );
    }
}

#[test]
fn gdextension_files_agree() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let a = std::fs::read_to_string(root.join("petunia.gdextension")).unwrap();
    let b = std::fs::read_to_string(root.join("../../examples/godot-demo/petunia.gdextension"))
        .unwrap();
    assert_eq!(a, b);
    assert!(a.contains("entry_symbol = \"gdext_rust_init\""));
}
