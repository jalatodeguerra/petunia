#![allow(clippy::needless_range_loop)]
//! `petunia_weights`: automatic bone weights and weight painting for 2D meshes.
//!
//! - [`solve_auto_weights`]: heat diffusion (cotangent Laplacian, nearest visible bone heat,
//!   conjugate gradient) over a triangle mesh, with selected vertices / bones, bone locks and a
//!   nearest-bone fallback that reports the vertices it handled.
//! - [`plan_auto_weights`]: the same on a mesh attachment of a `Document`, producing one
//!   `Command` (a `SetWeights`, plus `SetMeshBind` in a `Transaction` when the bind pose is
//!   missing).
//! - [`WeightBrushTarget`]: a `petunia_paint::BrushTarget` that paints vertex weights (add,
//!   subtract, replace, smooth) and finishes into one `SetWeights`.
//! - [`sparse`]: the small CSR matrix and conjugate gradient solver behind it.

pub mod auto;
pub mod heat;
pub mod mesh;
pub mod paint;
pub mod sparse;

pub use auto::{AutoWeightPlan, plan_auto_weights, weighted_bones};
pub use heat::{AutoWeightOptions, AutoWeightResult, BoneSegment, WeightError, solve_auto_weights};
pub use mesh::{MeshData, MeshRef, PlanError};
pub use paint::{WeightBrushTarget, WeightPaintMode};
