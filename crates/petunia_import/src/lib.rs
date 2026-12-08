//! Aseprite and PNG import for Petunia, plus the diff logic behind live reload.
//!
//! Nothing here touches the disk or mints global state. Every entry point takes the
//! current [`Document`] (read only) and an [`IdGen`], and returns an [`ImportOutput`]:
//! one `Command::Transaction` (a single undo step) and the image files the caller must
//! write. File watching and debouncing live in the app.
//!
//! Mapping of an Aseprite file:
//! - each image layer becomes a slot with an `Attachment::Sequence` (default skin);
//! - groups become nested `LayerGroup`s; file order is back to front, so the top layer
//!   draws in front;
//! - drawings become cels. Frames with identical pixels and position, and Aseprite linked
//!   cels, share one `CelId`. An empty frame is a key with no cel;
//! - every cel is exported as `assets/images/<layer-slug>-<attachment-id8>/<cel-id8>.png`
//!   and registered as an asset;
//! - every tag becomes a clip with a stepped cel track per layer, keys at exact ticks.
//!   Without tags one clip spans all frames. Ping-pong and reverse tags are baked.

mod ase;
mod import;
mod plan;
mod png_io;
mod reimport;

use petunia_core::doc::{Command, Document};
use petunia_core::id::*;
use petunia_core::math::Transform2D;
use serde::{Deserialize, Serialize};

pub use ase::{
    AseCel, AseError, AseFrame, AseLayer, AseTag, AsepriteFile, ColorMode, LayerKind, TagDirection,
    parse_aseprite,
};
pub use import::{import_aseprite, import_parsed, import_png};
pub use png_io::{Rgba, decode_png, encode_png};
pub use reimport::{AssetReader, reimport, reimport_parsed};

/// A file the caller must write (or overwrite) under the project folder.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ImageFile {
    /// Project-relative, `/` separators.
    pub path: String,
    pub bytes: Vec<u8>,
}

/// Where imported layers go.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ImportTarget {
    /// Create a new 2D skeleton (root bone at the origin) and put everything on its root bone.
    NewSkeleton { name: String },
    /// Add to an existing skeleton. `bone` defaults to its root bone.
    Existing {
        skeleton: SkeletonId,
        bone: Option<BoneId>,
    },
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

    /// `local_transform` for an attachment whose canvas is `width` x `height`.
    pub fn local_transform(self, width: u32, height: u32) -> Transform2D {
        let (px, py) = self.canvas_point(width, height);
        Transform2D::from_xy(-(px as f32), py as f32)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ImportOptions {
    /// Project-relative path of the source file (for example `assets/hero.aseprite`). It is
    /// registered as an asset and watched for live reload.
    pub source_path: String,
    pub target: ImportTarget,
    /// Name of the clip made when the file has no tags. Defaults to the file stem.
    pub clip_name: Option<String>,
    /// Which canvas point becomes the bone origin.
    pub origin: ImportOrigin,
}

/// What an import or reimport did, beyond the command itself.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct ImportReport {
    pub skeleton: Option<SkeletonId>,
    pub source_asset: Option<AssetId>,
    /// Every layer of the file that has a slot, by layer path.
    pub slots: Vec<(Vec<String>, SlotId)>,
    /// Clips created or updated, by name.
    pub clips: Vec<(String, ClipId)>,
    /// Layers and groups that were hidden in the file. Visibility is per-user view state,
    /// so the caller applies it to its own state.
    pub hidden_layers: Vec<Vec<String>>,
    /// Things skipped or approximated (tilemap layers, unsupported blend modes, ...).
    pub warnings: Vec<String>,
    // Reimport only.
    pub added_layers: Vec<Vec<String>>,
    /// Layers in the document that the file no longer has. They are kept, never deleted.
    pub missing_layers: Vec<Vec<String>>,
    /// Cel assets whose PNG was rewritten: reload their textures.
    pub changed_assets: Vec<AssetId>,
    pub added_cels: usize,
    pub removed_cels: usize,
    /// Cels the file no longer has but that a user clip still keys; kept.
    pub kept_cels: usize,
    /// PNG files of removed cels. They are not deleted, since undo can bring the cel back.
    pub orphaned_files: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ImportOutput {
    /// A `Command::Transaction`. Apply it as one undo step.
    pub command: Command,
    /// PNG files to write. Same content for the same input.
    pub files: Vec<ImageFile>,
    pub report: ImportReport,
}

impl ImportOutput {
    /// True when a reimport found nothing to change.
    pub fn is_noop(&self) -> bool {
        matches!(&self.command, Command::Transaction { ops, .. } if ops.is_empty())
            && self.files.is_empty()
    }

    /// Apply the command to `doc`.
    pub fn apply(&self, doc: &mut Document) -> Result<(), petunia_core::doc::CommandError> {
        doc.apply(self.command.clone()).map(|_| ())
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ImportError {
    Aseprite(AseError),
    Png(String),
    SkeletonNotFound(SkeletonId),
    BoneNotFound(BoneId),
    /// First import of a file the document already imported. Use `reimport`.
    AlreadyImported(String),
    /// Reimport of a file that was never imported.
    NotImported(String),
}

impl From<AseError> for ImportError {
    fn from(e: AseError) -> Self {
        ImportError::Aseprite(e)
    }
}

impl core::fmt::Display for ImportError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ImportError::Aseprite(e) => write!(f, "{e}"),
            ImportError::Png(e) => write!(f, "png: {e}"),
            ImportError::SkeletonNotFound(s) => write!(f, "skeleton {s} not found"),
            ImportError::BoneNotFound(b) => write!(f, "bone {b} not found"),
            ImportError::AlreadyImported(p) => write!(f, "{p} was already imported; reimport it"),
            ImportError::NotImported(p) => write!(f, "{p} was never imported"),
        }
    }
}

impl std::error::Error for ImportError {}

/// Lower-case ASCII slug for file names. Never empty.
pub(crate) fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    let out: String = out.chars().take(32).collect();
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() { "layer".into() } else { out }
}

/// `assets/images/<layer-slug>-<attachment id8>/<cel id8>.png`
pub(crate) fn cel_path(layer_name: &str, att: AttachmentId, cel: CelId) -> String {
    format!(
        "assets/images/{}-{}/{}.png",
        slug(layer_name),
        att.short_hex(),
        cel.short_hex()
    )
}

pub(crate) fn file_stem(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((s, _)) if !s.is_empty() => s.to_string(),
        _ => name.to_string(),
    }
}
