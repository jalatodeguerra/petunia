//! Versioned runtime transfer formats.
//!
//! [`v2`] is the current writer; [`bin`] (feature `runtime-bin`) is its compact binary encoding.
//! [`v1`] files still load: [`load_json`] reads either, picking the
//! version from `format_version`.
pub mod v1;
pub mod v2;
#[cfg(feature = "runtime-bin")]
pub mod bin;

use crate::runtime::{CompiledClip, CompiledRig};
pub use v1::FormatError;

#[cfg(feature = "runtime-json")]
/// Parse and validate a runtime file of any supported major version (1 or 2).
pub fn load_json(text: &str) -> Result<(CompiledRig, Vec<CompiledClip>), FormatError> {
    #[derive(serde::Deserialize)]
    struct Probe {
        format_version: (u16, u16),
    }
    let probe: Probe = serde_json::from_str(text).map_err(|e| FormatError::Json(e.to_string()))?;
    match probe.format_version.0 {
        v1::MAJOR => v1::load_json(text),
        v2::MAJOR => v2::load_json(text),
        found => Err(FormatError::UnsupportedMajor {
            found,
            supported: v2::MAJOR,
        }),
    }
}

/// A runtime file of any supported version, validated and converted.
#[derive(Clone, PartialEq, Debug)]
pub struct Loaded {
    pub rig: CompiledRig,
    pub clips: Vec<CompiledClip>,
    pub atlas: v1::Atlas,
    /// `BoneId` table (16-hex strings), if the file has one.
    pub bone_ids: Option<Vec<String>>,
    /// Hot-reload ID table of a 2.2+ file that has one.
    pub ids: Option<v2::IdTable>,
    /// Major version of the file that was read.
    pub major: u16,
}

#[cfg(feature = "runtime-json")]
/// Like [`load_json`], also returning the atlas and bone id table.
pub fn load_file_json(text: &str) -> Result<Loaded, FormatError> {
    #[derive(serde::Deserialize)]
    struct Probe {
        format_version: (u16, u16),
    }
    let probe: Probe = serde_json::from_str(text).map_err(|e| FormatError::Json(e.to_string()))?;
    match probe.format_version.0 {
        v1::MAJOR => {
            let f = v1::parse_json(text)?;
            let (rig, clips) = v1::from_runtime_file(&f)?;
            Ok(Loaded {
                rig,
                clips,
                atlas: f.atlas,
                bone_ids: f.bone_ids,
                ids: None,
                major: v1::MAJOR,
            })
        }
        v2::MAJOR => {
            let f = v2::parse_json(text)?;
            let (rig, clips) = v2::from_runtime_file(&f)?;
            Ok(Loaded {
                rig,
                clips,
                atlas: f.atlas,
                bone_ids: f.bone_ids,
                ids: f.ids,
                major: v2::MAJOR,
            })
        }
        found => Err(FormatError::UnsupportedMajor {
            found,
            supported: v2::MAJOR,
        }),
    }
}
