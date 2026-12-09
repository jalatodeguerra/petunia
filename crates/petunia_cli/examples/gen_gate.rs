//! Regenerate the P2 gate demo: the Petunia project `examples/p2-gate/project` and its runtime
//! export (`gate.json`, `gate.bin`, atlas PNG) in `examples/godot-demo/assets`.
//!
//! ```text
//! cargo run -p petunia_cli --example gen_gate
//! cargo run -p petunia_cli --example gen_gate -- --preview /tmp/gate-preview
//! ```
//!
//! The project is authored through `petunia_core` commands (`tests/common/gate.rs`); the export
//! goes through `petunia_cli::export::export_doc`, the code `petunia-cli export` runs, on the
//! project as loaded back from disk. `--preview DIR` also writes contact sheets of both outfits
//! (CPU renderer, pixel snapped, 6x) for a quick look without a game engine.

#[path = "../tests/common/gate.rs"]
mod gate;

use std::path::{Path, PathBuf};

use petunia_bake::{DirImages, Image, RenderOptions, Scene, WorldRect, render_pose_at};

fn main() {
    let mut preview: Option<PathBuf> = None;
    let mut paths = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--preview" {
            preview = Some(PathBuf::from(
                args.next().expect("--preview needs a folder"),
            ));
        } else {
            paths.push(PathBuf::from(a));
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let project = paths
        .first()
        .cloned()
        .unwrap_or_else(|| root.join("p2-gate/project"));
    let assets = paths
        .get(1)
        .cloned()
        .unwrap_or_else(|| root.join("godot-demo/assets"));

    let gate = gate::build();
    if project.exists() {
        std::fs::remove_dir_all(&project).expect("clear the old project");
    }
    gate.write_project(&project);
    println!("wrote project to {}", project.display());

    let loaded = petunia_cli::project::open(&project).expect("project opens");
    let files =
        petunia_cli::export::export_doc(&loaded.doc, &project, &assets, &gate::export_opts())
            .expect("export");
    for f in &files {
        println!("wrote {}", f.display());
    }
    if let Some(dir) = preview {
        write_preview(&loaded.doc, &project, &dir);
    }
}

/// Contact sheets: each outfit, walk and idle, a few frames each.
fn write_preview(doc: &petunia_core::doc::Document, project: &Path, dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    let sk = *doc.skeletons.keys().next().unwrap();
    let images = DirImages::new(project, doc);
    let base = Scene::new(doc, sk, &images).expect("scene");
    let clips = base.compile_clips(doc, None).expect("clips");
    let rect = WorldRect {
        left: -16,
        top: 46,
        width: 36,
        height: 50,
    };
    let opts = RenderOptions {
        scale: 6,
        pixel_snap: Some(true),
        ..RenderOptions::default()
    };
    for skin in ["casual", "armor"] {
        let mut scene = base.clone();
        let idx = scene.rig.skin_index(skin).expect("skin");
        scene.rig = scene.rig.with_skins(&[idx]);
        for (id, clip) in &clips {
            let name = &doc.clips[id].name;
            let frames = 8;
            let (w, h) = (rect.width * opts.scale, rect.height * opts.scale);
            let mut sheet = Image::solid(w * frames, h, [40, 44, 66, 255]);
            let duration = clip.clip.duration.as_secs_f64();
            for i in 0..frames {
                let t = duration * i as f64 / frames as f64;
                let frame = render_pose_at(&scene, clip, t, rect, &opts).expect("render");
                // Blend over the background.
                for y in 0..h {
                    for x in 0..w {
                        let p = frame.pixel(x, y);
                        if p[3] > 0 {
                            sheet.set_pixel(x + i * w, y, [p[0], p[1], p[2], 255]);
                        }
                    }
                }
            }
            let path = dir.join(format!("gate_{skin}_{name}.png"));
            std::fs::write(&path, sheet.to_png().unwrap()).unwrap();
            println!("preview {}", path.display());
        }
    }
}
