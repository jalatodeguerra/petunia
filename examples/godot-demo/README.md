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

## The P2 gate scene: `gate.tscn`

A mesh-deformed character ("Pip") with two swappable outfits, walking and idling, played from
`assets/gate.json` (the binary `assets/gate.bin` holds the same rig). The same export is played
by the Bevy example `crates/petunia_bevy/examples/gate.rs` and is part of the shared
conformance set (`crates/petunia_core/tests/conformance/gate.json`), so both runtimes are
checked against the same goldens.

To run it, build the library as above, open `project.godot`, open `gate.tscn` and press F6 (or
set it as the main scene). Keys:

| Key | |
| --- | --- |
| `1` / `2` | casual / armor outfit (`skin`: swaps the torso and cape meshes and every limb sprite) |
| `Space` | walk / idle |
| `F` | flip (mirror the character, also reverses the walk direction) |
| `H` | draw the `body` hitbox outline |

Events (`footstep`, twice per step) are printed to the Output panel. What to look for: the torso
and the cape are skinned meshes that bend with the spine and flutter (a deform track); the cape
trails behind through a FABRIK chain; the legs bend through two-bone IK with planted feet; the
shading on the torso is a clipping layer masked to the (deformed) torso; the eyes blink through a
cel track.

The Petunia project that the export came from is `examples/p2-gate/project` (open it in the
editor); `cargo run -p petunia_cli --example gen_gate` regenerates both the project and the
export, and `cargo test -p petunia_cli --test gate_demo` fails if they are stale.

## Use it in your project

1. Copy `petunia.gdextension` and the built library into your project (adjust the paths).
2. Export your rig from Petunia (runtime JSON + atlas PNG, kept in the same folder).
3. Add a `PetuniaSkeleton2D` node and set `json_path`.

GDScript API:

| Member | |
| --- | --- |
| `json_path`, `animation`, `skin`, `autoplay`, `speed`, `looping`, `flip_h`, `flip_v`, `pixel_snap`, `auto_reload` | exported properties (`looping` overrides the clip's own flag) |
| `play(name) -> bool`, `stop()`, `seek(seconds)`, `is_playing()`, `get_time()` | playback on track 0 |
| `play_track(track, name, weight = 1.0, mask = "", additive = false) -> bool`, `clear_track(track)`, `set_track_weight(track, weight)`, `get_mask_names()` | mix tracks `0..8`; a `mask` (a bone mask name from the file) restricts a track to those bones, their slots and constraints |
| `set_skin(name)`, `set_skins(names) -> bool`, `get_skin_names()`, `get_active_skins()` | skins; `set_skins` layers several over the default skin, later ones winning |
| `get_hitbox_names()`, `get_hitbox_polygon(name) -> PackedVector2Array` | hitbox polygons in node space with Godot axes (Y down); not tied to the slot's visible attachment |
| `get_animation_names()`, `get_animation_duration()`, `get_bone_names()` | queries |
| `get_bone_transform(name) -> Transform2D` | bone world transform in node space, for attaching nodes |
| `reload() -> bool` | re-read the file and atlas after re-exporting, keeping the playing state (tracks, playheads, masks, skins, flip), matched by stable IDs; a broken file is rejected and the running state kept |
| signal `animation_event(name, int_value, float_value, string_value)` | event keys |
| signal `animation_finished(name)`, `track_finished(track, name)` | a non-looping animation ended (track 0, other tracks) |
| signal `reloaded(by_id)` | `reload()` succeeded |

`json_path` takes the JSON export or the binary one (`hero.bin`: same data, a fraction of the
size). Exported games must include them: add `*.json, *.bin` to the export preset's "Filters to
export non-resource files". Texture filtering defaults to nearest for the node. With
`auto_reload` the node checks the file's modification time twice a second and calls `reload()`.

Meshes (skinned and deformed on the CPU by `petunia_core`) draw as triangle arrays with the
atlas texture; clip groups draw the base on a canvas item with `CLIP_AND_DRAW` group mode and the
clipping layers on child items, so layers are masked to the base's alpha. The demo rig has no
meshes or clipping: `gate.tscn` (above) has both, and `crates/petunia_core/tests/conformance/`
holds more rigs that do.

## Regenerate the demo assets

```powershell
cargo run -p petunia_godot --example gen_demo
```

`cargo test -p petunia_godot` fails if the committed assets differ from the generator output.

## Limits

- Slot blend modes other than normal are not applied (the items share the node's material).
- The runtime does not render to its own low-resolution buffer; use the project settings
  above (or a `SubViewport`) for pixel-perfect output.
- A clip group costs one offscreen buffer (Godot's canvas group); keep groups few and small.
