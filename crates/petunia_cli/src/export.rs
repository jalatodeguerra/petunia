//! `export`: the editor's runtime export (atlas PNG page(s) plus runtime JSON), headless.
//!
//! The options mirror the editor's export dialog (`ExportSettings::runtime_name`,
//! `runtime_bone_ids`, clip selection) and run through the same `petunia_bake::export_runtime`.

use std::path::{Path, PathBuf};

use clap::{Args, ValueEnum};
use petunia_bake::{DirImages, RuntimeExportOptions, export_runtime};
use petunia_core::doc::Document;
use petunia_core::id::ClipId;
use petunia_format::slugify;

use crate::project::{self, resolve_clip, resolve_skeleton};
use crate::{CliError, Ctx, Result};

#[derive(Clone, Copy, PartialEq, Eq, Debug, ValueEnum)]
pub enum Format {
    /// Runtime JSON (`runtime_format` v1) plus atlas PNG page(s).
    Json,
    /// Compact binary runtime format. Not available yet.
    Bin,
}

/// Export options shared by `export` and `watch`.
#[derive(Args, Clone, Debug)]
pub struct ExportOpts {
    /// Skeleton to export, by name or hex ID (required when the project has several).
    #[arg(long)]
    pub skeleton: Option<String>,
    /// Clips to export (names or hex IDs, comma separated). Default: every clip of the skeleton.
    #[arg(long, value_delimiter = ',')]
    pub clips: Vec<String>,
    #[arg(long, value_enum, default_value = "json")]
    pub format: Format,
    /// Multiplies the skeleton's `pixels_per_unit` in the output. The atlas is not resampled.
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=32))]
    pub scale: u32,
    /// Pixel-art atlas: no edge extrusion, and the project is treated as being in pixel mode.
    #[arg(long)]
    pub pixel_perfect: bool,
    /// File stem of the output (default: the project name).
    #[arg(long)]
    pub name: Option<String>,
    /// Write the `bone_ids` table (for hot reload).
    #[arg(long)]
    pub bone_ids: bool,
}

#[derive(Args, Debug)]
pub struct ExportArgs {
    /// Project folder.
    pub project: PathBuf,
    /// Output folder (created if missing).
    #[arg(long)]
    pub out: PathBuf,
    #[command(flatten)]
    pub opts: ExportOpts,
}

pub fn run(ctx: &mut Ctx, args: &ExportArgs) -> Result<u8> {
    // Refuse early: no point loading a project for an unsupported format.
    if args.opts.format == Format::Bin {
        return export_bin().map(|_| 0);
    }
    let loaded = project::open(&args.project)?;
    project::check_out(&args.project, &args.out)?;
    if let Some(code) = project::gate(ctx, &loaded, &args.project) {
        return Ok(code);
    }
    let files = export_doc(&loaded.doc, &args.project, &args.out, &args.opts)?;
    for f in &files {
        ctx.detail(format!("wrote {}", f.display()));
    }
    ctx.info(format!(
        "exported {} file(s) to {}",
        files.len(),
        args.out.display()
    ));
    Ok(0)
}

/// Hook for the binary runtime format.
///
/// TODO(format-bin): once `petunia_format` / `petunia_core` (feature `runtime-bin`) can encode the
/// compact binary format, build it from the same compiled rig and clips as the JSON path in
/// [`export_doc`] and write `<name>.bin` next to the atlas pages. Wire it in the `Format::Bin`
/// arm there, and remove the early return in [`run`].
fn export_bin() -> Result<Vec<PathBuf>> {
    Err(CliError::new(
        "--format bin is not yet supported; use --format json",
    ))
}

/// Resolve `--clips`; `None` means every clip.
fn clip_ids(
    doc: &Document,
    sk: petunia_core::id::SkeletonId,
    names: &[String],
) -> Result<Option<Vec<ClipId>>> {
    if names.is_empty() {
        return Ok(None);
    }
    names
        .iter()
        .map(|n| resolve_clip(doc, sk, n))
        .collect::<Result<Vec<_>>>()
        .map(Some)
}

/// Export `doc` (loaded from `project_dir`, whose assets supply the pixels) into `out`.
/// Returns the files written.
pub fn export_doc(
    doc: &Document,
    project_dir: &Path,
    out: &Path,
    opts: &ExportOpts,
) -> Result<Vec<PathBuf>> {
    let mut doc = doc.clone();
    let sk = resolve_skeleton(&doc, opts.skeleton.as_deref())?;
    let ids = clip_ids(&doc, sk, &opts.clips)?;
    if opts.pixel_perfect {
        doc.settings.pixel_mode = true;
    }
    if let Some(skeleton) = doc.skeletons.get_mut(&sk) {
        skeleton.pixels_per_unit *= opts.scale as f32;
    }
    let name = match opts.name.as_deref().map(str::trim) {
        Some(n) if !n.is_empty() => n.to_string(),
        _ => slugify(&doc.settings.name),
    };
    let mut ro = RuntimeExportOptions {
        name,
        include_bone_ids: opts.bone_ids,
        ..RuntimeExportOptions::default()
    };
    if opts.pixel_perfect {
        ro.extrude = 0;
    }
    let images = DirImages::new(project_dir, &doc);
    let export = match opts.format {
        Format::Json => export_runtime(&doc, sk, ids.as_deref(), &images, &ro)?,
        Format::Bin => {
            export_bin()?;
            unreachable!("export_bin always fails until the binary format exists")
        }
    };
    let files = export.files();
    export.write_to_dir(out)?;
    Ok(files
        .iter()
        .map(|f| {
            let mut p = out.to_path_buf();
            p.extend(f.path.split('/'));
            p
        })
        .collect())
}
