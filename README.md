# Petunia

Petunia is a free, open-source desktop tool for rigging and animating 2D sprites,
pixel art and 3D models, built in Rust. Windows first.

Status: early development (P0 foundations).

## Editor

The editor shell is Tauri 2 + three.js over a Rust core. The webview renders a
view model and forwards input; all editor logic (document, undo, Blender-style
keymap, modal G/R/S, picking, camera) lives in the headless `petunia_editor`
crate, on top of the engine-agnostic `petunia_core`.

Run it (needs Node 22+ and the Tauri 2 system dependencies; on Linux:
`libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libayatana-appindicator3-dev`):

```sh
cd apps/petunia && npm ci && npx tauri dev
```

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.
