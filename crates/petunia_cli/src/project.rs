//! Loading a project and turning load problems and validation problems into one list.

use std::path::{Path, PathBuf};

use petunia_core::doc::{Document, Severity};
use petunia_core::id::{ClipId, Id, SkeletonId, parse_hex_id};
use petunia_format::{LoadIssueKind, LoadedProject, load_project};
use serde_json::{Value, json};

use crate::{CliError, Ctx, EXIT_INVALID, Result};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Warning,
    Error,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Warning => "warning",
            Level::Error => "error",
        }
    }
}

/// One problem from loading or validating, in a form both outputs share.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Finding {
    pub level: Level,
    /// `"load"` (files could not be read as they are) or `"validate"` (structure).
    pub origin: &'static str,
    pub file: Option<String>,
    pub message: String,
    /// A `--fix` repair exists.
    pub fixable: bool,
}

impl Finding {
    pub fn to_json(&self) -> Value {
        json!({
            "severity": self.level.as_str(),
            "origin": self.origin,
            "file": self.file,
            "message": self.message,
            "fixable": self.fixable,
        })
    }

    pub fn human(&self) -> String {
        match &self.file {
            Some(f) => format!("{}: {f}: {}", self.level.as_str(), self.message),
            None => format!("{}: {}", self.level.as_str(), self.message),
        }
    }
}

/// Open a project folder. A missing folder is an I/O error; damaged content is not (it shows up
/// as findings).
pub fn open(dir: &Path) -> Result<LoadedProject> {
    if !dir.is_dir() {
        return Err(CliError::new(format!(
            "{} is not a project folder",
            dir.display()
        )));
    }
    Ok(load_project(dir)?)
}

/// Why saving `loaded` into `dir` would be unsafe, or `None` when it is fine.
///
/// A journal in `.petunia` means the editor has the project open (or crashed with unsaved work);
/// every save discards it, which would destroy that recovery data. Load errors mean part of the
/// project could not be read, so a save would write back a partial document.
pub fn unsafe_to_save(loaded: &LoadedProject, dir: &Path) -> Option<String> {
    match petunia_format::read_journal(dir) {
        Ok(None) => {}
        Ok(Some(_)) | Err(_) => return Some(JOURNAL_MSG.to_string()),
    }
    let bad: Vec<String> = findings(loaded)
        .into_iter()
        .filter(|f| f.origin == "load" && f.level == Level::Error)
        .map(|f| f.human())
        .collect();
    if bad.is_empty() {
        None
    } else {
        Some(format!(
            "some project files could not be loaded, so saving could lose data ({}); fix them or pass --force",
            bad.join("; ")
        ))
    }
}

pub const JOURNAL_MSG: &str = "the project is open in the editor or has unsaved crash-recovery data; close the editor or pass --force";

/// [`unsafe_to_save`] as an error, unless `force`.
pub fn guard_save(loaded: &LoadedProject, dir: &Path, force: bool) -> Result<()> {
    if force {
        return Ok(());
    }
    match unsafe_to_save(loaded, dir) {
        Some(why) => Err(CliError::new(format!("refusing to save: {why}"))),
        None => Ok(()),
    }
}

/// `canonicalize` without the Windows `\\?\` prefix, so stored paths stay readable and compare
/// equal to what users type.
pub fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    path.canonicalize().map(|p| strip_verbatim(&p))
}

/// Remove a Windows verbatim prefix (`\\?\C:\x` -> `C:\x`, `\\?\UNC\h\s` -> `\\h\s`).
pub fn strip_verbatim(p: &Path) -> PathBuf {
    let Some(s) = p.to_str() else {
        return p.to_path_buf();
    };
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            return PathBuf::from(rest);
        }
    }
    p.to_path_buf()
}

/// Refuse an output folder that is the project or one of its ancestors (the export would write
/// into, and watch would loop on, the project itself).
pub fn check_out(project: &Path, out: &Path) -> Result<()> {
    let proj = canonical(project)?;
    // `out` may not exist yet: resolve its deepest existing ancestor.
    let mut tail = Vec::new();
    let mut base = out.to_path_buf();
    let resolved = loop {
        if let Ok(c) = canonical(&base) {
            break c;
        }
        match (base.file_name().map(ToOwned::to_owned), base.parent()) {
            (Some(n), Some(par)) => {
                tail.push(n);
                base = if par.as_os_str().is_empty() {
                    PathBuf::from(".")
                } else {
                    par.to_path_buf()
                };
            }
            _ => break base.clone(),
        }
    };
    let mut full = resolved;
    full.extend(tail.iter().rev());
    if proj.starts_with(&full) {
        return Err(CliError::new(format!(
            "--out {} is the project folder or contains it; pick a separate output folder",
            out.display()
        )));
    }
    Ok(())
}

