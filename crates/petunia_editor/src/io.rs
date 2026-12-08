//! Importing, live reload, autosave and crash recovery for an open project.
//!
//! All of it hangs off [`Editor`]; the Tauri shell only picks files and folders, and calls
//! [`Editor::poll_background`] a few times a second.
//!
//! # File layout decisions
//!
//! * An imported source file outside the project folder is copied to `assets/source/<name>`
//!   (a numeric suffix avoids clashes with a different file of the same name). A file already
//!   inside the project folder is used where it is. Generated cel images follow the import crate
//!   (`assets/images/<layer>-<id>/<cel>.png`). The project never refers to a path outside itself.
//! * Live reload watches the file the user imported from (the *origin*), not the copy: on a change
//!   the new bytes are copied over the project's copy and diffed in. The origin is per-user data
//!   and lives in `.petunia/view.ron`, next to the pause flag and the export settings.
//! * An untitled project has no folder, so imports are *staged* in memory (see
//!   [`ImageStore::stage`]) and written by the first save. Requiring a save before the first
//!   import would break the "open Aseprite file, start rigging" flow for no benefit.
//! * Undo never deletes files. Files of undone or replaced cels stay as orphans.
//!
//! # Crash recovery
//!
//! * A project with a folder appends every history event to `.petunia/journal.log` (debounced
//!   about [`JOURNAL_FLUSH_MS`]); saving clears it. Opening a project whose journal has records
//!   offers "Recover unsaved changes" or "Discard"; a journal whose base hash does not match the
//!   saved files is refused (discard only).
//! * An untitled project is snapshotted every [`SNAPSHOT_MS`] while it has changes into the app's
//!   autosave folder; the next start offers to recover the newest snapshot.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

use petunia_core::doc::{Command, HistoryEvent};
use petunia_core::id::{AssetId, IdGen, SkeletonId};
use petunia_core::skeleton::Skeleton;
use petunia_format::hash::fnv1a64;
use petunia_format::{
    ExportSettings, Journal, RecordKind, SourceLink, ViewState, discard_journal,
    hash_project_files, load_view_state, read_journal, recover, save_project, save_view_state,
};
use petunia_import::{
    ImportError, ImportOptions, ImportOrigin, ImportOutput, ImportTarget, import_aseprite,
    import_png, import_psd, reimport, reimport_psd,
};
use serde::Serialize;

use crate::editor::Editor;
use crate::images::resolve_asset;
use crate::watch::{DEBOUNCE_MS, Debouncer, SourceWatcher, watch_key};

/// How long journal events may wait in memory before they are appended to the file.
pub const JOURNAL_FLUSH_MS: u64 = 750;
/// Minimum time between snapshots of an untitled project.
pub const SNAPSHOT_MS: u64 = 15_000;
/// Where copies of imported files go.
pub const SOURCE_DIR: &str = "assets/source";
const LOCK_FILE: &str = "owner.lock";

/// True when another running process holds the snapshot folder.
fn snapshot_in_use(dir: &Path) -> bool {
    let Ok(f) = fs::OpenOptions::new().write(true).open(dir.join(LOCK_FILE)) else {
        return false;
    };
    matches!(f.try_lock(), Err(fs::TryLockError::WouldBlock))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ImportKind {
    Aseprite,
    Psd,
    Png,
}

impl ImportKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "aseprite" => Some(Self::Aseprite),
            "psd" => Some(Self::Psd),
            "png" => Some(Self::Png),
            _ => None,
        }
    }

    /// From a file name's extension.
    pub fn from_path(p: &str) -> Option<Self> {
        let ext = p.rsplit('.').next()?.to_ascii_lowercase();
        match ext.as_str() {
            "aseprite" | "ase" => Some(Self::Aseprite),
            "psd" => Some(Self::Psd),
            "png" => Some(Self::Png),
            _ => None,
        }
    }
}

/// What an import or a reload did, for the report dialog and the status bar.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSummary {
    /// Project-relative path of the source copy.
    pub source: String,
    pub file_name: String,
    pub layers: Vec<String>,
    pub clips: Vec<String>,
    pub warnings: Vec<String>,
    /// The file was already in the project, so it was reloaded instead.
    pub reloaded: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReloadOutcome {
    /// Nothing differed from what the project already has.
    Unchanged,
    Reloaded,
    /// The editor is in the middle of a gesture; try again later.
    Deferred,
    /// The source is not part of the document (undone import).
    Skipped,
}

