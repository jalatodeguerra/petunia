//! `sheet` and `gif`: bake one clip with the same options the editor's export dialog has.

use std::path::{Path, PathBuf};

use clap::{Args, ValueEnum};
use petunia_bake::{
    DirImages, GifOptions, Layout, RenderOptions, RenderedClip, Sampling, Scene, SheetOptions,
    WorldRect, encode_gif, pack_sheet, render_clips, rotsprite,
};
use petunia_core::doc::Document;
use petunia_paint::Palette;

use crate::project::{self, resolve_clip, resolve_skeleton, with_ext, write_file};
use crate::{CliError, Ctx, Result};

#[derive(Clone, Copy, PartialEq, Eq, Debug, ValueEnum)]
pub enum LayoutArg {
    Packed,
    Grid,
}

/// What both commands need to render a clip.
#[derive(Args, Clone, Debug)]
pub struct BakeOpts {
    /// Clip to bake, by name or hex ID.
    #[arg(long)]
    pub clip: String,
    /// Skeleton, by name or hex ID (required when the project has several).
    #[arg(long)]
    pub skeleton: Option<String>,
    /// Frame rate to sample at. Default: the clip's own rate.
    #[arg(long)]
    pub fps: Option<f32>,
    /// Integer nearest-neighbour upscale of the frames.
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=32))]
    pub scale: u32,
    /// Snap bones to whole pixels while baking, whatever the project's pixel mode says.
    #[arg(long)]
    pub pixel_perfect: bool,
}

#[derive(Args, Debug)]
pub struct SheetArgs {
    /// Project folder.
    pub project: PathBuf,
    #[command(flatten)]
    pub bake: BakeOpts,
    /// Output PNG; the JSON atlas is written next to it (same name, `.json`).
    #[arg(long)]
    pub out: PathBuf,
    /// Transparent gap between frames.
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(0..=64))]
    pub padding: u32,
    #[arg(long, value_enum, default_value = "packed")]
    pub layout: LayoutArg,
    /// Grid columns (0: near-square). Only with `--layout grid`.
    #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u32).range(0..=1024))]
    pub columns: u32,
    /// Keep transparent borders on frames (packed layout trims by default).
    #[arg(long)]
    pub no_trim: bool,
    /// Rotate every frame by this many degrees clockwise with rotsprite.
    #[arg(long, allow_negative_numbers = true)]
    pub rotsprite: Option<f32>,
    /// Swap palette `FROM` for `TO` (JSON palette files) on the finished sheet.
    #[arg(long, num_args = 2, value_names = ["FROM", "TO"])]
    pub palette_swap: Option<Vec<PathBuf>>,
}

#[derive(Args, Debug)]
pub struct GifArgs {
    /// Project folder.
    pub project: PathBuf,
    #[command(flatten)]
    pub bake: BakeOpts,
    /// Output GIF.
    #[arg(long)]
    pub out: PathBuf,
    /// Play once instead of looping forever.
    #[arg(long)]
    pub once: bool,
}

/// Render the chosen clip.
fn render(doc: &Document, dir: &Path, b: &BakeOpts) -> Result<RenderedClip> {
    if let Some(fps) = b.fps
        && !(fps.is_finite() && fps > 0.0 && fps <= 1000.0)
    {
        return Err(CliError::new("--fps must be between 0 and 1000"));
    }
    let sk = resolve_skeleton(doc, b.skeleton.as_deref())?;
    let clip = resolve_clip(doc, sk, &b.clip)?;
    let images = DirImages::new(dir, doc);
    let scene = Scene::new(doc, sk, &images)?;
    let compiled = scene.compile_clips(doc, Some(&[clip]))?;
    let refs: Vec<_> = compiled.iter().map(|(_, c)| c).collect();
    let opts = RenderOptions {
        sampling: b.fps.map_or(Sampling::ClipFps, Sampling::Fps),
        scale: b.scale,
        pixel_snap: b.pixel_perfect.then_some(true),
        ..RenderOptions::default()
    };
    let mut rendered = render_clips(&scene, &refs, &opts)?;
    if rendered.is_empty() {
        return Err(CliError::new("the clip rendered no frames"));
    }
    Ok(rendered.remove(0))
}