/// Every load issue and validation problem of a loaded project.
pub fn findings(loaded: &LoadedProject) -> Vec<Finding> {
    let mut out = Vec::new();
    for i in &loaded.report.issues {
        let level = match i.kind {
            LoadIssueKind::Migrated | LoadIssueKind::AssetCase => Level::Warning,
            _ => Level::Error,
        };
        out.push(Finding {
            level,
            origin: "load",
            file: i.file.clone(),
            message: i.message.clone(),
            fixable: false,
        });
    }
    for p in &loaded.report.validation {
        out.push(Finding {
            level: match p.severity {
                Severity::Warning => Level::Warning,
                Severity::Error => Level::Error,
            },
            origin: "validate",
            file: None,
            message: p.message.clone(),
            fixable: p.repair.is_some(),
        });
    }
    out
}

pub fn count(findings: &[Finding], level: Level) -> usize {
    findings.iter().filter(|f| f.level == level).count()
}

/// Gate for the commands that build output: print the errors and return `Some(EXIT_INVALID)`
/// when the project has any, so nothing is built from a broken project.
pub fn gate(ctx: &mut Ctx, loaded: &LoadedProject, dir: &Path) -> Option<u8> {
    let all = findings(loaded);
    let errors: Vec<_> = all.iter().filter(|f| f.level == Level::Error).collect();
    if errors.is_empty() {
        for f in all.iter().filter(|f| f.level == Level::Warning) {
            ctx.detail(f.human());
        }
        return None;
    }
    for f in &all {
        ctx.error(f.human());
    }
    ctx.error(format!(
        "{}: {} error(s); run `petunia-cli check {}` (and `--fix`)",
        dir.display(),
        errors.len(),
        dir.display()
    ));
    Some(EXIT_INVALID)
}

/// The skeleton to work on: `--skeleton` by name or hex ID, or the only one.
pub fn resolve_skeleton(doc: &Document, want: Option<&str>) -> Result<SkeletonId> {
    let names = || {
        doc.skeletons
            .values()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    match want {
        Some(w) => {
            if let Some((id, _)) = doc.skeletons.iter().find(|(_, s)| s.name == w) {
                return Ok(*id);
            }
            if let Ok(raw) = parse_hex_id(w) {
                let id = SkeletonId::from_raw(raw);
                if doc.skeletons.contains_key(&id) {
                    return Ok(id);
                }
            }
            Err(CliError::new(format!(
                "no skeleton named {w:?} (available: {})",
                names()
            )))
        }
        None => match doc.skeletons.len() {
            0 => Err(CliError::new("the project has no skeleton")),
            1 => Ok(*doc.skeletons.keys().next().expect("one skeleton")),
            _ => Err(CliError::new(format!(
                "the project has several skeletons; pick one with --skeleton ({})",
                names()
            ))),
        },
    }
}

/// A clip of `skeleton` by name or hex ID.
pub fn resolve_clip(doc: &Document, skeleton: SkeletonId, want: &str) -> Result<ClipId> {
    let mine = doc.clips.iter().filter(|(_, c)| c.skeleton == skeleton);
    if let Some((id, _)) = mine.clone().find(|(_, c)| c.name == want) {
        return Ok(*id);
    }
    if let Ok(raw) = parse_hex_id(want) {
        let id = ClipId::from_raw(raw);
        if doc.clips.get(&id).is_some_and(|c| c.skeleton == skeleton) {
            return Ok(id);
        }
    }
    let names: Vec<&str> = mine.map(|(_, c)| c.name.as_str()).collect();
    Err(CliError::new(format!(
        "no clip named {want:?} on this skeleton (available: {})",
        names.join(", ")
    )))
}

/// Create `path`'s parent folders and write `bytes`.
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| CliError::new(format!("cannot create {}: {e}", parent.display())))?;
    }
    std::fs::write(path, bytes)
        .map_err(|e| CliError::new(format!("cannot write {}: {e}", path.display())))
}

pub fn with_ext(path: &Path, ext: &str) -> PathBuf {
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
    {
        path.to_path_buf()
    } else {
        path.with_extension(ext)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbatim_prefixes_are_stripped() {
        let f = |s: &str| strip_verbatim(Path::new(s));
        assert_eq!(f(r"\\?\C:\art\a.png"), PathBuf::from(r"C:\art\a.png"));
        assert_eq!(f(r"\\?\UNC\host\share\a"), PathBuf::from(r"\\host\share\a"));
        assert_eq!(f(r"\\?\Volume{1}\a"), PathBuf::from(r"\\?\Volume{1}\a"));
        assert_eq!(f("/home/a"), PathBuf::from("/home/a"));
    }
}
