//! Project palettes: plain colour data stored in `ProjectSettings` (straight-alpha sRGB RGBA8).
//! Editing tools live in `petunia_paint` / `petunia_editor`; every edit is a `SetProjectSettings`
//! command, so palettes share the document's undo stack.

use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct PaletteEntry {
    pub color: [u8; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Palette {
    pub name: String,
    #[serde(default)]
    pub entries: Vec<PaletteEntry>,
}
