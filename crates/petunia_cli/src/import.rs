//! `import` and `reimport`.

use std::path::{Path, PathBuf};

use clap::{Args, ValueEnum};
use petunia_core::id::IdGen;
use petunia_format::{ImportOrigin, load_view_state, save_view_state};
use petunia_import::{ImportOptions, ImportTarget, import_aseprite, import_png};

use crate::project;
use crate::sources::{self, Kind, Outcome, SOURCE_DIR};
use crate::{CliError, Ctx, Result};

#[derive(Clone, Copy, PartialEq, Eq, Debug, ValueEnum)]
pub enum OriginArg {
    TopLeft,
    Center,
    BottomCenter,
}

impl From<OriginArg> for ImportOrigin {
    fn from(o: OriginArg) -> Self {
        match o {
            OriginArg::TopLeft => ImportOrigin::TopLeft,
            OriginArg::Center => ImportOrigin::Center,
            OriginArg::BottomCenter => ImportOrigin::BottomCenter,
        }
    }
}

#[derive(Args, Debug)]
pub struct ImportArgs {
    /// Project folder.
    pub project: PathBuf,
    /// An `.aseprite` / `.ase` or `.png` file.
    pub file: PathBuf,
    /// Which canvas point lands on the bone origin (remembered for the project; default: the
    /// project's setting, bottom-center unless changed).
    #[arg(long, value_enum)]
    pub origin: Option<OriginArg>,
    /// Skeleton to import into, by name or hex ID (default: the first, or a new one).
    #[arg(long)]
    pub skeleton: Option<String>,
    /// Save even when the editor has the project open or some files failed to load.
    #[arg(long)]
    pub force: bool,
}

#[derive(Args, Debug)]
pub struct ReimportArgs {
    /// Project folder.
    pub project: PathBuf,
    /// Save even when the editor has the project open or some files failed to load.
    #[arg(long)]
    pub force: bool,
}

fn read_only_check(loaded: &petunia_format::LoadedProject) -> Result<()> {
    match &loaded.report.read_only {
        Some(why) => Err(CliError::new(format!(
            "the project is read-only ({why}); refusing to save"
        ))),
        None => Ok(()),
    }
}

pub fn run_import(ctx: &mut Ctx, args: &ImportArgs) -> Result<u8> {
    let dir = &args.project;
    let mut loaded = project::open(dir)?;
    read_only_check(&loaded)?;
    project::guard_save(&loaded, dir, args.force)?;
    let (mut view, warn) = load_view_state(dir);
    if let Some(w) = warn {
        ctx.warn(w);
    }
    if let Some(o) = args.origin {
        view.import_origin = o.into();
    }
    let file_name = args
        .file
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let kind = Kind::from_path(&file_name).ok_or_else(|| {
        CliError::new(format!("{file_name}: expected an .aseprite, .ase or .png"))
    })?;
    let skeleton = match &args.skeleton {
        Some(w) => Some(project::resolve_skeleton(&loaded.doc, Some(w))?),
        None => None,
    };
    let canon = project::canonical(&args.file)
        .map_err(|e| CliError::new(format!("cannot open {}: {e}", args.file.display())))?;
    let bytes = std::fs::read(&canon)
        .map_err(|e| CliError::new(format!("cannot read {}: {e}", canon.display())))?;
    let (rel, origin, known) = allocate(&loaded.doc, &view, dir, &canon);
    let mut ids = IdGen::from_entropy();
    let (warnings, summary);
    if known {
        // The same file again: refresh instead of duplicating its layers.
        let out = sources::reload(dir, &mut loaded.doc, &mut view, &mut ids, &rel, true)?;
        summary = match out {
            Outcome::Unchanged => format!("{file_name} is already imported and up to date"),
            Outcome::Updated(d) => format!("{file_name} was already imported; reloaded it ({d})"),
            Outcome::Skipped(why) => format!("{file_name} skipped: {why}"),
        };
        warnings = Vec::new();
    } else {
        let target = match skeleton.or_else(|| loaded.doc.skeletons.keys().next().copied()) {
            Some(sk) => ImportTarget::Existing {
                skeleton: sk,
                bone: None,
            },
            None => ImportTarget::NewSkeleton {
                name: loaded.doc.settings.name.clone(),
            },
        };
        let opts = ImportOptions {
            source_path: rel.clone(),
            target,
            clip_name: None,
            origin: view.import_origin,
        };
        let out = match kind {
            Kind::Aseprite => import_aseprite(&loaded.doc, &bytes, &opts, &mut ids),
            Kind::Png => import_png(&loaded.doc, &bytes, &opts, &mut ids),
        }
        .map_err(|e| CliError::new(format!("{file_name}: {e}")))?;
        // The source copy first, so a failure leaves the project untouched.
        if origin.is_some() {
            sources::write_rel(dir, &rel, &bytes)?;
        }
        sources::commit(dir, &mut loaded.doc, &out)?;
        let mut w = out.report.warnings.clone();
        if !out.report.hidden_layers.is_empty() {
            w.push(format!(
                "{} layer(s) are hidden in the file; they are shown here",
                out.report.hidden_layers.len()
            ));
        }
        warnings = w;
        summary = format!(
            "imported {file_name}: {} layer(s), {} clip(s)",
            out.report.slots.len(),
            out.report.clips.len()
        );
        sources::record(&mut view, &rel, origin.as_deref(), &bytes);
    }
    let report = loaded.save(dir)?;
    save_view_state(dir, &view)?;
    for w in &warnings {
        ctx.warn(w);
    }
    ctx.detail(format!("saved {} project file(s)", report.written.len()));
    ctx.info(summary);
    Ok(0)
}

