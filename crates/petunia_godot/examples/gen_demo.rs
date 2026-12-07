//! Regenerate the demo assets: `cargo run -p petunia_godot --example gen_demo [out_dir]`.
//! Default output is `examples/godot-demo/assets`.

#[path = "../tests/common/demo.rs"]
mod demo;

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| {
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/godot-demo/assets"
        )
        .to_string()
    });
    let export = demo::export(&demo::build());
    export
        .write_to_dir(std::path::Path::new(&out))
        .expect("write demo assets");
    println!("wrote {} files to {out}", export.files().len());
}
