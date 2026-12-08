//! Linked source files (Aseprite files and imported PNGs): finding them, reimporting them and
//! keeping the per-user source links (`.petunia/view.ron`) current. Shared by `import`,
//! `reimport` and `watch`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use petunia_core::doc::Document;
use petunia_core::id::IdGen;
use petunia_format::hash::fnv1a64;
use petunia_format::{ImportOrigin, SourceLink, ViewState};
use petunia_import::{ImportOutput, reimport};

use crate::{CliError, Result};

/// Folder of the copies of imported files that live outside the project.
pub const SOURCE_DIR: &str = "assets/source";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Aseprite,
    Png,
}

impl Kind {
    pub fn from_path(p: &str) -> Option<Self> {
        match p.rsplit('.').next()?.to_ascii_lowercase().as_str() {
            "aseprite" | "ase" => Some(Kind::Aseprite),
            "png" => Some(Kind::Png),
            _ => None,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Outcome {
    Unchanged,
    /// What changed, for the log.
    Updated(String),
    Skipped(String),
}

/// Project-relative paths of every source the project is linked to and the document knows.
pub fn linked_sources(doc: &Document, view: &ViewState) -> Vec<String> {
    let known: BTreeSet<&str> = doc.assets.values().map(|a| a.path.as_str()).collect();
    let mut set: BTreeSet<String> = view
        .sources
        .keys()
        .filter(|k| known.contains(k.as_str()))
        .cloned()
        .collect();
    for p in &known {
        if Kind::from_path(p) == Some(Kind::Aseprite) {
            set.insert((*p).to_string());
        }
    }
    set.into_iter().collect()
}

/// Where the live copy of `rel` is: its recorded origin outside the project, or the project's own
/// file.
pub fn source_file(dir: &Path, view: &ViewState, rel: &str) -> PathBuf {
    match view.sources.get(rel) {
        Some(l) if !l.origin.is_empty() => PathBuf::from(&l.origin),
        _ => dir.join(rel),
    }
}

pub fn write_rel(dir: &Path, rel: &str, bytes: &[u8]) -> Result<()> {
    if rel.is_empty()
        || rel.contains('\\')
        || Path::new(rel)
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return Err(CliError::new(format!("unsafe project path {rel:?}")));
    }
    crate::project::write_file(&dir.join(rel), bytes)
}

/// Write the files of an import and apply its command to `doc`.
///
/// The command is applied to a copy first and the image files are written only when that works;
/// if writing fails, the files already written are put back as they were.
pub fn commit(dir: &Path, doc: &mut Document, out: &ImportOutput) -> Result<()> {
    let mut next = doc.clone();
    out.apply(&mut next)
        .map_err(|e| CliError::new(format!("cannot apply the import: {e:?}")))?;
    let mut undo: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::new();
    for f in &out.files {
        let before = std::fs::read(dir.join(&f.path)).ok();
        if let Err(e) = write_rel(dir, &f.path, &f.bytes) {
            for (path, old) in undo.into_iter().rev() {
                let _ = match old {
                    Some(b) => std::fs::write(&path, b),
                    None => std::fs::remove_file(&path),
                };
            }
            return Err(e);
        }
        undo.push((dir.join(&f.path), before));
    }
    *doc = next;
    Ok(())
}

/// Record that the document now matches `bytes` of the source at `rel`.
pub fn record(view: &mut ViewState, rel: &str, origin: Option<&Path>, bytes: &[u8]) {
    let link = view.sources.entry(rel.to_string()).or_default();
    if let Some(o) = origin {
        link.origin = o.display().to_string();
    }
    link.hash = fnv1a64(bytes);
}

/// Bring the document up to date with source `rel`. Unless `force`, a file whose hash equals the
/// recorded one is skipped without parsing it.
pub fn reload(
    dir: &Path,
    doc: &mut Document,
    view: &mut ViewState,
    ids: &mut IdGen,
    rel: &str,
    force: bool,
) -> Result<Outcome> {
    let link = view
        .sources
        .get(rel)
        .cloned()
        .unwrap_or_else(SourceLink::default);
    if link.paused {
        return Ok(Outcome::Skipped("paused".into()));
    }
    let Some(kind) = Kind::from_path(rel) else {
        return Ok(Outcome::Skipped("not an Aseprite or PNG file".into()));
    };
    let from = source_file(dir, view, rel);
    let bytes = std::fs::read(&from)
        .map_err(|e| CliError::new(format!("cannot read {}: {e}", from.display())))?;
    if !force && link.hash != 0 && link.hash == fnv1a64(&bytes) {
        return Ok(Outcome::Unchanged);
    }
    let outside = !link.origin.is_empty();
    let copy_if_outside = |bytes: &[u8]| -> Result<bool> {
        if !outside {
            return Ok(false);
        }
        let mine = dir.join(rel);
        if std::fs::read(&mine).ok().as_deref() == Some(bytes) {
            return Ok(false);
        }
        write_rel(dir, rel, bytes)?;
        Ok(true)
    };
    let outcome = match kind {
        // A PNG source carries no structure to diff: refreshing it is a file copy.
        Kind::Png => {
            if copy_if_outside(&bytes)? {
                Outcome::Updated("pixels refreshed".into())
            } else {
                Outcome::Unchanged
            }
        }
        Kind::Aseprite => {
            let reader = |p: &str| std::fs::read(dir.join(p)).ok();
            let out = reimport(doc, &bytes, rel, None, view_origin(view), ids, &reader)
                .map_err(|e| CliError::new(format!("{rel}: {e}")))?;
            if out.is_noop() {
                copy_if_outside(&bytes)?;
                Outcome::Unchanged
            } else {
                let r = &out.report;
                let mut parts = Vec::new();
                if !r.added_layers.is_empty() {
                    parts.push(format!("{} layer(s) added", r.added_layers.len()));
                }
                if !r.missing_layers.is_empty() {
                    parts.push(format!(
                        "{} layer(s) no longer in the file",
                        r.missing_layers.len()
                    ));
                }
                if r.added_cels > 0 || r.removed_cels > 0 {
                    parts.push(format!("+{} / -{} cel(s)", r.added_cels, r.removed_cels));
                }
                if !r.changed_assets.is_empty() {
                    parts.push(format!("{} image(s) changed", r.changed_assets.len()));
                }
                parts.extend(r.warnings.iter().cloned());
                commit(dir, doc, &out)?;
                copy_if_outside(&bytes)?;
                Outcome::Updated(parts.join(", "))
            }
        }
    };
    record(view, rel, None, &bytes);
    Ok(outcome)
}

/// The import origin new attachments of a reimport use (kept in the view state like the editor).
pub fn view_origin(view: &ViewState) -> ImportOrigin {
    view.import_origin
}