/// The project-relative path for `canon`, its origin when it is outside the project, and whether
/// the document already imported it.
fn allocate(
    doc: &petunia_core::doc::Document,
    view: &petunia_format::ViewState,
    dir: &Path,
    canon: &Path,
) -> (String, Option<PathBuf>, bool) {
    let in_doc = |rel: &str| doc.assets.values().any(|a| a.path == rel);
    if let Ok(root) = project::canonical(dir)
        && let Ok(inside) = canon.strip_prefix(&root)
    {
        let rel = inside
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let known = in_doc(&rel);
        return (rel, None, known);
    }
    let name = canon
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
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
        let same_origin = view.sources.get(&cand).is_some_and(|l| {
            project::canonical(Path::new(&l.origin)).ok().as_deref() == Some(canon)
        });
        if in_doc(&cand) {
            if same_origin {
                return (cand, Some(canon.to_path_buf()), true);
            }
        } else if !dir.join(&cand).exists() || same_origin {
            return (cand, Some(canon.to_path_buf()), false);
        }
    }
    unreachable!("the suffix loop only ends by returning")
}

pub fn run_reimport(ctx: &mut Ctx, args: &ReimportArgs) -> Result<u8> {
    let dir = &args.project;
    let mut loaded = project::open(dir)?;
    read_only_check(&loaded)?;
    let (mut view, warn) = load_view_state(dir);
    if let Some(w) = warn {
        ctx.warn(w);
    }
    let rels = sources::linked_sources(&loaded.doc, &view);
    if rels.is_empty() {
        ctx.info("no linked sources to refresh");
        return Ok(0);
    }
    // Before anything is copied into the project.
    project::guard_save(&loaded, dir, args.force)?;
    let mut ids = IdGen::from_entropy();
    let (mut updated, mut failed) = (0usize, 0usize);
    for rel in &rels {
        match sources::reload(dir, &mut loaded.doc, &mut view, &mut ids, rel, true) {
            Ok(Outcome::Updated(d)) => {
                updated += 1;
                ctx.info(format!(
                    "{rel}: updated{}",
                    if d.is_empty() {
                        String::new()
                    } else {
                        format!(" ({d})")
                    }
                ));
            }
            Ok(Outcome::Unchanged) => ctx.detail(format!("{rel}: up to date")),
            Ok(Outcome::Skipped(why)) => ctx.info(format!("{rel}: skipped ({why})")),
            Err(e) => {
                failed += 1;
                ctx.error(format!("error: {rel}: {e}"));
            }
        }
    }
    if updated > 0 {
        loaded.save(dir)?;
    }
    // Hashes are kept for the sources that did refresh, even when another one failed.
    save_view_state(dir, &view)?;
    ctx.info(format!(
        "{} source(s): {updated} updated, {failed} failed",
        rels.len()
    ));
    Ok(if failed > 0 { crate::EXIT_ERROR } else { 0 })
}
