//! Per-user view state in `.petunia/view.ron`: visibility, lock, collapse and
//! selection. Never shared through Git, and never fatal: a missing or
//! corrupt file just yields the default state.

use std::collections::BTreeSet;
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
