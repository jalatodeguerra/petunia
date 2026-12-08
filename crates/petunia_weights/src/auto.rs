//! Automatic weights for a mesh attachment: reads the document, runs the solver and returns the
//! command that applies the result.

use std::collections::BTreeSet;

use petunia_core::doc::{Command, Document};
use petunia_core::id::BoneId;

use crate::heat::{AutoWeightOptions, solve_auto_weights};
use crate::mesh::{MeshData, MeshRef, PlanError};

/// What an automatic-weights run produced.
#[derive(Clone, Debug)]
pub struct AutoWeightPlan {
    /// One command: a `SetWeights` of the changed vertices, wrapped in a `Transaction` with a
    /// `SetMeshBind` when the mesh had no bind pose (or lacked one of the bones). `None` when
    /// nothing changed.
    pub command: Option<Command>,
    /// Written vertices bound by the nearest-bone fallback.
    pub fallback: Vec<u32>,
    /// Number of vertices whose weights changed.
    pub changed: usize,
}

/// Compute automatic weights for the mesh and build the command. Candidate bones are the
/// skeleton's bones; zero-length bones are skipped unless named in `opts.selected_bones`, bones in
/// `opts.exclude_bones` are always skipped, and the skeleton's root bone is skipped unless it is
/// named in `opts.selected_bones` or is the only candidate.
pub fn plan_auto_weights(
    doc: &Document,
    mesh: MeshRef,
    opts: &AutoWeightOptions,
) -> Result<AutoWeightPlan, PlanError> {
    let data = MeshData::read(doc, mesh)?;
    let sk = &doc.skeletons[&mesh.skeleton];
    let selected = |id: &BoneId| opts.selected_bones.as_ref().is_some_and(|s| s.contains(id));
    let mut candidates: Vec<BoneId> = sk
        .bones
        .iter()
        .filter(|(id, b)| !opts.exclude_bones.contains(*id) && (b.length > 0.0 || selected(id)))
        .map(|(id, _)| *id)
        .collect();
    if candidates.len() > 1 {
        candidates.retain(|id| *id != sk.root_bone || selected(id));
    }
    // Locked bones that already carry weight stay in the picture as fixed mass.
    let segments = data.bone_segments(doc, candidates);
    let res = solve_auto_weights(
        &data.positions,
        &data.indices,
        &segments,
        &data.weights,
        opts,
    )?;
    let changed = res.changed.len();
    let command = if res.changed.is_empty() {
        None
    } else {
        Some(data.weights_command(doc, "Automatic weights", res.changed))
    };
    Ok(AutoWeightPlan {
        command,
        fallback: res.fallback,
        changed,
    })
}

/// Convenience: the set of bones a plan's command weights, for UIs.
pub fn weighted_bones(cmd: &Command) -> BTreeSet<BoneId> {
    fn walk(c: &Command, out: &mut BTreeSet<BoneId>) {
        match c {
            Command::SetWeights { changes, .. } => {
                out.extend(changes.iter().flat_map(|(_, w)| w.bones()));
            }
            Command::Transaction { ops, .. } => ops.iter().for_each(|o| walk(o, out)),
            _ => {}
        }
    }
    let mut out = BTreeSet::new();
    walk(cmd, &mut out);
    out
}
