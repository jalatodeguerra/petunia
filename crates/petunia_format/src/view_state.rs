//! Per-user view state in `.petunia/view.ron`: visibility, lock, collapse and
//! selection. Never shared through Git, and never fatal: a missing or
//! corrupt file just yields the default state.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use petunia_core::id::*;
use serde::{Deserialize, Serialize};

use crate::error::FormatError;
use crate::project::LOCAL_DIR;
use crate::ron_io::{from_str, to_canonical_string};

pub const VIEW_FILE: &str = "view.ron";
pub const VIEW_STATE_VERSION: u32 = 1;

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Selection {
    #[serde(default)]
    pub skeleton: Option<SkeletonId>,
    #[serde(default)]
    pub clip: Option<ClipId>,
    #[serde(default)]
    pub bones: BTreeSet<BoneId>,
    #[serde(default)]
    pub slots: BTreeSet<SlotId>,
    #[serde(default)]
    pub layer_groups: BTreeSet<LayerGroupId>,
}

/// Last-used export options of this project. Per user, so it lives here and not in the document.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportSettings {
    /// Clip IDs (hex) to export; empty means every clip.
    pub clips: Vec<String>,
    /// `"packed"` or `"grid"`.
    pub layout: String,
    /// Grid columns; 0 picks a near-square grid.
    pub columns: u32,
    pub scale: u32,
    pub padding: u32,
    pub trim: bool,
    /// Clip ID (hex) of the last GIF export; empty means every clip.
    pub gif_clip: String,
    pub gif_scale: u32,
    /// File stem of the runtime export.
    pub runtime_name: String,
    pub runtime_bone_ids: bool,
    /// Folder of the last export.
    pub last_dir: String,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            clips: Vec::new(),
            layout: "packed".into(),
            columns: 0,
            scale: 1,
            padding: 1,
            trim: true,
            gif_clip: String::new(),
            gif_scale: 1,
            runtime_name: String::new(),
            runtime_bone_ids: false,
            last_dir: String::new(),
        }
    }
}

/// Where an imported source file really lives, and whether live reload is paused.
/// Per user: the origin is a path on this machine.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct SourceLink {
    /// Absolute path of the file the user imported from (outside the project folder).
    /// Empty when the project's own copy is the source.
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub paused: bool,
    /// FNV hash of the file bytes the document was last built from; 0 when unknown. A different
    /// hash at the next start means the file changed while Petunia was closed.
    #[serde(default)]
    pub hash: u64,
}

/// IDs are globally unique random values, so plain sets suffice.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ViewState {
    pub version: u32,
    #[serde(default)]
    pub hidden_bones: BTreeSet<BoneId>,
    #[serde(default)]
    pub locked_bones: BTreeSet<BoneId>,
    #[serde(default)]
    pub collapsed_bones: BTreeSet<BoneId>,
    #[serde(default)]
    pub hidden_slots: BTreeSet<SlotId>,
    #[serde(default)]
    pub locked_slots: BTreeSet<SlotId>,
    #[serde(default)]
    pub hidden_layer_groups: BTreeSet<LayerGroupId>,
    #[serde(default)]
    pub locked_layer_groups: BTreeSet<LayerGroupId>,
    #[serde(default)]
    pub collapsed_layer_groups: BTreeSet<LayerGroupId>,
    /// Bones whose channel rows are open in the dope sheet (rows start folded).
    #[serde(default)]
    pub expanded_timeline_bones: BTreeSet<BoneId>,
    #[serde(default)]
    pub selection: Selection,
    #[serde(default)]
    pub export: ExportSettings,
    /// Which canvas point an Aseprite or PNG import puts on the bone origin.
    #[serde(default)]
    pub import_origin: ImportOrigin,
    /// Imported source files by project-relative path.
    #[serde(default)]
    pub sources: BTreeMap<String, SourceLink>,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            version: VIEW_STATE_VERSION,
            hidden_bones: BTreeSet::new(),
            locked_bones: BTreeSet::new(),
            collapsed_bones: BTreeSet::new(),
            hidden_slots: BTreeSet::new(),
            locked_slots: BTreeSet::new(),
            hidden_layer_groups: BTreeSet::new(),
            locked_layer_groups: BTreeSet::new(),
            collapsed_layer_groups: BTreeSet::new(),
            expanded_timeline_bones: BTreeSet::new(),
            selection: Selection::default(),
            export: ExportSettings::default(),
            import_origin: ImportOrigin::default(),
            sources: BTreeMap::new(),
        }
    }
}

/// Load `.petunia/view.ron`. Returns the state and, when the file existed
/// but could not be used, a warning. Missing file: default, no warning.
pub fn load_view_state(project_dir: &Path) -> (ViewState, Option<String>) {
    let path = project_dir.join(LOCAL_DIR).join(VIEW_FILE);
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (ViewState::default(), None),
        Err(e) => {
            return (
                ViewState::default(),
                Some(format!("cannot read view state: {e}")),
            );
        }
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return (
            ViewState::default(),
            Some("view state is not valid UTF-8; using defaults".into()),
        );
    };
    match from_str::<ViewState>(&text) {
        Ok(v) => (v, None),
        Err(e) => (
            ViewState::default(),
            Some(format!("view state is corrupt ({e}); using defaults")),
        ),
    }
}

pub fn save_view_state(project_dir: &Path, state: &ViewState) -> Result<(), FormatError> {
    let dir = project_dir.join(LOCAL_DIR);
    fs::create_dir_all(&dir).map_err(|e| FormatError::io(&dir, e))?;
    let text = to_canonical_string(state).map_err(FormatError::Serialize)?;
    let path = dir.join(VIEW_FILE);
    fs::write(&path, text).map_err(|e| FormatError::io(&path, e))
}

/// Which point of the imported canvas lands on the bone origin.
///
/// Aseprite canvas pixel `(x, y)` is bone-local `(x, -y)` (y up), so without a shift the
/// character hangs below its node. The default puts the feet (bottom centre) on the origin.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportOrigin {
    TopLeft,
    Center,
    #[default]
    BottomCenter,
}

impl ImportOrigin {
    /// The canvas pixel (from the top-left, y down) that becomes the origin. Integer, so
    /// pixel art stays on the grid.
    pub fn canvas_point(self, width: u32, height: u32) -> (u32, u32) {
        match self {
            ImportOrigin::TopLeft => (0, 0),
            ImportOrigin::Center => (width / 2, height / 2),
            ImportOrigin::BottomCenter => (width / 2, height),
        }
    }
}
