//! `petunia-cli`: headless batch tools for CI and scripts.
//!
//! The binary is called `petunia-cli` because the desktop app already owns `petunia`.
//!
//! | Command | What it does |
//! |---------|--------------|
//! | `check` | load and validate a project, optionally apply the safe repairs (`--fix`) |
//! | `export` | runtime export: atlas PNG page(s) plus runtime JSON (`--format bin` is a hook) |
//! | `sheet` | sprite sheet PNG and JSON atlas of one clip |
//! | `gif` | animated GIF of one clip |
//! | `flatten` | every drawn (raster) cel as a PNG |
//! | `import`, `reimport` | Aseprite / PNG import, refresh of every linked source |
//! | `watch` | re-export whenever the project or a linked source changes |
//!
//! Exit codes: [`EXIT_OK`] (0), [`EXIT_INVALID`] (1, validation errors) and [`EXIT_ERROR`] (2,
//! usage or I/O errors).
//!
//! Everything goes through [`run`], which takes its arguments and output streams explicitly so
//! tests can drive it in process.

use std::ffi::OsString;
use std::fmt;
use std::io::Write;

use clap::{Parser, Subcommand};

pub mod check;
pub mod export;
pub mod flatten;
pub mod import;
pub mod project;
pub mod sheet;
pub mod sources;
pub mod watch;

/// Success.
pub const EXIT_OK: u8 = 0;
/// The project has validation errors (or warnings with `--strict`).
pub const EXIT_INVALID: u8 = 1;
/// Bad arguments, missing files, failed writes, unsupported options.
pub const EXIT_ERROR: u8 = 2;

/// A failure that ends the command with [`EXIT_ERROR`].
#[derive(Debug)]
pub struct CliError(pub String);

impl CliError {
    pub fn new(msg: impl Into<String>) -> Self {
        CliError(msg.into())
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CliError {}

impl From<std::io::Error> for CliError {
    fn from(e: std::io::Error) -> Self {
        CliError(e.to_string())
    }
}

impl From<petunia_format::FormatError> for CliError {
    fn from(e: petunia_format::FormatError) -> Self {
        CliError(e.to_string())
    }
}

impl From<petunia_bake::BakeError> for CliError {
    fn from(e: petunia_bake::BakeError) -> Self {
        CliError(e.to_string())
    }
}

/// `Ok(code)` is a finished command; validation failures are an `Ok(EXIT_INVALID)`.
pub type Result<T = u8> = std::result::Result<T, CliError>;

#[derive(Parser, Debug)]
#[command(
    name = "petunia-cli",
    version,
    about = "Headless batch tools for Petunia projects"
)]
pub struct Cli {
    /// Print only errors (and the output a command was asked for, such as `check --json`).
    #[arg(long, short = 'q', global = true, conflicts_with = "verbose")]
    pub quiet: bool,
    /// Print every file written and every step taken.
    #[arg(long, short = 'v', global = true)]
    pub verbose: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Load and validate a project; exit 1 on errors.
    Check(check::CheckArgs),
    /// Runtime export: atlas PNG page(s) and runtime JSON.
    Export(export::ExportArgs),
    /// Sprite sheet PNG plus JSON atlas for one clip.
    Sheet(sheet::SheetArgs),
    /// Animated GIF of one clip.
    Gif(sheet::GifArgs),
    /// Write every drawn (raster) cel as a PNG.
    Flatten(flatten::FlattenArgs),
    /// Import an Aseprite or PNG file into the project.
    Import(import::ImportArgs),
    /// Refresh every linked source file of the project.
    Reimport(import::ReimportArgs),
    /// Re-export whenever the project or a linked source changes (Ctrl+C to stop).
    Watch(watch::WatchArgs),
}

/// Output and verbosity, passed to every command.
pub struct Ctx<'a> {
    pub quiet: bool,
    pub verbose: bool,
    pub out: &'a mut dyn Write,
    pub err: &'a mut dyn Write,
}

impl Ctx<'_> {
    /// Progress and summary lines (hidden by `--quiet`).
    pub fn info(&mut self, msg: impl fmt::Display) {
        if !self.quiet {
            let _ = writeln!(self.out, "{msg}");
        }
    }

    /// Extra detail (only with `--verbose`), on stderr so stdout stays parseable.
    pub fn detail(&mut self, msg: impl fmt::Display) {
        if self.verbose {
            let _ = writeln!(self.err, "{msg}");
        }
    }

    /// Output the user asked for; shown even with `--quiet`.
    pub fn result(&mut self, msg: impl fmt::Display) {
        let _ = writeln!(self.out, "{msg}");
    }

    /// Problems; always shown.
    pub fn error(&mut self, msg: impl fmt::Display) {
        let _ = writeln!(self.err, "{msg}");
    }

    pub fn warn(&mut self, msg: impl fmt::Display) {
        if !self.quiet {
            let _ = writeln!(self.err, "warning: {msg}");
        }
    }
}

/// Run the CLI. Returns the process exit code ([`EXIT_OK`], [`EXIT_INVALID`], [`EXIT_ERROR`]).
pub fn run<I, T>(args: I, out: &mut dyn Write, err: &mut dyn Write) -> u8
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let cli = match Cli::try_parse_from(args) {
        Ok(c) => c,
        Err(e) => {
            let code = if e.use_stderr() { EXIT_ERROR } else { EXIT_OK };
            let text = e.render().to_string();
            let _ = if e.use_stderr() {
                write!(err, "{text}")
            } else {
                write!(out, "{text}")
            };
            return code;
        }
    };
    let mut ctx = Ctx {
        quiet: cli.quiet,
        verbose: cli.verbose,
        out,
        err,
    };
    let result = match &cli.command {
        Command::Check(a) => check::run(&mut ctx, a),
        Command::Export(a) => export::run(&mut ctx, a),
        Command::Sheet(a) => sheet::run_sheet(&mut ctx, a),
        Command::Gif(a) => sheet::run_gif(&mut ctx, a),
        Command::Flatten(a) => flatten::run(&mut ctx, a),
        Command::Import(a) => import::run_import(&mut ctx, a),
        Command::Reimport(a) => import::run_reimport(&mut ctx, a),
        Command::Watch(a) => watch::run(&mut ctx, a),
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            ctx.error(format!("error: {e}"));
            EXIT_ERROR
        }
    }
}
