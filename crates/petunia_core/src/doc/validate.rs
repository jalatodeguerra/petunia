//! Structural invariants and load-time validation with repairs.
//! Shared by `Document::apply`, `compile_rig`, the loader and `petunia check`.

use crate::id::SkeletonId;
use crate::skeleton::Skeleton;

/// Severity of a validation problem.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Severity {
    Warning,
    Error,
}

/// One validation problem, with an optional repair.
#[derive(Clone, PartialEq, Debug)]
pub struct Problem {
    pub severity: Severity,
    pub message: String,
    /// Command (usually a Transaction) that fixes it, if a one-click repair exists.
    pub repair: Option<super::Command>,
}

/// Check the 9 structural invariants of design doc section 5 on one skeleton.
pub fn check_skeleton(id: SkeletonId, s: &Skeleton) -> Vec<Problem> {
    todo!("doc agent: check_skeleton {id:?} {s:?}")
}

/// Validate the whole document (skeletons, clips vs targets, cels, images).
pub fn check_document(doc: &super::Document) -> Vec<Problem> {
    todo!("doc agent: check_document {doc:?}")
}