/// Rotate every frame about its centre and move the clip's origin with it. Afterwards the clip
/// has `scale == 1` because the frames are final pixels.
fn rotate_clip(clip: &mut RenderedClip, degrees: f32) -> Result<()> {
    let (fw, fh) = clip.frame_size();
    let (ox, oy) = clip.origin_px();
    let mut size = (fw, fh);
    for f in &mut clip.frames {
        let rotated = rotsprite(&f.image, degrees).ok_or_else(|| {
            CliError::new("rotsprite: the angle is not finite or the frame is larger than 1024 px")
        })?;
        size = (rotated.width, rotated.height);
        f.image = rotated;
    }
    // The origin turns with the frame (clockwise on a Y-down screen).
    let (s, c) = (degrees as f64).to_radians().sin_cos();
    let dx = ox as f64 - fw as f64 / 2.0;
    let dy = oy as f64 - fh as f64 / 2.0;
    let nx = size.0 as f64 / 2.0 + dx * c - dy * s;
    let ny = size.1 as f64 / 2.0 + dx * s + dy * c;
    clip.bounds = WorldRect {
        left: -(nx.round() as i32),
        top: ny.round() as i32,
        width: size.0,
        height: size.1,
    };
    clip.scale = 1;
    Ok(())
}

fn read_palette(path: &Path) -> Result<Palette> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| CliError::new(format!("cannot read {}: {e}", path.display())))?;
    serde_json::from_str(&text)
        .map_err(|e| CliError::new(format!("{}: not a palette: {e}", path.display())))
}

pub fn run_sheet(ctx: &mut Ctx, args: &SheetArgs) -> Result<u8> {
    let swap = match &args.palette_swap {
        Some(v) => Some((read_palette(&v[0])?, read_palette(&v[1])?)),
        None => None,
    };
    let loaded = project::open(&args.project)?;
    if let Some(code) = project::gate(ctx, &loaded, &args.project) {
        return Ok(code);
    }
    let mut clip = render(&loaded.doc, &args.project, &args.bake)?;
    if let Some(deg) = args.rotsprite {
        rotate_clip(&mut clip, deg)?;
    }
    let png_path = with_ext(&args.out, "png");
    let json_path = png_path.with_extension("json");
    let layout = match args.layout {
        LayoutArg::Grid => Layout::Grid {
            columns: (args.columns > 0).then_some(args.columns),
            rows: None,
        },
        LayoutArg::Packed => Layout::Packed,
    };
    let image_name = png_path
        .file_name()
        .map_or_else(|| "sheet.png".into(), |n| n.to_string_lossy().into_owned());
    let mut sheet = pack_sheet(
        &[clip],
        &SheetOptions {
            layout,
            padding: args.padding,
            trim: !args.no_trim && args.layout == LayoutArg::Packed,
            image_name,
            ..SheetOptions::default()
        },
    )?;
    if let Some((from, to)) = &swap {
        sheet.swap_palette(from, to);
    }
    write_file(&png_path, &sheet.image.to_png()?)?;
    write_file(&json_path, sheet.atlas.to_json_hash().as_bytes())?;
    ctx.detail(format!("wrote {}", json_path.display()));
    ctx.info(format!(
        "wrote {} ({}x{}, {} frame(s)) and {}",
        png_path.display(),
        sheet.atlas.size.0,
        sheet.atlas.size.1,
        sheet.atlas.frames.len(),
        json_path.display()
    ));
    Ok(0)
}

pub fn run_gif(ctx: &mut Ctx, args: &GifArgs) -> Result<u8> {
    let loaded = project::open(&args.project)?;
    if let Some(code) = project::gate(ctx, &loaded, &args.project) {
        return Ok(code);
    }
    let clip = render(&loaded.doc, &args.project, &args.bake)?;
    let gif = encode_gif(
        &clip,
        &GifOptions {
            loop_forever: !args.once,
            ..GifOptions::default()
        },
    )?;
    let path = with_ext(&args.out, "gif");
    write_file(&path, &gif)?;
    ctx.info(format!(
        "wrote {} ({} frame(s))",
        path.display(),
        clip.frames.len()
    ));
    Ok(0)
}
