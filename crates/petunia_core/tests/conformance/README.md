# Cross-runtime conformance fixtures

Shared rigs and golden pose outputs for every Petunia runtime (Godot, Bevy, ...). A runtime loads
the same rig file, replays the same scenarios through its own pipeline and compares with the
goldens, so a bug in an adapter (axis conversion, skin swapping, clip grouping, mix handling,
event timing) shows up as a diff against core.

## Files

| File | What it is |
|------|------------|
| `<rig>.json` | Runtime file (format v2.2, with the hot-reload `ids` table). The atlas page `conformance.atlas.png` is a placeholder: no image ships, only poses are compared. (`gate.json` is the exception: it is the demo's real export, with its real atlas.) |
| `<rig>.golden.json` | A `petunia_core::conformance::GoldenSet`: scenarios (inputs) and the expected `frames` per scenario time. |
| `../conformance_gen.rs` | Builds the rigs from authoring data, writes the files and checks them. |

Rigs:

- `mesh_skins`: weighted meshes (root/spine and arm/hand skinning), a deform track, a hitbox, a
  slot with no default attachment, and three skins: `red` swaps the body mesh (different vertex
  count, so the default skin's deform no longer applies) and the head sprite, `tall` swaps the arm
  mesh and adds a hat; `["red", "tall"]` layers both.
- `clip_groups_events`: clip groups (two clipping layers on one base, a mesh base, a clip group
  inside a half-opacity layer group), events with payloads, attachment swap, colour and draw order
  tracks, a mirrored instance.
- `constraints_masks`: two-bone IK, FABRIK and transform constraints with keyed mix channels, a
  skinned mesh on the IK chain, bone masks `arm` and `tail`, masked and additive mix tracks.
- `gate`: the P2 gate character (`examples/p2-gate`): skins `casual` and `armor` swapping weighted
  torso and cape meshes (with a deform track) and the limb sprites, a cel sequence, a clipping
  layer, two-bone IK legs and a FABRIK cape, `footstep` events, bone masks `upper` and `legs`,
  walk and idle clips. It is a byte copy of `examples/godot-demo/assets/gate.json`, so its
  regions are trimmed like a real export (runtimes compare quads at the original size, see the
  Godot test). Regenerate it with `cargo run -p petunia_cli --example gen_gate`, then bless.

## Golden schema (`schema: 1`)

`GoldenSet { schema, rig_file, tolerance, scenarios }`. Each scenario has inputs and expected
output:

- `skins`: skin names layered over the default skin, later ones winning (`CompiledRig::skin_index`,
  `CompiledRig::with_skins`). Empty = default skin.
- `scale`: instance `skeleton_scale` (`[-1, 1]` mirrors horizontally).
- `tracks`: clips sampled together, in order: `clip` name, optional `mask` name, `weight`,
  `additive`.
- `times`: playhead seconds, unwrapped and ascending. The runtime evaluates once per time on one
  instance, in order, so events fire for the interval since the previous time (the first sample
  includes events at the start). Event times in the fixtures never coincide with a sample time.
- `frames[i]` for `times[i]`, in **core space** (Y up, art pixels):
  `bone_world` (`[a, b, c, d, tx, ty]`: x axis, y axis, translation), `bone_flipped`,
  `slot_attachment` (active attachment index per slot), `slot_color` (before group alpha),
  `draw_order`, `mesh_vertices` (world-space skinned vertices of each slot whose active
  attachment is a mesh), `hitboxes` (world-space polygon of every hitbox attachment),
  `clip_groups` (`{base, layers}` from the frame's draw order and each slot's clip base), `events`.

## How a runtime uses it

1. Load `<rig>.json` with its own loader (JSON, or the binary form of the same file).
2. For each scenario, resolve `skins` and the tracks' masks by name, set `scale`, play all
   `tracks` at each of `times` through the runtime's normal per-frame path, including its adapter.
3. Convert the result back to core space (for Godot: conjugate with `diag(1, -1)` again, i.e. negate
   y) and build a `conformance::Frame`.
4. `conformance::compare_scenario(&expected, &frames, golden.tolerance)` returns the mismatches.
   Tolerance is `|a - b| <= 1e-4 * max(1, |a|)`. Integers, flags, attachment indices, draw order,
   clip groups and events must match exactly. Rust runtimes use the `conformance` feature of
   `petunia_core`; others read the JSON (`mat6` and the field list above are the whole contract).

The Godot runtime does this in `crates/petunia_godot/tests/conformance.rs`.

## Regenerating

```sh
PETUNIA_BLESS=1 cargo test -p petunia_core --all-features --test conformance_gen
```

rewrites every rig file and golden. Without the variable the test fails when a rig file is stale or
when core's evaluator no longer reproduces the committed frames. Review the diff of the golden
files like any behaviour change: other runtimes must then be re-checked.