#[derive(Clone, Debug)]
pub struct SourceState {
    /// Where the user imported from, when that is outside the project folder.
    pub origin: Option<PathBuf>,
    pub paused: bool,
    last_hash: u64,
    last_error: Option<String>,
    watch: Option<PathBuf>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryKind {
    /// A journal in the project folder.
    Journal,
    /// A snapshot of an untitled project.
    Untitled,
}

/// An unresolved "recover or discard" question for the user.
#[derive(Clone, Debug)]
pub struct RecoveryOffer {
    pub kind: RecoveryKind,
    pub name: String,
    pub detail: String,
    /// False when the journal must be refused (only discarding is possible).
    pub can_recover: bool,
    /// The project folder (journal) or the snapshot folder (untitled).
    pub dir: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryView {
    pub kind: RecoveryKind,
    pub name: String,
    pub detail: String,
    pub can_recover: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceView {
    pub path: String,
    pub name: String,
    /// Where the file is watched.
    pub origin: String,
    pub live: bool,
    pub missing: bool,
    pub error: Option<String>,
}

#[derive(Debug)]
pub struct IoState {
    pub sources: BTreeMap<String, SourceState>,
    watcher: Option<SourceWatcher>,
    debounce: Debouncer<String>,
    clock: Instant,
    pub export: ExportSettings,
    pub import_origin: ImportOrigin,
    journal: Option<Journal>,
    /// Do not write a journal this session (the user kept a refused one).
    journal_blocked: bool,
    journal_error: Option<String>,
    pending_events: Vec<HistoryEvent>,
    pending_since: Option<u64>,
    /// Where snapshots of untitled projects go (set by the shell).
    pub autosave_root: Option<PathBuf>,
    autosave_id: String,
    snapshot_due: bool,
    last_snapshot: Option<u64>,
    pub recovery: Option<RecoveryOffer>,
    /// Held while this session owns its snapshot folder, so another instance's startup scan can
    /// tell a live session from a crashed one (the OS drops the lock when the process dies).
    snapshot_lock: Option<fs::File>,
}

impl Default for IoState {
    fn default() -> Self {
        let mut ids = IdGen::from_entropy();
        Self {
            sources: BTreeMap::new(),
            watcher: None,
            debounce: Debouncer::new(DEBOUNCE_MS),
            clock: Instant::now(),
            export: ExportSettings::default(),
            import_origin: ImportOrigin::default(),
            journal: None,
            journal_blocked: false,
            journal_error: None,
            pending_events: Vec::new(),
            pending_since: None,
            autosave_root: None,
            autosave_id: petunia_core::id::Id::short_hex(ids.mint::<SkeletonId>()),
            snapshot_due: false,
            last_snapshot: None,
            recovery: None,
            snapshot_lock: None,
        }
    }
}

impl IoState {
    pub fn now_ms(&self) -> u64 {
        u64::try_from(self.clock.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// The folder this session snapshots its untitled project into.
    pub fn snapshot_dir(&self) -> Option<PathBuf> {
        self.autosave_root
            .as_ref()
            .map(|r| r.join(&self.autosave_id))
    }
}

fn check_rel(rel: &str) -> Result<(), String> {
    let p = Path::new(rel);
    if rel.is_empty()
        || rel.contains('\\')
        || p.components().any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(format!("unsafe project path {rel:?}"));
    }
    Ok(())
}

fn file_name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

fn unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Editor {
    // ----- project files -----

    /// Put `bytes` at project-relative `rel`: on disk when the project has a folder, in memory
    /// until the first save otherwise.
    fn store_file(&mut self, rel: &str, bytes: Vec<u8>) -> Result<(), String> {
        check_rel(rel)?;
        match self.path.clone() {
            Some(dir) => {
                let full = dir.join(rel);
                if let Some(parent) = full.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
                }
                fs::write(&full, bytes)
                    .map_err(|e| format!("cannot write {}: {e}", full.display()))?;
                self.images.clear_cache();
            }
            None => self.images.stage(rel, bytes),
        }
        Ok(())
    }

    fn check_can_edit(&self) -> Result<(), String> {
        if self.history.in_transaction() {
            return Err("Finish the running operation first".into());
        }
        if self.io.recovery.is_some() {
            return Err("Answer the recovery question first".into());
        }
        if let (Some(_), Some(why)) = (&self.path, &self.read_only) {
            return Err(format!("this project is read-only ({why})"));
        }
        Ok(())
    }

    /// The project-relative path for an imported file, and its origin when it is outside the
    /// project. Reuses the path of a file imported before (same origin).
    fn allocate_source(&self, file: &Path) -> Result<(String, Option<PathBuf>, bool), String> {
        let canon = file
            .canonicalize()
            .map_err(|e| format!("cannot open {}: {e}", file.display()))?;
        if let Some(dir) = &self.path
            && let Ok(root) = dir.canonicalize()
            && let Ok(inside) = canon.strip_prefix(&root)
        {
            let rel = inside
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let known = self.doc.assets.values().any(|a| a.path == rel);
            return Ok((rel, None, known));
        }
        let name = file_name_of(&canon);
        let (stem, ext) = match name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
            _ => (name.clone(), String::new()),
        };
        for n in 1.. {
            let cand = if n == 1 {
                format!("{SOURCE_DIR}/{name}")
            } else {
                format!("{SOURCE_DIR}/{stem}-{n}{ext}")
            };
            let in_doc = self.doc.assets.values().any(|a| a.path == cand);
            let staged = self.images.staged_paths().any(|p| p == cand);
            let on_disk = self
                .path
                .as_ref()
                .is_some_and(|d| d.join(&cand).exists() && !in_doc);
            if in_doc {
                let same = self
                    .io
                    .sources
                    .get(&cand)
                    .and_then(|s| s.origin.as_ref())
                    .is_some_and(|o| o.canonicalize().ok().as_deref() == Some(canon.as_path()));
                if same {
                    return Ok((cand, Some(canon), true));
                }
            } else if !on_disk && !staged {
                return Ok((cand, Some(canon), false));
            } else if staged || on_disk {
                // A leftover copy of the same file (e.g. after an undone import) is reused.
                let same_origin = self
                    .io
                    .sources
                    .get(&cand)
                    .and_then(|s| s.origin.as_ref())
                    .is_some_and(|o| o.canonicalize().ok().as_deref() == Some(canon.as_path()));
                if same_origin {
                    return Ok((cand, Some(canon), false));
                }
            }
        }
        unreachable!("the suffix loop only ends by returning")
    }

    // ----- import -----

    /// Choose which canvas point later imports put on the bone origin (kept per project in
    /// the view state). Existing attachments are never moved.
    pub fn set_import_origin(&mut self, origin: ImportOrigin) {
        if self.io.import_origin != origin {
            self.io.import_origin = origin;
            self.persist_view_state();
        }
    }

    /// Import an Aseprite, PSD or PNG file into the current skeleton (a new skeleton when the project
    /// has none). One undo step. The result is also written to the status bar.
    pub fn import_file(&mut self, file: &Path, kind: ImportKind) -> Result<ImportSummary, String> {
        self.check_can_edit()?;
        let (rel, origin, known) = self.allocate_source(file)?;
        let file_name = file_name_of(file);
        if known {
            // The same file again: bring it up to date instead of duplicating its layers.
            if !self.io.sources.contains_key(&rel) {
                let st = self.source_state(&rel, origin.clone(), &[]);
                self.io.sources.insert(rel.clone(), st);
                self.rewatch_all();
            }
            let outcome = self.reload_source(&rel, true)?;
            let note = match outcome {
                ReloadOutcome::Unchanged => "is already imported and up to date",
                _ => "was already imported; reloaded it",
            };
            self.message = format!("{file_name} {note}");
            return Ok(ImportSummary {
                source: rel,
                file_name,
                reloaded: true,
                ..ImportSummary::default()
            });
        }
        let bytes = fs::read(file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
        let target = match self.skeleton() {
            Some(sk) => ImportTarget::Existing {
                skeleton: self.skeleton_id(),
                bone: self.selection.active.filter(|b| sk.bones.contains_key(b)),
            },
            None => ImportTarget::NewSkeleton {
                name: self.doc.settings.name.clone(),
            },
        };
        let opts = ImportOptions {
            source_path: rel.clone(),
            target,
            clip_name: None,
            origin: self.io.import_origin,
        };
        let out = match kind {
            ImportKind::Aseprite => import_aseprite(&self.doc, &bytes, &opts, &mut self.ids),
            ImportKind::Psd => import_psd(&self.doc, &bytes, &opts, &mut self.ids),
            ImportKind::Png => import_png(&self.doc, &bytes, &opts, &mut self.ids),
        }
        .map_err(|e: ImportError| format!("{file_name}: {e}"))?;
        self.apply_import(out, &rel, &bytes, origin, &file_name, "Import", false)
    }

    /// Store the files, run the command as one undo step and bookkeep the source link.
    #[allow(clippy::too_many_arguments)]
    fn apply_import(
        &mut self,
        out: ImportOutput,
        rel: &str,
        source_bytes: &[u8],
        origin: Option<PathBuf>,
        file_name: &str,
        verb: &str,
        reloaded: bool,
    ) -> Result<ImportSummary, String> {
        // The source copy first: with a folder, a failure here leaves nothing half done.
        if origin.is_some() || self.path.is_none() {
            self.store_file(rel, source_bytes.to_vec())?;
        }
        for f in &out.files {
            self.store_file(&f.path, f.bytes.clone())?;
        }
        let ImportOutput {
            command,
            report,
            files: _,
        } = out;
        let command = match command {
            Command::Transaction { ops, .. } => Command::Transaction {
                label: format!("{verb} {file_name}"),
                ops,
            },
            other => other,
        };
        // A reload that only repainted cels changes files, not the document: no undo step.
        let empty = matches!(&command, Command::Transaction { ops, .. } if ops.is_empty());
        if !empty {
            self.history
                .execute(&mut self.doc, command)
                .map_err(|e| format!("{file_name}: {e:?}"))?;
        }
        if let Some(sk) = report.skeleton
            && self.skeleton().is_none()
            && self.doc.skeletons.contains_key(&sk)
        {
            self.skeleton = sk;
            if let Some(root) = self.skeleton().map(|s| s.root_bone) {
                self.selection.set_only(root);
            }
            self.frame_all();
        }
        self.after_history_change();
        self.image_epoch = self.image_epoch.wrapping_add(1);
        self.images.clear_cache();
        let hash = fnv1a64(source_bytes);
        let state = self.source_state(rel, origin, source_bytes);
        let paused = self.io.sources.get(rel).is_some_and(|s| s.paused);
        self.io.sources.insert(
            rel.to_string(),
            SourceState {
                paused,
                last_hash: hash,
                ..state
            },
        );
        self.rewatch_all();
        self.persist_view_state();

        let layer_name = |path: &Vec<String>| path.join(" / ");
        let mut warnings = report.warnings.clone();
        if !report.hidden_layers.is_empty() {
            warnings.push(format!(
                "{} layer(s) are hidden in the file; they are shown here",
                report.hidden_layers.len()
            ));
        }
        let summary = ImportSummary {
            source: rel.to_string(),
            file_name: file_name.to_string(),
            layers: report.slots.iter().map(|(p, _)| layer_name(p)).collect(),
            clips: report.clips.iter().map(|(n, _)| n.clone()).collect(),
            warnings,
            reloaded,
        };
        self.message = format!(
            "{verb}ed {}: {} layer(s), {} clip(s){}",
            file_name,
            summary.layers.len(),
            summary.clips.len(),
            if summary.warnings.is_empty() {
                String::new()
            } else {
                format!(", {} warning(s)", summary.warnings.len())
            }
        );
        Ok(summary)
    }

    fn skeleton_id(&self) -> SkeletonId {
        self.skeleton
    }

    fn source_state(&self, rel: &str, origin: Option<PathBuf>, bytes: &[u8]) -> SourceState {
        let watch = match (&origin, &self.path) {
            (Some(o), _) => Some(watch_key(o)),
            (None, Some(dir)) => Some(watch_key(&dir.join(rel))),
            (None, None) => None,
        };
        SourceState {
            origin,
            paused: false,
            last_hash: fnv1a64(bytes),
            last_error: None,
            watch,
        }
    }

    // ----- live reload -----

    /// Re-read the source file of `rel` and apply what changed as one undo step ("Reload x").
    pub fn reload_source(&mut self, rel: &str, force: bool) -> Result<ReloadOutcome, String> {
        if !self.doc.assets.values().any(|a| a.path == rel) {
            return Ok(ReloadOutcome::Skipped);
        }
        let Some(kind) = ImportKind::from_path(rel) else {
            return Ok(ReloadOutcome::Skipped);
        };
        if self.history.in_transaction() || self.io.recovery.is_some() {
            return Ok(ReloadOutcome::Deferred);
        }
        if self.path.is_some() && self.read_only.is_some() {
            return Ok(ReloadOutcome::Skipped);
        }
        let (origin, last_hash) = match self.io.sources.get(rel) {
            Some(s) => (s.origin.clone(), s.last_hash),
            None => (None, 0),
        };
        let from = match (&origin, &self.path) {
            (Some(o), _) => o.clone(),
            (None, Some(d)) => d.join(rel),
            (None, None) => return Ok(ReloadOutcome::Skipped),
        };
        let bytes = fs::read(&from).map_err(|e| format!("cannot read {}: {e}", from.display()))?;
        let hash = fnv1a64(&bytes);
        if !force && hash == last_hash {
            return Ok(ReloadOutcome::Unchanged);
        }
        let name = file_name_of(Path::new(rel));
        let label = format!("Reload {name}");
        match kind {
            ImportKind::Png => {
                if origin.is_some() {
                    self.store_file(rel, bytes.clone())?;
                }
                self.image_epoch = self.image_epoch.wrapping_add(1);
                self.images.clear_cache();
                self.message = label;
            }
            ImportKind::Aseprite | ImportKind::Psd => {
                let reimport_fn = if kind == ImportKind::Psd {
                    reimport_psd
                } else {
                    reimport
                };
                let out = {
                    let (images, dir) = (&self.images, self.path.as_deref());
                    let reader = |p: &str| images.read_path(dir, p);
                    reimport_fn(
                        &self.doc,
                        &bytes,
                        rel,
                        None,
                        self.io.import_origin,
                        &mut self.ids,
                        &reader,
                    )
                }
                .map_err(|e| format!("{name}: {e}"))?;
                if out.is_noop() {
                    if origin.is_some() {
                        self.store_file(rel, bytes.clone())?;
                    }
                    self.set_hash(rel, hash);
                    return Ok(ReloadOutcome::Unchanged);
                }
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
                for w in &r.warnings {
                    parts.push(w.clone());
                }
                let detail = parts.join(", ");
                self.apply_import(out, rel, &bytes, origin.clone(), &name, "Reload", true)?;
                self.message = if detail.is_empty() {
                    label
                } else {
                    format!("{label}: {detail}")
                };
            }
        }
        self.set_hash(rel, hash);
        if let Some(s) = self.io.sources.get_mut(rel) {
            s.last_error = None;
        }
        Ok(ReloadOutcome::Reloaded)
    }

    fn set_hash(&mut self, rel: &str, hash: u64) {
        let state = match self.io.sources.get(rel) {
            Some(s) => s.clone(),
            None => {
                let mut s = self.source_state(rel, None, &[]);
                s.last_hash = hash;
                s
            }
        };
        self.io.sources.insert(
            rel.to_string(),
            SourceState {
                last_hash: hash,
                ..state
            },
        );
    }

    /// Make sure every source has a watch and the watcher watches its folder.
    pub fn rewatch_all(&mut self) {
        let keys: Vec<(String, Option<PathBuf>)> = self
            .io
            .sources
            .iter()
            .map(|(rel, s)| {
                let k = match (&s.origin, &self.path) {
                    (Some(o), _) => Some(watch_key(o)),
                    (None, Some(d)) => Some(watch_key(&d.join(rel))),
                    (None, None) => None,
                };
                (rel.clone(), k)
            })
            .collect();
        for (rel, k) in keys {
            if let Some(s) = self.io.sources.get_mut(&rel) {
                s.watch = k.clone();
            }
            let Some(k) = k else { continue };
            if self.io.watcher.is_none() {
                match SourceWatcher::new() {
                    Ok(w) => self.io.watcher = Some(w),
                    Err(e) => {
                        self.message = format!("Live reload unavailable: {e}");
                        return;
                    }
                }
            }
            if let Some(w) = self.io.watcher.as_mut()
                && let Err(e) = w.watch(&k)
            {
                self.message = e;
            }
        }
    }

    /// Source files (Aseprite and PSD files and imported PNGs) of the document, from the view state and
    /// from `assets/source/`, at open time.
    fn discover_sources(&mut self, links: &BTreeMap<String, SourceLink>) {
        let paths: Vec<String> = self.doc.assets.values().map(|a| a.path.clone()).collect();
        for rel in paths {
            let in_links = links.contains_key(&rel);
            let is_layered = matches!(
                ImportKind::from_path(&rel),
                Some(ImportKind::Aseprite | ImportKind::Psd)
            );
            if !(in_links || is_layered) {
                continue;
            }
            let link = links.get(&rel);
            let origin = link
                .filter(|l| !l.origin.is_empty())
                .map(|l| PathBuf::from(&l.origin));
            let bytes = match (&origin, &self.path) {
                (Some(o), _) => fs::read(o).ok(),
                (None, Some(d)) => fs::read(d.join(&rel)).ok(),
                _ => None,
            };
            // The hash of what the document was built from is unknown after a restart; hashing
            // the current file makes the first change the first reload.
            let mut st = self.source_state(&rel, origin, bytes.as_deref().unwrap_or(&[]));
            st.paused = link.is_some_and(|l| l.paused);
            if let Some(l) = link.filter(|l| l.hash != 0) {
                // What the document was built from; a file that differs now is reloaded.
                st.last_hash = l.hash;
            }
            self.io.sources.insert(rel, st);
        }
    }

    pub fn set_source_paused(&mut self, rel: &str, paused: bool) -> Result<(), String> {
        let st = self
            .io
            .sources
            .get_mut(rel)
            .ok_or_else(|| format!("{rel} is not a live-reload source"))?;
        st.paused = paused;
        let name = file_name_of(Path::new(rel));
        if paused {
            self.io.debounce.forget(&rel.to_string());
            self.message = format!("Live reload of {name} paused");
        } else {
            let now = self.io.now_ms();
            self.io.debounce.event_due_now(rel.to_string(), now);
            self.message = format!("Live reload of {name} resumed");
        }
        self.persist_view_state();
        Ok(())
    }

    /// Check every live source for a change now (window focus fallback for missed events).
    pub fn rescan_sources(&mut self) {
        let now = self.io.now_ms();
        let live: Vec<String> = self
            .io
            .sources
            .iter()
            .filter(|(_, s)| !s.paused)
            .map(|(k, _)| k.clone())
            .collect();
        for rel in live {
            self.io.debounce.event_due_now(rel, now);
        }
    }

    pub fn sources_view(&self) -> Vec<SourceView> {
        self.io
            .sources
            .iter()
            .filter(|(rel, _)| self.doc.assets.values().any(|a| a.path == **rel))
            .map(|(rel, s)| {
                let shown = match (&s.origin, &self.path) {
                    (Some(o), _) => o.clone(),
                    (None, Some(d)) => d.join(rel),
                    (None, None) => PathBuf::from(rel),
                };
                SourceView {
                    path: rel.clone(),
                    name: file_name_of(Path::new(rel)),
                    missing: !shown.exists(),
                    origin: shown.display().to_string(),
                    live: !s.paused,
                    error: s.last_error.clone(),
                }
            })
            .collect()
    }

    pub fn recovery_view(&self) -> Option<RecoveryView> {
        self.io.recovery.as_ref().map(|r| RecoveryView {
            kind: r.kind,
            name: r.name.clone(),
            detail: r.detail.clone(),
            can_recover: r.can_recover,
        })
    }

    // ----- the background pump -----

    /// Run due reloads, journal flushes and snapshots. Returns true when something the UI shows
    /// (document, status message) changed.
    pub fn poll_background(&mut self, now_ms: u64) -> bool {
        let mut changed = false;
        if let Some(w) = &self.io.watcher {
            let paths = w.drain();
            if !paths.is_empty() {
                let hits: Vec<String> = self
                    .io
                    .sources
                    .iter()
                    .filter(|(_, s)| !s.paused)
                    .filter(|(_, s)| s.watch.as_ref().is_some_and(|k| paths.contains(k)))
                    .map(|(rel, _)| rel.clone())
                    .collect();
                for rel in hits {
                    self.io.debounce.event(rel, now_ms);
                }
            }
        }
        for rel in self.io.debounce.due(now_ms) {
            if self.io.sources.get(&rel).is_none_or(|s| s.paused) {
                continue;
            }
            match self.reload_source(&rel, false) {
                Ok(ReloadOutcome::Reloaded) => changed = true,
                Ok(ReloadOutcome::Deferred) => self.io.debounce.event(rel, now_ms),
                Ok(_) => {}
                Err(e) => {
                    let first = self.io.sources.get_mut(&rel).is_some_and(|s| {
                        let new = s.last_error.as_deref() != Some(e.as_str());
                        s.last_error = Some(e.clone());
                        new
                    });
                    if first {
                        self.message = format!("Reload failed: {e}");
                        changed = true;
                    }
                }
            }
        }
        if self.io.recovery.is_none() {
            self.collect_events(now_ms);
            if self.flush_journal(now_ms, false) {
                changed = true;
            }
            if self.write_snapshot_if_due(now_ms) {
                changed = true;
            }
        }
        changed
    }

    // ----- journal -----

    fn collect_events(&mut self, now_ms: u64) {
        let events = self.history.take_journal_events();
        if events.is_empty() {
            return;
        }
        if self.path.is_none() {
            // Untitled: the snapshot covers it.
            self.io.snapshot_due = true;
            return;
        }
        self.io.pending_since.get_or_insert(now_ms);
        self.io.pending_events.extend(events);
    }

    /// Append pending events to the journal when they have waited long enough (or `force`).
    /// Returns true when an error message was set.
    fn flush_journal(&mut self, now_ms: u64, force: bool) -> bool {
        let Some(since) = self.io.pending_since else {
            return false;
        };
        if !force && now_ms.saturating_sub(since) < JOURNAL_FLUSH_MS {
            return false;
        }
        let Some(dir) = self.path.clone() else {
            return false;
        };
        if self.io.journal_blocked || self.read_only.is_some() {
            self.io.pending_events.clear();
            self.io.pending_since = None;
            return false;
        }
        let events = std::mem::take(&mut self.io.pending_events);
        self.io.pending_since = None;
        let result = (|| -> Result<(), String> {
            if self.io.journal.is_none() {
                self.io.journal = Some(Journal::create(&dir).map_err(|e| e.to_string())?);
            }
            let j = self.io.journal.as_mut().expect("journal was just created");
            for e in &events {
                let (kind, cmd) = match e {
                    HistoryEvent::Execute(c) => (RecordKind::Execute, c),
                    HistoryEvent::Undo(c) => (RecordKind::Undo, c),
                    HistoryEvent::Redo(c) => (RecordKind::Redo, c),
                };
                j.append(kind, cmd).map_err(|e| e.to_string())?;
            }
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.io.journal_error = None;
                false
            }
            Err(e) => {
                // Report a given failure once; the next flush retries from a fresh journal.
                self.io.journal = None;
                let fresh = self.io.journal_error.as_deref() != Some(e.as_str());
                if fresh {
                    self.message = format!("Autosave failed: {e}");
                }
                self.io.journal_error = Some(e);
                fresh
            }
        }
    }

    /// Write everything pending now (before closing).
    pub fn flush_now(&mut self) {
        let now = self.io.now_ms();
        if self.io.recovery.is_none() {
            self.collect_events(now);
            self.flush_journal(now, true);
            self.last_snapshot_reset();
            self.write_snapshot_if_due(now);
        }
    }

    fn last_snapshot_reset(&mut self) {
        self.io.last_snapshot = None;
    }

    // ----- untitled snapshots -----

    fn write_snapshot_if_due(&mut self, now_ms: u64) -> bool {
        if self.path.is_some() || !self.io.snapshot_due {
            return false;
        }
        if self
            .io
            .last_snapshot
            .is_some_and(|t| now_ms.saturating_sub(t) < SNAPSHOT_MS)
        {
            return false;
        }
        let Some(dir) = self.io.snapshot_dir() else {
            return false;
        };
        self.io.snapshot_due = false;
        self.io.last_snapshot = Some(now_ms);
        match self.write_snapshot(&dir) {
            Ok(()) => false,
            Err(e) => {
                self.message = format!("Autosave failed: {e}");
                true
            }
        }
    }

    fn write_snapshot(&mut self, dir: &Path) -> Result<(), String> {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        if self.io.snapshot_lock.is_none() {
            let f = fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(dir.join(LOCK_FILE))
                .map_err(|e| e.to_string())?;
            f.try_lock().map_err(|e| e.to_string())?;
            self.io.snapshot_lock = Some(f);
        }
        self.images
            .write_generated(&self.doc, dir)
            .map_err(|e| e.to_string())?;
        self.images
            .write_staged(dir, false)
            .map_err(|e| e.to_string())?;
        save_project(&self.doc, dir).map_err(|e| e.to_string())?;
        let vs = self.full_view_state();
        save_view_state(dir, &vs).map_err(|e| e.to_string())?;
        fs::write(
            dir.join("autosave.txt"),
            format!("{}\n{}\n", self.doc.settings.name, unix_secs()),
        )
        .map_err(|e| e.to_string())
    }

    /// Snapshots of untitled projects left behind by earlier runs, newest first.
    pub fn scan_snapshots(root: &Path, skip: Option<&Path>) -> Vec<RecoveryOffer> {
        let Ok(rd) = fs::read_dir(root) else {
            return Vec::new();
        };
        let mut found: Vec<(u64, RecoveryOffer)> = Vec::new();
        for e in rd.flatten() {
            let dir = e.path();
            if skip == Some(dir.as_path())
                || !dir.join("project.ron").is_file()
                || snapshot_in_use(&dir)
            {
                continue;
            }
            let meta = fs::read_to_string(dir.join("autosave.txt")).unwrap_or_default();
            let mut lines = meta.lines();
            let name = lines.next().unwrap_or("Untitled").to_string();
            let secs: u64 = lines.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let ago = unix_secs().saturating_sub(secs);
            let when = match ago {
                0..=89 => "a minute ago".to_string(),
                90..=5399 => format!("{} minutes ago", (ago + 30) / 60),
                5400..=129_599 => format!("{} hours ago", (ago + 1800) / 3600),
                _ => format!("{} days ago", (ago + 43_200) / 86_400),
            };
            found.push((
                secs,
                RecoveryOffer {
                    kind: RecoveryKind::Untitled,
                    detail: format!(
                        "Petunia closed unexpectedly while \"{name}\" had never been saved. An autosave from {when} is available."
                    ),
                    name,
                    can_recover: true,
                    dir,
                },
            ));
        }
        found.sort_by_key(|(secs, _)| std::cmp::Reverse(*secs));
        found.into_iter().map(|(_, o)| o).collect()
    }

    /// Load a snapshot as an untitled, unsaved project.
    pub fn from_snapshot(dir: &Path) -> Result<Editor, String> {
        let mut ed = Editor::open(dir)?;
        let paths: Vec<String> = ed.doc.assets.values().map(|a| a.path.clone()).collect();
        for rel in paths {
            if let Some(full) = resolve_asset(dir, &rel)
                && let Ok(bytes) = fs::read(full)
            {
                ed.images.stage(&rel, bytes);
            }
        }
        ed.path = None;
        ed.read_only = None;
        ed.history.mark_unsaved();
        ed.io.snapshot_due = true;
        ed.rewatch_all();
        ed.message = format!("Recovered unsaved project \"{}\"", ed.doc.settings.name);
        Ok(ed)
    }

    pub fn remove_snapshot_dir(dir: &Path) {
        let _ = fs::remove_dir_all(dir);
    }

    // ----- opening, recovery -----

    /// Called by `Editor::open`: view state, sources and the journal question.
    pub(crate) fn io_after_open(&mut self, dir: &Path) -> Vec<String> {
        let mut notes = Vec::new();
        let (vs, warn) = load_view_state(dir);
        if let Some(w) = warn {
            notes.push(w);
        }
        self.view_state = vs.clone();
        self.io.export = vs.export.clone();
        self.io.import_origin = vs.import_origin;
        self.discover_sources(&vs.sources);
        self.rewatch_all();
        // Files that changed while Petunia was closed come in right away.
        self.rescan_sources();
        if self.read_only.is_some() {
            return notes;
        }
        match read_journal(dir) {
            Ok(Some(j)) if !j.records.is_empty() => {
                let current = hash_project_files(dir).ok();
                let versions_ok = j.header.schema_version == petunia_core::doc::SCHEMA_VERSION
                    && j.header.journal_version == petunia_format::journal::JOURNAL_FORMAT_VERSION;
                let (can, why) = if !versions_ok {
                    (
                        false,
                        "It was written by another version of Petunia and cannot be replayed."
                            .to_string(),
                    )
                } else if current != Some(j.header.base_hash) {
                    (
                        false,
                        "The saved project files changed after this journal was written (they were saved or edited elsewhere), so replaying it could corrupt the project. It is refused."
                            .to_string(),
                    )
                } else {
                    (true, String::new())
                };
                let n = j.records.len();
                self.io.recovery = Some(RecoveryOffer {
                    kind: RecoveryKind::Journal,
                    name: self.doc.settings.name.clone(),
                    detail: format!(
                        "Petunia closed unexpectedly with {n} unsaved change(s) recorded. {why}"
                    )
                    .trim_end()
                    .to_string(),
                    can_recover: can,
                    dir: dir.to_path_buf(),
                });
            }
            Ok(_) => {}
            Err(e) => {
                // An unreadable header is not a journal we can offer; note it and move on. The
                // file stays until the next save replaces it.
                notes.push(format!("journal unreadable: {e}"));
                self.io.journal_blocked = true;
            }
        }
        notes
    }

    /// Replay the journal onto the opened files as one undo step "Recover unsaved changes".
    pub fn accept_recovery(&mut self) -> Result<(), String> {
        let Some(offer) = self.io.recovery.clone() else {
            return Ok(());
        };
        if offer.kind != RecoveryKind::Journal {
            return Err("this recovery is handled by the session".into());
        }
        if !offer.can_recover {
            return Err("this journal was refused; discard it".into());
        }
        let dir = offer.dir;
        // Validates version, base hash and that every record replays on the saved files.
        recover(&dir).map_err(|e| e.to_string())?;
        let mut records = read_journal(&dir)
            .map_err(|e| e.to_string())?
            .map(|j| j.records)
            .unwrap_or_default();
        records.sort_by_key(|r| r.seq);
        let n = records.len();
        self.history.begin_transaction("Recover unsaved changes");
        for r in records {
            if let Err(e) = self.history.push_to_transaction(&mut self.doc, r.command) {
                let _ = self.history.cancel_transaction(&mut self.doc);
                return Err(format!("record {} does not replay: {e:?}", r.seq));
            }
        }
        self.history.commit_transaction();
        self.history.mark_unsaved();
        self.io.recovery = None;
        self.ensure_skeleton();
        self.after_history_change();
        self.image_epoch = self.image_epoch.wrapping_add(1);
        self.images.clear_cache();
        // The old journal is replaced by one that holds the replayed commands.
        self.io.journal = None;
        let now = self.io.now_ms();
        self.collect_events(now);
        self.flush_journal(now, true);
        self.message = format!("Recovered {n} unsaved change(s)");
        self.frame_all();
        Ok(())
    }

    /// Throw the journal away (or, with `keep`, leave it and stop journaling this session).
    pub fn discard_recovery(&mut self, keep: bool) -> Result<(), String> {
        let Some(offer) = self.io.recovery.take() else {
            return Ok(());
        };
        if offer.kind == RecoveryKind::Journal {
            if keep {
                self.io.journal_blocked = true;
            } else {
                discard_journal(&offer.dir).map_err(|e| e.to_string())?;
            }
        }
        self.ensure_skeleton();
        self.after_history_change();
        self.frame_all();
        self.message = if keep {
            "Kept the journal; autosave is off for this session".into()
        } else {
            "Discarded the unsaved changes".into()
        };
        Ok(())
    }

    /// An opened project that had no skeleton gets an empty one as an undoable step.
    pub(crate) fn ensure_skeleton(&mut self) {
        if let Some(first) = self.doc.skeletons.keys().next().copied()
            && !self.doc.skeletons.contains_key(&self.skeleton)
        {
            self.skeleton = first;
        }
        if self.doc.skeletons.contains_key(&self.skeleton) {
            if self.selection.is_empty()
                && let Some(r) = self.skeleton().map(|s| s.root_bone)
            {
                self.selection.set_only(r);
            }
            return;
        }
        let mut ids = IdGen::from_entropy();
        let sk = Skeleton::new_2d("Skeleton", ids.mint(), ids.mint());
        let root = sk.root_bone;
        let id = self.skeleton;
        let _ = self
            .history
            .execute(&mut self.doc, Command::AddSkeleton { id, skeleton: sk });
        self.selection.set_only(root);
    }

    // ----- save and close hooks -----

    /// Called after a successful save into `dir`: the journal and snapshot are obsolete.
    pub(crate) fn io_after_save(&mut self) {
        self.io.journal = None;
        self.io.pending_events.clear();
        self.io.pending_since = None;
        self.io.journal_blocked = false;
        self.history.take_journal_events();
        self.io.snapshot_due = false;
        self.io.snapshot_lock = None;
        if let Some(dir) = self.io.snapshot_dir() {
            Self::remove_snapshot_dir(&dir);
        }
        self.rewatch_all();
        self.persist_view_state();
    }

    /// Delete this session's recovery data (the user discarded the project, or quit cleanly).
    pub fn retire(&mut self) {
        self.io.snapshot_lock = None;
        if let Some(dir) = self.io.snapshot_dir() {
            Self::remove_snapshot_dir(&dir);
        }
        if self.io.recovery.is_none()
            && self.io.journal.is_some()
            && let Some(dir) = &self.path
        {
            let _ = discard_journal(dir);
            self.io.journal = None;
        }
    }

    // ----- view state -----

    /// Everything per-user: the layer/timeline view state plus export settings and source links.
    pub(crate) fn full_view_state(&self) -> ViewState {
        let mut vs = self.view_state.clone();
        self.fill_view_state(&mut vs);
        vs
    }

    fn fill_view_state(&self, vs: &mut ViewState) {
        vs.export = self.io.export.clone();
        vs.import_origin = self.io.import_origin;
        vs.sources = self
            .io
            .sources
            .iter()
            .map(|(k, s)| {
                (
                    k.clone(),
                    SourceLink {
                        origin: s
                            .origin
                            .as_ref()
                            .map(|o| o.display().to_string())
                            .unwrap_or_default(),
                        paused: s.paused,
                        hash: s.last_hash,
                    },
                )
            })
            .collect();
    }

    /// Write the per-user part of the project (export settings, source links) to
    /// `.petunia/view.ron`, keeping whatever else is in it. Best effort.
    pub fn persist_view_state(&self) {
        let Some(dir) = &self.path else { return };
        if self.read_only.is_some() {
            return;
        }
        let _ = save_view_state(dir, &self.full_view_state());
    }

    /// The asset IDs whose files a reload rewrote are not tracked; callers use the epoch.
    pub fn asset_for_path(&self, rel: &str) -> Option<AssetId> {
        self.doc
            .assets
            .iter()
            .find(|(_, a)| a.path == rel)
            .map(|(id, _)| *id)
    }
}
