//! `check`: load and validate; `--fix` applies the safe repairs and saves.

use std::path::PathBuf;

use clap::Args;
use petunia_core::doc::repair_all;
use petunia_core::id::IdGen;
use petunia_format::LoadIssueKind;
use serde_json::json;

use crate::project::{self, Finding, Level, count, findings};
use crate::{CliError, Ctx, EXIT_INVALID, EXIT_OK, Result};

#[derive(Args, Debug)]
pub struct CheckArgs {
    /// Project folder.
    pub project: PathBuf,
    /// Print the report as JSON on stdout.
    #[arg(long)]
    pub json: bool,
    /// Also fail (exit 1) on warnings.
    #[arg(long)]
    pub strict: bool,
    /// Apply the safe repairs (the ones the editor offers as one click) and save the project.
    #[arg(long)]
    pub fix: bool,
    /// Save even when the editor has the project open or some files failed to load.
    #[arg(long, requires = "fix")]
    pub force: bool,
}

pub fn run(ctx: &mut Ctx, args: &CheckArgs) -> Result<u8> {
    let mut loaded = project::open(&args.project)?;
    let mut fixed = 0usize;
    let mut migrated = 0usize;
    if args.fix {
        if let Some(why) = &loaded.report.read_only {
            return Err(CliError::new(format!(
                "cannot fix: the project is read-only ({why})"
            )));
        }
        let mut ids = IdGen::from_entropy();
        if let Some(cmd) = repair_all(&loaded.doc, &mut ids) {
            project::guard_save(&loaded, &args.project, args.force)?;
            fixed = findings(&loaded)
                .iter()
                .filter(|f| f.fixable)
                .count()
                .max(1);
            migrated = loaded
                .report
                .issues
                .iter()
                .filter(|i| i.kind == LoadIssueKind::Migrated)
                .count();
            loaded
                .doc
                .apply(cmd)
                .map_err(|e| CliError::new(format!("repair failed: {e:?}")))?;
            let report = loaded.save(&args.project)?;
            ctx.detail(format!("saved {} file(s)", report.written.len()));
            // Reload so the report describes what is on disk now.
            loaded = project::open(&args.project)?;
        }
    }
    let all = findings(&loaded);
    let errors = count(&all, Level::Error);
    let warnings = count(&all, Level::Warning);
    let failed = errors > 0 || (args.strict && warnings > 0);
    if args.json {
        print_json(ctx, args, &all, (fixed, migrated), failed);
    } else {
        print_human(ctx, args, &all, (fixed, migrated), errors, warnings);
    }
    Ok(if failed { EXIT_INVALID } else { EXIT_OK })
}

fn print_json(
    ctx: &mut Ctx,
    args: &CheckArgs,
    all: &[Finding],
    (fixed, migrated): (usize, usize),
    failed: bool,
) {
    let report = json!({
        "project": args.project.display().to_string(),
        "ok": !failed,
        "errors": count(all, Level::Error),
        "warnings": count(all, Level::Warning),
        "strict": args.strict,
        "fixed": fixed,
        "migrated": migrated,
        "problems": all.iter().map(Finding::to_json).collect::<Vec<_>>(),
    });
    ctx.result(serde_json::to_string_pretty(&report).expect("json"));
}

fn print_human(
    ctx: &mut Ctx,
    args: &CheckArgs,
    all: &[Finding],
    (fixed, migrated): (usize, usize),
    errors: usize,
    warnings: usize,
) {
    if fixed > 0 {
        ctx.info(format!("fixed {fixed} problem(s) and saved the project"));
        if migrated > 0 {
            ctx.info(format!(
                "{migrated} file(s) were migrated to the current schema"
            ));
        }
    }
    for f in all {
        // Errors are always shown; warnings and notes yield to --quiet.
        if f.level == Level::Error {
            ctx.error(f.human());
        } else {
            ctx.warn(format!(
                "{}{}",
                f.file.as_ref().map_or(String::new(), |x| format!("{x}: ")),
                f.message
            ));
        }
    }
    let fixable = all.iter().filter(|f| f.fixable).count();
    let dir = args.project.display();
    if errors == 0 && warnings == 0 {
        ctx.info(format!("{dir}: ok"));
    } else {
        let hint = if fixable > 0 && !args.fix {
            format!(" ({fixable} fixable with --fix)")
        } else {
            String::new()
        };
        let summary = format!("{dir}: {errors} error(s), {warnings} warning(s){hint}");
        if errors > 0 || args.strict && warnings > 0 {
            ctx.error(summary);
        } else {
            ctx.info(summary);
        }
    }
}
