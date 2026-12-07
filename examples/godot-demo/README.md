# Petunia Godot demo

A pixel-art character walking in Godot 4.3+, played by `PetuniaSkeleton2D` from the
`petunia_godot` GDExtension. The scene loads `assets/hero.json` + `assets/hero.atlas.png`,
which `petunia_bake::export_runtime` produced from a procedural rig.

The viewport is 320x180, stretched 4x with the `viewport` mode, so the whole scene renders
at 1x and is upscaled with nearest-neighbour: the pixel-perfect set-up Petunia recommends.

## Build the library (Windows)

Prerequisites: [Rust](https://rustup.rs) (MSVC toolchain, so install the Visual Studio Build
Tools "Desktop development with C++" workload) and Godot 4.3 or newer. No Godot binary or
libclang is needed to compile.

```powershell
cargo build -p petunia_godot --release
mkdir examples\godot-demo\bin -Force
copy target\release\petunia_godot.dll examples\godot-demo\bin\
```

(Linux: `target/release/libpetunia_godot.so`; macOS: `libpetunia_godot.dylib`. All three
paths are listed in `petunia.gdextension`.)

## Run

1. Open Godot, Import, and pick `examples/godot-demo/project.godot`. Godot imports the PNG on
   first open.
2. Press F5. The hero walks, flips at the screen edges and prints `footstep` events.
   Space toggles walk and idle, F toggles pixel snapping.

In the editor the node previews the first pose of its `animation`.

## Use it in your project

1. Copy `petunia.gdextension` and the built library into your project (adjust the paths).
2. Export your rig from Petunia (runtime JSON + atlas PNG, kept in the same folder).
3. Add a `PetuniaSkeleton2D` node and set `json_path`.

GDScript API:

| Member | |
| --- | --- |
| `json_path`, `animation`, `autoplay`, `speed`, `looping`, `flip_h`, `flip_v`, `pixel_snap` | exported properties (`looping` overrides the clip's own flag) |
| `play(name) -> bool`, `stop()`, `seek(seconds)`, `is_playing()`, `get_time()` | playback |
| `get_animation_names()`, `get_animation_duration()`, `get_bone_names()` | queries |
| `get_bone_transform(name) -> Transform2D` | bone world transform in node space, for attaching nodes |
| `reload()` | re-read the JSON and atlas after re-exporting |
| signal `animation_event(name, int_value, float_value, string_value)` | event keys |
| signal `animation_finished(name)` | a non-looping animation ended |

Exported games must include the JSON: add `*.json` to the export preset's "Filters to export
non-resource files". Texture filtering defaults to nearest for the node.

## Regenerate the demo assets

```powershell
cargo run -p petunia_godot --example gen_demo
```

`cargo test -p petunia_godot` fails if the committed assets differ from the generator output.

## Limits

- Slot blend modes other than normal are not applied (one canvas item, one material).
- The runtime does not render to its own low-resolution buffer; use the project settings
  above (or a `SubViewport`) for pixel-perfect output.
- Meshes, deformation and constraints beyond what `petunia_core` evaluates are not drawn.
