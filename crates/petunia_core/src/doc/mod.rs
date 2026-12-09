//! Authoring layer: `Document`, commands, undo history and validation.
//! See design doc section 7.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::clip::AnimationClip;
use crate::id::*;
use crate::skeleton::Skeleton;

pub mod command;
pub mod history;
pub mod palette;
pub mod raster;
pub mod validate;

pub use command::{AppliedCommand, Command, CommandError, DirtySet};
pub use history::{CommandHistory, CommandHost, HistoryEvent};
pub use palette::{Palette, PaletteEntry};
pub use raster::{RasterImage, TILE_SIZE, TileCoord, TileData};
pub use validate::{
    Problem, Severity, check_document, check_document_with_ids, check_skeleton, repair_all, repairs,
};

/// Current project schema version. Bump with a migration in `petunia_format`.
pub const SCHEMA_VERSION: u32 = 2;

/// The source of truth. Editor ECS mirrors it; tools mutate it only through
/// [`Command`]s. Carries no ID generator.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Document {
    pub schema_version: u32,
    pub settings: ProjectSettings,
    pub assets: BTreeMap<AssetId, AssetRef>,
    pub skeletons: BTreeMap<SkeletonId, Skeleton>,
    pub clips: BTreeMap<ClipId, AnimationClip>,
    /// Pixels of drawn cels (P2 tools); empty before then.
    #[serde(default)]
    pub images: BTreeMap<ImageId, RasterImage>,
}

impl Document {
    pub fn new(settings: ProjectSettings) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            settings,
            assets: BTreeMap::new(),
            skeletons: BTreeMap::new(),
            clips: BTreeMap::new(),
            images: BTreeMap::new(),
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ProjectSettings {
    pub name: String,
    /// Chooses which panels and tools the editor shows. UI only.
    pub project_type: ProjectType,
    pub pixel_mode: bool,
    pub default_fps: f32,
    /// Project palettes (colour data for the paint tools and palette swaps). Edited through
    /// `SetProjectSettings`, so every change is one undo step.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub palettes: Vec<Palette>,
}

impl Default for ProjectSettings {
    fn default() -> Self {
        Self {
            name: "Untitled".into(),
            project_type: ProjectType::TwoD,
            pixel_mode: false,
            default_fps: 24.0,
            palettes: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum ProjectType {
    #[default]
    TwoD,
    ThreeD,
    Mixed,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct AssetRef {
    /// Relative to the project folder, '/' separators.
    pub path: String,
}
