//! `petunia_core`: the engine-agnostic data model, math, evaluation and
//! document-editing core shared by the Petunia editor and every runtime.
//!
//! No Bevy, GPU or UI dependencies. See `docs/p0-core-design.md`.

pub mod adapter;
pub mod clip;
#[cfg(feature = "conformance")]
pub mod conformance;
pub mod eval;
pub mod id;
pub mod math;
pub mod runtime;
#[cfg(any(feature = "runtime-json", feature = "runtime-bin"))]
pub mod runtime_format;
pub mod skeleton;
pub mod time;

#[cfg(feature = "authoring")]
pub mod doc;

pub use glam;
